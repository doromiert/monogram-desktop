//! Keep native list rows alive across chat switches, presence and receipt updates.
//! Only a folder animation needs both an outgoing and a new list.
use super::*;
use crate::components::{ChatRow, PresenceAvatar};

pub(super) struct ChatList {
    generation: u64,
    list: gtk::ListBox,
    rows: HashMap<String, CachedRow>,
}

// These values are captured when constructing an avatar, profile button, or
// context menu. Everything else can change without replacing the widget.
#[derive(PartialEq)]
struct RowIdentity {
    jid: String,
    title: String,
    color: String,
    group: bool,
    picture: Option<gdk::Texture>,
    pinned: bool,
    has_unread: bool,
    archived: bool,
    all_notifications: bool,
}

struct CachedRow {
    identity: RowIdentity,
    row: ChatRow,
    dot: Option<PresenceAvatar>,
}

impl CachedRow {
    fn new(ui: &Rc<Ui>, chat: &Chat, identity: RowIdentity) -> Self {
        let avatar = ui.chat_avatar(chat, 44);
        let dot = (!chat.group).then(|| PresenceAvatar::new(&avatar));
        let leading: gtk::Widget = match &dot {
            Some(dot) => ui
                .profile_button(dot, &chat.jid, chat.display_name())
                .upcast(),
            None => avatar.upcast(),
        };
        let row = ChatRow::new(&chat.id, &leading);
        row.set_title(chat.display_name());
        row.set_pinned(chat.pinned);
        let actions = vec![
            ("Open".into(), format!("chat-open:{}", chat.id)),
            (
                (if chat.pinned { "Unpin" } else { "Pin" }).into(),
                format!("chat-pin:{}", chat.id),
            ),
            (
                (if chat.unread > 0 || chat.unread_mark {
                    "Mark read"
                } else {
                    "Mark unread"
                })
                .into(),
                format!("chat-unread:{}", chat.id),
            ),
            (
                (if chat.archived {
                    "Unarchive"
                } else {
                    "Archive"
                })
                .into(),
                format!("chat-archive:{}", chat.id),
            ),
            (
                (if chat.notifications == "all" {
                    "Mute"
                } else {
                    "Unmute"
                })
                .into(),
                format!("chat-mute:{}", chat.id),
            ),
        ];
        ui.context_actions(&row, actions);
        Self { identity, row, dot }
    }

    fn update(&self, ui: &Ui, chat: &Chat, show_status: bool) {
        if let Some(dot) = &self.dot {
            let presence = ui.contact_presence_with_visibility(chat, show_status);
            if dot.presence() != presence {
                dot.set_presence(presence);
            }
            if dot.dot_visible() != show_status {
                dot.set_dot_visible(show_status);
            }
        }
        let latest = chat.latest_preview();
        let time = latest.as_ref().map(|m| m.time.as_str()).unwrap_or("Now");
        let preview = if !chat.draft.is_empty() {
            format!("Draft: {}", chat.draft.replace('\n', " "))
        } else {
            latest
                .as_ref()
                .map(|m| {
                    format!(
                        "{}{}",
                        if m.own { "You: " } else { "" },
                        m.text.replace('\n', " ")
                    )
                })
                .unwrap_or_else(|| "No messages yet".into())
        };
        let row = &self.row;
        if row.time() != time {
            row.set_time(time);
        }
        if row.preview() != preview {
            row.set_preview(preview.as_str());
        }
        if row.unread() != chat.unread {
            row.set_unread(chat.unread);
        }
        if row.unread_mark() != chat.unread_mark {
            row.set_unread_mark(chat.unread_mark);
        }
        if row.has_css_class("muted-unread") != chat.muted_unread() {
            if chat.muted_unread() {
                row.add_css_class("muted-unread");
            } else {
                row.remove_css_class("muted-unread");
            }
        }
    }
}

impl Ui {
    pub fn refresh_chats(self: &Rc<Self>, direction: Option<bool>) {
        let pending = self.request_count();
        self.request_badge.set_label(&if pending > 0 {
            pending.to_string()
        } else {
            String::new()
        });
        self.request_badge.set_visible(pending > 0);
        self.request_button.set_visible(pending > 0);
        let serial = self.folder_serial.get().wrapping_add(1);
        self.folder_serial.set(serial);
        let query = self.search.text();
        let state = self.state.borrow();
        let order: Vec<_> = state
            .filtered_indices(query.as_str())
            .into_iter()
            .map(|index| (index, state.chats[index].id.clone()))
            .collect();
        drop(state);
        if order.is_empty() {
            self.chat_list.borrow_mut().take();
            let searching = !query.trim().is_empty();
            let empty = adw::StatusPage::builder()
                .icon_name(if searching {
                    "system-search-symbolic"
                } else {
                    "folder-symbolic"
                })
                .title(if searching {
                    "No Results"
                } else {
                    "No Conversations"
                })
                .description(if searching {
                    "Try a different search."
                } else {
                    "Conversations in this folder will appear here."
                })
                .vexpand(true)
                .build();
            empty.add_css_class("compact");
            self.show_chat_list_page(empty.upcast(), direction, serial);
            return;
        }
        let generation = self.generation.get();
        let fresh = direction.is_some()
            || self
                .chat_list
                .borrow()
                .as_ref()
                .is_none_or(|page| page.generation != generation);
        if fresh {
            let list = gtk::ListBox::new();
            list.set_selection_mode(gtk::SelectionMode::Single);
            list.add_css_class("chat-list");
            list.set_valign(gtk::Align::Start);
            list.set_vexpand(false);
            let weak = Rc::downgrade(self);
            list.connect_row_activated(move |_, row| {
                if let Some(ui) = weak.upgrade() {
                    ui.select_chat(row.widget_name().as_str())
                }
            });
            self.chat_list.replace(Some(ChatList {
                generation,
                list,
                rows: HashMap::new(),
            }));
        } else if let Some(page) = self.chat_list.borrow_mut().as_mut() {
            let keep: HashSet<_> = order.iter().map(|(_, id)| id.as_str()).collect();
            page.rows.retain(|id, entry| {
                if keep.contains(id.as_str()) {
                    return true;
                }
                page.list.remove(&entry.row);
                false
            });
        }
        let show_status = self.shows_contact_status();
        self.fill_chat_list(serial, show_status, order.into_iter().enumerate());
        if fresh {
            let page = self.chat_list.borrow().as_ref().unwrap().list.clone();
            self.show_chat_list_page(page.upcast(), direction, serial);
        }
    }

    fn fill_chat_list(
        self: &Rc<Self>,
        serial: u32,
        show_status: bool,
        mut order: std::iter::Enumerate<std::vec::IntoIter<(usize, String)>>,
    ) {
        if serial != self.folder_serial.get() {
            return;
        }
        let mut list = self.chat_list.borrow_mut();
        let Some(page) = list
            .as_mut()
            .filter(|page| page.generation == self.generation.get())
        else {
            return;
        };
        let state = self.state.borrow();
        let started = Instant::now();
        while let Some((position, (index, id))) = order.next() {
            let Some(chat) = state.chats.get(index).filter(|chat| chat.id == id) else {
                // A roster mutation between slices can invalidate positions.
                self.queue_chat_refresh();
                return;
            };
            let identity = RowIdentity {
                jid: chat.jid.clone(),
                title: chat.display_name().to_owned(),
                color: chat.color.clone(),
                group: chat.group,
                picture: self.local_contact_avatars.borrow().get(&chat.jid).cloned(),
                pinned: chat.pinned,
                has_unread: chat.unread > 0 || chat.unread_mark,
                archived: chat.archived,
                all_notifications: chat.notifications == "all",
            };
            if let Some(entry) = page
                .rows
                .get(&id)
                .filter(|entry| entry.identity != identity)
            {
                page.list.remove(&entry.row);
                page.rows.remove(&id);
            }
            let entry = page
                .rows
                .entry(id)
                .or_insert_with(|| CachedRow::new(self, chat, identity));
            entry.update(self, chat, show_status);
            if entry.row.parent().is_none() || entry.row.index() != position as i32 {
                if entry.row.parent().is_some() {
                    page.list.remove(&entry.row);
                }
                page.list.insert(&entry.row, position as i32);
            }
            if chat.id == state.active && !entry.row.is_selected() {
                page.list.select_row(Some(&entry.row));
            }
            if order.len() > 0 && started.elapsed() >= Duration::from_millis(4) {
                let weak = Rc::downgrade(self);
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.fill_chat_list(serial, show_status, order);
                    }
                });
                return;
            }
        }
    }

    fn show_chat_list_page(&self, page: gtk::Widget, direction: Option<bool>, serial: u32) {
        self.chat_stack.set_transition_type(match direction {
            Some(true) => gtk::StackTransitionType::SlideLeft,
            Some(false) => gtk::StackTransitionType::SlideRight,
            None => gtk::StackTransitionType::None,
        });
        self.chat_stack
            .add_named(&page, Some(&format!("list-{serial}")));
        self.chat_stack.set_visible_child(&page);
        if !self.chat_stack.is_transition_running() {
            let pages = self.chat_stack.pages();
            for i in (0..pages.n_items()).rev() {
                if let Some(page) = pages.item(i).and_downcast::<gtk::StackPage>() {
                    if Some(page.child()) != self.chat_stack.visible_child() {
                        self.chat_stack.remove(&page.child());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::gio;

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn large_sidebar_yields_reuses_rows_and_cancels_stale_fills() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramDesktop.ListFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        ui.window.set_default_size(1100, 660);
        ui.window.present();
        let mut state = State::live("owner@fixture.invalid", vec![]);
        for i in 0..500 {
            state.chat_for(&format!("peer{i}@fixture.invalid"));
        }
        let count = state.filtered_indices("").len();
        let selected = "peer1@fixture.invalid";
        state.active = selected.into();
        ui.state.replace(state);
        let context = glib::MainContext::default();
        let wait = |ready: &dyn Fn() -> bool| {
            let start = Instant::now();
            let mut max_gap = Duration::ZERO;
            while !ready() {
                let before = Instant::now();
                context.iteration(false);
                max_gap = max_gap.max(before.elapsed());
                assert!(start.elapsed() < Duration::from_secs(8));
            }
            assert!(
                max_gap < Duration::from_millis(400),
                "GTK stalled for {max_gap:?}"
            );
            max_gap
        };
        let start = Instant::now();
        ui.refresh_chats(None);
        let first = start.elapsed();
        assert!(first < Duration::from_millis(400));
        assert!(ui.chat_list.borrow().as_ref().unwrap().rows.len() < count);
        let max_gap = wait(&|| {
            ui.chat_list
                .borrow()
                .as_ref()
                .is_some_and(|p| p.rows.len() == count)
        });
        let initial = start.elapsed();
        let row = || {
            ui.chat_list.borrow().as_ref().unwrap().rows[selected]
                .row
                .clone()
        };
        let original = row();
        assert!(original.is_selected());
        ui.state.borrow_mut().current_mut().draft = "a change".into();
        let start = Instant::now();
        ui.refresh_chats(None);
        wait(&|| row().preview() == "Draft: a change");
        assert_eq!(row(), original);
        assert!(start.elapsed() < Duration::from_millis(400));
        eprintln!(
            "Sidebar {count}: first rows={first:?}, full={initial:?}, longest iteration={max_gap:?}, draft={:?}",
            start.elapsed()
        );
        // Narrow a search during a new, incomplete list. No idle continuation
        // from the previous request may repopulate the filtered view.
        ui.refresh_chats(Some(true));
        ui.search.set_text(selected);
        ui.refresh_chats(None);
        let stop = Instant::now() + Duration::from_millis(300);
        wait(&|| Instant::now() >= stop);
        assert_eq!(ui.chat_list.borrow().as_ref().unwrap().rows.len(), 1);
        assert!(row().is_selected());
        let old_account = row();
        ui.generation.set(ui.generation.get() + 1);
        ui.refresh_chats(None);
        assert_ne!(row(), old_account);
        ui.window.close();
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn resizing_with_media_open_keeps_compact_navigation() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramDesktop.CompactResizeTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let css = gtk::CssProvider::new();
        css.load_from_path(crate::widgets::asset("style.css"));
        gtk::style_context_add_provider_for_display(
            &gtk::gdk::Display::default().unwrap(),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let ui = Ui::new(&app, true);
        ui.window.present();
        let context = glib::MainContext::default();
        let settle = || {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(450) {
                context.iteration(false);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        settle();
        ui.toggle_media();
        let mira = ui
            .state
            .borrow()
            .chats
            .iter()
            .find(|c| c.name == "Mira")
            .unwrap()
            .id
            .clone();
        ui.select_chat(&mira);
        let resize = crate::resize_probe::ResizeProbe::new(&ui.window);
        for width in [1920, 960, 460, 1380] {
            resize.resize_to(width, 720);
            settle();
            assert_eq!(ui.split.is_collapsed(), width < 760);
            assert_eq!(ui.utility.is_collapsed(), width < 1240);
            if width == 460 {
                assert!(ui.toast.measure(gtk::Orientation::Horizontal, -1).0 <= ui.window.width());
            }
        }
        resize.verify(4);
        ui.window.close();
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn archive_burst_keeps_the_main_loop_moving() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramDesktop.ArchiveBurstFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let (startup, root) = Startup::disk_fixture();
        let ui = Ui::from_startup(true, Ui::new_window(&app), startup);
        let owner = "owner@fixture.invalid";
        let peer = "archive@fixture.invalid";
        let active = "reading@fixture.invalid";
        ui.store
            .save_account(&Account {
                jid: owner.into(),
                host: String::new(),
                port: 5222,
                direct_tls: false,
            })
            .unwrap();
        let mut state = State::live(owner, vec![]);
        state.active = state.chat_for(active).id.clone();
        let index = state.chats.len();
        state.chat_for(peer);
        for n in 0..100 {
            state.chat_for(&format!("peer{n}@fixture.invalid"));
        }
        ui.store.save(&state).unwrap();
        ui.activate_state(ui.store.load_windowed(owner));
        ui.window.set_default_size(1100, 660);
        ui.window.present();
        let context = glib::MainContext::default();
        let settling = Instant::now();
        while settling.elapsed() < Duration::from_millis(650) {
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(ui.state.borrow().chats[index].jid, peer);
        let generation = ui.generation.get();
        let count = 500usize;
        let message = |n: usize| {
            let id = format!("archive-{n:04}");
            BackendEvent::Message {
                peer: peer.into(),
                message: Message {
                    id: id.clone(),
                    wire_id: id.clone(),
                    aliases: vec![format!("wire:{id}")],
                    timestamp: format!("2026-12-01T10:{:02}:{:02}Z", n / 60, n % 60),
                    sender: peer.into(),
                    text: format!("History {n}"),
                    kind: "text".into(),
                    ..Default::default()
                },
                historical: true,
                receipt_to: None,
            }
        };
        // A late event from the previous connection must not leak into this page.
        ui.event_tx
            .send((generation.wrapping_sub(1), owner.into(), message(count)))
            .unwrap();
        let start = Instant::now();
        for n in 0..count {
            ui.event_tx
                .send((generation, owner.into(), message(n)))
                .unwrap();
        }
        let mut gap = Duration::ZERO;
        let mut first = None;
        let resize = crate::resize_probe::ResizeProbe::new(&ui.window);
        let target = format!("archive-{:04}", count - 1);
        loop {
            let before = Instant::now();
            context.iteration(false);
            gap = gap.max(before.elapsed());
            if let Some(latest) = ui.state.borrow().chats[index].latest.as_ref() {
                if first.is_none() {
                    first = Some(start.elapsed());
                    resize.resize_to(810, 550);
                }
                if latest.id == target {
                    break;
                }
            }
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_micros(500));
        }
        eprintln!(
            "Archive burst: {count} in {:?}, first={first:?}, longest iteration={gap:?}",
            start.elapsed()
        );
        resize.verify(1);
        assert!(first.unwrap() < Duration::from_millis(400));
        assert!(gap < Duration::from_millis(400));
        assert_eq!(ui.store.history(owner, peer, None, 1000).len(), count);
        assert!(ui.state.borrow().chats[index].messages.is_empty());
        assert_eq!(ui.state.borrow().current().jid, active);
        // Keep accepting archive events during an independent write. The
        // window must still paint, and none of these rows may be lost.
        let writer = rusqlite::Connection::open(root.join("history.sqlite3")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let blocked = Instant::now();
        let mut worst = Duration::ZERO;
        let mut second_requested = false;
        for n in count..count + 10 {
            ui.event_tx
                .send((generation, owner.into(), message(n)))
                .unwrap();
        }
        resize.resize_to(1100, 660);
        while blocked.elapsed() < Duration::from_millis(750) {
            let before = Instant::now();
            context.iteration(false);
            worst = worst.max(before.elapsed());
            if !second_requested
                && resize.painted() == 2
                && blocked.elapsed() > Duration::from_millis(150)
            {
                second_requested = true;
                resize.resize_to(830, 590);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            ui.deferred_history
                .borrow()
                .as_ref()
                .is_some_and(|held| held.progress.is_some())
        );
        assert_eq!(resize.painted(), 3);
        assert_eq!(ui.store.history(owner, peer, None, 1000).len(), count);
        let timeout: u32 = ui
            .store
            .db
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(timeout, 250);
        writer.execute_batch("ROLLBACK").unwrap();
        drop(writer);
        let target = format!("archive-{:04}", count + 9);
        while ui.state.borrow().chats[index].latest.as_ref().unwrap().id != target {
            assert!(blocked.elapsed() < Duration::from_secs(8));
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
        let stored = ui.store.history(owner, peer, None, 1000);
        eprintln!(
            "Busy archive: longest iteration={worst:?}, stored={}",
            stored.len()
        );
        resize.verify(3);
        assert_eq!(stored.len(), count + 10);
        assert!(ui.deferred_history.borrow().is_none());
        assert!(worst < Duration::from_millis(400));
        // A pending event belongs to the old connection even if the next
        // connection uses the same account. It must not block a new one.
        let writer = rusqlite::Connection::open(root.join("history.sqlite3")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        ui.event_tx
            .send((generation, owner.into(), message(count + 10)))
            .unwrap();
        assert!(!ui.drain_backend_slice());
        assert!(ui.deferred_history.borrow().is_some());
        ui.generation.set(generation + 1);
        assert!(!ui.drain_backend_slice());
        assert!(ui.deferred_history.borrow().is_none());
        writer.execute_batch("ROLLBACK").unwrap();
        drop(writer);
        assert_eq!(ui.store.history(owner, peer, None, 1000).len(), count + 10);
        ui.window.close();
        drop(resize);
        drop(ui);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn switching_while_a_writer_is_busy_keeps_the_latest_selection_and_draft() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramDesktop.BusyFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let owner = "owner@fixture.invalid";
        let a = "first@fixture.invalid";
        let b = "second@fixture.invalid";
        let c = "third@fixture.invalid";
        let (mut startup, root) = Startup::disk_fixture();
        let path = root.join("history.sqlite3");
        startup
            .store
            .save_account(&Account {
                jid: owner.into(),
                host: String::new(),
                port: 5222,
                direct_tls: false,
            })
            .unwrap();
        startup.state = State::live(owner, vec![]);
        for peer in [a, b, c] {
            startup.state.chat_for(peer);
        }
        startup.state.active = a.into();
        startup.store.save(&startup.state).unwrap();
        let ui = Ui::from_startup(true, Ui::new_window(&app), startup);
        ui.window.present();
        let context = glib::MainContext::default();
        let settle = |millis| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(millis) {
                context.iteration(false);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        settle(250);
        let lock = rusqlite::Connection::open(&path).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        ui.composer.buffer().set_text("first draft");
        let start = Instant::now();
        ui.select_chat(b);
        let first = start.elapsed();
        assert_eq!(ui.state.borrow().active, b);
        ui.composer.buffer().set_text("second draft");
        let start = Instant::now();
        ui.select_chat(c);
        let second = start.elapsed();
        assert_eq!(ui.state.borrow().active, c);
        eprintln!("Busy writer: first switch={first:?}, second={second:?}");
        settle(200);
        lock.execute_batch("ROLLBACK").unwrap();
        drop(lock);
        settle(700);
        let active = ui.store.pref(&format!("active-chat:{owner}"), "");
        let saved = ui.store.load_windowed(owner);
        let draft = |peer| {
            saved
                .chats
                .iter()
                .find(|chat| chat.jid == peer)
                .unwrap()
                .draft
                .clone()
        };
        ui.window.close();
        drop(ui);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(first.max(second) < Duration::from_millis(400));
        assert_eq!(active, c);
        assert_eq!(draft(a), "first draft");
        assert_eq!(draft(b), "second draft");
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn broad_contact_search_yields_and_discards_obsolete_results() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramDesktop.ContactSearchFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        let chats = (0..1500)
            .map(|i| {
                let jid = format!("person-{i:04}@fixture.invalid");
                Chat {
                    id: jid.clone(),
                    name: jid.clone(),
                    jid,
                    ..Default::default()
                }
            })
            .collect();
        ui.state
            .replace(State::live("owner@fixture.invalid", chats));
        ui.pages.set_visible_child_name("search");
        ui.window.present();
        ui.search.set_text("person-");
        let start = Instant::now();
        ui.search_results();
        let first = start.elapsed();
        let first_count = ui.search_page.observe_children().n_items();
        ui.search.set_text("person-1499");
        let start = Instant::now();
        ui.search_results();
        let next = start.elapsed();
        eprintln!("Broad search: {first:?}, initial children={first_count}, replacement={next:?}");
        let context = glib::MainContext::default();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(450) {
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(first.max(next) < Duration::from_millis(400));
        assert!(first_count > 0 && first_count < 1500);
        let results = ui.search_page.observe_children();
        assert_eq!(results.n_items(), 1);
        let row = results
            .item(0)
            .unwrap()
            .downcast::<adw::ActionRow>()
            .unwrap();
        assert_eq!(row.title().as_str(), "person-1499@fixture.invalid");
        ui.window.close();
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn roster_import_repaints_while_contacts_are_arriving() {
        use crate::contact_access::{Item, RosterUpdate};
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramDesktop.RosterResizeTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let owner = "owner@fixture.invalid";
        let (mut startup, root) = Startup::disk_fixture();
        startup
            .store
            .save_account(&Account {
                jid: owner.into(),
                host: String::new(),
                port: 5222,
                direct_tls: false,
            })
            .unwrap();
        let mut state = State::live(owner, vec![]);
        let peer = "remember@fixture.invalid";
        state.chat_for(peer).contact = true;
        state.active = peer.into();
        state.current_mut().draft = "Keep this draft".into();
        startup.store.save(&state).unwrap();
        startup.state = state;
        let ui = Ui::from_startup(true, Ui::new_window(&app), startup);
        ui.window.set_default_size(1100, 720);
        ui.window.present();
        let context = glib::MainContext::default();
        let settle = Instant::now();
        while settle.elapsed() < Duration::from_millis(300) {
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
        let resize = crate::resize_probe::ResizeProbe::new(&ui.window);
        // Simulate a writer whose metadata is newer than the visible chat.
        let mut newer = ui.state.borrow().current().clone();
        newer.draft = "Newer draft on disk".into();
        newer.unread = 27;
        ui.store.save_chat_metadata(owner, &newer).unwrap();
        let count = 6000;
        let update = RosterUpdate {
            full: true,
            items: (0..count)
                .map(|i| Item {
                    jid: format!("peer{i}@fixture.invalid"),
                    name: format!("Contact {i}"),
                    subscription: "both".into(),
                    ..Default::default()
                })
                .collect(),
        };
        let start = Instant::now();
        resize.resize_to(810, 570);
        ui.backend_event(
            ui.generation.get(),
            owner,
            BackendEvent::Roster(update.clone()),
        );
        let initial = start.elapsed();
        while resize.painted() < 1 && start.elapsed() < Duration::from_secs(8) {
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
        let second = Instant::now();
        resize.resize_to(1120, 740);
        ui.backend_event(ui.generation.get(), owner, BackendEvent::Roster(update));
        let replay = second.elapsed();
        while resize.painted() < 2 && second.elapsed() < Duration::from_secs(8) {
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
        eprintln!("Roster {count}: first event={initial:?}, repeated event={replay:?}");
        resize.verify(2);
        let state = ui.state.borrow();
        assert_eq!(state.chats.len(), count + 2);
        assert!(state.chats.last().unwrap().contact);
        assert!(!state.current().contact);
        assert_eq!(state.current().draft, "Keep this draft");
        let read_back = |chat: &Chat| {
            let row: String = ui
                .store
                .db
                .query_row(
                    "SELECT body FROM chats WHERE account=? AND peer=?",
                    [owner, chat.jid.as_str()],
                    |row| row.get(0),
                )
                .unwrap();
            serde_json::from_str::<Chat>(&row).unwrap()
        };
        let fresh = state.chats.last().unwrap();
        assert_eq!(
            serde_json::to_value(read_back(fresh)).unwrap(),
            serde_json::to_value(fresh).unwrap(),
        );
        let previous = read_back(state.current());
        assert!(!previous.contact);
        assert_eq!(previous.draft, newer.draft);
        assert_eq!(previous.unread, newer.unread);
        drop(state);
        let stored: i64 = ui
            .store
            .db
            .query_row(
                "SELECT count(*) FROM chats WHERE account=? AND json_extract(body, '$.contact')=1",
                [owner],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, count as i64);
        ui.window.close();
        drop(resize);
        drop(ui);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
