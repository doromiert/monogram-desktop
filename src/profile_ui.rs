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
    banner: gtk::Overlay,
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
        if let Some(old)=card.banner.last_child().filter(|old|old.is::<adw::Avatar>()||old.is::<crate::profile_avatar::ProfileAvatar>()) {card.banner.remove_overlay(&old);}
        add_avatar(self,&card.banner,&chat,card.room.is_some());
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
        let color = bx(false, 0);
        color.add_css_class("profile-card-banner");
        color.set_margin_bottom(32);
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
        content.append(&address);
        let status = wrap(&self.profile_status_text(&chat,room.is_some()), "caption");
        if room.is_none() && !chat.group { self.refresh_last_activity(peer); }
        status.set_xalign(0.);
        content.append(&status);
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
            title:title.clone(),status:status.clone(),banner:banner.clone(),
        }));
        self.active_profile.replace(Some(popup.clone()));
        popup.popup();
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
                    feedback.set_visible(card.fields.is_empty());
                    feedback.set_label(if card.fields.is_empty() {
                        "No public profile details."
                    } else {
                        ""
                    });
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
