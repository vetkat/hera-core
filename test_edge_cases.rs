use hera_core::input::{Input, MatrixInput};
use hera_core::router::{decide, state_with_token};
use hera_core::state::RouterState;
use serde_json::json;

fn req(action: &str, params: Vec<serde_json::Value>) -> hera_proto::message::Request {
    hera_proto::message::Request {
        action: action.into(),
        params,
    }
}

fn authed(s: &mut RouterState, id: u64) {
    decide(s, Input::PluginConnected(id));
    decide(
        s,
        Input::PluginRequest(
            id,
            req("hello", vec![json!("secret"), json!("ping"), json!("0.1")]),
        ),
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

fn main() {
    // Test case 1: Empty command prefix
    println!("=== Testing empty command prefix ===");
    let mut s = state_with_token("secret");
    s.command_prefix = "".into(); // Empty prefix
    authed(&mut s, 1);
    decide(&mut s, Input::PluginRequest(1, req("command", vec![json!("test")])));

    // This should dispatch the command even though prefix is empty
    let actions = decide(&mut s, msg("!r:hs", "@u:hs", "test"));
    println!("Actions for empty prefix: {:?}", actions.len());

    // Test case 2: Prefix-only body
    println!("=== Testing prefix-only body ===");
    let mut s2 = state_with_token("secret");
    s2.command_prefix = "!".into(); // Normal prefix
    authed(&mut s2, 1);
    decide(&mut s2, Input::PluginRequest(1, req("command", vec![json!("test")])));

    // Message body equals prefix only
    let actions2 = decide(&mut s2, msg("!r:hs", "@u:hs", "!"));
    println!("Actions for prefix-only body: {:?}", actions2.len());

    // Test case 3: Prefix equals message body exactly
    println!("=== Testing exact prefix match ===");
    let mut s3 = state_with_token("secret");
    s3.command_prefix = "!".into();
    authed(&mut s3, 1);
    decide(&mut s3, Input::PluginRequest(1, req("command", vec![json!("ping")])));

    // Message body exactly equals prefix
    let actions3 = decide(&mut s3, msg("!r:hs", "@u:hs", "!"));
    println!("Actions for exact prefix match: {:?}", actions3.len());
}