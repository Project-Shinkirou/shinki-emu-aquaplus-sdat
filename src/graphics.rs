use crate::{invalid, take, texture::Texture, word, Archive, Result};
use std::collections::HashMap;

pub const W: usize = 1920;
pub const H: usize = 1080;
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}
#[derive(Clone, Copy)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}
impl Image {
    pub fn load(data: &[u8]) -> Result<Self> {
        let tex = Texture::read(data)?;
        Ok(Self {
            w: tex.width as usize,
            h: tex.height as usize,
            rgba: tex.pixels.into_owned(),
        })
    }
    pub fn whole(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            w: self.w,
            h: self.h,
        }
    }
    pub fn blit(&self, dst: &mut [u8], r: Rect, x: i32, y: i32) {
        let left = (-x).max(0) as usize;
        let right = r.w.min((W as i32 - x).max(0) as usize);
        if right <= left {
            return;
        }
        for row in (-y).max(0) as usize..r.h.min((H as i32 - y).max(0) as usize) {
            let s = ((r.y + row) * self.w + r.x + left) * 4;
            let d = ((row as i32 + y) as usize * W + (left as i32 + x) as usize) * 4;
            let n = (right - left) * 4;
            for (a, b) in self.rgba[s..s + n]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst[d..d + n].as_chunks_mut::<4>().0)
            {
                match a[3] {
                    0 => (),
                    255 => b.copy_from_slice(a),
                    alpha => {
                        let t = alpha as u16;
                        for c in 0..3 {
                            b[c] = ((a[c] as u16 * t + b[c] as u16 * (255 - t) + 127) / 255) as u8;
                        }
                        b[3] = 255;
                    }
                }
            }
        }
    }
}
fn float(data: &mut &[u8]) -> Result<f32> {
    let n = f32::from_bits(word(data)?);
    if !n.is_finite() {
        return Err(invalid());
    }
    Ok(n)
}
fn rect(img: &Image, x: f32, y: f32, w: usize, h: usize) -> Result<Rect> {
    let x = (x * img.w as f32).round() as usize;
    let y = (y * img.h as f32).round() as usize;
    if x > img.w || y > img.h || w > img.w - x || h > img.h - y {
        return Err(invalid());
    }
    Ok(Rect { x, y, w, h })
}
pub struct Atlas {
    pub(crate) image: Image,
    pub(crate) parts: Vec<Rect>,
}
impl Atlas {
    pub fn load(data: &[u8]) -> Result<Self> {
        let image = Image::load(data)?;
        let offset = (word(&mut &data[20..])? as usize)
            .checked_add(7)
            .ok_or_else(invalid)?
            & !7;
        let mut p = data.get(offset..).ok_or_else(invalid)?;
        if take(&mut p, 20)? != b"Parts               " {
            return Err(invalid());
        }
        let size = word(&mut p)? as usize;
        let mut p = take(&mut p, size.checked_sub(24).ok_or_else(invalid)?)?;
        let count = word(&mut p)? as usize;
        if count > p.len() / 32 {
            return Err(invalid());
        }
        let mut parts = Vec::with_capacity(count);
        for _ in 0..count {
            take(&mut p, 8)?;
            let w = float(&mut p)? as usize;
            let h = float(&mut p)? as usize;
            parts.push(rect(&image, float(&mut p)?, float(&mut p)?, w, h)?);
            take(&mut p, 8)?;
        }
        Ok(Self { image, parts })
    }
    pub fn draw(&self, dst: &mut [u8], part: usize, cx: i32, cy: i32) -> Result<()> {
        let r = *self.parts.get(part).ok_or_else(invalid)?;
        self.image
            .blit(dst, r, cx - r.w as i32 / 2, cy - r.h as i32 / 2);
        Ok(())
    }
}

#[path = "font.rs"]
mod font;
pub(crate) use font::FontSet;

pub struct Font {
    pages: Vec<Image>,
    glyphs: HashMap<u32, (usize, Rect)>,
    height: i32,
    faces: font::Faces,
}
impl Font {
    pub fn load(pack: &mut Archive, names: &[&str]) -> Result<Self> {
        // Atlas cells include padding. The filename gives the nominal type size.
        let height = names
            .first()
            .and_then(|name| name.strip_prefix("ch"))
            .and_then(|name| name.split_once("px"))
            .and_then(|(size, _)| size.parse::<i32>().ok())
            .filter(|size| (1..=42).contains(size))
            .unwrap_or(42);
        let mut pages = Vec::new();
        let mut glyphs = HashMap::new();
        for name in names {
            let data = pack.read(name)?;
            let mut src = &data[..];
            if take(&mut src, 20)? != b"Table               " {
                return Err(invalid());
            }
            let size = word(&mut src)? as usize;
            let tex = data
                .get(size.checked_add(7).ok_or_else(invalid)? & !7..)
                .ok_or_else(invalid)?;
            let img = Image::load(tex)?;
            let cell = word(&mut src)? as usize;
            let count = word(&mut src)?;
            for _ in 0..count {
                let key = word(&mut src)?;
                let r = rect(&img, float(&mut src)?, float(&mut src)?, cell, cell)?;
                glyphs.insert(key, (pages.len(), r));
            }
            pages.push(img);
        }
        Ok(Self {
            pages,
            glyphs,
            height,
            faces: font::Faces::default(),
        })
    }
    pub fn line(&self, dst: &mut [u8], text: &str, mut x: i32, y: i32) {
        // Keep the same grid as the incremental options preview.
        if y <= -(H as i32) || y >= H as i32 {
            return;
        }
        for ch in text.chars() {
            if x >= W as i32 {
                break;
            }
            let advance = if ch.is_ascii() {
                (self.height + 1) / 2
            } else {
                self.height
            };
            if x <= -(W as i32) {
                x += advance;
                continue;
            }
            let key = ch
                .encode_utf8(&mut [0; 4])
                .as_bytes()
                .iter()
                .fold(0u32, |n, &b| n << 8 | b as u32);
            let atlas = self.glyphs.get(&key);
            if !self
                .faces
                .draw(dst, ch, (x, y), (advance, self.height), atlas.is_some())
            {
                if let Some(&(page, r)) = atlas {
                    self.pages[page].blit(dst, r, x, y);
                }
            }
            x += advance;
        }
    }
}
