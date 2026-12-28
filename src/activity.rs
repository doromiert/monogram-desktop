//! XEP-0108 User Activity received through PEP (XEP-0163).
use tokio_xmpp::{jid::Jid, minidom::Element};

pub const NODE: &str = "http://jabber.org/protocol/activity";
const EVENT: &str = "http://jabber.org/protocol/pubsub#event";
const CLIENT: &str = "jabber:client";
const PUBSUB: &str = "http://jabber.org/protocol/pubsub";
const FORM: &str = "jabber:x:data";

pub const CATEGORIES: &[(&str, &str)] = &[
    ("doing_chores", "Doing chores"),
    ("drinking", "Drinking"),
    ("eating", "Eating"),
    ("exercising", "Exercising"),
    ("grooming", "Grooming"),
    ("having_appointment", "Having an appointment"),
    ("inactive", "Inactive"),
    ("relaxing", "Relaxing"),
    ("talking", "Talking"),
    ("traveling", "Traveling"),
    ("undefined", "Other"),
    ("working", "Working"),
];

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Activity {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Change {
    Published(Activity),
    Cleared,
    Retracted(String),
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Publication {
    pub category: String,
    pub specific: Option<String>,
    pub text: String,
}

fn name(value: &str) -> String {
    value
        .split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn activity(item: &Element) -> Option<Option<String>> {
    let payload = item.get_child("activity", NODE)?;
    let Some(general) = payload
        .children()
        .find(|child| child.ns() == NODE && child.name() != "text")
    else {
        return (payload.children().next().is_none() && payload.text().trim().is_empty())
            .then_some(None);
    };
    let mut label = name(general.name());
    if let Some(specific) = general.children().find(|child| child.ns() == NODE) {
        label.push_str(" · ");
        label.push_str(&name(specific.name()));
    }
    if let Some(text) = payload.get_child("text", NODE) {
        let text = crate::text_safety::visible(&text.text(), 512);
        if !text.is_empty() {
            label.push_str(" — ");
            label.push_str(&text);
        }
    }
    Some(Some(label))
}

fn display_from_publication(publication: &Publication) -> String {
    let mut label = name(&publication.category);
    if let Some(specific) = publication
        .specific
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        label.push_str(" · ");
        label.push_str(&name(specific));
    }
    let text = crate::text_safety::visible(&publication.text, 512);
    if !text.is_empty() {
        label.push_str(" — ");
        label.push_str(&text);
    }
    label
}

fn valid_activity_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn parse_response(response: &Element) -> Result<Option<Activity>, &'static str> {
    let mut bytes = Vec::new();
    response
        .write_to(&mut bytes)
        .map_err(|_| "Invalid activity response")?;
    if bytes.len() > 64 * 1024 || !response.is("pubsub", PUBSUB) {
        return Err("Invalid activity response");
    }
    let items = response
        .get_child("items", PUBSUB)
        .filter(|items| items.attr("node") == Some(NODE))
        .ok_or("Invalid activity response")?;
    if items.children().count() > 1 {
        return Err("Invalid activity response");
    }
    let Some(item) = items.children().next() else {
        return Ok(None);
    };
    if !item.is("item", PUBSUB) {
        return Err("Invalid activity response");
    }
    let id = item.attr("id").unwrap_or_default().to_owned();
    match activity(item) {
        Some(Some(label)) => Ok(Some(Activity { id, label })),
        Some(None) | None => Ok(None),
    }
}

pub async fn fetch(
    client: &crate::iq::Client,
    peer: &str,
) -> Result<Option<Activity>, &'static str> {
    let jid = peer
        .parse::<Jid>()
        .map_err(|_| "Invalid activity address")?;
    if jid.node().is_none() || jid.to_string() != peer {
        return Err("Invalid activity address");
    }
    let request = Element::builder("pubsub", PUBSUB)
        .append(
            Element::builder("items", PUBSUB)
                .attr("node".try_into().unwrap(), NODE)
                .attr("max_items".try_into().unwrap(), "1")
                .build(),
        )
        .build();
    match client.request(peer, crate::iq::Kind::Get, request).await {
        Ok(Some(response)) => parse_response(&response),
        Ok(None) => Ok(None),
        Err(crate::iq::Error::Rejected { condition, .. })
            if matches!(
                condition.as_str(),
                "item-not-found" | "forbidden" | "service-unavailable"
            ) =>
        {
            Ok(None)
        }
        Err(_) => Err("Could not load activity."),
    }
}

pub async fn publish(
    client: &crate::iq::Client,
    owner: &str,
    publication: Option<Publication>,
) -> Result<Option<Activity>, &'static str> {
    let jid = owner
        .parse::<Jid>()
        .map_err(|_| "Invalid activity address")?;
    if jid.node().is_none() || jid.to_string() != owner {
        return Err("Invalid activity address");
    }
    let mut payload = Element::builder("activity", NODE);
    if let Some(publication) = publication.as_ref() {
        if !CATEGORIES
            .iter()
            .any(|(name, _)| *name == publication.category)
            || publication
                .specific
                .as_deref()
                .is_some_and(|specific| !specific.is_empty() && !valid_activity_name(specific))
        {
            return Err("Choose a valid activity.");
        }
        let mut general = Element::builder(&publication.category, NODE);
        if let Some(specific) = publication
            .specific
            .as_deref()
            .filter(|specific| !specific.is_empty())
        {
            general = general.append(Element::builder(specific, NODE).build());
        }
        payload = payload.append(general.build());
        let text = crate::text_safety::visible(&publication.text, 512);
        if !text.is_empty() {
            payload = payload.append(Element::builder("text", NODE).append(text).build());
        }
    }
    let options = Element::builder("x", FORM)
        .attr("type".try_into().unwrap(), "submit")
        .append(
            Element::builder("field", FORM)
                .attr("var".try_into().unwrap(), "FORM_TYPE")
                .attr("type".try_into().unwrap(), "hidden")
                .append(
                    Element::builder("value", FORM)
                        .append("http://jabber.org/protocol/pubsub#publish-options")
                        .build(),
                )
                .build(),
        )
        .append(
            Element::builder("field", FORM)
                .attr("var".try_into().unwrap(), "pubsub#access_model")
                .append(Element::builder("value", FORM).append("presence").build())
                .build(),
        )
        .build();
    let payload = Element::builder("pubsub", PUBSUB)
        .append(
            Element::builder("publish", PUBSUB)
                .attr("node".try_into().unwrap(), NODE)
                .append(
                    Element::builder("item", PUBSUB)
                        .attr("id".try_into().unwrap(), "current")
                        .append(payload.build())
                        .build(),
                )
                .build(),
        )
        .append(
            Element::builder("publish-options", PUBSUB)
                .append(options)
                .build(),
        )
        .build();
    client
        .request(owner, crate::iq::Kind::Set, payload)
        .await
        .map_err(|_| "Could not publish activity.")?;
    Ok(publication.map(|publication| Activity {
        id: "current".into(),
        label: display_from_publication(&publication),
    }))
}

/// Parse a direct PEP activity event from a bare JID. Forwarded or delayed copies are ignored.
pub fn changed(xml: &Element, owner: &str) -> Option<(String, Change)> {
    if !xml.is("message", CLIENT)
        || !matches!(xml.attr("type"), None | Some("headline" | "normal"))
        || xml.attr("to").is_some_and(|to| {
            to.parse::<Jid>()
                .ok()
                .is_none_or(|jid| jid.to_bare().as_str() != owner)
        })
        || xml.children().any(|child| {
            matches!(
                child.ns().as_str(),
                "urn:xmpp:delay" | "jabber:x:delay" | "urn:xmpp:carbons:2" | "urn:xmpp:forward:0"
            )
        })
    {
        return None;
    }
    let peer = xml.attr("from")?;
    let jid = peer.parse::<Jid>().ok()?;
    if jid.node().is_none() || jid.to_bare().as_str() != peer {
        return None;
    }
    let event = xml.get_child("event", EVENT)?;
    let items = event
        .children()
        .find(|child| child.is("items", EVENT) && child.attr("node") == Some(NODE))?;
    let item = items.children().find(|child| child.is("item", EVENT));
    if let Some(item) = item {
        let id = item.attr("id").unwrap_or_default().to_owned();
        return Some((
            peer.to_owned(),
            match activity(item)? {
                Some(label) => Change::Published(Activity { id, label }),
                None => Change::Cleared,
            },
        ));
    }
    let retract = items.children().find(|child| child.is("retract", EVENT))?;
    Some((
        peer.to_owned(),
        Change::Retracted(retract.attr("id")?.to_owned()),
    ))
}

pub fn apply(current: &mut Option<Activity>, change: Change) {
    match change {
        Change::Published(activity) => *current = Some(activity),
        Change::Cleared => *current = None,
        Change::Retracted(id) if current.as_ref().is_some_and(|activity| activity.id == id) => {
            *current = None
        }
        Change::Retracted(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn current_activity_fetch_publication_and_clear_use_pep() {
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
                assert_eq!(to, "cat@example.org");
                if step == 0 {
                    assert_eq!(kind, iq::Kind::Get);
                    let items = payload.get_child("items", PUBSUB).unwrap();
                    assert_eq!(
                        items.attr("node"),
                        Some("http://jabber.org/protocol/activity")
                    );
                    assert_eq!(items.attr("max_items"), Some("1"));
                    let response = "<pubsub xmlns='http://jabber.org/protocol/pubsub'><items node='http://jabber.org/protocol/activity'><item id='current'><activity xmlns='http://jabber.org/protocol/activity'><working><coding/></working></activity></item></items></pubsub>".parse().unwrap();
                    reply.send(Ok(Some(response))).unwrap();
                } else {
                    assert_eq!(kind, iq::Kind::Set);
                    let publish = payload.get_child("publish", PUBSUB).unwrap();
                    assert_eq!(
                        publish.attr("node"),
                        Some("http://jabber.org/protocol/activity")
                    );
                    let activity = publish
                        .get_child("item", PUBSUB)
                        .unwrap()
                        .get_child("activity", NODE)
                        .unwrap();
                    if step == 1 {
                        assert!(
                            activity
                                .get_child("working", NODE)
                                .unwrap()
                                .get_child("coding", NODE)
                                .is_some()
                        );
                    } else {
                        assert_eq!(
                            activity.children().count(),
                            0,
                            "clear publishes empty activity, not a local-only removal"
                        );
                    }
                    let form = payload
                        .get_child("publish-options", PUBSUB)
                        .unwrap()
                        .get_child("x", FORM)
                        .unwrap();
                    let field = form
                        .children()
                        .find(|field| field.attr("var") == Some("pubsub#access_model"))
                        .unwrap();
                    assert_eq!(field.get_child("value", FORM).unwrap().text(), "presence");
                    reply.send(Ok(None)).unwrap();
                }
            }
        });
        let client = iq::Client::new(tx);
        assert_eq!(
            fetch(&client, "cat@example.org")
                .await
                .unwrap()
                .unwrap()
                .label,
            "Working · Coding"
        );
        let activity = publish(
            &client,
            "cat@example.org",
            Some(Publication {
                category: "working".into(),
                specific: Some("coding".into()),
                text: String::new(),
            }),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(activity.label, "Working · Coding");
        assert_eq!(
            publish(&client, "cat@example.org", None).await.unwrap(),
            None
        );
        server.await.unwrap();
    }

    fn message(body: &str) -> Element {
        format!(
            "<message xmlns='{CLIENT}' from='alice@example.org' to='bob@example.org/desktop' type='headline'><event xmlns='{EVENT}'>{body}</event></message>"
        )
        .parse()
        .unwrap()
    }

    #[test]
    fn parses_activity_and_optional_text_and_clears_empty_publication() {
        let event = message(&format!(
            "<items node='{NODE}'><item id='activity-1'><activity xmlns='{NODE}'><working><coding/></working><text xml:lang='en'>Shipping it</text></activity></item></items>"
        ));
        let (_, change) = changed(&event, "bob@example.org").unwrap();
        assert_eq!(
            change,
            Change::Published(Activity {
                id: "activity-1".into(),
                label: "Working · Coding — Shipping it".into(),
            })
        );

        let empty = message(&format!(
            "<items node='{NODE}'><item id='activity-2'><activity xmlns='{NODE}'/></item></items>"
        ));
        let (_, change) = changed(&empty, "bob@example.org").unwrap();
        let mut current = Some(Activity {
            id: "activity-1".into(),
            label: "Working".into(),
        });
        apply(&mut current, change);
        assert_eq!(current, None);

        let invalid = message(&format!(
            "<items node='{NODE}'><item id='activity-3'><activity xmlns='{NODE}'><text>not an empty activity</text></activity></item></items>"
        ));
        assert_eq!(changed(&invalid, "bob@example.org"), None);
    }

    #[test]
    fn retraction_clears_only_the_matching_activity_and_offline_is_not_an_event() {
        let retract = message(&format!("<items node='{NODE}'><retract id='old'/></items>"));
        let (_, change) = changed(&retract, "bob@example.org").unwrap();
        let mut current = Some(Activity {
            id: "current".into(),
            label: "Reading".into(),
        });
        apply(&mut current, change);
        assert_eq!(current.as_ref().unwrap().id, "current");

        let (_, change) = changed(&retract, "bob@example.org").unwrap();
        apply(&mut current, change);
        let matching = message(&format!(
            "<items node='{NODE}'><retract id='current'/></items>"
        ));
        let (_, change) = changed(&matching, "bob@example.org").unwrap();
        apply(&mut current, change);
        assert_eq!(current, None);
    }

    #[test]
    fn ignores_forwarded_events_and_other_nodes() {
        let forwarded = format!(
            "<message xmlns='{CLIENT}' from='alice@example.org'><received xmlns='urn:xmpp:carbons:2'><forwarded xmlns='urn:xmpp:forward:0'><message xmlns='{CLIENT}' from='alice@example.org'><event xmlns='{EVENT}'><items node='{NODE}'><item><activity xmlns='{NODE}'><working/></activity></item></items></event></message></forwarded></received></message>"
        )
        .parse()
        .unwrap();
        assert_eq!(changed(&forwarded, "bob@example.org"), None);
        let other = message(
            "<items xmlns='http://jabber.org/protocol/pubsub#event' node='urn:other'><item/></items>",
        );
        assert_eq!(changed(&other, "bob@example.org"), None);
    }
}
