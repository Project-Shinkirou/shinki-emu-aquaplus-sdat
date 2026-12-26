mod visual;
use crate::graphics::{H, W};
use shinki_emu_sdk::{
    video::{
        stage_movie_file, AudioOutputFormat, DecodeCompletion, DecodedMediaPacket, PcmQueue,
        VideoDecoderWorker, VideoLimits,
    },
    CoreError,
};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Read, Write},
    path::Path,
    sync::atomic::Ordering,
};

const FRAME_BYTES: usize = W * H * 4;
const RATE: u32 = 48_000;
const BATCH: usize = 8;
const PCM_BYTES: usize = 32 * 1024;

pub(crate) struct Movie(Backend);
enum Backend {
    Platform(Box<PlatformMovie>),
    Visual(Box<visual::Visual>),
}
impl Movie {
    pub fn open(path: &Path) -> io::Result<Self> {
        if let Some(visual) = visual::Visual::open(path)? {
            return Ok(Self(Backend::Visual(Box::new(visual))));
        }
        Ok(Self(Backend::Platform(Box::new(PlatformMovie::open(
            path,
        )?))))
    }
    pub fn advance(&mut self, frames: u32, pixels: &mut [u8]) -> io::Result<bool> {
        match &mut self.0 {
            Backend::Platform(movie) => movie.advance(frames, pixels),
            Backend::Visual(movie) => movie.advance(frames, pixels),
        }
    }
    pub fn audio(&mut self, stereo: &mut [f32]) {
        match &mut self.0 {
            Backend::Platform(movie) => movie.audio(stereo),
            Backend::Visual(movie) => movie.audio(stereo),
        }
    }
}

struct PlatformMovie {
    // The SDK worker cancels outstanding work and joins its thread on drop.
    worker: VideoDecoderWorker,
    video: VecDeque<DecodedMediaPacket>,
    pcm: PcmQueue,
    pending: bool,
    eof: bool,
    has_audio: bool,
    clock_samples: u64,
    end_us: u64,
}

impl PlatformMovie {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut input = File::open(path)?;
        let size = input.metadata()?.len();
        let limits = VideoLimits {
            max_encoded_bytes: 512 * 1024 * 1024,
            max_audio_packet_bytes: PCM_BYTES,
            max_video_frame_bytes: FRAME_BYTES,
        };
        if size == 0 || size > limits.max_encoded_bytes as u64 {
            return Err(crate::invalid());
        }
        let worker = VideoDecoderWorker::open_preferred_file(
            move |stop| {
                let source_error = |e: io::Error| CoreError::invalid("SDAT_MOVIE", e.to_string());
                let mut staged = stage_movie_file(None, "sdat-").map_err(source_error)?;
                let mut buffer = vec![0; 1024 * 1024];
                let mut remaining = size as usize;
                while remaining != 0 {
                    if stop.load(Ordering::Acquire) {
                        return Err(CoreError::invalid("SDAT_MOVIE", "Movie cancelled"));
                    }
                    let n = remaining.min(buffer.len());
                    input.read_exact(&mut buffer[..n]).map_err(source_error)?;
                    staged.write_all(&buffer[..n]).map_err(source_error)?;
                    remaining -= n;
                }
                Ok(staged)
            },
            None,
            limits,
            Some(AudioOutputFormat {
                sample_rate: RATE,
                channels: 2,
            }),
        )
        .map_err(io::Error::other)?;
        Ok(Self {
            worker,
            video: VecDeque::new(),
            pcm: PcmQueue::new(RATE, 2, 1, 0, 96_000, 128).map_err(io::Error::other)?,
            pending: true,
            eof: false,
            has_audio: false,
            clock_samples: 0,
            end_us: 0,
        })
    }

    fn poll(&mut self) -> io::Result<()> {
        if !self.pending {
            return Ok(());
        }
        let Some(result) = self.worker.poll().map_err(io::Error::other)? else {
            return Ok(());
        };
        self.pending = false;
        match result {
            DecodeCompletion::Opened(config) => self.has_audio = config.has_audio,
            DecodeCompletion::Packets { packets, eof } => {
                self.eof = eof;
                for decoded in packets {
                    match decoded {
                        DecodedMediaPacket::Audio { packet, samples } => {
                            self.pcm.push(packet, samples).map_err(io::Error::other)?;
                        }
                        DecodedMediaPacket::Video { ref packet, .. } => {
                            if packet.width as usize != W || packet.height as usize != H {
                                return Err(crate::invalid());
                            }
                            self.end_us = packet.pts_us.saturating_add(packet.duration_us);
                            self.video.push_back(decoded);
                        }
                    }
                }
            }
            DecodeCompletion::Seeked { .. } => unreachable!(),
        }
        Ok(())
    }

    pub fn advance(&mut self, frames: u32, pixels: &mut [u8]) -> io::Result<bool> {
        self.poll()?;
        // Follow delivered PCM through decoder stalls. Silent clips and video
        // tails use the same 60 Hz game clock as the rest of the player.
        if (!self.has_audio || (self.pcm.is_empty() && (self.eof || self.video.len() >= 3)))
            && self.end_us != 0
        {
            self.clock_samples += u64::from(frames) * u64::from(RATE / 60);
        }
        let now = self.clock_samples * 1_000_000 / u64::from(RATE);
        let mut latest = None;
        while let Some(DecodedMediaPacket::Video { packet, .. }) = self.video.front() {
            if packet.pts_us > now {
                break;
            }
            latest = self.video.pop_front();
        }
        if let Some(DecodedMediaPacket::Video { bgra8, .. }) = latest {
            if pixels.len() != FRAME_BYTES || bgra8.len() != FRAME_BYTES {
                return Err(crate::invalid());
            }
            for (dst, src) in pixels
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(bgra8.as_chunks::<4>().0)
            {
                dst.copy_from_slice(&[src[2], src[1], src[0], 255]);
            }
        }
        if !self.eof
            && !self.pending
            && self.video.len() < 3
            && self.pcm.can_buffer(BATCH * PCM_BYTES / 4, BATCH)
        {
            self.worker
                .request_next(BATCH, FRAME_BYTES * 2 + BATCH * PCM_BYTES)
                .map_err(io::Error::other)?;
            self.pending = true;
        }
        Ok(self.eof && self.video.is_empty() && self.pcm.is_empty() && now >= self.end_us)
    }

    pub fn audio(&mut self, stereo: &mut [f32]) {
        stereo.fill(0.0);
        let mixed = self.pcm.mix_into(stereo).expect("whole stereo frames");
        self.clock_samples += mixed.advanced_frames as u64;
    }
}
