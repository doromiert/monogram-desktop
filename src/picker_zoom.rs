//! Shared lightweight sticker enlargement: hold picker tiles or chat stickers.
use crate::ui::Ui;
use adw::prelude::*;
use gtk::{gdk, glib};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
/// Starts loading the full-quality artwork into a picture made for this preview. The second
/// argument is called with the first frame, which is when the low-resolution tile is dropped; the
/// token is cancelled when the preview closes.
pub(crate) type Hq = Rc<dyn Fn(&gtk::Picture, Rc<dyn Fn()>, gtk::gio::Cancellable)>;
const HQ_KEY: &str = "picker-zoom-hq";

/// Registers how to load the full-quality version of what `widget` shows while it is held.
pub(crate) fn set_hq(widget: &impl IsA<gtk::Widget>, hq: Hq) {
    // SAFETY: the key is only used with this type, here and in `hq_of`.
    unsafe { widget.set_data(HQ_KEY, hq) };
}
fn hq_of(widget: &gtk::Widget) -> Option<Hq> {
    // SAFETY: see `set_hq`.
    unsafe { widget.data::<Hq>(HQ_KEY).map(|hq| hq.as_ref().clone()) }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    PickerHold,
    ChatHold,
}

pub(crate) struct PickerZoom {
    pub root: gtk::Box,
    /// Dims the whole window behind the preview.
    pub scrim: gtk::Box,
    stage: gtk::Overlay,
    picture: gtk::Picture,
    high: RefCell<Option<gtk::Picture>>,
    cancel: RefCell<Option<gtk::gio::Cancellable>>,
    active: Cell<bool>,
    /// Picker and chat previews are both driven by a held gesture.
    mode: Cell<Mode>,
    shown: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    binding: RefCell<Option<glib::Binding>>,
}
impl PickerZoom {
    pub fn new() -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_halign(gtk::Align::Center);
        root.set_valign(gtk::Align::Center);
        root.set_can_target(false);
        root.set_visible(false);
        root.add_css_class("picker-zoom");
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_can_shrink(true);
        picture.set_can_target(false);
        picture.set_size_request(240, 240);
        let stage = gtk::Overlay::new();
        // A Picture's size request is only a minimum: a chat texture can still request 1024px.
        // Keep both artwork layers out of measurement, including before the HQ frame is ready.
        let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        slot.set_size_request(240, 240);
        slot.set_can_target(false);
        stage.set_child(Some(&slot));
        stage.add_overlay(&picture);
        stage.set_measure_overlay(&picture, false);
        root.append(&stage);
        let scrim = gtk::Box::new(gtk::Orientation::Vertical, 0);
        scrim.set_can_target(false);
        scrim.set_visible(false);
        scrim.add_css_class("picker-zoom-scrim");
        Rc::new(Self {
            root,
            scrim,
            stage,
            high: RefCell::new(None),
            cancel: RefCell::new(None),
            picture,
            active: Cell::new(false),
            mode: Cell::new(Mode::PickerHold),
            shown: RefCell::new(None),
            binding: RefCell::new(None),
        })
    }
    pub fn is_active(&self) -> bool {
        self.active.get()
    }
    fn show(&self, widget: &gtk::Widget) {
        // Motion over the same tile reports again and again; keep what is already loading.
        if self.active.get() && self.shown.borrow().as_ref().and_then(|w| w.upgrade()).as_ref() == Some(widget) {
            return;
        }
        self.shown.replace(Some(widget.downgrade()));
        if let Some(binding) = self.binding.borrow_mut().take() {
            binding.unbind();
        }
        fn source_picture(widget: &gtk::Widget) -> Option<gtk::Picture> {
            if let Some(picture) = widget
                .downcast_ref::<gtk::Picture>()
                .filter(|p| p.paintable().is_some())
            {
                return Some(picture.clone());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                child = current.next_sibling();
                if let Some(p) = source_picture(&current) {
                    return Some(p);
                }
            }
            None
        }
        let hq = hq_of(widget);
        if let Some(source) = source_picture(widget) {
            if hq.is_some() {
                // A still of the tile until the full-quality frame arrives.
                self.picture.set_paintable(source.paintable().as_ref());
            } else {
                self.binding.replace(Some(
                    source
                        .bind_property("paintable", &self.picture, "paintable")
                        .sync_create()
                        .build(),
                ));
            }
            self.begin(hq);
            return;
        }

        fn artwork(widget: &gtk::Widget) -> Option<gdk::Paintable> {
            if let Some(picture) = widget.downcast_ref::<gtk::Picture>() {
                return picture.paintable();
            }
            if let Some(image) = widget.downcast_ref::<crate::widgets::AspectImage>() {
                return image.paintable();
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                child = current.next_sibling();
                if let Some(paintable) = artwork(&current) {
                    return Some(paintable);
                }
            }
            None
        }
        let content = widget.first_child().unwrap_or_else(|| widget.clone());
        self.picture.set_paintable(Some(
            &artwork(&content)
                .unwrap_or_else(|| gtk::WidgetPaintable::new(Some(&content)).upcast()),
        ));
        self.begin(hq);
    }
    fn begin(&self, hq: Option<Hq>) {
        self.end_high();
        self.active.set(true);
        self.scrim.set_visible(true);
        self.root.set_visible(true);
        let Some(hq) = hq else { return };
        // A new picture for every preview, so nothing keeps loading after it closes.
        let high = gtk::Picture::new();
        high.set_content_fit(gtk::ContentFit::Contain);
        high.set_can_shrink(true);
        high.set_can_target(false);
        high.set_size_request(240, 240);
        self.stage.add_overlay(&high);
        self.stage.set_measure_overlay(&high, false);
        let cancel = gtk::gio::Cancellable::new();
        let low = self.picture.downgrade();
        let ready: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(low) = low.upgrade() {
                low.set_paintable(gdk::Paintable::NONE);
            }
        });
        self.high.replace(Some(high.clone()));
        self.cancel.replace(Some(cancel.clone()));
        hq(&high, ready, cancel);
    }
    fn end_high(&self) {
        if let Some(cancel) = self.cancel.borrow_mut().take() {
            cancel.cancel();
        }
        if let Some(high) = self.high.borrow_mut().take() {
            self.stage.remove_overlay(&high);
        }
    }
    pub fn hide(&self) {
        if let Some(binding) = self.binding.borrow_mut().take() {
            binding.unbind();
        }
        self.end_high();
        self.shown.replace(None);
        self.active.set(false);
        self.mode.set(Mode::PickerHold);
        self.root.set_visible(false);
        self.scrim.set_visible(false);
        self.picture.set_paintable(gdk::Paintable::NONE);
    }
    fn hide_source(&self, widget: &gtk::Widget) {
        let shown = self.shown.borrow().as_ref().and_then(|w| w.upgrade());
        if shown.as_ref() == Some(widget) {
            self.hide();
        }
    }
    pub fn install(self: &Rc<Self>, ui: &Rc<Ui>) {
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(ui);
        motion.connect_motion(move |controller, x, y| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if !ui.picker_zoom.is_active() || ui.picker_zoom.mode.get() != Mode::PickerHold {
                return;
            }
            if !controller
                .current_event_state()
                .contains(gdk::ModifierType::BUTTON1_MASK)
            {
                ui.picker_zoom.hide();
                return;
            }
            let Some(mut widget) = ui.window.pick(x, y, gtk::PickFlags::DEFAULT) else {
                return;
            };
            loop {
                if widget.has_css_class("picker-previewable") {
                    ui.picker_zoom.show(&widget);
                    return;
                }
                let Some(parent) = widget.parent() else {
                    return;
                };
                widget = parent;
            }
        });
        ui.window.add_controller(motion);
        let release = gtk::EventControllerLegacy::new();
        release.set_propagation_phase(gtk::PropagationPhase::Capture);
        let zoom = Rc::downgrade(self);
        release.connect_event(move |_, event| {
            let Some(zoom) = zoom.upgrade().filter(|zoom| zoom.is_active()) else {
                return glib::Propagation::Proceed;
            };
            if matches!(event.event_type(), gdk::EventType::ButtonRelease | gdk::EventType::TouchEnd | gdk::EventType::TouchCancel) {
                zoom.hide();
            }
            glib::Propagation::Proceed
        });
        ui.window.add_controller(release);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let zoom = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(zoom) = zoom.upgrade().filter(|zoom| zoom.is_active())
            {
                zoom.hide();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        ui.window.add_controller(keys);
        let zoom = Rc::downgrade(self);
        ui.window.connect_is_active_notify(move |window| {
            if !window.is_active() {
                if let Some(zoom) = zoom.upgrade() {
                    zoom.hide();
                }
            }
        });
    }
}
/// Chat stickers use the same hold-to-preview behavior as sticker-list tiles.
pub(crate) fn attach_chat(ui: &Rc<Ui>, button: &gtk::Button) {
    let hold = gtk::GestureLongPress::new();
    hold.set_button(gdk::BUTTON_PRIMARY);
    hold.set_delay_factor(0.7);
    hold.set_propagation_phase(gtk::PropagationPhase::Capture);
    let zoom = Rc::downgrade(&ui.picker_zoom);
    let target = button.downgrade();
    hold.connect_pressed(move |gesture, _, _| {
        if let (Some(zoom), Some(target)) = (zoom.upgrade(), target.upgrade()) {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            zoom.mode.set(Mode::ChatHold);
            zoom.show(target.upcast_ref());
        }
    });
    button.add_controller(hold);

    let zoom = Rc::downgrade(&ui.picker_zoom);
    button.connect_unmap(move |button| {
        if let Some(zoom) = zoom.upgrade() {
            zoom.hide_source(button.upcast_ref());
        }
    });
}

/// Re-decode authenticated image/TGS artwork at sticker resolution, not the bubble's thumbnail
/// resolution. The disposable high-quality picture owns playback, which stops when it closes.
pub(crate) fn set_file_hq(
    widget: &impl IsA<gtk::Widget>,
    path: std::path::PathBuf,
    file: crate::file_share::Attachment,
) {
    set_hq(widget, Rc::new(move |picture, ready, cancel| {
        let (path, file) = (path.clone(), file.clone());
        crate::image_loader::play_input(
            picture, 512, move |_| !cancel.is_cancelled(),
            move |picture, texture| {
                picture.set_paintable(Some(&texture));
                ready();
            },
            true,
            move || crate::downloads::verified_input(
                &path, &file, &std::sync::atomic::AtomicBool::new(false),
            ),
        );
    }));
}

pub(crate) fn attach(ui: &Rc<Ui>, button: &gtk::Button, skip: Rc<Cell<bool>>) {
    button.add_css_class("picker-previewable");
    let press = gtk::GestureLongPress::new();
    press.set_button(1);
    press.set_delay_factor(0.7);
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(ui);
    let target = button.downgrade();
    press.connect_pressed(move |gesture, _, _| {
        if gesture
            .current_event_state()
            .contains(gdk::ModifierType::ALT_MASK)
        {
            return;
        }
        if let (Some(ui), Some(button)) = (weak.upgrade(), target.upgrade()) {
            skip.set(true);
            gesture.set_state(gtk::EventSequenceState::Claimed);
            ui.picker_zoom.mode.set(Mode::PickerHold);
            ui.picker_zoom.show(button.upcast_ref());
        }
    });
    button.add_controller(press);
    let weak = Rc::downgrade(ui);
    button.connect_unmap(move |button| {
        if let Some(ui) = weak.upgrade() {
            ui.picker_zoom.hide_source(button.upcast_ref());
        }
    });
}
