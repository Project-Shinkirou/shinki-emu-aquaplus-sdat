//! Streaming MP4 playback. Only Windows can use CoreKit's default AVC device.
use super::{H, RATE, W};
use crate::{invalid, Result};
use oxideav_mpeg4video::{decoder::Mpeg4VideoDecoder, framestore::DecodedFrame};
use rust_h264::{
    decoder::{Frame, OrderedDecoder},
    nal::{parse_avcc, parse_avcc_config},
};
use std::{
    collections::VecDeque,
    fs::File,
    io::Error,
    path::Path,
    sync::mpsc::{sync_channel, Receiver, TryRecvError},
    thread::{self, JoinHandle},
};
use symphonia::core::{
    codecs::video::well_known::{CODEC_ID_H264, CODEC_ID_MPEG4},
    formats::{probe::Hint, TrackType},
    io::MediaSourceStream,
};

enum Picture {
    Visual(DecodedFrame),
    Avc(Frame, i64),
}
impl Picture {
    fn pts(&self) -> i64 {
        match self {
            Self::Visual(f) => f.pts().unwrap_or(0),
            Self::Avc(_, t) => *t,
        }
    }
}
enum Decoder {
    Visual(Box<Mpeg4VideoDecoder>),
    Avc(Box<OrderedDecoder<i64>>, usize),
}
impl Decoder {
    fn decode(
        &mut self,
        packet: Option<(&[u8], i64)>,
        mut emit: impl FnMut(Picture) -> bool,
    ) -> Result<bool> {
        match self {
            Self::Visual(d) => {
                let frames = if let Some((bytes, t)) = packet {
                    d.decode_with_pts(bytes, Some(t)).map_err(Error::other)?
                } else {
                    d.flush()
                };
                Ok(frames.into_iter().all(|frame| emit(Picture::Visual(frame))))
            }
            Self::Avc(d, length) => {
                let mut send = |(frame, t)| emit(Picture::Avc(frame, t));
                let Some((bytes, t)) = packet else {
                    return Ok(d.flush_with_meta().into_iter().all(send));
                };
                for nal in parse_avcc(bytes, *length) {
                    if !d
                        .decode_nal_with_meta(&nal, t)
                        .map_err(Error::other)?
                        .into_iter()
                        .all(&mut send)
                    {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
        }
    }
}

enum Packet {
    Picture(Picture),
    Sound(Vec<f32>),
}
pub(super) struct Visual {
    rx: Option<Receiver<Packet>>,
    worker: Option<JoinHandle<Result<()>>>,
    pcm: VecDeque<f32>,
    video: VecDeque<Picture>,
    clock: i64,
    width: usize,
    height: usize,
    silent: bool,
}
impl Visual {
    pub fn open(path: &Path) -> Result<Option<Self>> {
        let input = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("mp4");
        let mut format = symphonia::default::get_probe()
            .probe(&hint, input, Default::default(), Default::default())
            .map_err(Error::other)?;
        let track = format.default_track(TrackType::Video).ok_or_else(invalid)?;
        let video = track
            .codec_params
            .as_ref()
            .and_then(|p| p.video())
            .ok_or_else(invalid)?;
        let avc = video.codec == CODEC_ID_H264 && cfg!(any(not(windows), feature = "portable-avc"));
        if !avc && video.codec != CODEC_ID_MPEG4 {
            return Ok(None);
        }
        let width = usize::from(video.width.ok_or_else(invalid)?);
        let height = usize::from(video.height.ok_or_else(invalid)?);
        if width == 0 || height == 0 || width > W || height > H {
            return Err(invalid());
        }
        let id = track.id;
        let time = track.time_base.ok_or_else(invalid)?;
        let mut decoder = if avc {
            let config = parse_avcc_config(&video.extra_data.first().ok_or_else(invalid)?.data)
                .map_err(Error::other)?;
            // WA High Profile tracks use two reordered frames. Keep four to bound memory.
            let mut d = Box::new(OrderedDecoder::with_max_depth(4));
            for nal in config.sps_nals.iter().chain(&config.pps_nals) {
                d.decode_nal_with_meta(nal, 0).map_err(Error::other)?;
            }
            Decoder::Avc(d, config.length_size)
        } else {
            let mut d = Box::new(Mpeg4VideoDecoder::new());
            for data in &video.extra_data {
                d.decode(&data.data).map_err(Error::other)?;
            }
            Decoder::Visual(d)
        };
        let sound = if let Some(track) = format.default_track(TrackType::Audio) {
            let params = track
                .codec_params
                .as_ref()
                .and_then(|p| p.audio())
                .ok_or_else(invalid)?;
            if params.sample_rate != Some(RATE) {
                return Err(invalid());
            }
            let asc = params
                .extra_data
                .as_deref()
                .and_then(|b| b.first_chunk::<2>())
                .ok_or_else(invalid)?;
            let config = u16::from_be_bytes(*asc);
            let layout = ((config >> 3) & 15) as u8;
            if config >> 11 != 2 || (config >> 7) & 15 != 3 || !matches!(layout, 1 | 2 | 5) {
                return Err(Error::new(
                    std::io::ErrorKind::Unsupported,
                    "unsupported AAC configuration",
                ));
            }
            Some((track.id, layout, oxideav_aac::decode::StreamDecoder::new()))
        } else {
            None
        };
        let silent = sound.is_none();
        let (sender, rx) = sync_channel(6);
        let worker = thread::Builder::new()
            .name("sdat-mp4".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let mut sound = sound;
                while let Some(packet) = format.next_packet().map_err(Error::other)? {
                    if packet.track_id == id {
                        let stamp = time.calc_time(packet.pts).ok_or_else(invalid)?.as_nanos()
                            * i128::from(RATE)
                            / 1_000_000_000;
                        if !decoder.decode(Some((&packet.data, stamp as i64)), |f| {
                            sender.send(Packet::Picture(f)).is_ok()
                        })? {
                            return Ok(());
                        }
                    } else if let Some((_, layout, audio)) =
                        sound.as_mut().filter(|v| v.0 == packet.track_id)
                    {
                        let layout = *layout;
                        let buf = audio
                            .decode_raw_data_block(2, 3, RATE, layout, 1, &packet.data)
                            .map_err(Error::other)?;
                        if buf.channels != layout as usize || buf.sample_rate != RATE {
                            return Err(invalid());
                        }
                        let mut pcm = Vec::with_capacity(buf.pcm.len() / buf.channels * 2);
                        for frame in buf.pcm.chunks_exact(buf.channels) {
                            let (l, r) = match frame {
                                [c] => (*c as f32, *c as f32),
                                [l, r] => (*l as f32, *r as f32),
                                [l, r, c, sl, sr] => {
                                    // The decoder returns L/R/C/Ls/Rs. Normalize
                                    // the -3 dB center and surround contributions.
                                    let k = std::f32::consts::FRAC_1_SQRT_2;
                                    let mix = |front: i16, rear: i16| {
                                        (front as f32 + k * (*c as f32 + rear as f32))
                                            / (1.0 + 2.0 * k)
                                    };
                                    (mix(*l, *sl), mix(*r, *sr))
                                }
                                _ => return Err(invalid()),
                            };
                            pcm.extend([l / 32768.0, r / 32768.0]);
                        }
                        if sender.send(Packet::Sound(pcm)).is_err() {
                            return Ok(());
                        }
                    }
                }
                decoder.decode(None, |f| sender.send(Packet::Picture(f)).is_ok())?;
                Ok(())
            })?;
        Ok(Some(Self {
            rx: Some(rx),
            worker: Some(worker),
            pcm: VecDeque::new(),
            video: VecDeque::new(),
            clock: 0,
            width,
            height,
            silent,
        }))
    }
    pub fn advance(&mut self, frames: u32, pixels: &mut [u8]) -> Result<bool> {
        while self.video.len() < 4 && self.pcm.len() < RATE as usize * 2 {
            let Some(rx) = &self.rx else {
                break;
            };
            match rx.try_recv() {
                Ok(Packet::Picture(frame)) => self.video.push_back(frame),
                Ok(Packet::Sound(pcm)) => self.pcm.extend(pcm),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.rx = None;
                    self.worker
                        .take()
                        .unwrap()
                        .join()
                        .map_err(|_| Error::other("MP4 decoder panicked"))??;
                }
            }
        }
        if self.silent || (self.pcm.is_empty() && (self.rx.is_none() || self.video.len() == 4)) {
            self.clock += i64::from(frames) * 800;
        }
        let mut latest = None;
        while self.video.front().is_some_and(|v| v.pts() <= self.clock) {
            latest = self.video.pop_front();
        }
        if let Some(frame) = latest {
            blit(&frame, pixels, self.width, self.height)?;
        }
        Ok(self.rx.is_none() && self.video.is_empty() && self.pcm.is_empty())
    }
    pub fn audio(&mut self, out: &mut [f32]) {
        let n = out.len().min(self.pcm.len());
        for (dest, sample) in out.iter_mut().zip(self.pcm.drain(..n)) {
            *dest = sample;
        }
        out[n..].fill(0.0);
        self.clock += (n / 2) as i64;
    }
}
impl Drop for Visual {
    fn drop(&mut self) {
        self.rx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn blit(frame: &Picture, dst: &mut [u8], width: usize, height: usize) -> Result<()> {
    let (stride, rows, y, cb, cr) = match frame {
        Picture::Visual(f) if f.bits_per_pixel() == 8 => (
            f.width(),
            f.height(),
            f.luma_samples(),
            f.cb_samples(),
            f.cr_samples(),
        ),
        Picture::Avc(f, _) if f.bit_depth == 8 && f.chroma_height() * 2 == f.height => (
            f.width as usize,
            f.height as usize,
            f.y.as_slice(),
            f.u.as_slice(),
            f.v.as_slice(),
        ),
        _ => return Err(invalid()),
    };
    if dst.len() != width * height * 4
        || stride < width
        || rows < height
        || !stride.is_multiple_of(2)
        || !height.is_multiple_of(2)
        || y.len() < stride * height
        || cb.len() < stride * height / 4
        || cr.len() < stride * height / 4
    {
        return Err(invalid());
    }
    let clamp = |v: i32| ((v + 128) >> 8).clamp(0, 255) as u8;
    for (j, row) in dst.chunks_exact_mut(width * 4).enumerate() {
        for (i, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let uv = j / 2 * (stride / 2) + i / 2;
            let l = 298 * (y[j * stride + i] as i32 - 16);
            let u = cb[uv] as i32 - 128;
            let v = cr[uv] as i32 - 128;
            *p = [
                clamp(l + 409 * v),
                clamp(l - 100 * u - 208 * v),
                clamp(l + 516 * u),
                255,
            ];
        }
    }
    Ok(())
}
