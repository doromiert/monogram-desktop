//! Look for stable desktop releases without blocking GTK. Packaged applications
//! still update through their package manager, never by rewriting the running binary.
use crate::ui::Ui;
use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;
use std::time::{Duration, Instant};

const API: &str = "https://api.github.com/repos/doromiert/monogram-desktop/releases/latest";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const HOUR: Duration = Duration::from_secs(60 * 60);
const RETRY: Duration = Duration::from_secs(15 * 60);
const LIMIT: usize = 1024 * 1024;
const ACK: &str = "I acknowledge that the version of Monogram I’m using is outdated and potentially broken, and that my bug reports should be ignored.";

#[derive(Default)]
pub(crate) struct Updates {
    next_check: Option<Instant>,
    pending: Option<String>,
    last_prompt: Option<(String, Instant)>,
    last_input: Option<Instant>,
    checking: bool,
    manual: bool,
}

impl Updates {
    fn start(&mut self, now: Instant, manual: bool) -> bool {
        self.manual |= manual;
        if self.checking || (!manual && self.next_check.is_some_and(|when| now < when)) {
            return false;
        }
        self.checking = true;
        true
    }

    fn complete(&mut self, now: Instant, result: &Result<Release, ()>) -> bool {
        self.checking = false;
        self.next_check = Some(now + if result.is_ok() { HOUR } else { RETRY });
        self.pending = match result {
            Ok(Release::New(tag)) => Some(tag.clone()),
            _ => None,
        };
        std::mem::take(&mut self.manual)
    }

    fn reminder(&self, now: Instant, manual: bool) -> Option<String> {
        let tag = self.pending.as_ref()?;
        if !manual
            && (self
                .last_input
                .is_some_and(|at| now.duration_since(at) < Duration::from_secs(5))
                || self
                    .last_prompt
                    .as_ref()
                    .is_some_and(|(version, at)| version == tag && now.duration_since(*at) < HOUR))
        {
            return None;
        }
        Some(tag.clone())
    }
}

#[derive(Debug, PartialEq)]
enum Release {
    New(String),
    Current,
    Unpublished,
}

fn version(tag: &str) -> Option<[u32; 3]> {
    if tag.len() > 30 {
        return None;
    }
    let parts: [&str; 3] = tag
        .strip_prefix('v')
        .unwrap_or(tag)
        .split('.')
        .collect::<Vec<_>>()
        .try_into()
        .ok()?;
    if parts
        .iter()
        .any(|v| v.is_empty() || v.len() > 9 || !v.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Some([
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    ])
}

fn parse(data: &[u8], installed: &str) -> Result<Release, ()> {
    #[derive(serde::Deserialize)]
    struct Published {
        tag_name: String,
        draft: bool,
        prerelease: bool,
    }
    let item: Published = serde_json::from_slice(data).map_err(|_| ())?;
    if item.draft || item.prerelease {
        return Err(());
    }
    if version(&item.tag_name).ok_or(())? > version(installed).ok_or(())? {
        Ok(Release::New(item.tag_name))
    } else {
        Ok(Release::Current)
    }
}

fn fetch() -> Result<Release, ()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ())?
        .block_on(async {
            let mut response = reqwest::Client::builder()
                .user_agent(concat!("Monogram-Desktop/", env!("CARGO_PKG_VERSION")))
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(15))
                .build()
                .map_err(|_| ())?
                .get(API)
                .send()
                .await
                .map_err(|_| ())?;
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                return Ok(Release::Unpublished);
            }
            if !response.status().is_success()
                || response.content_length().is_some_and(|n| n > LIMIT as u64)
            {
                return Err(());
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
                if chunk.len() > LIMIT - bytes.len() {
                    return Err(());
                }
                bytes.extend_from_slice(&chunk);
            }
            parse(&bytes, VERSION)
        })
}

pub(crate) fn install(ui: &Rc<Ui>) {
    if ui.smoke || std::env::var_os("MONOGRAM_CAPTURE_PATH").is_some() {
        return;
    }
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(ui);
    keys.connect_key_pressed(move |_, _, _, _| {
        if let Some(ui) = weak.upgrade() {
            ui.updates.borrow_mut().last_input = Some(Instant::now());
        }
        glib::Propagation::Proceed
    });
    ui.window.add_controller(keys);
    let weak = Rc::downgrade(ui);
    ui.window.connect_is_active_notify(move |window| {
        if window.is_active()
            && let Some(ui) = weak.upgrade()
        {
            check(&ui, false);
        }
    });
    let weak = Rc::downgrade(ui);
    glib::timeout_add_seconds_local(15, move || {
        let Some(ui) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if ui.window.is_active() {
            check(&ui, false);
        }
        glib::ControlFlow::Continue
    });
    check(ui, false);
}

pub(crate) fn check(ui: &Rc<Ui>, manual: bool) {
    if manual {
        ui.notice("Checking for updates…");
    }
    let start = ui.updates.borrow_mut().start(Instant::now(), manual);
    if !start {
        if !ui.updates.borrow().checking {
            remind(ui, false);
        }
        return;
    }
    let weak = Rc::downgrade(ui);
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(fetch).await.unwrap_or(Err(()));
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let manual = ui.updates.borrow_mut().complete(Instant::now(), &result);
        match result {
            Ok(Release::New(_)) => remind(&ui, manual),
            Ok(Release::Current) if manual => ui.notice("Monogram is up to date."),
            Ok(Release::Unpublished) if manual => {
                ui.notice("No desktop release has been published yet.")
            }
            Err(()) if manual => ui.notice("Couldn’t check for updates. Try again later."),
            _ => (),
        }
    });
}

fn prompt(tag: &str) -> adw::AlertDialog {
    let available = tag.strip_prefix('v').unwrap_or(tag);
    let body = format!(
        "You’re using Monogram {VERSION}. Version {available} is available. If you installed Monogram with a package manager, update it there."
    );
    let dialog = adw::AlertDialog::builder()
        .heading("Update Monogram?")
        .body(body)
        .can_close(false)
        .build();
    dialog.add_responses(&[("later", "Remind Me Later"), ("update", "Update")]);
    dialog.set_response_appearance("update", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("later", false);
    dialog.set_close_response("later");
    // AdwAlertDialog emits the button response even when can-close blocks
    // the accompanying close. Only the affirmative action bypasses that gate.
    dialog.connect_response(Some("update"), |dialog, _| {
        if !dialog.can_close() {
            dialog.force_close();
        }
    });
    let acknowledgement = gtk::CheckButton::new();
    let label = gtk::Label::builder()
        .label(ACK)
        .wrap(true)
        .xalign(0.)
        .max_width_chars(40)
        .build();
    acknowledgement.set_child(Some(&label));
    acknowledgement.update_property(&[gtk::accessible::Property::Label(ACK)]);
    let weak = dialog.downgrade();
    acknowledgement.connect_toggled(move |button| {
        if let Some(dialog) = weak.upgrade() {
            dialog.set_response_enabled("later", button.is_active());
            dialog.set_can_close(button.is_active());
        }
    });
    dialog.set_extra_child(Some(&acknowledgement));
    dialog
}

fn remind(ui: &Rc<Ui>, manual: bool) {
    let now = Instant::now();
    let Some(tag) = ui.updates.borrow().reminder(now, manual) else {
        return;
    };
    if !ui.window.is_active()
        || ui.window.visible_dialog().is_some()
        || ui
            .voice
            .borrow()
            .as_ref()
            .is_some_and(|voice| voice.recording())
    {
        return;
    }
    let dialog = prompt(&tag);
    ui.updates.borrow_mut().last_prompt = Some((tag.clone(), now));
    let weak = Rc::downgrade(ui);
    dialog.connect_response(Some("update"), move |_, _| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        // Never follow a user-controlled URL from the API.
        let url = format!("https://github.com/doromiert/monogram-desktop/releases/tag/{tag}");
        let weak = Rc::downgrade(&ui);
        gtk::UriLauncher::new(&url).launch(
            Some(&ui.window),
            None::<&gio::Cancellable>,
            move |result| {
                if result.is_err()
                    && let Some(ui) = weak.upgrade()
                {
                    ui.notice("Couldn’t open the release page. Check your default browser.");
                }
            },
        );
    });
    dialog.present(Some(&ui.window));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_newer_public_release_prompts() {
        let published = |tag: &str, draft: bool, pre: bool| {
            parse(&serde_json::to_vec(&serde_json::json!({"tag_name":tag,"draft":draft,"prerelease":pre,"html_url":"https://example.invalid/"})).unwrap(),"0.3.9")
        };
        assert_eq!(
            published("v0.3.10", false, false),
            Ok(Release::New("v0.3.10".into()))
        );
        assert_eq!(published("0.3.9", false, false), Ok(Release::Current));
        assert_eq!(published("v0.2.999", false, false), Ok(Release::Current));
        assert_eq!(published("v0.4.0", true, false), Err(()));
        assert_eq!(published("v0.4.0", false, true), Err(()));
        for tag in ["v0.4.0-rc.1", "v1.2.3/../", "0.4", "1.2.3.4", "+1.2.3", "v"] {
            assert_eq!(published(tag, false, false), Err(()));
        }
    }
    #[test]
    fn hourly_checks_merge_manual_requests_and_defer_while_typing() {
        let mut state = Updates::default();
        let now = Instant::now();
        assert!(state.start(now, false));
        assert!(!state.start(now, true));
        assert!(state.complete(now, &Ok(Release::New("v0.4.0".into()))));
        assert!(!state.start(now + RETRY, false));
        state.last_input = Some(now);
        assert!(state.reminder(now, false).is_none());
        let release = state.reminder(now + Duration::from_secs(5), false).unwrap();
        state.last_prompt = Some((release, now));
        assert!(state.reminder(now + RETRY, false).is_none());
        assert!(state.reminder(now + HOUR, false).is_some());
        assert!(state.start(now + HOUR, false));
        assert!(!state.complete(now + HOUR, &Err(())));
        assert!(state.reminder(now + HOUR, false).is_none());
        assert!(!state.start(now + HOUR + RETRY - Duration::from_secs(1), false));
        assert!(state.start(now + HOUR + RETRY, false));
    }
    #[gtk::test]
    #[ignore = "requires a native display"]
    fn acknowledgement_controls_every_dismissal_but_never_update() {
        adw::init().unwrap();
        fn update_button(widget: &gtk::Widget) -> Option<gtk::Button> {
            if let Some(button) = widget.downcast_ref::<gtk::Button>()
                && button.label().as_deref() == Some("Update")
            {
                return Some(button.clone());
            }
            let mut child = widget.first_child();
            while let Some(widget) = child {
                if let Some(button) = update_button(&widget) {
                    return Some(button);
                }
                child = widget.next_sibling();
            }
            None
        }
        let window = adw::Window::new();
        window.set_default_size(360, 640);
        window.settings().set_gtk_enable_animations(false);
        window.present();
        for action in ["update", "later"] {
            let dialog = prompt("v0.4.0");
            let checkbox = dialog
                .extra_child()
                .unwrap()
                .downcast::<gtk::CheckButton>()
                .unwrap();
            let answer = Rc::new(std::cell::RefCell::new(None));
            let received = answer.clone();
            dialog.connect_response(None, move |_, id| {
                received.replace(Some(id.to_string()));
            });
            dialog.present(Some(&window));
            for checked in [false, true, false] {
                checkbox.set_active(checked);
                assert_eq!(dialog.can_close(), checked);
                assert_eq!(dialog.is_response_enabled("later"), checked);
                assert_eq!(dialog.close_response(), "later");
                assert!(dialog.is_response_enabled("update"));
            }
            dialog.close();
            assert!(answer.borrow().is_none());
            assert!(window.visible_dialog().is_some());
            if action == "update" {
                update_button(dialog.upcast_ref()).unwrap().emit_clicked();
            } else {
                checkbox.set_active(true);
                dialog.close();
            }
            let context = glib::MainContext::default();
            let until = Instant::now() + Duration::from_secs(2);
            while (answer.borrow().is_none() || window.visible_dialog().is_some())
                && Instant::now() < until
            {
                context.iteration(false);
            }
            assert_eq!(answer.borrow().as_deref(), Some(action));
            assert!(window.visible_dialog().is_none());
        }
        window.close();
    }
}
