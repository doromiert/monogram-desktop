//! Money tab adapted to the desktop utility pane; no demo balances or transactions.
use crate::{
    monero_settings::Settings,
    monero_wallet::{self as engine, Controller, Record},
    ui::Ui,
    widgets::*,
};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};
use zeroize::Zeroizing;
fn settings(ui: &Ui) -> Settings {
    serde_json::from_str(&ui.store.pref(
        &format!("monero-settings:{}", ui.state.borrow().account),
        "{}",
    ))
    .unwrap_or_default()
}
fn current(ui: &Ui) -> Option<Arc<Controller>> {
    ui.monero_wallet.borrow().clone()
}
fn valid(ui: &Ui, wallet: &Controller) -> bool {
    ui.state.borrow().account == wallet.owner
        && current(ui).is_some_and(|active| std::ptr::eq(active.as_ref(), wallet))
}
fn select(ui: &Rc<Ui>, record: &Record) {
    if current(ui).is_some_and(|wallet| {
        let mut active = wallet.record.lock().unwrap();
        let same = active.id == record.id
            && active.max_index >= record.max_index
            && active.needs_rescan == record.needs_rescan
            && wallet.owner == ui.state.borrow().account;
        if same {
            active.name = record.name.clone();
            active.node = record.node.clone();
        }
        same
    }) {
        return;
    }
    if let Some(old) = ui.monero_wallet.borrow_mut().take() {
        old.shutdown();
    }
    let owner = ui.state.borrow().account.clone();
    let _ = ui.store.set_pref(
        &format!("monero-selected:{owner}:{}", record.network),
        &record.id,
    );
    ui.monero_wallet
        .replace(Some(Controller::new(&owner, record.clone())));
}
pub fn sidebar(ui: &Rc<Ui>) -> gtk::Widget {
    let owner = ui.state.borrow().account.clone();
    let config = settings(ui);
    let records = engine::records(&ui.store, &owner, &config.network);
    let selected = current(ui)
        .map(|w| w.record.lock().unwrap().id.clone())
        .unwrap_or_else(|| {
            ui.store
                .pref(&format!("monero-selected:{owner}:{}", config.network), "")
        });
    let index = records.iter().position(|r| r.id == selected).unwrap_or(0);
    if let Some(record) = records.get(index) {
        select(ui, record);
    }
    let body = bx(true, 16);
    body.add_css_class("monero-money-pane");
    margins(&body, 12);
    body.set_width_request(0);
    let heading = bx(false, 6);
    let title = text("Money", "title-2");
    title.set_hexpand(true);
    heading.append(&title);
    let add = icon_button("list-add-symbolic", "Add or restore a wallet");
    let weak = Rc::downgrade(ui);
    add.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            add_wallet(&ui)
        }
    });
    heading.append(&add);
    let options = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text("Wallet options")
        .build();
    let menu = gtk::Popover::new();
    let actions = bx(true, 4);
    margins(&actions, 6);
    for name in ["Recovery phrase", "Lock wallet", "Monero settings"] {
        let button = gtk::Button::with_label(name);
        button.add_css_class("flat");
        let weak = Rc::downgrade(ui);
        let popup = menu.downgrade();
        button.connect_clicked(move |_| {
            if let Some(p) = popup.upgrade() {
                p.popdown();
            }
            if let Some(ui) = weak.upgrade() {
                match name {
                    "Recovery phrase" => recovery(&ui),
                    "Lock wallet" => {
                        if let Some(wallet) = ui.monero_wallet.borrow_mut().take() {
                            wallet.shutdown();
                        }
                        ui.refresh_monero_sidebar();
                    }
                    _ => preferences(&ui),
                }
            }
        });
        actions.append(&button);
    }
    menu.set_child(Some(&actions));
    options.set_popover(Some(&menu));
    heading.append(&options);
    body.append(&heading);
    let Some(record) = records.get(index).cloned() else {
        body.append(&adw::StatusPage::builder().icon_name("wallet-symbolic").title("Your Monero wallets").description("Create a wallet, restore recovery words, or pair your phone to bring an existing wallet here.").build());
        let create = gtk::Button::with_label("Add wallet");
        create.add_css_class("suggested-action");
        let weak = Rc::downgrade(ui);
        create.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                add_wallet(&ui)
            }
        });
        body.append(&create);
        return scroll(&body).upcast();
    };
    let wallet = current(ui).unwrap();
    let navigation = bx(false, 4);
    let previous = icon_button("go-previous-symbolic", "Previous wallet");
    let next = icon_button("go-next-symbolic", "Next wallet");
    let names: Vec<_> = records.iter().map(|r| r.name.as_str()).collect();
    let picker = gtk::DropDown::from_strings(&names);
    picker.set_enable_search(true);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        item.set_child(Some(
            &gtk::Label::builder()
                .xalign(0.)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .width_chars(1)
                .max_width_chars(24)
                .build(),
        ));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let text = item
            .item()
            .and_downcast::<gtk::StringObject>()
            .unwrap()
            .string();
        let label = item.child().and_downcast::<gtk::Label>().unwrap();
        label.set_label(&text);
        label.set_tooltip_text(Some(&text));
    });
    picker.set_factory(Some(&factory));
    picker.set_list_factory(Some(&factory));
    picker.set_hexpand(true);
    picker.set_selected(index as u32);
    navigation.append(&previous);
    navigation.append(&picker);
    navigation.append(&next);
    body.append(&navigation);
    for (button, direction) in [(&previous, -1i32), (&next, 1)] {
        let picker = picker.downgrade();
        let count = records.len() as i32;
        button.set_sensitive(count > 1);
        button.connect_clicked(move |_| {
            if let Some(p) = picker.upgrade() {
                p.set_selected((p.selected() as i32 + direction).rem_euclid(count) as u32)
            }
        });
    }
    let weak = Rc::downgrade(ui);
    picker.connect_selected_notify(move |p| {
        if let Some(ui) = weak.upgrade() {
            if let Some(record) = records.get(p.selected() as usize) {
                select(&ui, record);
                ui.refresh_monero_sidebar();
            }
        }
    });
    let weak = Rc::downgrade(ui);
    let address = record.address.clone();
    let card = crate::wallet::WalletCard::new(&record.name, "—", false, move || {
        if let Some(ui) = weak.upgrade() {
            receiving(&ui, &address)
        }
    });
    body.append(&card.root);
    ui.sidebar_cards.borrow_mut().clear();
    ui.sidebar_cards.borrow_mut().push(card.clone());
    let status = wrap(
        "Unlock to scan this wallet and send Monero.",
        "caption dim-label",
    );
    status.set_width_chars(1);
    body.append(&status);
    let progress = gtk::ProgressBar::new();
    progress.set_show_text(true);
    progress.set_visible(false);
    body.append(&progress);
    let unlocked = wrap("", "caption dim-label");
    body.append(&unlocked);
    let actions = bx(false, 8);
    actions.set_homogeneous(true);
    let receive = gtk::Button::with_label("Add funds");
    let send = gtk::Button::with_label("Send");
    send.add_css_class("suggested-action");
    actions.append(&receive);
    actions.append(&send);
    body.append(&actions);
    let scan = gtk::Button::with_label("Unlock wallet");
    body.append(&scan);
    let weak = Rc::downgrade(ui);
    receive.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            let Some(wallet) = current(&ui) else {
                return;
            };
            if wallet.is_open() {
                let weak = Rc::downgrade(&ui);
                glib::spawn_future_local(async move {
                    let value = wallet.receive().await;
                    if let Some(ui) = weak.upgrade().filter(|ui| valid(ui, &wallet)) {
                        match value {
                            Ok(address) => receiving(&ui, &address),
                            Err(e) => ui.notice(&e),
                        }
                    }
                });
            } else {
                receiving(&ui, &wallet.record.lock().unwrap().address)
            }
        }
    });
    let weak = Rc::downgrade(ui);
    send.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            send_payment(&ui)
        }
    });
    let weak = Rc::downgrade(ui);
    scan.connect_clicked(move |_| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let Some(wallet) = current(&ui) else {
            return;
        };
        let state = wallet.status();
        if state.scanning {
            wallet.stop();
            return;
        }
        if state.busy {
            return;
        }
        let config = settings(&ui);
        let weak = Rc::downgrade(&ui);
        glib::spawn_future_local(async move {
            let result = if wallet.is_open() {
                wallet.scan(config).await.map(|_| ())
            } else {
                wallet.open(config).await.map(|_| ())
            };
            if let Some(ui) = weak.upgrade().filter(|ui| valid(ui, &wallet)) {
                match result {
                    Err(error) => ui.notice(&error),
                    Ok(_) => ui.refresh_monero_sidebar(),
                }
            }
        });
    });
    let history = adw::PreferencesGroup::builder()
        .title("Transactions")
        .build();
    body.append(&history);
    let history_rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::new(RefCell::new(Vec::new()));
    let navigation = bx(false, 8);
    navigation.set_homogeneous(true);
    let latest = gtk::Button::with_label("Latest transactions");
    latest.set_visible(false);
    navigation.append(&latest);
    let more = gtk::Button::with_label("Older transactions");
    more.set_visible(false);
    navigation.append(&more);
    body.append(&navigation);
    let offset = Rc::new(Cell::new(0usize));
    for (button, older) in [(&more, true), (&latest, false)] {
        let weak = Rc::downgrade(ui);
        let page_offset = offset.clone();
        button.connect_clicked(move |_| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let Some(wallet) = current(&ui) else {
                return;
            };
            let next = if older { page_offset.get() + 200 } else { 0 };
            let page_offset = page_offset.clone();
            glib::spawn_future_local(async move {
                let result = wallet
                    .request(
                        json!({"op":"snapshot","offset":next}),
                        "Loading wallet activity…",
                    )
                    .await;
                if result.is_ok() {
                    page_offset.set(next);
                }
            });
        });
    }
    let weak = Rc::downgrade(ui);
    let pane = body.downgrade();
    let mut last = String::new();
    let mut last_history = String::new();
    let update = move || {
        if pane.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        let Some(ui) = weak.upgrade().filter(|ui| valid(ui, &wallet)) else {
            return glib::ControlFlow::Break;
        };
        let state = wallet.status();
        let snapshot = state.snapshot.as_ref();
        let key = format!(
            "{}:{}:{}:{}:{}",
            state.message,
            state.busy,
            state.scanning,
            state.height,
            serde_json::to_string(&(snapshot.map(|s| &s.transactions), &state.pending))
                .unwrap_or_default()
        );
        if key == last {
            return glib::ControlFlow::Continue;
        }
        last = key;
        status.set_text(if state.message.is_empty() {
            "Unlock to scan this wallet and send Monero."
        } else {
            &state.message
        });
        scan.set_label(if state.scanning {
            "Stop scan"
        } else if state.busy {
            "Working…"
        } else if snapshot.is_some() {
            "Scan blockchain"
        } else {
            "Unlock wallet"
        });
        scan.set_sensitive(!state.busy || state.scanning);
        receive.set_sensitive(!record.address.is_empty() && !state.busy);
        send.set_sensitive(
            snapshot.is_some_and(|s| s.scanned) && !state.busy && state.pending.is_empty(),
        );
        progress.set_visible(state.scanning);
        if state.target > 0 {
            progress.set_fraction((state.height as f64 / state.target as f64).clamp(0., 1.));
            progress.set_text(Some(&format!("{} / {} blocks", state.height, state.target)));
        } else {
            progress.pulse();
            progress.set_text(Some("Connecting…"));
        }
        let amount = snapshot
            .filter(|s| s.scanned)
            .and_then(|s| s.balance.parse().ok())
            .map(engine::xmr)
            .unwrap_or_else(|| "—".into());
        card.set_balance(&amount);
        unlocked.set_text(
            &snapshot
                .filter(|s| s.scanned)
                .and_then(|s| s.unlocked.parse().ok())
                .map(|n| format!("{} XMR available to send", engine::xmr(n)))
                .unwrap_or_default(),
        );
        let history_key = serde_json::to_string(&(
            snapshot.map(|s| &s.transactions),
            snapshot.map(|s| s.scanned),
            &state.pending,
            offset.get(),
        ))
        .unwrap_or_default();
        more.set_sensitive(!state.busy);
        latest.set_sensitive(!state.busy);
        latest.set_visible(offset.get() > 0);
        if history_key == last_history {
            return glib::ControlFlow::Continue;
        }
        last_history = history_key;
        for row in history_rows.borrow_mut().drain(..) {
            history.remove(&row);
        }
        for quote in &state.pending {
            let row = adw::ActionRow::builder()
                .title("Broadcast status unknown")
                .subtitle(
                    quote["journal_error"]
                        .as_str()
                        .unwrap_or("Scan to verify this payment before sending again."),
                )
                .use_markup(false)
                .activatable(true)
                .build();
            let weak = Rc::downgrade(&ui);
            let quote = quote.clone();
            row.connect_activated(move |_| {
                if let Some(ui) = weak.upgrade() {
                    let label = wrap(
                        &format!(
                            "Amount: {} atomic XMR\nFee: {} atomic XMR\nTransaction IDs: {}",
                            quote["amount"], quote["fee"], quote["hashes"]
                        ),
                        "body",
                    );
                    label.set_selectable(true);
                    label.set_width_chars(1);
                    ui.dialog("Uncertain payment", &label, 420, 320);
                }
            });
            history.add(&row);
            history_rows.borrow_mut().push(row.upcast());
        }
        if let Some(snapshot) = snapshot {
            for tx in &snapshot.transactions {
                let amount = tx["amount"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .map(engine::xmr)
                    .unwrap_or_else(|| "—".into());
                let outgoing = tx["direction"].as_u64() == Some(1);
                let label = if tx["failed"] == true {
                    "Failed"
                } else if tx["pending"] == true {
                    "Pending"
                } else if outgoing {
                    "Sent"
                } else {
                    "Received"
                };
                let timestamp = tx["timestamp"]
                    .as_i64()
                    .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%d %b %Y · %H:%M")
                            .to_string()
                    })
                    .unwrap_or_default();
                let row = adw::ActionRow::builder()
                    .title(format!(
                        "{}{} XMR",
                        if outgoing { "−" } else { "+" },
                        amount
                    ))
                    .subtitle(format!("{label} · {timestamp}"))
                    .use_markup(false)
                    .activatable(true)
                    .build();
                let hash = tx["hash"].as_str().unwrap_or("").to_owned();
                row.set_tooltip_text(Some(&hash));
                let weak = Rc::downgrade(&ui);
                let tx = tx.clone();
                row.connect_activated(move |_| {
                    if let Some(ui) = weak.upgrade() {
                        transaction(&ui, &tx)
                    }
                });
                history.add(&row);
                history_rows.borrow_mut().push(row.upcast());
            }
            more.set_visible(
                offset.get() + snapshot.transactions.len() < snapshot.total_transactions,
            );
            more.set_sensitive(!state.busy);
        }
        if history_rows.borrow().is_empty() {
            let empty = adw::ActionRow::builder()
                .title(if snapshot.is_some_and(|s| s.scanned) {
                    "No transactions yet"
                } else {
                    "Scan your wallet to update activity"
                })
                .build();
            history.add(&empty);
            history_rows.borrow_mut().push(empty.upcast());
        }
        glib::ControlFlow::Continue
    };
    glib::timeout_add_local(Duration::from_millis(250), update);
    scroll(&body).upcast()
}
pub(crate) fn preferences(ui: &Rc<Ui>) {
    let dialog = adw::PreferencesDialog::new();
    crate::monero_settings_ui::add(ui, &dialog);
    ui.track_dialog(&dialog);
    dialog.present(Some(&ui.window));
}
fn receiving(ui: &Rc<Ui>, address: &str) {
    if address.is_empty() {
        ui.notice("Unlock or restore the wallet to obtain its receiving address.");
        return;
    }
    let body = bx(true, 12);
    margins(&body, 18);
    let uri = format!("monero:{address}");
    if let Ok(code) = qrcode::QrCode::new(uri.as_bytes()) {
        let colors = code.to_colors();
        let n = code.width();
        let area = gtk::DrawingArea::builder()
            .content_width(256)
            .content_height(256)
            .halign(gtk::Align::Center)
            .build();
        area.set_draw_func(move |_, c, w, h| {
            let side = w.min(h) as f64;
            let scale = side / (n + 8) as f64;
            c.translate((w as f64 - side) / 2., (h as f64 - side) / 2.);
            c.set_source_rgb(1., 1., 1.);
            c.paint().ok();
            c.set_source_rgb(0., 0., 0.);
            c.set_antialias(gtk::cairo::Antialias::None);
            for y in 0..n {
                for x in 0..n {
                    if colors[y * n + x] == qrcode::Color::Dark {
                        c.rectangle((x + 4) as f64 * scale, (y + 4) as f64 * scale, scale, scale);
                    }
                }
            }
            c.fill().ok();
        });
        body.append(&area);
    }
    let label = wrap(address, "monospace");
    label.set_selectable(true);
    label.set_width_chars(1);
    body.append(&label);
    let copy = gtk::Button::with_label("Copy address");
    let clipboard = ui.window.clipboard();
    let address = address.to_owned();
    copy.connect_clicked(move |_| clipboard.set_text(&address));
    body.append(&copy);
    ui.dialog("Add funds", &body, 360, 440);
}
fn transaction(ui: &Rc<Ui>, tx: &Value) {
    let body = bx(true, 12);
    margins(&body, 18);
    for (key, title) in [
        ("hash", "Transaction ID"),
        ("amount", "Amount"),
        ("fee", "Network fee"),
        ("confirmations", "Confirmations"),
    ] {
        let value = if matches!(key, "amount" | "fee") {
            tx[key]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .map(|n| format!("{} XMR", engine::xmr(n)))
                .unwrap_or_else(|| "Unavailable".into())
        } else {
            tx[key]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| tx[key].to_string())
        };
        let label = wrap(&format!("{title}\n{value}"), "body");
        label.set_selectable(true);
        label.set_width_chars(1);
        body.append(&label);
    }
    ui.dialog("Transaction", &body, 420, 360);
}
fn add_wallet(ui: &Rc<Ui>) {
    let body = bx(true, 12);
    margins(&body, 18);
    let group = adw::PreferencesGroup::new();
    let name = adw::EntryRow::builder().title("Wallet name").build();
    let mode = adw::ComboRow::builder()
        .title("Wallet")
        .model(&gtk::StringList::new(&[
            "Create a new wallet",
            "Restore recovery words",
        ]))
        .build();
    let phrase = adw::PasswordEntryRow::builder()
        .title("16 or 25 recovery words")
        .visible(false)
        .build();
    let passphrase = adw::PasswordEntryRow::builder()
        .title("Optional seed passphrase")
        .visible(false)
        .build();
    let height = adw::EntryRow::builder()
        .title("Restore height · leave empty for full history")
        .visible(false)
        .build();
    group.add(&name);
    group.add(&mode);
    group.add(&phrase);
    group.add(&passphrase);
    group.add(&height);
    body.append(&group);
    let p = phrase.clone();
    let h = height.clone();
    let pass = passphrase.clone();
    mode.connect_selected_notify(move |m| {
        let restore = m.selected() == 1;
        p.set_visible(restore);
        h.set_visible(restore);
        pass.set_visible(restore);
    });
    let feedback = wrap(
        "Recovery words and wallet passwords stay encrypted on this device. New wallets use 16-word Polyseed.",
        "caption dim-label",
    );
    feedback.set_width_chars(1);
    body.append(&feedback);
    let create = gtk::Button::with_label("Continue");
    create.add_css_class("suggested-action");
    body.append(&create);
    let (dialog, _) = ui.dialog("Add wallet", &body, 420, 460);
    let secret = phrase.clone();
    let secret_pass = passphrase.clone();
    dialog.connect_closed(move |_| {
        secret.set_text("");
        secret_pass.set_text("");
    });
    let weak = Rc::downgrade(ui);
    let owner = ui.state.borrow().account.clone();
    let generation = ui.generation.get();
    let dialog = dialog.downgrade();
    create.connect_clicked(move |button| {
        let Some(ui) = weak
            .upgrade()
            .filter(|u| u.state.borrow().account == owner && u.generation.get() == generation)
        else {
            return;
        };
        let seed = (mode.selected() == 1).then(|| Zeroizing::new(phrase.text().to_string()));
        phrase.set_text("");
        let pass = Zeroizing::new(passphrase.text().to_string());
        passphrase.set_text("");
        let height = match height.text().trim() {
            "" => 0,
            s => match s.parse::<u64>() {
                Ok(h) => h,
                Err(_) => {
                    feedback.set_text("Enter a whole restore height.");
                    return;
                }
            },
        };
        button.set_sensitive(false);
        feedback.set_text("Preparing wallet…");
        let config = settings(&ui);
        let name = name.text().to_string();
        let owner = owner.clone();
        let weak = weak.clone();
        let button = button.clone();
        let feedback = feedback.clone();
        let dialog = dialog.clone();
        glib::spawn_future_local(async move {
            let result = Controller::create(&owner, &name, config, seed, pass, height).await;
            if let Some(ui) = weak
                .upgrade()
                .filter(|u| u.state.borrow().account == owner && u.generation.get() == generation)
            {
                match result {
                    Ok(wallet) => {
                        if let Some(d) = dialog.upgrade().filter(|d| d.is_visible()) {
                            if let Some(old) = ui.monero_wallet.borrow_mut().replace(wallet) {
                                old.shutdown();
                            }
                            d.close();
                        } else {
                            wallet.shutdown();
                        }
                        ui.refresh_monero_sidebar();
                    }
                    Err(error) => {
                        feedback.set_text(&error);
                        button.set_sensitive(true);
                        ui.refresh_monero_sidebar();
                    }
                }
            } else if let Ok(wallet) = result {
                wallet.shutdown();
            }
        });
    });
}
fn recovery(ui: &Rc<Ui>) {
    let Some(wallet) = current(ui).filter(|w| w.is_open()) else {
        ui.notice("Unlock the wallet before viewing recovery words.");
        return;
    };
    let weak = Rc::downgrade(ui);
    glib::spawn_future_local(async move {
        let result = wallet
            .request(json!({"op":"seed"}), "Opening recovery phrase…")
            .await;
        let Some(ui) = weak.upgrade().filter(|ui| valid(ui, &wallet)) else {
            return;
        };
        match result {
            Ok(mut value) => {
                let phrase = Zeroizing::new(match value["seed"].take() {
                    Value::String(words) => words,
                    _ => String::new(),
                });
                let body = bx(true, 12);
                margins(&body, 18);
                body.append(&wrap(
                    "Anyone with these words can spend your Monero. Keep a private offline copy.",
                    "body",
                ));
                let label = wrap(&phrase, "monospace");
                label.set_selectable(true);
                label.set_width_chars(1);
                body.append(&label);
                let (dialog, _) = ui.dialog("Recovery phrase", &body, 420, 340);
                dialog.connect_closed(move |_| label.set_text(""));
            }
            Err(error) => ui.notice(&error),
        }
    });
}
fn send_payment(ui: &Rc<Ui>) {
    let Some(wallet) = current(ui).filter(|w| w.status().snapshot.is_some_and(|s| s.scanned))
    else {
        return;
    };
    let body = bx(true, 12);
    margins(&body, 18);
    let group = adw::PreferencesGroup::new();
    let destination = adw::EntryRow::builder().title("Monero address").build();
    let amount = adw::EntryRow::builder().title("Amount in XMR").build();
    group.add(&destination);
    group.add(&amount);
    body.append(&group);
    let feedback = wrap(
        "Review the exact network fee before sending.",
        "caption dim-label",
    );
    feedback.set_width_chars(1);
    body.append(&feedback);
    let review = gtk::Button::with_label("Review payment");
    review.add_css_class("suggested-action");
    body.append(&review);
    let (dialog, _) = ui.dialog("Send Monero", &body, 440, 280);
    let weak = Rc::downgrade(ui);
    let dialog = dialog.downgrade();
    let pending = Rc::new(Cell::new(false));
    review.connect_clicked(move |button| {
        let atomic = match engine::atomic(&amount.text()) {
            Ok(n) => n,
            Err(error) => {
                feedback.set_text(&error);
                return;
            }
        };
        let destination = destination.text().trim().to_owned();
        if destination.len() > 128 || destination.is_empty() {
            feedback.set_text("Enter a Monero address.");
            return;
        }
        if pending.replace(true) {
            return;
        }
        button.set_sensitive(false);
        feedback.set_text("Preparing the exact amount and fee…");
        let wallet = wallet.clone();
        let weak = weak.clone();
        let dialog = dialog.clone();
        let feedback = feedback.clone();
        let button = button.clone();
        let pending = pending.clone();
        glib::spawn_future_local(async move {
            let result = wallet
                .request(
                    json!({"op":"prepare","destination":destination,"amount":atomic.to_string()}),
                    "Preparing payment…",
                )
                .await;
            pending.set(false);
            button.set_sensitive(true);
            let ui = weak.upgrade().filter(|ui| valid(ui, &wallet));
            if ui.is_none() || dialog.upgrade().is_none_or(|d| !d.is_visible()) {
                if let Ok(quote) = result {
                    let _ = wallet
                        .request(
                            json!({"op":"cancel","quote":quote["quote"]}),
                            "Payment cancelled.",
                        )
                        .await;
                }
                return;
            }
            let ui = ui.unwrap();
            match result {
                Err(error) => feedback.set_text(&error),
                Ok(quote) => {
                    if let Some(d) = dialog.upgrade() {
                        d.close();
                    }
                    confirm(&ui, wallet, quote);
                }
            }
        });
    });
}
fn confirm(ui: &Rc<Ui>, wallet: Arc<Controller>, quote: Value) {
    let amount = quote["amount"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let fee = quote["fee"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(u64::MAX);
    let Some(total) = amount.checked_add(fee) else {
        wallet.shutdown();
        ui.notice("Invalid payment total. Nothing was sent.");
        return;
    };
    let dialog=adw::AlertDialog::builder().heading("Send Monero?").body(format!("To: {}\n\nAmount: {} XMR\nNetwork fee: {} XMR\nTotal: {} XMR\n\nThis on-chain payment cannot be undone.",quote["destination"].as_str().unwrap_or(""),engine::xmr(amount),engine::xmr(fee),engine::xmr(total))).build();
    dialog.add_responses(&[("cancel", "Cancel"), ("send", "Send Monero")]);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.set_response_appearance("send", adw::ResponseAppearance::Suggested);
    let weak = Rc::downgrade(ui);
    dialog.connect_response(None,move|_,response|{let wallet=wallet.clone();let quote=quote.clone();let weak=weak.clone();let send=response=="send";
  glib::spawn_future_local(async move{if send&&weak.upgrade().is_some_and(|u|valid(&u,&wallet)){let result=wallet.commit(quote).await;if let Some(ui)=weak.upgrade().filter(|u|valid(u,&wallet)){match result{Ok(value)=>{ui.notice(if value["status"]=="broadcast"{if value["cache_saved"]==true{"Payment broadcast. Updating activity…"}else{"Payment broadcast, but saving its cache failed. Check activity before sending again."}}else if value["status"]=="not_sent"{"This review expired or is no longer valid. Nothing was sent; review a new fee."}else{"Broadcast status is unknown. Check wallet activity before sending again; do not resend this payment."});let _=wallet.request(json!({"op":"snapshot"}),"Updating wallet activity…").await;},Err(error)=>ui.notice(&format!("{error} Check activity before sending again."))}}}else{let _=wallet.request(json!({"op":"cancel","quote":quote["quote"]}),"Payment cancelled.").await;}});
 });
    ui.track_dialog(&dialog);
    dialog.present(Some(&ui.window));
}
