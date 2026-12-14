//! Self-reported diagnostics from the outer message. Never use these fields for
//! identity, routing, capability negotiation or decisions about trust.
use crate::{crypto, encryption_policy::Mode, ui::Ui};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use tokio_xmpp::minidom::Element;

pub(crate) const NS: &str = "urn:monogram:client:0";
const PROTOCOLS: [&str; 3] = [crypto::legacy::NS, crypto::bundle::NS, crypto::pq::NS];
static DISTRIBUTION: OnceLock<String> = OnceLock::new();

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SenderClient {
    pub platform: String,
    pub version: String,
    pub os: String,
    pub device: Option<u32>,
}

fn valid_os(value: &str) -> bool {
    value.len() <= 80
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" ._+/(),'-".contains(&c))
}

pub(crate) fn prepare() {
    // Read only os-release, once on a worker. A slow mount must not block GTK or sending.
    gtk::gio::spawn_blocking(|| {
        let distribution = crate::sysinfo::distribution(std::path::Path::new("/"));
        if valid_os(&distribution) {
            let _ = DISTRIBUTION.set(distribution);
        }
    });
}

fn device_number(value: &str) -> Option<u32> {
    if value.len() > 10 || value.starts_with('0') || !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    value
        .parse::<u32>()
        .ok()
        .filter(|id| *id > 0 && *id <= i32::MAX as u32)
}

fn local(device: Option<u32>) -> SenderClient {
    let mut version = env!("CARGO_PKG_VERSION").to_owned();
    if let Some(revision) = option_env!("MONOGRAM_GIT_COMMIT")
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        version.push('+');
        version.push_str(&revision[..revision.len().min(12)]);
    }
    SenderClient {
        platform: "desktop".into(),
        version,
        os: DISTRIBUTION
            .get()
            .map_or_else(|| "Linux".into(), Clone::clone),
        device: device.filter(|n| *n > 0 && *n <= i32::MAX as u32),
    }
}

impl Ui {
    pub(crate) fn local_sender(&self, mode: Mode) -> SenderClient {
        let device = match mode {
            Mode::Plain | Mode::Legacy => self.legacy_crypto.borrow().device,
            Mode::Omemo2 => self.crypto.borrow().device,
            Mode::Pq => self.pq_crypto.borrow().device,
        };
        local(Some(device))
    }
}

/// Called after encryption. The wire header is authoritative for the protocol's
/// sending device, even during a queued retry or a change of encryption mode.
pub(crate) fn decorate(mut root: Element, plaintext: Option<&SenderClient>) -> Element {
    if !root.is("message", crypto::payload::CLIENT)
        || !matches!(root.attr("type"), Some("chat" | "groupchat"))
        || root.get_child("client", NS).is_some()
    {
        return root;
    }
    let sender = if let Some((encrypted, ns)) = PROTOCOLS
        .iter()
        .find_map(|ns| root.get_child("encrypted", *ns).map(|child| (child, *ns)))
    {
        if encrypted.get_child("payload", ns).is_none() {
            return root;
        } // Key transport
        let Some(id) = encrypted
            .get_child("header", ns)
            .and_then(|h| h.attr("sid"))
            .and_then(device_number)
        else {
            return root;
        };
        local(Some(id))
    } else {
        if root.get_child("body", crypto::payload::CLIENT).is_none()
            && root.get_child("poll", crate::polls::NS).is_none()
            && root
                .get_child("file-sharing", crate::file_share::NS)
                .is_none()
        {
            return root;
        }
        local(plaintext.and_then(|client| client.device))
    };
    let mut builder = Element::builder("client", NS)
        .attr("platform".try_into().unwrap(), sender.platform)
        .attr("version".try_into().unwrap(), sender.version)
        .attr("os".try_into().unwrap(), sender.os);
    if let Some(id) = sender.device {
        builder = builder.attr("device".try_into().unwrap(), id.to_string());
    }
    root.append_child(builder.build());
    root
}

pub(crate) fn parse(outer: &Element) -> Option<SenderClient> {
    let mut clients = outer.children().filter(|c| c.is("client", NS));
    let client = clients.next()?;
    if clients.next().is_some() || client.nodes().next().is_some() {
        return None;
    }
    let platform = client.attr("platform")?;
    let version = client.attr("version")?;
    let os = client.attr("os")?;
    if !matches!(platform, "mobile" | "desktop")
        || !valid_os(os)
        || version.len() > 32
        || !version.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+_-".contains(&c))
    {
        return None;
    }
    let device = match client.attr("device") {
        Some(id) => Some(device_number(id)?),
        None => None,
    };
    for ns in PROTOCOLS {
        for item in outer.children().filter(|child| child.is("encrypted", ns)) {
            if item.get_child("header", ns)?.attr("sid")? != device?.to_string() {
                return None;
            }
        }
    }
    Some(SenderClient {
        platform: platform.into(),
        version: version.into(),
        os: os.into(),
        device,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::Message, protocol};
    const MOBILE: &str = "<client xmlns='urn:monogram:client:0' platform='mobile' version='0.2.271' os='Android 16' device='2345'/>";
    const OWN: &str = "alice@example.org";
    fn outer(extra: &str) -> Element {
        format!("<message xmlns='jabber:client' from='bob@example.org/phone' to='alice@example.org' type='chat' id='wire-1'>{extra}</message>").parse().unwrap()
    }
    #[test]
    fn archived_mobile_metadata_survives_unavailable_content_and_reload() {
        for ns in PROTOCOLS {
            let xml = outer(&format!(
                "<encrypted xmlns='{ns}'><header sid='2345'/><payload>AA==</payload></encrypted>{MOBILE}"
            ));
            let (_, message, _) =
                protocol::normalize(&xml, OWN, Some(("mam-1", "2026-12-14T20:00:00Z"))).unwrap();
            assert!(message.unavailable);
            let restored = Message::decode(&serde_json::to_string(&message).unwrap()).unwrap();
            let client = restored.sender_client.unwrap();
            assert_eq!(client.platform, "mobile");
            assert_eq!(client.version, "0.2.271");
            assert_eq!(client.os, "Android 16");
            assert_eq!(client.device, Some(2345));
            assert!(!restored.text.contains("Android"));
            assert!(restored.aliases.iter().all(|id| !id.contains("2345")));
        }
        assert!(
            Message::decode(r#"{"text":"old"}"#)
                .unwrap()
                .sender_client
                .is_none()
        );
    }
    #[test]
    fn malformed_diagnostics_cannot_replace_or_reject_content() {
        for bad in [
            String::new(),
            MOBILE.repeat(2),
            MOBILE.replace("2345", "0"),
            MOBILE.replace("2345", "2147483648"),
            MOBILE.replace("Android 16", "&lt;fake&gt;"),
            MOBILE.replace("mobile", "unknown"),
            MOBILE.replace("/>", "><client/></client>"),
        ] {
            let (_, m, _) =
                protocol::normalize(&outer(&format!("<body>hello</body>{bad}")), OWN, None)
                    .unwrap();
            assert!(m.sender_client.is_none());
            assert_eq!(m.text, "hello");
        }
        let wrong = outer(&format!(
            "<encrypted xmlns='urn:xmpp:omemo:2'><header sid='1'/></encrypted>{MOBILE}"
        ));
        assert!(parse(&wrong).is_none());
    }
    #[test]
    fn outer_wire_only_and_no_receipts_presence_or_key_transports() {
        for ns in PROTOCOLS {
            let xml = outer(&format!(
                "<encrypted xmlns='{ns}'><header sid='1234'/><payload>AA==</payload></encrypted>"
            ));
            let original = xml.get_child("encrypted", ns).unwrap().clone();
            let mut root = decorate(xml, None);
            assert_eq!(parse(&root).unwrap().device, Some(1234));
            assert_eq!(root.get_child("encrypted", ns), Some(&original));
            root.set_attr("".into(), "type".try_into().unwrap(), "groupchat");
            assert_eq!(decorate(root.clone(), None), root);
            let transport = outer(&format!(
                "<encrypted xmlns='{ns}'><header sid='1234'/></encrypted>"
            ));
            assert_eq!(decorate(transport.clone(), None), transport);
        }
        let text = decorate(outer("<body>hello</body>"), Some(&local(Some(42))));
        assert_eq!(parse(&text).unwrap().device, Some(42));
        assert_eq!(
            text.get_child("body", "jabber:client").unwrap().text(),
            "hello"
        );
        for body in [
            "<composing xmlns='http://jabber.org/protocol/chatstates'/>",
            "<received xmlns='urn:xmpp:receipts' id='test'/>",
        ] {
            let xml = outer(body);
            assert_eq!(decorate(xml.clone(), None), xml);
        }
    }
}
