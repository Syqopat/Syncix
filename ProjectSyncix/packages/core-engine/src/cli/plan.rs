//! `syncix apply`: many edits from one plan, checked before the first is sent.

use std::io::Read;

use super::agent::{json_mode, strip_colours};
use super::*;

fn fail(message: &str) -> i32 {
    if json_mode() {
        println!("{}", serde_json::json!({ "ok": false, "error": message }));
    } else {
        report_error(message);
    }
    1
}

fn print_json(value: &serde_json::Value) {
    println!("{}", serde_json::to_string_pretty(value).unwrap_or_default());
}


/// One step of a plan, as the CLI command that carries it out.
pub(crate) fn plan_step(op: &serde_json::Value) -> Result<(String, Vec<Vec<String>>), String> {
    let text = |key: &str| -> Result<String, String> {
        match &op[key] {
            serde_json::Value::String(s) if !s.is_empty() => Ok(s.clone()),
            serde_json::Value::Null => Err(format!("\"{}\" is missing", key)),
            other => Ok(value_text(other)),
        }
    };
    let kind = op["op"].as_str().ok_or("a step has no \"op\"")?;
    Ok(match kind {
        "new" | "create" => {
            let class = text("class")?;
            let name = op["name"].as_str().unwrap_or(&class).to_string();
            let parent = op["parent"].as_str().unwrap_or("Workspace").to_string();
            let path = format!("{}.{}", parent, name);
            let mut commands = vec![vec!["new".to_string(), class.clone(), name.clone(), parent.clone()]];
            for (property, value) in op["properties"].as_object().into_iter().flatten() {
                commands.push(vec!["set".to_string(), path.clone(), property.clone(), value_text(value)]);
            }
            (format!("create {} {} in {}", class, name, parent), commands)
        }
        "set" => {
            let (target, property, value) = (text("target")?, text("property")?, text("value")?);
            (format!("set {}.{} = {}", target, property, value), vec![vec!["set".into(), target, property, value]])
        }
        "rename" => {
            let (target, name) = (text("target")?, text("name")?);
            (format!("rename {} to {}", target, name), vec![vec!["rename".into(), target, name]])
        }
        "mv" | "move" => {
            let (target, parent) = (text("target")?, text("parent")?);
            (format!("move {} into {}", target, parent), vec![vec!["mv".into(), target, parent]])
        }
        "rm" | "delete" => {
            let target = text("target")?;
            (format!("delete {}", target), vec![vec!["rm".into(), target, "--yes".into()]])
        }
        "attr" => {
            let (target, name, value) = (text("target")?, text("name")?, text("value")?);
            (format!("attribute {}.{} = {}", target, name, value), vec![vec!["attr".into(), target, name, value]])
        }
        "tags" => {
            let target = text("target")?;
            let tags: Vec<String> = op["tags"].as_array().ok_or("\"tags\" must be a list")?.iter().map(value_text).collect();
            let mut command = vec!["tag".to_string(), target.clone()];
            if tags.is_empty() {
                command.push("--none".to_string());
            }
            command.extend(tags.iter().cloned());
            (format!("tags of {}: {}", target, tags.join(", ")), vec![command])
        }
        other => return Err(format!("unknown op \"{}\" (new, set, rename, mv, rm, attr, tags)", other)),
    })
}

/// A JSON value as `syncix set` takes it: [1,2,3] -> "1,2,3".
fn value_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(items) => items.iter().map(value_text).collect::<Vec<_>>().join(","),
        other => other.to_string(),
    }
}

/// `syncix apply <plan.json> [--dry-run]`: many edits from one file. Every step is checked
/// before the first is sent; the steps then run in order and stop at the first failure.
pub(crate) fn apply(cli_args: &[String]) -> i32 {
    let rest: Vec<&String> = cli_args.iter().skip(1).filter(|a| !a.starts_with("--")).collect();
    let Some(file) = rest.first() else { return fail("Usage: syncix apply <plan.json | -> [--dry-run]") };
    let text = if file.as_str() == "-" {
        let mut text = String::new();
        let _ = std::io::stdin().read_to_string(&mut text);
        text
    } else {
        match std::fs::read_to_string(file) {
            Ok(t) => t,
            Err(e) => return fail(&format!("Could not read {}: {}", file, e)),
        }
    };
    let plan: serde_json::Value = match serde_json::from_str(&text) {
        Ok(p) => p,
        Err(e) => return fail(&format!("The plan is not valid JSON: {}", e)),
    };
    let ops = plan.as_array().or_else(|| plan["ops"].as_array()).cloned().unwrap_or_default();
    if ops.is_empty() {
        return fail("The plan has no steps: give a list, or {\"ops\": [...]}.");
    }
    let mut steps = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        match plan_step(op) {
            Ok(step) => steps.push(step),
            Err(e) => return fail(&format!("Step {}: {}", i + 1, e)),
        }
    }

    let dry_run = cli_args.iter().any(|a| a == "--dry-run");
    if dry_run || !json_mode() {
        for (i, (summary, _)) in steps.iter().enumerate() {
            if !json_mode() {
                println!("{}{:>3}.{} {}", DIM, i + 1, RESET, summary);
            }
        }
    }
    if dry_run {
        if json_mode() {
            print_json(&serde_json::json!({ "ok": true, "steps": steps.iter().map(|s| &s.0).collect::<Vec<_>>() }));
        } else {
            print_hint("Nothing was changed. Run it again without --dry-run to apply.");
        }
        return 0;
    }

    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return fail(&e.to_string()),
    };
    for (i, (summary, commands)) in steps.iter().enumerate() {
        for command in commands {
            let outcome = std::process::Command::new(&exe).args(command).output();
            let failure = match outcome {
                Ok(o) if o.status.success() => None,
                Ok(o) => Some(strip_colours(&format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))),
                Err(e) => Some(e.to_string()),
            };
            if let Some(reason) = failure {
                let message = format!("Step {} ({}) failed: {}", i + 1, summary, reason.trim());
                if json_mode() {
                    print_json(&serde_json::json!({ "ok": false, "done": i, "error": message }));
                } else {
                    report_error(&message);
                    print_dim(&format!("  Steps 1-{} were applied; nothing after this one was sent.", i));
                }
                return 1;
            }
        }
    }
    if json_mode() {
        print_json(&serde_json::json!({ "ok": true, "done": steps.len() }));
    } else {
        print_ok(&format!("Applied {} step(s).", steps.len()));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_steps_become_the_commands_that_carry_them_out() {
        let (_, commands) = plan_step(&serde_json::json!({
            "op": "new", "class": "Part", "name": "Box", "parent": "Workspace.Map",
            "properties": { "Size": [4, 1, 2], "Anchored": true }
        }))
        .unwrap();
        assert_eq!(commands[0], ["new", "Part", "Box", "Workspace.Map"]);
        assert!(commands.contains(&vec!["set".into(), "Workspace.Map.Box".into(), "Size".into(), "4,1,2".into()]));
        assert!(commands.contains(&vec!["set".into(), "Workspace.Map.Box".into(), "Anchored".into(), "true".into()]));
        let (_, rm) = plan_step(&serde_json::json!({ "op": "rm", "target": "Workspace.Old" })).unwrap();
        assert_eq!(rm[0], ["rm", "Workspace.Old", "--yes"]);
        assert!(plan_step(&serde_json::json!({ "op": "set", "target": "A" })).unwrap_err().contains("property"));
        assert!(plan_step(&serde_json::json!({ "op": "explode" })).is_err());
    }
}
