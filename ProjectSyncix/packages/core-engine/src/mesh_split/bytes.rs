//! Byte-level pieces of the glTF cut: the .glb container, buffers given by URI, and the
//! index bookkeeping of the compaction.

use std::collections::HashMap;
use std::path::Path;

use base64::Engine;
use serde_json::{json, Value};

pub(super) const GLB_MAGIC: &[u8; 4] = b"glTF";
pub(super) const CHUNK_JSON: u32 = 0x4E4F_534A;
pub(super) const CHUNK_BIN: u32 = 0x004E_4942;
pub(super) const FLOAT: u64 = 5126;
pub(super) const UNSIGNED_INT: u64 = 5125;
pub(super) const ARRAY_BUFFER: u64 = 34962;
pub(super) const ELEMENT_ARRAY_BUFFER: u64 = 34963;


#[derive(Default)]
pub(super) struct Remap {
    map: HashMap<u64, u64>,
    pub(super) order: Vec<u64>,
}

pub(super) fn remap_field(field: &mut Value, remap: &mut Remap) {
    let Some(old) = field.as_u64() else { return };
    let next = remap.order.len() as u64;
    let new = *remap.map.entry(old).or_insert_with(|| {
        remap.order.push(old);
        next
    });
    *field = json!(new);
}

pub(super) fn remap_fields(fields: &mut Value, remap: &mut Remap) {
    for value in fields.as_object_mut().into_iter().flat_map(|o| o.values_mut()) {
        remap_field(value, remap);
    }
}

pub(super) fn push(json: &mut Value, key: &str, value: Value) -> usize {
    if !json[key].is_array() {
        json[key] = json!([]);
    }
    let list = json[key].as_array_mut().unwrap();
    list.push(value);
    list.len() - 1
}

pub(super) fn pad(bytes: &mut Vec<u8>, with: u8) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(with);
    }
}

pub(super) fn f32_at(bytes: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

pub(super) fn components_of(kind: &str) -> Result<usize, String> {
    Ok(match kind {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" | "MAT2" => 4,
        "MAT3" => 9,
        "MAT4" => 16,
        other => return Err(format!("Unknown accessor type {}.", other)),
    })
}

pub(super) fn component_size(component_type: u64) -> Result<usize, String> {
    Ok(match component_type {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        other => return Err(format!("Unknown component type {}.", other)),
    })
}

pub(super) fn read_glb(bytes: &[u8]) -> Result<(Value, Option<Vec<u8>>), String> {
    let word = |at: usize| -> Result<u32, String> {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "The .glb file is cut short.".to_string())
    };
    let mut at = 12;
    let mut json = None;
    let mut bin = None;
    while at + 8 <= bytes.len() {
        let length = word(at)? as usize;
        let kind = word(at + 4)?;
        let chunk = bytes.get(at + 8..at + 8 + length).ok_or("The .glb file is cut short.")?;
        match kind {
            CHUNK_JSON => json = Some(serde_json::from_slice(chunk).map_err(|e| format!("Broken glTF JSON: {}", e))?),
            CHUNK_BIN => bin = Some(chunk.to_vec()),
            _ => {}
        }
        at += 8 + length;
    }
    Ok((json.ok_or("The .glb file has no JSON chunk.")?, bin))
}

pub(super) fn read_uri(uri: &str, folder: &Path) -> Result<Vec<u8>, String> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, data) = rest.split_once(";base64,").ok_or("Only base64 data URIs are read.")?;
        return base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| format!("Broken data URI: {}", e));
    }
    let decoded = percent_decode(uri);
    let path = folder.join(&decoded);
    std::fs::read(&path).map_err(|e| format!("Could not read {}: {}", path.display(), e))
}

pub(super) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn image_mime(uri: &str, data: &[u8]) -> &'static str {
    if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        return "image/png";
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        return "image/jpeg";
    }
    if uri.to_ascii_lowercase().ends_with(".webp") || data.get(8..12) == Some(b"WEBP") {
        return "image/webp";
    }
    "image/png"
}

/// Area-weighted vertex normals over every triangle of the mesh, before any cut.
pub(crate) fn smooth_normals(points: &[[f32; 3]], triangles: impl Iterator<Item = [u32; 3]>) -> Vec<[f32; 3]> {
    let mut normals = vec![[0.0f32; 3]; points.len()];
    for [a, b, c] in triangles {
        let (pa, pb, pc) = (points[a as usize], points[b as usize], points[c as usize]);
        let u = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
        let v = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        for corner in [a, b, c] {
            for axis in 0..3 {
                normals[corner as usize][axis] += n[axis];
            }
        }
    }
    for n in &mut normals {
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        *n = if length > 0.0 { [n[0] / length, n[1] / length, n[2] / length] } else { [0.0, 1.0, 0.0] };
    }
    normals
}
