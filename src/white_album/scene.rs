use super::wardrobe;
#[cfg(not(target_arch = "wasm32"))]
use crate::gpu::Background;

use crate::{
    gpu::BackgroundImage,
    graphics::{Image, H, W},
    invalid,
    portrait::Portraits,
    Archive, Instruction, Result, Token,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use wardrobe::{Context, Lighting, Palettes};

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
    #[serde(default)]
    light: i32,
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
    #[serde(default)]
    context: Context,
    #[serde(default)]
    actor_lights: [Option<Lighting>; 2],
    #[serde(default)]
    bg_palette: Option<String>,
}
pub(super) struct Scene {
    pub state: SceneState,
    backgrounds: Archive,
    preload: crate::archive::Preload<String, Image>,
    masks: Archive,
    portraits: Portraits,
    palettes: Palettes,
    prepared: Option<(i32, Lighting)>,
    bg: Option<BackgroundImage>,
    cut: Option<Image>,
    fade: Motion,
    previous: Vec<u8>,
    mask: Option<Image>,
}
impl Scene {
    pub fn open(root: &Path, tint: [u8; 768]) -> Result<Self> {
        Ok(Self {
            state: SceneState::default(),
            preload: Default::default(),
            backgrounds: Archive::open(&root.join("Data/Game/BG.pck"))?,
            masks: Archive::open(&root.join("Data/PatternFade.pck"))?,
            portraits: super::edition::Edition::portraits(root)?,
            palettes: Palettes::open(root, tint)?,
            prepared: None,
            bg: None,
            cut: None,
            fade: Motion::default(),
            previous: Vec::new(),
            mask: None,
        })
    }
    pub fn restore(&mut self, state: SceneState) -> Result<()> {
        self.portraits.silence();
        self.portraits.hide(-1);
        self.prepared = None;
        for (slot, actor) in state.actors.iter().enumerate() {
            let Some((args, time)) = actor else { continue };
            let light = state.actor_lights[slot]
                .as_ref()
                .cloned()
                .unwrap_or_else(|| self.palettes.select(&state.background, *time, state.light));
            self.portraits
                .show(slot, wardrobe::pose(args)?, true, |pixels| {
                    self.palettes.apply(pixels, &light)
                })?;
        }
        let mut load = |name: &str| {
            if name.is_empty() {
                Ok(None)
            } else {
                Image::load(&self.backgrounds.read(name)?).map(Some)
            }
        };
        let mut bg = load(&state.background)?;
        self.cut = load(&state.cut)?;
        if let Some(img) = &mut bg {
            self.palettes.apply(
                &mut img.rgba,
                &Lighting {
                    palette: state.bg_palette.clone(),
                    mode: state.light,
                },
            );
        }
        self.bg = bg.map(BackgroundImage::from);
        self.fade = Motion::default();
        self.mask = None;
        self.previous.clear();
        self.state = state;
        Ok(())
    }
    pub fn speak(&mut self, mask: i32, key: &str) -> Result<()> {
        self.portraits.speak(mask, key)
    }
    pub fn silence(&mut self) {
        self.portraits.silence();
    }
    pub fn set_context(&mut self, day: u32, place: Option<u32>, overrides: &[(u32, u32)]) {
        self.state.context = Context::new(day, place, overrides);
    }

    // While waiting for input, look only at the next straight-line commands.
    // A different branch, costume or time of day cannot consume a stale entry.
    pub fn prefetch(&mut self, mut code: &[u8], mut time: i32) {
        let mut actor = false;
        let mut image = false;
        for _ in 0..32 {
            let Ok(op) = Instruction::read(&mut code) else {
                break;
            };
            let Token::Symbol(tag) = op.command else {
                break;
            };
            let mut args = [0; 16];
            if op.args.len() > args.len() {
                break;
            }
            for (slot, arg) in args.iter_mut().zip(op.args.iter()) {
                let Token::Integer(n) = arg else {
                    return;
                };
                *slot = *n;
            }
            match tag {
                48 => time = args[0],
                22..=24 if !image => {
                    let number = args[1];
                    let variant = args[2];
                    let name = if tag == 24 {
                        format!("v{number:04}{variant}.tex")
                    } else {
                        format!("s{number:02}{time}{variant}.tex")
                    };
                    self.preload
                        .start(name.clone(), &mut self.backgrounds, &name, |bytes| {
                            Image::load(&bytes)
                        });
                    image = true;
                }
                32 if !actor && op.args.len() >= 4 => {
                    let Ok(resolved) = self.state.context.resolve(args[0], args[1]) else {
                        break;
                    };
                    args[1] = resolved;
                    if let Ok(pose) = wardrobe::pose(&args) {
                        self.portraits.prefetch(pose);
                    }
                    actor = true;
                }
                7 | 17 | 19..=45 | 50..=60 => (),
                _ => break,
            }
            if actor && image {
                break;
            }
        }
    }

    // Mode 3 stages the actor for the next background or C command.
    pub fn prepare_portrait(
        &mut self,
        mut code: &[u8],
        mut time: i32,
        mut light: i32,
    ) -> Result<()> {
        let mut background = None;
        while !code.is_empty() {
            let op = Instruction::read(&mut code)?;
            let arg = |i: usize| match op.args.get(i) {
                Some(Token::Integer(n)) => Ok(*n),
                None => Ok(0),
                _ => Err(invalid()),
            };
            match op.command {
                Token::Symbol(32) => break,
                Token::Symbol(22 | 23) => {
                    background = Some(format!("s{:02}{time}{}.tex", arg(1)?, arg(2)?));
                    break;
                }
                Token::Symbol(48) => {
                    time = arg(0)?;
                    light = arg(1)?;
                }
                _ => (),
            }
        }
        let name = background.as_deref().unwrap_or(&self.state.background);
        self.prepared = Some((time, self.palettes.select(name, time, light)));
        Ok(())
    }

    pub fn command(
        &mut self,
        op: u8,
        args: &[i32],
        time: i32,
        light: i32,
        pixels: &[u8],
    ) -> Result<()> {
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
                let mut image = match self.preload.take(&name) {
                    Some(image) => image,
                    None => Image::load(&self.backgrounds.read(&name)?)?,
                };
                let lighting = if get(10, 0) == 1 {
                    self.palettes.select(&name, time, light)
                } else {
                    Lighting {
                        palette: None,
                        mode: light,
                    }
                };
                self.palettes.apply(&mut image.rgba, &lighting);
                s.bg_palette = lighting.palette;
                if op != 23 {
                    self.portraits.hide(-1);
                    s.actors = [None, None];
                    s.actor_lights = [None, None];
                }
                s.light = light;
                self.bg = Some(image.into());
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
                let &[mask, code, _, slot, ..] = args else {
                    return Err(invalid());
                };
                let slot = slot as usize;
                let actor = s.actors.get_mut(slot).ok_or_else(invalid)?;
                let mut resolved = args.to_vec();
                resolved[1] = s.context.resolve(mask, code)?;
                let (time, lighting) = self
                    .prepared
                    .take()
                    .unwrap_or_else(|| (time, self.palettes.select(&s.background, time, light)));
                let recolor = s.actor_lights[slot].as_ref() != Some(&lighting);
                self.portraits
                    .show(slot, wardrobe::pose(&resolved)?, recolor, |pixels| {
                        self.palettes.apply(pixels, &lighting)
                    })?;
                *actor = Some((resolved, time));
                s.actor_lights[slot] = Some(lighting);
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
    // Background Parts use a top-left pivot, including on scrolling CGs.
    fn crop(&self, img: &BackgroundImage, x: f32, y: f32) -> Option<(usize, usize)> {
        let s = &self.state;
        (x >= 0.0
            && y >= 0.0
            && x + W as f32 <= img.w as f32
            && y + H as f32 <= img.h as f32
            && s.zx.value() == 100.0
            && s.zy.value() == 100.0
            && s.rotation.value() == 0.0)
            .then_some((x as usize, y as usize))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn background(&self) -> Option<Background<'_>> {
        let s = &self.state;
        if self.fade.elapsed < self.fade.duration
            || s.shake[2] > 0
            || s.sun
            || s.rain
            || s.snow
            || s.sigh
        {
            return None;
        }
        let img = self.bg.as_ref()?;
        let (x, y) = self.crop(img, s.x.value(), s.y.value())?;
        img.background(x, y)
    }

    pub fn draw(&mut self, pixels: &mut [u8]) {
        let s = &self.state;
        let (mut dx, mut dy) = (s.x.value(), s.y.value());
        if s.shake[2] > 0 {
            let angle = s.shake[3] as f32 * std::f32::consts::FRAC_PI_4;
            let offset = s.shake[1] as f32 * (s.clock as f32 * 1.5).sin();
            dx += angle.sin() * offset;
            dy += angle.cos() * offset;
        }
        if let Some(img) = &self.bg {
            let rgba = img.pixels();
            if let Some((x, y)) = self.crop(img, dx, dy) {
                self.portraits.draw_crop(pixels, img, x, y);
            } else {
                let (sn, cs) = s.rotation.value().to_radians().sin_cos();
                let sx = 100.0 / s.zx.value().max(1.0);
                let sy = 100.0 / s.zy.value().max(1.0);
                for (j, row) in pixels.as_chunks_mut::<{ W * 4 }>().0.iter_mut().enumerate() {
                    let y = j as f32 - 540.0;
                    for (i, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let x = i as f32 - 960.0;
                        let u = ((x * cs - y * sn) * sx + 960.0 + dx).clamp(0.0, (img.w - 1) as f32)
                            as usize;
                        let v = ((x * sn + y * cs) * sy + 540.0 + dy).clamp(0.0, (img.h - 1) as f32)
                            as usize;
                        let k = (v * img.w + u) * 4;
                        p.copy_from_slice(&rgba[k..k + 4]);
                    }
                }
                self.portraits.draw_full(pixels);
            }
        } else {
            for p in pixels.as_chunks_mut::<4>().0 {
                p.copy_from_slice(&[0, 0, 0, 255]);
            }
            self.portraits.draw_full(pixels);
        }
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
