use crate::{
    audio::Mixer,
    graphics::{Atlas, Font, H, W},
    invalid,
    runtime::Action,
    Archive,
};
use std::{cell::OnceCell, fs, io, path::Path};

// COption stores the checkboxes as indices, not the flags in the save file.
// 0..4: text, auto, skip all, continue voice; 4..7: BGM, SE, voice.
// 7: vibration off; 8..21: muted by speaker ID; 21..24: host preferences.
pub const DEFAULTS: [i32; 24] = [
    5, 5, 0, 0, 10, 12, 14, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const SPEAKERS: [usize; 11] = [8, 9, 10, 11, 12, 13, 14, 16, 15, 20, 19];
const SAMPLES: [&str; 2] = [
    "這是現在的文字顯示速度、Auto模式速度範例。",
    "變更設定時請參考。",
];
const ROWS: [usize; 3] = [7, 11, 5];

pub(crate) struct Options {
    pub values: [i32; 24],
    atlas: Atlas,
    pub(super) font: Font,
    backdrop: OnceCell<Vec<u8>>,
    page: usize,
    row: usize,
    sample: usize,
    elapsed: u32,
    preview_voice: bool,
}

impl Options {
    pub fn open(dir: &Path) -> io::Result<Self> {
        let atlas = Atlas::load(&fs::read(dir.join("OptionParts.tex"))?)?;
        if atlas.parts.len() <= 276 {
            return Err(invalid());
        }
        let font = Font::load(
            &mut Archive::open(&dir.join("Font.pck"))?,
            &["ch42px0.fnt", "ch42px1.fnt", "ch42px2.fnt"],
        )?;
        Ok(Self {
            values: DEFAULTS,
            atlas,
            font,
            backdrop: OnceCell::new(),
            page: 0,
            row: 0,
            sample: 0,
            elapsed: 0,
            preview_voice: false,
        })
    }

    fn frames_per_char(&self) -> f32 {
        3.0 - self.values[0] as f32 * (2.0 / 9.0)
    }

    fn preview(&self) -> &str {
        let text = SAMPLES[self.sample];
        let count = (self.elapsed as f32 / self.frames_per_char()) as usize;
        &text[..text
            .char_indices()
            .nth(count)
            .map_or(text.len(), |(i, _)| i)]
    }

    pub fn advance(&mut self, frames: u32, pixels: &mut [u8]) -> io::Result<bool> {
        if self.page != 0 || self.row > 1 {
            return Ok(false);
        }
        let before = (self.sample, self.preview().len());
        self.elapsed = self.elapsed.saturating_add(frames);
        if self.row == 1 {
            loop {
                let duration = (SAMPLES[self.sample].chars().count() as f32
                    * (3.0 - self.values[0] as f32 * (2.0 / 9.0)))
                    .ceil() as u32
                    + (301 - 30 * self.values[1]) as u32;
                if self.elapsed < duration {
                    break;
                }
                self.elapsed -= duration;
                self.sample ^= 1;
            }
        }
        if before == (self.sample, self.preview().len()) {
            return Ok(false);
        }
        let visible = self.preview();
        if before.0 == self.sample && before.1 < visible.len() && self.backdrop.get().is_some() {
            let x = visible[..before.1]
                .chars()
                .fold(352, |x, ch| x + if ch.is_ascii() { 21 } else { 42 });
            self.font.line(pixels, &visible[before.1..], x, 714);
        } else {
            self.draw(pixels)?;
        }
        Ok(true)
    }

    fn choices(row: usize) -> [(usize, i32); 2] {
        match row {
            2 => [(21, 972), (22, 1272)],
            3 => [(23, 972), (24, 1242)],
            _ => [(19, 1158), (20, 1338)],
        }
    }

    fn pointer_value(&self, x: i32, dy: i32) -> Option<i32> {
        match (self.page, self.row) {
            (0, 0 | 1) if (975..1425).contains(&x) && (5..=45).contains(&dy) => {
                Some((x - 975) / 45)
            }
            (0, 4..=6) if (913..=1453).contains(&x) && (15..=45).contains(&dy) => {
                Some(((x - 914) / 30).min(16))
            }
            (0, 2 | 3) | (1, _) if (6..=46).contains(&dy) => {
                Self::choices(if self.page == 1 { 8 } else { self.row })
                    .iter()
                    .position(|&(part, left)| {
                        (left..=left + self.atlas.parts[part].w as i32).contains(&x)
                    })
                    .map(|i| i as i32)
            }
            _ => None,
        }
    }

    fn change(&mut self, delta: i32, target: Option<i32>, mixer: &mut Mixer) -> io::Result<()> {
        let (index, max) = match self.page {
            0 => (
                self.row,
                match self.row {
                    0 | 1 => 9,
                    2 | 3 => 1,
                    _ => 16,
                },
            ),
            1 => (SPEAKERS[self.row], 1),
            _ => return Ok(()),
        };
        let old = self.values[index];
        let value = target.unwrap_or_else(|| {
            if matches!(index, 2 | 3) {
                old ^ 1
            } else {
                (old + delta).clamp(0, max)
            }
        });
        if old == value {
            return Ok(());
        }
        self.values[index] = value;
        match index {
            2 | 3 => mixer.play_se(0, "SE_9604", false),
            4 | 5 => mixer.play_se(0, "SE_9600", false),
            6 => {
                mixer.play_voice("S10037_0300_00002.voice")?;
                self.preview_voice = true;
                Ok(())
            }
            _ => mixer.play_se(0, "SE_9605", false),
        }
    }

    pub fn input(
        &mut self,
        action: Action,
        pixels: &mut [u8],
        mixer: &mut Mixer,
    ) -> io::Result<bool> {
        let previous = (self.page, self.row, self.values[0], self.values[1]);
        let mut page_step = 0;
        match action {
            Action::Back => {
                if self.preview_voice {
                    mixer.stop_voice();
                }
                mixer.play_se(0, "SE_9611", false)?;
                return Ok(true);
            }
            Action::Up | Action::Down => {
                let n = ROWS[self.page];
                self.row = (self.row
                    + if matches!(action, Action::Up) {
                        n - 1
                    } else {
                        1
                    })
                    % n;
                mixer.play_se(0, "SE_9600", false)?;
            }
            Action::PageUp => page_step = 2,
            Action::PageDown => page_step = 1,
            Action::Left => self.change(-1, None, mixer)?,
            Action::Right => self.change(1, None, mixer)?,
            Action::Pointer(x, y, pressed) => {
                if pressed && (300..=520).contains(&y) && (70..=270).contains(&x) {
                    page_step = 2;
                } else if pressed && (300..=520).contains(&y) && (1664..=1864).contains(&x) {
                    page_step = 1;
                } else if (314..=1606).contains(&x)
                    && (144..144 + 60 * ROWS[self.page] as i32).contains(&y)
                {
                    let row = (y - 144) as usize / 60;
                    if row != self.row {
                        self.row = row;
                    } else if !pressed {
                        return Ok(false);
                    } else if (806..=870).contains(&x) {
                        self.change(-1, None, mixer)?;
                    } else if (1504..=1568).contains(&x) {
                        self.change(1, None, mixer)?;
                    } else if let Some(value) = self.pointer_value(x, (y - 144) % 60) {
                        self.change(0, Some(value), mixer)?;
                    } else {
                        return Ok(false);
                    }
                } else {
                    return Ok(false);
                }
            }
            Action::Confirm if self.page == 0 && self.row <= 1 => {
                self.elapsed = 0;
                self.sample ^= 1;
            }
            _ => return Ok(false),
        }
        if page_step != 0 {
            self.page = (self.page + page_step) % 3;
            self.row = 0;
            mixer.play_se(0, "SE_9603", false)?;
        }
        if previous != (self.page, self.row, self.values[0], self.values[1]) {
            self.elapsed = 0;
            self.sample ^= 1;
        }
        self.draw(pixels)?;
        Ok(false)
    }

    pub fn draw(&self, pixels: &mut [u8]) -> io::Result<()> {
        if pixels.len() != W * H * 4 {
            return Err(invalid());
        }
        if let Some(backdrop) = self.backdrop.get() {
            pixels.copy_from_slice(backdrop);
        } else {
            self.backdrop.get_or_init(|| pixels.to_vec());
        }
        let mut canvas = Canvas {
            atlas: &self.atlas,
            pixels,
        };
        canvas.window(108, ROWS[self.page]);
        canvas.part(80, 894, 96);
        canvas.part(275, 72, 282);
        canvas.part(276, 1656, 282);
        if self.page == 0 {
            canvas.window(672, 2);
            if self.row <= 1 {
                self.font.line(canvas.pixels, self.preview(), 352, 714);
            }
        }
        for row in 0..ROWS[self.page] {
            let y = 144 + row as i32 * 60;
            let active = row == self.row;
            canvas.row(y, active, self.page != 2);
            match self.page {
                0 => {
                    canvas.part(row, 432, y + 6);
                    match row {
                        0 | 1 => canvas.slider(y + 24, self.values[row], false),
                        2 | 3 => canvas.choices(row, y, self.values[row]),
                        _ => canvas.volume(y + 24, self.values[row]),
                    }
                }
                1 => {
                    let value = self.values[SPEAKERS[row]];
                    canvas.part(8 + row, 504, y + 6);
                    canvas.slider(y + 24, value, true);
                    canvas.choices(8, y, value);
                }
                _ => canvas.host_row(row, y + 6),
            }
        }
        Ok(())
    }
}

// The native option atlas uses top-left placement, unlike Atlas::draw.
struct Canvas<'a> {
    atlas: &'a Atlas,
    pixels: &'a mut [u8],
}

impl Canvas<'_> {
    fn part(&mut self, id: usize, x: i32, y: i32) {
        self.atlas
            .image
            .blit(self.pixels, self.atlas.parts[id], x, y);
    }

    fn sprite(&mut self, id: usize, x: usize, y: usize, opacity: u32, flip: bool, add: bool) {
        let r = self.atlas.parts[id];
        let image = &self.atlas.image;
        for row in 0..r.h.min(H - y) {
            let s = ((r.y + row) * image.w + r.x) * 4;
            let d = ((y + row) * W + x) * 4;
            for col in 0..r.w.min(W - x) {
                let offset = s + 4 * if flip { r.w - 1 - col } else { col };
                let src = &image.rgba[offset..offset + 4];
                let a = src[3] as u32 * opacity / 255;
                let dst = &mut self.pixels[d + col * 4..][..4];
                let remaining = if add { 255 } else { 255 - a };
                for c in 0..3 {
                    dst[c] = ((src[c] as u32 * a + dst[c] as u32 * remaining + 127) / 255).min(255)
                        as u8;
                }
                dst[3] = 255;
            }
        }
    }

    fn window(&mut self, top: i32, rows: usize) {
        let mut y = top;
        for row in 0..rows {
            let base = if row == 0 {
                58
            } else if row + 1 == rows {
                64
            } else {
                61
            };
            self.part(base + 9, 252, y);
            self.sprite(base + 9, 1584, y as usize, 255, true, false);
            self.sprite(base, 252, y as usize, 255, false, true);
            self.sprite(base + 2, 1584, y as usize, 255, false, true);
            for x in (336..1584).step_by(48) {
                self.part(base + 10, x, y);
                self.sprite(base + 1, x as usize, y as usize, 255, false, true);
            }
            y += if base == 61 { 60 } else { 96 };
        }
    }

    fn row(&mut self, y: i32, active: bool, adjustable: bool) {
        let base = if active { 35 } else { 38 };
        self.part(base, 300, y);
        self.part(base + 2, 1572, y);
        let opacity = if active { 128 } else { 51 };
        for x in (348..1572).step_by(48) {
            let mut r = self.atlas.parts[base + 1];
            r.w = r.w.min((1572 - x) as usize);
            self.atlas.image.blit(self.pixels, r, x, y);
            if x + 48 <= 1572 {
                self.sprite(41, x as usize, y as usize, opacity, false, true);
            }
        }
        for x in [360, 816, 1512] {
            self.sprite(42, x, y as usize, opacity, false, true);
        }
        if active && adjustable {
            self.part(54, 804, y - 6);
            self.part(55, 1500, y - 6);
        }
    }

    fn choices(&mut self, row: usize, y: i32, value: i32) {
        for (i, (part, x)) in Options::choices(row).into_iter().enumerate() {
            let alpha = if value == i as i32 { 255 } else { 76 };
            self.sprite(part, x as usize, (y + 6) as usize, alpha, false, false);
        }
    }

    fn slider(&mut self, y: i32, value: i32, switch: bool) {
        self.part(if switch { 29 } else { 25 }, 900, y);
        if switch {
            self.part(45, 937, y - 6);
            self.part(if value == 0 { 53 } else { 52 }, 937, y - 6);
            self.part(30, 1044, y);
        } else {
            self.part(26, 1416, y);
        }
        self.part(31, 972, y);
        let ticks = if switch { 2 } else { 10 };
        let end = if switch { 1012 } else { 1392 };
        for x in (980..end).step_by(12) {
            self.part(32, x, y);
        }
        self.part(33, end, y);
        for i in 0..ticks {
            self.part(34, 984 + i * 45, y - 19);
            self.part(34, 984 + i * 45, y + 21);
        }
        self.part(43, 972 + 45 * value, y - 24);
    }

    fn volume(&mut self, y: i32, value: i32) {
        self.part(27, 900, y);
        self.part(28, 1416, y);
        for i in 0..16 {
            let x = 943 + i * 30;
            self.part(34, x + 14, y - 19);
            self.part(34, x + 14, y + 21);
            self.part(44, x, y - 9);
            let led = if i < 10 {
                46
            } else if i < 14 {
                48
            } else {
                50
            };
            self.part(led + usize::from(i < value), x, y - 9);
        }
    }

    // The host owns raw key bindings, device selection and the window. Show
    // the native page disabled rather than pretend to change host settings.
    fn host_row(&mut self, row: usize, y: i32) {
        let y = y as usize;
        self.sprite(
            87 + row,
            if row == 1 { 558 } else { 543 },
            y,
            100,
            false,
            false,
        );
        let parts: &[(usize, usize)] = match row {
            0 => &[(92, 1165)],
            1 => &[(127, 1078), (128, 1262)],
            2 => &[
                (107, 909),
                (108, 1008),
                (110, 1112),
                (109, 1244),
                (111, 1372),
            ],
            3 => &[(93, 932), (94, 1117), (95, 1270)],
            _ => {
                let width = self.atlas.parts[96].w;
                let cross = self.atlas.parts[106].w;
                let mut x = 1192usize.saturating_sub((width * 8 + cross + 48) / 2);
                for digit in [1, 9, 2, 0, 10, 1, 0, 8, 0] {
                    if digit == 10 {
                        x += 24;
                    }
                    if x >= W {
                        break;
                    }
                    self.sprite(96 + digit, x, y + 6, 100, false, false);
                    x += if digit == 10 { cross + 24 } else { width };
                }
                return;
            }
        };
        for &(part, x) in parts {
            self.sprite(part, x, y, 100, false, false);
        }
    }
}
