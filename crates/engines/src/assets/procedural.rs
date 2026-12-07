//! Deterministic, offline game assets made by first-party code.
//!
//! This module makes repeatable patterned PNG textures and basic primitive GLB meshes. It does
//! not call a model, a server or a network service and does not download model weights.
//!
//! The binary glTF container and mesh/accessor layout follow glTF 2.0:
//! https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html

use super::{AssetProvider, AssetRequest, Generated, Shape};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use craft_anything_evidence::{ErrorCode, ToolError};
use png::{BitDepth, ColorType, Compression, Encoder};
use serde_json::json;
use sha2::{Digest, Sha256};

/// Provider id stored in the image catalogue.
pub const ID: &str = "procedural";
/// Model id selected in Settings to generate built-in textures.
pub const MODEL_ID: &str = "procedural-textures";

/// No key, model weights, network request or GPU is needed.
#[derive(Debug, Default)]
pub struct Procedural;

impl AssetProvider for Procedural {
    fn id(&self) -> &'static str {
        ID
    }

    fn name(&self) -> &'static str {
        "Built-in procedural generator"
    }

    fn needs_key(&self) -> bool {
        false
    }

    fn generate(&self, _key: &str, req: &AssetRequest) -> Result<Generated, ToolError> {
        let AssetRequest::Image { prompt, shape, .. } = req else {
            return Err(ToolError::new(ErrorCode::NotSupported, "The procedural image provider makes PNG textures, not 3D models.")
                .with_remediation("Use the primitive option of the 3D asset tool for basic offline geometry, or choose Tripo for image-to-3D."));
        };
        let bytes = texture_png(prompt, *shape)?;
        let url = format!("data:image/png;base64,{}", STANDARD.encode(&bytes));
        Ok(Generated { url, bytes, cost_usd: 0.0 })
    }
}

#[derive(Debug, Clone, Copy)]
enum Pattern {
    Checker,
    Grid,
    Stripes,
    Dots,
    Gradient,
    Brick,
    Wood,
    Stone,
    Water,
}

#[derive(Debug, Clone, Copy)]
struct Colour([u8; 3]);

fn parse_colour(value: &str) -> Option<Colour> {
    let value = value.strip_prefix('#')?;
    if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(Colour([
        u8::from_str_radix(&value[0..2], 16).ok()?,
        u8::from_str_radix(&value[2..4], 16).ok()?,
        u8::from_str_radix(&value[4..6], 16).ok()?,
    ]))
}

fn parse_pattern(prompt: &str) -> Result<Pattern, ToolError> {
    let text = prompt.to_ascii_lowercase();
    if text.contains("checker") || text.contains("chessboard") {
        Ok(Pattern::Checker)
    } else if text.contains("grid") {
        Ok(Pattern::Grid)
    } else if text.contains("stripe") {
        Ok(Pattern::Stripes)
    } else if text.contains("dot") || text.contains("polka") {
        Ok(Pattern::Dots)
    } else if text.contains("gradient") || text.contains("sky") {
        Ok(Pattern::Gradient)
    } else if text.contains("brick") {
        Ok(Pattern::Brick)
    } else if text.contains("wood") || text.contains("timber") {
        Ok(Pattern::Wood)
    } else if text.contains("water") || text.contains("wave") {
        Ok(Pattern::Water)
    } else if text.contains("stone") || text.contains("concrete") || text.contains("rock") || text.contains("noise") {
        Ok(Pattern::Stone)
    } else {
        Err(ToolError::invalid("the built-in texture generator needs a supported pattern or material keyword")
            .with_remediation("Use checkerboard, grid, stripes, dots, gradient, brick, wood, stone, water or sky. Add up to two #RRGGBB colours."));
    }
}

fn default_palette(pattern: Pattern) -> (Colour, Colour) {
    match pattern {
        Pattern::Checker => (Colour([28, 36, 52]), Colour([224, 231, 240])),
        Pattern::Grid => (Colour([28, 39, 51]), Colour([81, 111, 135])),
        Pattern::Stripes => (Colour([27, 38, 59]), Colour([85, 111, 150])),
        Pattern::Dots => (Colour([18, 31, 48]), Colour([69, 183, 196])),
        Pattern::Gradient => (Colour([14, 30, 62]), Colour([61, 151, 196])),
        Pattern::Brick => (Colour([105, 51, 40]), Colour([205, 161, 136])),
        Pattern::Wood => (Colour([76, 43, 25]), Colour([201, 151, 91])),
        Pattern::Stone => (Colour([48, 55, 61]), Colour([155, 160, 160])),
        Pattern::Water => (Colour([5, 45, 77]), Colour([42, 157, 180])),
    }
}

fn palette(prompt: &str, pattern: Pattern) -> (Colour, Colour) {
    let mut colours = prompt.split_whitespace().filter_map(parse_colour);
    let first = colours.next();
    let second = colours.next();
    let defaults = default_palette(pattern);
    match (first, second) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, defaults.1),
        _ => defaults,
    }
}

fn cell_size(prompt: &str) -> u32 {
    let text = prompt.to_ascii_lowercase();
    for marker in ["cell", "scale", "tile"] {
        if let Some(start) = text.find(marker) {
            let digits: String = text[start + marker.len()..]
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(value) = digits.parse::<u32>() {
                return value.clamp(8, 256);
            }
        }
    }
    64
}

fn texture_png(prompt: &str, shape: Shape) -> Result<Vec<u8>, ToolError> {
    let prompt = prompt.trim();
    if prompt.is_empty() || prompt.len() > 2000 {
        return Err(ToolError::invalid("prompt must be 1..=2000 characters"));
    }
    let pattern = parse_pattern(prompt)?;
    let (first, second) = palette(prompt, pattern);
    let (width, height) = match shape {
        Shape::Square => (1024, 1024),
        Shape::Wide => (1024, 576),
        Shape::Tall => (576, 1024),
    };
    let digest = Sha256::digest(prompt.as_bytes());
    let seed = u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8]));
    let pixels = render(pattern, first, second, width, height, cell_size(prompt), seed);
    let mut bytes = Vec::new();
    {
        let mut encoder = Encoder::new(&mut bytes, width, height);
        encoder.set_color(ColorType::Rgb);
        encoder.set_depth(BitDepth::Eight);
        encoder.set_compression(Compression::Fast);
        let mut writer = encoder.write_header()
            .map_err(|e| ToolError::new(ErrorCode::ProgramFailed, format!("couldn't write the procedural PNG header: {e}")))?;
        writer.write_image_data(&pixels)
            .map_err(|e| ToolError::new(ErrorCode::ProgramFailed, format!("couldn't encode the procedural PNG: {e}")))?;
    }
    Ok(bytes)
}

fn render(pattern: Pattern, first: Colour, second: Colour, width: u32, height: u32, cell: u32, seed: u64) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    for y in 0..height {
        for x in 0..width {
            let amount = sample(pattern, x, y, width, height, cell, seed).clamp(0.0, 1.0);
            for channel in 0..3 {
                let a = first.0[channel] as f32;
                let b = second.0[channel] as f32;
                pixels.push((a + (b - a) * amount).round() as u8);
            }
        }
    }
    pixels
}

fn sample(pattern: Pattern, x: u32, y: u32, width: u32, height: u32, cell: u32, seed: u64) -> f32 {
    let cell = cell.max(8);
    let xf = x as f32 / width as f32;
    let yf = y as f32 / height as f32;
    match pattern {
        Pattern::Checker => if (x / cell + y / cell) % 2 == 0 { 0.08 } else { 0.92 },
        Pattern::Grid => if x % cell < 4 || y % cell < 4 { 0.92 } else { 0.10 },
        Pattern::Stripes => if ((x + y) / cell) % 2 == 0 { 0.12 } else { 0.88 },
        Pattern::Dots => {
            let radius = (cell / 5).max(2) as i64;
            let local_x = (x % cell) as i64 - (cell / 2) as i64;
            let local_y = (y % cell) as i64 - (cell / 2) as i64;
            if local_x * local_x + local_y * local_y <= radius * radius { 0.94 } else { 0.08 }
        }
        Pattern::Gradient => xf,
        Pattern::Brick => {
            let row = y / cell;
            let offset = if row % 2 == 0 { 0 } else { cell };
            if y % cell < 4 || (x + offset) % (cell * 2) < 4 {
                0.88
            } else {
                0.18 + value_noise(x, y, width, height, 12, seed) * 0.12
            }
        }
        Pattern::Wood => {
            let grain = (xf * std::f32::consts::TAU * 13.0 + (yf * std::f32::consts::TAU * 3.0).sin() * 0.8).sin();
            let rings = (xf * std::f32::consts::TAU * 3.0 + yf * std::f32::consts::TAU * 5.0).sin();
            let variation = value_noise(x, y, width, height, 10, seed) - 0.5;
            (0.48 + grain * 0.24 + rings * 0.08 + variation * 0.20).clamp(0.0, 1.0)
        }
        Pattern::Stone => {
            let broad = value_noise(x, y, width, height, 5, seed);
            let medium = value_noise(x, y, width, height, 13, seed ^ 0x9e37_79b9);
            let fine = value_noise(x, y, width, height, 31, seed ^ 0x517c_c1b7);
            (broad * 0.52 + medium * 0.31 + fine * 0.17).clamp(0.0, 1.0)
        }
        Pattern::Water => {
            let variation = value_noise(x, y, width, height, 9, seed) - 0.5;
            let wave = (std::f32::consts::TAU * (xf * 5.0 + yf * 3.0) + variation * 2.1).sin();
            (0.5 + wave * 0.38 + variation * 0.18).clamp(0.0, 1.0)
        }
    }
}

fn smooth(value: f32) -> f32 {
    value * value * (3.0 - 2.0 * value)
}

fn lattice(x: u32, y: u32, seed: u64) -> f32 {
    let mut value = seed
        ^ (x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (y as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^= value >> 31;
    (value >> 40) as f32 / 16_777_215.0
}

/// Periodic value noise samples the same lattice on opposite edges.
fn value_noise(x: u32, y: u32, width: u32, height: u32, grid: u32, seed: u64) -> f32 {
    let gx = grid.max(1);
    let gy = ((grid as u64 * height as u64) / width.max(1) as u64).max(1) as u32;
    let fx = x as f32 / width as f32 * gx as f32;
    let fy = y as f32 / height as f32 * gy as f32;
    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let tx = smooth(fx - x0 as f32);
    let ty = smooth(fy - y0 as f32);
    let x1 = (x0 + 1) % gx;
    let y1 = (y0 + 1) % gy;
    let a = lattice(x0 % gx, y0 % gy, seed);
    let b = lattice(x1, y0 % gy, seed);
    let c = lattice(x0 % gx, y1, seed);
    let d = lattice(x1, y1, seed);
    let top = a + (b - a) * tx;
    let bottom = c + (d - c) * tx;
    top + (bottom - top) * ty
}

#[derive(Default)]
struct Mesh {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    indices: Vec<u16>,
}

impl Mesh {
    fn vertex(&mut self, position: [f32; 3], normal: [f32; 3]) -> u16 {
        let index = self.positions.len() as u16;
        self.positions.push(position);
        self.normals.push(normalize(normal));
        index
    }

    fn triangle(&mut self, a: u16, b: u16, c: u16) {
        self.indices.extend_from_slice(&[a, b, c]);
    }

    fn quad(&mut self, points: [[f32; 3]; 4], normal: [f32; 3]) {
        let base = self.positions.len() as u16;
        for point in points {
            self.vertex(point, normal);
        }
        self.triangle(base, base + 1, base + 2);
        self.triangle(base, base + 2, base + 3);
    }
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length <= f32::EPSILON { [0.0, 1.0, 0.0] } else { [v[0] / length, v[1] / length, v[2] / length] }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn box_mesh(mesh: &mut Mesh, size: [f32; 3]) {
    let [x, y, z] = [size[0] / 2.0, size[1] / 2.0, size[2] / 2.0];
    mesh.quad([[-x, -y, z], [x, -y, z], [x, y, z], [-x, y, z]], [0.0, 0.0, 1.0]);
    mesh.quad([[x, -y, -z], [-x, -y, -z], [-x, y, -z], [x, y, -z]], [0.0, 0.0, -1.0]);
    mesh.quad([[x, -y, z], [x, -y, -z], [x, y, -z], [x, y, z]], [1.0, 0.0, 0.0]);
    mesh.quad([[-x, -y, -z], [-x, -y, z], [-x, y, z], [-x, y, -z]], [-1.0, 0.0, 0.0]);
    mesh.quad([[-x, y, z], [x, y, z], [x, y, -z], [-x, y, -z]], [0.0, 1.0, 0.0]);
    mesh.quad([[-x, -y, -z], [x, -y, -z], [x, -y, z], [-x, -y, z]], [0.0, -1.0, 0.0]);
}

fn plane_mesh(mesh: &mut Mesh, size: [f32; 3]) {
    let x = size[0] / 2.0;
    let z = size[2] / 2.0;
    mesh.quad([[-x, 0.0, z], [x, 0.0, z], [x, 0.0, -z], [-x, 0.0, -z]], [0.0, 1.0, 0.0]);
}

fn cap(mesh: &mut Mesh, size: [f32; 3], segments: u32, top: bool) {
    let [rx, ry, rz] = [size[0] / 2.0, size[1] / 2.0, size[2] / 2.0];
    let normal = if top { [0.0, 1.0, 0.0] } else { [0.0, -1.0, 0.0] };
    let center = mesh.vertex([0.0, if top { ry } else { -ry }, 0.0], normal);
    let mut ring = Vec::with_capacity(segments as usize);
    for i in 0..segments {
        let angle = std::f32::consts::TAU * i as f32 / segments as f32;
        ring.push(mesh.vertex([angle.cos() * rx, if top { ry } else { -ry }, angle.sin() * rz], normal));
    }
    for i in 0..segments as usize {
        let next = (i + 1) % segments as usize;
        if top {
            mesh.triangle(center, ring[next], ring[i]);
        } else {
            mesh.triangle(center, ring[i], ring[next]);
        }
    }
}

fn cylinder_mesh(mesh: &mut Mesh, size: [f32; 3], segments: u32) {
    let [rx, ry, rz] = [size[0] / 2.0, size[1] / 2.0, size[2] / 2.0];
    let mut bottom = Vec::with_capacity(segments as usize);
    let mut top = Vec::with_capacity(segments as usize);
    for i in 0..segments {
        let angle = std::f32::consts::TAU * i as f32 / segments as f32;
        let normal = [angle.cos(), 0.0, angle.sin()];
        bottom.push(mesh.vertex([angle.cos() * rx, -ry, angle.sin() * rz], normal));
        top.push(mesh.vertex([angle.cos() * rx, ry, angle.sin() * rz], normal));
    }
    for i in 0..segments as usize {
        let next = (i + 1) % segments as usize;
        mesh.triangle(bottom[i], top[i], top[next]);
        mesh.triangle(bottom[i], top[next], bottom[next]);
    }
    cap(mesh, size, segments, false);
    cap(mesh, size, segments, true);
}

fn cone_mesh(mesh: &mut Mesh, size: [f32; 3], segments: u32) {
    let [rx, ry, rz] = [size[0] / 2.0, size[1] / 2.0, size[2] / 2.0];
    let tip = [0.0, ry, 0.0];
    for i in 0..segments {
        let a = std::f32::consts::TAU * i as f32 / segments as f32;
        let b = std::f32::consts::TAU * (i + 1) as f32 / segments as f32;
        let lower_a = [a.cos() * rx, -ry, a.sin() * rz];
        let lower_b = [b.cos() * rx, -ry, b.sin() * rz];
        let normal = normalize(cross(sub(tip, lower_a), sub(lower_b, lower_a)));
        let first = mesh.vertex(lower_a, normal);
        let apex = mesh.vertex(tip, normal);
        let second = mesh.vertex(lower_b, normal);
        mesh.triangle(first, apex, second);
    }
    cap(mesh, size, segments, false);
}

fn sphere_mesh(mesh: &mut Mesh, size: [f32; 3], segments: u32) {
    let [rx, ry, rz] = [size[0] / 2.0, size[1] / 2.0, size[2] / 2.0];
    let rings = (segments / 2).max(4);
    for lat in 0..=rings {
        let phi = std::f32::consts::PI * lat as f32 / rings as f32;
        for lon in 0..=segments {
            let theta = std::f32::consts::TAU * lon as f32 / segments as f32;
            let position = [rx * phi.sin() * theta.cos(), ry * phi.cos(), rz * phi.sin() * theta.sin()];
            let normal = normalize([position[0] / (rx * rx), position[1] / (ry * ry), position[2] / (rz * rz)]);
            mesh.vertex(position, normal);
        }
    }
    let row = segments + 1;
    for lat in 0..rings {
        for lon in 0..segments {
            let a = (lat * row + lon) as u16;
            let b = ((lat + 1) * row + lon) as u16;
            let c = a + 1;
            let d = b + 1;
            mesh.triangle(a, c, b);
            mesh.triangle(b, c, d);
        }
    }
}

fn glb(mesh: Mesh, colour: Colour) -> Result<Vec<u8>, ToolError> {
    if mesh.positions.is_empty() || mesh.indices.is_empty() || mesh.positions.len() != mesh.normals.len() {
        return Err(ToolError::new(ErrorCode::GarbledOutput, "the procedural mesh has no usable triangles"));
    }
    let mut binary = Vec::new();
    for position in &mesh.positions {
        for value in position {
            binary.extend_from_slice(&value.to_le_bytes());
        }
    }
    let positions_len = binary.len();
    for normal in &mesh.normals {
        for value in normal {
            binary.extend_from_slice(&value.to_le_bytes());
        }
    }
    let normals_len = binary.len() - positions_len;
    let indices_offset = binary.len();
    for index in &mesh.indices {
        binary.extend_from_slice(&index.to_le_bytes());
    }
    let indices_len = binary.len() - indices_offset;
    while binary.len() % 4 != 0 {
        binary.push(0);
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for position in &mesh.positions {
        for axis in 0..3 {
            min[axis] = min[axis].min(position[axis]);
            max[axis] = max[axis].max(position[axis]);
        }
    }
    let rgba = colour.0.map(|channel| channel as f32 / 255.0);
    let document = json!({
        "asset": {"version": "2.0", "generator": "Craft Anything procedural assets"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1}, "indices": 2, "material": 0, "mode": 4}]}],
        "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [rgba[0], rgba[1], rgba[2], 1.0], "metallicFactor": 0.0, "roughnessFactor": 0.85}}],
        "buffers": [{"byteLength": binary.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": positions_len, "target": 34962},
            {"buffer": 0, "byteOffset": positions_len, "byteLength": normals_len, "target": 34962},
            {"buffer": 0, "byteOffset": indices_offset, "byteLength": indices_len, "target": 34963}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": mesh.positions.len(), "type": "VEC3", "min": min, "max": max},
            {"bufferView": 1, "componentType": 5126, "count": mesh.normals.len(), "type": "VEC3"},
            {"bufferView": 2, "componentType": 5123, "count": mesh.indices.len(), "type": "SCALAR"}
        ]
    });
    let mut json_bytes = serde_json::to_vec(&document)
        .map_err(|e| ToolError::new(ErrorCode::ProgramFailed, format!("couldn't write the procedural GLB description: {e}")))?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total = 12usize + 8 + json_bytes.len() + 8 + binary.len();
    let total = u32::try_from(total).map_err(|_| ToolError::new(ErrorCode::OverLimit, "the procedural GLB is too large"))?;
    let json_len = u32::try_from(json_bytes.len()).map_err(|_| ToolError::new(ErrorCode::OverLimit, "the procedural GLB description is too large"))?;
    let binary_len = u32::try_from(binary.len()).map_err(|_| ToolError::new(ErrorCode::OverLimit, "the procedural GLB mesh is too large"))?;
    let mut output = Vec::with_capacity(total as usize);
    output.extend_from_slice(b"glTF");
    output.extend_from_slice(&2u32.to_le_bytes());
    output.extend_from_slice(&total.to_le_bytes());
    output.extend_from_slice(&json_len.to_le_bytes());
    output.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    output.extend_from_slice(&json_bytes);
    output.extend_from_slice(&binary_len.to_le_bytes());
    output.extend_from_slice(&0x004E4942u32.to_le_bytes());
    output.extend_from_slice(&binary);
    Ok(output)
}

/// Generate a single primitive GLB. Sizes are full axis lengths in engine-neutral units.
pub fn model_glb(shape: &str, size: [f32; 3], colour: Option<&str>, segments: u32) -> Result<Generated, ToolError> {
    if size.iter().any(|value| !value.is_finite() || *value <= 0.0 || *value > 1000.0) {
        return Err(ToolError::invalid("primitive size values must be finite and between 0 and 1000"));
    }
    if !(8..=64).contains(&segments) {
        return Err(ToolError::invalid("primitive segments must be between 8 and 64"));
    }
    let colour = match colour {
        Some(value) => parse_colour(value).ok_or_else(|| ToolError::invalid("primitive colour must be #RRGGBB"))?,
        None => Colour([154, 164, 177]),
    };
    let mut mesh = Mesh::default();
    match shape.trim().to_ascii_lowercase().as_str() {
        "box" | "cube" => box_mesh(&mut mesh, size),
        "plane" => plane_mesh(&mut mesh, size),
        "cylinder" => cylinder_mesh(&mut mesh, size, segments),
        "cone" => cone_mesh(&mut mesh, size, segments),
        "sphere" => sphere_mesh(&mut mesh, size, segments),
        _ => return Err(ToolError::invalid("primitive shape must be box, cube, plane, cylinder, cone or sphere")),
    }
    let bytes = glb(mesh, colour)?;
    Ok(Generated { url: String::new(), bytes, cost_usd: 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::Catalogue;
    use std::io::Cursor;

    #[test]
    fn procedural_png_is_deterministic_and_decodes_to_the_requested_dimensions() {
        let model = Catalogue::built_in().image_model(Some(MODEL_ID)).unwrap();
        let req = AssetRequest::Image {
            model,
            prompt: "checkerboard texture #142536 #eeddcc cell=32",
            shape: Shape::Wide,
        };
        let first = Procedural.generate("", &req).unwrap();
        let second = Procedural.generate("", &req).unwrap();
        assert_eq!(first.bytes, second.bytes);
        assert_eq!(first.cost_usd, 0.0);
        assert!(first.url.starts_with("data:image/png;base64,"));
        assert!(first.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoder = png::Decoder::new(Cursor::new(first.bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((info.width, info.height), (1024, 576));
        assert_eq!(info.color_type, ColorType::Rgb);
    }

    #[test]
    fn all_supported_texture_families_render_and_unknown_descriptions_fail() {
        for prompt in [
            "checkerboard", "grid texture", "diagonal stripes", "polka dots", "blue gradient",
            "brick wall", "wood grain", "stone concrete", "water waves",
        ] {
            let bytes = texture_png(prompt, Shape::Square).unwrap();
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "{prompt}");
        }
        assert_eq!(texture_png("a photorealistic dragon", Shape::Square).unwrap_err().code, ErrorCode::BadInput);
    }

    #[test]
    fn primitive_glbs_have_consistent_binary_container_and_mesh_accessors() {
        for shape in ["box", "plane", "cylinder", "cone", "sphere"] {
            let made = model_glb(shape, [2.0, 1.5, 3.0], Some("#bb6633"), 16).unwrap();
            assert_eq!(&made.bytes[..4], b"glTF", "{shape}");
            assert_eq!(u32::from_le_bytes(made.bytes[4..8].try_into().unwrap()), 2, "{shape}");
            assert_eq!(u32::from_le_bytes(made.bytes[8..12].try_into().unwrap()) as usize, made.bytes.len(), "{shape}");
            let json_len = u32::from_le_bytes(made.bytes[12..16].try_into().unwrap()) as usize;
            assert_eq!(u32::from_le_bytes(made.bytes[16..20].try_into().unwrap()), 0x4E4F534A);
            let document: serde_json::Value = serde_json::from_slice(&made.bytes[20..20 + json_len]).unwrap();
            assert_eq!(document["asset"]["version"], "2.0");
            assert!(document["accessors"][2]["count"].as_u64().unwrap() > 0);
            assert_eq!(made.cost_usd, 0.0);
        }
    }

    #[test]
    fn invalid_primitive_options_and_unknown_shapes_are_rejected() {
        assert!(model_glb("box", [0.0, 1.0, 1.0], None, 16).is_err());
        assert!(model_glb("sphere", [1.0, f32::NAN, 1.0], None, 16).is_err());
        assert!(model_glb("cone", [1.0, 1.0, 1.0], None, 7).is_err());
        assert!(model_glb("box", [1.0, 1.0, 1.0], Some("red"), 16).is_err());
        assert!(model_glb("dragon", [1.0, 1.0, 1.0], None, 16).is_err());
    }
}
