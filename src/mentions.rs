//! Room mention semantics shared by unread badges, folders and notifications.
use crate::{formatting::{Markup, Style}, model::Message, storage::Store};
use gtk::glib::{UnicodeType, Unichar};
use rusqlite::{OptionalExtension, params};
use std::rc::Rc;

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || matches!(c.unicode_type(), UnicodeType::NonSpacingMark | UnicodeType::SpacingMark | UnicodeType::EnclosingMark)
}

pub fn addressed(message: &Message, owner: &str, nick: Option<&str>) -> bool {
    if message.own || message.retracted || message.unavailable { return false; }
    let markup = message.formatting.as_ref().filter(|m| m.body == message.text && m.valid());
    if markup.is_some_and(|m| m.mentions.iter().any(|m| m.address == owner)) { return true; }
    let Some(nick) = nick.filter(|n| !n.trim().is_empty() && n.chars().count() <= 256) else { return false; };
    let display = markup.cloned().unwrap_or_else(|| Markup { body: message.text.clone(), ..Default::default() }).display();
    let text: Vec<char> = display.body.chars().collect();
    let name: Vec<char> = nick.chars().collect();
    let urls = crate::link_previews::clickable_urls(&display.body, None);
    for (start, candidate) in text.windows(name.len()).enumerate() {
        let end = start + name.len();
        if start > 0 && word(text[start - 1]) || end < text.len() && word(text[end]) { continue; }
        if !candidate.iter().zip(&name).all(|(a,b)| a.to_lowercase().eq(b.to_lowercase())) { continue; }
        if display.ranges.iter().any(|r| start < r.end && r.start < end && r.styles.iter().any(|s| matches!(s,Style::Code|Style::Pre|Style::Quote)))
            || display.mentions.iter().any(|m| start < m.end && m.start < end) { continue; }
        if urls.iter().any(|u| start < display.body[..u.range.end].chars().count() && display.body[..u.range.start].chars().count() < end) { continue; }
        return true;
    }
    false
}

impl Store {
    pub(crate) fn message_mentions(&self, owner: &str, peer: &str, message: &Message) -> rusqlite::Result<bool> {
        let (group, nick) = self.mention_context(owner, peer)?;
        Ok(group && addressed(message, owner, nick.as_deref()))
    }
    pub(crate) fn mention_context(&self, owner: &str, peer: &str) -> rusqlite::Result<(bool, Option<String>)> {
        Ok(self.db.prepare_cached(
            "SELECT COALESCE(json_extract(body,'$.group'),0),json_extract(body,'$.room_nick') FROM chats WHERE account=? AND peer=?",
        )?.query_row(params![owner,peer], |r| Ok((r.get(0)?,r.get(1)?))).optional()?.unwrap_or_default())
    }
    pub(crate) fn unread_mention_count(&self, owner: &str, peer: &str) -> u32 {
        self.db.query_row("SELECT count(*) FROM messages WHERE account=? AND peer=? AND json_extract(body,'$.unread')=1 AND json_extract(body,'$.mentioned')=1 AND COALESCE(json_extract(body,'$.own'),0)=0 AND COALESCE(json_extract(body,'$.retracted'),0)=0 AND COALESCE(json_extract(body,'$.unavailable'),0)=0",params![owner,peer],|r|r.get(0)).unwrap_or(0)
    }
    pub(crate) fn save_mention_count(&self, owner: &str, peer: &str) -> rusqlite::Result<()> {
        self.db.execute("UPDATE chats SET body=json_set(body,'$.unread_mentions',?) WHERE account=? AND peer=?",params![self.unread_mention_count(owner,peer),owner,peer])?;
        Ok(())
    }
    fn backfill_mentions(&self, owner: &str, after: i64) -> rusqlite::Result<Option<i64>> {
        let rows: Vec<(i64,String,String,String)> = self.db.prepare("SELECT rowid,peer,id,body FROM messages WHERE account=? AND rowid>? AND json_extract(body,'$.unread')=1 AND json_type(body,'$.mentioned') IS NULL ORDER BY rowid LIMIT 100")?
            .query_map(params![owner,after],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
        let Some(last)=rows.last().map(|r|r.0) else {return Ok(None);};
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let mut peers=std::collections::BTreeSet::new();
        for (_,peer,id,body) in rows {
            let mentioned=match Message::decode(&body) {Ok(m)=>self.message_mentions(owner,&peer,&m)?,Err(_)=>false};
            self.db.execute("UPDATE messages SET body=json_set(body,'$.mentioned',json(?)) WHERE account=? AND peer=? AND id=? AND body=?",params![if mentioned {"true"}else{"false"},owner,peer,id,body])?;
            peers.insert(peer);
        }
        for peer in peers {self.save_mention_count(owner,&peer)?;}
        tx.commit()?;
        Ok(Some(last))
    }
}

impl crate::ui::Ui {
    pub(crate) fn restore_mention_counts(self: &Rc<Self>) {
        let owner=self.state.borrow().account.clone();
        if owner.is_empty() {return;}
        let generation=self.generation.get();let weak=Rc::downgrade(self);
        gtk::glib::MainContext::default().spawn_local(async move {
            let mut cursor=0;let mut retries=0;
            loop {
                let Some(ui)=weak.upgrade().filter(|ui|ui.generation.get()==generation && ui.state.borrow().account==owner) else{return;};
                let account=owner.clone();
                match ui.store.write_snapshot(move |store|store.backfill_mentions(&account,cursor)).await {
                    Ok(Some(next))=>{cursor=next;retries=0;continue;},
                    Err(error) if matches!(error.sqlite_error_code(),Some(rusqlite::ErrorCode::DatabaseBusy|rusqlite::ErrorCode::DatabaseLocked)) && retries<5 => {
                        retries+=1;gtk::glib::timeout_future(std::time::Duration::from_millis(50)).await;continue;
                    },
                    Err(error)=>{eprintln!("Monogram unread-mention restore: {error}");ui.notice("Unread mentions could not be restored.");return;},
                    Ok(None)=>break,
                }
            }
            let Some(ui)=weak.upgrade().filter(|ui|ui.generation.get()==generation && ui.state.borrow().account==owner) else{return;};
            let counts:std::collections::HashMap<String,u32>=ui.store.db.prepare("SELECT peer,COALESCE(json_extract(body,'$.unread_mentions'),0) FROM chats WHERE account=?").and_then(|mut q|q.query_map([&owner],|r|Ok((r.get(0)?,r.get(1)?)))?.collect()).unwrap_or_default();
            let mut changed = false;
            for chat in &mut ui.state.borrow_mut().chats {
                if let Some(&count) = counts.get(&chat.jid).filter(|&&count| count != chat.unread_mentions) {
                    chat.unread_mentions = count;
                    changed = true;
                }
            }
            if changed { ui.refresh_chats(None); }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{formatting::{Mention, Range}, model::{Chat, Folder}};
    #[test]
    fn mentions_match_addresses_and_whole_nicks_without_quoted_or_linked_pings() {
        let owner="alice@example.org";
        let mut m=Message {text:"Hi Alice!".into(),..Default::default()};
        assert!(addressed(&m,owner,Some("alice")));
        for text in ["Malice", "Alice_2", "https://example.org/Alice", "Alice\u{301}"] {
            m.text=text.into();assert!(!addressed(&m,owner,Some("Alice")),"{text}");
        }
        m.text="Hi Alice!".into();m.formatting=Some(Markup{body:m.text.clone(),ranges:vec![Range::new(3,8,Style::Quote)],..Default::default()});
        assert!(!addressed(&m,owner,Some("Alice")));
        m.formatting=Some(Markup{body:m.text.clone(),mentions:vec![Mention{start:3,end:8,address:owner.into()}],..Default::default()});
        assert!(addressed(&m,owner,None));
        m.own=true;assert!(!addressed(&m,owner,Some("Alice")));
        m.own=false;m.unavailable=true;assert!(!addressed(&m,owner,Some("Alice")));
    }
    #[test]
    fn mentions_only_excludes_ordinary_unread_but_preserves_folder_overrides() {
        let mut chat=Chat{id:"room".into(),group:true,notifications:"mentions".into(),unread:4,..Default::default()};
        let mut folder=Folder{types:["groups".into()].into(),exclude_muted:true,exclude_read:true,..Default::default()};
        assert!(chat.muted_unread());assert!(!folder.matches(&chat));
        chat.unread_mentions=1;assert!(!chat.muted_unread());assert!(folder.matches(&chat));
        chat.unread_mentions=0;folder.include.insert(chat.id.clone());assert!(folder.matches(&chat));
        folder.exclude.insert(chat.id.clone());assert!(!folder.matches(&chat));
    }
    #[test]
    fn mention_counts_survive_history_windows_and_clear_on_read() {
        let owner="alice@example.org";let peer="room@conference.example.org";let store=Store::open(true).unwrap();
        store.db.execute("INSERT INTO accounts VALUES(?,?)",params![owner,"{}"]).unwrap();
        let chat=Chat{jid:peer.into(),group:true,room_nick:Some("Alice".into()),..Default::default()};
        let m=Message{text:"Hi Alice".into(),unread:true,..Default::default()};
        store.save_chat_message(owner,&chat,Some(&m)).unwrap();
        assert_eq!(store.unread_mention_count(owner,peer),1);
        store.db.execute("UPDATE messages SET body=json_remove(body,'$.mentioned') WHERE account=?",[owner]).unwrap();
        let cursor=store.backfill_mentions(owner,0).unwrap().unwrap();assert!(store.backfill_mentions(owner,cursor).unwrap().is_none());
        assert_eq!(store.unread_mention_count(owner,peer),1);
        store.mark_read(owner,peer).unwrap();assert_eq!(store.unread_mention_count(owner,peer),0);
    }
}
