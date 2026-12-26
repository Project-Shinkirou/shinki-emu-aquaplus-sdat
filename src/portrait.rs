mod model;
mod raster;

use crate::{graphics::W, invalid, take, texture::expand, word, Archive, Pack};
use model::Model;
use std::{collections::HashMap, io::Result, path::Path};

pub(crate) struct Portraits {
    archive: Archive,
    actors: [Option<Actor>; 2],
}

struct Actor {
    mask: i32,
    pose: i32,
    center: f32,
    model: Model,
    atlas: Atlas,
    clips: HashMap<i32, Clip>,
    expression: i32,
    ticks: usize,
}

struct Atlas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

struct Clip {
    controls: usize,
    frames: usize,
    ticks_per_frame: usize,
    tracks: Vec<f32>,
}

fn decompress(mut bytes: &[u8], expected: Option<usize>) -> Result<Vec<u8>> {
    if take(&mut bytes, 4)? != b"LZ77" {
        return Err(invalid());
    }
    let size = word(&mut &bytes[..])? as usize;
    if size > 128 * 1024 * 1024 || expected.is_some_and(|n| n != size) {
        return Err(invalid());
    }
    expand(bytes, size)
}

impl Atlas {
    fn read(mut bytes: &[u8]) -> Result<Self> {
        if word(&mut bytes)? != 0x4000 {
            return Err(invalid());
        }
        let _flags = word(&mut bytes)?;
        let len = word(&mut bytes)? as usize;
        let size = word(&mut bytes)?;
        let width = (size & 0xffff) as usize;
        let height = (size >> 16) as usize;
        if width == 0 || height == 0 {
            return Err(invalid());
        }
        let pixels = decompress(take(&mut bytes, len)?, Some(width * height * 4))?;
        Ok(Self {
            width,
            height,
            pixels,
        })
    }
}

impl Clip {
    // BMAM v3 stores one contiguous array of samples per channel.
    fn read(mut bytes: &[u8], layers: usize) -> Result<Self> {
        if take(&mut bytes, 4)? != b"BMAM" || word(&mut bytes)? != 3 {
            return Err(invalid());
        }
        let ticks_per_frame = match f32::from_bits(word(&mut bytes)?) {
            60.0 => 1,
            30.0 => 2,
            _ => return Err(invalid()),
        };
        let channels = word(&mut bytes)? as usize;
        let controls = word(&mut bytes)? as usize;
        if word(&mut bytes)? as usize != layers || channels != controls + layers + 29 {
            return Err(invalid());
        }
        let frames = word(&mut bytes)? as usize;
        take(&mut bytes, 96)?;
        if frames == 0
            || !bytes.len().is_multiple_of(4)
            || channels.checked_mul(frames) != Some(bytes.len() / 4)
        {
            return Err(invalid());
        }
        let tracks = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&v| f32::from_le_bytes(v))
            .collect();
        Ok(Self {
            controls,
            frames,
            ticks_per_frame,
            tracks,
        })
    }

    fn sample(&self, channel: usize, frame: usize) -> f32 {
        self.tracks[channel * self.frames + frame]
    }
}

impl Actor {
    fn load(bytes: &[u8], mask: i32, pose: i32, center: f32, expression: i32) -> Result<Self> {
        let pack = Pack::parse(bytes)?;
        let mut files = HashMap::new();
        for item in pack.entries() {
            let (name, data) = item?;
            files.insert(name.to_ascii_lowercase(), data);
        }
        let file = |name: &[u8]| files.get(name).copied().ok_or_else(invalid);
        let height = std::str::from_utf8(file(b"height.txt")?)
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .filter(|&v| v > 0)
            .ok_or_else(invalid)?;
        let mut model = Model::read(&decompress(file(b"face.lz7")?, None)?, height as f32 * 1.5)?;
        let atlas = Atlas::read(file(b"tex_all.tex")?)?;
        let mut clips = HashMap::new();
        for (name, data) in files {
            if let Some(number) = name.strip_suffix(b".amb") {
                let key = std::str::from_utf8(number)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(invalid)?;
                clips.insert(key, Clip::read(data, model.layer_count())?);
            }
        }
        model.pose(clips.get(&expression).ok_or_else(invalid)?, 0, center);
        Ok(Self {
            mask,
            pose,
            center,
            model,
            atlas,
            clips,
            expression,
            ticks: 0,
        })
    }
}

impl Portraits {
    pub(crate) fn open(root: &Path) -> Result<Self> {
        Ok(Self {
            archive: Archive::open(&root.join("Data/Game/MP/C.pck"))?,
            actors: [None, None],
        })
    }

    pub(crate) fn show(&mut self, args: &[i32], time: i32) -> Result<()> {
        let &[mask, code, position, slot, ..] = args else {
            return Err(invalid());
        };
        let actor = self.actors.get_mut(slot as usize).ok_or_else(invalid)?;
        let speaker = match mask.trailing_zeros() {
            0 => 13,
            bit @ 1..=13 => bit - 1,
            _ => return Err(invalid()),
        };
        let mut pose = code % 100_000 / 100;
        // Time mode 8 selects the alternate outfit for these speakers.
        if time == 8 && code < 100_000 && matches!(speaker, 0 | 1 | 6) {
            pose = pose / 10 * 10 + 1;
        }
        let expression = code % 100 * 10;
        let center = match position {
            0 => W as f32 * 0.25,
            1 | 3 => W as f32 * 0.5,
            2 => W as f32 * 0.75,
            _ => return Err(invalid()),
        };
        if let Some(current) = actor.as_mut().filter(|a| a.mask == mask && a.pose == pose) {
            let clip = current.clips.get(&expression).ok_or_else(invalid)?;
            current.center = center;
            current.expression = expression;
            current.ticks = 0;
            current.model.pose(clip, 0, center);
        } else {
            let bytes = self.archive.read(&format!("C{speaker:x}{pose:03}.pck"))?;
            *actor = Some(Actor::load(&bytes, mask, pose, center, expression)?);
        }
        Ok(())
    }

    pub(crate) fn hide(&mut self, mask: i32) {
        for actor in &mut self.actors {
            if actor.as_ref().is_some_and(|a| a.mask & mask != 0) {
                *actor = None;
            }
        }
    }

    pub(crate) fn draw(&self, pixels: &mut [u8]) {
        for actor in self.actors.iter().flatten() {
            actor.model.draw(&actor.atlas, pixels);
        }
    }

    pub(crate) fn advance(&mut self, frames: u32) -> bool {
        let mut changed = false;
        for actor in self.actors.iter_mut().flatten() {
            let clip = &actor.clips[&actor.expression];
            let ticks = actor
                .ticks
                .saturating_add(frames as usize)
                .min((clip.frames - 1) * clip.ticks_per_frame);
            let next = ticks / clip.ticks_per_frame;
            let previous = actor.ticks / clip.ticks_per_frame;
            actor.ticks = ticks;
            if next != previous {
                actor.model.pose(clip, next, actor.center);
                changed = true;
            }
        }
        changed
    }
}
