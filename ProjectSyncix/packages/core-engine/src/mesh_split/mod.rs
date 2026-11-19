//! Cutting a high-poly model into pieces Roblox accepts.
//!
//! Roblox will not take a mesh over 20,000 triangles. The model is cut into as few pieces
//! as fit, each one solid, saved in one file that lands in Studio with every piece in place.
//! A port of Poligoneer: .glb, .gltf and .obj are cut here; .fbx, and any file this code
//! cannot read, goes to Blender when Blender is installed.

mod bytes;
mod gltf;
mod obj;
mod partition;

use std::path::{Path, PathBuf};
use std::process::Command;

pub const ROBLOX_TRIANGLE_LIMIT: u32 = 20_000;

const BLENDER_JOB: &str = include_str!("blender_job.py");

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct MeshReport {
    pub name: String,
    pub triangles: u64,
    pub parts: Vec<u64>,
}

impl MeshReport {
    pub fn was_cut(&self) -> bool {
        self.parts.len() > 1
    }
}

pub struct Split {
    pub output: PathBuf,
    pub meshes: Vec<MeshReport>,
    pub by_blender: bool,
}

/// Formats Syncix can cut.
pub fn is_model(path: &Path) -> bool {
    matches!(extension(path).as_str(), "glb" | "gltf" | "obj" | "fbx")
}

pub fn default_output(input: &Path) -> PathBuf {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("model");
    let kind = match extension(input).as_str() {
        "gltf" => "glb".to_string(),
        other => other.to_string(),
    };
    input.with_file_name(format!("{}_split.{}", stem, kind))
}

/// Cuts `input` into `output`. Writes the file even when nothing needed cutting, so the
/// caller can always upload `output`.
pub fn split(input: &Path, output: &Path, limit: u32) -> Result<Split, String> {
    let native = match extension(input).as_str() {
        "glb" | "gltf" => Some(gltf::Document::load(input).and_then(|mut d| {
            let meshes = d.split(limit)?;
            d.write_glb(output)?;
            Ok(meshes)
        })),
        "obj" => Some(obj::split_file(input, output, limit)),
        "fbx" => None,
        other => return Err(format!("Syncix cannot cut .{} files.", other)),
    };
    let native_error = match native {
        Some(Ok(meshes)) => return Ok(Split { output: output.to_path_buf(), meshes, by_blender: false }),
        Some(Err(e)) => Some(e),
        None => None,
    };
    let Some(blender) = find_blender() else {
        return Err(match native_error {
            Some(e) => format!("{} Install Blender (or set SYNCIX_BLENDER) to cut it there.", e),
            None => "An .fbx file is cut in Blender, and Blender was not found. Install it or set SYNCIX_BLENDER.".to_string(),
        });
    };
    let meshes = run_blender(&blender, input, output, limit)?;
    Ok(Split { output: output.to_path_buf(), meshes, by_blender: true })
}

/// Triangles per mesh without writing anything, to say what an upload would do.
pub fn survey(input: &Path) -> Result<Vec<MeshReport>, String> {
    match extension(input).as_str() {
        "glb" | "gltf" => gltf::Document::load(input)?.split(u32::MAX),
        "obj" => {
            let text = std::fs::read_to_string(input).map_err(|e| e.to_string())?;
            Ok(obj::split_text(&text, u32::MAX)?.1)
        }
        _ => Err("Only Blender can count an .fbx file's triangles.".to_string()),
    }
}

pub fn find_blender() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(path) = std::env::var("SYNCIX_BLENDER") {
        candidates.push(PathBuf::from(path));
    }
    let name = if cfg!(windows) { "blender.exe" } else { "blender" };
    if let Some(paths) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&paths).map(|p| p.join(name)));
    }
    if cfg!(windows) {
        let root = PathBuf::from(r"C:\Program Files\Blender Foundation");
        if let Ok(entries) = std::fs::read_dir(&root) {
            let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path().join(name)).collect();
            found.sort();
            candidates.extend(found.into_iter().rev());
        }
    } else if cfg!(target_os = "macos") {
        candidates.push(PathBuf::from("/Applications/Blender.app/Contents/MacOS/Blender"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn run_blender(blender: &Path, input: &Path, output: &Path, limit: u32) -> Result<Vec<MeshReport>, String> {
    let work = std::env::temp_dir().join(format!("syncix-split-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let job = work.join("job.py");
    let report = work.join("report.json");
    let outcome = (|| {
        std::fs::write(&job, BLENDER_JOB).map_err(|e| e.to_string())?;
        let absolute = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        let result = Command::new(blender)
            .args(["--background", "--factory-startup", "--python-exit-code", "1", "--python"])
            .arg(&job)
            .arg("--")
            .arg(absolute(input))
            .arg(absolute(output))
            .arg(limit.to_string())
            .arg(&report)
            .output()
            .map_err(|e| format!("Could not start Blender: {}", e))?;
        if !result.status.success() || !report.exists() {
            let text = String::from_utf8_lossy(&result.stderr);
            let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no message");
            return Err(format!("Blender could not cut the model: {}", last.trim()));
        }
        #[derive(serde::Deserialize)]
        struct Part {
            triangles: u64,
        }
        #[derive(serde::Deserialize)]
        struct Mesh {
            name: String,
            triangles: u64,
            parts: Vec<Part>,
        }
        #[derive(serde::Deserialize)]
        struct Report {
            meshes: Vec<Mesh>,
        }
        let text = std::fs::read_to_string(&report).map_err(|e| e.to_string())?;
        let parsed: Report = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        Ok(parsed
            .meshes
            .into_iter()
            .map(|m| MeshReport { name: m.name, triangles: m.triangles, parts: m.parts.iter().map(|p| p.triangles).collect() })
            .collect())
    })();
    let _ = std::fs::remove_dir_all(&work);
    outcome
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

#[cfg(test)]
mod tests;
