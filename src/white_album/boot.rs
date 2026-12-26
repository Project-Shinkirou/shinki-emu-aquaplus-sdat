use crate::{graphics::Image, invalid, movie::Movie, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Boot {
    data: PathBuf,
    current: usize,
    elapsed: u32,
    image: Option<Image>,
    pub movie: Option<Movie>,
}

impl Boot {
    pub fn open(dir: &Path, pixels: &mut [u8]) -> Result<Self> {
        let data = dir
            .parent()
            .and_then(Path::parent)
            .ok_or_else(invalid)?
            .to_owned();
        let image = Image::load(&fs::read(dir.join("Caution_autosave.tex"))?)?;
        if image.rgba.len() != pixels.len() {
            return Err(invalid());
        }
        pixels.copy_from_slice(&image.rgba);
        Ok(Self {
            data,
            current: 0,
            elapsed: 0,
            image: Some(image),
            movie: None,
        })
    }
    pub fn next(&mut self, pixels: &mut [u8]) -> Result<bool> {
        self.current += 1;
        self.elapsed = 0;
        self.image = None;
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&[0, 0, 0, 255]);
        }
        match self.current {
            1..=3 => {
                let name =
                    ["logo_DMMGAMES.tex", "logo_SSMP.tex", "logo_STING.tex"][self.current - 1];
                let image = Image::load(&fs::read(self.data.join(name))?)?;
                if image.rgba.len() != pixels.len() {
                    return Err(invalid());
                }
                self.image = Some(image);
            }
            4 => self.movie = Some(Movie::open(&self.data.join("Movie/AP_logo.movie"))?),
            _ => return Ok(true),
        }
        Ok(false)
    }
    pub fn advance(&mut self, frames: u32, pixels: &mut [u8]) -> Result<(bool, bool)> {
        if let Some(movie) = &mut self.movie {
            return Ok((true, movie.advance(frames, pixels)?));
        }
        if frames == 0 {
            return Ok((false, false));
        }
        let old = self.elapsed;
        self.elapsed = self.elapsed.saturating_add(frames);
        let (total, fade) = if self.current == 0 {
            (600, 15)
        } else {
            (240, 60)
        };
        if self.elapsed >= total {
            return Ok((true, self.next(pixels)?));
        }
        let opacity = |n: u32| {
            let intro = if self.current == 0 { fade } else { n.min(fade) };
            intro.min(total - n) * 255 / fade
        };
        let level = opacity(self.elapsed);
        if opacity(old) == level {
            return Ok((false, false));
        }
        let image = self.image.as_ref().ok_or_else(invalid)?;
        for (dst, src) in pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(image.rgba.as_chunks::<4>().0)
        {
            for channel in 0..3 {
                dst[channel] = (src[channel] as u32 * level / 255) as u8;
            }
        }
        Ok((true, false))
    }
}
