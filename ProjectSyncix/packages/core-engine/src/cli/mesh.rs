//! `syncix mesh split`: cutting a high-poly model under Roblox's triangle limit.

use std::path::{Path, PathBuf};

use super::*;
use crate::mesh_split::{self, MeshReport, ROBLOX_TRIANGLE_LIMIT};

pub(crate) fn run(cli_args: &[String]) -> i32 {
    let usage = "Usage: syncix mesh split <model.glb|.gltf|.obj|.fbx> [-o output] [--limit triangles]";
    if cli_args.first().map(|s| s.as_str()) != Some("split") {
        report_error(usage);
        return 1;
    }
    let limit = match flag_arg(cli_args, "--limit").map(|v| v.parse::<u32>()) {
        None => ROBLOX_TRIANGLE_LIMIT,
        Some(Ok(v)) if v > 0 => v,
        Some(_) => {
            report_error("--limit takes a whole number of triangles above 0.");
            return 1;
        }
    };
    let mut rest = Vec::new();
    let mut skip = false;
    for a in cli_args {
        if std::mem::take(&mut skip) {
            continue;
        }
        if a == "--limit" {
            skip = true;
            continue;
        }
        rest.push(a.clone());
    }
    let positionals = positional(&rest);
    let [input] = positionals.as_slice() else {
        report_error(usage);
        return 1;
    };
    let input = PathBuf::from(input);
    if !input.is_file() {
        report_error(&format!("{} is not a file.", input.display()));
        return 1;
    }
    let output = PathBuf::from(output_file(cli_args, &mesh_split::default_output(&input).to_string_lossy()));
    match split_and_report(&input, &output, limit, true) {
        Some(_) => 0,
        None => 1,
    }
}

/// Cuts the model and prints what became of each mesh. None after saying why it failed.
/// `show_output` is false when the cut goes to a temporary file nobody will look for.
pub(crate) fn split_and_report(input: &Path, output: &Path, limit: u32, show_output: bool) -> Option<Vec<MeshReport>> {
    let target = if show_output { format!(" -> {}", output.display()) } else { String::new() };
    print_info(&format!(
        "{}{}  (limit {} triangles per piece)",
        input.display(),
        target,
        group_digits(limit as u64)
    ));
    let split = match mesh_split::split(input, output, limit) {
        Ok(split) => split,
        Err(e) => {
            report_error(&e);
            return None;
        }
    };
    for mesh in &split.meshes {
        let parts = if mesh.was_cut() {
            let sizes: Vec<String> = mesh.parts.iter().map(|t| group_digits(*t)).collect();
            format!("{} pieces: {}", mesh.parts.len(), sizes.join(", "))
        } else {
            "left as it is".to_string()
        };
        print_dim(&format!("  {}  {} triangles  {}", mesh.name, group_digits(mesh.triangles), parts));
    }
    let pieces: usize = split.meshes.iter().map(|m| m.parts.len()).sum();
    let total: u64 = split.meshes.iter().map(|m| m.triangles).sum();
    print_ok(&format!("{} triangles in {} mesh(es){}", group_digits(total), pieces, if split.by_blender { ", cut in Blender" } else { "" }));
    Some(split.meshes)
}

pub(crate) fn group_digits(value: u64) -> String {
    let text = value.to_string();
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
