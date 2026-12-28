use crate::{invalid, take, word, Archive};
use ogg::reading::PacketReader;
use opus_decoder::OpusDecoder;
use std::io::{self, Cursor, ErrorKind, SeekFrom};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Bus {
    Music,
    Voice,
    Effect(u32),
}

pub struct Mixer {
    music: Archive,
    voice: Vec<Archive>,
    effects: Vec<Archive>,
    pub levels: [f32; 3],
    pub(crate) playback: Arc<Mutex<Playback>>,
}

pub(crate) struct Playback {
    tracks: BTreeMap<Bus, Track>,
    pub(crate) levels: [f32; 3],
    paused: bool,
}

impl Mixer {
    pub fn new(music: Archive, voice: Vec<Archive>, effects: Vec<Archive>) -> Self {
        Self {
            music,
            voice,
            effects,
            levels: [1.0; 3],
            playback: Arc::new(Mutex::new(Playback {
                tracks: BTreeMap::new(),
                levels: [1.0; 3],
                paused: false,
            })),
        }
    }

    fn play(&mut self, bus: Bus, name: &str, looping: bool) -> io::Result<()> {
        let (archives, ext): (&mut [Archive], _) = match bus {
            Bus::Music => (std::slice::from_mut(&mut self.music), "bgm"),
            Bus::Voice => (&mut self.voice, "voice"),
            Bus::Effect(_) => (&mut self.effects, "se"),
        };
        let filename;
        let name = if name.contains('.') {
            name
        } else {
            filename = format!("{name}.{ext}");
            &filename
        };
        let bytes = archives
            .iter_mut()
            .find_map(|archive| match archive.read(name) {
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                other => Some(other),
            })
            .ok_or_else(|| io::Error::new(ErrorKind::NotFound, name.to_owned()))??;
        let track = Track::open(bytes, looping)?;
        self.playback.lock().unwrap().tracks.insert(bus, track);
        Ok(())
    }

    pub fn pause_bgm(&mut self, paused: bool) {
        self.playback.lock().unwrap().paused = paused;
    }
    pub fn bgm_playing(&self) -> bool {
        self.playback
            .lock()
            .unwrap()
            .tracks
            .contains_key(&Bus::Music)
    }

    pub fn play_bgm(&mut self, name: &str, looping: bool) -> io::Result<()> {
        self.playback.lock().unwrap().paused = false;
        self.play(Bus::Music, name, looping)
    }

    pub fn play_voice(&mut self, name: &str) -> io::Result<()> {
        self.play(Bus::Voice, name, false)
    }

    pub fn play_se(&mut self, channel: u32, name: &str, looping: bool) -> io::Result<()> {
        self.play(Bus::Effect(channel), name, looping)
    }

    pub fn voice_playing(&self) -> bool {
        self.playback
            .lock()
            .unwrap()
            .tracks
            .contains_key(&Bus::Voice)
    }

    pub fn stop_bgm(&mut self) {
        self.playback.lock().unwrap().tracks.remove(&Bus::Music);
    }

    pub fn stop_voice(&mut self) {
        self.playback.lock().unwrap().tracks.remove(&Bus::Voice);
    }

    pub fn stop_se(&mut self, channel: u32) {
        self.playback
            .lock()
            .unwrap()
            .tracks
            .remove(&Bus::Effect(channel));
    }

    pub fn stop_all(&mut self) {
        self.playback.lock().unwrap().tracks.clear();
    }

    pub(crate) fn gain(&mut self, channel: Option<u32>, level: i32, frames: u32, stop: bool) {
        let bus = channel.map_or(Bus::Music, Bus::Effect);
        if let Some(track) = self.playback.lock().unwrap().tracks.get_mut(&bus) {
            track.target = level.clamp(0, 255) as f32 / 255.0;
            track.ramp = frames.saturating_mul(800);
            track.stop = stop;
            if track.ramp == 0 {
                track.level = track.target;
            }
        }
    }

    pub fn render(&mut self, stereo: &mut [f32]) {
        let mut playback = self.playback.lock().unwrap();
        playback.levels = self.levels;
        playback.render(stereo);
    }
}

impl Playback {
    /// Fill interleaved 48 kHz stereo PCM. A damaged stream ends independently.
    pub fn render(&mut self, stereo: &mut [f32]) {
        stereo.fill(0.0);
        self.tracks.retain(|bus, track| {
            if self.paused && *bus == Bus::Music {
                return true;
            }
            let level = self.levels[match bus {
                Bus::Music => 0,
                Bus::Effect(_) => 1,
                Bus::Voice => 2,
            }];
            track.mix(stereo, level).unwrap_or(false)
        });
        for sample in stereo {
            *sample = sample.clamp(-1.0, 1.0);
        }
    }
}

fn loop_points(mut tags: &[u8]) -> io::Result<(u64, Option<u64>)> {
    if take(&mut tags, 8)? != b"OpusTags" {
        return Err(invalid());
    }
    let vendor = word(&mut tags)? as usize;
    take(&mut tags, vendor)?;
    let mut start = 0;
    let mut end = None;
    for _ in 0..word(&mut tags)? {
        let len = word(&mut tags)? as usize;
        let comment = take(&mut tags, len)?;
        // Other comments may contain Shift-JIS rather than UTF-8.
        let number = |s: &[u8]| -> io::Result<u64> {
            let value = std::str::from_utf8(s).map_err(|_| invalid())?;
            Ok(value.parse::<u32>().map_err(|_| invalid())?.into())
        };
        if let Some(value) = comment.strip_prefix(b"LoopStart=") {
            start = number(value)?;
        } else if let Some(value) = comment.strip_prefix(b"LoopEnd=") {
            // The resource tags count the final playable frame inclusively.
            end = Some(number(value)? + 1);
        }
    }
    if end.is_some_and(|end| start >= end) {
        return Err(invalid());
    }
    Ok((start, end))
}

struct Track {
    packets: PacketReader<Cursor<Vec<u8>>>,
    decoder: Box<OpusDecoder>,
    channels: usize,
    gain: f32,
    level: f32,
    target: f32,
    ramp: u32,
    stop: bool,
    pcm: Vec<i16>,
    next: usize,
    limit: usize,
    // Granule positions include the encoder delay; loop tags exclude it.
    position: u64,
    discard_until: u64,
    loop_start: Option<u64>,
    end: u64,
    restart_byte: u64,
    restart_frame: u64,
}

/// Decode once with the same pre-skip, end granule and gain as playback.
pub(crate) fn export_wav(bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    let mut track = Track::open(bytes, false)?;
    let mut samples = Vec::new();
    while track.next < track.limit {
        let range = track.next * track.channels..track.limit * track.channels;
        if samples.len() + range.len() > 32 * 1024 * 1024 {
            return Err(invalid());
        }
        samples.extend(track.pcm[range].iter().map(|&v| {
            (f32::from(v) * track.gain * 32768.0).round() as i16
        }));
        track.next = track.limit;
        track.refill()?;
    }
    shinki_emu_sdk::vfs::wav(48_000, track.channels as u16, &samples)
}

impl Track {
    fn open(bytes: Vec<u8>, looping: bool) -> io::Result<Self> {
        let mut packets = PacketReader::new(Cursor::new(bytes));
        let head = packets.read_packet_expected().map_err(|_| invalid())?.data;
        if head.len() < 19 || !head.starts_with(b"OpusHead\x01") || head[18] != 0 {
            return Err(invalid());
        }
        let channels = usize::from(head[9]);
        let skip = u64::from(u16::from_le_bytes([head[10], head[11]]));
        let db = i16::from_le_bytes([head[16], head[17]]);
        let tags = packets.read_packet_expected().map_err(|_| invalid())?;
        let (start, end) = loop_points(&tags.data)?;
        let decoder = Box::new(OpusDecoder::new(48_000, channels).map_err(|_| invalid())?);
        let mut track = Self {
            restart_byte: packets.get_ref().position(),
            restart_frame: 0,
            packets,
            pcm: vec![0; decoder.max_frame_size_per_channel() * channels],
            decoder,
            channels,
            gain: 10_f32.powf(f32::from(db) / (20.0 * 256.0)) / 32768.0,
            level: 1.0,
            target: 1.0,
            ramp: 0,
            stop: false,
            next: 0,
            limit: 0,
            position: 0,
            discard_until: skip,
            loop_start: looping.then_some(start + skip),
            end: if looping {
                end.map_or(u64::MAX, |n| n + skip)
            } else {
                u64::MAX
            },
        };
        track.refill()?;
        Ok(track)
    }

    fn refill(&mut self) -> io::Result<()> {
        loop {
            if self.position >= self.end {
                let Some(start) = self.loop_start else {
                    return Ok(());
                };
                if start >= self.end {
                    return Err(invalid());
                }
                self.packets
                    .seek_bytes(SeekFrom::Start(self.restart_byte))?;
                self.decoder.reset();
                self.position = self.restart_frame;
                self.discard_until = start;
            }
            let packet = self.packets.read_packet_expected().map_err(|_| invalid())?;
            if packet.last_in_stream() {
                self.end = self.end.min(packet.absgp_page());
            }
            let frames = self
                .decoder
                .decode(&packet.data, &mut self.pcm, false)
                .map_err(|_| invalid())? as u64;
            self.next = self.discard_until.saturating_sub(self.position).min(frames) as usize;
            self.limit = self.end.saturating_sub(self.position).min(frames) as usize;
            self.position += frames;
            // Keep the nearest page boundary with at least 80 ms of Opus
            // preroll. A loop then needs no scan through the music intro.
            if packet.last_in_page() && self.loop_start.is_some_and(|s| self.position + 3840 <= s) {
                self.restart_byte = self.packets.get_ref().position();
                self.restart_frame = self.position;
            }
            if self.next < self.limit || self.position >= self.end {
                return Ok(());
            }
        }
    }

    fn mix(&mut self, output: &mut [f32], bus: f32) -> io::Result<bool> {
        let mut out = output.as_chunks_mut::<2>().0.iter_mut();
        while out.len() != 0 {
            if self.next >= self.limit {
                self.refill()?;
                if self.next >= self.limit {
                    return Ok(false);
                }
            }
            let count = out.len().min(self.limit - self.next);
            let samples = &self.pcm[self.next * self.channels..(self.next + count) * self.channels];
            for (src, dst) in samples.chunks_exact(self.channels).zip(&mut out) {
                if self.ramp != 0 {
                    self.level += (self.target - self.level) / self.ramp as f32;
                    self.ramp -= 1;
                } else if self.stop {
                    return Ok(false);
                }
                let gain = self.gain * bus * self.level;
                dst[0] += f32::from(src[0]) * gain;
                dst[1] += f32::from(src[self.channels - 1]) * gain;
            }
            self.next += count;
        }
        Ok(self.next < self.limit || self.position < self.end || self.loop_start.is_some())
    }
}
