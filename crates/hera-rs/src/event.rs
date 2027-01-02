//! The events of the core, with named fields.

use hera_proto::message::Event;
use serde_json::Value;

/// An event of the core.
///
/// The names of the fields follow the order of the parameters on the wire. A newer core can
/// send an event that this crate does not know, or one with another shape. Such an event is
/// [`PluginEvent::Other`], so no event is lost.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PluginEvent {
    /// A message in a room. Needs a subscription to `MESSAGE`.
    Message {
        /// The id of the room.
        room: String,
        /// The user id of the sender.
        sender: String,
        /// The plain text of the message.
        body: String,
        /// The id of the message event.
        event_id: String,
        /// The sender is an admin of the bot.
        sender_is_admin: bool,
        /// The HTML form of the message, if it has one.
        formatted_html: Option<String>,
        /// The id of the first event of the thread, if the message is in a thread.
        thread_root: Option<String>,
    },
    /// A command that this plugin registered.
    Command {
        /// The keyword of the command, without the prefix.
        keyword: String,
        /// The id of the room.
        room: String,
        /// The user id of the sender.
        sender: String,
        /// The words after the keyword.
        args: Vec<String>,
        /// The id of the message event that holds the command.
        event_id: String,
        /// The sender is an admin of the bot.
        sender_is_admin: bool,
    },
    /// A reaction to an event. Needs a subscription to `REACTION`.
    Reaction {
        /// The id of the room.
        room: String,
        /// The user id of the sender.
        sender: String,
        /// The id of the event that the reaction is for.
        target_event_id: String,
        /// The text of the reaction, which is an emoji as a rule.
        emoji: String,
        /// The sender is an admin of the bot.
        sender_is_admin: bool,
    },
    /// The removal of an event. Needs a subscription to `REDACTION`.
    Redaction {
        /// The id of the room.
        room: String,
        /// The user id of the sender.
        sender: String,
        /// The id of the event that the sender removed.
        redacted_event_id: String,
    },
    /// The bot got its connection to the homeserver. Each plugin gets this event.
    Connect,
    /// The bot lost its connection to the homeserver. Each plugin gets this event.
    Disconnect,
    /// An event that this crate does not know, as the core sent it.
    Other(Event),
}

impl PluginEvent {
    /// The event with named fields, for an event of the wire.
    ///
    /// A named variant needs the name of the event and the right types for its parameters.
    /// The function ignores more parameters at the end: a newer core can add one. Each other event
    /// becomes [`PluginEvent::Other`].
    pub fn from_event(event: Event) -> PluginEvent {
        named(&event).unwrap_or(PluginEvent::Other(event))
    }
}

/// The named variant for `event`, if its name is known and its parameters have the right types.
fn named(event: &Event) -> Option<PluginEvent> {
    let p = event.params.as_slice();
    match event.event.as_str() {
        "MESSAGE" => Some(PluginEvent::Message {
            room: text(p, 0)?,
            sender: text(p, 1)?,
            body: text(p, 2)?,
            event_id: text(p, 3)?,
            sender_is_admin: flag(p, 4)?,
            formatted_html: optional_text(p, 5)?,
            thread_root: optional_text(p, 6)?,
        }),
        "COMMAND" => Some(PluginEvent::Command {
            keyword: text(p, 0)?,
            room: text(p, 1)?,
            sender: text(p, 2)?,
            args: p
                .get(3)?
                .as_array()?
                .iter()
                .map(|arg| arg.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
            event_id: text(p, 4)?,
            sender_is_admin: flag(p, 5)?,
        }),
        "REACTION" => Some(PluginEvent::Reaction {
            room: text(p, 0)?,
            sender: text(p, 1)?,
            target_event_id: text(p, 2)?,
            emoji: text(p, 3)?,
            sender_is_admin: flag(p, 4)?,
        }),
        "REDACTION" => Some(PluginEvent::Redaction {
            room: text(p, 0)?,
            sender: text(p, 1)?,
            redacted_event_id: text(p, 2)?,
        }),
        "CONNECT" => Some(PluginEvent::Connect),
        "DISCONNECT" => Some(PluginEvent::Disconnect),
        _ => None,
    }
}

/// The parameter at position `i`, which must be a text.
fn text(params: &[Value], i: usize) -> Option<String> {
    params.get(i)?.as_str().map(str::to_owned)
}

/// The parameter at position `i`, which must be `true` or `false`.
fn flag(params: &[Value], i: usize) -> Option<bool> {
    params.get(i)?.as_bool()
}

/// The parameter at position `i`, which must be a text or `null`. The outer `None`: it is
/// absent or has another type.
fn optional_text(params: &[Value], i: usize) -> Option<Option<String>> {
    match params.get(i)? {
        Value::String(text) => Some(Some(text.clone())),
        Value::Null => Some(None),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(name: &str, params: Value) -> Event {
        Event {
            event: name.into(),
            params: params.as_array().unwrap().clone(),
        }
    }

    #[test]
    fn a_message_has_its_fields_by_name() {
        let wire = event(
            "MESSAGE",
            json!(["!r:hs", "@u:hs", "hi", "$e", true, "<b>hi</b>", "$root"]),
        );
        assert_eq!(
            PluginEvent::from_event(wire),
            PluginEvent::Message {
                room: "!r:hs".into(),
                sender: "@u:hs".into(),
                body: "hi".into(),
                event_id: "$e".into(),
                sender_is_admin: true,
                formatted_html: Some("<b>hi</b>".into()),
                thread_root: Some("$root".into()),
            }
        );
    }

    #[test]
    fn the_optional_fields_of_a_message_can_be_null() {
        let wire = event(
            "MESSAGE",
            json!(["!r:hs", "@u:hs", "hi", "$e", false, null, null]),
        );
        assert!(matches!(
            PluginEvent::from_event(wire),
            PluginEvent::Message {
                formatted_html: None,
                thread_root: None,
                sender_is_admin: false,
                ..
            }
        ));
    }

    #[test]
    fn a_command_has_its_fields_by_name() {
        let wire = event(
            "COMMAND",
            json!(["ping", "!r:hs", "@u:hs", ["a", "b"], "$e", true]),
        );
        assert_eq!(
            PluginEvent::from_event(wire),
            PluginEvent::Command {
                keyword: "ping".into(),
                room: "!r:hs".into(),
                sender: "@u:hs".into(),
                args: vec!["a".into(), "b".into()],
                event_id: "$e".into(),
                sender_is_admin: true,
            }
        );
    }

    #[test]
    fn a_reaction_and_a_redaction_have_their_fields_by_name() {
        assert_eq!(
            PluginEvent::from_event(event(
                "REACTION",
                json!(["!r:hs", "@u:hs", "$e", "+1", false])
            )),
            PluginEvent::Reaction {
                room: "!r:hs".into(),
                sender: "@u:hs".into(),
                target_event_id: "$e".into(),
                emoji: "+1".into(),
                sender_is_admin: false,
            }
        );
        assert_eq!(
            PluginEvent::from_event(event("REDACTION", json!(["!r:hs", "@u:hs", "$e"]))),
            PluginEvent::Redaction {
                room: "!r:hs".into(),
                sender: "@u:hs".into(),
                redacted_event_id: "$e".into(),
            }
        );
    }

    #[test]
    fn connect_and_disconnect_have_no_fields() {
        assert_eq!(
            PluginEvent::from_event(event("CONNECT", json!([]))),
            PluginEvent::Connect
        );
        assert_eq!(
            PluginEvent::from_event(event("DISCONNECT", json!([]))),
            PluginEvent::Disconnect
        );
    }

    #[test]
    fn more_parameters_at_the_end_are_ignored() {
        let cases = [
            event(
                "MESSAGE",
                json!(["!r:hs", "@u:hs", "hi", "$e", true, null, null, "new"]),
            ),
            event(
                "COMMAND",
                json!(["ping", "!r:hs", "@u:hs", [], "$e", true, "new"]),
            ),
            event(
                "REACTION",
                json!(["!r:hs", "@u:hs", "$e", "+1", false, "new"]),
            ),
            event("REDACTION", json!(["!r:hs", "@u:hs", "$e", "new"])),
            event("CONNECT", json!(["new"])),
        ];
        for wire in cases {
            assert!(
                !matches!(PluginEvent::from_event(wire.clone()), PluginEvent::Other(_)),
                "{wire:?}"
            );
        }
    }

    #[test]
    fn an_event_of_another_shape_stays_as_it_is() {
        let cases = [
            event("MESSAGE", json!(["!r:hs", "@u:hs", "hi", "$e"])),
            event(
                "MESSAGE",
                json!(["!r:hs", "@u:hs", "hi", "$e", "yes", null, null]),
            ),
            event(
                "MESSAGE",
                json!(["!r:hs", "@u:hs", "hi", "$e", true, 3, null]),
            ),
            event("MESSAGE", json!(["!r:hs", "@u:hs", "hi", "$e", true, null])),
            event(
                "COMMAND",
                json!(["ping", "!r:hs", "@u:hs", ["a", 2], "$e", true]),
            ),
            event(
                "COMMAND",
                json!(["ping", "!r:hs", "@u:hs", "a", "$e", true]),
            ),
            event("REACTION", json!(["!r:hs", "@u:hs", "$e", "+1"])),
            event("REDACTION", json!(["!r:hs", 1, "$e"])),
            event("TYPING", json!(["!r:hs"])),
        ];
        for wire in cases {
            assert_eq!(
                PluginEvent::from_event(wire.clone()),
                PluginEvent::Other(wire)
            );
        }
    }
}
