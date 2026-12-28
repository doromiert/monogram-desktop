//! Account-scoped live stories; network and persistence stay outside GTK callbacks.
use crate::{model::Story, protocol::Command, ui::Ui};
use adw::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, atomic::Ordering};
#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    id: String,
    draft: crate::model::UploadDraft,
    caption: String,
    entry: Option<crate::stories::Entry>,
}

pub(crate) fn is_active(story: &Story, now: i64) -> bool {
    story.url.is_empty() || now.saturating_sub(story.published) < crate::stories::LIFETIME
}

fn owner_key(story: &Story) -> &str {
    if story.jid.is_empty() { &story.owner } else { &story.jid }
}
fn preview(
    path: &std::path::Path,
    cancel: &gio::Cancellable,
) -> Result<gtk::gdk::Texture, &'static str> {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "webm"))
    {
        let frame = crate::image_loader::encode_video_preview(path, cancel, 5000)?;
        return gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(frame.bytes))
            .map_err(|_| "Video preview unavailable");
    }
    let file = std::fs::File::open(path).map_err(|_| "Story file unavailable")?;
    if file.metadata().map_err(|_| "Story file unavailable")?.len() > crate::file_share::MAX {
        return Err("Story file is too large");
    }
    let mut decoder =
        crate::image_loader::Decoder::open(crate::downloads::VerifiedFile(file), cancel)?;
    Ok(decoder.frame(640)?.texture)
}

#[cfg(test)]
mod native_tests {
    use super::*;
    fn wait(mut ready: impl FnMut() -> bool) {
        let context = glib::MainContext::default();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < end {
            for _ in 0..50 {
                if !context.pending() {
                    break;
                }
                context.iteration(false);
            }
            if ready() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(ready(), "story UI did not settle");
    }
    fn button(root: &gtk::Widget, label: &str) -> Option<gtk::Button> {
        if let Some(button) = root.downcast_ref::<gtk::Button>()
            && button.label().as_deref() == Some(label) {
            return Some(button.clone());
        }
        let mut child = root.first_child();
        while let Some(w) = child {
            child = w.next_sibling();
            if let Some(found) = button(&w, label) {
                return Some(found);
            }
        }
        None
    }

    fn tooltip_button(root: &gtk::Widget, tooltip: &str) -> Option<gtk::Button> {
        if let Some(button) = root.downcast_ref::<gtk::Button>()
            && button.tooltip_text().as_deref() == Some(tooltip) {
            return Some(button.clone());
        }
        let mut child = root.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if let Some(found) = tooltip_button(&widget, tooltip) {
                return Some(found);
            }
        }
        None
    }

    #[gtk::test]
    #[ignore = "requires private GTK display and D-Bus"]
    fn stories_menu_keeps_posting_available_after_the_last_story_expires() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramStoriesHubFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        let owner = "stories-hub@example.invalid";
        ui.state.borrow_mut().account = owner.into();
        ui.state.borrow_mut().stories = vec![Story {
            owner: "You".into(), jid: owner.into(), id: "expired".into(), own: true,
            url: "https://example.invalid/expired.png".into(), mime: "image/png".into(),
            published: chrono::Utc::now().timestamp_millis()-crate::stories::LIFETIME-1,
            ..Default::default()
        }];
        ui.refresh_stories();
        assert!(
            ui.story_strip.is_ancestor(&ui.sidebar_scroll),
            "live story tiles should be visible in the main sidebar"
        );
        let sidebar_add = tooltip_button(ui.story_strip.upcast_ref(), "Add Story").unwrap();
        assert!(
            sidebar_add.child().unwrap().is::<crate::components::StoryAvatar>(),
            "the compact sidebar uses the previous own-avatar/add-badge tile, not the hub's plus circle"
        );
        ui.search_toggle.set_active(true);
        ui.window.present();
        gtk::prelude::WidgetExt::activate_action(&ui.window, "win.stories", None).unwrap();
        let dialog = ui.dialogs.borrow().iter().find(|dialog|dialog.title()=="Stories").cloned()
            .expect("the Stories menu must open a hub even when no active stories remain");
        let add = tooltip_button(dialog.upcast_ref(), "Add Story")
            .expect("the empty own-story tile always offers posting");
        assert!(add.is_sensitive());
        assert!(
            ui.story_strip.is_ancestor(&ui.sidebar_scroll),
            "opening the Stories hub must not remove the sidebar story strip"
        );
        assert!(
            !ui.stories.is_ancestor(&ui.sidebar_scroll),
            "the separate hub grid stays outside the sidebar"
        );
        let pending = Pending {
            id: "recoverable".into(),
            draft: crate::model::UploadDraft {
                uri: "file:///missing-story.png".into(), name: "story.png".into(),
                error: None, sticker: false, voice: false, local_sticker: None,
            },
            caption: "Recover this draft".into(), entry: None,
        };
        ui.store.set_pref(&format!("story-pending:{owner}"), &serde_json::to_string(&pending).unwrap()).unwrap();
        add.emit_clicked();
        wait(||ui.dialogs.borrow().iter().any(|dialog|dialog.title()=="New Story"));
        assert!(ui.active_story.borrow().is_none(), "an expired own story must not open instead");
        let dialogs = ui.dialogs.borrow().clone();
        for dialog in dialogs { dialog.force_close(); }
        ui.window.close();
    }

    #[gtk::test]
    #[ignore = "requires private GTK display and D-Bus"]
    fn stories_hub_expires_contacts_keeps_the_own_tile_and_reopens() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramStoriesExpiryFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        ui.state.borrow_mut().account = "expiry@example.invalid".into();
        ui.state.borrow_mut().stories = vec![Story {
            owner: "Rabbit Disabler 8000".into(), jid: "friend@example.invalid".into(),
            id: "expires-soon".into(), url: "https://example.invalid/story.png".into(),
            mime: "image/png".into(),
            published: chrono::Utc::now().timestamp_millis()-crate::stories::LIFETIME+1200,
            ..Default::default()
        }];
        ui.window.present();
        ui.show_stories();
        let dialog = ui.stories_dialog.borrow().as_ref().unwrap().clone();
        let first = ui.stories.first_child().unwrap();
        assert!(first.next_sibling().is_some(), "the active contact has a tile");
        wait(||ui.stories.first_child().unwrap().next_sibling().is_none());
        assert!(tooltip_button(dialog.upcast_ref(), "Add Story").is_some(), "expiry leaves posting available");
        let history = tooltip_button(dialog.upcast_ref(), "Story History").unwrap();
        history.emit_clicked();
        wait(||ui.dialogs.borrow().iter().any(|dialog|dialog.title()=="Story History"));
        let dialogs = ui.dialogs.borrow().clone();
        for dialog in dialogs { dialog.force_close(); }
        ui.show_stories();
        let reopened = ui.stories_dialog.borrow().as_ref().unwrap().clone();
        assert_ne!(dialog, reopened);
        assert!(ui.stories.parent().is_some(), "the grid reattaches to the reopened dialog");
        reopened.force_close();
        ui.window.close();
    }

    #[gtk::test]
    #[ignore = "requires private GTK display and D-Bus"]
    fn stories_hub_own_avatar_views_and_its_badge_posts_separately() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramStoriesBadgeFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        let owner = "own-stories@example.invalid";
        ui.state.borrow_mut().account = owner.into();
        ui.state.borrow_mut().stories = vec![
            Story { owner: "You".into(), jid: owner.into(), id: "own".into(), own: true, asset: "avatar.png".into(), ..Default::default() },
            Story { owner: "Contact (You)\u{202e}".into(), jid: "friend@example.invalid".into(), id: "contact".into(), asset: "avatar.png".into(), ..Default::default() },
        ];
        let pending = Pending {
            id: "add-another".into(),
            draft: crate::model::UploadDraft {
                uri: "file:///missing-story.png".into(), name: "story.png".into(),
                error: None, sticker: false, voice: false, local_sticker: None,
            },
            caption: String::new(), entry: None,
        };
        ui.store.set_pref(&format!("story-pending:{owner}"), &serde_json::to_string(&pending).unwrap()).unwrap();
        ui.window.present();
        ui.show_stories();
        let dialog = ui.stories_dialog.borrow().as_ref().unwrap().clone();
        let view = tooltip_button(dialog.upcast_ref(), "View Your Story").unwrap();
        let add = tooltip_button(dialog.upcast_ref(), "Add Story").unwrap();
        assert_ne!(view, add);
        assert!(!add.is_ancestor(&view), "the add button is not nested inside the view button");
        assert!(tooltip_button(dialog.upcast_ref(), "View Contact [You]").is_some(), "remote captions are sanitized");
        view.emit_clicked();
        wait(||ui.stories_dialog.borrow().is_none());
        assert!(ui.active_story.borrow().is_some(), "avatar opens the existing story");
        ui.active_story.borrow().as_ref().unwrap().pause.set_active(true);
        let viewer = ui.active_story.borrow().clone().unwrap();
        viewer.close();
        wait(||ui.active_story.borrow().is_none());
        ui.show_stories();
        let dialog = ui.stories_dialog.borrow().as_ref().unwrap().clone();
        tooltip_button(dialog.upcast_ref(), "Add Story").unwrap().emit_clicked();
        wait(||ui.dialogs.borrow().iter().any(|dialog|dialog.title()=="New Story"));
        assert!(ui.active_story.borrow().is_none(), "the badge adds instead of opening the old story");
        let dialogs = ui.dialogs.borrow().clone();
        for dialog in dialogs { dialog.force_close(); }
        ui.window.close();
    }

    #[gtk::test]
    #[ignore = "requires private GTK display and D-Bus"]
    fn story_notification_fetches_all_items_for_only_the_publisher() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramStoriesNotificationFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        let owner = "alice@example.invalid";
        let peer = "bob@example.invalid";
        ui.store.save_account(&crate::model::Account {
            jid: owner.into(),
            host: String::new(),
            port: 5222,
            direct_tls: false,
        }).unwrap();
        ui.activate_state(crate::model::State::live(owner, vec![]));
        ui.online.set(true);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        ui.session.replace(Some(crate::protocol::Session::fixture_channel(tx)));
        ui.refresh_live_stories(Some(peer.into()));
        let mut reply = None;
        wait(|| {
            while let Ok(command) = rx.try_recv() {
                if let Command::StoriesFetch { peer: requested, reply: sender } = command {
                    assert_eq!(requested, peer);
                    reply = Some(sender);
                    return true;
                }
            }
            false
        });
        let now = chrono::Utc::now().timestamp_millis();
        reply.unwrap().send(Ok(vec![
            crate::stories::Entry {
                id: "first".into(), owner: peer.into(),
                url: "https://cdn.example/first.jpg".into(), mime: "image/jpeg".into(),
                caption: "First".into(), published: now - 1000,
            },
            crate::stories::Entry {
                id: "second".into(), owner: peer.into(),
                url: "https://cdn.example/second.jpg".into(), mime: "image/jpeg".into(),
                caption: "Second".into(), published: now,
            },
        ])).unwrap();
        wait(|| ui.store.stories_cache(owner, chrono::Utc::now().timestamp_millis())
            .unwrap().iter().filter(|entry| entry.owner == peer).count() == 2);
        assert_eq!(ui.state.borrow().stories.iter().filter(|story| story.jid == peer).count(), 2);
        ui.window.close();
    }

    #[gtk::test]
    #[ignore = "requires private GTK display and D-Bus"]
    fn stories_hub_wraps_at_narrow_widths_and_large_text() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramStoriesLayoutFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        let owner = "layout@example.invalid";
        let css = gtk::CssProvider::new();
        css.load_from_path(crate::widgets::asset("style.css"));
        gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        ui.state.borrow_mut().account = owner.into();
        let mut stories = Vec::new();
        for (jid, name) in [(owner, "You"), ("one@example.invalid", "Rabbit Disabler 8000"), ("two@example.invalid", "Очень длинное имя пользователя")] {
            for index in 0..3 {
                stories.push(Story {
                    owner: name.into(), jid: jid.into(), id: format!("{jid}-{index}"),
                    asset: "avatar.png".into(), seen: index==0, own: jid==owner,
                    ..Default::default()
                });
            }
        }
        ui.state.borrow_mut().stories = stories;
        ui.window.set_default_size(800, 600);
        ui.window.present();
        ui.show_stories();
        let dialog = ui.stories_dialog.borrow().as_ref().unwrap().clone();
        wait(||ui.stories.width()>0);
        assert!(ui.story_strip.first_child().is_some(), "stories remain visible above the sidebar chat list");
        assert_eq!(ui.story_peek.observe_children().n_items(), 3, "the scrolled-header peek contains active story avatars");
        let sidebar_avatar = tooltip_button(ui.story_strip.upcast_ref(), "View Your Story")
            .unwrap().child().unwrap();
        fn avatar_size(root: &gtk::Widget) -> Option<i32> {
            if let Some(avatar) = root.downcast_ref::<adw::Avatar>() {
                return Some(avatar.size());
            }
            let mut child = root.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                if let Some(size) = avatar_size(&widget) { return Some(size); }
            }
            None
        }
        assert_eq!(avatar_size(&sidebar_avatar), Some(44), "keep the previous sidebar avatar size");
        assert_eq!(ui.story_strip.first_child().unwrap().width_request(), -1,
            "sidebar tiles must not inherit the hub's fixed 112px width");
        let avatar = tooltip_button(dialog.upcast_ref(), "View Your Story").unwrap().child().unwrap();
        let overlay = avatar.first_child().unwrap();
        let mut child = overlay.first_child();
        let mut ring = None;
        while let Some(widget) = child {
            child = widget.next_sibling();
            if widget.is::<gtk::DrawingArea>() { ring = Some(widget); break; }
        }
        let ring = ring.unwrap();
        assert!(ring.is_visible() && ring.width()>=64 && ring.height()>=64,
            "segmented rings must be allocated around the avatar: {}×{}", ring.width(), ring.height());
        // Optional captures are real widget snapshots, not a mock-up.
        if let Some(directory) = std::env::var_os("MONOGRAM_STORIES_SCREENSHOT_DIR") {
            let directory = std::path::PathBuf::from(directory);
            let manager = adw::StyleManager::default();
            let old = manager.color_scheme();
            for (name, scheme) in [("light", adw::ColorScheme::ForceLight), ("dark", adw::ColorScheme::ForceDark)] {
                manager.set_color_scheme(scheme);
                let until = std::time::Instant::now()+std::time::Duration::from_millis(300);
                wait(|| {
                    glib::MainContext::default().iteration(false);
                    std::time::Instant::now()>=until
                });
                let content = dialog.clone().upcast::<gtk::Widget>();
                wait(|| {
                    let snapshot = gtk::Snapshot::new();
                    gtk::WidgetPaintable::new(Some(&content)).snapshot(&snapshot, content.width() as f64, content.height() as f64);
                    snapshot.to_node().is_some()
                });
                crate::native_input::capture(&content, directory.join(format!("stories-hub-{name}.png")));
            }
            manager.set_color_scheme(old);
        }
        let settings = gtk::Settings::default().unwrap();
        let old_font = settings.property::<String>("gtk-font-name");
        settings.set_property("gtk-font-name", "Sans 22");
        dialog.set_content_width(320);
        wait(|| {
            let first = ui.stories.first_child().unwrap();
            let last = ui.stories.last_child().unwrap();
            first.compute_bounds(&ui.stories).zip(last.compute_bounds(&ui.stories))
                .is_some_and(|(first,last)|last.y()>first.y())
        });
        let mut tile = ui.stories.first_child();
        while let Some(widget) = tile {
            let bounds = widget.compute_bounds(&ui.stories).unwrap();
            assert!(bounds.x()>=0. && bounds.x()+bounds.width()<=ui.stories.width() as f32+1.,
                "large text wraps tiles instead of clipping them horizontally");
            tile = widget.next_sibling();
        }
        settings.set_property("gtk-font-name", old_font);
        gtk::style_context_remove_provider_for_display(&gtk::gdk::Display::default().unwrap(), &css);
        dialog.force_close();
        ui.window.close();
    }

    #[test]
    #[ignore = "requires private GTK display and D-Bus"]
    fn prepared_story_posts_without_external_io_and_close_cancels_pending_publication() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramStoriesFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        let owner = "alice@example.invalid";
        ui.store
            .save_account(&crate::model::Account {
                jid: owner.into(),
                host: String::new(),
                port: 5222,
                direct_tls: false,
            })
            .unwrap();
        ui.activate_state(crate::model::State::live(owner, vec![]));
        ui.online.set(true);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        ui.session
            .replace(Some(crate::protocol::Session::fixture_channel(tx)));
        ui.window.present();
        let make = |id: &str| {
            let entry = crate::stories::Entry {
                id: id.into(),
                owner: owner.into(),
                url: "https://example.invalid/story.png".into(),
                mime: "image/png".into(),
                caption: "Native story".into(),
                published: chrono::Utc::now().timestamp_millis(),
            };
            Pending {
                id: id.into(),
                draft: crate::model::UploadDraft {
                    uri: "file:///missing-story-fixture.png".into(),
                    name: "story.png".into(),
                    error: None,
                    sticker: false,
                    voice: false,
                    local_sticker: None,
                },
                caption: entry.caption.clone(),
                entry: Some(entry),
            }
        };
        ui.story_editor(make("published"));
        let dialog = ui.dialogs.borrow().last().unwrap().clone();
        wait(|| button(&dialog.clone().upcast(), "Retry Posting").is_some());
        let post = button(&dialog.clone().upcast(), "Retry Posting").unwrap();
        let start = std::time::Instant::now();
        post.emit_clicked();
        assert!(!post.is_sensitive());
        assert!(start.elapsed() < std::time::Duration::from_millis(400));
        let mut published = None;
        wait(|| {
            while let Ok(command) = rx.try_recv() {
                if let Command::StoryPublish { entry, reply } = command {
                    published = Some(entry.clone());
                    reply.send(Ok(entry)).unwrap();
                    return true;
                }
            }
            false
        });
        wait(|| {
            ui.store
                .stories_cache(owner, chrono::Utc::now().timestamp_millis())
                .unwrap()
                .len()
                == 1
        });
        assert_eq!(published.unwrap().caption, "Native story");
        wait(|| ui.dialogs.borrow().is_empty());
        ui.story_editor(make("cancelled"));
        let dialog = ui.dialogs.borrow().last().unwrap().clone();
        let post = button(&dialog.clone().upcast(), "Retry Posting").unwrap();
        post.emit_clicked();
        let mut pending = None;
        wait(|| {
            while let Ok(command) = rx.try_recv() {
                if let Command::StoryPublish { reply, .. } = command {
                    pending = Some(reply);
                    return true;
                }
            }
            false
        });
        dialog.close();
        wait(|| pending.as_ref().unwrap().is_closed());
        assert_eq!(
            ui.store
                .stories_cache(owner, chrono::Utc::now().timestamp_millis())
                .unwrap()
                .len(),
            1
        );
        assert!(
            !ui.store
                .pref(&format!("story-pending:{owner}"), "")
                .is_empty(),
            "cancelled draft stays recoverable"
        );
        ui.window.close();
    }
}
impl Ui {
    pub(crate) fn update_story_header(&self) {
        self.sidebar_titles.set_visible_child_name(
            if self.story_strip.is_visible()
                && self.sidebar_scroll.vadjustment().value() >= 80.
                && self.story_peek.first_child().is_some()
            {
                "stories"
            } else {
                "title"
            },
        );
    }

    pub fn show_stories(self: &Rc<Self>) {
        let existing = self.stories_dialog.borrow().clone();
        if let Some(dialog) = existing {
            dialog.present(Some(&self.window));
            return;
        }
        self.refresh_stories();
        crate::widgets::margins(&self.stories, 24);
        let scroller = crate::widgets::scroll(&self.stories);
        scroller.set_vexpand(true);
        let (dialog, header) = self.dialog("Stories", &scroller, 520, 400);
        let history = crate::widgets::icon_button("document-open-recent-symbolic", "Story History");
        history.update_property(&[gtk::accessible::Property::Label("Story History")]);
        header.pack_end(&history);
        let weak = Rc::downgrade(self);
        history.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.dismiss_stories();
                ui.show_story_history();
            }
        });
        self.stories_dialog.replace(Some(dialog.clone()));
        let weak = Rc::downgrade(self);
        dialog.connect_closed(move |dialog| {
            // Release the reusable grid before a later invocation creates another dialog.
            scroller.set_child(None::<&gtk::Widget>);
            if let Some(ui) = weak.upgrade()
                && ui.stories_dialog.borrow().as_ref() == Some(dialog) {
                ui.stories_dialog.borrow_mut().take();
            }
        });
        if let Some(tile) = self.stories.first_child() {
            tile.child_focus(gtk::DirectionType::TabForward);
        }
    }

    fn dismiss_stories(&self) {
        let dialog = self.stories_dialog.borrow().clone();
        if let Some(dialog) = dialog { dialog.close(); }
    }

    fn story_tile(self: &Rc<Self>, key: &str, own_key: &str, active: &[Story], compact: bool) -> gtk::Box {
        use crate::widgets::{bx, label};
        let own = key == own_key;
        let stories: Vec<_> = active
            .iter()
            .filter(|story| owner_key(story) == key)
            .collect();
        let name = if own {
            "Your Story".to_owned()
        } else {
            crate::text_safety::display_nick(stories[0].owner.as_str(), false)
        };
        let content = bx(true, if compact { 4 } else { 6 });
        if !compact { content.set_width_request(112); }
        let button = gtk::Button::new();
        button.add_css_class("story-button");
        button.set_halign(gtk::Align::Center);
        let add_only = own && stories.is_empty();
        let tooltip = if add_only { "Add Story".to_owned() } else { format!("View {name}") };
        let unseen = stories.iter().filter(|story| !story.seen).count();
        let description = if add_only {
            tooltip.clone()
        } else {
            format!("{tooltip}: {} stories, {unseen} unseen", stories.len())
        };
        button.set_tooltip_text(Some(&tooltip));
        button.update_property(&[gtk::accessible::Property::Label(&description)]);
        if add_only && !compact {
            let plus = gtk::Image::from_icon_name("list-add-symbolic");
            plus.set_pixel_size(32);
            button.set_child(Some(&plus));
            button.set_size_request(88, 88);
            button.add_css_class("story-empty");
        } else {
            let who = crate::model::Chat {
                name: if own { "You".into() } else { name.clone() },
                jid: if self.state.borrow().account.is_empty() { String::new() } else { key.into() },
                color: "blue".into(),
                ..Default::default()
            };
            let icon = crate::components::StoryAvatar::new(&self.chat_avatar(&who, if compact { 44 } else { 64 }));
            if compact {
                icon.set_unseen(stories.iter().any(|story| !story.seen));
                if own {
                    icon.set_add_badge(true);
                    self.context_actions(&button, vec![
                        ("Add Story…".into(), "story-new".into()),
                        ("Story History".into(), "story-history".into()),
                    ]);
                }
            } else {
                icon.set_segments(&stories.iter().map(|story| !story.seen).collect::<Vec<_>>());
            }
            button.set_child(Some(&icon));
        }
        let weak = Rc::downgrade(self);
        let key = key.to_owned();
        button.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.dismiss_stories();
                if add_only { ui.new_story(); } else { ui.open_story(&key); }
            }
        });
        if own && !add_only && !compact {
            // Sibling buttons, not a button nested in the avatar's view button.
            let overlay = gtk::Overlay::builder()
                .child(&button)
                .halign(gtk::Align::Center)
                .build();
            let add = crate::widgets::icon_button("list-add-symbolic", "Add Story");
            add.remove_css_class("flat");
            add.add_css_class("circular");
            add.add_css_class("suggested-action");
            add.set_halign(gtk::Align::End);
            add.set_valign(gtk::Align::End);
            add.update_property(&[gtk::accessible::Property::Label("Add Story")]);
            let weak = Rc::downgrade(self);
            add.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.dismiss_stories();
                    ui.new_story();
                }
            });
            overlay.add_overlay(&add);
            content.append(&overlay);
        } else {
            content.append(&button);
        }
        let caption_name = if compact && own {
            if stories.is_empty() { "You" } else { "My Story" }
        } else {
            &name
        };
        let caption = label(caption_name, "caption");
        caption.set_max_width_chars(if compact { 8 } else { 12 });
        caption.set_ellipsize(gtk::pango::EllipsizeMode::End);
        caption.set_tooltip_text(Some(&name));
        content.append(&caption);
        content
    }

    pub fn refresh_stories(self: &Rc<Self>) {
        if let Some(timer) = self.stories_expiry.borrow_mut().take() { timer.remove(); }
        self.stories.remove_all();
        crate::widgets::clear(&self.story_strip);
        crate::widgets::clear(&self.story_peek);
        let now = chrono::Utc::now().timestamp_millis();
        let account = self.state.borrow().account.clone();
        let own_key = if account.is_empty() { "You" } else { &account };
        let active: Vec<_> = self.state.borrow().stories.iter()
            .filter(|story|is_active(story, now)).cloned().collect();
        let mut owners = vec![own_key.to_owned()];
        for story in &active {
            if !owners.iter().any(|key|key==owner_key(story)) {
                owners.push(owner_key(story).to_owned());
            }
        }
        for key in &owners {
            self.stories.append(&self.story_tile(key, own_key, &active, false));
            self.story_strip.append(&self.story_tile(key, own_key, &active, true));
        }
        for key in owners.iter().filter(|key| active.iter().any(|story| owner_key(story) == key.as_str())).take(3) {
            let story = active.iter().find(|story| owner_key(story) == key).unwrap();
            let own = key == own_key;
            let who = crate::model::Chat {
                name: if own { "You".into() } else { story.owner.clone() },
                jid: if account.is_empty() { String::new() } else { key.clone() },
                color: "blue".into(),
                ..Default::default()
            };
            let icon = crate::components::StoryAvatar::new(&self.chat_avatar(&who, 22));
            let unseen: Vec<_> = active
                .iter()
                .filter(|entry| owner_key(entry) == key)
                .map(|entry| !entry.seen)
                .collect();
            icon.set_segments(&unseen);
            self.story_peek.append(&icon);
        }
        self.update_story_header();
        // Expiry must update an already-open hub without waiting for another server event.
        if let Some(deadline) = active.iter().filter(|story|!story.url.is_empty())
            .map(|story|story.published.saturating_add(crate::stories::LIFETIME)).min()
        {
            let weak = Rc::downgrade(self);
            let timer = glib::timeout_add_local_once(std::time::Duration::from_millis(deadline.saturating_sub(now).max(1) as u64), move || {
                if let Some(ui) = weak.upgrade() {
                    ui.stories_expiry.borrow_mut().take();
                    ui.refresh_stories();
                }
            });
            self.stories_expiry.replace(Some(timer));
        }
    }

    pub(crate) fn edit_story_caption(self: &Rc<Self>, story: Story) {
        if !story.own || story.id.is_empty() {
            return;
        }
        let owner = self.state.borrow().account.clone();
        let generation = self.generation.get();
        let page = adw::PreferencesPage::new();
        let group = adw::PreferencesGroup::new();
        let caption = adw::EntryRow::builder()
            .title("Caption")
            .text(&story.caption)
            .build();
        group.add(&caption);
        page.add(&group);
        let (dialog, header) = self.dialog("Edit Story", &page, 480, 240);
        let save = gtk::Button::with_label("Save");
        save.add_css_class("suggested-action");
        header.pack_end(&save);
        let weak = Rc::downgrade(self);
        save.connect_clicked(move|button|{let Some(ui)=weak.upgrade().filter(|u|u.generation.get()==generation&&u.state.borrow().account==owner)else{return;};if caption.text().encode_utf16().count()>32768{ui.notice("Use a caption of at most 32768 characters.");return;}
            let entry=crate::stories::Entry{id:story.id.clone(),owner:story.jid.clone(),url:story.url.clone(),mime:story.mime.clone(),published:story.published,caption:caption.text().into()};let (reply,result)=tokio::sync::oneshot::channel();if !ui.command(Command::StoryPublish{entry,reply}){ui.notice("Reconnect before editing this story.");return;}button.set_sensitive(false);button.set_label("Saving…");let save=button.clone();let close=dialog.clone();let weak=Rc::downgrade(&ui);let owner=owner.clone();
            glib::spawn_future_local(async move{let answer=result.await;let Some(ui)=weak.upgrade().filter(|u|u.generation.get()==generation&&u.state.borrow().account==owner)else{return;};match answer{Ok(Ok(entry))=>{let account=owner.clone();let saved=ui.store.write_snapshot(move|store|{let now=chrono::Utc::now().timestamp_millis();let mut entries=store.stories_cache(&account,now)?.into_iter().filter(|e|e.owner==account&&e.id!=entry.id).collect::<Vec<_>>();entries.push(entry.clone());entries.sort_by_key(|e|e.published);if entries.len()>100{entries.drain(..entries.len()-100);}store.stories_replace(&account,&account,&entries,now)}).await;if saved.is_ok(){close.close();ui.load_cached_stories().await;}else{ui.notice("Caption saved on the server; refresh stories to update this device.");}},Ok(Err(error))=>ui.notice(&error.to_string()),Err(_)=>ui.notice("Editing was interrupted. Reconnect and retry.")};save.set_label("Save");save.set_sensitive(true);});
        });
    }
    pub(crate) fn delete_story(self: &Rc<Self>, story: Story) {
        if !story.own || story.id.is_empty() {
            return;
        }
        let owner = self.state.borrow().account.clone();
        let generation = self.generation.get();
        let confirm = adw::AlertDialog::builder()
            .heading("Delete Story?")
            .body("Remove this story from your server and this device's story history.")
            .build();
        confirm.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        confirm.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        confirm.set_default_response(Some("cancel"));
        let weak = Rc::downgrade(self);
        confirm.connect_response(Some("delete"),move|_,_|{let Some(ui)=weak.upgrade().filter(|u|u.generation.get()==generation&&u.state.borrow().account==owner)else{return;};let (reply,result)=tokio::sync::oneshot::channel();if !ui.command(Command::StoryRetract{id:story.id.clone(),reply}){ui.notice("Reconnect before deleting this story.");return;}ui.notice("Deleting story…");let owner=owner.clone();let id=story.id.clone();let weak=Rc::downgrade(&ui);glib::spawn_future_local(async move{let answer=result.await;let Some(ui)=weak.upgrade().filter(|u|u.generation.get()==generation&&u.state.borrow().account==owner)else{return;};match answer{Ok(Ok(()))=>{let account=owner.clone();if ui.store.write_snapshot(move|store|store.stories_remove(&account,&account,&id)).await.is_ok(){ui.load_cached_stories().await;ui.notice("Story deleted");}else{ui.notice("Story deleted on the server; refresh stories to update local history.");}},Ok(Err(error))=>ui.notice(&error.to_string()),Err(_)=>ui.notice("Deletion was interrupted. Reconnect and retry.")}});});
        self.track_dialog(&confirm);
        confirm.present(Some(&self.window));
    }
    pub(crate) fn show_story_history(self: &Rc<Self>) {
        let owner = self.state.borrow().account.clone();
        if owner.is_empty() {
            self.notice("Sign in to view your story history.");
            return;
        }
        let page = adw::PreferencesPage::new();
        let group=adw::PreferencesGroup::builder().title("Your Story History").description("Own stories retained on this device, including expired stories. Remote media still depends on its upload host.").build();
        page.add(&group);
        let loading = adw::ActionRow::builder()
            .title("Loading story history…")
            .build();
        let spinner = gtk::Spinner::builder().spinning(true).build();
        loading.add_suffix(&spinner);
        group.add(&loading);
        let (dialog, _) = self.dialog("Story History", &page, 520, 560);
        let weak = Rc::downgrade(self);
        let generation = self.generation.get();
        glib::spawn_future_local(async move {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let account = owner.clone();
            let entries = ui
                .store
                .read_snapshot(move |store| {
                    store
                        .stories_history(&account)?
                        .into_iter()
                        .map(|entry| {
                            let asset = crate::uploads::snapshot_path(&account, &entry.id)
                                .ok()
                                .filter(|p| p.is_file())
                                .map(|p| p.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            Ok((entry, asset))
                        })
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .await;
            if ui.generation.get() != generation || ui.state.borrow().account != owner {
                return;
            }
            group.remove(&loading);
            match entries {
                Ok(entries) if entries.is_empty() => group.add(
                    &adw::ActionRow::builder()
                        .title("No story history on this device")
                        .build(),
                ),
                Ok(entries) => {
                    for (index, (entry, asset)) in entries.into_iter().enumerate() {
                        let stamp = chrono::DateTime::from_timestamp_millis(entry.published)
                            .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                            .unwrap_or_default();
                        let row = adw::ActionRow::builder()
                            .title(if entry.caption.is_empty() {
                                "Story"
                            } else {
                                &entry.caption
                            })
                            .subtitle(&stamp)
                            .activatable(true)
                            .build();
                        let open = crate::widgets::icon_button(
                            "media-playback-start-symbolic",
                            "View story",
                        );
                        row.add_suffix(&open);
                        row.set_activatable_widget(Some(&open));
                        let story = Story {
                            owner: "You".into(),
                            id: entry.id,
                            jid: entry.owner,
                            url: entry.url,
                            mime: entry.mime,
                            published: entry.published,
                            caption: entry.caption,
                            asset,
                            own: true,
                            seen: true,
                            ..Default::default()
                        };
                        let weak = Rc::downgrade(&ui);
                        let close = dialog.clone();
                        open.connect_clicked(move |_| {
                            if let Some(ui) = weak.upgrade() {
                                close.close();
                                ui.open_story_item(story.clone());
                            }
                        });
                        group.add(&row);
                        if index % 8 == 7 {
                            glib::timeout_future(std::time::Duration::from_millis(1)).await;
                            if !dialog.is_mapped() {
                                return;
                            }
                        }
                    }
                }
                Err(_) => group.add(
                    &adw::ActionRow::builder()
                        .title("Story history could not be loaded. Close and reopen to retry.")
                        .build(),
                ),
            }
        });
    }
    pub(crate) fn pending_story(self: &Rc<Self>) -> bool {
        let owner = self.state.borrow().account.clone();
        let value = self.store.pref(&format!("story-pending:{owner}"), "");
        if let Ok(pending) = serde_json::from_str::<Pending>(&value) {
            self.story_editor(pending);
            true
        } else {
            false
        }
    }
    pub(crate) fn new_live_story(self: &Rc<Self>, file: gio::File) {
        let name = file
            .basename()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "story".into());
        self.story_editor(Pending {
            id: crate::model::new_id(),
            draft: crate::model::UploadDraft {
                uri: file.uri().into(),
                name,
                error: None,
                sticker: false,
                voice: false,
                local_sticker: None,
            },
            caption: String::new(),
            entry: None,
        });
    }
    fn story_editor(self: &Rc<Self>, pending: Pending) {
        let owner = self.state.borrow().account.clone();
        let generation = self.generation.get();
        let page = adw::PreferencesPage::new();
        let group=adw::PreferencesGroup::builder().title("Story").description("Visible to subscribed contacts for 24 hours. Story media uses HTTPS and is not end-to-end encrypted.").build();
        let media = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Contain)
            .height_request(200)
            .build();
        group.add(&media);
        let caption = adw::EntryRow::builder()
            .title("Caption")
            .text(&pending.caption)
            .build();
        group.add(&caption);
        let status = adw::ActionRow::builder()
            .title("Ready to post")
            .subtitle(&pending.draft.name)
            .build();
        let progress = gtk::ProgressBar::new();
        progress.set_width_request(100);
        progress.set_visible(false);
        status.add_suffix(&progress);
        group.add(&status);
        page.add(&group);
        let (dialog, header) = self.dialog("New Story", &page, 480, 560);
        let post = gtk::Button::with_label(if pending.entry.is_some() {
            "Retry Posting"
        } else {
            "Post Story"
        });
        post.add_css_class("suggested-action");
        header.pack_end(&post);
        let discard = gtk::Button::with_label("Discard");
        header.pack_start(&discard);
        let job = Arc::new(crate::uploads::Job::default());
        let cancel = job.clone();
        dialog.connect_closed(move |_| cancel.stop());
        let publish_cancel: Rc<RefCell<Option<tokio::sync::oneshot::Sender<()>>>> =
            Rc::new(RefCell::new(None));
        let stop = publish_cancel.clone();
        dialog.connect_closed(move |_| {
            if let Some(stop) = stop.borrow_mut().take() {
                let _ = stop.send(());
            }
        });
        let weak = Rc::downgrade(self);
        let current = Rc::new(RefCell::new(pending));
        let saved = current.clone();
        let close = dialog.clone();
        discard.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                let key = format!("story-pending:{}", ui.state.borrow().account);
                let _ = ui.store.set_pref(&key, "");
                close.close();
            }
            let _ = &saved;
        });
        let source = gio::File::for_uri(&current.borrow().draft.uri);
        if let Some(path) = source.path() {
            let weak_picture = media.downgrade();
            glib::spawn_future_local(async move {
                let cancel = gio::Cancellable::new();
                let result = gio::spawn_blocking(move || preview(&path, &cancel)).await;
                if let (Some(picture), Ok(Ok(preview))) = (weak_picture.upgrade(), result) {
                    picture.set_paintable(Some(&preview));
                }
            });
        }
        let weak = Rc::downgrade(self);
        let close = dialog.clone();
        let cancel = job.clone();
        post.connect_clicked(move |button|{
            let Some(ui)=weak.upgrade().filter(|ui|ui.generation.get()==generation&&ui.state.borrow().account==owner)else{return;};
            if !ui.online.get(){ui.notice("Reconnect before posting. Your story draft is kept.");return;}
            if caption.text().encode_utf16().count()>32768{ui.notice("Use a caption of at most 32768 characters.");return;}
            current.borrow_mut().caption=caption.text().into();button.set_sensitive(false);discard.set_sensitive(false);caption.set_sensitive(false);status.set_title("Uploading story…");progress.set_visible(true);progress.pulse();
            let pending=current.borrow().clone();let state=current.clone();let owner=owner.clone();let key=format!("story-pending:{owner}");let job=cancel.clone();let weak=Rc::downgrade(&ui);let status=status.clone();let progress=progress.clone();let post=button.clone();let caption=caption.clone();let discard=discard.clone();let close=close.clone();let publish_cancel=publish_cancel.clone();
            let timer_job=job.clone();let timer_progress=progress.downgrade();let timer_status=status.downgrade();let timer=glib::timeout_add_local(std::time::Duration::from_millis(80),move||{
                let (Some(progress),Some(status))=(timer_progress.upgrade(),timer_status.upgrade())else{return glib::ControlFlow::Break;};
                match &*timer_job.phase.lock().unwrap(){crate::uploads::Phase::Uploading{bytes,total}=>{progress.set_fraction(*bytes as f64/(*total).max(1) as f64);status.set_subtitle(&format!("{} of {}",glib::format_size(*bytes),glib::format_size(*total)));},crate::uploads::Phase::Preparing=>{status.set_title("Preparing story…");progress.pulse();},crate::uploads::Phase::Reconnecting=>{status.set_title("Reconnecting to upload server…");progress.pulse();},_=>progress.pulse()};glib::ControlFlow::Continue
            });
            glib::spawn_future_local(async move{
                let result=async{
                    let ui=weak.upgrade().ok_or("The story window was closed")?;let record=pending.clone();let record_key=key.clone();ui.store.write_snapshot(move|store|store.set_pref(&record_key,&serde_json::to_string(&record).unwrap())).await.map_err(|_|"Could not save the story draft")?;
                    let mut pending=pending;
                    if pending.entry.is_none(){
                        let tx=ui.session.borrow().as_ref().map(|s|s.tx.clone()).ok_or("Reconnect before posting")?;let iq=crate::iq::Client::new(tx);let account=owner.clone();let id=pending.id.clone();let draft=pending.draft.clone();let task=job.clone();
                        let uploaded=gio::spawn_blocking(move||tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|"Could not start story upload")?.block_on(crate::uploads::run(&iq,&account,"",&id,&draft,crate::encryption_policy::Mode::Plain,task))).await.map_err(|_|"Story upload was interrupted")??;
                        let entry=crate::stories::Entry{id:pending.id.clone(),owner:owner.clone(),url:uploaded.attachment.wire_url,mime:uploaded.attachment.mime,caption:pending.caption.clone(),published:chrono::Utc::now().timestamp_millis()};entry.validate(entry.published).map_err(|_|"Choose a JPEG, PNG, WebP, GIF, MP4 or WebM file")?;pending.entry=Some(entry);
                    }
                    if job.cancel.load(Ordering::Acquire)||ui.generation.get()!=generation||ui.state.borrow().account!=owner{return Err("Story posting cancelled");}
                    let mut entry=pending.entry.clone().unwrap();entry.caption=pending.caption.clone();pending.entry=Some(entry.clone());*state.borrow_mut()=pending.clone();let saved=pending;let record_key=key.clone();ui.store.write_snapshot(move|store|store.set_pref(&record_key,&serde_json::to_string(&saved).unwrap())).await.map_err(|_|"Could not save the uploaded story draft")?;
                    status.set_title("Posting story…");let (reply,received)=tokio::sync::oneshot::channel();if !ui.command(Command::StoryPublish{entry,reply}){return Err("Reconnect before posting");}
                    let (stop,cancelled)=tokio::sync::oneshot::channel();publish_cancel.replace(Some(stop));
                    let published=match futures_util::future::select(Box::pin(received),Box::pin(cancelled)).await{futures_util::future::Either::Left((result,_))=>result.map_err(|_|"Story posting was interrupted")?.map_err(|_|"The story could not be posted. Check server PEP support and retry.")?,futures_util::future::Either::Right(_)=>return Err("Story posting cancelled")};publish_cancel.borrow_mut().take();
                    if ui.generation.get()!=generation||ui.state.borrow().account!=owner{return Err("The account changed");}
                    let account=owner.clone();ui.store.write_snapshot(move|store|{let now=chrono::Utc::now().timestamp_millis();let mut entries=store.stories_cache(&account,now)?.into_iter().filter(|e|e.owner==account&&e.id!=published.id).collect::<Vec<_>>();entries.push(published.clone());entries.sort_by_key(|e|e.published);if entries.len()>100{entries.drain(..entries.len()-100);}store.stories_replace(&account,&account,&entries,now)?;store.set_pref(&key,"")}).await.map_err(|_|"Story posted, but the local cache could not be updated")?;
                    Ok::<_,&str>(())
                }.await;
                timer.remove();
                if job.cancel.load(Ordering::Acquire){return;}
                if let Some(ui)=weak.upgrade().filter(|ui|ui.generation.get()==generation&&ui.state.borrow().account==owner){match result{Ok(())=>{close.close();ui.load_cached_stories().await;ui.notice("Story posted");},Err(error)=>{status.set_title(error);post.set_label("Retry Posting");post.set_sensitive(true);discard.set_sensitive(true);caption.set_sensitive(true);progress.set_visible(false);}}}
            });
        });
    }
    pub(crate) fn refresh_live_stories(self: &Rc<Self>, peer: Option<String>) {
        let state = self.state.borrow();
        let owner = state.account.clone();
        if owner.is_empty() {
            return;
        }
        let peers = peer.map(|p| vec![p]).unwrap_or_else(|| {
            std::iter::once(owner.clone())
                .chain(
                    state
                        .chats
                        .iter()
                        .filter(|c| c.contact && !c.group)
                        .take(50)
                        .map(|c| c.jid.clone()),
                )
                .collect()
        });
        drop(state);
        let tx = self.session.borrow().as_ref().map(|s| s.tx.clone());
        let weak = Rc::downgrade(self);
        let generation = self.generation.get();
        glib::spawn_future_local(async move {
            if let Some(ui) = weak.upgrade() {
                ui.load_cached_stories().await;
            }
            let Some(tx) = tx else {
                return;
            };
            for peer in peers {
                let Some(ui) = weak.upgrade().filter(|ui| {
                    ui.generation.get() == generation && ui.state.borrow().account == owner
                }) else {
                    return;
                };
                let (reply, result) = tokio::sync::oneshot::channel();
                if tx
                    .send(Command::StoriesFetch {
                        peer: peer.clone(),
                        reply,
                    })
                    .is_err()
                {
                    return;
                }
                let Ok(Ok(entries)) = result.await else {
                    continue;
                };
                if ui.generation.get() != generation || ui.state.borrow().account != owner {
                    return;
                }
                let account = owner.clone();
                let now = chrono::Utc::now().timestamp_millis();
                if ui
                    .store
                    .write_snapshot(move |store| {
                        store.stories_replace(&account, &peer, &entries, now)
                    })
                    .await
                    .is_ok()
                {
                    ui.load_cached_stories().await;
                }
            }
        });
    }
    pub(crate) async fn load_cached_stories(self: &Rc<Self>) {
        let owner = self.state.borrow().account.clone();
        if owner.is_empty() {
            return;
        }
        let account = owner.clone();
        let generation = self.generation.get();
        let data = self
            .store
            .read_snapshot(move |store| {
                let entries =
                    store.stories_cache(&account, chrono::Utc::now().timestamp_millis())?;
                entries
                    .into_iter()
                    .map(|e| {
                        let asset = if e.owner == account {
                            crate::uploads::snapshot_path(&account, &e.id)
                                .ok()
                                .filter(|p| p.is_file())
                                .map(|p| p.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        } else {
                            String::new()
                        };
                        store
                            .stories_seen(&account, &e.owner, &e.id)
                            .map(|seen| (e, seen, asset))
                    })
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .await;
        if self.generation.get() != generation || self.state.borrow().account != owner {
            return;
        }
        if let Ok(data) = data {
            let stories = data
                .into_iter()
                .map(|(entry, seen, asset)| {
                    let own = entry.owner == owner;
                    let name = if own {
                        "You".into()
                    } else {
                        self.state
                            .borrow()
                            .chats
                            .iter()
                            .find(|c| c.jid == entry.owner)
                            .map(|c| c.display_name().to_owned())
                            .unwrap_or_else(|| entry.owner.clone())
                    };
                    Story {
                        owner: name,
                        id: entry.id,
                        jid: entry.owner,
                        url: entry.url,
                        mime: entry.mime,
                        published: entry.published,
                        caption: entry.caption,
                        seen,
                        own,
                        asset,
                        ..Default::default()
                    }
                })
                .collect();
            self.state.borrow_mut().stories = stories;
            self.refresh_stories();
        }
    }
}
