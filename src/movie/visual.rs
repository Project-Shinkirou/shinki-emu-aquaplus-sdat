//! MPEG-4 Visual (mp4v) is distinct from the AVC movies handled by CoreKit.
use super::{H, RATE, W};
use crate::{invalid, Result};
use oxideav_mpeg4video::{decoder::Mpeg4VideoDecoder, framestore::DecodedFrame};
use std::{
    collections::VecDeque,
    fs::File,
    io::Error,
    path::Path,
    sync::mpsc::{sync_channel, Receiver, TryRecvError},
    thread::{self, JoinHandle},
};
use symphonia::core::{
    codecs::video::well_known::CODEC_ID_MPEG4,
    formats::{probe::Hint, TrackType},
    io::MediaSourceStream,
};

enum Packet {
    Picture(DecodedFrame),
    Sound(Vec<f32>),
}
pub(super) struct Visual {
    rx: Option<Receiver<Packet>>,
    worker: Option<JoinHandle<Result<()>>>,
    pcm: VecDeque<f32>,
    video: VecDeque<DecodedFrame>,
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
        if video.codec != CODEC_ID_MPEG4 {
            return Ok(None);
        }
        let width = usize::from(video.width.ok_or_else(invalid)?);
        let height = usize::from(video.height.ok_or_else(invalid)?);
        if width == 0 || height == 0 || width > W || height > H {
            return Err(invalid());
        }
        let id = track.id;
        let time = track.time_base.ok_or_else(invalid)?;
        let mut decoder = Mpeg4VideoDecoder::new();
        for data in &video.extra_data {
            decoder.decode(&data.data).map_err(Error::other)?;
        }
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
            .name("sdat-mp4v".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let mut sound = sound;
                while let Some(packet) = format.next_packet().map_err(Error::other)? {
                    if packet.track_id == id {
                        let stamp = time.calc_time(packet.pts).ok_or_else(invalid)?.as_nanos()
                            * i128::from(RATE)
                            / 1_000_000_000;
                        for frame in decoder
                            .decode_with_pts(&packet.data, Some(stamp as i64))
                            .map_err(Error::other)?
                        {
                            if sender.send(Packet::Picture(frame)).is_err() {
                                return Ok(());
                            }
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
                for frame in decoder.flush() {
                    if sender.send(Packet::Picture(frame)).is_err() {
                        break;
                    }
                }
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
                        .map_err(|_| Error::other("mp4v decoder panicked"))??;
                }
            }
        }
        if self.silent || (self.pcm.is_empty() && (self.rx.is_none() || self.video.len() == 4)) {
            self.clock += i64::from(frames) * 800;
        }
        let mut latest = None;
        while self
            .video
            .front()
            .is_some_and(|v| v.pts().unwrap_or(0) <= self.clock)
        {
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
fn blit(frame: &DecodedFrame, dst: &mut [u8], width: usize, height: usize) -> Result<()> {
    if dst.len() != width * height * 4
        || frame.width() < width
        || frame.height() < height
        || frame.bits_per_pixel() != 8
    {
        return Err(invalid());
    }
    let stride = frame.width();
    let y = frame.luma_samples();
    let cb = frame.cb_samples();
    let cr = frame.cr_samples();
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
