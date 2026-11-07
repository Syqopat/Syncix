//! Splitting glTF (.glb / .gltf) without Blender.
//!
//! Vertex data is copied byte for byte, so UVs, colours, skin weights and morph targets go
//! with every piece and a rigged mesh stays bound to the same skin. A mesh with no normals
//! gets normals computed over the whole mesh before the cut, so the pieces meet without a
//! lighting seam. The result is always one .glb with every texture inside.

use std::collections::HashMap;
use std::path::Path;

use base64::Engine;
use serde_json::{json, Value};

use super::partition::{plan_pieces, triangles_in};
use super::MeshReport;

const GLB_MAGIC: &[u8; 4] = b"glTF";
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;
const FLOAT: u64 = 5126;
const UNSIGNED_INT: u64 = 5125;
const ARRAY_BUFFER: u64 = 34962;
const ELEMENT_ARRAY_BUFFER: u64 = 34963;

/// Extensions whose data lives outside the plain accessors this module reads.
const UNREADABLE_EXTENSIONS: &[&str] = &[
    "KHR_draco_mesh_compression",
    "EXT_meshopt_compression",
    "KHR_mesh_quantization",
    "EXT_mesh_gpu_instancing",
];

pub struct Document {
    json: Value,
    bin: Vec<u8>,
}

impl Document {
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
        let (json, glb_bin) = if bytes.starts_with(GLB_MAGIC) {
            read_glb(&bytes)?
        } else {
            let json: Value = serde_json::from_slice(&bytes).map_err(|e| format!("Not a glTF file: {}", e))?;
            (json, None)
        };
        let folder = path.parent().unwrap_or(Path::new("."));
        let mut document = Self { json, bin: Vec::new() };
        document.merge_buffers(glb_bin, folder)?;
        document.embed_images(folder)?;
        for name in document.strings("extensionsRequired") {
            if UNREADABLE_EXTENSIONS.contains(&name.as_str()) {
                return Err(format!("The model is stored with {}, which Syncix cannot cut.", name));
            }
        }
        for name in document.strings("extensionsUsed") {
            if UNREADABLE_EXTENSIONS.contains(&name.as_str()) {
                return Err(format!("The model is stored with {}, which Syncix cannot cut.", name));
            }
        }
        Ok(document)
    }

    fn strings(&self, key: &str) -> Vec<String> {
        self.json[key]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default()
    }

    /// Every buffer goes into one, as a .glb holds only one.
    fn merge_buffers(&mut self, glb_bin: Option<Vec<u8>>, folder: &Path) -> Result<(), String> {
        let buffers = self.json["buffers"].as_array().cloned().unwrap_or_default();
        let mut glb_bin = glb_bin;
        let mut bases = Vec::new();
        for buffer in &buffers {
            let data = match buffer["uri"].as_str() {
                Some(uri) => read_uri(uri, folder)?,
                None => glb_bin.take().ok_or("A buffer has no data.")?,
            };
            pad(&mut self.bin, 0);
            bases.push(self.bin.len() as u64);
            self.bin.extend_from_slice(&data);
        }
        if let Some(views) = self.json["bufferViews"].as_array_mut() {
            for view in views {
                let buffer = view["buffer"].as_u64().unwrap_or(0) as usize;
                let base = *bases.get(buffer).ok_or("A buffer view points at a missing buffer.")?;
                view["buffer"] = json!(0);
                view["byteOffset"] = json!(view["byteOffset"].as_u64().unwrap_or(0) + base);
            }
        }
        Ok(())
    }

    fn embed_images(&mut self, folder: &Path) -> Result<(), String> {
        let count = self.json["images"].as_array().map(|a| a.len()).unwrap_or(0);
        for index in 0..count {
            let Some(uri) = self.json["images"][index]["uri"].as_str().map(String::from) else {
                continue;
            };
            let data = read_uri(&uri, folder)?;
            let mime = image_mime(&uri, &data);
            let view = self.push_view(&data, None, None);
            let image = &mut self.json["images"][index];
            image.as_object_mut().unwrap().remove("uri");
            image["bufferView"] = json!(view);
            image["mimeType"] = json!(mime);
        }
        Ok(())
    }

    fn push_view(&mut self, data: &[u8], stride: Option<usize>, target: Option<u64>) -> usize {
        pad(&mut self.bin, 0);
        let mut view = json!({ "buffer": 0, "byteOffset": self.bin.len(), "byteLength": data.len() });
        if let Some(stride) = stride {
            view["byteStride"] = json!(stride);
        }
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.bin.extend_from_slice(data);
        push(&mut self.json, "bufferViews", view)
    }

    fn accessor(&self, index: u64) -> Result<Accessor, String> {
        let a = &self.json["accessors"][index as usize];
        if a.is_null() {
            return Err(format!("Accessor {} is missing.", index));
        }
        if a.get("sparse").is_some() {
            return Err("The model uses sparse accessors, which Syncix cannot cut.".to_string());
        }
        let component_type = a["componentType"].as_u64().ok_or("An accessor has no component type.")?;
        let components = components_of(a["type"].as_str().unwrap_or(""))?;
        let element = component_size(component_type)? * components;
        let count = a["count"].as_u64().unwrap_or(0) as usize;
        let Some(view_index) = a["bufferView"].as_u64() else {
            return Ok(Accessor { data: vec![0; element * count], element, json: a.clone() });
        };
        let view = &self.json["bufferViews"][view_index as usize];
        let start = (view["byteOffset"].as_u64().unwrap_or(0) + a["byteOffset"].as_u64().unwrap_or(0)) as usize;
        let stride = view["byteStride"].as_u64().map(|s| s as usize).unwrap_or(element);
        let mut data = Vec::with_capacity(element * count);
        for i in 0..count {
            let at = start + i * stride;
            data.extend_from_slice(self.bin.get(at..at + element).ok_or("An accessor runs past its buffer.")?);
        }
        Ok(Accessor { data, element, json: a.clone() })
    }

    fn positions(&self, index: u64) -> Result<Vec<[f32; 3]>, String> {
        let a = self.accessor(index)?;
        if a.json["componentType"].as_u64() != Some(FLOAT) || a.element != 12 {
            return Err("Vertex positions are not stored as floats.".to_string());
        }
        Ok(a.data.chunks_exact(12).map(|c| [f32_at(c, 0), f32_at(c, 4), f32_at(c, 8)]).collect())
    }

    fn indices(&self, primitive: &Value, vertex_count: usize) -> Result<Vec<u32>, String> {
        let Some(index) = primitive["indices"].as_u64() else {
            return Ok((0..vertex_count as u32).collect());
        };
        let a = self.accessor(index)?;
        let size = a.element;
        Ok(a.data
            .chunks_exact(size)
            .map(|c| match size {
                1 => c[0] as u32,
                2 => u16::from_le_bytes([c[0], c[1]]) as u32,
                _ => u32::from_le_bytes([c[0], c[1], c[2], c[3]]),
            })
            .collect())
    }

    /// Cuts every mesh over `limit` triangles. The report lists every mesh, cut or not.
    pub fn split(&mut self, limit: u32) -> Result<Vec<MeshReport>, String> {
        let mesh_count = self.json["meshes"].as_array().map(|a| a.len()).unwrap_or(0);
        let mut reports = Vec::new();
        let mut replaced: HashMap<usize, Vec<usize>> = HashMap::new();
        for mesh in 0..mesh_count {
            let (report, pieces) = self.split_mesh(mesh, limit)?;
            reports.push(report);
            if let Some(pieces) = pieces {
                replaced.insert(mesh, pieces);
            }
        }
        if replaced.is_empty() {
            return Ok(reports);
        }
        self.replace_nodes(&replaced);
        self.compact();
        Ok(reports)
    }

    fn split_mesh(&mut self, mesh: usize, limit: u32) -> Result<(MeshReport, Option<Vec<usize>>), String> {
        let source = self.json["meshes"][mesh].clone();
        let name = source["name"].as_str().map(String::from).unwrap_or_else(|| format!("Mesh{}", mesh + 1));
        let primitives = source["primitives"].as_array().cloned().unwrap_or_default();

        let mut faces: Vec<(usize, [u32; 3])> = Vec::new();
        let mut centroids = Vec::new();
        let mut positions = Vec::new();
        for (p, primitive) in primitives.iter().enumerate() {
            let mode = primitive["mode"].as_u64().unwrap_or(4);
            if mode != 4 {
                return Err(format!("{} is not made of plain triangles (mode {}).", name, mode));
            }
            let position = primitive["attributes"]["POSITION"].as_u64().ok_or(format!("{} has no positions.", name))?;
            let points = self.positions(position)?;
            let indices = self.indices(primitive, points.len())?;
            for t in indices.chunks_exact(3) {
                let corners = [t[0], t[1], t[2]];
                let mut centroid = [0.0f32; 3];
                for c in corners {
                    let point = points.get(c as usize).ok_or(format!("{} has an index past its vertices.", name))?;
                    for axis in 0..3 {
                        centroid[axis] += point[axis] / 3.0;
                    }
                }
                faces.push((p, corners));
                centroids.push(centroid);
            }
            positions.push(points);
        }
        let weights = vec![1u32; faces.len()];
        let mut report = MeshReport { name: name.clone(), triangles: faces.len() as u64, parts: vec![faces.len() as u64] };
        if faces.len() as u64 <= limit as u64 {
            return Ok((report, None));
        }
        let plan = plan_pieces(&centroids, &weights, limit)?;
        report.parts = triangles_in(&plan, &weights);

        let normals: Vec<Option<Vec<[f32; 3]>>> = primitives
            .iter()
            .enumerate()
            .map(|(p, primitive)| {
                if primitive["attributes"].get("NORMAL").is_some() {
                    return None;
                }
                let triangles = faces.iter().filter(|f| f.0 == p).map(|f| f.1);
                Some(smooth_normals(&positions[p], triangles))
            })
            .collect();

        let mut pieces = Vec::new();
        for (number, piece) in plan.iter().enumerate() {
            let mut piece_primitives = Vec::new();
            for (p, primitive) in primitives.iter().enumerate() {
                let triangles: Vec<[u32; 3]> = piece.iter().map(|f| faces[*f]).filter(|f| f.0 == p).map(|f| f.1).collect();
                if triangles.is_empty() {
                    continue;
                }
                piece_primitives.push(self.cut_primitive(primitive, &triangles, normals[p].as_deref())?);
            }
            let mut piece_mesh = source.clone();
            piece_mesh["name"] = json!(format!("{}_Part{}", name, number + 1));
            piece_mesh["primitives"] = Value::Array(piece_primitives);
            pieces.push(push(&mut self.json, "meshes", piece_mesh));
        }
        Ok((report, Some(pieces)))
    }

    fn cut_primitive(&mut self, primitive: &Value, triangles: &[[u32; 3]], normals: Option<&[[f32; 3]]>) -> Result<Value, String> {
        let mut remap: HashMap<u32, u32> = HashMap::new();
        let mut used = Vec::new();
        let mut indices = Vec::with_capacity(triangles.len() * 3);
        for t in triangles {
            for corner in t {
                let next = remap.len() as u32;
                let new = *remap.entry(*corner).or_insert_with(|| {
                    used.push(*corner);
                    next
                });
                indices.push(new);
            }
        }

        let mut out = primitive.clone();
        let mut attributes = serde_json::Map::new();
        for (name, accessor) in primitive["attributes"].as_object().cloned().unwrap_or_default() {
            let index = accessor.as_u64().ok_or("An attribute has no accessor.")?;
            attributes.insert(name.clone(), json!(self.copy_vertices(index, &used, name == "POSITION")?));
        }
        if let Some(normals) = normals {
            let data: Vec<u8> = used.iter().flat_map(|v| normals[*v as usize].iter().flat_map(|f| f.to_le_bytes())).collect();
            let view = self.push_view(&data, None, Some(ARRAY_BUFFER));
            let accessor = json!({ "bufferView": view, "componentType": FLOAT, "count": used.len(), "type": "VEC3" });
            attributes.insert("NORMAL".to_string(), json!(push(&mut self.json, "accessors", accessor)));
        }
        out["attributes"] = Value::Object(attributes);

        if let Some(targets) = primitive["targets"].as_array().cloned() {
            let mut new_targets = Vec::new();
            for target in targets {
                let mut new_target = serde_json::Map::new();
                for (name, accessor) in target.as_object().cloned().unwrap_or_default() {
                    let index = accessor.as_u64().ok_or("A morph target has no accessor.")?;
                    new_target.insert(name.clone(), json!(self.copy_vertices(index, &used, name == "POSITION")?));
                }
                new_targets.push(Value::Object(new_target));
            }
            out["targets"] = Value::Array(new_targets);
        }

        let data: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let view = self.push_view(&data, None, Some(ELEMENT_ARRAY_BUFFER));
        let accessor = json!({ "bufferView": view, "componentType": UNSIGNED_INT, "count": indices.len(), "type": "SCALAR" });
        out["indices"] = json!(push(&mut self.json, "accessors", accessor));
        Ok(out)
    }

    fn copy_vertices(&mut self, index: u64, used: &[u32], bounds: bool) -> Result<usize, String> {
        let source = self.accessor(index)?;
        let stride = source.element.div_ceil(4) * 4;
        let mut data = Vec::with_capacity(stride * used.len());
        for v in used {
            let at = *v as usize * source.element;
            data.extend_from_slice(source.data.get(at..at + source.element).ok_or("A vertex is missing from its accessor.")?);
            data.resize(data.len() + stride - source.element, 0);
        }
        let view = self.push_view(&data, (stride != source.element).then_some(stride), Some(ARRAY_BUFFER));
        let mut accessor = json!({
            "bufferView": view,
            "componentType": source.json["componentType"],
            "count": used.len(),
            "type": source.json["type"],
        });
        if source.json["normalized"].as_bool() == Some(true) {
            accessor["normalized"] = json!(true);
        }
        if bounds && source.json["componentType"].as_u64() == Some(FLOAT) && source.element == 12 {
            let mut min = [f32::INFINITY; 3];
            let mut max = [f32::NEG_INFINITY; 3];
            for chunk in data.chunks_exact(stride) {
                for axis in 0..3 {
                    let value = f32_at(chunk, axis * 4);
                    min[axis] = min[axis].min(value);
                    max[axis] = max[axis].max(value);
                }
            }
            accessor["min"] = json!(min);
            accessor["max"] = json!(max);
        }
        Ok(push(&mut self.json, "accessors", accessor))
    }

    /// A node that showed a cut mesh shows its first piece; every other piece gets a node
    /// beside it with the same transform and skin, so all of them land where the original was.
    fn replace_nodes(&mut self, replaced: &HashMap<usize, Vec<usize>>) {
        let node_count = self.json["nodes"].as_array().map(|a| a.len()).unwrap_or(0);
        for node in 0..node_count {
            let Some(mesh) = self.json["nodes"][node]["mesh"].as_u64() else { continue };
            let Some(pieces) = replaced.get(&(mesh as usize)) else { continue };
            let original = self.json["nodes"][node].clone();
            let base = original["name"]
                .as_str()
                .or_else(|| self.json["meshes"][mesh as usize]["name"].as_str())
                .map(String::from)
                .unwrap_or_else(|| format!("Mesh{}", mesh + 1));
            self.json["nodes"][node]["mesh"] = json!(pieces[0]);
            self.json["nodes"][node]["name"] = json!(format!("{}_Part1", base));

            let mut siblings = Vec::new();
            for (number, piece) in pieces.iter().enumerate().skip(1) {
                let mut sibling = original.clone();
                let fields = sibling.as_object_mut().unwrap();
                fields.remove("children");
                fields.remove("camera");
                fields.insert("mesh".to_string(), json!(piece));
                fields.insert("name".to_string(), json!(format!("{}_Part{}", base, number + 1)));
                siblings.push(push(&mut self.json, "nodes", sibling));
            }
            self.attach_beside(node, &siblings);
        }
    }

    fn attach_beside(&mut self, node: usize, siblings: &[usize]) {
        let holds = |list: &Value| list.as_array().is_some_and(|a| a.iter().any(|v| v.as_u64() == Some(node as u64)));
        let parents: Vec<usize> = (0..self.json["nodes"].as_array().map(|a| a.len()).unwrap_or(0))
            .filter(|p| holds(&self.json["nodes"][*p]["children"]))
            .collect();
        for parent in &parents {
            if let Some(children) = self.json["nodes"][*parent]["children"].as_array_mut() {
                children.extend(siblings.iter().map(|s| json!(s)));
            }
        }
        if !parents.is_empty() {
            return;
        }
        if let Some(scenes) = self.json["scenes"].as_array_mut() {
            for scene in scenes {
                if holds(&scene["nodes"]) {
                    if let Some(nodes) = scene["nodes"].as_array_mut() {
                        nodes.extend(siblings.iter().map(|s| json!(s)));
                    }
                }
            }
        }
    }

    /// Drops what the cut left unused (the original meshes and their vertex data), so the
    /// file to upload is not twice the size.
    fn compact(&mut self) {
        let mut mesh_map = HashMap::new();
        let meshes = self.json["meshes"].as_array().cloned().unwrap_or_default();
        let mut kept_meshes = Vec::new();
        for node in self.json["nodes"].as_array().cloned().unwrap_or_default() {
            if let Some(mesh) = node["mesh"].as_u64() {
                if !mesh_map.contains_key(&mesh) {
                    mesh_map.insert(mesh, kept_meshes.len() as u64);
                    kept_meshes.push(meshes[mesh as usize].clone());
                }
            }
        }
        if let Some(nodes) = self.json["nodes"].as_array_mut() {
            for node in nodes {
                if let Some(mesh) = node["mesh"].as_u64() {
                    node["mesh"] = json!(mesh_map[&mesh]);
                }
            }
        }
        self.json["meshes"] = Value::Array(kept_meshes);

        let mut accessor_map = Remap::default();
        for mesh in self.json["meshes"].as_array_mut().unwrap() {
            for primitive in mesh["primitives"].as_array_mut().into_iter().flatten() {
                remap_fields(&mut primitive["attributes"], &mut accessor_map);
                remap_field(&mut primitive["indices"], &mut accessor_map);
                for target in primitive["targets"].as_array_mut().into_iter().flatten() {
                    remap_fields(target, &mut accessor_map);
                }
            }
        }
        for skin in self.json["skins"].as_array_mut().into_iter().flatten() {
            remap_field(&mut skin["inverseBindMatrices"], &mut accessor_map);
        }
        for animation in self.json["animations"].as_array_mut().into_iter().flatten() {
            for sampler in animation["samplers"].as_array_mut().into_iter().flatten() {
                remap_field(&mut sampler["input"], &mut accessor_map);
                remap_field(&mut sampler["output"], &mut accessor_map);
            }
        }
        let accessors = self.json["accessors"].as_array().cloned().unwrap_or_default();
        let mut kept_accessors: Vec<Value> = accessor_map.order.iter().map(|old| accessors[*old as usize].clone()).collect();

        let mut view_map = Remap::default();
        for accessor in &mut kept_accessors {
            remap_field(&mut accessor["bufferView"], &mut view_map);
        }
        for image in self.json["images"].as_array_mut().into_iter().flatten() {
            remap_field(&mut image["bufferView"], &mut view_map);
        }
        let views = self.json["bufferViews"].as_array().cloned().unwrap_or_default();
        let mut bin = Vec::new();
        let mut kept_views = Vec::new();
        for old in &view_map.order {
            let mut view = views[*old as usize].clone();
            let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            let length = view["byteLength"].as_u64().unwrap_or(0) as usize;
            pad(&mut bin, 0);
            view["byteOffset"] = json!(bin.len());
            bin.extend_from_slice(&self.bin[start..start + length]);
            kept_views.push(view);
        }
        self.json["accessors"] = Value::Array(kept_accessors);
        self.json["bufferViews"] = Value::Array(kept_views);
        self.bin = bin;
    }

    pub fn write_glb(&mut self, path: &Path) -> Result<(), String> {
        pad(&mut self.bin, 0);
        self.json["buffers"] = json!([{ "byteLength": self.bin.len() }]);
        let mut text = serde_json::to_vec(&self.json).map_err(|e| e.to_string())?;
        pad(&mut text, b' ');
        let total = 12 + 8 + text.len() + 8 + self.bin.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(GLB_MAGIC);
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        out.extend_from_slice(&text);
        out.extend_from_slice(&(self.bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        out.extend_from_slice(&self.bin);
        std::fs::write(path, out).map_err(|e| format!("Could not write {}: {}", path.display(), e))
    }
}

struct Accessor {
    data: Vec<u8>,
    element: usize,
    json: Value,
}

#[derive(Default)]
struct Remap {
    map: HashMap<u64, u64>,
    order: Vec<u64>,
}

fn remap_field(field: &mut Value, remap: &mut Remap) {
    let Some(old) = field.as_u64() else { return };
    let next = remap.order.len() as u64;
    let new = *remap.map.entry(old).or_insert_with(|| {
        remap.order.push(old);
        next
    });
    *field = json!(new);
}

fn remap_fields(fields: &mut Value, remap: &mut Remap) {
    for value in fields.as_object_mut().into_iter().flat_map(|o| o.values_mut()) {
        remap_field(value, remap);
    }
}

fn push(json: &mut Value, key: &str, value: Value) -> usize {
    if !json[key].is_array() {
        json[key] = json!([]);
    }
    let list = json[key].as_array_mut().unwrap();
    list.push(value);
    list.len() - 1
}

fn pad(bytes: &mut Vec<u8>, with: u8) {
    while bytes.len() % 4 != 0 {
        bytes.push(with);
    }
}

fn f32_at(bytes: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn components_of(kind: &str) -> Result<usize, String> {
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

fn component_size(component_type: u64) -> Result<usize, String> {
    Ok(match component_type {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        other => return Err(format!("Unknown component type {}.", other)),
    })
}

fn read_glb(bytes: &[u8]) -> Result<(Value, Option<Vec<u8>>), String> {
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

fn read_uri(uri: &str, folder: &Path) -> Result<Vec<u8>, String> {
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

fn percent_decode(text: &str) -> String {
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

fn image_mime(uri: &str, data: &[u8]) -> &'static str {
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
