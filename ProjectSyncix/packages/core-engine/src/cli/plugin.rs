//! `syncix plugin`: calling other Studio plugins through the bridge.

use super::*;

const DEFAULT_TIMEOUT: u64 = 30;
/// The core gives up first and says why; this only covers a core that stopped answering.
const SOCKET_MARGIN: u64 = 5;

pub(crate) fn run(cli_args: &[String]) -> i32 {
    let (timeout, rest) = match split_timeout(cli_args) {
        Ok(found) => found,
        Err(message) => {
            report_error(&message);
            return 1;
        }
    };
    match rest.iter().map(|s| s.as_str()).collect::<Vec<_>>().as_slice() {
        ["list"] => list(timeout),
        ["call", plugin, input] => call(plugin, input, timeout),
        _ => {
            report_error("Usage: syncix plugin list | syncix plugin call <plugin-id> '<json>' [--timeout seconds]");
            1
        }
    }
}

fn split_timeout(cli_args: &[String]) -> Result<(u64, Vec<String>), String> {
    let mut timeout = DEFAULT_TIMEOUT;
    let mut rest = Vec::new();
    let mut args = cli_args.iter();
    while let Some(a) = args.next() {
        if a == "--timeout" {
            timeout = args
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|v| *v > 0)
                .ok_or("--timeout takes a whole number of seconds, 1 or more.")?;
        } else {
            rest.push(a.clone());
        }
    }
    Ok((timeout, rest))
}

/// The reply as JSON, or None after saying what went wrong.
fn ask(method: &str, path: &str, body: Option<&str>, timeout: u64) -> Option<serde_json::Value> {
    let port = require_core()?;
    let wait = std::time::Duration::from_secs(timeout + SOCKET_MARGIN);
    let reply = match http_call_waiting(port, method, path, body, true, wait) {
        Ok(reply) => reply,
        Err(e) => {
            report_error(&format!("Could not reach the core: {}", e));
            return None;
        }
    };
    let parsed: Option<serde_json::Value> = serde_json::from_str(&reply.body).ok();
    if reply.status_info == 200 && parsed.is_some() {
        return parsed;
    }
    let message = parsed
        .as_ref()
        .and_then(|p| p.get("message")?.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("the core answered {}", reply.status_info));
    report_error(&message);
    None
}

fn list(timeout: u64) -> i32 {
    let path = format!("/plugin/list?timeout_seconds={}", timeout);
    let Some(reply) = ask("GET", &path, None, timeout) else { return 1 };
    for id in reply["plugins"].as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
        println!("{}", id);
    }
    0
}

fn call(plugin: &str, input: &str, timeout: u64) -> i32 {
    let input: serde_json::Value = match serde_json::from_str(input) {
        Ok(input) => input,
        Err(e) => {
            report_error(&format!("The input is not valid JSON: {}", e));
            return 1;
        }
    };
    let body = serde_json::json!({ "plugin": plugin, "input": input, "timeout_seconds": timeout });
    let Some(reply) = ask("POST", "/plugin/call", Some(&body.to_string()), timeout) else { return 1 };
    println!("{}", reply["result"]);
    0
}
