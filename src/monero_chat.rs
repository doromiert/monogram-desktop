//! Chat Send/Request flows matching mobile's MonogramXmrMessage and FundedPaymentLinkFlow.
use crate::{
    monero_panel as panel, monero_payment as wire,
    monero_wallet::{self as engine, Controller},
    ui::Ui,
    widgets::*,
};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
fn context(ui: &Ui, main: &Controller) -> bool {
    panel::valid(ui, main) && !main.closed.load(Ordering::Acquire) && panel::settings(ui).enabled
}
fn encrypted_chat(ui: &Rc<Ui>, peer: &str) -> bool {
    let state = ui.state.borrow();
    state
        .chats
        .iter()
        .find(|c| c.jid == peer && !c.group)
        .is_some_and(|chat| ui.sending_mode(chat).is_some_and(|m| m.encrypted()))
}
fn target(ui: &Rc<Ui>, peer: &str) -> bool {
    ui.state.borrow().current().jid == peer && !ui.state.borrow().current().group
}
fn queue(ui: &Rc<Ui>, main: &Controller, peer: &str, body: &str) -> bool {
    if !context(ui, main) || !target(ui, peer) {
        ui.notice("The selected chat changed. Reopen this existing link from Payment links to share it; do not fund another.");
        return false;
    }
    if wire::bearer(body) && !encrypted_chat(ui, peer) {
        ui.notice("Enable end-to-end encryption before sharing a claim link. The funded wallet was retained.");
        return false;
    }
    ui.queue_formatted_text(body, Some(crate::formatting::Markup::plain(body)))
        .is_some()
}
pub fn compose(ui: &Rc<Ui>, request: bool) {
    let Some(main) = panel::current(ui) else {
        return;
    };
    if !main.is_open() {
        ui.notice("Unlock your wallet; it will scan automatically.");
        return;
    }
    let body = bx(true, 12);
    margins(&body, 18);
    body.add_css_class("monero-money-pane");
    let group = adw::PreferencesGroup::new();
    let chats: Vec<_> = ui
        .state
        .borrow()
        .chats
        .iter()
        .filter(|c| !c.group && !c.jid.is_empty())
        .map(|c| {
            (
                c.id.clone(),
                c.jid.clone(),
                format!("{} · {}", c.display_name(), c.jid),
            )
        })
        .collect();
    if chats.is_empty() {
        ui.notice("Open a direct chat before sending or requesting Monero.");
        return;
    }
    let names: Vec<_> = chats.iter().map(|c| c.2.as_str()).collect();
    let picker = adw::ComboRow::builder()
        .title(if request { "Request from" } else { "Send to" })
        .model(&gtk::StringList::new(&names))
        .selected(
            chats
                .iter()
                .position(|c| c.1 == ui.state.borrow().current().jid)
                .unwrap_or(0) as u32,
        )
        .build();
    let amount = adw::EntryRow::builder().title("Amount in XMR").build();
    let note = adw::EntryRow::builder().title("Note · optional").build();
    group.add(&picker);
    group.add(&amount);
    group.add(&note);
    body.append(&group);
    let feedback = wrap(
        if request {
            "Send a payment request to this chat. No funds are reserved."
        } else {
            "Send a funded, claimable link through encrypted chat. Review the exact amount and network fee first."
        },
        "caption dim-label",
    );
    feedback.set_width_chars(1);
    body.append(&feedback);
    let action = gtk::Button::with_label(if request {
        "Send request"
    } else {
        "Review payment link"
    });
    action.add_css_class("suggested-action");
    body.append(&action);
    let (dialog, _) = ui.dialog(
        if request {
            "Request Monero"
        } else {
            "Send Monero"
        },
        &body,
        440,
        340,
    );
    let weak = Rc::downgrade(ui);
    let dialog = dialog.downgrade();
    let pending = Rc::new(Cell::new(false));
    action.connect_clicked(move |button| {
        if pending.get() {
            return;
        }
        let atoms = match engine::atomic(&amount.text()) {
            Ok(n) => n,
            Err(e) => {
                feedback.set_text(&e);
                return;
            }
        };
        let description = match wire::note(&note.text()) {
            Ok(n) => n,
            Err(e) => {
                feedback.set_text(&e);
                return;
            }
        };
        let Some(ui) = weak.upgrade().filter(|u| context(u, &main)) else {
            return;
        };
        let Some((id, peer, _)) = chats.get(picker.selected() as usize).cloned() else {
            return;
        };
        if !request && !encrypted_chat(&ui, &peer) {
            feedback.set_text(
                "Choose an end-to-end encrypted direct chat before funding a claim link.",
            );
            return;
        }
        if !request && !main.status().snapshot.is_some_and(|s| s.scanned) {
            feedback.set_text("The wallet is scanning automatically. Wait until it is up to date.");
            return;
        }
        if main.status().busy || main.review.load(Ordering::Acquire) {
            feedback.set_text("The wallet is updating. Try again when the scan finishes.");
            return;
        }
        ui.select_chat(&id);
        pending.set(true);
        button.set_sensitive(false);
        feedback.set_text(if request {
            "Creating a fresh receiving address…"
        } else {
            "Creating a separate claim wallet and calculating its funding fee…"
        });
        // Prevent a periodic scan from taking over while the review is being prepared.
        main.review.store(true, Ordering::Release);
        let main = main.clone();
        let weak = weak.clone();
        let dialog = dialog.clone();
        let feedback = feedback.clone();
        let button = button.clone();
        let pending = pending.clone();
        let config = panel::settings(&ui);
        glib::spawn_future_local(async move {
            if request {
                let result = main.receive().await.and_then(|address| {
                    wire::Payment::new(&address, Some(atoms), &description).map(|p| p.body())
                });
                main.review.store(false, Ordering::Release);
                pending.set(false);
                button.set_sensitive(true);
                if let Some(ui) = weak.upgrade().filter(|u| context(u, &main)) {
                    if dialog.upgrade().is_some_and(|d| d.is_visible()) {
                        match result {
                            Ok(body) => {
                                if queue(&ui, &main, &peer, &body) {
                                    if let Some(d) = dialog.upgrade() {
                                        d.close();
                                    }
                                }
                            }
                            Err(e) => feedback.set_text(&e),
                        }
                    }
                }
                return;
            }
            let mut created = None;
            let result: Result<Value, String> = async {
                let claim = main
                    .create_claim(config, atoms, peer.clone(), description)
                    .await?;
                created = Some(claim.clone());
                let address = claim.receive().await?;
                if weak.upgrade().is_none_or(|u| {
                    !context(&u, &main) || !target(&u, &peer) || !encrypted_chat(&u, &peer)
                }) || dialog.upgrade().is_none_or(|d| !d.is_visible())
                {
                    return Err("Payment link creation cancelled. Nothing was funded.".into());
                }
                main.request(
                    json!({"op":"prepare","destination":address,"amount":atoms.to_string()}),
                    "Preparing funded payment link…",
                )
                .await
            }
            .await;
            pending.set(false);
            button.set_sensitive(true);
            let visible = dialog.upgrade().is_some_and(|d| d.is_visible());
            let ui = weak.upgrade().filter(|u| context(u, &main));
            match result {
                Ok(quote) if visible && ui.is_some() => {
                    if let Some(d) = dialog.upgrade() {
                        d.close();
                    }
                    confirm(
                        &ui.unwrap(),
                        main,
                        quote,
                        Some(created.unwrap()),
                        peer,
                        None,
                    );
                }
                Ok(quote) => {
                    let _ = main
                        .request(
                            json!({"op":"cancel","quote":quote["quote"]}),
                            "Payment cancelled.",
                        )
                        .await;
                    if let Some(c) = created {
                        c.shutdown();
                    }
                }
                Err(e) => {
                    main.review.store(false, Ordering::Release);
                    if let Some(c) = created {
                        c.shutdown();
                    }
                    if visible && ui.is_some() {
                        feedback.set_text(&e);
                    }
                }
            }
        });
    });
}
/// Confirm a funding transaction, ordinary requested payment, or claim return/deposit.
fn confirm(
    ui: &Rc<Ui>,
    main: Arc<Controller>,
    quote: Value,
    claim: Option<Arc<Controller>>,
    peer: String,
    payment: Option<wire::Payment>,
) {
    let payer = if payment.is_none() && claim.is_some() && !peer.is_empty() {
        main.clone()
    } else {
        claim.clone().unwrap_or_else(|| main.clone())
    };
    let amount = quote["amount"].as_str().and_then(|s| s.parse::<u64>().ok());
    let fee = quote["fee"].as_str().and_then(|s| s.parse::<u64>().ok());
    let Some((amount, fee, total)) = amount
        .zip(fee)
        .and_then(|(a, f)| a.checked_add(f).map(|t| (a, f, t)))
    else {
        payer.shutdown();
        ui.notice("Invalid payment total. Nothing was sent.");
        return;
    };
    let funding = claim.is_some() && payer.owner == main.owner && Arc::ptr_eq(&payer, &main);
    let heading = if funding {
        "Send a claimable payment link?"
    } else if claim.is_some() {
        "Deposit to your wallet?"
    } else {
        "Pay this request?"
    };
    let description = if funding {
        format!(
            "To chat: {peer}\nThe link grants access to a separate wallet. Anyone with the link can spend its funds."
        )
    } else {
        format!(
            "Destination: {}",
            quote["destination"].as_str().unwrap_or("")
        )
    };
    let dialog=adw::AlertDialog::builder().heading(heading).body(format!("{description}\n\nAmount: {} XMR\nNetwork fee: {} XMR\nTotal: {} XMR\n\nThis blockchain payment cannot be undone.",engine::xmr(amount),engine::xmr(fee),engine::xmr(total))).build();
    dialog.add_responses(&[
        ("cancel", "Cancel"),
        (
            "send",
            if funding {
                "Fund and send link"
            } else {
                "Confirm payment"
            },
        ),
    ]);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.set_response_appearance("send", adw::ResponseAppearance::Suggested);
    let weak = Rc::downgrade(ui);
    let quote = Rc::new(RefCell::new(Some(quote)));
    let payment = Rc::new(RefCell::new(payment));
    dialog.connect_response(None,move|_,response|{
  let Some(quote)=quote.borrow_mut().take()else{return;};let approved=response=="send";let weak=weak.clone();let main=main.clone();let payer=payer.clone();let claim=claim.clone();let peer=peer.clone();let payment=payment.borrow_mut().take();
  glib::spawn_future_local(async move{
   let allowed=weak.upgrade().is_some_and(|ui|context(&ui,&main)&&(!funding||target(&ui,&peer)&&encrypted_chat(&ui,&peer)));
   if !approved||!allowed{let _=payer.request(json!({"op":"cancel","quote":quote["quote"]}),"Payment cancelled.").await;main.review.store(false,Ordering::Release);if let Some(c)=claim{c.shutdown();}return;}
   if let Some(ui)=weak.upgrade(){ui.notice("Sending payment…");}
   if funding{if let Err(e)=claim.as_ref().unwrap().claim_state("broadcasting",quote["hashes"].as_array().unwrap_or(&vec![]).iter().filter_map(|s|s.as_str().map(str::to_owned)).collect()).await{let _=payer.request(json!({"op":"cancel","quote":quote["quote"]}),"Payment cancelled.").await;main.review.store(false,Ordering::Release);if let Some(ui)=weak.upgrade(){ui.notice(&e);}if let Some(c)=claim{c.shutdown();}return;}}
   let result=payer.commit(quote).await;
   let state=match &result{Ok(v)if v["status"]=="broadcast"=>"broadcast",Ok(v)if v["status"]=="not_sent"=>"unfunded",_=>"unknown"};
   if funding{let c=claim.as_ref().unwrap();let hashes=c.record.lock().unwrap().claim.as_ref().unwrap().hashes.clone();if let Err(error)=c.claim_state(state,hashes).await{if let Some(ui)=weak.upgrade(){ui.notice(&format!("Payment may be funded, but its link status could not be saved: {error}. Check Payment links; do not fund it again."));}main.review.store(false,Ordering::Release);c.shutdown();return;}}
   if let Some(ui)=weak.upgrade().filter(|u|context(u,&main)){
    match result{
     Ok(value)if value["status"]=="broadcast"=>{
      if funding{let c=claim.as_ref().unwrap();match c.claim_body().await{Ok(body)=>{if queue(&ui,&main,&peer,&body){ui.notice("Payment funded; claim link queued in chat.");}},Err(e)=>ui.notice(&format!("Payment funded. {e} Reopen Payment links; do not pay again."))}}
      else{ui.notice("Payment broadcast. Updating wallet activity…");if let Some(payment)=payment{let hashes=value["hashes"].as_array().map(|a|a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(",")).unwrap_or_default();let notice=format!("XMR payment broadcast\nmonogram-xmr:transfer?v=1&payment={}&txid={hashes}",percent_encoding::utf8_percent_encode(&payment.uri(),percent_encoding::NON_ALPHANUMERIC));let _=queue(&ui,&main,&peer,&notice);}}
     }
     Ok(value)if value["status"]=="not_sent"=>ui.notice("Payment review expired. Nothing was sent; review the fee again."),
     _=>ui.notice("Broadcast status is unknown. The payment and keys were retained. Check activity before sending again."),
    }
   }
   main.review.store(false,Ordering::Release);if let Some(c)=claim{c.shutdown();}
   if let Some(ui)=weak.upgrade().filter(|u|context(u,&main)){ui.refresh_monero_sidebar();}
  });
 });
    ui.track_dialog(&dialog);
    dialog.present(Some(&ui.window));
}
pub fn card(ui: &Rc<Ui>, message: &crate::model::Message) -> Option<gtk::Widget> {
    if !panel::settings(ui).enabled {
        return None;
    }
    let parsed = wire::parse(&message.text)?;
    let root = bx(true, 8);
    margins(&root, 12);
    root.add_css_class("monero-money-pane");
    let (payment, title, button) = match &parsed {
        wire::Message::Request(p) => (p, "Monero payment request", "Pay request"),
        wire::Message::Claim(c) => (
            &c.payment,
            "Claimable Monero payment",
            "Deposit to your wallet",
        ),
    };
    root.append(&text(title, "heading"));
    root.append(&text(
        &format!(
            "{} XMR",
            payment
                .amount
                .map(engine::xmr)
                .unwrap_or_else(|| "Any amount".into())
        ),
        "title-2",
    ));
    if !payment.note.is_empty() {
        root.append(&wrap(&payment.note, "body"));
    }
    root.append(&wrap(
        if matches!(parsed, wire::Message::Claim(_)) {
            "Availability and confirmation locks are checked by scanning the independent wallet."
        } else {
            "Payment requires your amount and fee approval."
        },
        "caption dim-label",
    ));
    let action = gtk::Button::with_label(button);
    let body = zeroize::Zeroizing::new(message.text.clone());
    let weak = Rc::downgrade(ui);
    let peer = ui.state.borrow().current().jid.clone();
    action.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            open(&ui, &body, &peer);
        }
    });
    if let wire::Message::Request(p) = &parsed {
        let own = engine::records(&ui.store, &ui.state.borrow().account, &p.network)
            .iter()
            .any(|r| r.address == p.address)
            || ui.store.pref(
                &format!(
                    "monero-receiving:{}:{}",
                    ui.state.borrow().account,
                    p.address
                ),
                "",
            ) == "true";
        action.set_sensitive(!own);
        if own {
            action.set_label("Your payment request");
        }
    }
    root.append(&action);
    Some(root.upcast())
}
pub fn open(ui: &Rc<Ui>, body: &str, peer: &str) {
    let Some(main) = panel::current(ui) else {
        ui.notice("Open Money and select a wallet first.");
        return;
    };
    let config = panel::settings(ui);
    if !config.enabled {
        return;
    }
    let Some(parsed) = wire::parse(body) else {
        return;
    };
    match parsed {
        wire::Message::Request(payment) => pay_request(ui, main, payment, peer.to_owned()),
        wire::Message::Claim(claim) => {
            if claim.payment.network != config.network {
                ui.notice("Select the link's Monero network in settings first.");
                return;
            }
            let body = bx(true, 12);
            margins(&body, 18);
            body.add_css_class("monero-money-pane");
            let label = wrap(
                "This opens a separate wallet and scans its funds. Depositing requires a second, explicit amount and fee approval.",
                "body",
            );
            label.set_width_chars(1);
            body.append(&label);
            let button = gtk::Button::with_label("Scan payment link");
            body.append(&button);
            let (dialog, _) = ui.dialog("Deposit to your wallet", &body, 440, 300);
            let dialog = dialog.downgrade();
            let weak = Rc::downgrade(ui);
            let claim = Rc::new(RefCell::new(Some(claim)));
            button.connect_clicked(move|b|{let Some(claim)=claim.borrow_mut().take()else{return;};b.set_sensitive(false);label.set_text("Opening the independent wallet…");let weak=weak.clone();let dialog=dialog.clone();let main=main.clone();let config=config.clone();let label=label.clone();
   glib::spawn_future_local(async move{
    let result=Controller::restore_claim(&main.owner,config.clone(),claim).await;let wallet=match result{Ok(w)=>w,Err(e)=>{label.set_text(&e);return;}};
    let progress_wallet=wallet.clone();let progress_dialog=dialog.clone();let progress_ui=weak.clone();let progress_main=main.clone();let progress_label=label.clone();
    glib::timeout_add_local(Duration::from_millis(250),move||{if progress_dialog.upgrade().is_none_or(|d|!d.is_visible())||progress_ui.upgrade().is_none_or(|u|!context(&u,&progress_main)){if !progress_wallet.review.load(Ordering::Acquire){progress_wallet.shutdown();}return glib::ControlFlow::Break;}let s=progress_wallet.status();if s.scanning{progress_label.set_text(&format!("Scanning payment link… {} / {} blocks",s.height,s.target));}glib::ControlFlow::Continue});
    let handed=Rc::new(Cell::new(false));let flag=handed.clone();let stop=wallet.clone();if let Some(d)=dialog.upgrade(){d.connect_closed(move |_|if !flag.get(){stop.shutdown();});}
    loop{
     if dialog.upgrade().is_none_or(|d|!d.is_visible())||weak.upgrade().is_none_or(|u|!context(&u,&main)){wallet.shutdown();return;}
     label.set_text("Scanning payment link…");if let Err(e)=wallet.scan(config.clone()).await{label.set_text(&e);break;}
     let state=wallet.status();let Some(snapshot)=state.snapshot else{break;};let total=snapshot.balance.parse::<u64>().unwrap_or(0);let unlocked=snapshot.unlocked.parse::<u64>().unwrap_or(0);
     if unlocked>0{
      let Some(ui)=weak.upgrade().filter(|u|context(u,&main))else{wallet.shutdown();return;};if !main.is_open()||main.status().busy{label.set_text("Unlock your destination wallet in Money, then reopen this link.");break;}
      label.set_text("Creating a fresh destination and calculating the deposit fee…");main.review.store(true,Ordering::Release);
      let result=async{let address=main.receive().await?;wallet.request(json!({"op":"sweep","destination":address}),"Preparing deposit…").await}.await;
      match result{Ok(quote)=>{if dialog.upgrade().is_none_or(|d|!d.is_visible())||!context(&ui,&main){let _=wallet.request(json!({"op":"cancel","quote":quote["quote"]}),"Deposit cancelled.").await;main.review.store(false,Ordering::Release);wallet.shutdown();return;}if let Some(d)=dialog.upgrade(){handed.set(true);d.close();}confirm(&ui,main,quote,Some(wallet),String::new(),None);return;},Err(e)=>{main.review.store(false,Ordering::Release);label.set_text(&e);break;}}
     }
     label.set_text(&format!("Waiting for confirmations. {} XMR observed; {} XMR spendable. Scanned block {}. Nothing is sent until you review the fee.",engine::xmr(total),engine::xmr(unlocked),snapshot.height));
     // A confirmed outgoing transaction, not an empty unscanned balance, establishes a spent link.
     if total==0&&snapshot.transactions.iter().any(|t|t["direction"]==1&&t["confirmations"].as_u64().unwrap_or(0)>0){label.set_text("This link has a confirmed outgoing payment. No funds are available to deposit.");break;}
     glib::timeout_future(Duration::from_secs(30)).await;
    }wallet.shutdown();
   });
  });
        }
    }
}
fn pay_request(ui: &Rc<Ui>, main: Arc<Controller>, payment: wire::Payment, peer: String) {
    if payment.network != main.record.lock().unwrap().network {
        ui.notice("This request uses another Monero network.");
        return;
    }
    if main.status().busy || !main.status().snapshot.is_some_and(|s| s.scanned) {
        ui.notice("Unlock your wallet and wait for its automatic scan.");
        return;
    }
    let Some(amount) = payment.amount else {
        ui.notice("This request has no amount. Ask the sender for an amount-specific request.");
        return;
    };
    main.review.store(true, Ordering::Release);
    ui.notice("Calculating the requested payment and fee…");
    let weak = Rc::downgrade(ui);
    glib::spawn_future_local(async move {
        let result = main
            .request(
                json!({"op":"prepare","destination":payment.address,"amount":amount.to_string()}),
                "Preparing requested payment…",
            )
            .await;
        if let Some(ui) = weak.upgrade().filter(|u| context(u, &main)) {
            match result {
                Ok(quote) => confirm(&ui, main, quote, None, peer, Some(payment)),
                Err(e) => {
                    main.review.store(false, Ordering::Release);
                    ui.notice(&e);
                }
            }
        } else {
            if let Ok(quote) = result {
                let _ = main
                    .request(
                        json!({"op":"cancel","quote":quote["quote"]}),
                        "Payment cancelled.",
                    )
                    .await;
            }
            main.review.store(false, Ordering::Release);
        }
    });
}
pub fn retained(ui: &Rc<Ui>) {
    let Some(main) = panel::current(ui) else {
        return;
    };
    let records =
        engine::claim_records(&ui.store, &main.owner, &main.record.lock().unwrap().network);
    let body = bx(true, 12);
    margins(&body, 18);
    body.add_css_class("monero-money-pane");
    if records.is_empty() {
        body.append(&text("No payment links yet", "heading"));
    }
    for record in records {
        let info = record.claim.as_ref().unwrap();
        let row = bx(true, 6);
        row.append(&text(
            &format!("{} XMR · {}", engine::xmr(info.amount), info.state),
            "heading",
        ));
        row.append(&wrap(&info.peer, "caption dim-label"));
        let hashes = wrap(&info.hashes.join("\n"), "caption monospace");
        hashes.set_selectable(true);
        hashes.set_width_chars(1);
        row.append(&hashes);
        let button = gtk::Button::with_label("Open retained link");
        row.append(&button);
        let weak = Rc::downgrade(ui);
        let main = main.clone();
        button.connect_clicked(move |b| {
            let Some(ui) = weak.upgrade().filter(|u| context(u, &main)) else {
                return;
            };
            b.set_sensitive(false);
            ui.notice("Opening retained payment link…");
            let wallet = Controller::new(&main.owner, record.clone());
            let config = panel::settings(&ui);
            let weak = weak.clone();
            let main = main.clone();
            let button = b.clone();
            glib::spawn_future_local(async move {
                let result = async {
                    wallet.open(config.clone()).await?;
                    let uncertain = wallet
                        .record
                        .lock()
                        .unwrap()
                        .claim
                        .as_ref()
                        .is_some_and(|c| matches!(c.state.as_str(), "unknown" | "broadcasting"));
                    if uncertain {
                        wallet.scan(config).await?;
                        let snapshot = wallet
                            .status()
                            .snapshot
                            .ok_or("Payment link scan unavailable.")?;
                        if snapshot.balance.parse::<u64>().unwrap_or(0) > 0 {
                            let hashes = wallet
                                .record
                                .lock()
                                .unwrap()
                                .claim
                                .as_ref()
                                .unwrap()
                                .hashes
                                .clone();
                            wallet.claim_state("broadcast", hashes).await?;
                        }
                    }
                    wallet.claim_body().await
                }
                .await;
                button.set_sensitive(true);
                if let Some(ui) = weak.upgrade().filter(|u| context(u, &main)) {
                    match result {
                        Ok(body) => retained_actions(&ui, &main, &body),
                        Err(e) => ui.notice(&e),
                    }
                }
                wallet.shutdown();
            });
        });
        body.append(&row);
    }
    ui.dialog("Payment links", &scroll(&body), 440, 520);
}
fn retained_actions(ui: &Rc<Ui>, main: &Arc<Controller>, body: &str) {
    let panel = bx(true, 12);
    margins(&panel, 18);
    panel.add_css_class("monero-money-pane");
    panel.append(&wrap("Re-share the existing funded link or deposit its remaining funds to your selected wallet. Re-sharing never funds it again.","body"));
    let send = gtk::Button::with_label("Share in current chat");
    let deposit = gtk::Button::with_label("Deposit to your wallet");
    panel.append(&send);
    panel.append(&deposit);
    let peer = ui.state.borrow().current().jid.clone();
    let weak = Rc::downgrade(ui);
    let payload = zeroize::Zeroizing::new(body.to_owned());
    let wallet = main.clone();
    let target_peer = peer.clone();
    send.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            if queue(&ui, &wallet, &target_peer, &payload) {
                ui.notice("Existing claim link queued.");
            }
        }
    });
    let weak = Rc::downgrade(ui);
    let payload = zeroize::Zeroizing::new(body.to_owned());
    deposit.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            open(&ui, &payload, &peer);
        }
    });
    ui.dialog("Retained payment link", &panel, 420, 260);
}
