//! Profile banner presentation. Only decoded immutable textures reach GTK.
use crate::{banner, iq, ui::Ui};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Banners {
    cache: HashMap<String, (Instant, Option<gdk::Texture>)>,
    requests: HashMap<String, gio::Cancellable>,
    publishing: bool,
}
impl Banners {
    pub(crate) fn clear(&mut self) {
        for cancel in self.requests.values() {
            cancel.cancel();
        }
        self.requests.clear();
        self.cache.clear();
        self.publishing = false;
    }
    pub(crate) fn image(&self, peer: &str) -> Option<gdk::Texture> {
        self.cache.get(peer).and_then(|(_, image)| image.clone())
    }
    pub(crate) fn invalidate(&mut self, peer: &str) {
        if let Some((at, _)) = self.cache.get_mut(peer) {
            *at = Instant::now() - Duration::from_secs(121);
        }
    }
    fn set(&mut self, peer: &str, texture: Option<gdk::Texture>) {
        if self.cache.len() >= 32
            && !self.cache.contains_key(peer)
            && let Some(oldest) = self
                .cache
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(key, _)| key.clone())
        {
            self.cache.remove(&oldest);
        }
        self.cache.insert(peer.into(), (Instant::now(), texture));
    }
}

fn decode(bytes: Vec<u8>, cancel: &gio::Cancellable) -> Result<gdk::Texture, &'static str> {
    let mut decoder =
        crate::image_loader::Decoder::open_bytes(&glib::Bytes::from_owned(bytes), cancel)?;
    if !matches!(
        decoder.mime.as_str(),
        "image/png"
            | "image/jpeg"
            | "image/webp"
            | "image/gif"
            | "image/avif"
            | "image/heif"
            | "image/heic"
    ) || u64::from(decoder.width) * u64::from(decoder.height) > 40_000_000
    {
        return Err("Choose a supported image up to 40 megapixels.");
    }
    crop(&decoder.frame(1280)?.texture)
}

/// Center crop decoded pixels to Movim's 4:1 banner aspect, at most 1280×320.
/// Downloading a texture yields fixed-format pixels; no image parser runs here.
fn crop(texture: &gdk::Texture) -> Result<gdk::Texture, &'static str> {
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let out_width = width.min(height.saturating_mul(4)).min(1280);
    let out_height = (out_width / 4).max(1);
    if out_width == 0 || out_height > height {
        return Err("Invalid banner dimensions.");
    }
    let stride = width * 4;
    let mut pixels = vec![0; stride * height];
    texture.download(&mut pixels, stride);
    let (x, y) = ((width - out_width) / 2, (height - out_height) / 2);
    let mut cropped = Vec::with_capacity(out_width * out_height * 4);
    for row in y..y + out_height {
        cropped
            .extend_from_slice(&pixels[row * stride + x * 4..row * stride + (x + out_width) * 4]);
    }
    // GDK's download format is Cairo ARGB32, native-endian, premultiplied sRGB.
    let format = if cfg!(target_endian = "little") {
        gdk::MemoryFormat::B8g8r8a8Premultiplied
    } else {
        gdk::MemoryFormat::A8r8g8b8Premultiplied
    };
    Ok(gdk::MemoryTexture::new(
        out_width as i32,
        out_height as i32,
        format,
        &glib::Bytes::from_owned(cropped),
        out_width * 4,
    )
    .upcast())
}

fn runtime() -> Result<tokio::runtime::Runtime, &'static str> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Banner service unavailable.")
}

fn prepare(file: gio::File) -> Result<gdk::Texture, &'static str> {
    let stream = file
        .read(gio::Cancellable::NONE)
        .map_err(|_| "Could not open that image.")?;
    let mut bytes = Vec::new();
    loop {
        let chunk = stream
            .read_bytes(65536, gio::Cancellable::NONE)
            .map_err(|_| "Could not read that image.")?;
        if chunk.is_empty() {
            break;
        }
        if bytes.len() + chunk.len() > 32 * 1024 * 1024 {
            return Err("Choose an image smaller than 32 MiB.");
        }
        bytes.extend_from_slice(&chunk);
    }
    decode(bytes, &gio::Cancellable::new())
}

impl Ui {
    pub(crate) fn refresh_profile_banner(self: &Rc<Self>, peer: &str, force: bool) {
        if peer.contains('/')
            || !self.online.get()
            || self
                .blocking_snapshot
                .borrow()
                .jids
                .as_ref()
                .is_some_and(|jids| jids.iter().any(|jid| jid == peer))
        {
            return;
        }
        let owner = self.state.borrow().account.clone();
        let Some(client) = self
            .session
            .borrow()
            .as_ref()
            .map(|session| iq::Client::new(session.tx.clone()))
        else {
            return;
        };
        let cancel = gio::Cancellable::new();
        {
            let mut banners = self.profile_banners.borrow_mut();
            if peer == owner && banners.publishing {
                return;
            }
            if !force
                && (banners.requests.contains_key(peer)
                    || banners
                        .cache
                        .get(peer)
                        .is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(120)))
            {
                return;
            }
            // Only the open profile needs artwork. Cancel work for a closed/replaced card.
            for old in banners.requests.values() {
                old.cancel();
            }
            banners.requests.clear();
            banners.requests.insert(peer.into(), cancel.clone());
        }
        let peer = peer.to_string();
        let generation = self.generation.get();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let address = peer.clone();
            let cancelled = cancel.clone();
            let result =
                gio::spawn_blocking(move || -> Result<Option<gdk::Texture>, &'static str> {
                    let bytes = runtime()?.block_on(async {
                        if cancelled.is_cancelled() {
                            return Err("Banner request cancelled.");
                        }
                        let reply = client
                            .request(&address, iq::Kind::Get, banner::request())
                            .await;
                        let meta = match reply {
                            Ok(Some(root)) => banner::parse(&root)?,
                            Ok(None) => None,
                            Err(iq::Error::Rejected { condition, .. })
                                if matches!(
                                    condition.as_str(),
                                    "item-not-found"
                                        | "feature-not-implemented"
                                        | "service-unavailable"
                                        | "forbidden"
                                ) =>
                            {
                                None
                            }
                            Err(_) => return Err("Could not load profile banner."),
                        };
                        let Some(meta) = meta else {
                            return Ok(None);
                        };
                        if cancelled.is_cancelled() {
                            return Err("Banner request cancelled.");
                        }
                        let bytes = tokio::time::timeout(
                            Duration::from_secs(45),
                            crate::downloads::profile_image(&meta.url, meta.bytes),
                        )
                        .await
                        .map_err(|_| "Banner download timed out.")??;
                        banner::verify(&meta, &bytes)?;
                        Ok(Some(bytes))
                    })?;
                    bytes.map(|bytes| decode(bytes, &cancelled)).transpose()
                })
                .await;
            let Some(ui) = weak.upgrade().filter(|ui| {
                ui.generation.get() == generation
                    && ui.state.borrow().account == owner
                    && !cancel.is_cancelled()
            }) else {
                return;
            };
            ui.profile_banners.borrow_mut().requests.remove(&peer);
            if let Ok(Ok(texture)) = result {
                ui.profile_banners.borrow_mut().set(&peer, texture.clone());
                ui.set_profile_banner(&peer, texture.as_ref());
            }
        });
    }

    pub(crate) fn edit_profile_banner(self: &Rc<Self>) {
        let window = self.window.clone();
        let weak = Rc::downgrade(self);
        let owner = self.state.borrow().account.clone();
        let generation = self.generation.get();
        glib::spawn_future_local(async move {
            let chooser = gtk::FileDialog::builder()
                .title("Choose Profile Banner")
                .modal(true)
                .build();
            let filter = gtk::FileFilter::new();
            filter.add_mime_type("image/*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            chooser.set_filters(Some(&filters));
            let Ok(file) = chooser.open_future(Some(&window)).await else {
                return;
            };
            let result = gio::spawn_blocking(move || prepare(file)).await;
            let Some(ui) = weak.upgrade().filter(|ui| {
                ui.generation.get() == generation && ui.state.borrow().account == owner
            }) else {
                return;
            };
            let texture = match result {
                Ok(Ok(texture)) => texture,
                Ok(Err(error)) => {
                    ui.notice(error);
                    return;
                }
                Err(_) => {
                    ui.notice("Banner preparation was interrupted.");
                    return;
                }
            };
            let picture = gtk::Picture::for_paintable(&texture);
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.set_can_shrink(true);
            picture.set_size_request(-1, 100);
            let dialog = adw::AlertDialog::builder().heading("Publish Profile Banner?")
                .body("Shared with contacts who can see your presence. Anyone with the image URL can download it. Wide images work best; the banner is cropped to fit.")
                .extra_child(&picture).build();
            dialog.add_responses(&[("cancel", "Cancel"), ("publish", "Publish")]);
            dialog.set_response_appearance("publish", adw::ResponseAppearance::Suggested);
            dialog.set_close_response("cancel");
            let weak = Rc::downgrade(&ui);
            dialog.connect_response(Some("publish"), move |_, _| {
                if let Some(ui) = weak.upgrade().filter(|ui| {
                    ui.generation.get() == generation && ui.state.borrow().account == owner
                }) {
                    ui.publish_profile_banner(Some(texture.clone()));
                }
            });
            dialog.present(Some(&ui.window));
        });
    }

    pub(crate) fn publish_profile_banner(self: &Rc<Self>, texture: Option<gdk::Texture>) {
        if !self.online.get() {
            self.notice("Reconnect before changing your banner.");
            return;
        }
        let Some(client) = self
            .session
            .borrow()
            .as_ref()
            .map(|session| iq::Client::new(session.tx.clone()))
        else {
            return;
        };
        let owner = self.state.borrow().account.clone();
        {
            let mut banners = self.profile_banners.borrow_mut();
            if banners.publishing {
                self.notice("A banner update is already in progress.");
                return;
            }
            banners.publishing = true;
            if let Some(cancel) = banners.requests.remove(&owner) {
                cancel.cancel();
            }
        }
        let generation = self.generation.get();
        let weak = Rc::downgrade(self);
        self.notice("Updating profile banner…");
        glib::spawn_future_local(async move {
            let account = owner.clone();
            let image = texture.clone();
            let result = gio::spawn_blocking(move || runtime()?.block_on(async {
                banner::ensure_presence(&client, &account).await?;
                let metadata = if let Some(image) = image {
                    let bytes = image.save_to_png_bytes().as_ref().to_vec();
                    if bytes.len() > banner::MAX_BYTES { return Err("Choose a smaller or simpler banner image."); }
                    let id = openssl::sha::sha1(&bytes).iter().map(|b| format!("{b:02x}")).collect();
                    let size = bytes.len();
                    let url = crate::uploads::profile_image(&client, &account, bytes).await?;
                    Some(banner::Metadata { id, url, bytes: size, mime: "image/png".into(), width: image.width() as u32, height: image.height() as u32 })
                } else { None };
                client.request(&account, iq::Kind::Set, banner::publication(metadata.as_ref())).await
                    .map_err(|_| "Could not publish banner. The server may not support presence-only banner access.")?;
                Ok::<_, &'static str>(())
            })).await;
            let Some(ui) = weak.upgrade().filter(|ui| {
                ui.generation.get() == generation && ui.state.borrow().account == owner
            }) else {
                return;
            };
            ui.profile_banners.borrow_mut().publishing = false;
            match result {
                Ok(Ok(())) => {
                    let mut banners = ui.profile_banners.borrow_mut();
                    if let Some(cancel) = banners.requests.remove(&owner) {
                        cancel.cancel();
                    }
                    banners.set(&owner, texture.clone());
                    drop(banners);
                    ui.set_profile_banner(&owner, texture.as_ref());
                    ui.notice("Profile banner updated.");
                }
                Ok(Err(error)) => ui.notice(error),
                Err(_) => ui.notice("Banner update was interrupted."),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    #[ignore = "requires a private GTK display"]
    fn banner_crop_keeps_the_center_pixels_and_cache_is_account_scoped() {
        let mut pixels = Vec::new();
        for row in 0..8 {
            for _ in 0..8 {
                pixels.extend_from_slice(&[row * 20, row * 20, row * 20, 255]);
            }
        }
        let input: gdk::Texture = gdk::MemoryTexture::new(
            8,
            8,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(pixels),
            32,
        )
        .upcast();
        let output = crop(&input).unwrap();
        assert_eq!((output.width(), output.height()), (8, 2));
        let mut actual = vec![0; 64];
        output.download(&mut actual, 32);
        assert_eq!(&actual[..4], &[60, 60, 60, 255]);
        assert_eq!(&actual[32..36], &[80, 80, 80, 255]);
        let mut banners = Banners::default();
        banners.set("friend@example.org", Some(output));
        assert!(banners.image("friend@example.org").is_some());
        let cancel = gio::Cancellable::new();
        banners
            .requests
            .insert("friend@example.org".into(), cancel.clone());
        banners.clear();
        assert!(cancel.is_cancelled());
        assert!(banners.image("friend@example.org").is_none());
    }
}
