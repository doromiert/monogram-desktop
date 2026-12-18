//! Profile picture with a standardized presence circle.
//!
//! [`ProfileAvatar`] wraps an [`adw::Avatar`] and draws a status circle over its bottom-right
//! corner. The circle is sized from the avatar, never fixed: its diameter is at most
//! [`DOT_MAX_RATIO`] (35%) of the avatar's size, so a 28px header avatar gets a 9px dot instead of
//! a 12px one that would cover 43% of it.
//!
//! The geometry lives in this file and nowhere else: change [`DOT_MAX_RATIO`] or
//! [`dot_diameter`] to restyle every profile picture at once. The colours and the border are
//! in `assets/style.css` under `.presence-dot`; the size is set from code, not CSS.
//!
//! The presence enum ([`Presence`]) stays in `components.rs`; `components` re-exports this widget
//! as `PresenceAvatar` so existing call sites keep compiling.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::components::Presence;

/// Largest diameter of the status circle as a fraction of the avatar's size.
pub const DOT_MAX_RATIO: f64 = 0.35;

/// Smallest status circle we draw, so tiny avatars still show a visible dot.
const DOT_MIN_PX: i32 = 6;

/// Diameter of the status circle for an avatar of `avatar_size` pixels:
/// `floor(avatar_size * DOT_MAX_RATIO)`, but at least [`DOT_MIN_PX`].
pub fn dot_diameter(avatar_size: i32) -> i32 {
    // The epsilon keeps exact products such as 40 * 0.35 = 14 from floating down to 13.
    let scaled = (f64::from(avatar_size) * DOT_MAX_RATIO + 1e-9).floor() as i32;
    scaled.max(DOT_MIN_PX)
}

mod profile_imp {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(glib::Properties, Default)]
    #[properties(wrapper_type = super::ProfileAvatar)]
    pub struct ProfileAvatar {
        #[property(get, set = Self::set_presence, explicit_notify, builder(Presence::Online))]
        presence: Cell<Presence>,
        pub overlay: gtk::Overlay,
        pub dot: RefCell<Option<gtk::Box>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ProfileAvatar {
        const NAME: &'static str = "MonogramProfileAvatar";
        type Type = super::ProfileAvatar;
        type ParentType = adw::Bin;
    }

    #[glib::derived_properties]
    impl ObjectImpl for ProfileAvatar {
        fn constructed(&self) {
            self.parent_constructed();
            let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            dot.add_css_class("presence-dot");
            dot.add_css_class(self.presence.get().class());
            dot.set_tooltip_text(Some(self.presence.get().meaning()));
            // Always the bottom-right corner, flush with the avatar edge.
            dot.set_halign(gtk::Align::End);
            dot.set_valign(gtk::Align::End);
            dot.set_margin_start(0);
            dot.set_margin_end(0);
            dot.set_margin_top(0);
            dot.set_margin_bottom(0);
            dot.set_can_target(false);
            self.overlay.add_overlay(&dot);
            self.obj().set_child(Some(&self.overlay));
            // The widget is exactly the picture, never stretched to its container: the circle is
            // pinned to this widget's corner, so a stretched widget would move it off the picture.
            // A caller may still choose another alignment (the profile banner does).
            self.obj().set_halign(gtk::Align::Center);
            self.obj().set_valign(gtk::Align::Center);
            self.dot.replace(Some(dot));
        }
    }
    impl WidgetImpl for ProfileAvatar {}
    impl BinImpl for ProfileAvatar {}

    impl ProfileAvatar {
        fn set_presence(&self, value: Presence) {
            let previous = self.presence.replace(value);
            if previous == value {
                return;
            }
            if let Some(dot) = self.dot.borrow().as_ref() {
                dot.remove_css_class(previous.class());
                dot.add_css_class(value.class());
                // Colour alone must not carry the meaning.
                dot.set_tooltip_text(Some(value.meaning()));
            }
            self.obj().update_property(&[gtk::accessible::Property::Label(&format!("Status: {}", value.meaning()))]);
            self.obj().notify_presence();
        }
    }
}

glib::wrapper! {
    pub struct ProfileAvatar(ObjectSubclass<profile_imp::ProfileAvatar>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ProfileAvatar {
    pub fn new(avatar: &adw::Avatar) -> Self {
        let this: Self = glib::Object::new();
        this.set_avatar(avatar);
        this
    }
    /// Show or hide the circle (a privacy option can turn status off without changing the avatar).
    pub fn set_dot_visible(&self, visible: bool) {
        if let Some(dot) = self.imp().dot.borrow().as_ref() {
            dot.set_visible(visible);
        }
    }
    pub fn dot_visible(&self) -> bool {
        self.imp().dot.borrow().as_ref().is_some_and(|dot| dot.is_visible())
    }
    /// Swap the picture (a recycled list row binds a new person) and keep the dot on top.
    /// The circle is resized to the new picture, since a recycled row may bind another size.
    pub fn set_avatar(&self, avatar: &adw::Avatar) {
        self.imp().overlay.set_child(Some(avatar));
        if let Some(dot) = self.imp().dot.borrow().as_ref() {
            let d = dot_diameter(avatar.size());
            dot.set_size_request(d, d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The circle as GTK really draws it (border included) is never beyond 35% of the picture
    /// and sits in the bottom-right corner, for every avatar size the app uses.
    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn rendered_circle_is_within_35_percent_in_the_bottom_right() {
        use gtk::prelude::*;
        adw::init().unwrap();
        let css = gtk::CssProvider::new();
        css.load_from_path(crate::widgets::asset("style.css"));
        gtk::style_context_add_provider_for_display(
            &gtk::gdk::Display::default().unwrap(),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let window = gtk::Window::new();
        let mut shown = Vec::new();
        let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
        for size in [28, 40, 44, 72] {
            let avatar = ProfileAvatar::new(&adw::Avatar::new(size, Some("A"), true));
            column.append(&avatar);
            shown.push((size, avatar));
        }
        window.set_child(Some(&column));
        window.present();
        let context = gtk::glib::MainContext::default();
        for _ in 0..200 {
            context.iteration(false);
        }
        for (size, avatar) in shown {
            let dot = avatar.imp().dot.borrow().clone().unwrap();
            // Outer size, border included (`width()` is only the inside).
            let bounds = dot.compute_bounds(&avatar).unwrap();
            let (w, h) = (bounds.width().round() as i32, bounds.height().round() as i32);
            assert_eq!(w, h, "{size}px avatar: the circle is round");
            assert!(w as f64 <= size as f64 * DOT_MAX_RATIO + 1e-9, "{size}px avatar: {w}px circle is over 35%");
            assert!(w >= 5, "{size}px avatar: {w}px circle is unreadably small");
            assert_eq!(bounds.x().round() as i32 + w, avatar.width(), "{size}px avatar: not at the right edge");
            assert_eq!(bounds.y().round() as i32 + h, avatar.height(), "{size}px avatar: not at the bottom edge");
        }
    }

    #[test]
    fn dot_diameter_matches_the_standard_sizes() {
        assert_eq!(dot_diameter(28), 9);
        assert_eq!(dot_diameter(40), 14);
        assert_eq!(dot_diameter(44), 15);
        assert_eq!(dot_diameter(72), 25);
    }

    #[test]
    fn dot_never_exceeds_a_third_of_the_avatar() {
        for size in 20..=128 {
            let d = dot_diameter(size);
            assert!(f64::from(d) <= f64::from(size) * DOT_MAX_RATIO + 1e-9, "size {size} gives dot {d}");
        }
    }

    #[test]
    fn dot_has_a_floor_for_tiny_avatars() {
        assert_eq!(dot_diameter(0), DOT_MIN_PX);
        assert_eq!(dot_diameter(10), DOT_MIN_PX);
    }
}
