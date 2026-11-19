//! `syncix mcp`: Syncix as an MCP server on stdin/stdout, for AI agents (Claude Code,
//! Cursor and the like).
//!
//! Every tool runs the matching CLI command and hands back what it printed, so the checks,
//! the confirmations from Studio and the messages are the ones a person sees. Uploading to
//! Roblox is left out on purpose: an agent may see what an import would upload, never upload.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use super::agent::strip_colours;

const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

struct Tool {
    name: &'static str,
    description: &'static str,
    /// (argument, type, required, description)
    arguments: &'static [(&'static str, &'static str, bool, &'static str)],
}

const TOOLS: &[Tool] = &[
    Tool { name: "status", description: "Whether the Syncix core runs and Studio is connected, with counters.", arguments: &[] },
    Tool { name: "tree", description: "Instances of the place as JSON (id, name, class, parent, path). Give a target to get only its subtree; the whole place can be large.", arguments: &[("target", "string", false, "Path like Workspace.Map, or an id")] },
    Tool { name: "children", description: "The direct children of an instance.", arguments: &[("target", "string", true, "Path or id")] },
    Tool { name: "find", description: "Instances whose name or class contains a word.", arguments: &[("query", "string", true, "Word to look for")] },
    Tool { name: "props", description: "Every synced property, attribute and tag of one instance.", arguments: &[("target", "string", true, "Path or id")] },
    Tool { name: "describe", description: "The properties a class has, with their exact Roblox types and enum values. Use it before setting a property you are unsure of.", arguments: &[("class", "string", true, "Class name, e.g. Part or TextLabel"), ("property", "string", false, "Only this property")] },
    Tool { name: "selection", description: "What the user has selected in Studio right now.", arguments: &[] },
    Tool { name: "new", description: "Create an instance.", arguments: &[("class", "string", true, "Class name"), ("name", "string", false, "Name; the class by default"), ("parent", "string", false, "Parent path or id; Workspace by default")] },
    Tool { name: "set", description: "Set a property. Values are text: 4,1,2 for a Vector3, 1,0,1,0 for a UDim2, Really red or #ff0000 for colours, Neon for an enum, a path for a reference.", arguments: &[("target", "string", true, "Path or id"), ("property", "string", true, "Property name"), ("value", "string", true, "The value as text")] },
    Tool { name: "rename", description: "Rename an instance.", arguments: &[("target", "string", true, "Path or id"), ("name", "string", true, "New name")] },
    Tool { name: "move", description: "Move an instance under another parent.", arguments: &[("target", "string", true, "Path or id"), ("parent", "string", true, "New parent path or id")] },
    Tool { name: "delete", description: "Delete an instance and everything under it. Its files go to the trash and syncix restore brings them back.", arguments: &[("target", "string", true, "Path or id")] },
    Tool { name: "apply", description: "Many edits in one call. Every step is checked first, then they run in order and stop at the first failure. Steps: {op:new,class,name,parent,properties:{}}, {op:set,target,property,value}, {op:rename,target,name}, {op:mv,target,parent}, {op:rm,target}, {op:attr,target,name,value}, {op:tags,target,tags:[]}.", arguments: &[("ops", "array", true, "The steps"), ("dry_run", "boolean", false, "Only list the steps")] },
    Tool { name: "run_luau", description: "Run Luau in Studio's edit session and get what it printed and returned. Changes it makes are one undo step and sync to disk like any edit. Good for questions the tree cannot answer (bounds, counts, raycasts) and for bulk edits.", arguments: &[("code", "string", true, "Luau code; may return values"), ("timeout", "integer", false, "Seconds to wait, default 30")] },
    Tool { name: "playtest", description: "Run the game for some seconds and get everything it printed, errors and warnings included. Mode run is the server alone; play adds a player.", arguments: &[("seconds", "integer", false, "1-600, default 10"), ("mode", "string", false, "run (default) or play")] },
    Tool { name: "output", description: "The latest lines of Studio's Output window.", arguments: &[("limit", "integer", false, "Lines, default 50"), ("errors_only", "boolean", false, "Only errors and warnings")] },
    Tool { name: "import", description: "Bring a file into the place: a model or place (.rbxm/.rbxmx/.rbxl/.rbxlx), a script, data (.json/.toml/.csv), text, or a Syncix folder. For images, sounds, videos and 3D models it only says what would be uploaded; the user uploads.", arguments: &[("path", "string", true, "File or folder on this computer"), ("parent", "string", false, "Parent path; Workspace by default")] },
    Tool { name: "plugin_call", description: "Call another Studio plugin through the Syncix plugin bridge.", arguments: &[("plugin", "string", true, "Plugin id from syncix plugin list"), ("input", "object", false, "JSON input for the plugin")] },
];

fn schema(tool: &Tool) -> Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for (name, kind, needed, description) in tool.arguments {
        let mut property = json!({ "type": kind, "description": description });
        if *kind == "array" {
            property["items"] = json!({ "type": "object" });
        }
        properties.insert(name.to_string(), property);
        if *needed {
            required.push(*name);
        }
    }
    json!({ "type": "object", "properties": properties, "required": required })
}

/// The CLI arguments a tool call stands for, and text to hand the command on stdin.
fn command_for(tool: &str, args: &Value) -> Result<(Vec<String>, Option<String>), String> {
    let text = |key: &str| -> Result<String, String> {
        match &args[key] {
            Value::String(s) if !s.is_empty() => Ok(s.clone()),
            Value::Null => Err(format!("{} is required", key)),
            other => Ok(other.to_string()),
        }
    };
    let optional = |key: &str| args[key].as_str().filter(|s| !s.is_empty()).map(String::from);
    let number = |key: &str| args[key].as_u64().map(|n| n.to_string());
    let mut command: Vec<String> = match tool {
        "status" => vec!["status".into(), "--json".into()],
        "tree" => [vec!["tree".to_string()], optional("target").into_iter().collect(), vec!["--json".into()]].concat(),
        "children" => vec!["ls".into(), text("target")?, "--json".into()],
        "find" => vec!["find".into(), text("query")?, "--json".into()],
        "props" => vec!["props".into(), text("target")?, "--json".into()],
        "describe" => [vec!["describe".to_string(), text("class")?], optional("property").into_iter().collect(), vec!["--json".into()]].concat(),
        "selection" => vec!["selection".into(), "--json".into()],
        "new" => {
            let class = text("class")?;
            let name = optional("name").unwrap_or_else(|| class.clone());
            vec!["new".into(), class, name, optional("parent").unwrap_or_else(|| "Workspace".into())]
        }
        "set" => vec!["set".into(), text("target")?, text("property")?, text("value")?],
        "rename" => vec!["rename".into(), text("target")?, text("name")?],
        "move" => vec!["mv".into(), text("target")?, text("parent")?],
        "delete" => vec!["rm".into(), text("target")?, "--yes".into()],
        "apply" => {
            let plan = json!({ "ops": args["ops"].clone() });
            let mut command = vec!["apply".to_string(), "-".to_string(), "--json".to_string()];
            if args["dry_run"].as_bool() == Some(true) {
                command.push("--dry-run".into());
            }
            return Ok((command, Some(plan.to_string())));
        }
        "run_luau" => {
            let mut command = vec!["run".to_string(), "-".to_string(), "--json".to_string()];
            if let Some(timeout) = number("timeout") {
                command.extend(["--timeout".to_string(), timeout]);
            }
            return Ok((command, Some(text("code")?)));
        }
        "playtest" => {
            let mut command = vec!["play".to_string(), "--json".to_string()];
            if let Some(seconds) = number("seconds") {
                command.extend(["--for".to_string(), seconds]);
            }
            if let Some(mode) = optional("mode") {
                command.extend(["--mode".to_string(), mode]);
            }
            command
        }
        "output" => {
            let mut command = vec!["output".to_string(), "--json".to_string()];
            if let Some(limit) = number("limit") {
                command.extend(["--limit".to_string(), limit]);
            }
            if args["errors_only"].as_bool() == Some(true) {
                command.push("--errors".into());
            }
            command
        }
        "import" => {
            let path = text("path")?;
            [vec!["import".to_string(), path], optional("parent").into_iter().collect()].concat()
        }
        "plugin_call" => {
            let input = if args["input"].is_null() { "{}".to_string() } else { args["input"].to_string() };
            vec!["plugin".into(), "call".into(), text("plugin")?, input]
        }
        other => return Err(format!("unknown tool {}", other)),
    };
    command.retain(|a| !a.is_empty());
    Ok((command, None))
}

fn call_tool(tool: &str, args: &Value) -> Value {
    let (command, stdin) = match command_for(tool, args) {
        Ok(found) => found,
        Err(e) => return json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
    };
    let outcome = (|| -> Result<std::process::Output, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = std::process::Command::new(exe)
            .args(&command)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut input = child.stdin.take().ok_or("no stdin")?;
        if let Some(text) = stdin {
            input.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        }
        drop(input);
        child.wait_with_output().map_err(|e| e.to_string())
    })();
    match outcome {
        Ok(output) => {
            let text = strip_colours(&format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)));
            let text = if text.trim().is_empty() { "Done.".to_string() } else { text.trim().to_string() };
            json!({ "content": [{ "type": "text", "text": text }], "isError": !output.status.success() })
        }
        Err(e) => json!({ "content": [{ "type": "text", "text": format!("Could not run the command: {}", e) }], "isError": true }),
    }
}

/// The answer to one JSON-RPC message; None for a notification.
pub(crate) fn answer(message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
    let method = message["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => {
            let asked = message["params"]["protocolVersion"].as_str().unwrap_or("");
            let version = if PROTOCOL_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSIONS[0] };
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "syncix", "version": crate::project::VERSION },
                "instructions": "Syncix keeps a Roblox Studio place and a folder of files in sync. Read with tree/find/props, check types with describe, change with new/set/rename/move/delete or apply, look deeper or bulk-edit with run_luau, and test with playtest. Scripts can also be edited as files in the sync folder; they reach Studio by themselves."
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({
            "tools": TOOLS.iter().map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": schema(t) })).collect::<Vec<_>>()
        }),
        "tools/call" => {
            let name = message["params"]["name"].as_str().unwrap_or("");
            let empty = json!({});
            let args = message["params"].get("arguments").unwrap_or(&empty);
            call_tool(name, args)
        }
        _ => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("Method not found: {}", method) } })),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub(crate) fn serve() -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => answer(&message),
            Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })),
        };
        if let Some(reply) = reply {
            if writeln!(stdout, "{}", reply).and_then(|_| stdout.flush()).is_err() {
                break;
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handshake_and_the_tool_list() {
        let init = answer(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2024-11-05" } })).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert!(answer(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
        let list = answer(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "run_luau"));
        let set = tools.iter().find(|t| t["name"] == "set").unwrap();
        assert_eq!(set["inputSchema"]["required"], json!(["target", "property", "value"]));
        let unknown = answer(&json!({ "jsonrpc": "2.0", "id": 3, "method": "nope" })).unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn tools_map_to_cli_commands() {
        assert_eq!(command_for("set", &json!({ "target": "Workspace.Box", "property": "Size", "value": "4,1,2" })).unwrap().0, ["set", "Workspace.Box", "Size", "4,1,2"]);
        let (run, code) = command_for("run_luau", &json!({ "code": "return 1", "timeout": 5 })).unwrap();
        assert_eq!(run, ["run", "-", "--json", "--timeout", "5"]);
        assert_eq!(code.as_deref(), Some("return 1"));
        assert_eq!(command_for("delete", &json!({ "target": "A" })).unwrap().0, ["rm", "A", "--yes"]);
        assert!(command_for("import", &json!({ "path": "x.png" })).unwrap().0.iter().all(|a| a != "--confirm"));
        assert!(command_for("set", &json!({ "target": "A" })).is_err());
    }
}
