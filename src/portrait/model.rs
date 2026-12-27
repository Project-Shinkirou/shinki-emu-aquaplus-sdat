use super::{raster, Atlas, Clip};
use crate::{graphics::H, invalid, take};
use std::{collections::HashMap, io::Result};

fn int(bytes: &[u8], offset: usize) -> usize {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize
}

fn float(bytes: &[u8], offset: usize) -> f32 {
    f32::from_bits(int(bytes, offset) as u32)
}

// MOTI pads to the *next* 16-byte boundary even for aligned buffers.
fn array<'a>(src: &mut &'a [u8], width: usize, optional: bool) -> Result<&'a [u8]> {
    let len = int(take(src, 16)?, 0)
        .checked_mul(width)
        .ok_or_else(invalid)?;
    let data = take(src, len)?;
    if len != 0 || !optional {
        take(src, 16 - len % 16)?;
    }
    Ok(data)
}

#[derive(Clone, Copy)]
pub(super) struct Region {
    pub bounds: [f32; 4],
    pub uv: [f32; 4],
}

pub(super) struct Mesh {
    pub(super) points: Vec<[f32; 2]>,
    pub(super) triangles: Vec<[u16; 3]>,
}

impl Mesh {
    fn read(src: &mut &[u8]) -> Result<Self> {
        let header = take(src, 96)?;
        let points: Vec<_> = array(src, 8, false)?
            .as_chunks::<8>()
            .0
            .iter()
            .map(|v| [float(v, 0), float(v, 4)])
            .collect();
        array(src, 2, true)?;
        let indices = array(src, 2, true)?;
        if indices.len() % 6 != 0 {
            return Err(invalid());
        }
        let mut triangles = Vec::with_capacity(indices.len() / 6);
        for tri in indices.as_chunks::<6>().0 {
            let ids = [0, 2, 4].map(|i| u16::from_be_bytes([tri[i], tri[i + 1]]));
            if ids.iter().any(|&i| i as usize >= points.len()) {
                return Err(invalid());
            }
            triangles.push(ids);
        }
        let extra = int(header, 16);
        take(src, 32)?;
        if extra != 0 {
            take(src, 4 * (extra * 4 / 16 + 1) * 16)?;
        }
        take(src, 224)?;
        Ok(Self { points, triangles })
    }
}

struct Handle {
    groups: usize,
    origin: [f32; 2],
    delta: [f32; 2],
    radius: [f32; 2],
    rotation: (f32, f32),
}

struct Influence {
    channel: usize,
    offsets: Vec<[f32; 2]>,
}

struct Surface {
    mesh: usize,
    group: usize,
    positions: Vec<[f32; 2]>,
    influences: Vec<Influence>,
}

impl Surface {
    fn new(mesh: usize, group: usize, points: &[[f32; 2]], controls: &[Vec<Handle>]) -> Self {
        let mut influences = Vec::new();
        for (channel, handles) in controls.iter().enumerate() {
            if !handles.iter().any(|h| h.groups & group != 0) {
                continue;
            }
            // Cache each handle's elliptical falloff in rest space. The clip
            // then only needs a weighted sum of displacements per vertex.
            let mut offsets = Vec::with_capacity(points.len());
            for &[x, y] in points {
                let (mut dx, mut dy, mut sum) = (0.0, 0.0, 0.0f32);
                for h in handles.iter().filter(|h| h.groups & group != 0) {
                    let (s, c) = h.rotation;
                    let (u, v) = (x - h.origin[0], y - h.origin[1]);
                    let a = (u * c + v * s) / h.radius[0];
                    let b = (v * c - u * s) / h.radius[1];
                    let weight = (1.0 - a * a - b * b).max(0.0);
                    dx += weight * h.delta[0];
                    dy += weight * h.delta[1];
                    sum += weight;
                }
                offsets.push([dx / sum.max(1.0), dy / sum.max(1.0)]);
            }
            influences.push(Influence { channel, offsets });
        }
        Self {
            mesh,
            group,
            positions: vec![[0.0; 2]; points.len()],
            influences,
        }
    }
}

struct Layer {
    id: u32,
    surface: usize,
    index: usize,
    region: Region,
    shade: bool,
    opacity: f32,
    eye: Option<usize>,
}

pub(super) struct Model {
    height: f32,
    count: usize,
    meshes: Vec<Mesh>,
    surfaces: Vec<Surface>,
    layers: Vec<Layer>,
}

impl Model {
    pub fn layer_count(&self) -> usize {
        self.count
    }

    pub fn read(mut src: &[u8], height: f32) -> Result<Self> {
        let header = take(&mut src, 4864)?;
        if &header[..4] != b"MOTI" || int(header, 16) != 19 {
            return Err(invalid());
        }
        let n = int(header, 4800);
        let mut controls = Vec::new();
        for raw in take(&mut src, n * 528)?.as_chunks::<528>().0 {
            let mut handles = Vec::new();
            for h in raw[8..520].as_chunks::<32>().0 {
                let groups = int(h, 0);
                let radius = [float(h, 20), float(h, 24)];
                if groups != 0 && radius[0] > 0.0 && radius[1] > 0.0 {
                    handles.push(Handle {
                        groups,
                        origin: [float(h, 4), float(h, 8)],
                        delta: [float(h, 12), float(h, 16)],
                        radius,
                        rotation: float(h, 28).to_radians().sin_cos(),
                    });
                }
            }
            controls.push(handles);
        }
        take(&mut src, n * 464)?;
        let count = int(take(&mut src, 16)?, 0);
        let records = take(&mut src, count * 80)?;
        let region_count = int(take(&mut src, 16)?, 0);
        let mut regions = HashMap::new();
        for r in take(&mut src, region_count * 64)?.as_chunks::<64>().0 {
            let id = u16::from_be_bytes([r[0], r[1]]) as usize;
            if float(r, 20) >= 0.0 {
                regions.insert(
                    id,
                    Region {
                        bounds: [4, 8, 12, 16].map(|i| float(r, i)),
                        uv: [
                            float(r, 20),
                            1.0 - float(r, 24),
                            float(r, 28),
                            1.0 - float(r, 32),
                        ],
                    },
                );
            }
        }
        let mesh_count = int(take(&mut src, 320)?, 304);
        let mut meshes = Vec::new();
        for _ in 0..mesh_count {
            meshes.push(Mesh::read(&mut src)?);
        }
        let mut surfaces: Vec<Surface> = Vec::new();
        let mut layers = Vec::new();
        for (index, layer) in records.as_chunks::<80>().0.iter().enumerate() {
            let id = int(layer, 4);
            // The first three layer IDs are built-in face, eye and hair
            // slots. User layers start at texture slot 33 in MOTI v19.
            let key = match id {
                0 | 1 => id,
                2 => 5,
                _ => id + 30,
            };
            let mesh = int(layer, 12);
            let group = 1usize
                .checked_shl(int(layer, 16) as u32)
                .ok_or_else(invalid)?;
            let geometry = meshes.get(mesh).ok_or_else(invalid)?;
            if geometry.triangles.is_empty() {
                continue;
            }
            let Some(&region) = regions.get(&key) else {
                continue;
            };
            let surface = surfaces
                .iter()
                .position(|s| s.mesh == mesh && s.group == group)
                .unwrap_or_else(|| {
                    surfaces.push(Surface::new(mesh, group, &geometry.points, &controls));
                    surfaces.len() - 1
                });
            if id == 0 {
                // Sclera and iris sheets use a quarter-scale local canvas
                // centered on the two eye anchors preceding the controls.
                for key in [8, 9, 6, 7] {
                    let Some(mut region) = regions.get(&key).copied() else {
                        continue;
                    };
                    let eye = key & 1;
                    for (i, v) in region.bounds.iter_mut().enumerate() {
                        *v = float(header, 4816 + eye * 8 + (i & 1) * 4) + (*v - 0.5) * 0.25;
                    }
                    layers.push(Layer {
                        id: u32::MAX,
                        surface,
                        index,
                        region,
                        shade: false,
                        opacity: 0.0,
                        eye: Some(eye),
                    });
                }
            }
            layers.push(Layer {
                id: id as u32,
                surface,
                index,
                region,
                shade: int(layer, 24) != 0,
                opacity: 0.0,
                eye: None,
            });
        }
        Ok(Self {
            height,
            count,
            meshes,
            surfaces,
            layers,
        })
    }

    pub fn pose(&mut self, clip: &Clip, frame: usize, center: f32) {
        let value = |channel| clip.sample(channel, frame);
        let first = 12 + clip.controls;
        for layer in &mut self.layers {
            layer.opacity = value(first + layer.index);
            if layer.shade {
                layer.opacity *= value(first + self.count + 14);
            }
            if let Some(eye) = layer.eye {
                layer.opacity *= 1.0 - value(10 + eye);
            }
        }
        let (s, c) = value(0).to_radians().sin_cos();
        for surface in &mut self.surfaces {
            let vertices = &mut surface.positions;
            vertices.copy_from_slice(&self.meshes[surface.mesh].points);
            for influence in &surface.influences {
                if influence.channel >= clip.controls {
                    continue;
                }
                let weight = value(12 + influence.channel);
                if weight == 0.0 {
                    continue;
                }
                for (p, d) in vertices.iter_mut().zip(&influence.offsets) {
                    p[0] += weight * d[0];
                    p[1] += weight * d[1];
                }
            }
            for p in vertices {
                let x = p[0] - 0.5;
                let y = p[1] - 0.5;
                p[0] = center + self.height * (x * c - y * s);
                p[1] = H as f32 - self.height * (0.5 + y * c + x * s);
            }
        }
    }

    pub fn mouth_rows(&self, id: u32, rows: &mut std::ops::Range<usize>) {
        for layer in self.layers.iter().filter(|l| l.id == id) {
            for &[_, y] in &self.surfaces[layer.surface].positions {
                rows.start = rows.start.min(y.floor() as usize);
                rows.end = rows.end.max((y.ceil() as usize).min(H));
            }
        }
    }

    pub fn draw(
        &self,
        atlas: &Atlas,
        pixels: &mut [u8],
        mouth: Option<u32>,
        rows: std::ops::Range<usize>,
    ) {
        for layer in &self.layers {
            let opacity = if Some(layer.id) == mouth {
                1.0
            } else {
                layer.opacity
            };
            if opacity <= 0.0 {
                continue;
            }
            let surface = &self.surfaces[layer.surface];
            let mesh = &self.meshes[surface.mesh];
            raster::draw(
                atlas,
                pixels,
                layer.region,
                opacity,
                mesh,
                &surface.positions,
                rows.clone(),
            );
        }
    }
}
