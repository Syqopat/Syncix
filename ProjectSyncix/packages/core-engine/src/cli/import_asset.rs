//! Importing an image, a sound, a video or a 3D model: uploaded to Roblox, then put in place.

use std::path::{Path, PathBuf};

use super::import::{require_studio, ImportOptions};
use super::*;
use crate::asset_upload::{self, AssetKind, Creator};
use crate::mesh_split::{self, ROBLOX_TRIANGLE_LIMIT};

/// The Syncix plugin's own entry in the bridge, which puts an uploaded asset in place.
pub(crate) const INSERT_PLUGIN: &str = "syncix.insert_asset";
const INSERT_TIMEOUT: u64 = 120;

pub(crate) fn import_asset(cli_args: &[String], kind: AssetKind, options: &ImportOptions) -> i32 {
    let source = PathBuf::from(&cli_args[1]);
    let parent_ref = cli_args.get(2).cloned().unwrap_or_else(|| "Workspace".to_string());
    let name = crate::file_import::base_name(&source);
    let root = crate::project::ProjectConfig::load().root;

    if crate::upload::has_key_leak(&root) {
        report_error("syncix.toml contains something that looks like an API key.");
        print_dim("  Keys must NOT live in project files; the first commit makes them public.");
        print_dim("  Remove it and use the SYNCIX_API_KEY environment variable instead.");
        return 1;
    }
    let creator = match Creator::find(options.user.as_deref(), options.group.as_deref(), &root) {
        Ok(creator) => creator,
        Err(e) => {
            report_error(&e);
            return 1;
        }
    };

    let work = std::env::temp_dir().join(format!("syncix-import-{}", uuid::Uuid::new_v4()));
    let outcome = (|| {
        let file = match kind {
            AssetKind::Model => prepare_model(&source, &work)?,
            _ => source.clone(),
        };
        let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        print_info(&format!(
            "{} ({}) goes up to Roblox as a {} asset{}.",
            file.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            megabytes(size),
            kind.open_cloud_type(),
            creator.map(|c| format!(" owned by {}", c.describe())).unwrap_or_default()
        ));
        print_dim(&format!("  Then Studio puts it in {} as {}.", parent_ref, what_it_becomes(kind)));
        if matches!(kind, AssetKind::Image | AssetKind::Audio | AssetKind::Video) {
            print_dim("  Roblox checks images, sounds and videos before anyone else can see or hear them.");
        }

        let key = std::env::var("SYNCIX_API_KEY").ok().filter(|k| !k.trim().is_empty());
        if !options.confirm {
            print_dim(&format!(
                "  SYNCIX_API_KEY is {}.",
                if key.is_some() { "set" } else { "not set (an Open Cloud key with asset:read and asset:write)" }
            ));
            if creator.is_none() {
                print_dim("  No owner yet: pass --user <id> or --group <id>, or set [assets] user_id in syncix.toml.");
            }
            print_hint("Nothing was uploaded. Run it again with --confirm to upload.");
            return Ok(());
        }

        let Some(key) = key else {
            return Err("SYNCIX_API_KEY is not set. Create an Open Cloud key with asset:read and asset:write and put it in that variable.".to_string());
        };
        let Some(creator) = creator else {
            return Err("Roblox needs an owner for the asset: pass --user <id> or --group <id>, or set [assets] user_id in syncix.toml.".to_string());
        };
        let port = require_core().ok_or_else(String::new)?;
        if !require_studio(port) {
            return Err(String::new());
        }
        let parent_id = resolve_parent(port, &parent_ref)?;

        print_info("Uploading...");
        let asset_id = asset_upload::upload(&file, kind, &name, creator, &key)?;
        print_ok(&format!("Uploaded as asset {}.", asset_id));
        put_in_place(port, kind, asset_id, &name, &parent_id)
    })();
    let _ = std::fs::remove_dir_all(&work);
    match outcome {
        Ok(()) => 0,
        Err(e) => {
            if !e.is_empty() {
                report_error(&e);
            }
            1
        }
    }
}

/// Cuts a model over Roblox's triangle limit, or says why it cannot be checked.
fn prepare_model(source: &Path, work: &Path) -> Result<PathBuf, String> {
    let is_fbx = source.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("fbx"));
    if is_fbx && mesh_split::find_blender().is_none() {
        print_dim("  Blender was not found, so this .fbx was not checked against the 20,000 triangle limit.");
        return Ok(source.to_path_buf());
    }
    std::fs::create_dir_all(work).map_err(|e| e.to_string())?;
    let output = work.join(
        mesh_split::default_output(source)
            .file_name()
            .ok_or("The model has no file name.")?,
    );
    let meshes = super::mesh::split_and_report(source, &output, ROBLOX_TRIANGLE_LIMIT, false).ok_or_else(String::new)?;
    if meshes.iter().any(|m| m.was_cut()) {
        return Ok(output);
    }
    let gltf = source.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("gltf"));
    Ok(if gltf { output } else { source.to_path_buf() })
}

fn what_it_becomes(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Image => "a Decal (an ImageLabel under a GUI)",
        AssetKind::Audio => "a Sound",
        AssetKind::Video => "a VideoFrame",
        AssetKind::Model => "a Model",
    }
}

fn resolve_parent(port: u16, parent_ref: &str) -> Result<String, String> {
    let found = fetch_json(port, &format!("/model/object?target={}", url_encode(parent_ref))).ok_or_else(String::new)?;
    match found.get("syncix_id").and_then(|v| v.as_str()) {
        Some(id) => Ok(id.to_string()),
        None => Err(format!(
            "Parent {}: {}",
            parent_ref,
            found.get("error").and_then(|e| e.as_str()).unwrap_or("not found")
        )),
    }
}

fn put_in_place(port: u16, kind: AssetKind, asset_id: u64, name: &str, parent_id: &str) -> Result<(), String> {
    let content = crate::model::PropertyValue::Content(format!("rbxassetid://{}", asset_id));
    let (class, property) = match kind {
        AssetKind::Audio => ("Sound", "SoundId"),
        AssetKind::Video => ("VideoFrame", "Video"),
        AssetKind::Image | AssetKind::Model => return insert_through_studio(port, kind, asset_id, name, parent_id),
    };
    let id = uuid::Uuid::new_v4().to_string();
    let data = serde_json::json!({
        "id": id,
        "className": class,
        "name": name,
        "parentId": parent_id,
        "properties": { property: crate::values::pv_to_wire(&content) },
    });
    if !send_command(port, "CREATE_INSTANCE", data.clone()) {
        return Err(String::new());
    }
    let sent = [Sent { id, name: name.to_string(), class_name: class.to_string(), data }];
    let missing = confirm(port, &sent);
    if !missing.is_empty() {
        report_missing(&missing);
        return Err(String::new());
    }
    print_ok(&format!("{} {} is in place.", class, name));
    Ok(())
}

/// Images and models are loaded by Studio itself: the image inside an uploaded Decal and
/// the parts of an uploaded model are only known once Studio opens the asset.
fn insert_through_studio(port: u16, kind: AssetKind, asset_id: u64, name: &str, parent_id: &str) -> Result<(), String> {
    let body = serde_json::json!({
        "plugin": INSERT_PLUGIN,
        "input": {
            "asset_id": asset_id,
            "kind": if kind == AssetKind::Image { "image" } else { "model" },
            "name": name,
            "parent_id": parent_id,
        },
        "timeout_seconds": INSERT_TIMEOUT,
    })
    .to_string();
    let wait = std::time::Duration::from_secs(INSERT_TIMEOUT + 5);
    let reply = http_call_waiting(port, "POST", "/plugin/call", Some(&body), true, wait)
        .map_err(|e| format!("Could not reach the core: {}", e))?;
    let parsed: serde_json::Value = serde_json::from_str(&reply.body).unwrap_or_default();
    if reply.status_info != 200 {
        let message = parsed["message"].as_str().map(String::from).unwrap_or_else(|| format!("the core answered {}", reply.status_info));
        return Err(format!("{} The asset is uploaded ({}); insert it from the Toolbox if Studio cannot.", message, asset_id));
    }
    let result = &parsed["result"];
    print_ok(&format!(
        "{} {} is in place{}.",
        result["class"].as_str().unwrap_or("Asset"),
        result["path"].as_str().unwrap_or(name),
        result["parts"].as_u64().filter(|n| *n > 0).map(|n| format!(" with {} part(s)", n)).unwrap_or_default()
    ));
    Ok(())
}

fn megabytes(bytes: u64) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}
