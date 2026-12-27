//! A compact native profile card shared by chat avatars and participant lists.
use crate::{model::Chat, protocol::Command, ui::Ui, widgets::*};
use adw::prelude::*;
use gtk::glib;
use std::{
    rc::Rc,
    time::{Duration, Instant},
};
#[derive(Clone,Debug,PartialEq,Eq)]
enum RoomRemovalTarget { Member(String), Occupant(crate::rooms::members::Participant) }
fn room_removal_target(people:&[crate::rooms::members::Participant],target:&crate::rooms::members::Participant)->Option<RoomRemovalTarget> {
    let local=people.iter().find(|person|person.own)?;
    if target.own||!people.iter().any(|person|person==target){return None}
    if matches!(local.affiliation.as_str(),"owner"|"admin")
        && let Some(address)=target.jid.as_ref().filter(|address|crate::protocol::bare(address).ok().as_deref()==Some(address.as_str()))
    {return Some(RoomRemovalTarget::Member(address.clone()))}
    (local.role=="moderator"||matches!(local.affiliation.as_str(),"owner"|"admin"))
        .then(||RoomRemovalTarget::Occupant(target.clone()))
}

pub(crate) struct ProfileControls {
    owner: String,
    peer: String,
    fallback: String,
    room: Option<(String,String)>,
    title: gtk::Label,
    status: gtk::Label,
    message: gtk::Label,
    activity: gtk::Label,
    clear_activity: Option<gtk::Button>,
    banner: gtk::Overlay,
    banner_image: gtk::Picture,
    remove_banner: Option<gtk::Button>,
}

impl Ui {
    fn profile_chat(&self, peer: &str, name: &str, room: Option<&(String,String)>) -> Chat {
        if let Some((room,nick)) = room {
            if let Some(person) = self.room_rosters.borrow().get(room)
                .and_then(|people| people.iter().find(|person| &person.nick == nick))
            {
                return self.participant_chat(room,person);
            }
        }
        let mut chat = self.state.borrow().chats.iter().find(|chat| chat.jid == peer).cloned()
            .unwrap_or_else(||Chat { name:name.into(),jid:peer.into(),group:peer.contains('/'),..Default::default() });
        if chat.id=="saved" {chat.id=peer.into();chat.name=name.into();}
        if let Some(local) = self.local_contacts.borrow().get(peer) { chat.local_name=local.nickname.clone(); }
        if room.is_some() { chat.name=name.into();chat.subtitle="Not in this room".into(); }
        chat
    }
    pub(crate) fn participant_profile_card(self: &Rc<Self>, anchor:&impl IsA<gtk::Widget>, room:&str, person:&crate::rooms::members::Participant) {
        let peer=self.participant_chat(room,person).jid;
        self.profile_card_context(anchor,&peer,&person.nick,Some((room.into(),person.nick.clone())),Some(person.clone()));
    }
    pub(crate) fn refresh_profile_card(&self) {
        let controls=self.profile_controls.borrow();
        let Some(card)=controls.as_ref().filter(|card|card.owner==self.state.borrow().account) else{return};
        if self.active_profile.borrow().as_ref().is_none_or(|popup|!popup.is_visible()) {return;}
        let chat=self.profile_chat(&card.peer,&card.fallback,card.room.as_ref());
        card.title.set_label(&crate::text_safety::visible(chat.display_name(),128));
        card.status.set_label(&self.profile_status_text(&chat,card.room.is_some()));
        let message = self.profile_message_text(&chat, card.room.is_some());
        card.message.set_label(&message);
        card.message.set_visible(!message.is_empty());
        let activity=self.profile_activity_text(&card.peer,card.room.is_some()).unwrap_or_default();
        card.activity.set_label(&activity);
        card.activity.set_visible(!activity.is_empty());
        card.status.set_visible(message.is_empty() && activity.is_empty());
        if let Some(clear)=card.clear_activity.as_ref() {
            clear.set_visible(self.contact_activity.borrow().contains_key(&card.peer));
        }
        if let Some(old)=card.banner.last_child().filter(|old|old.is::<adw::Avatar>()||old.is::<crate::profile_avatar::ProfileAvatar>()) {card.banner.remove_overlay(&old);}
        add_avatar(self,&card.banner,&chat,card.room.is_some());
    }
    fn profile_activity_text(&self,peer:&str,room:bool)->Option<String> {
        if room {return None}
        self.contact_activity
            .borrow()
            .get(peer)
            .map(|activity|activity.label.clone())
            .or_else(|| self.activity_errors.borrow().get(peer).cloned())
    }
    fn profile_message_text(&self, chat:&Chat, room:bool)->String {
        if room || chat.group || chat.subtitle != "Online" || !self.shows_contact_status() { return String::new(); }
        self.contact_status_text.borrow().get(&chat.jid).cloned().unwrap_or_default()
    }
    pub(crate) fn set_profile_banner(&self, peer:&str, texture:Option<&gtk::gdk::Texture>) {
        let controls = self.profile_controls.borrow();
        let Some(card) = controls.as_ref().filter(|card| card.peer == peer && card.owner == self.state.borrow().account) else { return; };
        card.banner_image.set_paintable(texture);
        card.banner_image.set_visible(texture.is_some());
        if let Some(remove) = card.remove_banner.as_ref() { remove.set_visible(texture.is_some()); }
    }
    pub(crate) fn profile_banner_changed(self:&Rc<Self>, peer:&str) {
        self.profile_banners.borrow_mut().invalidate(peer);
        if self.profile_controls.borrow().as_ref().is_some_and(|card| card.peer == peer && card.room.is_none())
            && self.active_profile.borrow().as_ref().is_some_and(|popup| popup.is_visible()) {
            self.refresh_profile_banner(peer, true);
        }
    }
    fn refresh_profile_activity(self:&Rc<Self>,peer:&str) {
        let account=self.state.borrow().account.clone();
        if peer.contains('/')||(!self.online.get()){return}
        self.activity_errors.borrow_mut().remove(peer);
        let (reply,receive)=tokio::sync::oneshot::channel();
        if !self.command(Command::ActivityFetch{peer:peer.into(),reply}){return}
        let mut revisions=self.activity_revisions.borrow_mut();
        let revision=revisions.entry(peer.into()).or_default();
        *revision=revision.wrapping_add(1);
        let request_revision=*revision;
        drop(revisions);
        let ui=Rc::downgrade(self);let peer=peer.to_owned();let generation=self.generation.get();
        glib::spawn_future_local(async move {
            let result=receive.await;
            let Some(ui)=ui.upgrade().filter(|ui|ui.generation.get()==generation&&ui.state.borrow().account==account)else{return};
            if ui.activity_revisions.borrow().get(&peer).copied()!=Some(request_revision){return}
            match result {
                Ok(Ok(activity))=>{
                    if let Some(activity)=activity {ui.contact_activity.borrow_mut().insert(peer.clone(),activity);}
                    else {ui.contact_activity.borrow_mut().remove(&peer);}
                    ui.activity_loaded.borrow_mut().insert(peer);
                    ui.refresh_profile_card();
                }
                Ok(Err(error))=>{
                    ui.activity_errors.borrow_mut().insert(peer, error.into());
                    ui.refresh_profile_card();
                }
                Err(_)=>{
                    ui.activity_errors.borrow_mut().insert(peer, "Activity loading was interrupted.".into());
                    ui.refresh_profile_card();
                }
            }
        });
    }
    fn publish_profile_activity(self:&Rc<Self>,publication:Option<crate::activity::Publication>) {
        let account=self.state.borrow().account.clone();
        let mut revisions=self.activity_revisions.borrow_mut();
        let revision=revisions.entry(account.clone()).or_default();
        *revision=revision.wrapping_add(1);
        let request_revision=*revision;
        drop(revisions);
        let (reply,receive)=tokio::sync::oneshot::channel();
        if !self.command(Command::ActivityPublish{publication,reply}) {
            self.notice("Reconnect before changing your activity.");
            return;
        }
        let generation=self.generation.get();
        let ui=Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result=receive.await;
            let Some(ui)=ui.upgrade().filter(|ui|ui.generation.get()==generation&&ui.state.borrow().account==account)else{return};
            match result {
                Ok(Ok(activity))=>{
                    if ui.activity_revisions.borrow().get(&account).copied()!=Some(request_revision) {
                        ui.notice("Activity updated.");
                        return;
                    }
                    if let Some(activity)=activity {ui.contact_activity.borrow_mut().insert(account.clone(),activity);}
                    else {ui.contact_activity.borrow_mut().remove(&account);}
                    ui.activity_loaded.borrow_mut().insert(account);
                    ui.refresh_profile_card();
                    ui.notice("Activity updated.");
                }
                Ok(Err(error))=>ui.notice(error),
                Err(_)=>ui.notice("Activity update was interrupted."),
            }
        });
    }
    fn show_activity_editor(self:&Rc<Self>) {
        let form=bx(true,8);
        let categories:Vec<_>=crate::activity::CATEGORIES.iter().map(|(_,label)|*label).collect();
        let category=gtk::DropDown::from_strings(&categories);
        category.set_hexpand(true);
        let specific=gtk::Entry::builder().placeholder_text("Optional detail (for example: coding)").build();
        let text=gtk::Entry::builder().placeholder_text("Optional message").max_length(512).build();
        form.append(&category);form.append(&specific);form.append(&text);
        let dialog=adw::AlertDialog::builder().heading("Set Activity").body("This activity is shared with contacts who can see your presence.").extra_child(&form).build();
        dialog.add_responses(&[("cancel","Cancel"),("publish","Publish")]);
        dialog.set_response_appearance("publish",adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("publish"));dialog.set_close_response("cancel");
        let ui=Rc::downgrade(self);
        dialog.connect_response(Some("publish"),move|_,_|if let Some(ui)=ui.upgrade(){
            let index=category.selected() as usize;
            let Some((category,_))=crate::activity::CATEGORIES.get(index)else{return};
            let specific=specific.text().trim().to_ascii_lowercase().split_whitespace().collect::<Vec<_>>().join("_");
            let specific=(!specific.is_empty()).then_some(specific);
            let text=crate::text_safety::visible(&text.text(),512);
            ui.publish_profile_activity(Some(crate::activity::Publication{category:(*category).into(),specific,text}));
        });
        dialog.present(Some(&self.window));
    }
    fn confirm_clear_profile_activity(self:&Rc<Self>) {
        let dialog=adw::AlertDialog::builder().heading("Clear Activity?").body("Your contacts will be notified that you are no longer publishing an activity.").build();
        dialog.add_responses(&[("cancel","Cancel"),("clear","Clear Activity")]);
        dialog.set_response_appearance("clear",adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));dialog.set_close_response("cancel");
        let ui=Rc::downgrade(self);
        dialog.connect_response(Some("clear"),move|_,_|if let Some(ui)=ui.upgrade(){ui.publish_profile_activity(None);});
        dialog.present(Some(&self.window));
    }

    pub(crate) fn profile_button(
        self: &Rc<Self>,
        child: &impl IsA<gtk::Widget>,
        peer: &str,
        name: &str,
    ) -> gtk::Button {
        let button = gtk::Button::builder()
            .child(child)
            .tooltip_text(format!("View {name}'s profile"))
            .css_classes(["flat", "profile-target"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&format!(
            "View {name}'s profile"
        ))]);
        let ui = Rc::downgrade(self);
        let peer = peer.to_string();
        let name = name.to_string();
        let owner = Rc::downgrade(self);
        button.connect_unmap(move |button| {
            if let Some(ui) = owner.upgrade() {
                if let Some(popup) = ui
                    .active_profile
                    .borrow()
                    .as_ref()
                    .filter(|p| p.parent().as_ref() == Some(button.upcast_ref()))
                {
                    popup.popdown();
                    if popup.parent().is_some() {
                        popup.unparent();
                    }
                }
            }
        });
        button.connect_clicked(move |button| {
            if let Some(ui) = ui.upgrade() {
                ui.profile_card(button, &peer, &name);
            }
        });
        button
    }
    pub(crate) fn profile_card(
        self: &Rc<Self>,
        anchor: &impl IsA<gtk::Widget>,
        peer: &str,
        name: &str,
    ) {
        self.profile_card_context(anchor,peer,name,None,None);
    }
    fn profile_card_context(self:&Rc<Self>,anchor:&impl IsA<gtk::Widget>,peer:&str,name:&str,room:Option<(String,String)>,participant:Option<crate::rooms::members::Participant>) {
        if peer.is_empty() {
            return;
        }
        if let Some(previous) = self.active_profile.borrow_mut().take() {
            previous.popdown();
            if previous.parent().is_some() {
                previous.unparent();
            }
        }
        let chat = self.profile_chat(peer,name,room.as_ref());
        let popup = gtk::Popover::builder()
            .has_arrow(false)
            .autohide(true)
            .build();
        popup.add_css_class("profile-card");
        popup.set_parent(anchor);
        let body = bx(true, 12);
        body.add_css_class("profile-card-panel");
        body.set_width_request(300);
        let banner = gtk::Overlay::new();
        banner.set_height_request(108);
        let color = gtk::Overlay::new();
        color.add_css_class("profile-card-banner");
        color.set_overflow(gtk::Overflow::Hidden);
        color.set_margin_bottom(32);
        let banner_image = gtk::Picture::new();
        banner_image.add_css_class("profile-banner-image");
        banner_image.set_content_fit(gtk::ContentFit::Cover);
        banner_image.set_can_shrink(true);
        banner_image.set_alternative_text(Some("Profile banner"));
        let is_direct_profile=room.is_none()&&!chat.group;
        let is_own_profile=is_direct_profile&&peer==self.state.borrow().account;
        let banner_texture = if is_direct_profile { self.profile_banners.borrow().image(peer) } else { None };
        banner_image.set_paintable(banner_texture.as_ref());
        banner_image.set_visible(banner_texture.is_some());
        color.set_child(Some(&bx(false,0)));
        color.add_overlay(&banner_image);
        banner.set_child(Some(&color));
        add_avatar(self,&banner,&chat,room.is_some());
        body.append(&banner);
        let content = bx(true, 10);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.set_margin_bottom(12);
        let title = wrap(
            &crate::text_safety::visible(chat.display_name(), 128),
            "title-2",
        );
        title.set_xalign(0.);
        title.set_max_width_chars(30);
        content.append(&title);
        let address = wrap(peer, "caption dim-label");
        address.set_selectable(true);
        address.set_xalign(0.);
        address.set_max_width_chars(35);
        address.add_css_class("profile-address");
        address.set_halign(gtk::Align::Start);
        content.append(&address);
        let status = wrap(&self.profile_status_text(&chat,room.is_some()), "caption");
        if room.is_none() && !chat.group { self.refresh_last_activity(peer); }
        status.set_xalign(0.);
        let message_text=self.profile_message_text(&chat,room.is_some());
        let message=wrap(&message_text,"body");
        message.set_xalign(0.);
        message.set_selectable(true);
        message.set_max_width_chars(40);
        message.set_visible(!message_text.is_empty());
        let activity_text=self.profile_activity_text(peer,room.is_some()).unwrap_or_default();
        let activity=wrap(&activity_text,"body");
        activity.set_xalign(0.);
        activity.set_max_width_chars(40);
        activity.set_selectable(true);
        activity.set_visible(!activity_text.is_empty());
        content.append(&activity);
        content.append(&message);
        status.set_visible(message_text.is_empty() && activity_text.is_empty());
        content.append(&status);
        let clear_activity=if is_own_profile {
            let set=gtk::Button::with_label("Set Activity…");
            let ui=Rc::downgrade(self);
            set.connect_clicked(move |_|if let Some(ui)=ui.upgrade(){ui.show_activity_editor();});
            content.append(&set);
            let clear=gtk::Button::with_label("Clear Activity");
            clear.set_visible(self.contact_activity.borrow().contains_key(peer));
            let ui=Rc::downgrade(self);
            clear.connect_clicked(move |_|if let Some(ui)=ui.upgrade(){ui.confirm_clear_profile_activity();});
            content.append(&clear);
            Some(clear)
        }else{None};
        let remove_banner = if is_own_profile {
            let change = gtk::Button::with_label("Change Banner…");
            let ui=Rc::downgrade(self);
            change.connect_clicked(move |_|if let Some(ui)=ui.upgrade(){ui.edit_profile_banner();});
            content.append(&change);
            let remove=gtk::Button::with_label("Remove Banner");
            remove.set_visible(banner_texture.is_some());
            let ui=Rc::downgrade(self);
            remove.connect_clicked(move |_|if let Some(ui)=ui.upgrade(){ui.publish_profile_banner(None);});
            content.append(&remove);
            Some(remove)
        } else {None};
        let fields = bx(true, 10);
        content.append(&fields);
        let feedback = wrap(
            if self.online.get() {
                "Loading profile…"
            } else {
                "Connect to load profile details."
            },
            "caption dim-label",
        );
        feedback.set_xalign(0.);
        content.append(&feedback);
        let mut preferred_focus = None;
        if !peer.contains('/') && peer != self.state.borrow().account {
            let message = gtk::Button::with_label("Message");
            message.add_css_class("suggested-action");
            preferred_focus = Some(message.clone());
            let ui = Rc::downgrade(self);
            let peer = peer.to_string();
            let pop = popup.downgrade();
            message.connect_clicked(move |_| {
                if let Some(ui) = ui.upgrade() {
                    let id = ui.state.borrow_mut().chat_for(&peer).id.clone();
                    if let Some(pop) = pop.upgrade() {
                        pop.popdown();
                    }
                    ui.select_chat(&id);
                }
            });
            content.append(&message);
            let edit = gtk::Button::with_label("Edit Local Details");
            let ui = Rc::downgrade(self);
            let peer = chat.jid.clone();
            let pop = popup.downgrade();
            edit.connect_clicked(move |_| {
                if let Some(ui) = ui.upgrade() {
                    if let Some(pop) = pop.upgrade() {
                        pop.popdown();
                    }
                    ui.edit_contact_details(&peer);
                }
            });
            content.append(&edit);
        }
        if let (Some((room_id,_)),Some(participant))=(room.as_ref(),participant.as_ref()) {
            let removal=self.room_rosters.borrow().get(room_id)
                .and_then(|people|room_removal_target(people,participant));
            if let Some(removal)=removal {
                let remove=gtk::Button::with_label("Remove from Room");
                remove.add_css_class("destructive-action");
                if preferred_focus.is_none(){preferred_focus=Some(remove.clone());}
                let ui=Rc::downgrade(self);let room_id=room_id.clone();let participant=participant.clone();let pop=popup.downgrade();
                remove.connect_clicked(move |_|if let Some(ui)=ui.upgrade(){
                    if let Some(pop)=pop.upgrade(){pop.popdown();}
                    ui.confirm_remove_room_participant(&room_id,&participant,removal.clone());
                });
                content.append(&remove);
            }
        }
        let scroll = gtk::ScrolledWindow::builder()
            .child(&content)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(420)
            .build();
        body.append(&scroll);
        popup.set_child(Some(&body));
        let weak = popup.downgrade();
        popup.connect_closed(move |_| {
            if let Some(p) = weak.upgrade() {
                if p.parent().is_some() {
                    p.unparent();
                }
            }
        });
        self.profile_controls.replace(Some(ProfileControls {
            owner:self.state.borrow().account.clone(),peer:peer.into(),fallback:name.into(),room,
            title:title.clone(),status:status.clone(),message:message.clone(),activity:activity.clone(),clear_activity:clear_activity.clone(),banner:banner.clone(),banner_image:banner_image.clone(),remove_banner,
        }));
        self.active_profile.replace(Some(popup.clone()));
        popup.popup();
        if is_direct_profile {self.refresh_profile_activity(peer);self.refresh_profile_banner(peer,false);}
        if let Some(button) = preferred_focus {
            button.grab_focus();
        }
        if let Some((_, card)) = self.profile_cache.borrow().get(peer) {
            render(&fields, card);
            feedback.set_label("");
            feedback.set_visible(false);
        }
        if !self.online.get()
            || self
                .profile_cache
                .borrow()
                .get(peer)
                .is_some_and(|(when, _)| when.elapsed() < Duration::from_secs(300))
        {
            return;
        }
        let (reply, receive) = tokio::sync::oneshot::channel();
        if !self.command(Command::Profile {
            peer: peer.into(),
            reply,
        }) {
            feedback.set_label("Connect to load profile details.");
            return;
        }
        let ui = Rc::downgrade(self);
        let peer = peer.to_string();
        let generation = self.generation.get();
        let owner = self.state.borrow().account.clone();
        let pop = popup.downgrade();
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = ui.upgrade().filter(|ui| {
                ui.generation.get() == generation && ui.state.borrow().account == owner
            }) else {
                return;
            };
            if pop.upgrade().is_none_or(|p| !p.is_visible()) {
                return;
            }
            match result {
                Ok(Ok(card)) => {
                    render(&fields, &card);
                    feedback.set_visible(false);
                    feedback.set_label("");
                    if ui.profile_cache.borrow().len() >= 128 {
                        ui.profile_cache.borrow_mut().clear();
                    }
                    ui.profile_cache
                        .borrow_mut()
                        .insert(peer, (Instant::now(), card));
                }
                Ok(Err(error)) => feedback.set_label(error),
                Err(_) => feedback.set_label(
                    "Profile loading was interrupted. Close and reopen the card to retry.",
                ),
            }
        });
    }
    fn confirm_remove_room_participant(self:&Rc<Self>,room:&str,participant:&crate::rooms::members::Participant,removal:RoomRemovalTarget) {
        let name=crate::text_safety::visible(&participant.nick,128);
        let room_label=crate::text_safety::visible(room,256);
        let alert=adw::AlertDialog::builder()
            .heading(format!("Remove {name} from This Room?"))
            .body(format!("{name} will be removed from {room_label}. The room server decides whether this request is allowed."))
            .build();
        alert.add_responses(&[("cancel","Cancel"),("remove","Remove")]);
        alert.set_default_response(Some("cancel"));alert.set_close_response("cancel");
        alert.set_response_appearance("remove",adw::ResponseAppearance::Destructive);
        let ui=Rc::downgrade(self);let room=room.to_owned();let participant=participant.clone();
        let generation=self.generation.get();let owner=self.state.borrow().account.clone();
        alert.connect_response(Some("remove"),move|_,_|{
            let Some(ui)=ui.upgrade().filter(|ui|ui.generation.get()==generation&&ui.state.borrow().account==owner)else{return};
            let name=crate::text_safety::visible(&participant.nick,128);
            let (reply,receive)=tokio::sync::oneshot::channel();
            let membership=matches!(&removal,RoomRemovalTarget::Member(_));
            let sent=match &removal {
                RoomRemovalTarget::Member(address)=>ui.command(Command::RemoveRoomMember{peer:room.clone(),address:address.clone(),reply}),
                RoomRemovalTarget::Occupant(participant)=>ui.command(Command::KickRoom{peer:room.clone(),participant:participant.clone(),reply}),
            };
            if !sent {
                ui.notice("Reconnect before removing someone from this room.");return;
            }
            let pending=adw::Toast::new(&format!("Removing {name} from this room…"));pending.set_timeout(0);ui.show_toast(pending.clone());
            let weak=Rc::downgrade(&ui);let owner=owner.clone();
            glib::spawn_future_local(async move {
                let result=receive.await;
                pending.dismiss();
                let Some(ui)=weak.upgrade().filter(|ui|ui.generation.get()==generation&&ui.state.borrow().account==owner)else{return};
                match result {
                    Ok(Ok(()))=>ui.notice(if membership {"Membership removed. Waiting for the room's participant list to update."} else {"Removal requested. Waiting for the room's participant list to update."}),
                    Ok(Err(error))=>ui.notice(&format!("Could not remove {name}: {}",crate::room_members_ui::room_removal_error(&error))),
                    Err(_)=>ui.notice(&format!("Could not remove {name}: the request was interrupted.")),
                }
            });
        });
        alert.present(Some(&self.window));
    }
}
fn render(body: &gtk::Box, card: &crate::profiles::Profile) {
    while let Some(child) = body.first_child() {
        body.remove(&child);
    }
    for (name, value) in &card.fields {
        let group = bx(true, 3);
        let caption = text(name, "caption dim-label");
        caption.set_xalign(0.);
        group.append(&caption);
        let value = wrap(value, "");
        value.set_xalign(0.);
        value.set_max_width_chars(32);
        value.set_selectable(true);
        group.append(&value);
        body.append(&group);
    }
}

impl Ui {
    fn profile_status_text(&self,chat:&Chat,room:bool)->String {
        let base=profile_status(chat,room);
        if room||chat.group { base.into() } else { self.status_text(&chat.jid,base) }
    }
}
fn profile_status(chat:&Chat, room:bool)->&str {
    if room && !chat.subtitle.is_empty() { &chat.subtitle }
    else if chat.group { "Room participant" }
    else if !chat.subtitle.is_empty() { &chat.subtitle }
    else { "Presence unavailable" }
}
fn add_avatar(ui:&Ui,banner:&gtk::Overlay,chat:&Chat,room:bool) {
    let avatar=ui.chat_avatar(chat,72);
    // A person (not a room occupant or a group) gets the status circle.
    let shown:gtk::Widget=if !chat.has_status_circle() {avatar.upcast()} else {
        let dot=crate::profile_avatar::ProfileAvatar::new(&avatar);
        // In a room the status is the occupant's presence in it; otherwise the contact's own.
        dot.set_presence(if room {crate::components::Presence::from_status(&chat.subtitle)} else {ui.contact_presence(chat)});
        // A contact's circle follows the status privacy option; an occupant's is their room presence.
        if !room {dot.set_dot_visible(ui.shows_contact_status());}
        dot.upcast()
    };
    shown.set_halign(gtk::Align::Start);shown.set_valign(gtk::Align::End);shown.set_margin_start(12);
    banner.add_overlay(&shown);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::{Account,State},rooms::members::Participant};
    use gtk::{gdk,gio};
    fn room_person(nick:&str,affiliation:&str,role:&str,own:bool)->Participant {Participant{
        nick:nick.into(),jid:Some(format!("{}@example.invalid",nick.to_lowercase())),affiliation:affiliation.into(),role:role.into(),show:String::new(),own,hats:vec![]
    }}
    #[test]
    fn participant_removal_uses_membership_for_admins_and_kicks_for_moderators_or_anonymous_rooms() {
        let target=room_person("Target","member","participant",false);
        for (affiliation,role) in [("owner","participant"),("admin","participant")] {
            let local=room_person("Local",affiliation,role,true);
            assert_eq!(room_removal_target(&[local,target.clone()],&target),Some(RoomRemovalTarget::Member("target@example.invalid".into())));
        }
        let moderator=room_person("Local","member","moderator",true);
        assert_eq!(room_removal_target(&[moderator,target.clone()],&target),Some(RoomRemovalTarget::Occupant(target.clone())));
        let mut anonymous=target.clone();anonymous.jid=None;let owner=room_person("Local","owner","moderator",true);
        assert_eq!(room_removal_target(&[owner,anonymous.clone()],&anonymous),Some(RoomRemovalTarget::Occupant(anonymous)));
        let ordinary=room_person("Local","member","participant",true);
        assert_eq!(room_removal_target(&[ordinary,target.clone()],&target),None);
        let local=room_person("Local","owner","moderator",true);
        assert_eq!(room_removal_target(&[local.clone(),target.clone()],&local),None);
        assert_eq!(room_removal_target(&[local],&target),None);
    }

    fn settle(milliseconds:u64) {let context=glib::MainContext::default();let until=Instant::now()+Duration::from_millis(milliseconds);while Instant::now()<until{while context.iteration(false){}std::thread::sleep(Duration::from_millis(2));}}
    fn find_button(widget:&gtk::Widget,label:&str)->Option<gtk::Button>{
        if let Some(button)=widget.downcast_ref::<gtk::Button>().filter(|button|button.label().as_deref()==Some(label)){return Some(button.clone());}
        let mut child=widget.first_child();while let Some(current)=child{if let Some(found)=find_button(&current,label){return Some(found);}child=current.next_sibling();}None
    }
    fn shows_text(widget:&gtk::Widget,text:&str)->bool{
        if widget.downcast_ref::<gtk::Label>().is_some_and(|label|label.text().contains(text)){return true;}
        let mut child=widget.first_child();while let Some(current)=child{if shows_text(&current,text){return true;}child=current.next_sibling();}false
    }
    #[gtk::test]
    #[ignore="requires a private GTK display and D-Bus"]
    fn direct_profile_shows_activity_message_pill_and_live_banner_without_redundant_status() {
        use crate::protocol::BackendEvent;
        adw::init().unwrap();
        let app=adw::Application::builder().application_id("com.negzero.ProfileLayoutFixture").flags(gio::ApplicationFlags::NON_UNIQUE).build();
        app.register(gio::Cancellable::NONE).unwrap();
        let ui=Ui::new(&app,true);
        let (owner,peer)=("owner@example.invalid","bot@example.invalid");
        ui.store.save_account(&Account{jid:owner.into(),host:String::new(),port:5222,direct_tls:false}).unwrap();
        let mut state=State::live(owner,vec![]);
        let chat=state.chat_for(peer);chat.contact=true;chat.subtitle="Online".into();
        ui.activate_state(state);ui.window.present();settle(150);
        ui.backend_event(ui.generation.get(),owner,BackendEvent::ContactStatus{
            peer:peer.into(),detail:Some(crate::contact_status::Detail{show:crate::contact_status::Show::DoNotDisturb,idle_since:None}),
            text:"I am a cat. Type me !help".into(),
        });
        ui.backend_event(ui.generation.get(),owner,BackendEvent::ActivityChanged{
            peer:peer.into(),change:crate::activity::Change::Published(crate::activity::Activity{id:"current".into(),label:"Working · Coding".into()}),
        });
        ui.profile_card(&ui.title,peer,peer);settle(100);
        let popup=ui.active_profile.borrow().as_ref().unwrap().clone();
        let controls=ui.profile_controls.borrow();let card=controls.as_ref().unwrap();
        assert_eq!(card.activity.label(),"Working · Coding");assert!(card.activity.is_visible());
        assert_eq!(card.message.label(),"I am a cat. Type me !help");assert!(card.message.is_visible());
        assert!(!card.status.is_visible(),"the dot already describes DND");
        assert!(card.remove_banner.is_none(),"contacts cannot edit someone else's shared banner");
        let avatar=card.banner.last_child().unwrap().downcast::<crate::profile_avatar::ProfileAvatar>().unwrap();
        assert_eq!(avatar.presence(),crate::components::Presence::Busy);
        assert!(popup.width()<600,"banner artwork must not widen the profile");
        drop(controls);
        fn address(widget:&gtk::Widget)->Option<gtk::Label>{
            if let Some(label)=widget.downcast_ref::<gtk::Label>().filter(|label|label.has_css_class("profile-address")){return Some(label.clone());}
            let mut child=widget.first_child();while let Some(widget)=child{if let Some(label)=address(&widget){return Some(label);}child=widget.next_sibling();}None
        }
        assert_eq!(address(popup.upcast_ref()).unwrap().label(),peer);
        let image:gdk::Texture=gdk::MemoryTexture::new(4,1,gdk::MemoryFormat::R8g8b8a8,&glib::Bytes::from_owned(vec![255;16]),16).upcast();
        ui.set_profile_banner(peer,Some(&image));
        assert!(ui.profile_controls.borrow().as_ref().unwrap().banner_image.is_visible());
        ui.set_profile_banner(peer,None);
        assert!(!ui.profile_controls.borrow().as_ref().unwrap().banner_image.is_visible());
        ui.backend_event(ui.generation.get(),owner,BackendEvent::ActivityChanged{peer:peer.into(),change:crate::activity::Change::Cleared});
        assert!(!ui.profile_controls.borrow().as_ref().unwrap().activity.is_visible());
        popup.popdown();
        ui.profile_card(&ui.title,owner,owner);settle(100);
        let own=ui.active_profile.borrow().as_ref().unwrap().clone();
        assert!(find_button(own.upcast_ref(),"Change Banner…").is_some());
        assert!(!ui.profile_controls.borrow().as_ref().unwrap().remove_banner.as_ref().unwrap().is_visible());
        ui.set_profile_banner(owner,Some(&image));
        assert!(ui.profile_controls.borrow().as_ref().unwrap().remove_banner.as_ref().unwrap().is_visible());
        own.popdown();ui.window.close();
    }
    #[gtk::test]
    #[ignore="requires a private GTK display and D-Bus"]
    fn room_removal_confirms_reports_progress_and_waits_for_server_presence() {
        adw::init().unwrap();let app=adw::Application::builder().application_id("com.negzero.RoomRemovalUiFixture").flags(gio::ApplicationFlags::NON_UNIQUE).build();app.register(None::<&gio::Cancellable>).unwrap();
        let ui=Ui::new(&app,true);let owner="owner@example.invalid";let room="room@conference.example.invalid";
        ui.store.save_account(&Account{jid:owner.into(),host:String::new(),port:5222,direct_tls:false}).unwrap();ui.activate_state(State::live(owner,vec![]));
        let local=room_person("Local","owner","moderator",true);let target=room_person("Target","member","participant",false);ui.room_roster_changed(room,vec![local,target.clone()]);
        let (tx,mut commands)=tokio::sync::mpsc::unbounded_channel();ui.session.replace(Some(crate::protocol::Session::fixture_channel(tx)));ui.window.present();settle(200);
        let removal=room_removal_target(ui.room_rosters.borrow().get(room).unwrap(),&target).unwrap();
        ui.confirm_remove_room_participant(room,&target,removal.clone());settle(100);let dialog=ui.window.visible_dialog().expect("confirmation appears");
        assert!(find_button(dialog.upcast_ref(),"Cancel").is_some());assert!(find_button(dialog.upcast_ref(),"Remove").is_some());dialog.close();settle(100);assert!(commands.try_recv().is_err(),"cancel sends nothing");
        ui.confirm_remove_room_participant(room,&target,removal);settle(100);let dialog=ui.window.visible_dialog().expect("confirmation appears again");let started=Instant::now();find_button(dialog.upcast_ref(),"Remove").expect("destructive action").emit_clicked();settle(100);assert!(started.elapsed()<Duration::from_millis(400),"pending feedback misses the Doherty threshold");
        assert!(shows_text(ui.toast.upcast_ref(),"Removing Target"));let reply=match commands.try_recv().expect("member removal command") {Command::RemoveRoomMember{peer,address,reply}=>{assert_eq!(peer,room);assert_eq!(address,"target@example.invalid");reply},command=>panic!("unexpected command: {command:?}")};
        reply.send(Err(crate::rooms::Error::Forbidden)).unwrap();settle(200);assert!(shows_text(ui.toast.upcast_ref(),"Could not remove Target"));assert_eq!(ui.room_rosters.borrow().get(room).unwrap().len(),2,"a denial never removes the participant locally");ui.window.close();
    }
    #[test]
    #[ignore="requires private GTK display and D-Bus"]
    fn own_room_profile_uses_public_avatar_and_saved_chat_keeps_bookmark() {
        let app=adw::Application::builder().application_id("com.negzero.OwnRoomProfileFixture").flags(gio::ApplicationFlags::NON_UNIQUE).build();app.register(None::<&gio::Cancellable>).unwrap();
        let ui=Ui::new(&app,true);let owner="owner@example.invalid";let room="room@conference.example.invalid";
        ui.store.save_account(&Account{jid:owner.into(),host:String::new(),port:5222,direct_tls:false}).unwrap();
        ui.activate_state(State::live(owner,vec![]));ui.window.present();
        let image:gdk::Texture=gdk::MemoryTexture::new(1,1,gdk::MemoryFormat::R8g8b8a8,&glib::Bytes::from_owned(vec![255,0,0,255]),4).upcast();
        ui.avatars.borrow_mut().cache.insert(owner.into(),(Instant::now()+Duration::from_secs(300),Some(image.clone())));
        let saved=ui.state.borrow().chats.iter().find(|chat|chat.id=="saved").unwrap().clone();
        let bookmark=ui.chat_avatar(&saved,40);assert_eq!(bookmark.icon_name().as_deref(),Some("user-bookmarks-symbolic"));assert!(bookmark.custom_image().is_none());
        let mut person=Participant{nick:"Room Nick".into(),jid:Some(owner.into()),affiliation:"owner".into(),role:"moderator".into(),show:String::new(),own:true,hats:vec![]};
        let check=|chat:&Chat|{
            assert_ne!(chat.id,"saved");assert_eq!(chat.jid,owner);assert!(!chat.group);
            let avatar=ui.chat_avatar(chat,40);assert_ne!(avatar.icon_name().as_deref(),Some("user-bookmarks-symbolic"));assert_eq!(avatar.custom_image().unwrap(),image.clone().upcast::<gdk::Paintable>());
        };
        // Both public-JID and anonymous rooms know the local user's account.
        for hidden in [false,true] {
            if hidden {person.jid=None;}
            ui.room_roster_changed(room,vec![person.clone()]);check(&ui.participant_chat(room,&person));
            ui.participant_profile_card(&ui.title,room,&person);
            let controls=ui.profile_controls.borrow();let card=controls.as_ref().unwrap();assert_eq!(card.peer,owner);assert_eq!(card.title.label(),"Room Nick");
            let shown=card.banner.last_child().unwrap().downcast::<crate::profile_avatar::ProfileAvatar>().unwrap();
            let avatar=shown.child().unwrap().downcast::<gtk::Overlay>().unwrap().child().unwrap().downcast::<adw::Avatar>().unwrap();
            assert_eq!(avatar.custom_image().unwrap(),image.clone().upcast::<gdk::Paintable>());drop(controls);
            ui.room_roster_changed(room,vec![]);
            check(&ui.profile_chat(owner,&person.nick,Some(&(room.into(),person.nick.clone()))));
        }
        assert_eq!(ui.state.borrow().chats.iter().find(|chat|chat.jid==owner).unwrap().id,"saved");
        ui.active_profile.borrow().as_ref().unwrap().popdown();ui.window.close();
    }
    #[test]
    #[ignore="requires private GTK display and D-Bus"]
    fn room_profile_matches_row_name_avatar_and_live_room_presence() {
        let app=adw::Application::builder().application_id("com.negzero.ProfileConsistencyFixture").flags(gio::ApplicationFlags::NON_UNIQUE).build();app.register(None::<&gio::Cancellable>).unwrap();
        let ui=Ui::new(&app,true);let owner="owner@example.invalid";let peer="friend@example.invalid";let room="room@conference.example.invalid";
        ui.store.save_account(&Account{jid:owner.into(),host:String::new(),port:5222,direct_tls:false}).unwrap();
        let mut state=State::live(owner,vec![]);let direct=state.chat_for(peer);direct.name=peer.into();direct.subtitle="Offline".into();
        ui.activate_state(state);ui.window.set_default_size(1100,700);ui.window.present();
        let pump=||{let until=Instant::now()+Duration::from_millis(200);while Instant::now()<until{glib::MainContext::default().iteration(false);std::thread::sleep(Duration::from_millis(2));}};pump();
        let image:gdk::Texture=gdk::MemoryTexture::new(1,1,gdk::MemoryFormat::R8g8b8a8,&glib::Bytes::from_owned(vec![255,0,0,255]),4).upcast();
        ui.avatars.borrow_mut().cache.insert(peer.into(),(Instant::now()+Duration::from_secs(300),Some(image.clone())));
        let mut person=Participant{nick:"Room Nick".into(),jid:Some(peer.into()),affiliation:"member".into(),role:"participant".into(),show:String::new(),own:false,hats:vec![]};
        ui.room_roster_changed(room,vec![person.clone()]);
        let row=ui.participant_chat(room,&person);assert_eq!(row.display_name(),"Room Nick");assert_eq!(row.subtitle,"Online");
        let row_avatar=ui.chat_avatar(&row,40);assert_eq!(row_avatar.custom_image().unwrap(),image.clone().upcast::<gdk::Paintable>());
        ui.participant_profile_card(&ui.title,room,&person);pump();
        let controls=ui.profile_controls.borrow();let card=controls.as_ref().unwrap();assert_eq!(card.title.label(),"Room Nick");assert_eq!(card.status.label(),"Online");
        let avatar={fn find(w:&gtk::Widget)->Option<adw::Avatar>{if let Some(a)=w.downcast_ref::<adw::Avatar>(){return Some(a.clone());}let mut c=w.first_child();while let Some(x)=c{if let Some(a)=find(&x){return Some(a);}c=x.next_sibling();}None}find(&card.banner.last_child().unwrap()).unwrap()};assert_eq!(avatar.custom_image(),row_avatar.custom_image());drop(controls);
        ui.backend_event(ui.generation.get(),owner,crate::protocol::BackendEvent::Presence{peer:peer.into(),online:false,visible:true});
        assert_eq!(ui.profile_controls.borrow().as_ref().unwrap().status.label(),"Online","direct offline must not override known room presence");
        person.show="away".into();ui.room_roster_changed(room,vec![person.clone()]);assert_eq!(ui.profile_controls.borrow().as_ref().unwrap().status.label(),"Away");
        let mut local=crate::contact_details::LocalContact::default();local.peer=peer.into();local.nickname="Local Nick".into();ui.local_contacts.borrow_mut().insert(peer.into(),local);
        ui.local_contact_avatars.borrow_mut().insert(peer.into(),image.clone());ui.refresh_profile_card();
        assert_eq!(ui.participant_chat(room,&person).display_name(),"Local Nick");assert_eq!(ui.profile_controls.borrow().as_ref().unwrap().title.label(),"Local Nick");
        ui.room_roster_changed(room,vec![]);assert_eq!(ui.profile_controls.borrow().as_ref().unwrap().status.label(),"Not in this room");
        ui.active_profile.borrow().as_ref().unwrap().popdown();ui.window.close();
    }

    #[test]
    #[ignore="requires private GTK display and D-Bus"]
    fn the_profile_avatar_has_a_status_circle_that_follows_the_room_or_the_contact() {
        use crate::components::Presence;
        use crate::profile_avatar::ProfileAvatar;
        adw::init().unwrap();
        let app=adw::Application::builder().application_id("com.negzero.ProfileCircleFixture").flags(gio::ApplicationFlags::NON_UNIQUE).build();app.register(None::<&gio::Cancellable>).unwrap();
        let ui=Ui::new(&app,true);
        let circle=|chat:&Chat,room:bool|{
            let banner=gtk::Overlay::new();add_avatar(&ui,&banner,chat,room);
            let shown=banner.last_child().unwrap();
            let Some(dot)=shown.downcast_ref::<ProfileAvatar>().cloned() else{return None};
            Some(dot.presence())
        };
        let chat=|subtitle:&str,group:bool|Chat{jid:"bob@example.invalid".into(),subtitle:subtitle.into(),group,..Default::default()};
        // In a room the circle is the occupant's presence there; anything else is grey.
        for (text,want) in [("Online",Presence::Online),("Away",Presence::Away),("Busy",Presence::Busy),("Not in this room",Presence::Unknown),("",Presence::Unknown)] {
            assert_eq!(circle(&chat(text,false),true),Some(want),"room {text:?}");
        }
        // For a contact it follows what their presence stanzas said.
        ui.contact_status.borrow_mut().insert("bob@example.invalid".into(),crate::contact_status::Detail{show:crate::contact_status::Show::DoNotDisturb,idle_since:None});
        assert_eq!(circle(&chat("Online",false),false),Some(Presence::Busy));
        assert_eq!(circle(&chat("Offline",false),false),Some(Presence::Unknown));
        assert_eq!(circle(&chat("",false),false),Some(Presence::Unknown),"presence not shared");
        // A group has no single presence, so no circle.
        assert_eq!(circle(&chat("Online",true),false),None);
    }
}
