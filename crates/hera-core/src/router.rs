use crate::action::Action;
use crate::input::{Input, MatrixInput};
use crate::state::{CommandReg, Connection, RouterState};
use hera_proto::message::{Event, Request, Response};
use serde_json::Value;

/// Pure decision function. Mutates `state`; performs NO I/O.
pub fn decide(state: &mut RouterState, input: Input) -> Vec<Action> {
    match input {
        Input::PluginConnected(id) => {
            state.connections.insert(id, Connection::default());
            vec![]
        }
        Input::PluginDisconnected(id) => {
            state.connections.remove(&id);
            vec![]
        }
        Input::PluginRequest(id, req) => decide_request(state, id, req),
        Input::Matrix(m) => decide_matrix(state, m),
    }
}

fn reply(id: u64, r: Response) -> Action {
    match hera_proto::message::encode_response(&r) {
        Ok(bytes) => Action::ToPlugin(id, bytes),
        Err(_) => Action::CloseConnection(id),
    }
}

fn decide_request(state: &mut RouterState, id: u64, req: Request) -> Vec<Action> {
    let authed = state
        .connections
        .get(&id)
        .map(|c| c.authed)
        .unwrap_or(false);
    if !authed {
        if req.action != "hello" {
            return vec![Action::CloseConnection(id)];
        }
        return decide_hello(state, id, req);
    }
    decide_authed_request(state, id, req)
}

fn decide_hello(state: &mut RouterState, id: u64, req: Request) -> Vec<Action> {
    let token = req.params.first().and_then(|v| v.as_str()).unwrap_or("");
    let plugin_id = req.params.get(1).and_then(|v| v.as_str()).unwrap_or("");
    if state.plugin_token.is_empty() || token != state.plugin_token || plugin_id.is_empty() {
        return vec![Action::CloseConnection(id)];
    }
    if let Some(conn) = state.connections.get_mut(&id) {
        conn.authed = true;
        conn.plugin_id = Some(plugin_id.to_owned());
    }
    vec![reply(id, Response::ok("hello"))]
}

fn decide_authed_request(state: &mut RouterState, id: u64, req: Request) -> Vec<Action> {
    match req.action.as_str() {
        "subscribe" => {
            // invariant: connection exists; decide_request gates on `authed` before reaching here
            if let Some(c) = state.connections.get_mut(&id) {
                for v in &req.params {
                    if let Some(s) = v.as_str() {
                        c.subscriptions.insert(s.to_owned());
                    }
                }
            }
            vec![reply(id, Response::ok("subscribe"))]
        }
        "unsubscribe" => {
            // invariant: connection exists; decide_request gates on `authed` before reaching here
            if let Some(c) = state.connections.get_mut(&id) {
                for v in &req.params {
                    if let Some(s) = v.as_str() {
                        c.subscriptions.remove(s);
                    }
                }
            }
            vec![reply(id, Response::ok("unsubscribe"))]
        }
        "command" => decide_command_reg(state, id, req),
        other => vec![reply(id, Response::fail(other, "unknown request"))],
    }
}

fn decide_command_reg(state: &mut RouterState, id: u64, req: Request) -> Vec<Action> {
    let keyword = match req.params.first().and_then(|v| v.as_str()) {
        Some(k) if !k.is_empty() => k.to_owned(),
        _ => return vec![reply(id, Response::fail("command", "missing keyword"))],
    };
    let opts = req.params.get(1);
    let admin_only = opts
        .and_then(|o| o.get("admin_only"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let rooms = opts
        .and_then(|o| o.get("rooms"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect::<std::collections::BTreeSet<_>>()
        });
    if let Some(c) = state.connections.get_mut(&id) {
        c.commands.insert(keyword, CommandReg { admin_only, rooms });
    }
    vec![reply(id, Response::ok("command"))]
}

fn event_to(id: u64, ev: &Event) -> Action {
    match hera_proto::message::encode_event(ev) {
        Ok(bytes) => Action::ToPlugin(id, bytes),
        Err(_) => Action::CloseConnection(id),
    }
}

fn is_admin(state: &RouterState, sender: &str) -> bool {
    state.admins.contains(sender)
}

fn subscribers<'a>(state: &'a RouterState, ev: &'a str) -> impl Iterator<Item = u64> + 'a {
    state
        .connections
        .iter()
        .filter(move |(_, c)| c.authed && c.subscriptions.contains(ev))
        .map(|(id, _)| *id)
}

fn broadcast(state: &RouterState, ev: &str) -> Vec<Action> {
    let event = Event {
        event: ev.into(),
        params: vec![],
    };
    state
        .connections
        .iter()
        .filter(|(_, c)| c.authed)
        .map(|(id, _)| event_to(*id, &event))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn dispatch_command(
    state: &RouterState,
    room: &str,
    sender: &str,
    admin: bool,
    keyword: &str,
    args: &[Value],
    event_id: &str,
) -> Vec<Action> {
    let mut out = Vec::new();
    let mut denied_emitted = false;
    for (id, conn) in &state.connections {
        let Some(reg) = conn.commands.get(keyword) else {
            continue;
        };
        if let Some(rooms) = &reg.rooms {
            if !rooms.contains(room) {
                continue;
            }
        }
        if reg.admin_only && !admin {
            if !denied_emitted {
                out.push(Action::Matrix(crate::action::MatrixAction::Message {
                    room: room.to_owned(),
                    body: "permission denied".into(),
                }));
                denied_emitted = true;
            }
            continue;
        }
        let ev = Event {
            event: "COMMAND".into(),
            params: vec![
                keyword.into(),
                room.into(),
                sender.into(),
                Value::from(args.to_vec()),
                event_id.into(),
                admin.into(),
            ],
        };
        out.push(event_to(*id, &ev));
    }
    out
}

fn decide_matrix(state: &mut RouterState, m: MatrixInput) -> Vec<Action> {
    match m {
        MatrixInput::Message {
            room,
            sender,
            body,
            event_id,
            formatted_html,
            thread_root,
        } => {
            let admin = is_admin(state, &sender);
            let mut out = Vec::new();
            let mut params = vec![
                Value::from(room.clone()),
                Value::from(sender.clone()),
                Value::from(body.clone()),
                Value::from(event_id.clone()),
                Value::from(admin),
            ];
            params.push(formatted_html.map(Value::from).unwrap_or(Value::Null));
            params.push(thread_root.map(Value::from).unwrap_or(Value::Null));
            let msg_ev = Event {
                event: "MESSAGE".into(),
                params,
            };
            for id in subscribers(state, "MESSAGE").collect::<Vec<_>>() {
                out.push(event_to(id, &msg_ev));
            }
            if let Some(rest) = body.strip_prefix(&state.command_prefix) {
                let mut it = rest.split_whitespace();
                if let Some(keyword) = it.next() {
                    let args: Vec<Value> = it.map(|a| Value::from(a.to_owned())).collect();
                    out.extend(dispatch_command(
                        state, &room, &sender, admin, keyword, &args, &event_id,
                    ));
                }
            }
            out
        }
        MatrixInput::Reaction {
            room,
            sender,
            target_event_id,
            emoji,
        } => {
            let admin = is_admin(state, &sender);
            let ev = Event {
                event: "REACTION".into(),
                params: vec![
                    room.into(),
                    sender.into(),
                    target_event_id.into(),
                    emoji.into(),
                    admin.into(),
                ],
            };
            subscribers(state, "REACTION")
                .collect::<Vec<_>>()
                .iter()
                .map(|id| event_to(*id, &ev))
                .collect()
        }
        MatrixInput::Redaction {
            room,
            sender,
            redacted_event_id,
        } => {
            let ev = Event {
                event: "REDACTION".into(),
                params: vec![room.into(), sender.into(), redacted_event_id.into()],
            };
            subscribers(state, "REDACTION")
                .collect::<Vec<_>>()
                .iter()
                .map(|id| event_to(*id, &ev))
                .collect()
        }
        MatrixInput::Connected => broadcast(state, "CONNECT"),
        MatrixInput::Disconnected => broadcast(state, "DISCONNECT"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Action;
    use crate::input::{Input, MatrixInput};
    use crate::state::RouterState;
    use hera_proto::message::Request;
    use serde_json::json;

    fn req(action: &str, params: Vec<serde_json::Value>) -> Request {
        Request {
            action: action.into(),
            params,
        }
    }
    fn state_with_token(t: &str) -> RouterState {
        RouterState {
            plugin_token: t.into(),
            command_prefix: "!".into(),
            ..Default::default()
        }
    }

    #[test]
    fn connect_registers_an_unauthed_connection() {
        let mut s = state_with_token("secret");
        let actions = decide(&mut s, Input::PluginConnected(1));
        assert!(actions.is_empty());
        assert!(s.connections.contains_key(&1));
        assert!(!s.connections[&1].authed);
    }

    #[test]
    fn first_frame_must_be_hello() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        let a = decide(&mut s, Input::PluginRequest(1, req("rooms", vec![])));
        assert!(matches!(a.as_slice(), [Action::CloseConnection(1)]));
    }

    #[test]
    fn hello_with_good_token_authenticates() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        let a = decide(
            &mut s,
            Input::PluginRequest(
                1,
                req("hello", vec![json!("secret"), json!("ping"), json!("0.1")]),
            ),
        );
        assert!(s.connections[&1].authed);
        assert_eq!(s.connections[&1].plugin_id.as_deref(), Some("ping"));
        assert_eq!(a.len(), 1);
        assert!(matches!(a[0], Action::ToPlugin(1, _)));
    }

    #[test]
    fn hello_with_bad_token_closes() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        let a = decide(
            &mut s,
            Input::PluginRequest(
                1,
                req("hello", vec![json!("WRONG"), json!("ping"), json!("0.1")]),
            ),
        );
        assert!(matches!(a.as_slice(), [Action::CloseConnection(1)]));
        assert!(!s.connections[&1].authed);
    }

    #[test]
    fn disconnect_cleans_up() {
        let mut s = state_with_token("secret");
        decide(&mut s, Input::PluginConnected(1));
        decide(&mut s, Input::PluginDisconnected(1));
        assert!(!s.connections.contains_key(&1));
    }

    fn authed(s: &mut RouterState, id: u64) {
        decide(s, Input::PluginConnected(id));
        decide(
            s,
            Input::PluginRequest(
                id,
                Request {
                    action: "hello".into(),
                    params: vec![json!("secret"), json!("ping"), json!("0.1")],
                },
            ),
        );
    }

    #[test]
    fn subscribe_records_event_types() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let sub_a = decide(
            &mut s,
            Input::PluginRequest(
                1,
                req("subscribe", vec![json!("MESSAGE"), json!("COMMAND")]),
            ),
        );
        assert_eq!(sub_a.len(), 1);
        assert!(matches!(sub_a[0], Action::ToPlugin(1, _)));
        let subs = &s.connections[&1].subscriptions;
        assert!(subs.contains("MESSAGE") && subs.contains("COMMAND"));
        let unsub_a = decide(
            &mut s,
            Input::PluginRequest(1, req("unsubscribe", vec![json!("MESSAGE")])),
        );
        assert_eq!(unsub_a.len(), 1);
        assert!(matches!(unsub_a[0], Action::ToPlugin(1, _)));
        assert!(!s.connections[&1].subscriptions.contains("MESSAGE"));
    }

    #[test]
    fn command_with_no_keyword_returns_fail() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        let a = decide(&mut s, Input::PluginRequest(1, req("command", vec![])));
        assert_eq!(a.len(), 1);
        assert!(matches!(a[0], Action::ToPlugin(1, _)));
        assert!(s.connections[&1].commands.is_empty());
    }

    #[test]
    fn command_registers_keyword_with_admin_flag() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(
            &mut s,
            Input::PluginRequest(
                1,
                req(
                    "command",
                    vec![json!("deploy"), json!({"admin_only": true})],
                ),
            ),
        );
        let reg = &s.connections[&1].commands["deploy"];
        assert!(reg.admin_only);
    }

    fn subscribe(s: &mut RouterState, id: u64, ev: &str) {
        decide(
            s,
            Input::PluginRequest(id, req("subscribe", vec![json!(ev)])),
        );
    }
    fn msg(room: &str, sender: &str, body: &str) -> Input {
        Input::Matrix(MatrixInput::Message {
            room: room.into(),
            sender: sender.into(),
            body: body.into(),
            event_id: "$e".into(),
            formatted_html: None,
            thread_root: None,
        })
    }

    #[test]
    fn message_fans_out_to_message_subscribers() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        subscribe(&mut s, 1, "MESSAGE");
        let actions = decide(&mut s, msg("!r:hs", "@u:hs", "hello"));
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], Action::ToPlugin(1, _)));
    }

    #[test]
    fn prefixed_message_dispatches_command_to_registrant() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(
            &mut s,
            Input::PluginRequest(1, req("command", vec![json!("ping")])),
        );
        let actions = decide(&mut s, msg("!r:hs", "@u:hs", "!ping now"));
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], Action::ToPlugin(1, _)));
    }

    #[test]
    fn admin_only_command_denied_for_nonadmin() {
        let mut s = state_with_token("secret");
        authed(&mut s, 1);
        decide(
            &mut s,
            Input::PluginRequest(
                1,
                req(
                    "command",
                    vec![json!("deploy"), json!({"admin_only": true})],
                ),
            ),
        );
        let actions = decide(&mut s, msg("!r:hs", "@stranger:hs", "!deploy"));
        assert!(matches!(
            actions.as_slice(),
            [Action::Matrix(crate::action::MatrixAction::Message { .. })]
        ));
    }

    #[test]
    fn admin_only_command_allowed_for_admin() {
        let mut s = state_with_token("secret");
        s.admins.insert("@boss:hs".into());
        authed(&mut s, 1);
        decide(
            &mut s,
            Input::PluginRequest(
                1,
                req(
                    "command",
                    vec![json!("deploy"), json!({"admin_only": true})],
                ),
            ),
        );
        let actions = decide(&mut s, msg("!r:hs", "@boss:hs", "!deploy prod"));
        assert!(matches!(actions.as_slice(), [Action::ToPlugin(1, _)]));
    }
}
