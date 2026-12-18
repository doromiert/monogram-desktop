use gtk::{glib, graphene, prelude::*, subclass::prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

struct Tab {
    widget: gtk::Widget,
    shift: f32,
    target: f32,
}

struct Drag {
    button: gtk::ToggleButton,
    tabs: Vec<Tab>,
    from: usize,
    to: usize,
    start: f32,
    left: f32,
    active: bool,
}

mod imp {
    use super::*;
    #[derive(Default)]
    pub struct FolderBar {
        pub(super) drag: RefCell<Option<Drag>>,
        pub(super) ticking: Cell<bool>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for FolderBar {
        const NAME: &'static str = "MonogramFolderBar";
        type Type = super::FolderBar;
        type ParentType = gtk::Box;
    }
    impl ObjectImpl for FolderBar {}
    impl WidgetImpl for FolderBar {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let drag = self.drag.borrow();
            let Some(drag) = drag.as_ref().filter(|drag| drag.active) else {
                self.parent_snapshot(snapshot);
                return;
            };
            for (index, tab) in drag.tabs.iter().enumerate() {
                if index != drag.from && tab.widget.parent().as_ref() == Some(obj.upcast_ref()) {
                    obj.snapshot_tab(&tab.widget, snapshot, tab.shift);
                }
            }
            let mut child = obj.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                if widget.has_css_class("folder-add") {
                    obj.snapshot_tab(&widget, snapshot, 0.);
                }
            }
            if let Some(bounds) = drag.button.compute_bounds(&*obj) {
                obj.snapshot_tab(&drag.button, snapshot, drag.left - bounds.x());
            }
        }
    }
    impl BoxImpl for FolderBar {}
}

glib::wrapper! {pub struct FolderBar(ObjectSubclass<imp::FolderBar>) @extends gtk::Box,gtk::Widget,@implements gtk::Accessible,gtk::Buildable,gtk::ConstraintTarget,gtk::Orientable;}

impl FolderBar {
    pub fn new() -> Self {
        let bar: Self = glib::Object::new();
        bar.set_spacing(4);
        bar.add_css_class("folder-bar");
        bar
    }

    pub fn bind(&self, button: &gtk::ToggleButton, reorder: impl Fn(&str, usize) + 'static) {
        let gesture = gtk::GestureDrag::new();
        gesture.set_button(1);
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);

        let bar = self.downgrade();
        let button_ref = button.downgrade();
        gesture.connect_drag_begin(move |gesture, _, _| {
            if let (Some(bar), Some(button)) = (bar.upgrade(), button_ref.upgrade())
                && bar.begin_drag(button)
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });

        let bar = self.downgrade();
        gesture.connect_drag_update(move |_, dx, _| {
            if let Some(bar) = bar.upgrade() {
                bar.update_drag(dx as f32);
            }
        });

        let bar = self.downgrade();
        gesture.connect_drag_end(move |_, dx, _| {
            if let Some(bar) = bar.upgrade() {
                if bar
                    .imp()
                    .drag
                    .borrow()
                    .as_ref()
                    .is_some_and(|drag| drag.active)
                {
                    bar.update_drag(dx as f32);
                }
                let Some(drag) = bar.finish_drag() else {
                    return;
                };
                if !drag.active {
                    drag.button.set_active(true);
                } else if drag.from != drag.to {
                    reorder(drag.button.label().as_deref().unwrap_or(&drag.button.widget_name()), drag.to);
                }
            }
        });

        let bar = self.downgrade();
        gesture.connect_cancel(move |_, _| {
            if let Some(bar) = bar.upgrade() {
                bar.finish_drag();
            }
        });
        button.add_controller(gesture);
    }

    pub fn append_add_button(&self, on_click: impl Fn() + 'static) {
        let mut child = self.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if widget.has_css_class("folder-add") {
                self.remove(&widget);
            }
        }
        let button = gtk::Button::from_icon_name("list-add-symbolic");
        button.add_css_class("flat");
        button.add_css_class("circular");
        button.add_css_class("folder-add");
        button.set_valign(gtk::Align::Center);
        button.set_tooltip_text(Some("New Group"));
        button.update_property(&[gtk::accessible::Property::Label("New Group")]);
        button.connect_clicked(move |_| on_click());
        self.append(&button);
    }

    pub fn begin_rename(
        &self,
        button: &gtk::ToggleButton,
        current: &str,
        on_done: impl Fn(Option<String>) + 'static,
    ) {
        if button.child().is_some_and(|child| child.is::<gtk::Entry>()) {
            return;
        }
        // An entry that is not on screen cannot take the keyboard focus: GTK answers with
        // `gtk_widget_get_parent: assertion 'GTK_IS_WIDGET (widget)' failed`. Nothing was
        // changed yet, so the caller just learns that no edit happened.
        if !button.is_mapped() || button.root().is_none() {
            on_done(None);
            return;
        }
        let previous = button.child();
        let label = button.label();
        let entry = gtk::Entry::new();
        entry.add_css_class("folder-rename");
        entry.set_text(current);
        entry.set_width_chars(12);
        entry.set_max_length(64);
        entry.update_property(&[gtk::accessible::Property::Label("Group name")]);
        button.set_child(Some(&entry));

        let done = Rc::new(Cell::new(false));
        let original = current.to_string();
        let on_done = Rc::new(on_done);
        let finish: Rc<dyn Fn(bool)> = {
            let done = done.clone();
            let button = button.downgrade();
            let entry = entry.downgrade();
            Rc::new(move |escaped: bool| {
                if done.replace(true) {
                    return;
                }
                let typed = entry.upgrade().map(|e| e.text().to_string()).unwrap_or_default();
                let outcome = rename_outcome(&original, &typed, escaped);
                // This runs inside the entry's own `activate`/`focus-leave` signal. Taking the
                // focused entry out of the button, or letting `on_done` rebuild the whole bar,
                // while GTK is still moving the focus leaves it holding destroyed widgets: it
                // prints `gtk_widget_get_parent: assertion 'GTK_IS_WIDGET (widget)' failed`
                // over and over. So only the text is read here; the rest waits for the signal
                // to finish.
                let (button, previous, label, on_done) =
                    (button.clone(), previous.clone(), label.clone(), on_done.clone());
                // High priority: still after the signal returns, but ahead of the frame clock so
                // a running animation cannot hold the edit open.
                let mut work = Some(move || {
                    if let Some(button) = button.upgrade() {
                        button.set_child(previous.as_ref());
                        if let Some(label) = label.as_deref() {
                            button.set_label(label);
                        }
                    }
                    on_done(outcome);
                });
                glib::idle_add_local_full(glib::Priority::HIGH, move || {
                    if let Some(work) = work.take() {
                        work();
                    }
                    glib::ControlFlow::Break
                });
            })
        };

        let f = finish.clone();
        entry.connect_activate(move |_| f(false));
        let focus = gtk::EventControllerFocus::new();
        let f = finish.clone();
        focus.connect_leave(move |_| f(false));
        entry.add_controller(focus);
        let keys = gtk::EventControllerKey::new();
        let f = finish;
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                f(true);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        entry.add_controller(keys);

        entry.grab_focus();
        entry.select_region(0, -1);
    }

    fn begin_drag(&self, button: gtk::ToggleButton) -> bool {
        let Some(bounds) = button.compute_bounds(self) else {
            return false;
        };
        if self.imp().drag.borrow().is_some() {
            return false;
        }
        if button.child().is_some_and(|child| child.is::<gtk::Entry>()) {
            return false;
        }
        let mut tabs = Vec::new();
        let mut child = self.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            // The "+" button is not a tab: it never moves and is drawn separately.
            if widget.has_css_class("folder-add") {
                continue;
            }
            tabs.push(Tab {
                widget,
                shift: 0.,
                target: 0.,
            });
        }
        let Some(from) = tabs
            .iter()
            .position(|tab| tab.widget == *button.upcast_ref::<gtk::Widget>())
        else {
            return false;
        };
        self.imp().drag.replace(Some(Drag {
            button,
            tabs,
            from,
            to: from,
            start: bounds.x(),
            left: bounds.x(),
            active: false,
        }));
        true
    }

    fn update_drag(&self, dx: f32) {
        let mut state = self.imp().drag.borrow_mut();
        let Some(drag) = state.as_mut() else { return };
        if !drag.active {
            if dx.abs() < 8. {
                return;
            }
            drag.active = true;
            drag.button.add_css_class("dragging-folder");
        }
        // The child stays at its original allocation, so gesture deltas stay in one frame of reference.
        drag.left = drag.start + dx;
        let Some(bounds) = drag.button.compute_bounds(self) else {
            return;
        };
        let center = drag.left + bounds.width() / 2.;
        let direction = if self.direction() == gtk::TextDirection::Rtl {
            -1.
        } else {
            1.
        };
        let target = drag
            .tabs
            .iter()
            .enumerate()
            .filter(|(index, tab)| {
                *index != drag.from
                    && tab
                        .widget
                        .compute_bounds(self)
                        .is_some_and(|r| direction * (center - (r.x() + r.width() / 2.)) >= 0.)
            })
            .count()
            .clamp(1, drag.tabs.len().saturating_sub(1).max(1));
        if target != drag.to {
            drag.to = target;
            let extent = direction * (bounds.width() + self.spacing() as f32);
            let animate = self.settings().property::<bool>("gtk-enable-animations");
            for (index, tab) in drag.tabs.iter_mut().enumerate() {
                tab.target = if drag.from < index && index <= target {
                    -extent
                } else if target <= index && index < drag.from {
                    extent
                } else {
                    0.
                };
                if !animate {
                    tab.shift = tab.target;
                }
            }
            if animate {
                self.animate_tabs();
            }
        }
        self.queue_draw();
    }

    fn animate_tabs(&self) {
        if self.imp().ticking.replace(true) {
            return;
        }
        let last = Cell::new(0);
        self.add_tick_callback(move |bar, clock| {
            let now = clock.frame_time();
            let delta = now - last.replace(now);
            let amount = (delta as f32 / 85_000.).clamp(0.16, 0.45);
            let mut moving = false;
            if let Some(drag) = bar.imp().drag.borrow_mut().as_mut() {
                for tab in &mut drag.tabs {
                    let distance = tab.target - tab.shift;
                    if distance.abs() > 0.5 {
                        tab.shift += distance * amount;
                        moving = true;
                    } else {
                        tab.shift = tab.target;
                    }
                }
                bar.queue_draw();
            }
            if moving {
                glib::ControlFlow::Continue
            } else {
                bar.imp().ticking.set(false);
                glib::ControlFlow::Break
            }
        });
    }

    fn finish_drag(&self) -> Option<Drag> {
        let drag = self.imp().drag.take()?;
        drag.button.remove_css_class("dragging-folder");
        self.queue_draw();
        Some(drag)
    }

    fn snapshot_tab(&self, tab: &impl IsA<gtk::Widget>, snapshot: &gtk::Snapshot, shift: f32) {
        snapshot.save();
        snapshot.translate(&graphene::Point::new(shift, 0.));
        self.snapshot_child(tab, snapshot);
        snapshot.restore();
    }
}

pub fn icon(name:&str)->Option<&'static str>{Some(match name{"cat"=>"🐱","book"=>"📖","money"=>"💰","game"=>"🎮","light"=>"💡","like"=>"👍","note"=>"📝","palette"=>"🎨","travel"=>"🧳","sport"=>"⚽","favorite"=>"⭐","study"=>"🎓","airplane"=>"✈️","private"=>"🔒","group"=>"👥","all"=>"💬","unread"=>"📩","bots"=>"🤖","crown"=>"👑","flower"=>"🌸","home"=>"🏠","love"=>"❤️","mask"=>"🎭","party"=>"🎉","trade"=>"🤝","work"=>"💼","unmuted"=>"🔔","channels"=>"📣","custom"=>"📁","setup"=>"⚙️",_=>return None})}

/// Decides what a finished rename produces: `Some(new_name)` only for a real change.
pub(crate) fn rename_outcome(original: &str, typed: &str, escaped: bool) -> Option<String> {
    let typed = typed.trim();
    (!escaped && !typed.is_empty() && typed != original.trim()).then(|| typed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_is_none() {
        assert_eq!(rename_outcome("Work", "Work", false), None);
        assert_eq!(rename_outcome("Work", "  Work ", false), None);
    }

    #[test]
    fn empty_and_whitespace_are_none() {
        assert_eq!(rename_outcome("Work", "", false), None);
        assert_eq!(rename_outcome("Work", " \t ", false), None);
    }

    #[test]
    fn escaped_is_none() {
        assert_eq!(rename_outcome("Work", "Play", true), None);
    }

    #[test]
    fn trimmed_change() {
        assert_eq!(rename_outcome("Work", "  Play ", false), Some("Play".into()));
    }

    #[test]
    fn case_change_counts() {
        assert_eq!(rename_outcome("work", "Work", false), Some("Work".into()));
    }

    #[test]
    fn unicode() {
        assert_eq!(rename_outcome("Work", " Café 🐱 ", false), Some("Café 🐱".into()));
        assert_eq!(rename_outcome("Café", "Café", false), None);
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn add_button_is_last_and_unique() {
        adw::init().unwrap();
        let bar = FolderBar::new();
        for name in ["a", "b"] {
            bar.append(&gtk::ToggleButton::with_label(name));
        }
        bar.append_add_button(|| {});
        assert!(bar.last_child().unwrap().has_css_class("folder-add"));
        while let Some(child) = bar.first_child() {
            bar.remove(&child);
        }
        bar.append(&gtk::ToggleButton::with_label("a"));
        bar.append_add_button(|| {});
        bar.append_add_button(|| {});
        let mut count = 0;
        let mut child = bar.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            count += widget.has_css_class("folder-add") as usize;
        }
        assert_eq!(count, 1);
        assert!(bar.last_child().unwrap().has_css_class("folder-add"));
    }
}
