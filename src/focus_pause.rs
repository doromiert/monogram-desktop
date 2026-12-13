//! Stops video and animation while the window is not the active one, and goes on afterwards.
//!
//! Only what this module itself stopped is resumed, so a video the person paused stays paused.
//! Preferences → Behavior → Media has the switch; it is on by default.
use gtk::{glib, glib::prelude::*, prelude::*};
use std::cell::RefCell;

pub(crate) const PAUSE_WHEN_UNFOCUSED: &str = "pause_when_unfocused";

/// Whether the stored setting asks to pause. Anything but an explicit "false" does.
pub(crate) fn enabled(setting: &str) -> bool {
    setting != "false"
}

thread_local! {
    static STREAMS: RefCell<Vec<glib::WeakRef<gtk::MediaStream>>> = const { RefCell::new(Vec::new()) };
    static STOPPED: RefCell<Vec<glib::WeakRef<gtk::MediaStream>>> = const { RefCell::new(Vec::new()) };
}

thread_local! {
    /// Open viewers (photo/video and story). What a person opened on purpose plays, whatever the
    /// "previews off" state of the chat behind it.
    static VIEWERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Players the person started by clicking them.
    static EXPLICIT: RefCell<Vec<glib::WeakRef<gtk::MediaStream>>> = const { RefCell::new(Vec::new()) };
    static BLURRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PREVIEWS_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether media previews (playing video and animation) are disabled: that is the case while
/// media opens in another app, and always in a build without the viewer.
pub(crate) fn previews_disabled(external_setting: &str) -> bool {
    crate::media::opens_externally(external_setting)
}

/// Turns previews off or on, live: switching off stops everything playing now, and nothing
/// tracked can start until it is switched on again. Switching on does not restart anything.
pub(crate) fn set_previews_off(off: bool) {
    if PREVIEWS_OFF.replace(off) == off || !off {
        return;
    }
    let playing: Vec<_> = STREAMS.with_borrow(|all| all.iter().filter_map(|weak| weak.upgrade()).filter(|m| m.is_playing() && held(m)).collect());
    for media in playing {
        media.pause();
    }
    STOPPED.with_borrow_mut(Vec::clear);
}

pub(crate) fn previews_off() -> bool {
    PREVIEWS_OFF.get()
}

/// True while video and animation must not advance: the window is not active (and the setting
/// asks to pause), or previews are off. Every animation loop checks this before each frame.
pub(crate) fn frozen() -> bool {
    BLURRED.get() || (PREVIEWS_OFF.get() && VIEWERS.get() == 0)
}

/// Whether `media` must not play right now. A player the person started, and anything shown in
/// an open viewer, is not held by "previews off"; an unfocused window still holds everything.
pub(crate) fn held(media: &gtk::MediaStream) -> bool {
    BLURRED.get() || (PREVIEWS_OFF.get() && VIEWERS.get() == 0 && !is_explicit(media))
}

/// The person clicked this player to play it: "previews off" does not apply to it any more.
pub(crate) fn mark_explicit(media: &gtk::MediaStream) {
    EXPLICIT.with_borrow_mut(|all| {
        all.retain(|weak| weak.upgrade().is_some());
        if !all.iter().any(|weak| weak.upgrade().as_ref() == Some(media)) {
            all.push(media.downgrade());
        }
    });
}

fn is_explicit(media: &gtk::MediaStream) -> bool {
    EXPLICIT.with_borrow(|all| all.iter().any(|weak| weak.upgrade().as_ref() == Some(media)))
}

/// Held by a viewer for as long as it exists.
pub(crate) struct ViewerGuard;
impl ViewerGuard {
    pub(crate) fn new() -> Self {
        VIEWERS.set(VIEWERS.get() + 1);
        Self
    }
}
impl Drop for ViewerGuard {
    fn drop(&mut self) {
        VIEWERS.set(VIEWERS.get().saturating_sub(1));
    }
}

/// Remembers a player so that a lost focus or disabled previews can stop it.
pub(crate) fn track(media: &gtk::MediaStream) {
    STREAMS.with_borrow_mut(|all| {
        all.retain(|weak| weak.upgrade().is_some());
        all.push(media.downgrade());
    });
    media.connect_playing_notify(|media| {
        if held(media) && media.is_playing() {
            media.pause();
        }
    });
    if held(media) {
        media.pause();
    }
}

/// Pauses every playing tracked stream.
pub(crate) fn stop_all() {
    BLURRED.set(true);
    let playing: Vec<_> = STREAMS.with_borrow(|all| all.iter().filter_map(|weak| weak.upgrade()).filter(|m| m.is_playing()).collect());
    for media in &playing {
        media.pause();
    }
    STOPPED.with_borrow_mut(|stopped| stopped.extend(playing.iter().map(|m| m.downgrade())));
}

/// Plays again what [`stop_all`] stopped, unless something else started it meanwhile.
pub(crate) fn resume_all() {
    BLURRED.set(false);
    let stopped = STOPPED.with_borrow_mut(std::mem::take);
    for media in stopped.into_iter().filter_map(|weak| weak.upgrade()) {
        if !media.is_playing() && !held(&media) {
            media.play();
        }
    }
}

thread_local! {
    static PROGRESSIVE: std::cell::Cell<Option<(String, crate::progressive_video_ui::Place)>> = const { std::cell::Cell::new(None) };
}

/// The window lost focus (or got it back). `ui` supplies the preference and the progressive player.
/// Applies the stored "open media in another app" choice, at startup and whenever it changes.
pub(crate) fn apply_external_setting(ui: &crate::ui::Ui) {
    let off = previews_disabled(&ui.store.pref(crate::media::OPEN_EXTERNALLY, "false"));
    set_previews_off(off);
    if off {
        PROGRESSIVE.with(|stopped| {
            stopped.take();
            ui.progressive.blur(stopped);
            stopped.take();
        });
    }
}

pub(crate) fn window_focus_changed(ui: &crate::ui::Ui, active: bool) {
    if active {
        PROGRESSIVE.with(|stopped| {
            if previews_off() {
                stopped.take();
            } else {
                ui.progressive.focus(stopped)
            }
        });
        resume_all();
    } else if enabled(&ui.store.pref(PAUSE_WHEN_UNFOCUSED, "true")) {
        PROGRESSIVE.with(|stopped| ui.progressive.blur(stopped));
        stop_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::{gio, prelude::*};
    mod fake {
        use gtk::{gdk::subclass::prelude::*, glib, prelude::*, subclass::prelude::*};
        mod imp {
            use super::*;
            #[derive(Default)]
            pub struct Fake;
            #[glib::object_subclass]
            impl ObjectSubclass for Fake {
                const NAME: &'static str = "MonogramFocusFakeStream";
                type Type = super::Fake;
                type ParentType = gtk::MediaStream;
                type Interfaces = (gtk::gdk::Paintable,);
            }
            impl ObjectImpl for Fake {}
            impl PaintableImpl for Fake {
                fn snapshot(&self, _: &gtk::gdk::Snapshot, _: f64, _: f64) {}
            }
            impl MediaStreamImpl for Fake {
                fn play(&self) -> bool {
                    true
                }
                fn pause(&self) {}
            }
        }
        glib::wrapper! { pub struct Fake(ObjectSubclass<imp::Fake>) @extends gtk::MediaStream, @implements gtk::gdk::Paintable; }
        impl Fake {
            pub fn new() -> Self {
                let fake: Self = glib::Object::new();
                fake.stream_prepared(false, true, false, 0);
                fake
            }
        }
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn losing_focus_pauses_only_what_played_and_focus_resumes_only_that() {
        let (playing, paused) = (fake::Fake::new(), fake::Fake::new());
        let (a, b): (&gtk::MediaStream, &gtk::MediaStream) = (playing.upcast_ref(), paused.upcast_ref());
        track(a);
        track(b);
        a.play();
        assert!(a.is_playing() && !b.is_playing());
        stop_all();
        assert!(!a.is_playing() && !b.is_playing());
        resume_all();
        assert!(a.is_playing(), "what was stopped plays again");
        assert!(!b.is_playing(), "what the person had paused stays paused");
        // Something that started again by itself is left alone and a second resume does nothing.
        stop_all();
        a.play();
        resume_all();
        assert!(a.is_playing());
    }
    fn pair() -> (fake::Fake, fake::Fake) {
        set_previews_off(false);
        (fake::Fake::new(), fake::Fake::new())
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn disabling_previews_stops_playing_media_live_and_blocks_new_playback() {
        let (a, b) = pair();
        let (a, b): (&gtk::MediaStream, &gtk::MediaStream) = (a.upcast_ref(), b.upcast_ref());
        track(a);
        a.play();
        set_previews_off(true);
        assert!(!a.is_playing(), "playing media stops the moment previews go off");
        a.play();
        assert!(!a.is_playing(), "and cannot be started");
        track(b);
        b.play();
        assert!(!b.is_playing(), "a player created later is held too");
        set_previews_off(false);
        assert!(!a.is_playing() && !b.is_playing(), "switching back on restarts nothing");
        a.play();
        assert!(a.is_playing(), "but playback works again");
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn a_stream_tracked_while_previews_are_off_starts_paused() {
        let (a, _) = pair();
        let a: &gtk::MediaStream = a.upcast_ref();
        a.play();
        set_previews_off(true);
        track(a);
        assert!(!a.is_playing());
        set_previews_off(false);
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn focus_returning_does_not_revive_media_while_previews_are_off() {
        let (a, _) = pair();
        let a: &gtk::MediaStream = a.upcast_ref();
        track(a);
        a.play();
        stop_all();
        set_previews_off(true);
        resume_all();
        assert!(!a.is_playing(), "previews off wins over resuming after focus");
        set_previews_off(false);
        resume_all();
        assert!(!a.is_playing(), "the stopped list is not kept across a disable");
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn turning_previews_off_twice_or_on_when_never_off_is_harmless() {
        let (a, _) = pair();
        let a: &gtk::MediaStream = a.upcast_ref();
        track(a);
        a.play();
        set_previews_off(false);
        assert!(a.is_playing(), "off->off changes nothing");
        set_previews_off(true);
        set_previews_off(true);
        assert!(!a.is_playing() && previews_off());
        set_previews_off(false);
        assert!(!previews_off());
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn every_animation_loop_sees_the_window_lose_and_regain_focus() {
        set_previews_off(false);
        resume_all();
        assert!(!frozen());
        stop_all();
        assert!(frozen(), "losing focus freezes animation loops");
        resume_all();
        assert!(!frozen(), "focus unfreezes them");
        set_previews_off(true);
        assert!(frozen());
        stop_all();
        resume_all();
        assert!(frozen(), "regaining focus never thaws what disabled previews hold");
        set_previews_off(false);
        assert!(!frozen());
    }
    #[gtk::test]
    #[ignore = "requires private GTK display (tools/headless-gtk-test.sh)"]
    fn the_window_focus_hook_follows_the_preference() {
        let app = adw::Application::builder().application_id("com.negzero.MonogramFocusHookFixture").flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = crate::ui::Ui::new(&app, true);
        set_previews_off(false);
        resume_all();
        ui.store.set_pref(PAUSE_WHEN_UNFOCUSED, "false").unwrap();
        window_focus_changed(&ui, false);
        assert!(!frozen(), "switched off: losing focus changes nothing");
        ui.store.set_pref(PAUSE_WHEN_UNFOCUSED, "true").unwrap();
        window_focus_changed(&ui, false);
        assert!(frozen());
        window_focus_changed(&ui, true);
        assert!(!frozen());
        // Focus returning without a loss, or twice, is harmless.
        window_focus_changed(&ui, true);
        assert!(!frozen());
    }
    #[gtk::test]
    #[ignore = "requires private GTK display with a compositor (tools/headless-gtk-test.sh)"]
    fn a_real_focus_change_between_windows_freezes_and_thaws_animation() {
        let app = adw::Application::builder().application_id("com.negzero.MonogramRealFocusFixture").flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let ui = crate::ui::Ui::new(&app, true);
        set_previews_off(false);
        resume_all();
        let ctx = glib::MainContext::default();
        let wait = |ready: &dyn Fn() -> bool| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while std::time::Instant::now() < end && !ready() {
                ctx.iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            ready()
        };
        ui.window.present();
        assert!(wait(&|| ui.window.is_active()), "the compositor gives the app window focus");
        assert!(!frozen());
        let other = gtk::Window::new();
        other.present();
        assert!(wait(&|| !ui.window.is_active()), "another window takes focus");
        assert!(wait(&|| frozen()), "the app froze its animation when it lost focus");
        ui.window.present();
        assert!(wait(&|| ui.window.is_active()));
        assert!(wait(&|| !frozen()), "and thawed when focus came back");
        other.close();
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn a_video_the_person_clicked_plays_even_while_previews_are_off() {
        let (auto, clicked) = pair();
        let (auto, clicked): (&gtk::MediaStream, &gtk::MediaStream) = (auto.upcast_ref(), clicked.upcast_ref());
        track(auto);
        track(clicked);
        set_previews_off(true);
        mark_explicit(clicked);
        mark_explicit(clicked); // twice is the same as once
        auto.play();
        clicked.play();
        assert!(!auto.is_playing(), "autoplay stays held");
        assert!(clicked.is_playing(), "a click is honoured");
        set_previews_off(false);
        set_previews_off(true);
        assert!(clicked.is_playing(), "turning previews off later does not stop what was clicked");
        set_previews_off(false);
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn an_open_viewer_plays_while_previews_are_off_and_the_hold_returns_when_it_closes() {
        let (a, _) = pair();
        let a: &gtk::MediaStream = a.upcast_ref();
        track(a);
        set_previews_off(true);
        assert!(frozen());
        let first = ViewerGuard::new();
        let second = ViewerGuard::new();
        assert!(!frozen(), "a viewer lifts the hold");
        a.play();
        assert!(a.is_playing());
        drop(first);
        assert!(!frozen(), "one viewer closing leaves the other open");
        drop(second);
        assert!(frozen(), "the hold is back when none is left");
        drop(ViewerGuard::new());
        assert!(frozen());
        set_previews_off(false);
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn an_unfocused_window_holds_even_clicked_media_and_viewers() {
        let (a, _) = pair();
        let a: &gtk::MediaStream = a.upcast_ref();
        track(a);
        mark_explicit(a);
        let _viewer = ViewerGuard::new();
        a.play();
        stop_all();
        assert!(frozen() && !a.is_playing(), "focus loss pauses it");
        a.play();
        assert!(!a.is_playing(), "and nothing can restart it meanwhile");
        resume_all();
        assert!(a.is_playing(), "it plays again on focus");
    }
    #[gtk::test]
    #[ignore = "requires a GTK display (tools/headless-gtk-test.sh)"]
    fn closing_the_last_viewer_does_not_underflow() {
        let guard = ViewerGuard::new();
        drop(guard);
        drop(ViewerGuard::new());
        set_previews_off(true);
        assert!(frozen());
        set_previews_off(false);
    }
    #[test]
    fn previews_follow_the_setting_and_the_build() {
        assert!(previews_disabled("true"));
        assert_eq!(previews_disabled("false"), !cfg!(feature = "preview"));
        assert_eq!(previews_disabled(""), !cfg!(feature = "preview"));
        assert_eq!(previews_disabled("garbage"), !cfg!(feature = "preview"));
    }
    #[test]
    fn only_an_explicit_false_turns_it_off() {
        assert!(enabled("true") && enabled("") && enabled("on"));
        assert!(!enabled("false"));
    }
}

