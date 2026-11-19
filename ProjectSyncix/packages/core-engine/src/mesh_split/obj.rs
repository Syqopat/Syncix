//! Splitting Wavefront OBJ without Blender.
//!
//! Each object (`o`, or `g` when there is no `o`) is cut on its own. Vertices, UVs and the
//! material library stay as they are; the pieces become objects named `<name>_PartN`.
//! Faces with no normals get normals computed over the whole object first.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use super::bytes::smooth_normals;
use super::partition::{plan_pieces, triangles_in};
use super::MeshReport;

#[derive(Clone, Copy)]
struct Corner {
    v: usize,
    vt: Option<usize>,
    vn: Option<usize>,
}

struct Face {
    corners: Vec<Corner>,
    material: Option<String>,
    smoothing: Option<String>,
}

struct Object {
    name: String,
    faces: Vec<Face>,
    other: Vec<String>,
}

pub fn split_file(input: &Path, output: &Path, limit: u32) -> Result<Vec<MeshReport>, String> {
    let text = std::fs::read_to_string(input).map_err(|e| format!("Could not read {}: {}", input.display(), e))?;
    let (out, reports) = split_text(&text, limit)?;
    std::fs::write(output, out).map_err(|e| format!("Could not write {}: {}", output.display(), e))?;
    Ok(reports)
}

pub fn split_text(text: &str, limit: u32) -> Result<(String, Vec<MeshReport>), String> {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut uvs = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut header = Vec::new();
    let mut objects: Vec<Object> = Vec::new();
    let mut material: Option<String> = None;
    let mut smoothing: Option<String> = None;
    let mut seen_o = false;

    for (number, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let mut parts = line.split_whitespace();
        let Some(keyword) = parts.next() else { continue };
        let rest: Vec<&str> = parts.collect();
        match keyword {
            "v" => positions.push(vec3(&rest).ok_or(format!("Line {}: a broken vertex.", number + 1))?),
            "vt" => uvs.push(rest.join(" ")),
            "vn" => normals.push(vec3(&rest).ok_or(format!("Line {}: a broken normal.", number + 1))?),
            "o" | "g" => {
                if keyword == "o" {
                    seen_o = true;
                }
                if keyword == "o" || !seen_o {
                    let name = if rest.is_empty() { format!("Mesh{}", objects.len() + 1) } else { rest.join("_") };
                    objects.push(Object { name, faces: Vec::new(), other: Vec::new() });
                }
            }
            "usemtl" => material = Some(rest.join(" ")),
            "s" => smoothing = Some(rest.join(" ")),
            "f" => {
                if objects.is_empty() {
                    objects.push(Object { name: "Mesh".to_string(), faces: Vec::new(), other: Vec::new() });
                }
                let mut corners = Vec::new();
                for token in &rest {
                    corners.push(corner(token, positions.len(), uvs.len(), normals.len()).ok_or(format!("Line {}: a broken face.", number + 1))?);
                }
                if corners.len() < 3 {
                    return Err(format!("Line {}: a face needs three corners.", number + 1));
                }
                objects.last_mut().unwrap().faces.push(Face { corners, material: material.clone(), smoothing: smoothing.clone() });
            }
            "mtllib" => header.push(line.to_string()),
            "#" => {}
            _ if keyword.starts_with('#') => {}
            _ => match objects.last_mut() {
                Some(object) => object.other.push(line.to_string()),
                None => header.push(line.to_string()),
            },
        }
    }

    let mut extra_normals: Vec<[f32; 3]> = Vec::new();
    let mut body = String::new();
    let mut reports = Vec::new();
    for object in &mut objects {
        let weights: Vec<u32> = object.faces.iter().map(|f| f.corners.len() as u32 - 2).collect();
        let total: u64 = weights.iter().map(|w| *w as u64).sum();
        let mut report = MeshReport { name: object.name.clone(), triangles: total, parts: vec![total] };
        if total <= limit as u64 {
            write_object(&mut body, &object.name, &object.other, object.faces.iter());
            reports.push(report);
            continue;
        }

        if object.faces.iter().any(|f| f.corners.iter().any(|c| c.vn.is_none())) {
            let triangles = object.faces.iter().flat_map(|f| {
                (1..f.corners.len() - 1).map(move |i| [f.corners[0].v as u32, f.corners[i].v as u32, f.corners[i + 1].v as u32])
            });
            let computed = smooth_normals(&positions, triangles);
            let mut assigned: HashMap<usize, usize> = HashMap::new();
            for face in &mut object.faces {
                for c in &mut face.corners {
                    if c.vn.is_none() {
                        let next = normals.len() + extra_normals.len();
                        let index = *assigned.entry(c.v).or_insert_with(|| {
                            extra_normals.push(computed[c.v]);
                            next
                        });
                        c.vn = Some(index);
                    }
                }
            }
        }

        let centroids: Vec<[f32; 3]> = object
            .faces
            .iter()
            .map(|f| {
                let mut c = [0.0f32; 3];
                for corner in &f.corners {
                    for axis in 0..3 {
                        c[axis] += positions[corner.v][axis] / f.corners.len() as f32;
                    }
                }
                c
            })
            .collect();
        let plan = plan_pieces(&centroids, &weights, limit)?;
        report.parts = triangles_in(&plan, &weights);
        for (number, piece) in plan.iter().enumerate() {
            let mut ordered = piece.clone();
            ordered.sort_unstable();
            let name = format!("{}_Part{}", object.name, number + 1);
            write_object(&mut body, &name, &object.other, ordered.iter().map(|i| &object.faces[*i]));
        }
        reports.push(report);
    }

    let mut out = String::new();
    for line in &header {
        let _ = writeln!(out, "{}", line);
    }
    for p in &positions {
        let _ = writeln!(out, "v {} {} {}", p[0], p[1], p[2]);
    }
    for uv in &uvs {
        let _ = writeln!(out, "vt {}", uv);
    }
    for n in normals.iter().chain(extra_normals.iter()) {
        let _ = writeln!(out, "vn {} {} {}", n[0], n[1], n[2]);
    }
    out.push_str(&body);
    Ok((out, reports))
}

fn write_object<'a>(out: &mut String, name: &str, other: &[String], faces: impl Iterator<Item = &'a Face>) {
    let _ = writeln!(out, "o {}", name);
    for line in other {
        let _ = writeln!(out, "{}", line);
    }
    let mut material: Option<&str> = None;
    let mut smoothing: Option<&str> = None;
    for face in faces {
        if face.material.as_deref() != material {
            material = face.material.as_deref();
            if let Some(m) = material {
                let _ = writeln!(out, "usemtl {}", m);
            }
        }
        if face.smoothing.as_deref() != smoothing {
            smoothing = face.smoothing.as_deref();
            if let Some(s) = smoothing {
                let _ = writeln!(out, "s {}", s);
            }
        }
        out.push('f');
        for c in &face.corners {
            let _ = match (c.vt, c.vn) {
                (Some(t), Some(n)) => write!(out, " {}/{}/{}", c.v + 1, t + 1, n + 1),
                (Some(t), None) => write!(out, " {}/{}", c.v + 1, t + 1),
                (None, Some(n)) => write!(out, " {}//{}", c.v + 1, n + 1),
                (None, None) => write!(out, " {}", c.v + 1),
            };
        }
        out.push('\n');
    }
}

fn vec3(rest: &[&str]) -> Option<[f32; 3]> {
    Some([rest.first()?.parse().ok()?, rest.get(1)?.parse().ok()?, rest.get(2)?.parse().ok()?])
}

fn corner(token: &str, v: usize, vt: usize, vn: usize) -> Option<Corner> {
    let mut fields = token.split('/');
    let index = |text: Option<&str>, count: usize| -> Option<Option<usize>> {
        match text {
            None | Some("") => Some(None),
            Some(t) => {
                let i: i64 = t.parse().ok()?;
                let resolved = if i < 0 { count as i64 + i } else { i - 1 };
                (0..count as i64).contains(&resolved).then_some(Some(resolved as usize))
            }
        }
    };
    Some(Corner {
        v: index(fields.next(), v)??,
        vt: index(fields.next(), vt)?,
        vn: index(fields.next(), vn)?,
    })
}
