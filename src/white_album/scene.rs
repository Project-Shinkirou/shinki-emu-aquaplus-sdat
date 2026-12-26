use crate::{
    graphics::{Image, H, W},
    invalid,
    portrait::Portraits,
    Archive, Result,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Default, Clone, Serialize, Deserialize)]
struct Motion {
    from: f32,
    to: f32,
    elapsed: u32,
    duration: u32,
}
impl Motion {
    fn value(&self) -> f32 {
        if self.duration == 0 {
            self.to
        } else {
            self.from + (self.to - self.from) * self.elapsed as f32 / self.duration as f32
        }
    }
    fn set(&mut self, n: f32, frames: u32) {
        self.from = self.value();
        self.to = n;
        self.duration = frames;
        self.elapsed = 0;
    }
    fn tick(&mut self, frames: u32) -> bool {
        let old = self.elapsed;
        self.elapsed = self.elapsed.saturating_add(frames).min(self.duration);
        old != self.elapsed
    }
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct SceneState {
    background: String,
    cut: String,
    actors: [Option<(Vec<i32>, i32)>; 2],
    x: Motion,
    y: Motion,
    zx: Motion,
    zy: Motion,
    rotation: Motion,
    paused: bool,
    rain: bool,
    snow: bool,
    sun: bool,
    sigh: bool,
    clock: u32,
    shake: [i32; 4],
}
pub(super) struct Scene {
    pub state: SceneState,
    backgrounds: Archive,
    masks: Archive,
    portraits: Portraits,
    bg: Option<Image>,
    cut: Option<Image>,
    fade: Motion,
    previous: Vec<u8>,
    mask: Option<Image>,
}
impl Scene {
    pub fn open(root: &Path) -> Result<Self> {
        Ok(Self {
            state: SceneState::default(),
            backgrounds: Archive::open(&root.join("Data/Game/BG.pck"))?,
            masks: Archive::open(&root.join("Data/PatternFade.pck"))?,
            portraits: Portraits::open(root)?,
            bg: None,
            cut: None,
            fade: Motion::default(),
            previous: Vec::new(),
            mask: None,
        })
    }
    pub fn restore(&mut self, state: SceneState) -> Result<()> {
        self.portraits.hide(-1);
        for (args, time) in state.actors.iter().flatten() {
            self.portraits.show(args, *time)?;
        }
        let mut load = |name: &str| {
            if name.is_empty() {
                Ok(None)
            } else {
                Image::load(&self.backgrounds.read(name)?).map(Some)
            }
        };
        self.bg = load(&state.background)?;
        self.cut = load(&state.cut)?;
        self.fade = Motion::default();
        self.mask = None;
        self.previous.clear();
        self.state = state;
        Ok(())
    }
    pub fn command(&mut self, op: u8, args: &[i32], time: i32, pixels: &[u8]) -> Result<()> {
        let get = |i: usize, default: i32| args.get(i).copied().unwrap_or(default);
        let s = &mut self.state;
        match op {
            21 => s.shake = [get(0, 0), get(1, 0), get(2, 1), get(3, 0)],
            22..=24 => {
                let number = get(1, 0);
                let variant = get(2, 0);
                let name = if op == 24 {
                    format!("v{number:04}{variant}.tex")
                } else {
                    format!("s{number:02}{time}{variant}.tex")
                };
                let duration = get(3, 50).max(0) as u32;
                if duration != 0 {
                    self.previous.clear();
                    self.previous.extend_from_slice(pixels);
                    let effect = get(0, 200);
                    self.mask = if effect < 200 {
                        Some(Image::load(
                            &self.masks.read(&format!("f{effect:04}.tex"))?,
                        )?)
                    } else {
                        None
                    };
                }
                self.fade = Motion::default();
                self.fade.set(1.0, duration);
                self.bg = Some(Image::load(&self.backgrounds.read(&name)?)?);
                s.background = name;
                s.x.set(get(4, 0) as f32 * 1.5, 0);
                s.y.set(get(5, 0) as f32 * 1.5, 0);
                s.zx.set(get(6, 100) as f32, 0);
                s.zy.set(get(7, 100) as f32, 0);
                s.rotation.set(get(8, 0) as f32, 0);
            }
            26 => {
                let frames = get(2, 60).max(0) as u32;
                s.x.set(get(0, 0) as f32 * 1.5, frames);
                s.y.set(get(1, 0) as f32 * 1.5, frames);
            }
            27 => {
                s.x.set(s.x.value(), 0);
                s.y.set(s.y.value(), 0);
            }
            28 => {
                let frames = get(2, 25).max(0) as u32;
                s.zx.set(get(0, 100) as f32, frames);
                s.zy.set(get(1, 100) as f32, frames);
            }
            29 => s.rotation.set(get(0, 0) as f32, get(1, 25).max(0) as u32),
            30 => {
                s.cut = format!("s{:04}.tex", get(1, 0));
                self.cut = Some(Image::load(&self.backgrounds.read(&s.cut)?)?);
            }
            31 => {
                s.cut.clear();
                self.cut = None;
            }
            32 => {
                self.portraits.show(args, time)?;
                let slot = get(3, 0) as usize;
                *s.actors.get_mut(slot).ok_or_else(invalid)? = Some((args.to_vec(), time));
            }
            33 => {
                let mask = get(0, -1);
                self.portraits.hide(mask);
                for actor in &mut s.actors {
                    if actor.as_ref().is_some_and(|(args, _)| args[0] & mask != 0) {
                        *actor = None;
                    }
                }
            }
            44 | 45 => s.rain = op == 44,
            50 | 51 => s.paused = op == 50,
            52 | 53 => s.sun = op == 52,
            54 | 55 => s.snow = op == 54,
            56 | 57 => s.sigh = op == 56,
            _ => return Err(invalid()),
        }
        Ok(())
    }
    pub fn tick(&mut self, frames: u32) -> bool {
        if frames == 0 {
            return false;
        }
        let s = &mut self.state;
        s.clock = s.clock.wrapping_add(frames);
        let mut dirty = self.fade.tick(frames);
        if self.fade.duration == self.fade.elapsed {
            self.previous.clear();
            self.mask = None;
        }
        for m in [&mut s.x, &mut s.y, &mut s.zx, &mut s.zy, &mut s.rotation] {
            dirty |= m.tick(frames);
        }
        if s.shake[2] > 0 {
            s.shake[2] = s.shake[2].saturating_sub(frames as i32);
            dirty = true;
        }
        if !s.paused {
            dirty |= self.portraits.advance(frames);
        }
        dirty || s.rain || s.snow || s.sigh
    }
    pub fn draw(&self, pixels: &mut [u8]) {
        let s = &self.state;
        let (mut dx, mut dy) = (s.x.value(), s.y.value());
        if s.shake[2] > 0 {
            let angle = s.shake[3] as f32 * std::f32::consts::FRAC_PI_4;
            let offset = s.shake[1] as f32 * (s.clock as f32 * 1.5).sin();
            dx += angle.sin() * offset;
            dy += angle.cos() * offset;
        }
        if let Some(img) = &self.bg {
            if img.w == W
                && img.h == H
                && dx == 0.0
                && dy == 0.0
                && s.zx.value() == 100.0
                && s.zy.value() == 100.0
                && s.rotation.value() == 0.0
            {
                pixels.copy_from_slice(&img.rgba);
            } else {
                let (sn, cs) = s.rotation.value().to_radians().sin_cos();
                let sx = 100.0 / s.zx.value().max(1.0);
                let sy = 100.0 / s.zy.value().max(1.0);
                for (j, row) in pixels.as_chunks_mut::<{ W * 4 }>().0.iter_mut().enumerate() {
                    let y = j as f32 - 540.0;
                    for (i, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let x = i as f32 - 960.0;
                        let u = ((x * cs - y * sn) * sx + img.w as f32 * 0.5 - dx)
                            .clamp(0.0, (img.w - 1) as f32)
                            as usize;
                        let v = ((x * sn + y * cs) * sy + img.h as f32 * 0.5 - dy)
                            .clamp(0.0, (img.h - 1) as f32)
                            as usize;
                        let k = (v * img.w + u) * 4;
                        p.copy_from_slice(&img.rgba[k..k + 4]);
                    }
                }
            }
        } else {
            for p in pixels.as_chunks_mut::<4>().0 {
                p.copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        self.portraits.draw(pixels);
        if let Some(cut) = &self.cut {
            cut.blit(
                pixels,
                cut.whole(),
                (W as i32 - cut.w as i32) / 2,
                (H as i32 - cut.h as i32) / 2,
            );
        }
        if s.sun {
            for p in pixels.as_chunks_mut::<4>().0 {
                p[0] = p[0].saturating_add(24);
                p[1] = p[1].saturating_add(14);
            }
        }
        if s.snow || s.rain || s.sigh {
            let n = if s.rain {
                380
            } else if s.snow {
                190
            } else {
                26
            };
            for i in 0..n {
                let seed = (i as u32).wrapping_mul(0x9e3779b9);
                let t = s.clock as usize;
                let (x, y) = if s.snow || s.rain {
                    (
                        (seed as usize + t) % W,
                        ((seed >> 12) as usize + t * if s.rain { 22 } else { 2 }) % H,
                    )
                } else {
                    (920 + seed as usize % 90, 480 - (t + i * 13) % 90)
                };
                for j in 0..if s.rain { 15 } else { 3 } {
                    if y + j < H {
                        let k = ((y + j) * W + x) * 4;
                        for v in &mut pixels[k..k + 3] {
                            *v = v.saturating_add(90);
                        }
                    }
                }
            }
        }
        if !self.previous.is_empty() && self.fade.elapsed < self.fade.duration {
            let t = self.fade.value();
            for (i, (src, dst)) in self
                .previous
                .as_chunks::<4>()
                .0
                .iter()
                .zip(pixels.as_chunks_mut::<4>().0)
                .enumerate()
            {
                let weight = if let Some(mask) = &self.mask {
                    (t * 2.0
                        - mask.rgba[(i % W * mask.w / W + i / W * mask.h / H * mask.w) * 4] as f32
                            / 255.0)
                        .clamp(0.0, 1.0)
                } else {
                    t
                };
                let w = (weight * 255.0) as u16;
                for j in 0..3 {
                    dst[j] = ((src[j] as u16 * (255 - w) + dst[j] as u16 * w) / 255) as u8;
                }
            }
        }
    }
}
