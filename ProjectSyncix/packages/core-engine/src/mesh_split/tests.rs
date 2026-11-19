use super::*;
use serde_json::{json, Value};

/// A flat grid of `cells * cells * 2` triangles, optionally skinned to one joint.
fn grid_glb(path: &Path, cells: usize, skinned: bool) {
    let side = cells + 1;
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    for y in 0..side {
        for x in 0..side {
            positions.extend([x as f32, 0.0, y as f32 * 2.0]);
            uvs.extend([x as f32 / cells as f32, y as f32 / cells as f32]);
        }
    }
    let mut indices: Vec<u32> = Vec::new();
    for y in 0..cells {
        for x in 0..cells {
            let a = (y * side + x) as u32;
            let (b, c, d) = (a + 1, a + side as u32, a + side as u32 + 1);
            indices.extend([a, c, b, b, c, d]);
        }
    }
    let vertices = side * side;
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new();
    let mut add = |bytes: Vec<u8>| {
        let offset = bin.len();
        bin.extend(bytes);
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": bin.len() - offset }));
        views.len() - 1
    };
    let floats = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
    let position_view = add(floats(&positions));
    let uv_view = add(floats(&uvs));
    let index_view = add(indices.iter().flat_map(|i| i.to_le_bytes()).collect());
    let mut accessors = vec![
        json!({ "bufferView": position_view, "componentType": 5126, "count": vertices, "type": "VEC3",
                "min": [0.0, 0.0, 0.0], "max": [cells as f32, 0.0, cells as f32 * 2.0] }),
        json!({ "bufferView": uv_view, "componentType": 5126, "count": vertices, "type": "VEC2" }),
        json!({ "bufferView": index_view, "componentType": 5125, "count": indices.len(), "type": "SCALAR" }),
    ];
    let mut attributes = json!({ "POSITION": 0, "TEXCOORD_0": 1 });
    let mut doc = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "name": "Body", "mesh": 0, "translation": [1.0, 2.0, 3.0] }],
        "materials": [{ "name": "Skin" }],
    });
    if skinned {
        let joints_view = add(vec![0u8; vertices * 4]);
        let weights_view = add(floats(&[1.0, 0.0, 0.0, 0.0].repeat(vertices)));
        let identity: Vec<f32> = vec![1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let ibm_view = add(floats(&identity));
        accessors.push(json!({ "bufferView": joints_view, "componentType": 5121, "count": vertices, "type": "VEC4" }));
        accessors.push(json!({ "bufferView": weights_view, "componentType": 5126, "count": vertices, "type": "VEC4" }));
        accessors.push(json!({ "bufferView": ibm_view, "componentType": 5126, "count": 1, "type": "MAT4" }));
        attributes["JOINTS_0"] = json!(3);
        attributes["WEIGHTS_0"] = json!(4);
        doc["nodes"] = json!([
            { "name": "Root", "children": [1, 2] },
            { "name": "Body", "mesh": 0, "skin": 0 },
            { "name": "Bone" }
        ]);
        doc["skins"] = json!([{ "joints": [2], "inverseBindMatrices": 5 }]);
    }
    doc["meshes"] = json!([{ "name": "Body", "primitives": [{ "attributes": attributes, "indices": 2, "material": 0 }] }]);
    doc["accessors"] = Value::Array(accessors);
    doc["bufferViews"] = Value::Array(views);
    doc["buffers"] = json!([{ "byteLength": bin.len() }]);

    let mut text = serde_json::to_vec(&doc).unwrap();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let total = 12 + 8 + text.len() + 8 + bin.len();
    let mut out = Vec::new();
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(0x4E4F_534Au32.to_le_bytes());
    out.extend(text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004E_4942u32.to_le_bytes());
    out.extend(bin);
    std::fs::write(path, out).unwrap();
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("syncix-mesh-{}-{}", name, uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn read_json(path: &Path) -> Value {
    let bytes = std::fs::read(path).unwrap();
    let length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&bytes[20..20 + length]).unwrap()
}

#[test]
fn a_big_glb_is_cut_under_the_limit_and_keeps_every_triangle() {
    let dir = scratch("glb");
    let (input, output) = (dir.join("grid.glb"), dir.join("grid_split.glb"));
    grid_glb(&input, 120, false);

    let result = split(&input, &output, 10_000).unwrap();
    assert!(!result.by_blender);
    let body = &result.meshes[0];
    assert_eq!(body.triangles, 28_800);
    assert_eq!(body.parts.len(), 3);
    assert!(body.parts.iter().all(|t| *t <= 10_000));

    let again = survey(&output).unwrap();
    assert_eq!(again.len(), 3);
    assert_eq!(again.iter().map(|m| m.triangles).sum::<u64>(), 28_800);
    assert!(again.iter().all(|m| m.triangles <= 10_000));

    let doc = read_json(&output);
    let nodes = doc["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 3);
    assert!(nodes.iter().all(|n| n["translation"] == json!([1.0, 2.0, 3.0])));
    assert_eq!(doc["scenes"][0]["nodes"].as_array().unwrap().len(), 3);
    let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
    for mesh in doc["meshes"].as_array().unwrap() {
        let primitive = &mesh["primitives"][0];
        assert!(primitive["attributes"].get("NORMAL").is_some(), "normals are computed before the cut");
        assert!(primitive["attributes"].get("TEXCOORD_0").is_some());
        assert_eq!(primitive["material"], json!(0));
        let position = &doc["accessors"][primitive["attributes"]["POSITION"].as_u64().unwrap() as usize];
        for axis in 0..3 {
            low[axis] = low[axis].min(position["min"][axis].as_f64().unwrap());
            high[axis] = high[axis].max(position["max"][axis].as_f64().unwrap());
        }
    }
    assert_eq!(low, [0.0, 0.0, 0.0]);
    assert_eq!(high, [120.0, 0.0, 240.0]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_rigged_glb_keeps_its_skin_on_every_piece() {
    let dir = scratch("rig");
    let (input, output) = (dir.join("rig.glb"), dir.join("rig_split.glb"));
    grid_glb(&input, 120, true);

    split(&input, &output, 10_000).unwrap();
    let doc = read_json(&output);
    let pieces: Vec<&Value> = doc["nodes"].as_array().unwrap().iter().filter(|n| n.get("mesh").is_some()).collect();
    assert_eq!(pieces.len(), 3);
    assert!(pieces.iter().all(|n| n["skin"] == json!(0)));
    assert_eq!(doc["nodes"][0]["children"].as_array().unwrap().len(), 4);
    assert!(doc["skins"][0]["inverseBindMatrices"].is_u64());
    for mesh in doc["meshes"].as_array().unwrap() {
        let attributes = &mesh["primitives"][0]["attributes"];
        assert!(attributes.get("JOINTS_0").is_some() && attributes.get("WEIGHTS_0").is_some());
        let joints = &doc["accessors"][attributes["JOINTS_0"].as_u64().unwrap() as usize];
        assert_eq!(joints["componentType"], json!(5121));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_cut_file_is_smaller_than_twice_the_original() {
    let dir = scratch("size");
    let (input, output) = (dir.join("grid.glb"), dir.join("grid_split.glb"));
    grid_glb(&input, 120, false);
    split(&input, &output, 10_000).unwrap();
    let (before, after) = (std::fs::metadata(&input).unwrap().len(), std::fs::metadata(&output).unwrap().len());
    assert!(after < before * 2, "{} -> {}", before, after);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_small_model_is_written_as_it_is() {
    let dir = scratch("small");
    let (input, output) = (dir.join("grid.glb"), dir.join("grid_split.glb"));
    grid_glb(&input, 10, false);
    let result = split(&input, &output, 10_000).unwrap();
    assert!(!result.meshes[0].was_cut());
    assert_eq!(survey(&output).unwrap()[0].triangles, 200);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_obj_is_cut_by_object_with_normals_and_materials() {
    let mut text = String::from("mtllib grid.mtl\no Small\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\no Big\nusemtl Stone\n");
    let side = 41;
    for y in 0..side {
        for x in 0..side {
            text.push_str(&format!("v {} {} 0\n", x, y));
        }
    }
    for y in 0..side - 1 {
        for x in 0..side - 1 {
            let a = 4 + y * side + x;
            text.push_str(&format!("f {} {} {} {}\n", a, a + 1, a + side + 1, a + side));
        }
    }
    let (out, reports) = obj::split_text(&text, 1_000).unwrap();
    assert_eq!(reports[0].parts, vec![1]);
    assert_eq!(reports[1].triangles, 3_200);
    assert_eq!(reports[1].parts.len(), 4);
    assert!(out.starts_with("mtllib grid.mtl\n"));
    assert_eq!(out.matches("usemtl Stone").count(), 4);
    assert!(out.contains("o Big_Part4") && out.contains("o Small\n"));
    assert!(out.contains("vn "));

    let (_, again) = obj::split_text(&out, u32::MAX).unwrap();
    assert_eq!(again.iter().map(|m| m.triangles).sum::<u64>(), 3_201);
    assert!(again.iter().all(|m| m.triangles <= 1_000));
}

#[test]
fn a_file_that_is_not_a_model_is_refused() {
    assert!(split(Path::new("a.png"), Path::new("b.png"), 10).is_err());
    assert!(!is_model(Path::new("a.png")));
    assert!(is_model(Path::new("A.GLB")));
    assert_eq!(default_output(Path::new("x/snail.gltf")), PathBuf::from("x/snail_split.glb"));
}
