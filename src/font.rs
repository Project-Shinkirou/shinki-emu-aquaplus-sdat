use super::{Font, Image};
use ab_glyph::{point, Font as _, FontArc, ScaleFont};
use std::{
    cell::RefCell,
    collections::HashMap,
    fs::File,
    io::{self, Read},
    path::Path,
};

const MAX_FILE_SIZE: u64 = 64 * 1024 * 1024;
const CACHE_LIMIT: usize = 2048;

#[derive(Clone, Default)]
pub(crate) struct FontSet {
    primary: Option<FontArc>,
    fallback: Option<FontArc>,
}

#[derive(Default)]
pub(super) struct Faces {
    fonts: FontSet,
    cache: RefCell<HashMap<char, Option<Bitmap>>>,
}

struct Bitmap {
    image: Image,
    left: i32,
    top: i32,
}

impl FontSet {
    pub(crate) fn load(primary: Option<&Path>, fallback: Option<&Path>) -> io::Result<Self> {
        fn load(path: &Path) -> io::Result<FontArc> {
            let file = File::open(path)?;
            let size = file.metadata()?.len();
            let too_large = || io::Error::new(io::ErrorKind::InvalidData, "font exceeds 64 MiB");
            if size > MAX_FILE_SIZE {
                return Err(too_large());
            }
            let mut bytes = Vec::with_capacity(size as usize);
            file.take(MAX_FILE_SIZE + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_FILE_SIZE {
                return Err(too_large());
            }
            FontArc::try_from_vec(bytes)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid outline font"))
        }
        let fallback = if fallback == primary { None } else { fallback };
        Ok(Self {
            primary: primary.map(load).transpose()?,
            fallback: fallback.map(load).transpose()?,
        })
    }
}

impl Font {
    /// Resolve each character against the override, game atlas, then fallback.
    pub(crate) fn set_fonts(&mut self, fonts: &FontSet) {
        self.faces.fonts = fonts.clone();
        self.faces.cache.get_mut().clear();
    }
}

impl Faces {
    pub(super) fn draw(
        &self,
        dst: &mut [u8],
        ch: char,
        (x, y): (i32, i32),
        (advance, height): (i32, i32),
        in_atlas: bool,
    ) -> bool {
        if self.fonts.primary.is_none() && (in_atlas || self.fonts.fallback.is_none()) {
            return false;
        }
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= CACHE_LIMIT && !cache.contains_key(&ch) {
            cache.clear();
        }
        // Atlas coverage and grid advance are immutable for each character.
        let bitmap = cache.entry(ch).or_insert_with(|| {
            self.fonts
                .primary
                .iter()
                .chain(self.fonts.fallback.iter().filter(|_| !in_atlas))
                .find_map(|face| rasterize(face, ch, advance, height as f32))
        });
        let Some(bitmap) = bitmap else {
            return false;
        };
        bitmap
            .image
            .blit(dst, bitmap.image.whole(), x + bitmap.left, y + bitmap.top);
        true
    }
}

fn rasterize(face: &FontArc, ch: char, advance: i32, height: f32) -> Option<Bitmap> {
    let scaled = face.as_scaled(height);
    let id = scaled.glyph_id(ch);
    if id.0 == 0 {
        return None;
    }
    let origin = point(
        (advance as f32 - scaled.h_advance(id)) * 0.5,
        scaled.ascent(),
    );
    let outline = face.outline_glyph(id.with_scale_and_position(height, origin))?;
    let bounds = outline.px_bounds();
    // Reject pathological bearings or sizes before the rasterizer allocates.
    let limit = height * 2.0;
    if !(-limit..=limit).contains(&bounds.min.x)
        || !(-limit..=limit).contains(&bounds.min.y)
        || !(1.0..=limit).contains(&bounds.width())
        || !(1.0..=limit).contains(&bounds.height())
    {
        return None;
    }
    let w = bounds.width() as usize;
    let h = bounds.height() as usize;
    let mut rgba = vec![0; w * h * 4];
    outline.draw(|x, y, coverage| {
        let offset = (y as usize * w + x as usize) * 4;
        let alpha = (coverage * 255.0).round() as u8;
        rgba[offset..offset + 4].copy_from_slice(&[255, 255, 255, alpha]);
    });
    Some(Bitmap {
        image: Image { w, h, rgba },
        left: bounds.min.x as i32,
        top: bounds.min.y as i32,
    })
}
