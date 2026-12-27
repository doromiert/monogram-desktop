//! Movim-compatible personal banners: XEP-0084 metadata on Movim's PEP node.
//! URLs are downloaded through the attachment SSRF guard; bytes are hash checked,
//! then decoded by the existing sandbox, never by GTK's image-file loaders.
use tokio_xmpp::minidom::Element;

pub const NODE: &str = "urn:xmpp:movim-banner:0";
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
const PUBSUB: &str = "http://jabber.org/protocol/pubsub";
const META: &str = "urn:xmpp:avatar:metadata";
const EVENT: &str = "http://jabber.org/protocol/pubsub#event";
const OWNER: &str = "http://jabber.org/protocol/pubsub#owner";
const FORM: &str = "jabber:x:data";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub id: String,
    pub url: String,
    pub bytes: usize,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

fn single<'a>(
    parent: &'a Element,
    name: &str,
    ns: &str,
) -> Result<Option<&'a Element>, &'static str> {
    let mut children = parent.children().filter(|child| child.is(name, ns));
    let first = children.next();
    if children.next().is_some() {
        return Err("Invalid banner metadata.");
    }
    Ok(first)
}

pub fn parse(root: &Element) -> Result<Option<Metadata>, &'static str> {
    let mut encoded = Vec::new();
    root.write_to(&mut encoded)
        .map_err(|_| "Invalid banner metadata.")?;
    if encoded.len() > 65536 {
        return Err("Invalid banner metadata.");
    }
    if !root.is("pubsub", PUBSUB) {
        return Err("Invalid banner metadata.");
    }
    let items = single(root, "items", PUBSUB)?
        .filter(|items| items.attr("node") == Some(NODE))
        .ok_or("Invalid banner metadata.")?;
    let Some(item) = single(items, "item", PUBSUB)? else {
        return Ok(None);
    };
    let meta = single(item, "metadata", META)?.ok_or("Invalid banner metadata.")?;
    if meta.children().next().is_none() {
        return Ok(None);
    }
    let info = single(meta, "info", META)?.ok_or("Invalid banner metadata.")?;
    let id = info
        .attr("id")
        .filter(|id| id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Invalid banner metadata.")?;
    let url = info
        .attr("url")
        .filter(|url| url.len() <= 8192)
        .ok_or("Invalid banner URL.")?;
    let parsed = crate::link_previews::safe_url(url).map_err(|_| "Invalid banner URL.")?;
    if parsed
        .host_str()
        .and_then(|host| {
            host.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .ok()
        })
        .is_some_and(|ip| !crate::link_previews::public_address(ip))
    {
        return Err("Invalid banner URL.");
    }
    let bytes = info
        .attr("bytes")
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| (1..=MAX_BYTES).contains(n))
        .ok_or("Banner image is too large.")?;
    let mime = info
        .attr("type")
        .filter(|mime| matches!(*mime, "image/png" | "image/jpeg" | "image/webp"))
        .ok_or("Unsupported banner image.")?;
    let dimension = |name| {
        info.attr(name)
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| (1..=16384).contains(n))
            .ok_or("Invalid banner dimensions.")
    };
    let (width, height) = (dimension("width")?, dimension("height")?);
    if u64::from(width) * u64::from(height) > 40_000_000 {
        return Err("Banner image is too large.");
    }
    Ok(Some(Metadata {
        id: id.to_ascii_lowercase(),
        url: url.into(),
        bytes,
        mime: mime.into(),
        width,
        height,
    }))
}

pub fn request() -> Element {
    Element::builder("pubsub", PUBSUB)
        .append(
            Element::builder("items", PUBSUB)
                .attr("node".try_into().unwrap(), NODE)
                .attr("max_items".try_into().unwrap(), "1")
                .build(),
        )
        .build()
}

pub fn publication(meta: Option<&Metadata>) -> Element {
    let mut payload = Element::builder("metadata", META);
    if let Some(meta) = meta {
        payload = payload.append(
            Element::builder("info", META)
                .attr("id".try_into().unwrap(), &meta.id)
                .attr("url".try_into().unwrap(), &meta.url)
                .attr("bytes".try_into().unwrap(), meta.bytes.to_string())
                .attr("type".try_into().unwrap(), &meta.mime)
                .attr("width".try_into().unwrap(), meta.width.to_string())
                .attr("height".try_into().unwrap(), meta.height.to_string())
                .build(),
        );
    }
    let mut form = Element::builder("x", "jabber:x:data")
        .attr("type".try_into().unwrap(), "submit")
        .build();
    for (name, value) in [
        (
            "FORM_TYPE",
            "http://jabber.org/protocol/pubsub#publish-options",
        ),
        ("pubsub#access_model", "presence"),
        ("pubsub#persist_items", "true"),
        ("pubsub#max_items", "1"),
        ("pubsub#deliver_payloads", "true"),
        ("pubsub#send_last_published_item", "on_sub_and_presence"),
    ] {
        let mut field =
            Element::builder("field", "jabber:x:data").attr("var".try_into().unwrap(), name);
        if name == "FORM_TYPE" {
            field = field.attr("type".try_into().unwrap(), "hidden");
        }
        form.append_child(
            field
                .append(
                    Element::builder("value", "jabber:x:data")
                        .append(value)
                        .build(),
                )
                .build(),
        );
    }
    Element::builder("pubsub", PUBSUB)
        .append(
            Element::builder("publish", PUBSUB)
                .attr("node".try_into().unwrap(), NODE)
                .append(
                    Element::builder("item", PUBSUB)
                        .attr("id".try_into().unwrap(), META)
                        .append(payload.build())
                        .build(),
                )
                .build(),
        )
        .append(
            Element::builder("publish-options", PUBSUB)
                .append(form)
                .build(),
        )
        .build()
}

fn configuration(root: &Element) -> Result<Element, &'static str> {
    if !root.is("pubsub", OWNER) {
        return Err("Invalid banner configuration.");
    }
    let configure = single(root, "configure", OWNER)?
        .filter(|config| config.attr("node") == Some(NODE))
        .ok_or("Invalid banner configuration.")?;
    let form = single(configure, "x", FORM)?
        .filter(|form| form.attr("type") == Some("form"))
        .ok_or("Invalid banner configuration.")?;
    Ok(form.clone())
}

fn presence_form(current: Option<&Element>) -> Result<Element, &'static str> {
    let mut fields = std::collections::BTreeMap::new();
    if let Some(current) = current {
        for field in current
            .children()
            .filter(|field| field.is("field", FORM) && field.attr("type") != Some("fixed"))
        {
            let name = field
                .attr("var")
                .filter(|name| !name.is_empty() && name.len() <= 256)
                .ok_or("Invalid banner configuration.")?;
            if fields.insert(name.to_string(), field.clone()).is_some() {
                return Err("Invalid banner configuration.");
            }
        }
    }
    for (name, value) in [
        ("FORM_TYPE", "http://jabber.org/protocol/pubsub#node_config"),
        ("pubsub#access_model", "presence"),
        ("pubsub#persist_items", "true"),
        ("pubsub#max_items", "1"),
        ("pubsub#deliver_payloads", "true"),
        ("pubsub#send_last_published_item", "on_sub_and_presence"),
    ] {
        let mut field = Element::builder("field", FORM).attr("var".try_into().unwrap(), name);
        if name == "FORM_TYPE" {
            field = field.attr("type".try_into().unwrap(), "hidden");
        }
        fields.insert(
            name.to_string(),
            field
                .append(Element::builder("value", FORM).append(value).build())
                .build(),
        );
    }
    Ok(Element::builder("x", FORM)
        .attr("type".try_into().unwrap(), "submit")
        .append_all(fields.into_values())
        .build())
}

async fn get_configuration(
    client: &crate::iq::Client,
    owner: &str,
) -> Result<Element, crate::iq::Error> {
    let request = Element::builder("pubsub", OWNER)
        .append(
            Element::builder("configure", OWNER)
                .attr("node".try_into().unwrap(), NODE)
                .build(),
        )
        .build();
    let response = client
        .request(owner, crate::iq::Kind::Get, request)
        .await?
        .ok_or(crate::iq::Error::Invalid)?;
    configuration(&response).map_err(|_| crate::iq::Error::Invalid)
}

/// Existing Movim nodes may be public. Migrate the owner's configuration, read
/// it back, and retain an atomic presence precondition on the later publication.
pub async fn ensure_presence(client: &crate::iq::Client, owner: &str) -> Result<(), &'static str> {
    let failure = "Could not configure presence-only banner access.";
    let current = match get_configuration(client, owner).await {
        Ok(form) => form,
        Err(crate::iq::Error::Rejected { condition, .. }) if condition == "item-not-found" => {
            let create = Element::builder("pubsub", PUBSUB)
                .append(
                    Element::builder("create", PUBSUB)
                        .attr("node".try_into().unwrap(), NODE)
                        .build(),
                )
                .append(
                    Element::builder("configure", PUBSUB)
                        .append(presence_form(None)?)
                        .build(),
                )
                .build();
            match client.request(owner, crate::iq::Kind::Set, create).await {
                Ok(_) => {}
                Err(crate::iq::Error::Rejected { condition, .. }) if condition == "conflict" => {}
                Err(_) => return Err(failure),
            }
            get_configuration(client, owner)
                .await
                .map_err(|_| failure)?
        }
        Err(_) => return Err(failure),
    };
    let set = Element::builder("pubsub", OWNER)
        .append(
            Element::builder("configure", OWNER)
                .attr("node".try_into().unwrap(), NODE)
                .append(presence_form(Some(&current))?)
                .build(),
        )
        .build();
    client
        .request(owner, crate::iq::Kind::Set, set)
        .await
        .map_err(|_| failure)?;
    let verified = get_configuration(client, owner)
        .await
        .map_err(|_| failure)?;
    let mut access = verified.children().filter(|field| {
        field.is("field", FORM) && field.attr("var") == Some("pubsub#access_model")
    });
    let field = access.next().ok_or(failure)?;
    if access.next().is_some()
        || single(field, "value", FORM)?.is_none_or(|value| value.text() != "presence")
    {
        return Err(failure);
    }
    Ok(())
}

pub fn changed(root: &Element) -> bool {
    root.is("message", "jabber:client")
        && root.attr("type") != Some("error")
        && root
            .children()
            .filter(|child| child.is("event", EVENT))
            .any(|event| {
                event.children().any(|child| {
                    child.ns() == EVENT
                        && matches!(child.name(), "items" | "purge" | "delete")
                        && child.attr("node") == Some(NODE)
                })
            })
}

pub fn verify(meta: &Metadata, bytes: &[u8]) -> Result<(), &'static str> {
    let hash: String = openssl::sha::sha1(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if bytes.len() != meta.bytes || hash != meta.id {
        return Err("Banner integrity check failed.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn response(info: &str) -> Element {
        format!("<pubsub xmlns='{PUBSUB}'><items node='{NODE}'><item id='{META}'><metadata xmlns='{META}'>{info}</metadata></item></items></pubsub>").parse().unwrap()
    }
    #[test]
    fn movim_metadata_is_read_and_empty_metadata_clears() {
        let meta = parse(&response("<info id='0123456789012345678901234567890123456789' type='image/jpeg' bytes='100' width='1280' height='320' url='https://example.org/banner.jpg'/>")).unwrap().unwrap();
        assert_eq!((meta.width, meta.height, meta.bytes), (1280, 320, 100));
        assert_eq!(meta.url, "https://example.org/banner.jpg");
        assert_eq!(parse(&response("")), Ok(None));
        assert!(parse(&response("<info id='bad'/>")).is_err());
    }
    #[test]
    fn private_and_non_https_urls_and_oversized_images_are_rejected() {
        for url in [
            "http://example.org/a",
            "https://127.0.0.1/a",
            "https://192.168.1.1/a",
            "file:///etc/passwd",
        ] {
            let root = response(&format!(
                "<info id='0123456789012345678901234567890123456789' type='image/png' bytes='10' width='10' height='10' url='{url}'/>"
            ));
            assert!(parse(&root).is_err(), "{url}");
        }
        assert!(parse(&response("<info id='0123456789012345678901234567890123456789' type='image/png' bytes='99999999' width='1280' height='320' url='https://example.org/a'/>")).is_err());
    }
    #[test]
    fn changed_bytes_are_rejected_even_when_the_length_matches() {
        let meta = Metadata {
            id: "a9993e364706816aba3e25717850c26c9cd0d89d".into(),
            url: "https://example.org/a".into(),
            bytes: 3,
            mime: "image/png".into(),
            width: 1,
            height: 1,
        };
        assert_eq!(verify(&meta, b"abc"), Ok(()));
        assert!(verify(&meta, b"abd").is_err());
        assert!(verify(&meta, b"abcd").is_err());
    }
    #[test]
    fn publication_uses_movim_item_and_presence_privacy_and_clear_is_empty() {
        let root = publication(None);
        let publish = root.get_child("publish", PUBSUB).unwrap();
        assert_eq!(publish.attr("node"), Some("urn:xmpp:movim-banner:0"));
        let item = publish.get_child("item", PUBSUB).unwrap();
        assert_eq!(item.attr("id"), Some("urn:xmpp:avatar:metadata"));
        assert_eq!(
            item.get_child("metadata", META).unwrap().children().count(),
            0
        );
        let form = root
            .get_child("publish-options", PUBSUB)
            .unwrap()
            .get_child("x", "jabber:x:data")
            .unwrap();
        let access = form
            .children()
            .find(|field| field.attr("var") == Some("pubsub#access_model"))
            .unwrap();
        assert_eq!(
            access.get_child("value", "jabber:x:data").unwrap().text(),
            "presence"
        );
    }
    #[tokio::test]
    async fn existing_public_movim_node_is_reconfigured_and_verified() {
        use crate::{iq, protocol::Command};
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            for step in 0..3 {
                let Command::Iq {
                    to,
                    kind,
                    payload,
                    reply,
                } = rx.recv().await.unwrap()
                else {
                    panic!("expected IQ");
                };
                assert_eq!(to, "owner@example.org");
                let configure = payload.get_child("configure", OWNER).unwrap();
                assert_eq!(configure.attr("node"), Some("urn:xmpp:movim-banner:0"));
                if step == 1 {
                    assert_eq!(kind, iq::Kind::Set);
                    let form = configure.get_child("x", FORM).unwrap();
                    let value = |name| {
                        form.children()
                            .find(|field| field.attr("var") == Some(name))
                            .unwrap()
                            .get_child("value", FORM)
                            .unwrap()
                            .text()
                    };
                    assert_eq!(value("pubsub#access_model"), "presence");
                    assert_eq!(value("pubsub#title"), "Keep my title");
                    reply.send(Ok(None)).unwrap();
                } else {
                    assert_eq!(kind, iq::Kind::Get);
                    let access = if step == 0 { "open" } else { "presence" };
                    let root = format!("<pubsub xmlns='{OWNER}'><configure node='{NODE}'><x xmlns='{FORM}' type='form'><field var='pubsub#access_model'><value>{access}</value></field><field var='pubsub#title'><value>Keep my title</value></field></x></configure></pubsub>").parse().unwrap();
                    reply.send(Ok(Some(root))).unwrap();
                }
            }
        });
        ensure_presence(&iq::Client::new(tx), "owner@example.org")
            .await
            .unwrap();
        server.await.unwrap();
    }
    #[tokio::test]
    async fn server_cannot_acknowledge_privacy_but_keep_the_node_public() {
        use crate::{iq, protocol::Command};
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            for step in 0..3 {
                let Command::Iq { reply, .. } = rx.recv().await.unwrap() else {
                    panic!("expected IQ");
                };
                let response = if step == 1 {
                    None
                } else {
                    Some(format!("<pubsub xmlns='{OWNER}'><configure node='{NODE}'><x xmlns='{FORM}' type='form'><field var='pubsub#access_model'><value>open</value></field></x></configure></pubsub>").parse().unwrap())
                };
                reply.send(Ok(response)).unwrap();
            }
        });
        assert_eq!(
            ensure_presence(&iq::Client::new(tx), "owner@example.org").await,
            Err("Could not configure presence-only banner access.")
        );
        server.await.unwrap();
    }
}
