//! Desktop equivalents of mobile's incoming/outgoing double-tap preferences.
use crate::ui::Ui;
use adw::prelude::*;
use std::rc::Rc;

const ACTIONS: &[(&str, &str)] = &[
    ("none", "Disabled"),
    ("reaction", "Reaction"),
    ("reply", "Reply"),
    ("copy", "Copy"),
    ("forward", "Forward"),
    ("edit", "Edit"),
    ("delete", "Delete"),
    ("details", "Message Details"),
];
fn key(own: bool) -> &'static str {
    if own {
        "double_click_own"
    } else {
        "double_click_incoming"
    }
}
impl Ui {
    pub(crate) fn double_click_message(self: &Rc<Self>, id: &str) -> bool {
        let Some(message) = self.state.borrow().message(id).cloned() else {
            return false;
        };
        if message.retracted || message.unavailable || !self.selected.borrow().is_empty() {
            return false;
        }
        match self
            .store
            .pref(key(message.own), if message.own { "edit" } else { "reply" })
            .as_str()
        {
            "reply" => {
                self.replying.replace(Some(id.into()));
                self.update_reply();
                self.composer.grab_focus();
                self.save_draft();
            }
            "edit" if message.own && message.kind == "text" => self.edit_message(id),
            "reaction" => self.react(id, &self.store.pref("double_click_reaction", "❤️")),
            "copy" if message.attachment.is_some() => self.copy_attachment(id),
            "copy" => self.window.clipboard().set_text(&message.content_text()),
            "forward" => self.forward(vec![message]),
            "delete" => self.delete_confirmation(vec![id.into()]),
            "details" => self.message_details(&message),
            _ => return false,
        }
        true
    }
    pub(crate) fn add_double_click_preferences(self: &Rc<Self>, page: &adw::PreferencesPage) {
        let group = adw::PreferencesGroup::builder().title("Double-click actions")
            .description("Choose an action for each kind of message. Actions apply when the message supports them. Deleting asks for confirmation.").build();
        for own in [false, true] {
            let options = ACTIONS
                .iter()
                .filter(|(id, _)| own || *id != "edit")
                .copied()
                .collect::<Vec<_>>();
            let labels = options
                .iter()
                .map(|(_, label)| *label)
                .collect::<Vec<_>>();
            let saved = self
                .store
                .pref(key(own), if own { "edit" } else { "reply" });
            let selected = options
                .iter()
                .position(|(id, _)| *id == saved)
                .unwrap_or(0);
            let row = adw::ComboRow::builder()
                .title(if own {
                    "Your messages"
                } else {
                    "Incoming messages"
                })
                .model(&gtk::StringList::new(&labels))
                .selected(selected as u32)
                .build();
            let weak = Rc::downgrade(self);
            row.connect_selected_notify(move |row| {
                if let Some(ui) = weak.upgrade() {
                    if let Some((action, _)) = options.get(row.selected() as usize) {
                        let _ = ui.store.set_pref(key(own), action);
                    }
                }
            });
            group.add(&row);
        }
        let saved = self.store.pref("double_click_reaction", "❤️");
        let mut emojis = self
            .store
            .emoji_preferences()
            .unwrap_or_default()
            .quick_reactions(&[]);
        if !emojis.contains(&saved) {
            emojis.insert(0, saved.clone());
        }
        let selected = emojis.iter().position(|emoji| emoji == &saved).unwrap_or(0);
        let refs = emojis.iter().map(String::as_str).collect::<Vec<_>>();
        let quick = adw::ComboRow::builder()
            .title("Quick Reaction")
            .subtitle("Emoji used when a double-click action is Reaction")
            .model(&gtk::StringList::new(&refs))
            .selected(selected as u32)
            .build();
        let weak = Rc::downgrade(self);
        quick.connect_selected_notify(move |row| {
            if let Some(ui) = weak.upgrade() {
                if let Some(emoji) = emojis.get(row.selected() as usize) {
                    let _ = ui.store.set_pref("double_click_reaction", emoji);
                }
            }
        });
        group.add(&quick);
        page.add(&group);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pump() {
        let main = gtk::glib::MainContext::default();
        let until = std::time::Instant::now() + std::time::Duration::from_millis(400);
        while std::time::Instant::now() < until {
            main.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    fn descendants(root: &gtk::Widget) -> Vec<gtk::Widget> {
        let mut all = vec![];
        let mut pending = vec![root.clone()];
        while let Some(w) = pending.pop() {
            let mut c = w.first_child();
            while let Some(v) = c {
                c = v.next_sibling();
                pending.push(v);
            }
            all.push(w);
        }
        all
    }

    /// The Behavior page used to show two empty outlined boxes above the dropdowns; they carried
    /// no information. Only the dropdowns remain, and they still save their choice.
    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn double_click_settings_have_no_empty_preview_and_still_save() {
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("com.negzero.DoubleClickSettingsFixture")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        ui.window.present();
        let page = adw::PreferencesPage::new();
        ui.add_double_click_preferences(&page);
        let dialog = adw::PreferencesDialog::new();
        dialog.add(&page);
        dialog.present(Some(&ui.window));
        pump();
        let all = descendants(dialog.upcast_ref());
        assert!(
            !all.iter().any(|w| w.has_css_class("double-click-preview") || w.has_css_class("double-click-preview-bubble")),
            "no empty preview boxes"
        );
        let combo = |title: &str| {
            all.iter()
                .filter_map(|w| w.downcast_ref::<adw::ComboRow>())
                .find(|r| r.title() == title)
                .unwrap_or_else(|| panic!("no row {title:?}"))
                .clone()
        };
        let incoming = combo("Incoming messages");
        let own = combo("Your messages");
        // Defaults: reply to what you receive, edit what you wrote.
        assert_eq!(incoming.selected() as usize, ACTIONS.iter().position(|(id, _)| *id == "reply").unwrap());
        // "Edit" is offered for your own messages only.
        let titles = |row: &adw::ComboRow| -> Vec<String> {
            let model = row.model().unwrap();
            (0..model.n_items())
                .map(|i| model.item(i).and_downcast::<gtk::StringObject>().unwrap().string().to_string())
                .collect()
        };
        assert!(!titles(&incoming).contains(&"Edit".to_string()));
        assert!(titles(&own).contains(&"Edit".to_string()));
        // Choosing an action is saved under the right key.
        let copy = titles(&incoming).iter().position(|t| t == "Copy").unwrap() as u32;
        incoming.set_selected(copy);
        pump();
        assert_eq!(ui.store.pref("double_click_incoming", "reply"), "copy");
        let delete = titles(&own).iter().position(|t| t == "Delete").unwrap() as u32;
        own.set_selected(delete);
        pump();
        assert_eq!(ui.store.pref("double_click_own", "edit"), "delete");
        dialog.force_close();
        pump();
    }
}
