//! Commands made for scripts and AI agents: running Luau in Studio, playtests, the Output
//! window, the selection, class descriptions, a change feed, plans of many edits, and
//! `--json` for the commands that read.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::*;

static JSON: AtomicBool = AtomicBool::new(false);

/// Takes `--json` out of the arguments and remembers it.
pub(crate) fn take_json_flag(cli_args: &[String]) -> Vec<String> {
    if cli_args.iter().any(|a| a == "--json") {
        JSON.store(true, Ordering::Relaxed);
    }
    cli_args.iter().filter(|a| *a != "--json").cloned().collect()
}

pub(crate) fn json_mode() -> bool {
    JSON.load(Ordering::Relaxed)
}

fn print_json(value: &serde_json::Value) {
    println!("{}", serde_json::to_string_pretty(value).unwrap_or_default());
}

/// Calls one of the Syncix plugin's own bridge entries and returns its result.
fn studio_call(plugin: &str, input: serde_json::Value, timeout: u64) -> Result<serde_json::Value, String> {
    let port = core_port().ok_or("Syncix Core is not running. Start it with: syncix up")?;
    let body = serde_json::json!({ "plugin": plugin, "input": input, "timeout_seconds": timeout }).to_string();
    let reply = http_call_waiting(port, "POST", "/plugin/call", Some(&body), true, Duration::from_secs(timeout + 5))
        .map_err(|e| format!("Could not reach the core: {}", e))?;
    let parsed: serde_json::Value = serde_json::from_str(&reply.body).unwrap_or_default();
    if reply.status_info == 200 {
        return Ok(parsed["result"].clone());
    }
    let message = parsed["message"].as_str().map(String::from).unwrap_or_else(|| format!("the core answered {}", reply.status_info));
    if reply.status_info == 404 {
        return Err("The Syncix plugin in Studio is older than this CLI. Update it (the VS Code extension installs it) and restart Studio.".to_string());
    }
    Err(message)
}

fn value_after(cli_args: &[String], flag: &str) -> Option<String> {
    flag_arg(cli_args, flag)
}

/// The arguments that are not flags or flag values.
fn plain_args(cli_args: &[String], value_flags: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in cli_args.iter().skip(1) {
        if std::mem::take(&mut skip) {
            continue;
        }
        if value_flags.contains(&a.as_str()) {
            skip = true;
            continue;
        }
        if a.starts_with("--") {
            continue;
        }
        out.push(a.clone());
    }
    out
}

fn seconds_flag(cli_args: &[String], flag: &str, default: u64) -> Result<u64, String> {
    match value_after(cli_args, flag) {
        None => Ok(default),
        Some(text) => text.parse().map_err(|_| format!("{} takes a whole number of seconds.", flag)),
    }
}

fn fail(message: &str) -> i32 {
    if json_mode() {
        print_json(&serde_json::json!({ "ok": false, "error": message }));
    } else {
        report_error(message);
    }
    1
}

// ---------------------------------------------------------------------------
// Reading, as JSON
// ---------------------------------------------------------------------------

/// `status`, `tree`, `ls`, `find` and `props` with `--json`. None when the command has
/// no JSON form, so the usual one runs.
pub(crate) fn read_as_json(cli_args: &[String]) -> Option<i32> {
    let command = cli_args.first()?.as_str();
    if !matches!(command, "status" | "st" | "tree" | "ls" | "list" | "find" | "search" | "props" | "show" | "cat") {
        return None;
    }
    let Some(port) = core_port() else { return Some(fail("Syncix Core is not running. Start it with: syncix up")) };
    let arg = cli_args.get(1).map(|s| s.as_str());
    let rows = || -> Option<Vec<serde_json::Value>> {
        let tree = fetch_json(port, "/model/tree")?;
        let list = tree.as_array()?.clone();
        let by_id: std::collections::HashMap<&str, &serde_json::Value> =
            list.iter().filter_map(|n| Some((n["id"].as_str()?, n))).collect();
        let path_of = |node: &serde_json::Value| {
            let mut parts = vec![node["name"].as_str().unwrap_or("").to_string()];
            let mut parent = node["parentId"].as_str();
            while let Some(id) = parent {
                let Some(up) = by_id.get(id) else { break };
                if up["className"] == "DataModel" {
                    break;
                }
                parts.push(up["name"].as_str().unwrap_or("").to_string());
                parent = up["parentId"].as_str();
                if parts.len() > 256 {
                    break;
                }
            }
            parts.reverse();
            parts.join(".")
        };
        Some(
            list.iter()
                .filter(|n| n["className"] != "DataModel")
                .map(|n| {
                    serde_json::json!({
                        "id": n["id"], "name": n["name"], "class": n["className"],
                        "parent": n["parentId"], "path": path_of(n),
                    })
                })
                .collect(),
        )
    };
    let object = |target: &str| fetch_json(port, &format!("/model/object?target={}", url_encode(target)));
    let outcome = match command {
        "status" | "st" => {
            let Some(mut health) = fetch_json(port, "/health") else { return Some(fail("Could not read the core's status.")) };
            if let Some(fields) = health.as_object_mut() {
                fields.remove("token");
            }
            Ok(health)
        }
        "tree" | "ls" | "list" | "find" | "search" => match rows() {
            None => Err("Could not read the tree.".to_string()),
            Some(rows) => match (command, arg) {
                ("find" | "search", None) => Err("Usage: syncix find <word> --json".to_string()),
                ("find" | "search", Some(word)) => {
                    let word = word.to_lowercase();
                    Ok(serde_json::Value::Array(
                        rows.into_iter()
                            .filter(|r| {
                                r["name"].as_str().unwrap_or("").to_lowercase().contains(&word)
                                    || r["class"].as_str().unwrap_or("").to_lowercase().contains(&word)
                            })
                            .collect(),
                    ))
                }
                (_, None) if command == "tree" => Ok(serde_json::Value::Array(rows)),
                (_, target) => {
                    let target = target.unwrap_or("Workspace");
                    match object(target).and_then(|o| o["syncix_id"].as_str().map(String::from)) {
                        None => Err(format!("{} was not found.", target)),
                        Some(id) => {
                            let prefix = rows.iter().find(|r| r["id"] == id.as_str()).and_then(|r| r["path"].as_str()).unwrap_or("").to_string();
                            Ok(serde_json::Value::Array(
                                rows.into_iter()
                                    .filter(|r| {
                                        if command == "tree" {
                                            r["id"] == id.as_str() || r["path"].as_str().is_some_and(|p| p.starts_with(&format!("{}.", prefix)))
                                        } else {
                                            r["parent"] == id.as_str()
                                        }
                                    })
                                    .collect(),
                            ))
                        }
                    }
                }
            },
        },
        _ => match arg {
            None => Err("Usage: syncix props <target> --json".to_string()),
            Some(target) => match object(target) {
                Some(o) if o.get("error").is_none() => Ok(o),
                Some(o) => Err(o["error"].as_str().unwrap_or("not found").to_string()),
                None => Err("Could not reach the core.".to_string()),
            },
        },
    };
    Some(match outcome {
        Ok(value) => {
            print_json(&value);
            0
        }
        Err(e) => fail(&e),
    })
}

// ---------------------------------------------------------------------------
// Studio
// ---------------------------------------------------------------------------

/// `syncix run <code>` | `syncix run --file f.luau` | `syncix run -` (code on stdin).
pub(crate) fn run(cli_args: &[String]) -> i32 {
    let timeout = match seconds_flag(cli_args, "--timeout", 30) {
        Ok(t) => t,
        Err(e) => return fail(&e),
    };
    let rest = plain_args(cli_args, &["--file", "--timeout"]);
    let code = if let Some(file) = value_after(cli_args, "--file") {
        match std::fs::read_to_string(&file) {
            Ok(code) => code,
            Err(e) => return fail(&format!("Could not read {}: {}", file, e)),
        }
    } else if rest.first().map(|s| s.as_str()) == Some("-") {
        let mut code = String::new();
        if let Err(e) = std::io::stdin().read_to_string(&mut code) {
            return fail(&format!("Could not read the code from stdin: {}", e));
        }
        code
    } else {
        rest.join(" ")
    };
    if code.trim().is_empty() {
        return fail("Usage: syncix run \"<luau>\" | syncix run --file script.luau | syncix run - (code on stdin)");
    }
    let result = match studio_call("syncix.run", serde_json::json!({ "code": code }), timeout) {
        Ok(r) => r,
        Err(e) => return fail(&e),
    };
    if json_mode() {
        print_json(&result);
        return if result.get("error").is_some() { 1 } else { 0 };
    }
    for line in result["output"].as_array().into_iter().flatten() {
        println!("{}", line.as_str().unwrap_or(""));
    }
    if let Some(error) = result["error"].as_str() {
        report_error(error);
        return 1;
    }
    for value in result["returned"].as_array().into_iter().flatten() {
        let text = match value {
            serde_json::Value::String(s) => s.clone(),
            other => serde_json::to_string_pretty(other).unwrap_or_default(),
        };
        println!("=> {}", text);
    }
    0
}

/// `syncix play [--for seconds] [--mode run|play]`: a playtest that ends by itself and
/// prints what the game printed.
pub(crate) fn play(cli_args: &[String]) -> i32 {
    let seconds = match seconds_flag(cli_args, "--for", 10) {
        Ok(s) if (1..=600).contains(&s) => s,
        Ok(_) => return fail("--for takes 1 to 600 seconds."),
        Err(e) => return fail(&e),
    };
    let mode = value_after(cli_args, "--mode").unwrap_or_else(|| "run".to_string());
    if mode != "run" && mode != "play" {
        return fail("--mode is run (server only, the default) or play (with a player).");
    }
    if !json_mode() {
        print_info(&format!("Playtest ({}) for {} s...", mode, seconds));
    }
    let result = match studio_call("syncix.play", serde_json::json!({ "mode": mode, "seconds": seconds }), seconds + 120) {
        Ok(r) => r,
        Err(e) => return fail(&e),
    };
    if json_mode() {
        print_json(&result);
        return 0;
    }
    let lines = result["lines"].as_array().cloned().unwrap_or_default();
    print_log_lines(&lines);
    let count = |kind: &str| lines.iter().filter(|l| l["kind"] == kind).count();
    let ended = result["ended"].as_str().unwrap_or("");
    print_ok(&format!("The test ended {}: {} error(s), {} warning(s).", ended, count("error"), count("warning")));
    0
}

fn print_log_lines(lines: &[serde_json::Value]) {
    for line in lines {
        let text = line["text"].as_str().unwrap_or("");
        match line["kind"].as_str() {
            Some("error") => println!("{}{}{}", RED, text, RESET),
            Some("warning") => println!("{}{}{}", YELLOW, text, RESET),
            Some("info") => print_dim(text),
            _ => println!("{}", text),
        }
    }
}

/// `syncix output [--limit n] [--errors]`: the Output window, newest last.
pub(crate) fn output(cli_args: &[String]) -> i32 {
    let limit: u64 = match value_after(cli_args, "--limit").map(|v| v.parse()) {
        None => 50,
        Some(Ok(n)) => n,
        Some(Err(_)) => return fail("--limit takes a whole number."),
    };
    let errors_only = cli_args.iter().any(|a| a == "--errors");
    let result = match studio_call("syncix.output", serde_json::json!({ "limit": if errors_only { 5000 } else { limit } }), 30) {
        Ok(r) => r,
        Err(e) => return fail(&e),
    };
    let mut lines = result["lines"].as_array().cloned().unwrap_or_default();
    if errors_only {
        lines.retain(|l| l["kind"] == "error" || l["kind"] == "warning");
        let skip = lines.len().saturating_sub(limit as usize);
        lines.drain(..skip);
    }
    if json_mode() {
        print_json(&serde_json::json!({ "lines": lines }));
    } else {
        print_log_lines(&lines);
    }
    0
}

/// `syncix selection`: what is selected in Studio.
pub(crate) fn selection() -> i32 {
    let result = match studio_call("syncix.selection", serde_json::json!({}), 30) {
        Ok(r) => r,
        Err(e) => return fail(&e),
    };
    let selected = result["selected"].as_array().cloned().unwrap_or_default();
    if json_mode() {
        print_json(&serde_json::json!({ "selected": selected }));
        return 0;
    }
    if selected.is_empty() {
        print_dim("Nothing is selected in Studio.");
    }
    for item in &selected {
        let id = item["id"].as_str().map(|id| format!("  {}", &id[..id.len().min(8)])).unwrap_or_default();
        println!("{}  {}({}){}{}", item["path"].as_str().unwrap_or(""), DIM, item["class"].as_str().unwrap_or(""), id, RESET);
    }
    0
}

// ---------------------------------------------------------------------------
// Classes
// ---------------------------------------------------------------------------

/// `syncix describe <Class> [property]`: properties with their exact types.
pub(crate) fn describe(cli_args: &[String]) -> i32 {
    let rest = plain_args(cli_args, &[]);
    let Some(typed) = rest.first() else { return fail("Usage: syncix describe <Class> [property]") };
    let Some(class) = crate::catalog::class_named(typed) else {
        let hint = crate::suggest::hint(typed, crate::catalog::class_names()).unwrap_or_default();
        return fail(&format!("Syncix does not know a class called {}. {}", typed, hint).trim().to_string());
    };
    let (lineage, mut properties) = crate::catalog::describe(class).unwrap_or_default();
    if let Some(wanted) = rest.get(1) {
        properties.retain(|p| p.name.eq_ignore_ascii_case(wanted));
        if properties.is_empty() {
            return fail(&format!("{} has no property called {} that Syncix syncs.", class, wanted));
        }
    }
    if json_mode() {
        print_json(&serde_json::json!({ "class": class, "inherits": &lineage[1..], "properties": properties }));
        return 0;
    }
    print_info(&format!("{}  ({})", class, lineage[1..].join(" > ")));
    let mut owner = "";
    for p in &properties {
        if p.declared_by != owner {
            owner = p.declared_by;
            print_dim(&format!("  from {}", owner));
        }
        let items = p.items.map(|i| format!("  {}", i.join(", "))).unwrap_or_default();
        println!("    {:<28} {}{}{}{}", p.name, DIM, p.type_name, items, RESET);
    }
    0
}

// ---------------------------------------------------------------------------
// Changes
// ---------------------------------------------------------------------------

/// `syncix watch`: every change as it happens, until Ctrl+C. `--json` prints one JSON
/// object per line.
pub(crate) fn watch() -> i32 {
    let Some(port) = require_core() else { return 1 };
    let Some(start) = fetch_json(port, "/events") else { return 1 };
    let mut since = start["latest"].as_u64().unwrap_or(0);
    if !json_mode() {
        print_dim("Watching for changes; Ctrl+C to stop.");
    }
    loop {
        let reply = match http_call_waiting(port, "GET", &format!("/events?since={}&wait=25", since), None, true, Duration::from_secs(35)) {
            Ok(r) if r.status_info == 200 => r,
            Ok(r) => return fail(&format!("The core answered {}.", r.status_info)),
            Err(e) => return fail(&format!("Lost the core: {}", e)),
        };
        let parsed: serde_json::Value = serde_json::from_str(&reply.body).unwrap_or_default();
        for item in parsed["events"].as_array().into_iter().flatten() {
            since = since.max(item["seq"].as_u64().unwrap_or(since));
            let event = &item["event"];
            if json_mode() {
                println!("{}", event);
                continue;
            }
            println!("{}", describe_event(event));
        }
        if parsed["latest"].as_u64().is_some_and(|l| l < since) {
            since = 0;
        }
    }
}

fn describe_event(event: &serde_json::Value) -> String {
    let kind = event["event_type"].as_str().unwrap_or("?");
    let data = &event["data"];
    let field = |key: &str| data[key].as_str().map(String::from);
    let name = field("name").or_else(|| field("new_name")).or_else(|| field("id")).or_else(|| field("syncix_id")).unwrap_or_default();
    let class = field("className").map(|c| format!(" ({})", c)).unwrap_or_default();
    let property = field("property").map(|p| format!(".{}", p)).unwrap_or_default();
    let time = chrono::Local::now().format("%H:%M:%S");
    format!("{}{}{}  {}{}{}{}", DIM, time, RESET, kind, if name.is_empty() { String::new() } else { format!("  {}", name) }, property, class)
}

pub(crate) fn strip_colours(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_taken_out_of_captured_output() {
        assert_eq!(strip_colours("\u{1b}[31mbad\u{1b}[0m ok"), "bad ok");
    }
}
