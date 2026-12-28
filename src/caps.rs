//! XEP-0115 capabilities for the features advertised in disco#info.
use base64::Engine;
use tokio_xmpp::minidom::Element;

pub const NODE: &str = "https://monogram.app/client";
const DISCO: &str = "http://jabber.org/protocol/disco#info";

pub fn advertised_features(legacy: bool, crypto: bool, pq: bool) -> Vec<String> {
    let mut features = vec![
        crate::stories::SOCIAL,
        crate::stories::NODE,
        crate::stories::NOTIFY,
        crate::packs::emoji_markup::NS,
        crate::legacy_inline::NS,
        "urn:xmpp:receipts",
        crate::read_markers::NS,
        "urn:xmpp:reply:0",
        "urn:xmpp:sid:0",
        "http://jabber.org/protocol/chatstates",
        crate::message_actions::CORRECT,
        crate::message_actions::REACTIONS,
        crate::message_actions::RETRACT,
        crate::polls::NS,
        crate::forwarding::NS,
        crate::file_share::NS,
        crate::file_share::VOICE,
        crate::rooms::invitations::DIRECT,
        crate::link_metadata::FEATURE,
        "http://jabber.org/protocol/activity+notify",
        "urn:xmpp:movim-banner:0+notify",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    if legacy {
        features.extend([
            "eu.siacs.conversations.axolotl.devicelist+notify".into(),
            crate::crypto::legacy::NS.into(),
        ]);
    }
    if crypto {
        features.extend([
            "urn:xmpp:omemo:2:devices+notify".into(),
            "urn:xmpp:omemo:2".into(),
        ]);
    }
    if pq {
        for suffix in [
            "",
            ":devices+notify",
            ":bundles+notify",
            ":pqxdh",
            ":spqr",
            ":bundle-v4",
            ":kex-auth",
        ] {
            features.push(format!("{}{suffix}", crate::crypto::pq::NS));
        }
    }
    features.sort();
    features.dedup();
    features
}

pub fn capability(features: &[String]) -> (&'static str, String) {
    let canonical = features
        .iter()
        .map(|feature| format!("{feature}<"))
        .collect::<String>();
    let digest = openssl::sha::sha1(canonical.as_bytes());
    (
        NODE,
        base64::engine::general_purpose::STANDARD.encode(digest),
    )
}

pub fn presence(features: &[String]) -> Element {
    let (node, version) = capability(features);
    Element::builder("presence", "jabber:client")
        .append(
            Element::builder("c", "http://jabber.org/protocol/caps")
                .attr("hash".try_into().expect("static attribute"), "sha-1")
                .attr("node".try_into().expect("static attribute"), node)
                .attr("ver".try_into().expect("static attribute"), version)
                .build(),
        )
        .build()
}

pub fn disco(features: &[String]) -> Element {
    let mut query = Element::builder("query", DISCO).build();
    for feature in features {
        query.append_child(
            Element::builder("feature", DISCO)
                .attr(
                    "var".try_into().expect("static attribute"),
                    feature.as_str(),
                )
                .build(),
        );
    }
    query
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_pep_notifications_are_advertised() {
        let features = advertised_features(false, false, false);
        for node in [
            "http://jabber.org/protocol/activity+notify",
            "urn:xmpp:movim-banner:0+notify",
        ] {
            assert!(features.iter().any(|feature| feature == node), "{node}");
        }
    }

    #[test]
    fn presence_capability_hash_matches_the_story_notify_feature_in_disco() {
        let features = advertised_features(false, false, false);
        assert!(
            features
                .iter()
                .any(|feature| feature == crate::stories::NOTIFY)
        );
        assert!(features.windows(2).all(|pair| pair[0] < pair[1]));
        let (node, version) = capability(&features);
        assert_eq!(node, NODE);
        let presence = presence(&features);
        let cap = presence
            .get_child("c", "http://jabber.org/protocol/caps")
            .unwrap();
        assert_eq!(cap.attr("hash"), Some("sha-1"));
        assert_eq!(cap.attr("node"), Some(NODE));
        assert_eq!(cap.attr("ver"), Some(version.as_str()));
        let query = disco(&features);
        let advertised = query
            .children()
            .filter_map(|element| element.attr("var"))
            .collect::<Vec<_>>();
        assert_eq!(
            advertised,
            features.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }

    #[test]
    fn changing_readiness_changes_the_caps_version_and_features_are_sorted() {
        let base = advertised_features(false, false, false);
        let crypto = advertised_features(true, true, true);
        assert_ne!(capability(&base).1, capability(&crypto).1);
        assert!(base.contains(&crate::stories::NOTIFY.to_owned()));
        assert!(crypto.contains(&crate::stories::NOTIFY.to_owned()));
    }
}
