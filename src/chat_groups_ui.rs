use crate::model::Folder;
use crate::ui::Ui;
use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::{Rc, Weak};

const CHUNK: usize = 80;
const FALLBACK_ICON: &str = "folder-symbolic";
const PATTERN_NOTE: &str = "Matches the chat name or address, ignoring case";

/// Keeps only symbolic icon names, deduplicated and sorted, whose name contains
/// the trimmed query (case-insensitive).
pub(crate) fn symbolic_icons(all: &[String], query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    let mut names: Vec<String> = all
        .iter()
        .filter(|n| n.ends_with("-symbolic") && n.to_lowercase().contains(&query))
        .cloned()
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Returns `current` with `key` added (`on`) or removed (`!on`).
pub(crate) fn toggled_types(current: &BTreeSet<String>, key: &str, on: bool) -> BTreeSet<String> {
    let mut types = current.clone();
    if on {
        types.insert(key.to_string());
    } else {
        types.remove(key);
    }
    types
}

pub(crate) fn add(ui: &Rc<Ui>, dialog: &adw::PreferencesDialog) {
    dialog.add(&page(ui));
}

struct Page {
    ui: Weak<Ui>,
    group: glib::WeakRef<adw::PreferencesGroup>,
    rows: RefCell<Vec<glib::WeakRef<gtk::Widget>>>,
}

fn page(ui: &Rc<Ui>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Chat Groups")
        .icon_name("view-list-symbolic")
        .build();
    let groups = adw::PreferencesGroup::builder()
        .title("Groups")
        .description("Your own groups of chats, shown as tabs")
        .build();
    let adder = adw::PreferencesGroup::new();
    let state = Rc::new(Page {
        ui: Rc::downgrade(ui),
        group: groups.downgrade(),
        rows: RefCell::new(Vec::new()),
    });
    let add = adw::ButtonRow::builder()
        .title("Add Group")
        .start_icon_name("list-add-symbolic")
        .build();
    let weak = Rc::downgrade(&state);
    add.connect_activated(move |_| {
        let Some(state) = weak.upgrade() else { return };
        let Some(ui) = state.ui.upgrade() else { return };
        if let Some(name) = ui.create_folder() {
            rebuild(&state, Some(&name));
        }
    });
    adder.add(&add);
    page.add(&groups);
    page.add(&adder);
    rebuild(&state, None);
    // The closures only hold weak references; tie the state's lifetime to the page.
    let keep = state;
    page.connect_destroy(move |_| {
        let _ = &keep;
    });
    page
}

fn rebuild(state: &Rc<Page>, expand: Option<&str>) {
    let Some(ui) = state.ui.upgrade() else { return };
    let Some(group) = state.group.upgrade() else { return };
    for row in state.rows.take() {
        if let Some(row) = row.upgrade() {
            group.remove(&row);
        }
    }
    let names: Vec<String> = ui.state.borrow().visible_folder_names();
    let mut rows = Vec::new();
    if names.is_empty() {
        let empty = adw::ActionRow::builder()
            .title("No chat groups yet")
            .subtitle("Add a group to organize your chats")
            .activatable(false)
            .build();
        group.add(&empty);
        rows.push(empty.upcast::<gtk::Widget>().downgrade());
    }
    let last = names.len().saturating_sub(1);
    for (index, name) in names.iter().enumerate() {
        let custom = ui.state.borrow().folders.contains_key(name);
        let row: gtk::Widget = if custom {
            let row = group_row(state, &ui, name, expand == Some(name.as_str()));
            row.add_suffix(&move_buttons(state, name, index > 0, index < last, {
                let weak = row.downgrade();
                move || weak.upgrade().is_some_and(|r| r.is_expanded())
            }));
            row.upcast()
        } else {
            let row = adw::ActionRow::builder().title(name.as_str()).use_markup(false).build();
            if name == "All" {
                row.set_subtitle("Every chat");
            }
            row.add_suffix(&move_buttons(state, name, index > 0, index < last, || false));
            row.upcast()
        };
        group.add(&row);
        rows.push(row.downgrade());
    }
    *state.rows.borrow_mut() = rows;
}

/// "Move up" / "Move down" buttons for a group row. The rebuild runs from an idle
/// callback so the pressed button is not destroyed inside its own `clicked` signal.
fn move_buttons(
    state: &Rc<Page>,
    name: &str,
    can_up: bool,
    can_down: bool,
    expanded: impl Fn() -> bool + Clone + 'static,
) -> gtk::Box {
    let bx = gtk::Box::builder()
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    for (icon, label, delta, enabled) in [
        ("go-up-symbolic", "Move up", -1, can_up),
        ("go-down-symbolic", "Move down", 1, can_down),
    ] {
        let button = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(label)
            .valign(gtk::Align::Center)
            .sensitive(enabled)
            .build();
        button.add_css_class("flat");
        button.add_css_class("circular");
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        let weak_state = Rc::downgrade(state);
        let name = name.to_string();
        let expanded = expanded.clone();
        button.connect_clicked(move |_| {
            let Some(state) = weak_state.upgrade() else { return };
            let Some(ui) = state.ui.upgrade() else { return };
            let keep_open = expanded();
            if !ui.move_folder(&name, delta) {
                return;
            }
            let weak_state = Rc::downgrade(&state);
            let name = name.clone();
            glib::idle_add_local_full(glib::Priority::HIGH, move || {
                if let Some(state) = weak_state.upgrade() {
                    rebuild(&state, keep_open.then_some(name.as_str()));
                }
                glib::ControlFlow::Break
            });
        });
        bx.append(&button);
    }
    bx
}

fn heading(text: &str) -> gtk::ListBoxRow {
    let label = gtk::Label::builder()
        .label(text)
        .halign(gtk::Align::Start)
        .margin_top(12)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    label.add_css_class("heading");
    let row = gtk::ListBoxRow::builder()
        .child(&label)
        .activatable(false)
        .selectable(false)
        .build();
    row
}

fn icon_or_fallback(icon: &str) -> &str {
    if icon.is_empty() {
        FALLBACK_ICON
    } else {
        icon
    }
}

fn current_folder(ui: &Ui, name: &str) -> Folder {
    ui.state.borrow().folders.get(name).cloned().unwrap_or_default()
}

/// Binds a switch to a folder change. If saving fails the switch is restored.
fn bind_switch(
    row: &adw::SwitchRow,
    ui: &Rc<Ui>,
    name: &str,
    change: impl Fn(&mut Folder, bool) + Clone + 'static,
) {
    let weak = Rc::downgrade(ui);
    let name = name.to_string();
    let busy = Cell::new(false);
    row.connect_active_notify(move |row| {
        if busy.get() {
            return;
        }
        let Some(ui) = weak.upgrade() else { return };
        let on = row.is_active();
        let change = change.clone();
        if !ui.update_folder(&name, move |f| change(f, on)) {
            busy.set(true);
            row.set_active(!on);
            busy.set(false);
        }
    });
}

fn group_row(state: &Rc<Page>, ui: &Rc<Ui>, name: &str, expanded: bool) -> adw::ExpanderRow {
    let folder = current_folder(ui, name);
    let expander = adw::ExpanderRow::builder()
        .title(name)
        .use_markup(false)
        .expanded(expanded)
        .build();
    let prefix = gtk::Image::from_icon_name(icon_or_fallback(&folder.icon_name));
    expander.add_prefix(&prefix);

    // Name
    let current = Rc::new(RefCell::new(name.to_string()));
    let entry = adw::EntryRow::builder()
        .title("Name")
        .text(name)
        .show_apply_button(true)
        .build();
    let commit: Rc<dyn Fn(&adw::EntryRow)> = {
        let weak_state = Rc::downgrade(state);
        let current = current.clone();
        Rc::new(move |entry: &adw::EntryRow| {
            let Some(state) = weak_state.upgrade() else { return };
            let Some(ui) = state.ui.upgrade() else { return };
            let old = current.borrow().clone();
            let new = entry.text().trim().to_string();
            if new == old {
                return;
            }
            if new.is_empty() || !ui.rename_folder(&old, &new) {
                entry.set_text(&old);
                return;
            }
            *current.borrow_mut() = new.clone();
            rebuild(&state, Some(&new));
        })
    };
    {
        let on_apply = commit.clone();
        entry.connect_apply(move |e| on_apply(e));
        let focus = gtk::EventControllerFocus::new();
        let weak = entry.downgrade();
        focus.connect_leave(move |_| {
            if let Some(e) = weak.upgrade() {
                commit(&e);
            }
        });
        entry.add_controller(focus);
    }
    expander.add_row(&entry);

    // Icon
    let icon_row = adw::ActionRow::builder().title("Icon").build();
    let icon_button = {
        let weak_ui = Rc::downgrade(ui);
        let name = name.to_string();
        let weak_prefix = prefix.downgrade();
        icon_picker_button(&folder.icon_name, move |chosen| {
            let Some(ui) = weak_ui.upgrade() else { return };
            let shown = icon_or_fallback(&chosen).to_string();
            if ui.update_folder(&name, move |f| f.icon_name = chosen) {
                if let Some(prefix) = weak_prefix.upgrade() {
                    prefix.set_icon_name(Some(&shown));
                }
            }
        })
    };
    icon_row.add_suffix(&icon_button);
    expander.add_row(&icon_row);

    // Include automatically
    expander.add_row(&heading("Include automatically"));
    for (key, title) in [
        ("contacts", "Contacts"),
        ("non_contacts", "Non-Contacts"),
        ("groups", "Groups"),
        ("channels", "Channels"),
    ] {
        let row = adw::SwitchRow::builder()
            .title(title)
            .active(folder.types.contains(key))
            .build();
        bind_switch(&row, ui, name, move |f, on| {
            f.types = toggled_types(&f.types, key, on)
        });
        expander.add_row(&row);
    }

    // Exclude
    expander.add_row(&heading("Exclude"));
    fn muted(f: &mut Folder, on: bool) { f.exclude_muted = on }
    fn read(f: &mut Folder, on: bool) { f.exclude_read = on }
    fn archived(f: &mut Folder, on: bool) { f.exclude_archived = on }
    let flags: [(&str, bool, fn(&mut Folder, bool)); 3] = [
        ("Muted chats", folder.exclude_muted, muted),
        ("Read chats", folder.exclude_read, read),
        ("Archived chats", folder.exclude_archived, archived),
    ];
    for (title, value, setter) in flags {
        let row = adw::SwitchRow::builder().title(title).active(value).build();
        bind_switch(&row, ui, name, setter);
        expander.add_row(&row);
    }

    // Pattern
    expander.add_row(&heading("Pattern"));
    let switch = adw::SwitchRow::builder()
        .title("Match by pattern")
        .active(!folder.regex.is_empty())
        .build();
    let pattern = adw::EntryRow::builder()
        .title("Regular expression")
        .text(&folder.regex)
        .show_apply_button(true)
        .build();
    let note = gtk::Label::builder()
        .label(PATTERN_NOTE)
        .halign(gtk::Align::Start)
        .wrap(true)
        .xalign(0.0)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    note.add_css_class("caption");
    note.add_css_class("dim-label");
    let note_row = gtk::ListBoxRow::builder()
        .child(&note)
        .activatable(false)
        .selectable(false)
        .build();
    {
        let note = note.downgrade();
        pattern.connect_changed(move |e| {
            let Some(note) = note.upgrade() else { return };
            match Folder::regex_error(e.text().as_str()) {
                Some(error) => {
                    e.add_css_class("error");
                    note.set_label(&error);
                    note.add_css_class("error");
                    note.remove_css_class("dim-label");
                }
                None => {
                    e.remove_css_class("error");
                    note.set_label(PATTERN_NOTE);
                    note.remove_css_class("error");
                    note.add_css_class("dim-label");
                }
            }
        });
    }
    let save_pattern: Rc<dyn Fn()> = {
        let weak_ui = Rc::downgrade(ui);
        let name = name.to_string();
        let switch = switch.downgrade();
        let pattern = pattern.downgrade();
        Rc::new(move || {
            let (Some(ui), Some(switch), Some(pattern)) =
                (weak_ui.upgrade(), switch.upgrade(), pattern.upgrade())
            else {
                return;
            };
            let text = pattern.text().trim().to_string();
            let regex = if !switch.is_active() {
                String::new()
            } else if Folder::regex_error(&text).is_some() {
                return;
            } else {
                text
            };
            if current_folder(&ui, &name).regex != regex {
                ui.update_folder(&name, move |f| f.regex = regex);
            }
        })
    };
    {
        let save = save_pattern.clone();
        switch.connect_active_notify(move |_| save());
        let save = save_pattern.clone();
        pattern.connect_apply(move |_| save());
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(move |_| save_pattern());
        pattern.add_controller(focus);
    }
    expander.add_row(&switch);
    expander.add_row(&pattern);
    expander.add_row(&note_row);

    // Delete
    let delete = adw::ButtonRow::builder().title("Delete Group").build();
    delete.add_css_class("destructive-action");
    {
        let weak_state = Rc::downgrade(state);
        let name = name.to_string();
        delete.connect_activated(move |_| {
            let Some(state) = weak_state.upgrade() else { return };
            let Some(ui) = state.ui.upgrade() else { return };
            let dialog = adw::AlertDialog::builder()
                .heading("Delete Group?")
                .body(format!(
                    "Delete “{name}”? Chats in this group will remain in Monogram."
                ))
                .build();
            dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            let weak_state = Rc::downgrade(&state);
            let name = name.clone();
            dialog.connect_response(Some("delete"), move |_, _| {
                let Some(state) = weak_state.upgrade() else { return };
                let Some(ui) = state.ui.upgrade() else { return };
                if !ui.delete_custom_folder(&name) {
                    ui.notice("The group could not be deleted");
                }
                rebuild(&state, None);
            });
            dialog.present(Some(&ui.window));
        });
    }
    expander.add_row(&delete);
    expander
}

/// A flat round button showing `current` (a neutral folder when empty). Its
/// popover is built on first open; choosing an icon, or "No icon" (an empty
/// name), calls `on_pick` and updates the button's own icon.
pub(crate) fn icon_picker_button(
    current: &str,
    on_pick: impl Fn(String) + 'static,
) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .icon_name(icon_or_fallback(current))
        .valign(gtk::Align::Center)
        .tooltip_text("Choose Icon")
        .build();
    button.add_css_class("flat");
    button.add_css_class("circular");
    button.update_property(&[gtk::accessible::Property::Label("Choose Icon")]);
    let on_pick: Rc<dyn Fn(String)> = Rc::new(on_pick);
    button.set_create_popup_func(move |button| {
        let popover = icon_popover(button.downgrade(), on_pick.clone());
        button.set_popover(Some(&popover));
    });
    button
}

fn icon_popover(button: glib::WeakRef<gtk::MenuButton>, on_pick: Rc<dyn Fn(String)>) -> gtk::Popover {
    let raw: Vec<String> = gtk::gdk::Display::default()
        .map(|d| {
            gtk::IconTheme::for_display(&d)
                .icon_names()
                .iter()
                .map(|n| n.to_string())
                .collect()
        })
        .unwrap_or_default();
    let all = Rc::new(symbolic_icons(&raw, ""));
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search icons")
        .build();
    let none = gtk::Button::with_label("No icon");
    none.add_css_class("flat");
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(6)
        .max_children_per_line(10)
        .activate_on_single_click(true)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&flow)
        .min_content_height(260)
        .min_content_width(340)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    content.append(&search);
    content.append(&none);
    content.append(&scroller);
    let popover = gtk::Popover::builder().child(&content).build();

    let generation = Rc::new(Cell::new(0u32));
    let populate = {
        let all = all.clone();
        let flow = flow.downgrade();
        let generation = generation.clone();
        move |query: &str| {
            let Some(flow) = flow.upgrade() else { return };
            flow.remove_all();
            let id = generation.get().wrapping_add(1);
            generation.set(id);
            let names = Rc::new(symbolic_icons(&all, query));
            fill(&flow, names, 0, generation.clone(), id);
        }
    };
    populate("");
    search.connect_search_changed(move |s| populate(s.text().as_str()));

    let choose = {
        let popover = popover.downgrade();
        move |icon: String| {
            if let Some(button) = button.upgrade() {
                button.set_icon_name(icon_or_fallback(&icon));
            }
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            on_pick(icon);
        }
    };
    let choose = Rc::new(choose);
    {
        let choose = choose.clone();
        none.connect_clicked(move |_| choose(String::new()));
    }
    flow.connect_child_activated(move |_, child| choose(child.widget_name().to_string()));
    popover
}

/// Appends icons to the flow box a chunk at a time so the popover opens fast.
fn fill(
    flow: &gtk::FlowBox,
    names: Rc<Vec<String>>,
    from: usize,
    generation: Rc<Cell<u32>>,
    id: u32,
) {
    if generation.get() != id {
        return;
    }
    let end = (from + CHUNK).min(names.len());
    for icon in &names[from..end] {
        let image = gtk::Image::from_icon_name(icon);
        image.set_pixel_size(20);
        image.set_margin_top(6);
        image.set_margin_bottom(6);
        image.set_margin_start(6);
        image.set_margin_end(6);
        let child = gtk::FlowBoxChild::builder().child(&image).build();
        child.set_widget_name(icon);
        child.set_tooltip_text(Some(icon));
        child.update_property(&[gtk::accessible::Property::Label(icon)]);
        flow.append(&child);
    }
    if end < names.len() {
        let flow = flow.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(flow) = flow.upgrade() {
                fill(&flow, names, end, generation, id);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pump() {
        let main = glib::MainContext::default();
        let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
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

    /// Opening, using and closing the page must not make GTK complain (it printed
    /// `gtk_widget_get_parent: assertion 'GTK_IS_WIDGET (widget)' failed`). Run with
    /// `G_DEBUG=fatal-criticals` so any critical aborts the test.
    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn the_page_opens_rebuilds_and_closes_without_gtk_criticals() {
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("com.negzero.ChatGroupsFixture")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        ui.window.present();
        ui.create_folder();
        ui.create_folder();
        let dialog = adw::PreferencesDialog::new();
        add(&ui, &dialog);
        dialog.present(Some(&ui.window));
        pump();
        let all = descendants(dialog.upcast_ref());
        // Expand every group, then press "Add Group" (a rebuild of the whole list).
        for row in all.iter().filter_map(|w| w.downcast_ref::<adw::ExpanderRow>()) {
            row.set_expanded(true);
        }
        pump();
        for row in descendants(dialog.upcast_ref()).iter().filter_map(|w| w.downcast_ref::<adw::ButtonRow>()) {
            if row.title() == "Add Group" {
                row.emit_by_name::<()>("activated", &[]);
            }
        }
        pump();
        // Open every icon picker.
        for button in descendants(dialog.upcast_ref()).iter().filter_map(|w| w.downcast_ref::<gtk::MenuButton>()) {
            button.popup();
        }
        pump();
        // Another rebuild while pickers exist, then close with everything still alive.
        ui.create_folder();
        dialog.force_close();
        pump();
        ui.delete_custom_folder("New Group");
        pump();
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn move_buttons_reorder_the_tabs_and_keep_the_dialog_alive() {
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("com.negzero.ChatGroupsMoveFixture")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        ui.window.present();
        ui.create_folder();
        ui.create_folder();
        let dialog = adw::PreferencesDialog::new();
        add(&ui, &dialog);
        dialog.present(Some(&ui.window));
        pump();
        // In the order the rows are on screen (the widget walk itself has no useful order).
        let button = |label: &str, nth: usize| -> gtk::Button {
            let mut found: Vec<(f32, gtk::Button)> = descendants(dialog.upcast_ref())
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Button>().ok())
                .filter(|b| b.tooltip_text().as_deref() == Some(label))
                .filter_map(|b| Some((b.compute_bounds(&dialog)?.y(), b)))
                .collect();
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            found.into_iter().nth(nth).expect("move button").1
        };
        let before = ui.state.borrow().visible_folder_names();
        assert!(before.len() >= 3);
        assert!(!button("Move up", 0).is_sensitive(), "first row cannot go up");
        assert!(!button("Move down", before.len() - 1).is_sensitive(), "last row cannot go down");
        button("Move down", 1).emit_clicked();
        pump();
        let mut expected = before.clone();
        expected.swap(1, 2);
        assert_eq!(ui.state.borrow().visible_folder_names(), expected);
        assert!(dialog.is_visible() || dialog.parent().is_some());
        dialog.force_close();
        pump();
    }

    fn fixture(id: &str) -> Rc<Ui> {
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id(format!("com.negzero.{id}"))
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let ui = Ui::new(&app, true);
        ui.window.present();
        ui
    }

    /// Opens the picker and returns the popover's flow box once it is filled.
    fn open_picker(button: &gtk::MenuButton) -> gtk::Popover {
        button.popup();
        pump();
        button.popover().expect("popover is built on first open")
    }

    /// Activates the first icon of an open picker and returns its name.
    fn pick_first_icon(button: &gtk::MenuButton) -> String {
        let popover = open_picker(button);
        let flow = descendants(popover.upcast_ref())
            .into_iter()
            .find_map(|w| w.downcast::<gtk::FlowBox>().ok())
            .expect("flow box");
        let child = flow.child_at_index(0).expect("at least one icon");
        let name = child.widget_name().to_string();
        assert!(!name.is_empty());
        flow.emit_by_name::<()>("child-activated", &[&child]);
        pump();
        name
    }

    fn edit_dialog(ui: &Rc<Ui>) -> adw::Dialog {
        ui.dialogs.borrow().last().cloned().expect("edit dialog")
    }

    fn name_row(dialog: &adw::Dialog) -> adw::EntryRow {
        descendants(dialog.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::EntryRow>().ok())
            .find(|r| r.title() == "Folder name")
            .expect("Folder name row")
    }

    fn press_save(dialog: &adw::Dialog) {
        let save = descendants(dialog.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|b| b.label().as_deref() == Some("Save"))
            .expect("Save button");
        assert!(save.is_sensitive());
        save.emit_clicked();
        pump();
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn icon_picker_button_reports_choices_and_shows_them() {
        let _ui = fixture("IconPickerFixture");
        let picks = Rc::new(RefCell::new(Vec::<String>::new()));
        let button = {
            let picks = picks.clone();
            icon_picker_button("", move |name| picks.borrow_mut().push(name))
        };
        assert_eq!(button.icon_name().as_deref(), Some(FALLBACK_ICON));
        assert_eq!(button.tooltip_text().as_deref(), Some("Choose Icon"));
        assert!(button.has_css_class("flat"));
        let window = adw::Window::new();
        window.set_content(Some(&button));
        window.present();
        pump();

        let first = pick_first_icon(&button);
        assert_eq!(*picks.borrow(), vec![first.clone()]);
        assert_eq!(button.icon_name().as_deref(), Some(first.as_str()));

        let popover = open_picker(&button);
        let none = descendants(popover.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|b| b.label().as_deref() == Some("No icon"))
            .expect("No icon button");
        none.emit_clicked();
        pump();
        assert_eq!(*picks.borrow(), vec![first, String::new()]);
        assert_eq!(button.icon_name().as_deref(), Some(FALLBACK_ICON));
        window.destroy();
        pump();
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn edit_folder_has_the_picker_before_the_name_and_saves_the_choice() {
        let ui = fixture("EditFolderIconFixture");
        let name = ui.create_folder().unwrap();
        ui.edit_folder(&name);
        pump();
        let dialog = edit_dialog(&ui);
        let row = name_row(&dialog);
        let inside = descendants(row.upcast_ref());
        let picker = inside
            .iter()
            .find_map(|w| w.downcast_ref::<gtk::MenuButton>())
            .expect("picker is a prefix of the name row")
            .clone();
        let text = inside
            .iter()
            .find(|w| w.is::<gtk::Text>())
            .expect("editable text");
        let picker_x = picker.compute_bounds(&row).expect("picker bounds").x();
        let text_x = text.compute_bounds(&row).expect("text bounds").x();
        assert!(picker_x < text_x, "picker {picker_x} must be left of text {text_x}");

        let chosen = pick_first_icon(&picker);
        press_save(&dialog);
        assert_eq!(ui.state.borrow().folders[&name].icon_name, chosen);
        let mut tab = ui.folder_bar.first_child();
        let mut found = false;
        while let Some(w) = tab {
            if w.widget_name() == name.as_str() {
                found = descendants(&w).iter().any(|c| c.is::<gtk::Image>());
            }
            tab = w.next_sibling();
        }
        assert!(found, "the tab shows an image for the chosen icon");
        pump();
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn saving_the_edit_dialog_without_touching_the_icon_keeps_it() {
        let ui = fixture("EditFolderKeepIconFixture");
        let name = ui.create_folder().unwrap();
        assert!(ui.update_folder(&name, |f| f.icon_name = "starred-symbolic".into()));
        ui.edit_folder(&name);
        pump();
        press_save(&edit_dialog(&ui));
        assert_eq!(ui.state.borrow().folders[&name].icon_name, "starred-symbolic");
        pump();
    }

    /// "Bots" is not offered: nothing marks a chat as a bot, so it could never match. A folder
    /// that already has the type (demo data, or synced from another device) keeps it untouched.
    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn there_is_no_bots_switch_and_an_existing_bots_type_is_kept() {
        let ui = fixture("NoBotsSwitchFixture");
        let name = ui.create_folder().unwrap();
        assert!(ui.update_folder(&name, |f| {
            f.types.insert("bots".into());
            f.types.insert("groups".into());
        }));
        let titles = |root: &gtk::Widget| -> Vec<String> {
            descendants(root)
                .into_iter()
                .filter_map(|w| w.downcast::<adw::SwitchRow>().ok())
                .map(|r| r.title().to_string())
                .collect()
        };
        // The Chat Groups page.
        let dialog = adw::PreferencesDialog::new();
        add(&ui, &dialog);
        dialog.present(Some(&ui.window));
        pump();
        let page = titles(dialog.upcast_ref());
        assert!(page.iter().any(|t| t == "Groups"), "the page lists the type switches: {page:?}");
        assert!(!page.iter().any(|t| t == "Bots"), "no Bots switch on the page: {page:?}");
        dialog.force_close();
        pump();
        // The Edit folder dialog, and saving it untouched must not lose the hidden type.
        ui.edit_folder(&name);
        pump();
        let edit = edit_dialog(&ui);
        let rows = titles(edit.upcast_ref());
        assert!(rows.iter().any(|t| t == "Groups") && !rows.iter().any(|t| t == "Bots"), "{rows:?}");
        press_save(&edit);
        let types = ui.state.borrow().folders[&name].types.clone();
        assert!(types.contains("bots") && types.contains("groups"), "{types:?}");
        pump();
    }

    #[test]
    fn icon_or_fallback_replaces_only_the_empty_name() {
        assert_eq!(icon_or_fallback(""), FALLBACK_ICON);
        assert_eq!(icon_or_fallback("star-symbolic"), "star-symbolic");
    }

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }
    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn filters_non_symbolic() {
        let all = v(&["folder", "folder-symbolic", "star-symbolic.symbolic.png"]);
        assert_eq!(symbolic_icons(&all, ""), v(&["folder-symbolic"]));
    }
    #[test]
    fn dedupes_and_sorts() {
        let all = v(&["b-symbolic", "a-symbolic", "b-symbolic"]);
        assert_eq!(symbolic_icons(&all, ""), v(&["a-symbolic", "b-symbolic"]));
    }
    #[test]
    fn query_filters_case_insensitively() {
        let all = v(&["star-symbolic", "Folder-symbolic", "mail-symbolic"]);
        assert_eq!(symbolic_icons(&all, "FOLD"), v(&["Folder-symbolic"]));
        assert!(symbolic_icons(&all, "zzz").is_empty());
    }
    #[test]
    fn empty_and_whitespace_query_return_all() {
        let all = v(&["b-symbolic", "a-symbolic"]);
        assert_eq!(symbolic_icons(&all, ""), v(&["a-symbolic", "b-symbolic"]));
        assert_eq!(symbolic_icons(&all, "   "), v(&["a-symbolic", "b-symbolic"]));
        assert_eq!(symbolic_icons(&all, "  B- "), v(&["b-symbolic"]));
    }
    #[test]
    fn toggled_types_adds_and_removes() {
        let base = set(&["groups"]);
        assert_eq!(toggled_types(&base, "bots", true), set(&["bots", "groups"]));
        assert_eq!(toggled_types(&base, "groups", false), set(&[]));
        assert_eq!(base, set(&["groups"]));
    }
    #[test]
    fn toggled_types_is_idempotent() {
        let base = set(&["groups"]);
        assert_eq!(toggled_types(&base, "groups", true), base);
        assert_eq!(toggled_types(&base, "bots", false), base);
    }
    #[test]
    fn toggled_types_accepts_unknown_keys() {
        assert_eq!(toggled_types(&set(&[]), "mystery", true), set(&["mystery"]));
    }
}
