//! JSON-RPC messages of MCP.

use serde_json::{Value, json};

use crate::{Backend, Content, ToolResult, base64};

/// Protocol versions this server can speak, newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn result(id: &Value, value: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": value})
}

fn content_json(c: &Content) -> Value {
    match c {
        Content::Text(t) => json!({"type": "text", "text": t}),
        Content::Image(png) => {
            json!({"type": "image", "data": base64::encode(png), "mimeType": "image/png"})
        }
    }
}

fn tool_result_json(r: &ToolResult) -> Value {
    json!({
        "content": r.content.iter().map(content_json).collect::<Vec<_>>(),
        "isError": r.is_error,
    })
}

/// Handles one line from a client and returns the line to answer with, if any (notifications
/// get none). Anything that is not valid JSON-RPC gets an error and never panics.
pub fn handle_message(backend: &dyn Backend, line: &str) -> Option<String> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(error(&Value::Null, -32700, &format!("not JSON: {e}")).to_string());
        }
    };
    // A batch is not used by MCP clients any more; refuse it clearly.
    if msg.is_array() {
        return Some(error(&Value::Null, -32600, "batches are not supported").to_string());
    }
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // A response to something we never asked, or garbage: ignore responses, refuse the rest.
        if msg.get("result").is_some() || msg.get("error").is_some() {
            return None;
        }
        return Some(error(&Value::Null, -32600, "no method").to_string());
    };
    let id = msg.get("id").cloned();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    // Notifications have no id and get no answer.
    let id = id?;
    let answer = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| VERSIONS.contains(v))
                .unwrap_or(VERSIONS[0]);
            result(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": backend.server_name(), "version": env!("CARGO_PKG_VERSION")},
                    "instructions": backend.instructions(),
                }),
            )
        }
        "ping" => result(&id, json!({})),
        "tools/list" => {
            let tools: Vec<Value> = backend
                .tools()
                .into_iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "inputSchema": t.input_schema,
                        "annotations": {
                            "readOnlyHint": t.read_only,
                            "destructiveHint": t.destructive,
                        },
                    })
                })
                .collect();
            result(&id, json!({"tools": tools}))
        }
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(&id, -32602, "tools/call needs a name").to_string());
            };
            let args = params
                .get("arguments")
                .cloned()
                .filter(|a| !a.is_null())
                .unwrap_or_else(|| json!({}));
            if !args.is_object() {
                return Some(error(&id, -32602, "arguments must be an object").to_string());
            }
            result(&id, tool_result_json(&backend.call(name, args)))
        }
        "resources/list" => result(&id, json!({"resources": []})),
        "resources/templates/list" => result(&id, json!({"resourceTemplates": []})),
        "prompts/list" => result(&id, json!({"prompts": []})),
        other => error(&id, -32601, &format!("unknown method {other}")),
    };
    Some(answer.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ToolSpec;

    /// A backend with two tools, for tests.
    pub struct Fake;

    impl Backend for Fake {
        fn tools(&self) -> Vec<ToolSpec> {
            vec![ToolSpec {
                name: "echo".into(),
                description: "Says back what it is given".into(),
                input_schema: json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}),
                read_only: true,
                destructive: false,
            }]
        }

        fn call(&self, name: &str, args: Value) -> ToolResult {
            match name {
                "echo" => ToolResult::text(args["text"].as_str().unwrap_or("").to_string()),
                "picture" => ToolResult {
                    content: vec![
                        Content::Text("here".into()),
                        Content::Image(vec![1, 2, 3, 4]),
                    ],
                    is_error: false,
                },
                _ => ToolResult::error(format!("no tool {name}")),
            }
        }

        fn instructions(&self) -> String {
            "test".into()
        }

        fn server_name(&self) -> String {
            "fake".into()
        }
    }

    fn ask(line: &str) -> Value {
        serde_json::from_str(&handle_message(&Fake, line).expect("an answer")).expect("json")
    }

    #[test]
    fn the_handshake_negotiates_the_version_and_lists_tools() {
        let r = ask(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
        );
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(r["result"]["serverInfo"]["name"], "fake");
        let r = ask(
            r#"{"jsonrpc":"2.0","id":"a","method":"initialize","params":{"protocolVersion":"1999"}}"#,
        );
        assert_eq!(
            r["result"]["protocolVersion"], VERSIONS[0],
            "an unknown version gets ours"
        );
        assert!(
            handle_message(
                &Fake,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
            )
            .is_none()
        );
        let r = ask(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
        assert_eq!(r["result"]["tools"][0]["name"], "echo");
        assert_eq!(r["result"]["tools"][0]["annotations"]["readOnlyHint"], true);
        assert_eq!(
            ask(r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#)["result"],
            json!({})
        );
        assert_eq!(
            ask(r#"{"jsonrpc":"2.0","id":4,"method":"prompts/list"}"#)["result"]["prompts"],
            json!([])
        );
    }

    #[test]
    fn tools_are_called_and_pictures_come_back_as_base64() {
        let r = ask(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"echo","arguments":{"text":"hi"}}}"#,
        );
        assert_eq!(r["result"]["content"][0]["text"], "hi");
        assert_eq!(r["result"]["isError"], false);
        let r =
            ask(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"picture"}}"#);
        assert_eq!(r["result"]["content"][1]["type"], "image");
        assert_eq!(r["result"]["content"][1]["data"], "AQIDBA==");
        assert_eq!(r["result"]["content"][1]["mimeType"], "image/png");
        let r = ask(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nope"}}"#);
        assert_eq!(r["result"]["isError"], true);
    }

    #[test]
    fn bad_input_gets_errors_not_panics() {
        for (line, code) in [
            ("not json", -32700),
            ("[1,2]", -32600),
            (r#"{"jsonrpc":"2.0","id":1}"#, -32600),
            (r#"{"jsonrpc":"2.0","id":1,"method":"frobnicate"}"#, -32601),
            (
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"echo","arguments":[1]}}"#,
                -32602,
            ),
        ] {
            assert_eq!(ask(line)["error"]["code"], code, "{line}");
        }
        // A response to nothing is ignored.
        assert!(handle_message(&Fake, r#"{"jsonrpc":"2.0","id":9,"result":{}}"#).is_none());
        // Hostile bytes never panic.
        for junk in [
            "",
            "{",
            "\u{0}",
            "{\"method\":5}",
            "{\"method\":\"tools/call\",\"id\":null}",
        ] {
            let _ = handle_message(&Fake, junk);
        }
    }
}
