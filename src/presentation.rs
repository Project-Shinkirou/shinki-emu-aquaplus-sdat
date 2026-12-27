use crate::graphics::{H, W};
use roukaku_media_core::FramePacer;
use shinki_emu_abi as abi;
use shinki_emu_sdk::presentation::PresentationRequests;
use std::{sync::Arc, time::Instant};

pub(crate) const SIZE: abi::Extent = abi::Extent {
    width: W as u32,
    height: H as u32,
};

pub(crate) const RENDER: abi::RenderExtentSupport = abi::RenderExtentSupport {
    min: abi::Extent {
        width: 320,
        height: 180,
    },
    max: abi::Extent {
        width: 3840,
        height: 2160,
    },
    default: SIZE,
    flags: abi::RENDER_PRESERVE_ASPECT,
    reserved: 0,
};

#[derive(Default)]
pub(crate) struct Requests(PresentationRequests);

impl Requests {
    pub(crate) fn update_pacing(&self, hint: abi::FramePacingHint) -> abi::Status {
        self.0.update_pacing(hint)
    }

    pub(crate) fn request_extent(&self, extent: abi::Extent) -> abi::Status {
        if let Err(status) = RENDER.validate_request(true, extent) {
            return status;
        }
        // Unlike open, a live request cannot use the zero default sentinel.
        self.0.request_extent(extent)
    }
}

pub(crate) struct Presentation {
    pub(crate) surface: abi::SurfaceInfo,
    pub(crate) identity: abi::FrameIdentity,
    pub(crate) pixels: Arc<Vec<u8>>,
    pub(crate) timestamp_ns: u64,
    gpu: bool,
}

impl Presentation {
    pub(crate) fn new(
        session_epoch: u64,
        requested: abi::Extent,
        generation: u64,
        source: &[u8],
        gpu: bool,
    ) -> Result<Self, abi::Status> {
        RENDER.validate_request(true, requested)?;
        let raster = if requested == abi::Extent::default() {
            SIZE
        } else {
            requested
        };
        let mut pixels = Vec::new();
        if !gpu {
            convert(source, raster, &mut Vec::new(), &mut pixels);
        }
        Ok(Self {
            gpu,
            surface: surface(raster),
            identity: abi::FrameIdentity {
                session_epoch,
                output_epoch: 1,
                generation,
            },
            pixels: Arc::new(pixels),
            timestamp_ns: 0,
        })
    }

    pub(crate) fn map_input(&self, event: &mut abi::InputEvent) -> Result<(), abi::Status> {
        if matches!(
            event.kind,
            abi::INPUT_POINTER_MOVE | abi::INPUT_POINTER_BUTTON
        ) {
            let displayed = event.displayed;
            if displayed.session_epoch != self.identity.session_epoch
                || displayed.output_epoch != self.identity.output_epoch
                || displayed.generation == 0
                || (!self.gpu && displayed.generation > self.identity.generation)
            {
                return Err(abi::STALE_CONTEXT);
            }
            // The ABI supplies raster pixels. Wheel deltas are line units.
            event.x *= W as f64 / f64::from(self.surface.raster.width);
            event.y *= H as f64 / f64::from(self.surface.raster.height);
        }
        Ok(())
    }
}

fn surface(raster: abi::Extent) -> abi::SurfaceInfo {
    abi::SurfaceInfo {
        kind: abi::SURFACE_CPU,
        pixel_format: abi::PIXEL_RGBA8,
        color: abi::COLOR_SRGB,
        alpha: abi::ALPHA_OPAQUE,
        rows: abi::ROWS_TOP_DOWN,
        logical: SIZE,
        raster,
        stride: u64::from(raster.width) * 4,
    }
}

// Sample pixel centers. Cache horizontal indices across rows and frames;
// repeated source rows need just one contiguous copy when upscaling.
pub(crate) fn convert(
    source: &[u8],
    raster: abi::Extent,
    columns: &mut Vec<usize>,
    out: &mut Vec<u8>,
) {
    if raster == SIZE {
        out.clear();
        out.extend_from_slice(source);
        return;
    }
    let width = raster.width as usize;
    let height = raster.height as usize;
    if width != W && width != W / 2 && columns.len() != width {
        columns.clear();
        columns.extend((0..width).map(|x| (2 * x + 1) * W / (2 * width)));
    }
    let stride = width * 4;
    out.resize(height * stride, 0);
    let mut previous = None;
    for y in 0..height {
        let sy = (2 * y + 1) * H / (2 * height);
        let start = y * stride;
        if previous == Some(sy) {
            out.copy_within(start - stride..start, start);
            continue;
        }
        previous = Some(sy);
        let row = &source[sy * W * 4..(sy + 1) * W * 4];
        let dest = &mut out[start..start + stride];
        if width == W {
            dest.copy_from_slice(row);
        } else if width == W / 2 {
            // At half width the nearest pixel centers are 1, 3, 5, ... .
            // Fixed-size pairs avoid the column table and indirect gather.
            for (pixel, pair) in dest
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(row.as_chunks::<8>().0)
            {
                pixel.copy_from_slice(&pair[4..]);
            }
        } else {
            let (src, _) = row.as_chunks::<4>();
            let (dst, _) = dest.as_chunks_mut::<4>();
            for (pixel, &sx) in dst.iter_mut().zip(columns.iter()) {
                *pixel = src[sx];
            }
        }
    }
}

pub(crate) struct Renderer {
    pacer: FramePacer,
    gpu: bool,
    identity: abi::FrameIdentity,
    game_generation: u64,
    raster: abi::Extent,
    requested: abi::Extent,
    columns: Vec<usize>,
    spare: Option<Arc<Vec<u8>>>,
}

impl Renderer {
    pub(crate) fn new(view: &Presentation, game_generation: u64) -> Self {
        let mut pacer = FramePacer::default();
        pacer.rendered(Instant::now());
        Self {
            pacer,
            gpu: view.gpu,
            identity: view.identity,
            game_generation,
            raster: view.surface.raster,
            requested: view.surface.raster,
            columns: Vec::new(),
            spare: None,
        }
    }

    // Never sleep or advance game time here. A deferred frame remains dirty
    // even if the game stops animating before the next presentation slot.
    pub(crate) fn render(
        &mut self,
        requests: &Requests,
        generation: u64,
        source: &[u8],
        timestamp_ns: u64,
    ) -> Option<Presentation> {
        if let Some(update) = requests.0.take_pacing() {
            update.apply(&mut self.pacer);
        }
        if let Some(extent) = requests.0.take_extent() {
            self.requested = extent;
        }
        let resized = self.requested != self.raster;
        if !resized && generation == self.game_generation {
            return None;
        }
        let now = Instant::now();
        if !self.pacer.delay(now).is_zero() {
            return None;
        }
        if resized {
            // Manager assigns GPU identities itself, always in output epoch 1.
            if !self.gpu {
                self.identity.output_epoch += 1;
            }
            self.raster = self.requested;
        }
        let mut pixels = self.spare.take().unwrap_or_default();
        if !self.gpu {
            // An outstanding CPU lease keeps its old immutable buffer.
            if Arc::get_mut(&mut pixels).is_none() {
                pixels = Arc::default();
            }
            convert(
                source,
                self.raster,
                &mut self.columns,
                Arc::get_mut(&mut pixels).unwrap(),
            );
        }
        self.game_generation = generation;
        self.identity.generation += 1;
        self.pacer.rendered(now);
        Some(Presentation {
            gpu: self.gpu,
            surface: surface(self.raster),
            identity: self.identity,
            pixels,
            timestamp_ns,
        })
    }

    pub(crate) fn recycle(&mut self, old: Presentation) {
        self.spare = Some(old.pixels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_width_matches_pixel_centers_after_resize() {
        let src: Vec<_> = (0..W * H).flat_map(|i| (i as u32).to_le_bytes()).collect();
        let mut columns = vec![];
        let mut out = vec![];
        for (width, height) in [(711, 395), (960, 540), (960, 1081), (711, 395)] {
            convert(&src, abi::Extent { width, height }, &mut columns, &mut out);
            let (w, h) = (width as usize, height as usize);
            for (i, pixel) in out.as_chunks::<4>().0.iter().enumerate() {
                let x = (2 * (i % w) + 1) * W / (2 * w);
                let y = (2 * (i / w) + 1) * H / (2 * h);
                assert_eq!(u32::from_le_bytes(*pixel) as usize, y * W + x);
            }
        }
    }

    #[test]
    fn deferred_resize_publishes_latest_extent_without_a_game_tick() {
        let requests = Requests::default();
        let mut source = vec![0; W * H * 4];
        let initial = Presentation::new(7, RENDER.min, 1, &source, false).unwrap();
        let mut renderer = Renderer::new(&initial, 1);
        requests.update_pacing(abi::FramePacingHint {
            minimum_interval_ns: u64::MAX,
            ..Default::default()
        });
        requests.request_extent(SIZE);
        assert!(renderer.render(&requests, 1, &source, 0).is_none());
        let half = abi::Extent {
            width: 960,
            height: 540,
        };
        requests.request_extent(half);
        requests.update_pacing(abi::FramePacingHint::default());
        let resized = renderer.render(&requests, 1, &source, 0).unwrap();
        assert_eq!(resized.surface.raster, half);
        assert_eq!(resized.identity.output_epoch, 2);
        assert_eq!(resized.identity.session_epoch, 7);
        let lease = initial.pixels.clone();
        renderer.recycle(initial);
        let sample = (W + 1) * 4;
        source[sample..sample + 4].copy_from_slice(&[10, 20, 30, 255]);
        let changed = renderer.render(&requests, 2, &source, 1).unwrap();
        assert_eq!(&changed.pixels[..4], &[10, 20, 30, 255]);
        assert_eq!(&lease[..4], &[0; 4]);
        assert_eq!(changed.identity.output_epoch, resized.identity.output_epoch);
        assert!(changed.identity.generation > resized.identity.generation);
    }

    #[test]
    fn gpu_resize_keeps_host_epoch_and_needs_no_cpu_source() {
        let requests = Requests::default();
        let initial = Presentation::new(7, RENDER.min, 1, &[], true).unwrap();
        let mut renderer = Renderer::new(&initial, 1);
        requests.request_extent(RENDER.max);
        let resized = renderer.render(&requests, 1, &[], 42).unwrap();
        assert_eq!(resized.surface.raster, RENDER.max);
        assert_eq!(resized.identity.output_epoch, 1);
        assert_eq!(resized.timestamp_ns, 42);
        assert!(resized.pixels.is_empty());
    }
}
