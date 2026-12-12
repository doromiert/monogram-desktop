//! Prepare a saved account without making GTK wait for SQLite or archive replay.
use super::*;

impl Ui {
    pub(crate) fn cancel_account_load(&self) {
        if let Some(pending) = self.account_load.take() {
            pending.cancel();
        }
    }

    /// Keep the current chat, drafts and session usable until the replacement
    /// is ready. A cancelled request must never replace a newer session.
    pub(crate) async fn connect_account(
        self: &Rc<Self>,
        config: Account,
        password: String,
        remember: bool,
        cancel: &gio::Cancellable,
    ) -> Result<bool, &'static str> {
        let mut password = zeroize::Zeroizing::new(password);
        if cancel.is_cancelled() {
            return Ok(false);
        }
        self.cancel_account_load();
        self.account_load.replace(Some(cancel.clone()));
        let generation = self.generation.get();
        let onboarding = self.on_welcome();
        let switching = !onboarding && self.state.borrow().account != config.jid;
        let saved = config.clone();
        let pending = cancel.clone();
        let result = self
            .store
            .write_snapshot(move |store| {
                // Real histories have a private worker connection. Do not change
                // the interactive timeout of the in-memory fixture connection.
                if store.db.path().is_some_and(|p| !p.is_empty()) {
                    store.db.busy_timeout(Duration::from_secs(5))?;
                }
                if !onboarding && remember {
                    // Check cancellation again after acquiring the writer lock.
                    // A dismissed login must not re-create a removed account.
                    let transaction = rusqlite::Transaction::new_unchecked(
                        &store.db,
                        rusqlite::TransactionBehavior::Immediate,
                    )?;
                    if pending.is_cancelled() {
                        return Ok(None);
                    }
                    store.save_account(&saved)?;
                    transaction.commit()?;
                }
                if pending.is_cancelled() {
                    return Ok(None);
                }
                let state = switching.then(|| {
                    let mut state = store.load_windowed(&saved.jid);
                    Self::clear_legacy_room_pins(store, &mut state);
                    state
                });
                Ok(Some((state, store.room_choices(&saved.jid)?)))
            })
            .await;
        if self.account_load.borrow().as_ref() != Some(cancel) {
            return Ok(false);
        }
        self.account_load.take();
        if cancel.is_cancelled()
            || self.generation.get() != generation
            || self.on_welcome() != onboarding
        {
            return Ok(false);
        }
        let Some((loaded, rooms)) =
            result.map_err(|_| "Could not load the account and its local history. Try again.")?
        else {
            return Ok(false);
        };

        // Restoring credentials for the initial window must not tear down
        // the page the user is reading or an in-progress composition.
        let initial_restore = !remember
            && !onboarding
            && generation == 0
            && self.session.borrow().is_none()
            && self.state.borrow().account == config.jid;
        if !initial_restore {
            let state = if onboarding {
                State::live(&config.jid, vec![])
            } else if let Some(state) = loaded {
                state
            } else {
                // Capture the current draft after the await. It may have
                // changed while the worker was reading saved room settings.
                self.save_draft();
                self.state.borrow().clone()
            };
            self.activate_state(state);
        }
        if remember && !self.smoke {
            self.login_secret.replace(Some(password.clone()));
        }
        self.status.replace("Connecting…".into());
        if onboarding {
            self.welcome_account.replace(Some(config.clone()));
            self.show_welcome_status("Connecting…", true, false);
        }
        let session = Session::start_with_rooms(
            config,
            std::mem::take(&mut *password),
            self.generation.get(),
            self.event_tx.clone(),
            rooms,
        );
        self.session.replace(Some(session));
        self.update_mode();
        Ok(true)
    }
}

#[cfg(test)]
impl Startup {
    pub(super) fn disk_fixture() -> (Self, std::path::PathBuf) {
        use std::os::unix::fs::DirBuilderExt;
        // Start from the in-memory fixture, never a user's database.
        let mut startup = Startup::load(true).unwrap();
        let root = std::env::temp_dir().join(format!("monogram-busy-{}", crate::model::new_id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let path = root.join("history.sqlite3");
        startup
            .store
            .db
            .execute("VACUUM INTO ?", [path.to_str().unwrap()])
            .unwrap();
        startup.store.db = rusqlite::Connection::open(&path).unwrap();
        startup
            .store
            .db
            .pragma_update(None, "journal_mode", "WAL")
            .unwrap();
        startup
            .store
            .db
            .busy_timeout(Duration::from_millis(250))
            .unwrap();
        (startup, root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        resize_probe::ResizeProbe,
        smoke::{button, entry},
    };

    fn pump_until(condition: impl Fn() -> bool) {
        let start = Instant::now();
        let context = glib::MainContext::default();
        while !condition() {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "test window stalled"
            );
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    #[ignore = "requires a private GTK display and D-Bus"]
    fn resizing_and_cancelling_a_delayed_account_switch() {
        let app = adw::Application::builder()
            .application_id("com.negzero.MonogramDesktop.AccountResizeTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let (startup, root) = Startup::disk_fixture();
        let ui = Ui::from_startup(true, Ui::new_window(&app), startup);
        ui.window.set_default_size(1100, 720);
        ui.window.present();
        pump_until(|| ui.window.width() > 900);
        let original = ui.state.borrow().active.clone();
        let generation = ui.generation.get();
        let config = Account {
            jid: "account@fixture.invalid".into(),
            host: "127.0.0.1".into(),
            port: 5222,
            direct_tls: false,
        };
        ui.login(Some(config));
        let dialog = ui.dialogs.borrow().last().unwrap().clone();
        pump_until(|| dialog.is_mapped());
        let form = dialog.child().unwrap();
        entry(&form, "Password").unwrap().set_text("fixture-only");
        let connect = button(&form, "Connect").unwrap();
        let resize = ResizeProbe::new(&ui.window);
        let lock = rusqlite::Connection::open(root.join("history.sqlite3")).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        let tick = Instant::now();
        connect.emit_clicked();
        assert_eq!(connect.label().as_deref(), Some("Loading…"));
        assert!(!connect.is_sensitive());
        resize.resize_to(810, 570);
        pump_until(|| ui.account_load.borrow().is_some() && resize.painted() == 1);
        assert!(tick.elapsed() < Duration::from_millis(400));
        let pending = ui.account_load.borrow().clone().unwrap();
        resize.resize_to(1120, 740);
        // Keep the lock well past the normal 250 ms busy timeout.
        pump_until(|| resize.painted() == 2 && tick.elapsed() > Duration::from_millis(700));
        assert_eq!(ui.account_load.borrow().as_ref(), Some(&pending));
        dialog.close();
        pump_until(|| pending.is_cancelled());
        lock.execute_batch("ROLLBACK").unwrap();
        drop(lock);
        pump_until(|| ui.account_load.borrow().is_none());
        resize.verify(2);
        assert!(ui.session.borrow().is_none());
        assert_eq!(ui.generation.get(), generation);
        assert_eq!(ui.state.borrow().active, original);
        assert!(ui.store.accounts().is_empty());
        ui.window.close();
        drop(resize);
        drop(ui);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
