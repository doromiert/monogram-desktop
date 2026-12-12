//! Timeline rows are a cache. Keep the visible viewport and two screens on either side.
use crate::{model::Message, storage::Store};
use rusqlite::params;
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    time::Instant,
};

// Keep the full body for final decoding only. A plain message or legacy poll
// can only match text already present in its body. A structured poll also
// contributes option labels and the question, so always decode those rows.
const SEARCH_ARCHIVE: &str = "
    SELECT peer,body,
        CASE WHEN COALESCE(json_type(body,'$.poll'),'null')='null'
             THEN json_extract(body,'$.text') END
    FROM messages WHERE account=? AND COALESCE(json_extract(body,'$.retracted'),0)=0
    ORDER BY timestamp DESC,id DESC";

pub const PAGE: u32 = 36;
pub const SCREENS: f64 = 2.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Older,
    Newer,
}

#[cfg(test)]
mod room_reply_tests {
    use super::*;
    use crate::{
        model::{Account, Chat, State},
        rooms::members::RoomSender,
    };
    #[test]
    fn room_replies_respect_real_author_and_occupant_scope() {
        let store = crate::storage::Store::open(true).unwrap();
        let owner = "owner@example.org";
        let room = "room@conference.example.org";
        store
            .save_account(&Account {
                jid: owner.into(),
                host: String::new(),
                port: 5222,
                direct_tls: false,
            })
            .unwrap();
        let message = |nick: &str, author: &str| Message {
            text: author.into(),
            wire_id: "same-id".into(),
            sender: format!("{room}/{nick}"),
            aliases: vec!["wire:same-id".into()],
            legacy_room_sender: Some(RoomSender {
                room: room.into(),
                occupant: format!("{room}/{nick}"),
                author: author.into(),
            }),
            ..Default::default()
        };
        let alice = message("first", "alice@example.org");
        let bob = message("second", "bob@example.org");
        let state = State::live(
            owner,
            vec![Chat {
                jid: room.into(),
                group: true,
                messages: vec![alice.clone(), bob.clone()],
                ..Default::default()
            }],
        );
        store.save(&state).unwrap();
        assert_eq!(
            store
                .resolve_reply(owner, room, "alice@example.org", "same-id")
                .unwrap()
                .id,
            alice.id
        );
        assert_eq!(
            store
                .resolve_reply(owner, room, &format!("{room}/second"), "same-id")
                .unwrap()
                .id,
            bob.id
        );
        assert!(store.resolve_reply(owner, room, "", "same-id").is_none());
        assert!(
            store
                .resolve_reply(owner, room, "mallory@example.org", "same-id")
                .is_none()
        );
        let mut reused = bob;
        reused.sender = alice.sender.clone();
        reused.legacy_room_sender.as_mut().unwrap().occupant = alice.sender.clone();
        assert!(!crate::storage::same_source(&alice, &reused));
    }
}

#[derive(Default)]
pub struct HistoryWindow {
    revision: Cell<u64>,
    content_revision: Cell<u64>,
    pub scheduled: Cell<bool>,
    pub moving: Cell<bool>,
    pub highlighted: RefCell<Option<(String, Instant)>>,
    pending: Cell<bool>,
    older_end: Cell<bool>,
    newer_end: Cell<bool>,
}

impl HistoryWindow {
    pub fn reset(&self, newest: bool) {
        self.revision.set(self.revision.get().wrapping_add(1));
        self.pending.set(false);
        self.older_end.set(false);
        self.newer_end.set(newest);
    }

    pub fn content_revision(&self) -> u64 {
        self.content_revision.get()
    }

    pub fn content_changed(&self) {
        self.content_revision
            .set(self.content_revision.get().wrapping_add(1));
    }

    pub fn busy(&self) -> bool {
        self.pending.get()
    }

    pub fn at_end(&self, side: Side) -> bool {
        match side {
            Side::Older => self.older_end.get(),
            Side::Newer => self.newer_end.get(),
        }
    }

    pub fn newest(&self) -> bool {
        self.newer_end.get()
    }

    pub fn has_older_gap(&self) -> bool {
        !self.older_end.get()
    }

    pub fn invalidate_older(&self) {
        self.older_end.set(false);
    }

    pub fn begin(&self) -> Option<u64> {
        if self.pending.replace(true) {
            return None;
        }
        Some(self.revision.get())
    }

    pub fn finish(&self, revision: u64) -> bool {
        if self.revision.get() != revision {
            return false;
        }
        self.pending.set(false);
        true
    }

    pub fn end(&self, side: Side, value: bool) {
        match side {
            Side::Older => self.older_end.set(value),
            Side::Newer => self.newer_end.set(value),
        }
    }
}

/// Use measured GTK allocations, so a tall image counts for more than a line of text.
pub fn retained(rows: &[Range<f64>], viewport: Range<f64>) -> Range<usize> {
    let height = viewport.end - viewport.start;
    if height <= 0.0 {
        return 0..rows.len();
    }
    let lower = viewport.start - SCREENS * height;
    let upper = viewport.end + SCREENS * height;
    let first = rows.partition_point(|row| row.end < lower);
    let end = rows.partition_point(|row| row.start <= upper);
    first..end.max(first)
}

impl Store {
    pub fn history_side(
        &self,
        owner: &str,
        peer: &str,
        boundary: (&str, &str),
        side: Side,
        limit: u32,
    ) -> rusqlite::Result<Vec<Message>> {
        if side == Side::Older {
            return self.try_history(owner, peer, Some(boundary), limit);
        }
        let mut q = self.db.prepare("SELECT body FROM messages WHERE account=? AND peer=? AND (timestamp,id)>(?,?) AND COALESCE(json_extract(body,'$.retracted'),0)=0 ORDER BY timestamp,id LIMIT ?")?;
        let rows = q.query_map(params![owner, peer, boundary.0, boundary.1, limit], |r| {
            r.get::<_, String>(0)
        })?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|body| Message::decode(&body).ok())
            .collect())
    }

    pub fn history_around(
        &self,
        owner: &str,
        peer: &str,
        id: &str,
    ) -> rusqlite::Result<Vec<Message>> {
        let Some(target) = self
            .message(owner, peer, id)
            .filter(|message| !message.retracted)
        else {
            return Ok(Vec::new());
        };
        let boundary = (target.timestamp.as_str(), target.id.as_str());
        let mut before = self.history_side(owner, peer, boundary, Side::Older, PAGE / 2)?;
        let after = self.history_side(owner, peer, boundary, Side::Newer, PAGE / 2)?;
        before.push(target);
        before.extend(after);
        Ok(before)
    }

    pub fn history_ids_between(
        &self,
        owner: &str,
        peer: &str,
        first: &str,
        last: &str,
    ) -> rusqlite::Result<Vec<String>> {
        let Some(first) = self.message(owner, peer, first) else {
            return Ok(Vec::new());
        };
        let Some(last) = self.message(owner, peer, last) else {
            return Ok(Vec::new());
        };
        let lo = first.order_key().min(last.order_key());
        let hi = first.order_key().max(last.order_key());
        let mut q = self.db.prepare("SELECT id FROM messages WHERE account=? AND peer=? AND (timestamp,id)>=(?,?) AND (timestamp,id)<=(?,?) AND COALESCE(json_extract(body,'$.retracted'),0)=0 ORDER BY timestamp,id")?;
        q.query_map(params![owner, peer, lo.0, lo.1, hi.0, hi.1], |row| {
            row.get::<_, String>(0)
        })?
        .collect()
    }

    pub fn search_archive(
        &self,
        owner: &str,
        query: &str,
        mut cancelled: impl FnMut() -> bool,
    ) -> rusqlite::Result<Vec<(String, Message)>> {
        let mut statement = self.db.prepare(SEARCH_ARCHIVE)?;
        let mut rows = statement.query([owner])?;
        let mut results = Vec::new();
        while !cancelled() {
            let Some(row) = rows.next()? else { break };
            if let Ok(text) = row.get_ref(2)?.as_str()
                && !text.to_lowercase().contains(query)
            {
                continue;
            }
            let Ok(body) = row.get_ref(1)?.as_str() else {
                continue;
            };
            let Ok(message) = Message::decode(body) else {
                continue;
            };
            if message.content_text().to_lowercase().contains(query) {
                results.push((row.get(0)?, message));
                if results.len() == 100 {
                    break;
                }
            }
        }
        Ok(results)
    }

    pub fn resolve_reply(
        &self,
        owner: &str,
        peer: &str,
        to: &str,
        reference: &str,
    ) -> Option<Message> {
        if reference.is_empty() {
            return None;
        }
        let group = self.db.query_row(
            "SELECT COALESCE(json_extract(body,'$.group'),0) FROM chats WHERE account=? AND peer=?",
            params![owner, peer], |row| row.get::<_, bool>(0),
        ).unwrap_or(false);
        if group {
            let bare_to = to.split('/').next().unwrap_or_default();
            let mut query = self.db.prepare("SELECT body FROM messages WHERE account=?1 AND peer=?2 AND (id=?3 OR id IN (SELECT message FROM action_refs WHERE account=?1 AND peer=?2 AND value=?3 UNION SELECT message FROM aliases WHERE account=?1 AND peer=?2 AND alias IN (?6,?7,?8,?9))) AND (?4='' OR json_extract(body,'$.sender')=?4 OR json_extract(body,'$.legacy_room_sender.author')=?5 OR (json_extract(body,'$.own')=1 AND ?5=?1) OR (?4=?2 AND json_extract(body,'$.own')=0)) LIMIT 2").ok()?;
            let matches = query
                .query_map(
                    params![
                        owner,
                        peer,
                        reference,
                        to,
                        bare_to,
                        format!("server:{reference}"),
                        format!("room-archive:{reference}"),
                        format!("wire:{reference}"),
                        format!("origin:{reference}")
                    ],
                    |row| row.get::<_, String>(0),
                )
                .ok()?
                .collect::<rusqlite::Result<Vec<_>>>()
                .ok()?;
            return (matches.len() == 1)
                .then(|| Message::decode(&matches[0]).ok())
                .flatten();
        }
        let to = to.split('/').next().unwrap_or_default();
        if !to.is_empty() && to != owner && to != peer {
            return None;
        }
        // action_refs keeps multiple IDs for collisions; a legacy ambiguous reply must never jump arbitrarily.
        let mut q = self.db.prepare("SELECT DISTINCT message FROM action_refs WHERE account=?1 AND peer=?2 AND value=?3 AND (?4 IS NULL OR own=?4) UNION SELECT DISTINCT message FROM aliases WHERE account=?1 AND peer=?2 AND alias=?5 AND (?4 IS NULL OR own=?4) LIMIT 2").ok()?;
        let own = (!to.is_empty()).then_some(to == owner);
        let ids = q
            .query_map(
                params![owner, peer, reference, own, format!("server:{reference}")],
                |row| row.get::<_, String>(0),
            )
            .ok()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .ok()?;
        if ids.len() == 1 {
            self.message(owner, peer, &ids[0])
        } else if ids.is_empty() {
            self.message(owner, peer, reference)
                .filter(|message| own.is_none_or(|own| own == message.own))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::*;
    #[test]
    fn retains_only_viewport_and_two_screens_each_side() {
        let rows: Vec<_> = (0..100)
            .map(|n| n as f64 * 100.0..(n + 1) as f64 * 100.0)
            .collect();
        assert_eq!(retained(&rows, 4000.0..4500.0), 29..56);
        let kept = retained(&rows, 0.0..500.0);
        assert_eq!(kept, 0..16);
    }
}

#[cfg(test)]
mod archive_search_tests {
    use super::*;
    use crate::polls::{OptionValue, Poll, Source};

    #[test]
    fn search_streams_in_account_order_and_stops_obsolete_queries() {
        let store = Store::open(true).unwrap();
        let db = &store.db;
        let owner = "local@example.invalid";
        let peer = "friend@example.invalid";
        db.execute("INSERT INTO accounts VALUES(?, '{}')", [owner])
            .unwrap();
        db.execute("INSERT INTO chats VALUES(?,?, '{}')", params![owner, peer])
            .unwrap();
        let tx = db.unchecked_transaction().unwrap();
        for n in 0..1000 {
            let id = format!("msg-{n:04}");
            let m = Message {
                id: id.clone(),
                timestamp: id.clone(),
                text: "Świat".into(),
                retracted: n == 999,
                ..Default::default()
            };
            tx.execute(
                "INSERT INTO messages VALUES(?,?,?,?,?)",
                params![owner, peer, id, id, serde_json::to_string(&m).unwrap()],
            )
            .unwrap();
        }
        let poll = Message {
            id: "poll".into(),
            poll_source: Source::Structured,
            poll: Some(Poll {
                question: "Which?".into(),
                description: String::new(),
                options: vec![OptionValue {
                    emoji: "🍐".into(),
                    label: "Pear".into(),
                }],
                multiple: false,
                closed: false,
            }),
            ..Default::default()
        };
        tx.execute(
            "INSERT INTO messages VALUES(?,?,'poll','z',?)",
            params![owner, peer, serde_json::to_string(&poll).unwrap()],
        )
        .unwrap();
        tx.commit().unwrap();
        let mut stmt = db.prepare(SEARCH_ARCHIVE).unwrap();
        assert_eq!(
            stmt.query_row([owner], |r| r.get::<_, String>(0)).unwrap(),
            peer
        );
        assert!(
            stmt.get_status(rusqlite::StatementStatus::VmStep) < 1000,
            "search sorted the archive before yielding its first row"
        );
        let matches = store.search_archive(owner, "świat", || false).unwrap();
        assert_eq!(matches.len(), 100);
        assert_eq!(matches[0].1.id, "msg-0998");
        assert_eq!(matches[99].1.id, "msg-0899");
        assert_eq!(
            store.search_archive(owner, "pear", || false).unwrap()[0]
                .1
                .id,
            "poll"
        );
        assert!(
            store
                .search_archive("other@example.invalid", "świat", || false)
                .unwrap()
                .is_empty()
        );
        let mut visited = 0;
        let matches = store
            .search_archive(owner, "świat", || {
                visited += 1;
                visited > 5
            })
            .unwrap();
        assert_eq!(visited, 6);
        assert_eq!(matches.len(), 4); // One poll and four visible texts were visited.
    }
}
