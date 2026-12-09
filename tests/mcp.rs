//! The MCP endpoint's JSON-RPC handling, with the tools faked. Shapes are from the specification
//! (modelcontextprotocol.io, revisions 2025-11-25 and 2026-07-28), not from the code.

use serde_json::{Value, json};
use shortchange::mcp;

fn fake(name: &str, arguments: &Value) -> Result<Value, String> {
    match (name, arguments["signature"].as_str()) {
        ("audit_swap", Some("good")) => Ok(json!({"verdict": "in_line"})),
        _ => Err("no swap was found in this transaction".to_string()),
    }
}

fn ask(request: Value) -> Value {
    mcp::handle(&request, &fake).expect("a response")
}

#[test]
fn handshake_of_the_2025_revisions() {
    let out = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "c", "version": "1"}}}));
    assert_eq!(out["jsonrpc"], "2.0");
    assert_eq!(out["id"], 1);
    assert_eq!(out["result"]["protocolVersion"], "2025-06-18");
    assert!(out["result"]["capabilities"]["tools"].is_object());
    assert_eq!(out["result"]["serverInfo"]["name"], "shortchange");
    assert!(out["result"]["serverInfo"]["version"].is_string());

    // A version the server does not know is answered with one it does.
    let out = ask(json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": "1900-01-01"}}));
    assert_eq!(out["id"], "a");
    assert_eq!(out["result"]["protocolVersion"], "2025-11-25");

    assert_eq!(ask(json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}))["result"], json!({}));
}

#[test]
fn discovery_of_the_2026_revision() {
    let out = ask(json!({"jsonrpc": "2.0", "id": "discover-1", "method": "server/discover", "params": {}}));
    let result = &out["result"];
    assert_eq!(result["resultType"], "complete");
    assert!(result["supportedVersions"].as_array().unwrap().contains(&json!("2026-07-28")));
    assert!(result["capabilities"]["tools"].is_object());
    assert_eq!(result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "shortchange");
}

#[test]
fn a_notification_gets_no_response() {
    assert!(mcp::handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), &fake).is_none());
}

#[test]
fn tools_are_listed_with_their_schemas() {
    let out = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}));
    assert_eq!(out["result"]["resultType"], "complete");
    let tools = out["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["audit_swap", "audit_wallet", "swap_cost_ledger"]);
    for tool in tools {
        assert!(tool["description"].as_str().is_some_and(|d| !d.is_empty()));
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
    assert_eq!(tools[0]["inputSchema"]["required"], json!(["signature"]));
    assert_eq!(tools[1]["inputSchema"]["required"], json!(["wallet"]));
    assert_eq!(tools[2]["inputSchema"]["additionalProperties"], false);
}

#[test]
fn a_tool_call_returns_its_json_as_text_and_structured() {
    let out = ask(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "audit_swap", "arguments": {"signature": "good"}}}));
    let result = &out["result"];
    assert_eq!(result["isError"], false);
    assert_eq!(result["content"], json!([{"type": "text", "text": "{\"verdict\":\"in_line\"}"}]));
    assert_eq!(result["structuredContent"], json!({"verdict": "in_line"}));
}

#[test]
fn a_failed_tool_is_a_result_and_an_unknown_one_a_protocol_error() {
    let out = ask(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "audit_swap", "arguments": {"signature": "bad"}}}));
    assert_eq!(out["result"]["isError"], true);
    assert_eq!(out["result"]["content"][0]["text"], "no swap was found in this transaction");
    assert!(out["error"].is_null());

    let out = ask(json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "nope", "arguments": {}}}));
    assert_eq!(out["error"]["code"], -32602);
    assert_eq!(out["error"]["message"], "Unknown tool: nope");
    assert!(out["result"].is_null());

    let out = ask(json!({"jsonrpc": "2.0", "id": 7, "method": "resources/list"}));
    assert_eq!(out["error"]["code"], -32601);
}
