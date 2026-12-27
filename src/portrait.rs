mod lip;
mod model;
mod raster;

use crate::{invalid, take, texture::expand, word, Archive, Pack};
use model::Model;
use std::{collections::HashMap, io::Result};

use crate::graphics::{H, W};

#[derive(Default)]
struct Composite {
    base: Option<(roukaku_media_core::OwnedPixelBuffer, usize, usize)>,
    pixels: Vec<u8>,
    mouths: [Option<u32>; 2],
}

pub(crate) struct Portraits {
    composite: Composite,
    archive: Archive,
    table: std::sync::Arc<lip::LipTable>,
    preload: crate::archive::Preload<Pose, Actor>,
    envelopes: Archive,
    voice: Option<lip::Envelope>,
    actors: [Option<Actor>; 2],
}

#[derive(Clone, PartialEq)]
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
            table: std::sync::Arc::new(lip::LipTable::read(table)?),
            preload: Default::default(),
            envelopes,
            voice: None,
            actors: [None, None],
            composite: Composite::default(),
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

    pub(crate) fn prefetch(&mut self, pose: Pose) {
        if self.actors.iter().flatten().any(|a| a.name == pose.name) {
            return;
        }
        let table = self.table.clone();
        self.preload.start(
            pose.clone(),
            &mut self.archive,
            &format!("{}.pck", pose.name),
            move |bytes| Actor::load(&bytes, pose, &table),
        );
    }

    pub(crate) fn show(
        &mut self,
        slot: usize,
        pose: Pose,
        recolor: bool,
        transform: impl FnOnce(&mut [u8]),
    ) -> Result<()> {
        self.composite.base = None;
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
            let mut next = match self.preload.take(&pose) {
                Some(actor) => actor,
                None => {
                    let bytes = self.archive.read(&format!("{}.pck", pose.name))?;
                    Actor::load(&bytes, pose, &self.table)?
                }
            };
            transform(&mut next.atlas.pixels);
            *actor = Some(next);
        }
        Ok(())
    }

    pub(crate) fn hide(&mut self, mask: i32) {
        for actor in &mut self.actors {
            if actor.as_ref().is_some_and(|a| a.mask & mask != 0) {
                self.composite.base = None;
                *actor = None;
            }
        }
    }

    fn mouths(&self) -> [Option<u32>; 2] {
        std::array::from_fn(|i| {
            let a = self.actors[i].as_ref()?;
            self.voice
                .as_ref()?
                .mouth(a.mask, a.mouths.get(&a.expression)?)
        })
    }

    pub(crate) fn draw_full(&self, pixels: &mut [u8]) {
        for (actor, mouth) in self.actors.iter().zip(self.mouths()) {
            if let Some(a) = actor {
                a.model.draw(&a.atlas, pixels, mouth, 0..H);
            }
        }
    }

    pub(crate) fn draw_crop(
        &mut self,
        pixels: &mut [u8],
        bg: &crate::gpu::BackgroundImage,
        x: usize,
        y: usize,
    ) {
        let stride = W * 4;
        let origin = (y * bg.w + x) * 4;
        let restore = |out: &mut [u8], rows: std::ops::Range<usize>| {
            if bg.w == W {
                out.copy_from_slice(
                    &bg.pixels()[origin + rows.start * stride..origin + rows.end * stride],
                );
            } else {
                for (row, dest) in rows.zip(out.chunks_exact_mut(stride)) {
                    let start = origin + row * bg.w * 4;
                    dest.copy_from_slice(&bg.pixels()[start..start + stride]);
                }
            }
        };
        if self.actors.iter().all(Option::is_none) {
            restore(pixels, 0..H);
            return;
        }
        let mouths = self.mouths();
        let cache = &mut self.composite;
        let mut rows = std::ops::Range { start: H, end: 0 };
        // Retaining the allocation prevents address reuse after a scene change.
        if !cache.base.as_ref().is_some_and(|(base, offset, width)| {
            base.as_slice().as_ptr() == bg.pixels().as_ptr() && *offset == origin && *width == bg.w
        }) {
            cache.base = Some((bg.rgba.clone(), origin, bg.w));
            cache.pixels.resize(pixels.len(), 0);
            rows = 0..H;
        } else {
            // Restore both the old and new mouth. Repaint every intersecting
            // layer in original order to preserve alpha and overlapping actors.
            for (i, actor) in self.actors.iter().enumerate() {
                if let Some(a) = actor {
                    if mouths[i] != cache.mouths[i] {
                        for id in [mouths[i], cache.mouths[i]].into_iter().flatten() {
                            a.model.mouth_rows(id, &mut rows);
                        }
                    }
                }
            }
        }
        if !rows.is_empty() {
            let bytes = rows.start * W * 4..rows.end * W * 4;
            let out = &mut cache.pixels[bytes];
            restore(out, rows.clone());
            let actors = &self.actors;
            let paint = |dest: &mut [u8], start: usize| {
                let clip = start..start + dest.len() / stride;
                for (actor, mouth) in actors.iter().zip(mouths) {
                    if let Some(a) = actor {
                        a.model.draw(&a.atlas, dest, mouth, clip.clone());
                    }
                }
            };
            // Disjoint scanlines preserve triangle order and floating point
            // interpolation. The caller handles the first band.
            let workers = std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(4)
                .min((rows.len() / 192).max(1));
            if workers == 1 {
                paint(out, rows.start);
            } else {
                let band = rows.len().div_ceil(workers);
                let mut retry = false;
                std::thread::scope(|scope| {
                    let mut chunks = out.chunks_mut(band * stride);
                    let first = chunks.next().unwrap();
                    for (i, chunk) in chunks.enumerate() {
                        let start = rows.start + (i + 1) * band;
                        let work = &paint;
                        if std::thread::Builder::new()
                            .spawn_scoped(scope, move || work(chunk, start))
                            .is_err()
                        {
                            retry = true;
                            break;
                        }
                    }
                    paint(first, rows.start);
                });
                if retry {
                    restore(out, rows.clone());
                    paint(out, rows.start);
                }
            }
        }
        cache.mouths = mouths;
        pixels.copy_from_slice(&cache.pixels);
    }

    pub(crate) fn advance(&mut self, frames: u32) -> bool {
        let previous_mouths = self.mouths();
        let mut changed = false;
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
            if next != previous
                && clip
                    .tracks
                    .chunks_exact(clip.frames)
                    .any(|samples| samples[next].to_bits() != samples[previous].to_bits())
            {
                self.composite.base = None;
                actor.model.pose(clip, next, actor.center);
                changed = true;
            }
        }
        changed || previous_mouths != self.mouths()
    }
}
