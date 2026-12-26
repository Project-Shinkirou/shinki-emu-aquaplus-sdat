use crate::{
    audio::Mixer,
    graphics::{Atlas, H, W},
    invalid,
    runtime::Action,
};
use std::{fs, io, path::Path};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Unchanged,
    Redraw,
    NewGame,
    Load,
    QuickLoad,
    Options,
    Extras,
    Quit,
}

#[derive(Clone, Copy)]
struct Row {
    action: Outcome,
    part: usize,
    caption: usize,
    caption_x: i32,
    y: i32,
}

impl Row {
    fn cursor_y(self) -> f32 {
        (self.y + if self.action == Outcome::Quit { 3 } else { 6 }) as f32
    }
}

pub(crate) struct Title {
    atlas: Atlas,
    rows: Vec<Row>,
    selected: usize,
    clock: u32,
    menu_frame: Option<u32>,
    cursor_from: f32,
    cursor_frame: u32,
    confirmation: Option<u32>,
    pending: Outcome,
    snow: Snow,
}

impl Title {
    pub fn open(dir: &Path) -> io::Result<Self> {
        let atlas = Atlas::load(&fs::read(dir.join("TitleParts.tex"))?)?;
        if atlas.parts.len() <= 62 || atlas.parts[..63].iter().any(|r| r.w == 0 || r.h == 0) {
            return Err(invalid());
        }
        let mut title = Self {
            atlas,
            rows: Vec::with_capacity(6),
            selected: 0,
            clock: 0,
            menu_frame: None,
            cursor_from: 162.0,
            cursor_frame: 0,
            confirmation: None,
            pending: Outcome::Unchanged,
            snow: Snow::default(),
        };
        title.set_available(false, false);
        Ok(title)
    }

    pub fn set_available(&mut self, quick_load: bool, extras: bool) {
        let selected = self.rows.get(self.selected).map(|row| row.action);
        self.rows.clear();
        let mut add = |action, part, caption, caption_x, y| {
            self.rows.push(Row {
                action,
                part,
                caption,
                caption_x,
                y,
            });
        };
        // CTitle's entries are top-left anchors. Only options and extras move
        // when the in-memory quick save is available; quit stays at y=519.
        add(Outcome::NewGame, 20, 10, 654, 156);
        add(Outcome::Load, 32, 11, 594, 228);
        if quick_load {
            add(Outcome::QuickLoad, 53, 52, 594, 300);
        }
        let shift = if quick_load { 72 } else { 0 };
        add(Outcome::Options, 23, 12, 654, 300 + shift);
        if extras {
            add(Outcome::Extras, 26, 13, 498, 372 + shift);
        }
        add(Outcome::Quit, 56, 59, 606, 519);
        self.selected = self
            .rows
            .iter()
            .position(|r| Some(r.action) == selected)
            .unwrap_or(0);
    }

    pub fn start(&mut self, pixels: &mut [u8], mixer: &mut Mixer) -> io::Result<()> {
        self.selected = 0;
        self.clock = 0;
        self.menu_frame = None;
        self.confirmation = None;
        self.pending = Outcome::Unchanged;
        self.snow = Snow::default();
        mixer.stop_all();
        mixer.play_bgm("BGM_024", true)?;
        self.draw(pixels)
    }

    fn entrance(&self) -> u32 {
        15 + 7 * (self.rows.len() as u32 - 1)
    }

    fn cursor_y(&self) -> f32 {
        let target = self.rows[self.selected].cursor_y();
        self.cursor_from + (target - self.cursor_from) * ramp(self.cursor_frame, 6)
    }

    pub fn input(
        &mut self,
        action: Action,
        pixels: &mut [u8],
        mixer: &mut Mixer,
    ) -> io::Result<Outcome> {
        if self.confirmation.is_some() || self.pending != Outcome::Unchanged {
            return Ok(Outcome::Unchanged);
        }
        let Some(frame) = self.menu_frame else {
            if !matches!(action, Action::Confirm | Action::Pointer(_, _, true)) {
                return Ok(Outcome::Unchanged);
            }
            mixer.play_se(0, "SE_9612", false)?;
            self.menu_frame = Some(0);
            self.cursor_from = self.rows[self.selected].cursor_y();
            self.cursor_frame = 0;
            self.draw(pixels)?;
            return Ok(Outcome::Redraw);
        };
        let count = self.rows.len();
        let next = match action {
            Action::Up => (self.selected + count - 1) % count,
            Action::Left | Action::Right | Action::PageUp | Action::PageDown => {
                return Ok(Outcome::Unchanged)
            }
            Action::Down => (self.selected + 1) % count,
            Action::Back => {
                mixer.play_se(0, "SE_9615", false)?;
                0
            }
            Action::Pointer(x, y, pressed) => {
                let Some(hit) = self
                    .rows
                    .iter()
                    .position(|r| (204..=754).contains(&x) && (r.y..=r.y + 46).contains(&y))
                else {
                    return Ok(Outcome::Unchanged);
                };
                // A click on a different row selects it; a click on the
                // current row confirms. Motion alone never confirms.
                if hit == self.selected && !pressed {
                    return Ok(Outcome::Unchanged);
                }
                hit
            }
            Action::Confirm => self.selected,
        };
        if next != self.selected {
            mixer.play_se(0, "SE_9600", false)?;
            self.cursor_from = self.cursor_y();
            self.selected = next;
            self.cursor_frame = 0;
        } else if matches!(action, Action::Confirm | Action::Pointer(_, _, true)) {
            let sound = if next == 0 { "SE_9613" } else { "SE_9601" };
            mixer.play_se(0, sound, false)?;
            self.confirmation = Some(0);
        } else {
            return Ok(Outcome::Unchanged);
        }
        // Early input can finish the row reveal without consuming a second
        // confirmation intended for New Game.
        self.menu_frame = Some(frame.max(self.entrance()));
        self.draw(pixels)?;
        Ok(Outcome::Redraw)
    }

    pub fn take_outcome(&mut self) -> Outcome {
        std::mem::replace(&mut self.pending, Outcome::Unchanged)
    }

    pub fn advance(&mut self, frames: u32, pixels: &mut [u8]) -> io::Result<bool> {
        if frames == 0 || self.pending != Outcome::Unchanged {
            return Ok(false);
        }
        let mut elapsed = frames;
        if let Some(t) = self.confirmation {
            let action = self.rows[self.selected].action;
            let duration = match action {
                Outcome::NewGame | Outcome::QuickLoad => 45,
                _ => 30,
            };
            elapsed = elapsed.min(duration - t);
            self.confirmation = Some(t + elapsed);
            if t + elapsed == duration {
                self.pending = action;
            }
        }
        self.clock = self.clock.wrapping_add(elapsed);
        if let Some(t) = self.menu_frame {
            let entrance = self.entrance();
            let end = t.saturating_add(elapsed);
            self.cursor_frame = self
                .cursor_frame
                .saturating_add(end.saturating_sub(t.max(entrance)));
            self.menu_frame = Some(end);
        }
        for _ in 0..elapsed {
            self.snow.tick();
        }
        self.draw(pixels)?;
        if self.pending != Outcome::Unchanged {
            self.confirmation = None;
        }
        Ok(true)
    }

    fn draw(&self, pixels: &mut [u8]) -> io::Result<()> {
        if pixels.len() != W * H * 4 {
            return Err(invalid());
        }
        // The title target clears to 0xfffffdf8. Part 63 is not a backdrop.
        for px in pixels.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[248, 253, 255, 255]);
        }
        let mut canvas = Canvas {
            atlas: &self.atlas,
            pixels,
        };
        canvas.sprite(51, 0, 828, 1984.0 / self.atlas.parts[51].w as f32, 1.0, 1.0);
        for flake in self.snow.flakes.iter().flatten() {
            canvas.flake(flake);
        }
        let t = self.menu_frame.unwrap_or(0);
        if self.menu_frame.is_some() {
            for (part, y, delay, duration, sign) in [(61, 24, 43, 86, -1.0), (62, 132, 22, 65, 1.0)]
            {
                if t >= delay {
                    let mut distance = 50.0_f32;
                    for _ in 0..=(t - delay) {
                        distance -= distance.sqrt() / 3.5;
                        if distance <= 0.001 {
                            distance = 0.0;
                            break;
                        }
                    }
                    let alpha = if part == 61 {
                        2.0 * ramp(t, duration) - 1.0
                    } else {
                        1.5 * ramp(t, duration) - 0.5
                    };
                    canvas.sprite(
                        part,
                        (768.0 + sign * distance * 1.5) as i32,
                        y,
                        1.0,
                        1.0,
                        alpha,
                    );
                }
            }
            let slide = ramp(t, 12);
            canvas.sprite(50, ((slide - 1.0) * 288.0) as i32, 0, 1.0, 1.0, slide);
            let ready = t >= self.entrance();
            for (i, row) in self.rows.iter().enumerate() {
                let selected = ready && i == self.selected;
                if selected {
                    canvas.cursor(self.cursor_y() + 18.0, self.clock);
                }
                canvas.sprite(
                    row.part + usize::from(selected),
                    204,
                    row.y,
                    1.0,
                    1.0,
                    ramp(t.saturating_sub(i as u32 * 7), 15),
                );
                if selected {
                    if let Some(timer) = self.confirmation {
                        canvas.sprite(row.part + 2, 204, row.y, 1.0, 1.0, 1.0 - ramp(timer, 30));
                    }
                    let scale = 0.9 + 0.1 * ramp(self.cursor_frame, 12);
                    canvas.sprite(8, 216, row.y + 24, scale, 1.0, 1.0);
                    let offset = ((1.0 - scale) * self.atlas.parts[8].w as f32).round() as i32;
                    let y = row.y + if row.action == Outcome::Quit { 22 } else { 24 };
                    canvas.sprite(row.caption, row.caption_x - offset, y, 1.0, 1.0, 1.0);
                }
            }
        }
        let movement = ramp(t, 25);
        let scale = 1.0 - 0.4 * movement;
        let left = 372.0 - 234.0 * movement;
        let top = 36.0 + 564.0 * movement;
        for (part, x, y) in [
            (2, 456.0, 0.0),
            (1, 0.0, 348.0),
            (0, 0.0, 348.0),
            (3, 276.0, 540.0),
        ] {
            let x = (left + x * scale).round() as i32;
            let y = (top + y * scale).round() as i32;
            canvas.sprite(part, x, y, scale, scale, 1.0);
            if part == 0 && self.clock >= 180 {
                let sweep = (self.clock - 180) % 420;
                if sweep < 120 {
                    canvas.shine(x, y, scale, sweep as i32 * 18 - 396);
                }
            }
        }
        if t < self.entrance() {
            canvas.sprite(5, 684, 972, 1.0, 1.0, 1.0 - ramp(t, 48));
            let (prompt, alpha) = if self.menu_frame.is_some() {
                (7, 1.0 - ramp(t, 30))
            } else {
                let phase = self.clock % 150;
                (6, ramp(phase.min(150 - phase), 60))
            };
            canvas.sprite(prompt, 836, 768, 1.0, 1.0, alpha);
        }
        if let Some(timer) = self.confirmation.filter(|&timer| timer > 30) {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                for c in &mut pixel[..3] {
                    *c = (*c as u32 * (45 - timer) / 15) as u8;
                }
            }
        }
        Ok(())
    }
}

fn ramp(frame: u32, duration: u32) -> f32 {
    frame.min(duration) as f32 / duration as f32
}

struct Canvas<'a> {
    atlas: &'a Atlas,
    pixels: &'a mut [u8],
}

impl Canvas<'_> {
    fn sprite(&mut self, part: usize, x: i32, y: i32, sx: f32, sy: f32, opacity: f32) {
        if opacity <= 0.0 {
            return;
        }
        let r = self.atlas.parts[part];
        let img = &self.atlas.image;
        if opacity == 1.0 && sx == 1.0 && sy == 1.0 {
            img.blit(self.pixels, r, x, y);
            return;
        }
        let alpha = (opacity * 255.0) as u16;
        let right = W.min((x + (r.w as f32 * sx).round() as i32).max(0) as usize);
        let bottom = H.min((y + (r.h as f32 * sy).round() as i32).max(0) as usize);
        let left = x.max(0) as usize;
        if left >= right {
            return;
        }
        for dy in y.max(0) as usize..bottom {
            let v = (((dy as i32 - y) as f32 + 0.5) / sy) as usize;
            let src = ((r.y + v.min(r.h - 1)) * img.w + r.x) * 4;
            let start = (dy * W + left) * 4;
            let dst = &mut self.pixels[start..start + (right - left) * 4];
            for (i, px) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let u = ((((left + i) as i32 - x) as f32 + 0.5) / sx) as usize;
                let offset = src + u.min(r.w - 1) * 4;
                blend(px, &img.rgba[offset..offset + 4], alpha);
            }
        }
    }

    fn sample(&self, part: usize, x: f32, y: f32) -> Option<&[u8]> {
        let r = self.atlas.parts[part];
        if !(0.0..r.w as f32).contains(&x) || !(0.0..r.h as f32).contains(&y) {
            return None;
        }
        let image = &self.atlas.image;
        let offset = ((r.y + y as usize) * image.w + r.x + x as usize) * 4;
        Some(&image.rgba[offset..offset + 4])
    }

    fn shine(&mut self, x: i32, y: i32, scale: f32, shift: i32) {
        let logo = self.atlas.parts[0];
        let band = self.atlas.parts[4];
        for v in 0..(logo.h as f32 * scale) as i32 {
            for u in (shift.max(0) as f32 * scale) as i32
                ..((shift + band.w as i32).min(logo.w as i32) as f32 * scale) as i32
            {
                let sx = u as f32 / scale;
                let sy = v as f32 / scale;
                if let (Some(mask), Some(light)) = (
                    self.sample(0, sx, sy),
                    self.sample(4, sx - shift as f32, sy),
                ) {
                    let alpha = mask[3] as u32 * light[3] as u32;
                    let offset = ((v + y) as usize * W + (u + x) as usize) * 4;
                    let rgb = [light[0], light[1], light[2]];
                    for (c, intensity) in rgb.into_iter().enumerate() {
                        let dst = &mut self.pixels[offset + c];
                        *dst = dst.saturating_add((intensity as u32 * alpha / 65025) as u8);
                    }
                }
            }
        }
    }

    fn cursor(&mut self, y: f32, clock: u32) {
        let (sin, cos) = ((clock % 360) as f32).to_radians().sin_cos();
        for dy in -26..=26 {
            for dx in -26..=26 {
                let u = 36.0 + 2.0 * (cos * dx as f32 + sin * dy as f32);
                let v = 36.0 + 2.0 * (cos * dy as f32 - sin * dx as f32);
                if let Some(src) = self.sample(60, u, v) {
                    let start = ((y.round() as i32 + dy) as usize * W + (168 + dx) as usize) * 4;
                    let color = [src[0], src[1], src[2], src[3]];
                    for (c, &value) in color[..3].iter().enumerate() {
                        let dst = &mut self.pixels[start + c];
                        *dst = dst.saturating_add((value as u16 * color[3] as u16 / 255) as u8);
                    }
                }
            }
        }
    }

    fn flake(&mut self, flake: &Flake) {
        let (sx, cx) = flake.pitch.to_radians().sin_cos();
        let (sy, cy) = flake.yaw.to_radians().sin_cos();
        let phase = flake.age % 360;
        let alpha = (255.0 * ramp(phase.min(360 - phase), 120)) as u16;
        let radius = flake.scale * 200.0;
        let bound = radius * 0.17;
        let left = (flake.x - bound) as usize;
        let right = W.min((flake.x + bound).ceil() as usize);
        let bottom = H.min((flake.y + bound).ceil() as usize);
        // Intersect each view ray with the rotated snow plane, ten half-widths
        // from the camera. Local coordinates span -1..1 on each axis.
        for y in (flake.y - bound) as usize..bottom {
            let dy = (y as f32 + 0.5 - flake.y) / radius;
            for x in left..right {
                let dx = (x as f32 + 0.5 - flake.x) / radius;
                let det = cy * (cx - dy * sx) + dx * sy;
                let u = 10.0 * dx * cx / det;
                let v = 10.0 * (dy * cy - dx * sx * sy) / det;
                if let Some(src) = self.sample(9, (1.0 + u) * 125.0, (1.0 + v) * 125.0) {
                    let color = [src[0], src[1], src[2], src[3]];
                    let start = (y * W + x) * 4;
                    blend(&mut self.pixels[start..start + 4], &color, alpha);
                }
            }
        }
    }
}

fn blend(dst: &mut [u8], src: &[u8], opacity: u16) {
    let a = (src[3] as u16 * opacity + 127) / 255;
    if a != 0 {
        for c in 0..3 {
            dst[c] = ((src[c] as u16 * a + dst[c] as u16 * (255 - a) + 127) / 255) as u8;
        }
    }
}

#[derive(Default)]
struct Snow {
    flakes: [Option<Flake>; 15],
    random: Random,
    elapsed: u32,
    speed: u32,
}

#[derive(Default)]
struct Random {
    counter: u32,
    state: u32,
}

impl Random {
    fn next(&mut self, range: u32) -> u32 {
        let n = self.state.wrapping_mul(self.counter) >> 2;
        self.counter = self.counter.wrapping_add(1);
        self.state = self.state.wrapping_add(n + 294);
        n % range
    }
}

struct Flake {
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    pitch: f32,
    yaw: f32,
    spin: f32,
    scale: f32,
    age: u32,
}

impl Snow {
    fn tick(&mut self) {
        self.elapsed += 1;
        if self.elapsed >= 30 - self.speed {
            self.elapsed = 0;
            self.speed = (self.speed + 1).min(30);
            let rng = &mut self.random;
            for slot in self
                .flakes
                .iter_mut()
                .filter(|s| s.is_none())
                .take(1 + self.speed as usize / 8)
            {
                let x = (W as u32 / 3 + rng.next(W as u32)) as f32;
                let y = -250.0 - rng.next(16) as f32;
                let dx = -((2 * rng.next(2) + rng.next(2) + 6) as f32) / 3.0;
                let dy = (2 * rng.next(3) + rng.next(3) + 6) as f32 / 3.0;
                let pitch = rng.next(360) as f32;
                let yaw = rng.next(360) as f32;
                rng.next(360); // The native generator also initializes an unused roll.
                let mut spin = -(rng.next(4) as f32 + 2.0) / 3.5;
                if rng.next(2) != 0 {
                    spin = -spin;
                }
                *slot = Some(Flake {
                    x,
                    y,
                    dx,
                    dy,
                    pitch,
                    yaw,
                    spin,
                    scale: (rng.next(9) + 4) as f32 / 12.0,
                    age: rng.next(200),
                });
            }
        }
        for slot in &mut self.flakes {
            if let Some(f) = slot {
                f.x += f.dx;
                f.y += f.dy;
                f.pitch = (f.pitch + f.spin) % 360.0;
                f.yaw = (f.yaw + 1.1 * f.spin) % 360.0;
                f.age += 1;
                if f.x < -250.0 * f.scale || f.y >= H as f32 + 250.0 * f.scale {
                    *slot = None;
                }
            }
        }
    }
}
