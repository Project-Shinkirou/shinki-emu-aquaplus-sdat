use super::{
    model::{Mesh, Region},
    Atlas,
};
use crate::graphics::{H, W};

#[derive(Clone, Copy)]
struct Vertex {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
}

impl Vertex {
    fn at(self, end: Self, y: f32) -> Self {
        let t = (y - self.y) / (end.y - self.y);
        Self {
            x: self.x + (end.x - self.x) * t,
            y,
            u: self.u + (end.u - self.u) * t,
            v: self.v + (end.v - self.v) * t,
        }
    }
}

// Half-open pixel-center coverage avoids applying alpha twice on shared edges.
fn edge(x: f32, limit: usize) -> usize {
    ((x - 0.5).ceil() as usize).min(limit)
}

pub(super) fn draw(
    atlas: &Atlas,
    pixels: &mut [u8],
    region: Region,
    opacity: f32,
    mesh: &Mesh,
    positions: &[[f32; 2]],
    rows: std::ops::Range<usize>,
) {
    let [left, bottom, right, top] = region.bounds;
    if left >= right || bottom >= top {
        return;
    }
    let [u0, v0, u1, v1] = region.uv;
    let width = atlas.width as f32;
    let height = atlas.height as f32;
    let scale_u = width * (u1 - u0) / (right - left);
    // MOTI's atlas is bottom-up inside each region. The region bounds
    // have already been converted from atlas space to decoded row offsets.
    let scale_v = height * (v0 - v1) / (top - bottom);
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    let points = &mesh.points;
    for &ids in &mesh.triangles {
        let rest = ids.map(|i| points[i as usize]);
        if rest.iter().all(|p| p[0] < left)
            || rest.iter().all(|p| p[0] > right)
            || rest.iter().all(|p| p[1] < bottom)
            || rest.iter().all(|p| p[1] > top)
        {
            continue;
        }
        let [mut a, mut b, mut c] = ids.map(|id| {
            let [x, y] = positions[id as usize];
            let [s, t] = points[id as usize];
            Vertex {
                x,
                y,
                u: u0 * width + (s - left) * scale_u,
                v: v1 * height + (t - bottom) * scale_v,
            }
        });
        if a.y > b.y {
            std::mem::swap(&mut a, &mut b);
        }
        if b.y > c.y {
            std::mem::swap(&mut b, &mut c);
        }
        if a.y > b.y {
            std::mem::swap(&mut a, &mut b);
        }
        for row in edge(a.y, H).max(rows.start)..edge(c.y, H).min(rows.end) {
            let y = row as f32 + 0.5;
            let mut l = a.at(c, y);
            let mut r = if y < b.y { a.at(b, y) } else { b.at(c, y) };
            if l.x > r.x {
                std::mem::swap(&mut l, &mut r);
            }
            let start = edge(l.x, W);
            let end = edge(r.x, W);
            if start >= end {
                continue;
            }
            let du = (r.u - l.u) / (r.x - l.x);
            let dv = (r.v - l.v) / (r.x - l.x);
            let dx = start as f32 + 0.5 - l.x;
            let mut u = l.u + dx * du;
            let mut v = l.v + dx * dv;
            let row = row - rows.start;
            let line = &mut pixels[(row * W + start) * 4..(row * W + end) * 4];
            for dst in line.as_chunks_mut::<4>().0 {
                if u >= u0 * width
                    && u < u1 * width
                    && v >= v1 * height
                    && v < v0 * height
                    && u >= 0.0
                    && u < width
                    && v >= 0.0
                    && v < height
                {
                    let offset = (v as usize * atlas.width + u as usize) * 4;
                    let src = &atlas.pixels[offset..offset + 4];
                    let a = (src[3] as u32 * alpha + 127) / 255;
                    match a {
                        0 => (),
                        255 => dst.copy_from_slice(src),
                        _ => {
                            for i in 0..3 {
                                dst[i] = ((src[i] as u32 * a + dst[i] as u32 * (255 - a) + 127)
                                    / 255) as u8;
                            }
                            dst[3] = 255;
                        }
                    }
                }
                u += du;
                v += dv;
            }
        }
    }
}

#[test]
fn clipped_bands_preserve_interpolation_and_blending() {
    let atlas = Atlas {
        width: 2,
        height: 2,
        pixels: vec![
            120, 80, 10, 255, 120, 40, 60, 110, 10, 120, 60, 75, 60, 30, 190, 255,
        ],
    };
    let mesh = Mesh {
        points: vec![[0., 0.], [0., 1.], [1., 0.]],
        triangles: vec![[0, 1, 2]],
    };
    let region = Region {
        bounds: [0., 0., 1., 1.],
        uv: [0., 1., 1., 0.],
    };
    let paint = |dest: &mut [u8], rows| {
        draw(
            &atlas,
            dest,
            region,
            0.7,
            &mesh,
            &[[0.2, 0.3], [1.4, 8.8], [12.9, 0.6]],
            rows,
        )
    };
    let mut reference = vec![53; W * 4 * 9];
    let mut bands = reference.clone();
    paint(&mut reference, 0..9);
    assert!(reference.iter().any(|v| *v != 53));
    for (i, band) in bands.chunks_exact_mut(W * 4 * 3).enumerate() {
        paint(band, i * 3..i * 3 + 3);
    }
    assert!(reference == bands);
}
