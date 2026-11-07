//! What any file on disk becomes in Studio.
//!
//! Files Studio can hold as they are (a model, a place, a script, a table of data) are read
//! here into instances. Images, sounds, videos and 3D models are not: a plugin cannot turn
//! a file on disk into an asset, so those are uploaded to Roblox first (asset_upload.rs).

use std::path::Path;

use crate::asset_upload::AssetKind;
use crate::model::PropertyValue;
use crate::rbxmx_import::ImportedNode;

/// How a file is brought in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FileKind {
    /// A Syncix folder or data file.
    SyncixTree,
    /// Read into instances on this machine.
    Instances,
    /// Uploaded to Roblox, then put in place.
    Asset(AssetKind),
}

pub fn kind_of(path: &Path) -> Result<FileKind, String> {
    if path.is_dir() {
        return Ok(FileKind::SyncixTree);
    }
    let extension = extension(path);
    if extension == "json" {
        return Ok(if is_syncix_json(path) { FileKind::SyncixTree } else { FileKind::Instances });
    }
    if let Some(kind) = AssetKind::of_extension(&extension) {
        return Ok(FileKind::Asset(kind));
    }
    if matches!(extension.as_str(), "rbxm" | "rbxmx" | "rbxl" | "rbxlx" | "lua" | "luau" | "csv" | "toml")
        || is_text(path)
    {
        return Ok(FileKind::Instances);
    }
    Err(format!(
        "Syncix does not know what a .{} file becomes in Studio. It reads models (.rbxm, .rbxmx, .rbxl, .rbxlx), scripts (.lua, .luau), data (.json, .toml, .csv), text, images, sounds, videos and 3D models (.fbx, .glb, .gltf, .obj).",
        extension
    ))
}

/// The instances a file becomes, and how many property values had to be left out.
pub fn read(path: &Path) -> Result<(Vec<ImportedNode>, usize), String> {
    let read_text = || std::fs::read_to_string(path).map_err(|e| format!("Could not read {}: {}", path.display(), e));
    let name = base_name(path);
    match extension(path).as_str() {
        "rbxmx" | "rbxlx" => crate::rbxmx_import::parse_text(&read_text()?),
        "rbxm" | "rbxl" => crate::rbxmx_import::parse_text(&binary_to_xml(path)?),
        "lua" | "luau" => {
            let (name, class) = script_kind(&name);
            Ok((vec![leaf(class, &name, Vec::new(), Some(read_text()?))], 0))
        }
        "csv" => {
            let contents = crate::localization::csv_to_json(&read_text()?)?;
            Ok((vec![leaf("LocalizationTable", &name, vec![("Contents".to_string(), PropertyValue::String(contents))], None)], 0))
        }
        "json" => {
            let value: serde_json::Value = serde_json::from_str(&read_text()?).map_err(|e| format!("{} is not valid JSON: {}", path.display(), e))?;
            Ok((vec![data_module(&name, &value)], 0))
        }
        "toml" => {
            let value: toml::Value = read_text()?.parse().map_err(|e| format!("{} is not valid TOML: {}", path.display(), e))?;
            let value = serde_json::to_value(value).map_err(|e| e.to_string())?;
            Ok((vec![data_module(&name, &value)], 0))
        }
        _ => Ok((vec![leaf("StringValue", &name, vec![("Value".to_string(), PropertyValue::String(read_text()?))], None)], 0)),
    }
}

/// The instance name a file brings, without its extensions: `Door.server.lua` -> Door.
pub fn base_name(path: &Path) -> String {
    let file = path.file_name().and_then(|n| n.to_str()).unwrap_or("Imported");
    let stem = match file.rfind('.') {
        Some(0) | None => file,
        Some(dot) => &file[..dot],
    };
    stem.to_string()
}

fn script_kind(stem: &str) -> (String, &'static str) {
    for (suffix, class) in [(".server", "Script"), (".client", "LocalScript"), (".module", "ModuleScript")] {
        if let Some(name) = stem.strip_suffix(suffix) {
            return (name.to_string(), class);
        }
    }
    (stem.to_string(), "ModuleScript")
}

fn leaf(class: &str, name: &str, properties: Vec<(String, PropertyValue)>, source: Option<String>) -> ImportedNode {
    ImportedNode { class_name: class.to_string(), name: name.to_string(), properties, source, children: Vec::new() }
}

/// A ModuleScript that returns the data as a Luau table.
fn data_module(name: &str, value: &serde_json::Value) -> ImportedNode {
    let mut source = String::from("return ");
    to_luau(value, 0, &mut source);
    source.push('\n');
    leaf("ModuleScript", name, Vec::new(), Some(source))
}

fn to_luau(value: &serde_json::Value, depth: usize, out: &mut String) {
    use serde_json::Value;
    let indent = |d: usize| "\t".repeat(d);
    match value {
        Value::Null => out.push_str("nil"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => out.push_str(&luau_string(s)),
        Value::Array(items) if items.is_empty() => out.push_str("{}"),
        Value::Object(fields) if fields.is_empty() => out.push_str("{}"),
        Value::Array(items) => {
            out.push_str("{\n");
            for item in items {
                out.push_str(&indent(depth + 1));
                to_luau(item, depth + 1, out);
                out.push_str(",\n");
            }
            out.push_str(&indent(depth));
            out.push('}');
        }
        Value::Object(fields) => {
            out.push_str("{\n");
            for (key, item) in fields {
                out.push_str(&indent(depth + 1));
                if is_identifier(key) {
                    out.push_str(key);
                } else {
                    out.push('[');
                    out.push_str(&luau_string(key));
                    out.push(']');
                }
                out.push_str(" = ");
                to_luau(item, depth + 1, out);
                out.push_str(",\n");
            }
            out.push_str(&indent(depth));
            out.push('}');
        }
    }
}

const LUAU_KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local", "nil", "not", "or",
    "repeat", "return", "then", "true", "until", "while", "continue", "export", "type",
];

fn is_identifier(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !LUAU_KEYWORDS.contains(&key)
}

fn luau_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\{}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn binary_to_xml(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
    let dom = rbx_binary::from_reader(std::io::BufReader::new(file))
        .map_err(|e| format!("{} is not a Roblox binary file: {}", path.display(), e))?;
    let mut xml = Vec::new();
    rbx_xml::to_writer_default(&mut xml, &dom, dom.root().children())
        .map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
    String::from_utf8(xml).map_err(|e| e.to_string())
}

fn is_syncix_json(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    let Ok(serde_json::Value::Object(fields)) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    fields.contains_key("syncix_id") || fields.contains_key("class_name")
}

fn is_text(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else { return false };
    !bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok()
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(files: &[(&str, &[u8])]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("syncix-file-import-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        dir
    }

    #[test]
    fn scripts_take_their_class_from_the_name() {
        let dir = scratch(&[("Door.server.lua", b"print(1)"), ("Hud.client.luau", b""), ("Util.lua", b"return {}")]);
        let (nodes, _) = read(&dir.join("Door.server.lua")).unwrap();
        assert_eq!((nodes[0].class_name.as_str(), nodes[0].name.as_str()), ("Script", "Door"));
        assert_eq!(nodes[0].source.as_deref(), Some("print(1)"));
        assert_eq!(read(&dir.join("Hud.client.luau")).unwrap().0[0].class_name, "LocalScript");
        assert_eq!(read(&dir.join("Util.lua")).unwrap().0[0].class_name, "ModuleScript");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn data_files_become_modules_that_return_a_table() {
        let dir = scratch(&[
            ("Items.json", br#"{"sword": {"damage": 10, "tags": ["sharp", "say \"hi\""]}, "end": null, "2d": []}"#),
            ("Settings.toml", b"speed = 16\n[team]\nname = \"Red\"\n"),
        ]);
        let (nodes, _) = read(&dir.join("Items.json")).unwrap();
        let source = nodes[0].source.clone().unwrap();
        assert_eq!(nodes[0].class_name, "ModuleScript");
        assert!(source.starts_with("return {\n"));
        assert!(source.contains("\tsword = {\n\t\tdamage = 10,"));
        assert!(source.contains("\"say \\\"hi\\\"\""));
        assert!(source.contains("[\"end\"] = nil,"));
        assert!(source.contains("[\"2d\"] = {},"));
        let toml_source = read(&dir.join("Settings.toml")).unwrap().0[0].source.clone().unwrap();
        assert!(toml_source.contains("speed = 16,") && toml_source.contains("name = \"Red\","));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_csv_becomes_a_localization_table_and_text_a_string_value() {
        let dir = scratch(&[("Lang.csv", b"Key,Source,Context,Example,tr\nHi,Hello,,,Merhaba\n"), ("Notes.md", b"# Plan\n")]);
        let (nodes, _) = read(&dir.join("Lang.csv")).unwrap();
        assert_eq!(nodes[0].class_name, "LocalizationTable");
        assert!(matches!(&nodes[0].properties[0].1, PropertyValue::String(s) if s.contains("Merhaba")));
        let (text, _) = read(&dir.join("Notes.md")).unwrap();
        assert_eq!((text[0].class_name.as_str(), text[0].name.as_str()), ("StringValue", "Notes"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_binary_model_is_read_like_its_xml_twin() {
        use rbx_dom_weak::{InstanceBuilder, WeakDom};
        let dir = scratch(&[]);
        let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
        let model = dom.insert(dom.root_ref(), InstanceBuilder::new("Model").with_name("Tower"));
        dom.insert(
            model,
            InstanceBuilder::new("Script").with_name("Spin").with_property("Source", "print('spin')"),
        );
        let path = dir.join("Tower.rbxm");
        rbx_binary::to_writer(std::fs::File::create(&path).unwrap(), &dom, &[model]).unwrap();

        let (nodes, _) = read(&path).unwrap();
        assert_eq!((nodes[0].class_name.as_str(), nodes[0].name.as_str()), ("Model", "Tower"));
        assert_eq!(nodes[0].children[0].source.as_deref(), Some("print('spin')"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_file_is_sorted_or_refused_with_the_list() {
        let dir = scratch(&[
            ("a.png", &[0x89, b'P', b'N', b'G', 0]),
            ("b.mp3", &[0xFF, 0, 1]),
            ("c.glb", b"glTF"),
            ("d.json", br#"{"syncix_id": "x", "class_name": "Part"}"#),
            ("e.json", b"[1, 2]"),
            ("f.exe", &[0x4D, 0x5A, 0, 0]),
            ("g.ini", b"[x]\na=1\n"),
        ]);
        assert_eq!(kind_of(&dir.join("a.png")).unwrap(), FileKind::Asset(AssetKind::Image));
        assert_eq!(kind_of(&dir.join("b.mp3")).unwrap(), FileKind::Asset(AssetKind::Audio));
        assert_eq!(kind_of(&dir.join("c.glb")).unwrap(), FileKind::Asset(AssetKind::Model));
        assert_eq!(kind_of(&dir.join("d.json")).unwrap(), FileKind::SyncixTree);
        assert_eq!(kind_of(&dir.join("e.json")).unwrap(), FileKind::Instances);
        assert_eq!(kind_of(&dir).unwrap(), FileKind::SyncixTree);
        assert!(kind_of(&dir.join("f.exe")).unwrap_err().contains("images, sounds"));
        assert_eq!(kind_of(&dir.join("g.ini")).unwrap(), FileKind::Instances);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
