use crate::{
    graphics::{Atlas, W},
    runtime::Action,
    Result,
};
use std::{fs, path::Path};

pub(super) struct Toolbar {
    atlas: Atlas,
    selected: Option<usize>,
}
pub(super) enum Command {
    None,
    Redraw,
    Activate(usize),
}
impl Toolbar {
    pub fn open(dir: &Path) -> Result<Self> {
        let atlas = Atlas::load(&fs::read(dir.join("MouseSelect.tex"))?)?;
        if atlas.parts.len() < 14 || atlas.parts[12].h < 94 || atlas.parts[12].w == 0 {
            return Err(crate::invalid());
        }
        Ok(Self {
            atlas,
            selected: None,
        })
    }
    pub fn input(&mut self, action: Action) -> Command {
        let before = self.selected;
        self.selected = match action {
            Action::Back => {
                if before.is_some() {
                    None
                } else {
                    Some(3)
                }
            }
            Action::Left if before.is_some() => Some((before.unwrap() + 7) % 8),
            Action::Right if before.is_some() => Some((before.unwrap() + 1) % 8),
            Action::Confirm if before.is_some() => {
                self.selected = None;
                return Command::Activate(before.unwrap());
            }
            Action::Pointer(x, y, pressed) if (192..1728).contains(&x) && (0..96).contains(&y) => {
                let id = (x as usize - 192) / 192;
                if pressed && (26..71).contains(&y) {
                    self.selected = None;
                    return Command::Activate(id);
                }
                Some(id)
            }
            Action::Pointer(_, _, _) => None,
            _ => return Command::None,
        };
        if before == self.selected {
            Command::None
        } else {
            Command::Redraw
        }
    }
    pub fn close(&mut self) {
        self.selected = None;
    }
    pub fn draw(&self, pixels: &mut [u8], active: Option<usize>) -> Result<()> {
        let Some(selected) = self.selected else {
            return Ok(());
        };
        self.atlas.draw(pixels, 11, 187, 47)?;
        for y in 0..94 {
            let rect = self.atlas.parts[12];
            let row = (rect.y + y) * self.atlas.image.w + rect.x;
            for x in 255..1666 {
                let i = (row + (x - 255) * rect.w / 1411) * 4;
                let d = (y * W + x) * 4;
                let a = self.atlas.image.rgba[i + 3] as u16;
                for channel in 0..3 {
                    pixels[d + channel] = ((pixels[d + channel] as u16 * (255 - a)
                        + self.atlas.image.rgba[i + channel] as u16 * a)
                        / 255) as u8;
                }
            }
        }
        self.atlas.draw(pixels, 13, 1733, 47)?;
        for i in 0..8 {
            let x = 288 + i as i32 * 192;
            if i == selected || Some(i) == active {
                self.atlas.draw(pixels, 8, x - 72, 48)?;
                self.atlas.draw(pixels, 9, x, 48)?;
                self.atlas.draw(pixels, 10, x + 72, 48)?;
            }
            self.atlas.draw(pixels, i, x, 48)?;
        }
        Ok(())
    }
}
