mod lip;
mod model;
mod raster;

use crate::{invalid, take, texture::expand, word, Archive, Pack};
use model::Model;
use std::{collections::HashMap, io::Result};

pub(crate) struct Portraits {
    archive: Archive,
    table: lip::LipTable,
    envelopes: Archive,
    voice: Option<lip::Envelope>,
    actors: [Option<Actor>; 2],
}

pub(crate) struct Pose {
    pub mask: i32,
    pub name: String,
    pub center: f32,
    pub expression: i32,
}

struct Actor {
    mask: i32,
    name: String,
    center: f32,
    model: Model,
    atlas: Atlas,
    clips: HashMap<i32, Clip>,
    expression: i32,
    ticks: usize,
    mouths: HashMap<i32, lip::Cycle>,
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
    fn load(bytes: &[u8], pose: Pose, table: &lip::LipTable) -> Result<Self> {
        let Pose {
            mask,
            name,
            center,
            expression,
        } = pose;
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
        let mut mouths = HashMap::new();
        for (name_bytes, &data) in &files {
            let name = name_bytes.as_slice();
            if let Some(number) = name.strip_suffix(b".amb") {
                let key = std::str::from_utf8(number)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(invalid)?;
                clips.insert(key, Clip::read(data, model.layer_count())?);
            }
        }
        for &expression in clips.keys() {
            if let Some(cycle) = table.sequence(&name, expression, &files)? {
                mouths.insert(expression, cycle);
            }
        }
        model.pose(clips.get(&expression).ok_or_else(invalid)?, 0, center);
        Ok(Self {
            mask,
            name,
            center,
            model,
            atlas,
            clips,
            expression,
            ticks: 0,
            mouths,
        })
    }
}

impl Portraits {
    pub(crate) fn new(archive: Archive, table: &[u8], envelopes: Archive) -> Result<Self> {
        Ok(Self {
            archive,
            table: lip::LipTable::read(table)?,
            envelopes,
            voice: None,
            actors: [None, None],
        })
    }

    pub(crate) fn speak(&mut self, mask: i32, key: &str) -> Result<()> {
        self.voice = Some(lip::Envelope::read(
            self.envelopes.read(&format!("{key}.env"))?,
            mask,
        )?);
        Ok(())
    }

    pub(crate) fn silence(&mut self) {
        self.voice = None;
    }

    pub(crate) fn show(
        &mut self,
        slot: usize,
        pose: Pose,
        recolor: bool,
        transform: impl FnOnce(&mut [u8]),
    ) -> Result<()> {
        let actor = self.actors.get_mut(slot).ok_or_else(invalid)?;
        if let Some(current) = actor.as_mut().filter(|a| !recolor && a.name == pose.name) {
            let Pose {
                mask,
                center,
                expression,
                ..
            } = pose;
            current.mask = mask;
            let clip = current.clips.get(&expression).ok_or_else(invalid)?;
            current.center = center;
            current.expression = expression;
            current.ticks = 0;
            current.model.pose(clip, 0, center);
        } else {
            let bytes = self.archive.read(&format!("{}.pck", pose.name))?;
            let mut next = Actor::load(&bytes, pose, &self.table)?;
            transform(&mut next.atlas.pixels);
            *actor = Some(next);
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
            let mouth = self
                .voice
                .as_ref()
                .and_then(|voice| voice.mouth(actor.mask, actor.mouths.get(&actor.expression)?));
            actor.model.draw(&actor.atlas, pixels, mouth);
        }
    }

    pub(crate) fn advance(&mut self, frames: u32) -> bool {
        let mut changed = self.voice.is_some();
        if self.voice.as_mut().is_some_and(|v| !v.advance(frames)) {
            self.voice = None;
        }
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
