use crate::{
    graphics::{Atlas, Font, W},
    invalid,
    runtime::Action,
    Result,
};
use std::{fs, path::Path};

pub(super) enum Selection {
    Ignore,
    Move(usize),
    Choose(usize),
    Cancel,
}

pub(super) fn select(current: usize, action: Action) -> Selection {
    let page = current / 10;
    let cell = current % 10;
    match action {
        Action::Back => Selection::Cancel,
        Action::Confirm => Selection::Choose(current),
        Action::Up => Selection::Move(page * 10 + (cell + 9) % 10),
        Action::Down => Selection::Move(page * 10 + (cell + 1) % 10),
        Action::Left | Action::Right => Selection::Move(page * 10 + (cell + 5) % 10),
        Action::PageUp => Selection::Move((current + 90) % 100),
        Action::PageDown => Selection::Move((current + 10) % 100),
        Action::Pointer(x, y, pressed) if (912..1872).contains(&x) && (110..=178).contains(&y) => {
            if pressed {
                Selection::Move((x as usize - 912) / 96 * 10 + cell)
            } else {
                Selection::Ignore
            }
        }
        Action::Pointer(x, y, pressed) if (46..1872).contains(&x) && (190..910).contains(&y) => {
            let n = page * 10 + (x as usize - 46) / 913 * 5 + (y as usize - 190) / 144;
            if pressed {
                Selection::Choose(n)
            } else if n != current {
                Selection::Move(n)
            } else {
                Selection::Ignore
            }
        }
        _ => Selection::Ignore,
    }
}

pub(super) struct Slots {
    atlas: Atlas,
    directory: Option<std::path::PathBuf>,
}
impl Slots {
    pub fn open(dir: &Path, directory: Option<std::path::PathBuf>) -> Result<Self> {
        let atlas = Atlas::load(&fs::read(dir.join("SaveLoad.tex"))?)?;
        if atlas.parts.len() < 72 {
            return Err(invalid());
        }
        Ok(Self { atlas, directory })
    }
    pub fn draw(&self, pixels: &mut [u8], font: &Font, current: usize, save: bool) -> Result<()> {
        let page = current / 10;
        self.atlas.draw(pixels, usize::from(!save), 291, 64)?;
        self.atlas.draw(pixels, 2, 245, 270)?;
        for i in 0..10 {
            let x = 48 + 912 * (i / 5) as i32;
            let y = 192 + 144 * (i % 5) as i32;
            let slot = page * 10 + i;
            self.atlas.draw(pixels, 14, x + 455, y + 70)?;
            if let Some(path) = self
                .directory
                .as_ref()
                .map(|p| p.join(format!("slot-{slot}.json")))
                .filter(|p| p.is_file())
            {
                let data = fs::read(path)?;
                let save: super::player::Save =
                    serde_json::from_slice(&data).map_err(std::io::Error::other)?;
                let (day, text) = save.preview();
                let line: String = text.chars().take(13).collect();
                font.line(pixels, &format!("DAY {}", day + 1), x + 310, y + 14);
                font.line(pixels, &line, x + 310, y + 70);
                if let Some(rgb) = save.thumbnail() {
                    for (j, row) in rgb.as_chunks::<{ 240 * 3 }>().0.iter().enumerate() {
                        let at = ((y as usize + 4 + j) * W + x as usize + 48) * 4;
                        for (dst, src) in pixels[at..at + 960]
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip(row.as_chunks::<3>().0)
                        {
                            dst[..3].copy_from_slice(src);
                        }
                    }
                }
            } else {
                self.atlas.draw(pixels, 6, x + 168, y + 71)?;
            }
            for (j, digit) in format!("{:03}", slot + 1).bytes().enumerate() {
                self.atlas.draw(
                    pixels,
                    35 + usize::from(digit - b'0'),
                    x + 10 + 10 * j as i32,
                    y + 128,
                )?;
            }
            if current != slot {
                for row in y..y + 141 {
                    let offset = (row as usize * W + x as usize) * 4;
                    for px in pixels[offset..offset + 911 * 4].as_chunks_mut::<4>().0 {
                        for c in &mut px[..3] {
                            *c /= 2;
                        }
                    }
                }
            } else {
                self.atlas.draw(pixels, 7, x + 23, y + 63)?;
            }
            self.atlas.draw(
                pixels,
                if i == page { 25 + i } else { 15 + i },
                960 + 96 * i as i32,
                144,
            )?;
        }
        Ok(())
    }
}
