//! The whole round trip, with the test playing the Studio plugin.
//!
//! What a unit test cannot show: that a full sync really lands on disk, that an edit on
//! disk really leaves for Studio, and that the core says no when it has to.

mod support;

use std::time::Duration;
use support::{full_sync_payload, TestCore};

/// The happy path: Studio connects, its tree is written to disk, an edit on disk goes
/// back to Studio.
#[test]
fn a_full_sync_lands_on_disk_and_a_disk_edit_leaves_for_studio() {
    let core = TestCore::start("happy", "");
    let service = uuid::Uuid::new_v4().to_string();
    let script = uuid::Uuid::new_v4().to_string();

    let pushed = core.push(
        "FULL_SYNC",
        full_sync_payload(&service, &script, "print('from studio')"),
    );
    assert!((200..300).contains(&pushed.status), "{}", pushed.body);

    let written = core
        .wait_for_file("ServerScriptService/Main.server.lua")
        .expect("the script should be written to disk");
    assert!(written.contains("from studio"), "{}", written);

    // The tree the editor reads is the same tree.
    let tree = core.get("/model/tree").json();
    let names: Vec<&str> = tree
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["name"].as_str())
        .collect();
    assert!(names.contains(&"Main"), "{:?}", names);

    // Now the other direction: the file is edited the way an editor saves it.
    std::fs::write(
        core.sync_dir().join("ServerScriptService").join("Main.server.lua"),
        "print('edited on disk')",
    )
    .unwrap();

    let message = core
        .poll(Duration::from_secs(20))
        .expect("the edit should reach the plugin");
    let text = message.to_string();
    assert!(
        text.contains("edited on disk"),
        "the poll reply should carry the new source: {}",
        text
    );
}

/// A sync folder belongs to ONE place. Two places sharing a folder used to merge
/// silently and duplicate every singleton service.
#[test]
fn another_place_suspends_sync_instead_of_merging() {
    let core = TestCore::start("place", "");
    let service = uuid::Uuid::new_v4().to_string();
    let script = uuid::Uuid::new_v4().to_string();
    core.push("FULL_SYNC", full_sync_payload(&service, &script, "print('first')"));
    core.wait_for_file("ServerScriptService/Main.server.lua")
        .expect("the first place's work should be on disk before the second connects");

    core.push(
        "FULL_SYNC",
        serde_json::json!({
            "place_key": "a-different-place",
            "place_name": "Other",
            "place_id": "123",
            "instances": []
        }),
    );

    let health = core.wait_for_health(|h| h["sync_suspended"] == true);
    assert_eq!(health["sync_suspended"], true, "{}", health);
    assert_eq!(health["place_conflict"]["incoming_name"], "Other");
    // The first place's work is untouched.
    assert!(core
        .sync_dir()
        .join("ServerScriptService/Main.server.lua")
        .exists());
}

/// Regression test for the import that reported success while Studio created nothing.
/// Without a connected Studio the import must refuse, not queue the whole tree.
#[test]
fn an_import_refuses_to_run_without_studio() {
    let core = TestCore::start("import-no-studio", "");
    let model = core.root.join("model");
    std::fs::create_dir_all(&model).unwrap();
    std::fs::write(
        model.join("Box.part.json"),
        serde_json::json!({ "class_name": "Part", "name": "Box" }).to_string(),
    )
    .unwrap();

    let (code, output) = core.cli(&["import", model.to_str().unwrap(), "Workspace"]);
    assert_eq!(code, 1, "{}", output);
    assert!(
        output.contains("Studio is not connected"),
        "the reason has to be said: {}",
        output
    );
}

/// An object that changes every frame is throttled, and the flood count reaches
/// /health so both panels and the CLI can show it.
#[test]
fn a_flood_reported_by_the_plugin_reaches_health() {
    let core = TestCore::start("flood", "");
    core.push(
        "PLUGIN_METRICS",
        serde_json::json!({
            "queued": 4000,
            "coalesced": 3900,
            "floods": 2,
            "plugin_version": env!("CARGO_PKG_VERSION"),
            "activity_total": 10,
            "activity_in": 4,
            "activity_out": 6,
            "conflicts": 0
        }),
    );

    let health = core.wait_for_health(|h| h["plugin_floods"].as_u64().unwrap_or(0) == 2);
    assert_eq!(health["plugin_floods"], 2, "{}", health);
    assert_eq!(health["plugin_coalesced"], 3900);

    let (code, output) = core.cli(&["status"]);
    assert_eq!(code, 0, "{}", output);
    assert!(
        output.contains("flooding objects"),
        "syncix status should name the flood: {}",
        output
    );
}

/// Plays the plugin's side of one bridge call: the next PLUGIN_CALL gets `answer`.
fn answer_next_call(core: &TestCore, answer: serde_json::Value) -> serde_json::Value {
    let batch = core.poll(Duration::from_secs(10)).expect("the call should reach Studio");
    let call = batch[0].clone();
    assert_eq!(call["event_type"], "PLUGIN_CALL", "{}", batch);
    let mut data = answer;
    data["request_id"] = call["data"]["request_id"].clone();
    core.push("PLUGIN_RESULT", data);
    call["data"].clone()
}

/// The plugin polled a moment ago, which is what makes Studio count as connected.
fn connect(core: &TestCore) {
    assert!((200..300).contains(&core.push("PLUGIN_METRICS", serde_json::json!({})).status));
}

fn call_in_background(
    core: &TestCore,
    body: serde_json::Value,
) -> std::thread::JoinHandle<(u16, serde_json::Value)> {
    let (port, token) = (core.port, core.token.clone());
    std::thread::spawn(move || support::post_to(port, &token, "/plugin/call", &body))
}

#[test]
fn a_plugin_call_returns_the_plugins_result_and_touches_nothing() {
    let core = TestCore::start("plugin-ok", "");
    connect(&core);
    let before = core.get("/model/tree").body;
    let call = call_in_background(&core, serde_json::json!({ "plugin": "tools", "input": { "a": [] } }));
    let sent = answer_next_call(
        &core,
        serde_json::json!({ "status": "ok", "response": "{\"ok\":true,\"result\":{\"n\":1}}" }),
    );
    assert_eq!(sent["plugin"], "tools");
    assert_eq!(sent["input"], "{\"a\":[]}", "the input travels as text, unchanged");

    let (status, body) = call.join().unwrap();
    assert_eq!(status, 200, "{}", body);
    assert_eq!(body["result"]["n"], 1);
    assert_eq!(core.get("/model/tree").body, before);
    assert_eq!(std::fs::read_dir(core.sync_dir()).unwrap().count(), 0, "nothing lands on disk");
}

#[test]
fn a_plugin_failure_or_a_missing_plugin_is_an_error() {
    let core = TestCore::start("plugin-errors", "");
    connect(&core);
    for (answer, wanted) in [
        (serde_json::json!({ "status": "no_plugin" }), 404),
        (serde_json::json!({ "status": "error", "error": "it threw" }), 502),
        (serde_json::json!({ "status": "ok", "response": "{\"ok\":false,\"error\":\"nope\"}" }), 502),
        (serde_json::json!({ "status": "ok", "response": "not json" }), 502),
    ] {
        let call = call_in_background(&core, serde_json::json!({ "plugin": "tools" }));
        answer_next_call(&core, answer);
        let (status, body) = call.join().unwrap();
        assert_eq!(status, wanted, "{}", body);
    }
}

#[test]
fn a_call_times_out_and_its_late_answer_is_dropped() {
    let core = TestCore::start("plugin-late", "");
    connect(&core);
    let call = call_in_background(&core, serde_json::json!({ "plugin": "tools", "timeout_seconds": 1 }));
    let batch = core.poll(Duration::from_secs(10)).expect("the call should reach Studio");
    let (status, body) = call.join().unwrap();
    assert_eq!(status, 504, "{}", body);

    let late = core.push(
        "PLUGIN_RESULT",
        serde_json::json!({ "request_id": batch[0]["data"]["request_id"], "status": "ok", "response": "{\"ok\":true}" }),
    );
    assert!((200..300).contains(&late.status), "{}", late.body);

    let unknown = core.push("PLUGIN_RESULT", serde_json::json!({ "request_id": "nobody", "status": "ok" }));
    assert!((200..300).contains(&unknown.status), "{}", unknown.body);

    let next = call_in_background(&core, serde_json::json!({ "plugin": "tools" }));
    answer_next_call(&core, serde_json::json!({ "status": "ok", "response": "{\"ok\":true,\"result\":2}" }));
    assert_eq!(next.join().unwrap().1["result"], 2, "later calls are not confused by it");
}

#[test]
fn a_plugin_call_without_studio_says_so() {
    let core = TestCore::start("plugin-offline", "");
    let reply = core.post("/plugin/call", serde_json::json!({ "plugin": "tools" }));
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(core.get("/plugin/list").status, 503);
    assert_eq!(core.get_without_token("/plugin/list").status, 401);

    let (code, output) = core.cli(&["plugin", "call", "tools", "{}"]);
    assert_eq!(code, 1, "{}", output);
    assert!(output.contains("not connected"), "{}", output);
}

/// Deleting the only script of a service in the editor deletes it in Studio, and the
/// service's folder folds back into one file.
#[test]
fn deleting_an_only_child_on_disk_deletes_it_in_studio() {
    let core = TestCore::start("disk-delete", "");
    let service = uuid::Uuid::new_v4().to_string();
    let script = uuid::Uuid::new_v4().to_string();
    core.push("FULL_SYNC", full_sync_payload(&service, &script, "return 1"));
    let file = core.sync_dir().join("ServerScriptService").join("Main.server.lua");
    core.wait_for_file("ServerScriptService/Main.server.lua").expect("written");
    std::thread::sleep(Duration::from_millis(800));
    std::fs::remove_file(&file).unwrap();

    let mut seen = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline && !seen.contains("DESTROY") {
        if let Some(message) = core.poll(Duration::from_secs(1)) {
            seen.push_str(&message.to_string());
        }
    }
    assert!(seen.contains("DESTROY") && seen.contains(&script), "not deleted in Studio: {}", seen);
    assert!(!seen.contains("\"CREATE\""), "nothing should be created again: {}", seen);
    assert!(core.wait_for_file("ServerScriptService.serverscriptservice.json").is_some(),
        "the empty service should be one file again");
    assert!(!core.sync_dir().join("ServerScriptService").exists());
}

/// Deleting the only child in Studio folds its parent's folder back into one file. The
/// watcher used to read that as a new script appearing and created it again in Studio.
#[test]
fn deleting_an_only_child_in_studio_does_not_bring_it_back() {
    let core = TestCore::start("studio-delete", "");
    let service = uuid::Uuid::new_v4().to_string();
    let script = uuid::Uuid::new_v4().to_string();
    core.push("FULL_SYNC", full_sync_payload(&service, &script, "return 1"));
    core.wait_for_file("ServerScriptService/Main.server.lua").expect("written");
    std::thread::sleep(Duration::from_millis(800));

    core.push(
        "COMPOSITE_UPDATE",
        serde_json::json!({ "patches": [{ "event_type": "DESTROY", "data": { "syncix_id": script } }] }),
    );
    let mut seen = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while std::time::Instant::now() < deadline {
        if let Some(message) = core.poll(Duration::from_secs(1)) {
            seen.push_str(&message.to_string());
        }
    }
    assert!(!seen.contains("Main"), "the deleted script came back: {}", seen);
    assert!(!core.sync_dir().join("ServerScriptService").join("Main.server.lua").exists());
}

/// From a real incident: Studio puts the place back after a Run test with new objects that
/// carry the old identities. The plugin reports the old ones removed, then the copies created
/// under the same identities; the copies must end up on disk.
#[test]
fn an_object_removed_and_created_again_under_its_identity_stays_on_disk() {
    let core = TestCore::start("recreate-same-id", "");
    let service = uuid::Uuid::new_v4().to_string();
    let folder = uuid::Uuid::new_v4().to_string();
    let script = uuid::Uuid::new_v4().to_string();
    let folder_node = serde_json::json!({ "syncix_id": folder, "class_name": "Folder", "name": "Map", "parent": service });
    let script_node = serde_json::json!({ "syncix_id": script, "class_name": "Script", "name": "Spin", "parent": folder, "source": "print('spin')" });
    core.push(
        "FULL_SYNC",
        serde_json::json!({
            "place_key": "test-place", "place_name": "Test Place", "place_id": "0",
            "instances": [
                { "syncix_id": service, "class_name": "ServerScriptService", "name": "ServerScriptService", "parent": null },
                folder_node, script_node
            ]
        }),
    );
    core.wait_for_file("ServerScriptService/Map/Spin.server.lua").expect("written");
    std::thread::sleep(Duration::from_millis(800));

    core.push(
        "COMPOSITE_UPDATE",
        serde_json::json!({ "patches": [
            { "event_type": "DESTROY", "data": { "syncix_id": script } },
            { "event_type": "DESTROY", "data": { "syncix_id": folder } },
            { "event_type": "CREATE", "data": folder_node },
            { "event_type": "CREATE", "data": script_node },
        ] }),
    );
    std::thread::sleep(Duration::from_millis(2500));
    let spin = core.sync_dir().join("ServerScriptService").join("Map").join("Spin.server.lua");
    assert!(spin.exists(), "the object created again under its identity was lost");
    assert_eq!(std::fs::read_to_string(spin).unwrap(), "print('spin')");
}
