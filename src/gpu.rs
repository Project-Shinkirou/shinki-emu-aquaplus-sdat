use crate::graphics::Image;
#[cfg(not(target_arch = "wasm32"))]
use crate::{
    graphics::{H, W},
    presentation::convert,
};
use roukaku_media_core::OwnedPixelBuffer;
#[cfg(not(target_arch = "wasm32"))]
use roukaku_media_core::{BlendMode, RectI, SceneCommand, TextureFilter2D, TextureFrame};
#[cfg(not(target_arch = "wasm32"))]
use roukaku_platform::SceneFrame;
#[cfg(not(target_arch = "wasm32"))]
use shinki_emu_abi::{self as abi, Extent};
#[cfg(not(target_arch = "wasm32"))]
use shinki_emu_sdk::{
    gpu_scene::{GpuSceneHost, SceneOutput, SceneRequirements},
    runtime::SessionError,
};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::OnceLock;

// The CPU scene and the Manager retain the same immutable, post-palette pixels.
pub(crate) struct BackgroundImage {
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) rgba: OwnedPixelBuffer,
    #[cfg(not(target_arch = "wasm32"))]
    opaque: OnceLock<bool>,
}

impl From<Image> for BackgroundImage {
    fn from(img: Image) -> Self {
        Self {
            w: img.w,
            h: img.h,
            rgba: img.rgba.into(),
            #[cfg(not(target_arch = "wasm32"))]
            opaque: OnceLock::new(),
        }
    }
}

impl BackgroundImage {
    pub(crate) fn pixels(&self) -> &[u8] {
        self.rgba.as_slice()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn background(&self, x: usize, y: usize) -> Option<Background<'_>> {
        if self.w > abi::MAX_RENDER_EXTENT as usize
            || self.h > abi::MAX_RENDER_EXTENT as usize
            || self.pixels().len() > abi::GPU_MAX_IMAGE_BYTES
            || !self
                .opaque
                .get_or_init(|| self.pixels().as_chunks::<4>().0.iter().all(|p| p[3] == 255))
        {
            return None;
        }
        Some(Background { image: self, x, y })
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Background<'a> {
    image: &'a BackgroundImage,
    x: usize,
    y: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl Background<'_> {
    fn row(&self, y: usize) -> &[u8] {
        let offset = ((self.y + y) * self.image.w + self.x) * 4;
        &self.image.pixels()[offset..offset + W * 4]
    }

    // Keep the original source coordinates on tall and wide CGs. A zero target
    // lets an active Manager filter choose its own density on native displays.
    fn target(&self, raster: Extent) -> Extent {
        let width = (self.image.w * raster.width as usize).div_ceil(W);
        let height = (self.image.h * raster.height as usize).div_ceil(H);
        if width <= self.image.w
            || height <= self.image.h
            || width > abi::MAX_RENDER_EXTENT as usize
            || height > abi::MAX_RENDER_EXTENT as usize
            || width * height * 4 > abi::GPU_MAX_IMAGE_BYTES
        {
            return Extent::default();
        }
        Extent {
            width: width as u32,
            height: height as u32,
        }
    }

    // The CPU has already blended actors, dialogue and controls. Preserve those
    // samples as opaque replacements, not a second blend of the same colors.
    fn foreground(&self, pixels: &[u8], raster: Extent) -> Option<(TextureFrame, RectI)> {
        let rows = pixels.as_chunks::<{ W * 4 }>().0;
        let changed = |&y: &usize| rows[y].as_slice() != self.row(y);
        let mut top = (0..H).find(changed)?;
        let mut end = (top + 1..H).rfind(changed).unwrap_or(top) + 1;
        // Cropping at fractional destination coordinates would shift sampling.
        if !(raster.height as usize).is_multiple_of(H) {
            top = 0;
            end = H;
        }
        let rgba = self.mask(pixels, 0..W, top..end);
        let height = (end - top) as u32;
        let texture = TextureFrame {
            width: W as u32,
            height,
            rgba8: rgba.into(),
        };
        let y = top as u32 * raster.height / H as u32;
        let h = height * raster.height / H as u32;
        Some((texture, RectI::new(0, y as i32, raster.width, h)))
    }
    fn mask(&self, pixels: &[u8], x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> Vec<u8> {
        let stride = x.len() * 4;
        let mut rgba = vec![0; stride * y.len()];
        let cols = x.start * 4..x.end * 4;
        for (row, dest) in y.zip(rgba.chunks_exact_mut(stride)) {
            let start = row * W * 4 + cols.start;
            let src = &pixels[start..start + stride];
            let base = &self.row(row)[cols.clone()];
            if src == base {
                continue;
            }
            for ((dst, src), bg) in dest
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<4>().0)
                .zip(base.as_chunks::<4>().0)
            {
                // A full-word select lets the compiler compare adjacent RGBA
                // pixels in parallel, including differences in source alpha.
                let coverage = 0u32.wrapping_sub(u32::from(src != bg));
                *dst = ((u32::from_le_bytes(*src) | 0xff00_0000) & coverage).to_le_bytes();
            }
        }
        rgba
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct Resident {
    id: String,
    // Pin the allocation so its address cannot be reused after a load/restore.
    pixels: OwnedPixelBuffer,
    target: Extent,
}

#[cfg(not(target_arch = "wasm32"))]
struct Overlay {
    patch_pixels: usize,
    id: String,
    background: String,
    origin: (usize, usize),
    top: usize,
    destination: RectI,
    pixels: Vec<u8>,
    raster: Extent,
}

#[cfg(not(target_arch = "wasm32"))]
impl Overlay {
    // Compare the final canvas, including the UI. A skipped presentation
    // may span several game ticks, so only the last submitted image is valid.
    fn update(
        &mut self,
        bg: &Background<'_>,
        pixels: &[u8],
        commands: &mut Vec<SceneCommand>,
    ) -> bool {
        let stride = W * 4;
        let mut x = std::ops::Range { start: W, end: 0 };
        let mut y = std::ops::Range { start: H, end: 0 };
        for (i, (old, new)) in self
            .pixels
            .chunks_exact(stride)
            .zip(pixels.chunks_exact(stride))
            .enumerate()
        {
            if old == new {
                continue;
            }
            if i < self.top
                || i >= self.top
                    + self.destination.height as usize * H / self.raster.height as usize
            {
                return false;
            }
            y.start = y.start.min(i);
            y.end = i + 1;
            // 16-pixel blocks keep the common unchanged runs vectorizable.
            // Earlier rows already cover the interior. Only inspect blocks
            // which can expand the accumulated damage rectangle.
            let blocks = || old.as_chunks::<64>().0.iter().zip(new.as_chunks::<64>().0);
            if let Some(left) = blocks().take(x.start / 16).position(|(a, b)| a != b) {
                x.start = left * 16;
            }
            if let Some(right) = blocks()
                .rev()
                .take((W - x.end) / 16)
                .position(|(a, b)| a != b)
            {
                x.end = W - right * 16;
            }
        }
        if !y.is_empty() {
            // The retained renderer bounds outstanding patches by the base
            // texture size. A full region update replaces the base in place.
            let height = self.destination.height as usize * H / self.raster.height as usize;
            self.patch_pixels += x.len() * y.len();
            if self.patch_pixels >= W * height {
                x = 0..W;
                y = self.top..self.top + height;
                self.patch_pixels = 0;
            }
            commands.push(SceneCommand::UpdateTextureRegion {
                resource_id: self.id.clone(),
                x: x.start as u32,
                y: (y.start - self.top) as u32,
                width: x.len() as u32,
                height: y.len() as u32,
                rgba8: bg.mask(pixels, x.clone(), y.clone()).into(),
            });
            for row in y {
                let range = row * stride + x.start * 4..row * stride + x.end * 4;
                self.pixels[range.clone()].copy_from_slice(&pixels[range]);
            }
        }
        true
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Gpu {
    output: SceneOutput,
    logical: Extent,
    resident: Option<Resident>,
    overlay: Option<Overlay>,
    columns: Vec<usize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Gpu {
    pub(crate) fn open(
        host: Option<GpuSceneHost>,
        logical: Extent,
        raster: Extent,
    ) -> Result<Option<Self>, SessionError> {
        let Some(output) =
            SceneOutput::try_hosted(host, SceneRequirements::SpritesWithNativeRaster)?
        else {
            return Ok(None);
        };
        output.validate_raster(raster)?;
        Ok(Some(Self {
            output,
            logical,
            resident: None,
            overlay: None,
            columns: Vec::new(),
        }))
    }

    fn prepare(
        &mut self,
        sequence: u64,
        bg: &Background<'_>,
        raster: Extent,
        commands: &mut Vec<SceneCommand>,
    ) -> Result<String, SessionError> {
        let img = bg.image;
        let target = if self.output.supports_asset_filter() {
            bg.target(raster)
        } else {
            Extent::default()
        };
        if let Some(resident) = &self.resident {
            if resident.pixels.as_slice().as_ptr() == img.pixels().as_ptr()
                && resident.target == target
            {
                return Ok(resident.id.clone());
            }
        }
        let id = format!("sdat/bg/{sequence}");
        let source = Extent {
            width: img.w as u32,
            height: img.h as u32,
        };
        let filtered = self.output.register_filtered_asset(
            &id,
            source,
            &img.rgba,
            target,
            abi::GPU_ASSET_FILTER_OPAQUE,
        )?;
        if let Some(old) = self.resident.take() {
            commands.push(SceneCommand::ReleaseResource {
                resource_id: old.id,
            });
        }
        if !filtered {
            commands.push(SceneCommand::UploadTexture {
                resource_id: id.clone(),
                frame: TextureFrame {
                    width: source.width,
                    height: source.height,
                    rgba8: img.rgba.clone(),
                },
            });
        }
        self.resident = Some(Resident {
            id: id.clone(),
            pixels: img.rgba.clone(),
            target,
        });
        Ok(id)
    }

    pub(crate) fn present(
        &mut self,
        sequence: u64,
        pixels: &[u8],
        background: Option<Background<'_>>,
        raster: Extent,
    ) -> Result<(), SessionError> {
        let sampled = self.output.supports_sprite_sampling();
        // A legacy host can still scale a bare CG. With additional layers we
        // need explicit nearest sampling to preserve the binary coverage mask.
        let can_layer = sampled || raster == self.logical;
        let Some(bg) = background.filter(|bg| {
            can_layer
                || pixels
                    .as_chunks::<{ W * 4 }>()
                    .0
                    .iter()
                    .enumerate()
                    .all(|(y, row)| row == bg.row(y))
        }) else {
            let mut rgba = Vec::new();
            convert(pixels, raster, &mut self.columns, &mut rgba);
            return self
                .output
                .present_native_raster(sequence, self.logical, raster, &rgba.into());
        };
        let mut commands = Vec::with_capacity(5);
        let texture_id = self.prepare(sequence, &bg, raster, &mut commands)?;
        let crop = RectI::new(bg.x as i32, bg.y as i32, W as u32, H as u32);
        commands.push(SceneCommand::Sprite {
            id: "background".into(),
            texture_id: texture_id.clone(),
            source: Some(crop),
            destination: RectI::new(0, 0, raster.width, raster.height),
            opacity: 1.0,
            blend: BlendMode::Alpha,
        });
        let mut overlay = self.overlay.take();
        let reused = can_layer
            && overlay.as_mut().is_some_and(|old| {
                old.raster == raster
                    && old.background == texture_id
                    && old.origin == (bg.x, bg.y)
                    && old.update(&bg, pixels, &mut commands)
            });
        if !reused {
            if let Some(old) = overlay.take() {
                commands.push(SceneCommand::ReleaseResource {
                    resource_id: old.id,
                });
            }
            if let Some((frame, destination)) =
                can_layer.then(|| bg.foreground(pixels, raster)).flatten()
            {
                let id = format!("sdat/overlay/{sequence}");
                commands.push(SceneCommand::UploadTexture {
                    resource_id: id.clone(),
                    frame,
                });
                overlay = Some(Overlay {
                    patch_pixels: 0,
                    id,
                    background: texture_id,
                    origin: (bg.x, bg.y),
                    top: destination.y as usize * H / raster.height as usize,
                    destination,
                    raster,
                    pixels: pixels.to_vec(),
                });
            }
        }
        if let Some(layer) = &overlay {
            let id = layer.id.clone();
            let destination = layer.destination;
            commands.push(if sampled {
                SceneCommand::SampledSprite {
                    id: "foreground".into(),
                    texture_id: id,
                    source: None,
                    destination,
                    opacity: 1.0,
                    blend: BlendMode::Alpha,
                    texture_filter: TextureFilter2D::Nearest,
                    clamp_to_source: true,
                }
            } else {
                SceneCommand::Sprite {
                    id: "foreground".into(),
                    texture_id: id,
                    source: None,
                    destination,
                    opacity: 1.0,
                    blend: BlendMode::Alpha,
                }
            });
        }
        let frame = SceneFrame {
            sequence,
            width: raster.width,
            height: raster.height,
            clear_rgba: [0, 0, 0, 255],
            semantics: None,
            commands,
        };
        self.output.submit(&frame, self.logical)?;
        self.overlay = overlay;
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::presentation::SIZE;

    #[test]
    fn mask_preserves_rgb_and_forces_changed_alpha() {
        let image = BackgroundImage::from(Image {
            w: W,
            h: H,
            rgba: vec![255; W * H * 4],
        });
        let bg = image.background(0, 0).unwrap();
        let mut pixels = image.pixels().to_vec();
        pixels[4..8].copy_from_slice(&[255, 255, 255, 0]);
        pixels[8..12].copy_from_slice(&[32, 79, 18, 7]);
        assert_eq!(
            bg.mask(&pixels, 0..4, 0..1),
            [0, 0, 0, 0, 255, 255, 255, 255, 32, 79, 18, 255, 0, 0, 0, 0]
        );
    }

    #[test]
    fn overlay_updates_restore_background_and_follow_skipped_frames() {
        let image = BackgroundImage::from(Image {
            w: W,
            h: H,
            rgba: vec![255; W * H * 4],
        });
        let bg = image.background(0, 0).unwrap();
        let mut pixels = image.pixels().to_vec();
        let mut layer = Overlay {
            patch_pixels: 0,
            id: "test".into(),
            background: "bg".into(),
            origin: (0, 0),
            top: 100,
            destination: RectI::new(0, 200, (W * 2) as u32, 40),
            pixels: pixels.clone(),
            raster: Extent {
                width: (2 * W) as u32,
                height: (2 * H) as u32,
            },
        };
        let mut commands = Vec::new();
        let offset = (W * 104 + 35) * 4;
        pixels[offset..offset + 4].copy_from_slice(&[1, 2, 3, 255]);
        assert!(layer.update(&bg, &pixels, &mut commands));
        let Some(SceneCommand::UpdateTextureRegion {
            x,
            y,
            width,
            height,
            rgba8,
            ..
        }) = commands.pop()
        else {
            panic!()
        };
        assert_eq!((x, y, width, height), (32, 4, 16, 1));
        assert_eq!(&rgba8.as_slice()[12..16], &[1, 2, 3, 255]);
        assert!(layer.update(&bg, &pixels, &mut commands));
        assert!(commands.is_empty());
        pixels[offset..offset + 4].fill(255);
        pixels[(W * 118 + 66) * 4] = 42;
        assert!(layer.update(&bg, &pixels, &mut commands));
        let Some(SceneCommand::UpdateTextureRegion {
            rgba8,
            width,
            height,
            ..
        }) = commands.pop()
        else {
            panic!()
        };
        assert_eq!((width, height), (48, 15));
        assert_eq!(&rgba8.as_slice()[12..16], &[0; 4]);
        assert_eq!(rgba8.as_slice(), bg.mask(&pixels, 32..80, 104..119));
        // Two overlapping partial writes exceed the retained budget.
        for value in [7, 9] {
            for row in 100..120 {
                pixels[row * W * 4..(row * W + W * 3 / 4) * 4].fill(value);
            }
            assert!(layer.update(&bg, &pixels, &mut commands));
        }
        let Some(SceneCommand::UpdateTextureRegion {
            x,
            y,
            width,
            height,
            rgba8,
            ..
        }) = commands.pop()
        else {
            panic!()
        };
        assert_eq!((x, y, width, height), (0, 0, W as u32, 20));
        assert_eq!(rgba8.as_slice(), bg.mask(&pixels, 0..W, 100..120));
        assert_eq!(layer.patch_pixels, 0);
        commands.clear();
        pixels[W * 120 * 4] = 0;
        assert!(!layer.update(&bg, &pixels, &mut commands));
        assert!(commands.is_empty());
    }

    #[test]
    fn scrolling_background_only_replaces_changed_pixels() {
        let mut image = Image {
            w: W + 1,
            h: H + 1,
            rgba: vec![255; (W + 1) * (H + 1) * 4],
        };
        let start = (W + 2) * 4;
        image.rgba[start] = 37;
        let image = BackgroundImage::from(image);
        let bg = image.background(1, 1).unwrap();
        let mut pixels = vec![255; W * H * 4];
        pixels[0] = 37;
        assert!(bg.foreground(&pixels, SIZE).is_none());

        let last = pixels.len() - 4;
        pixels[last..].copy_from_slice(&[12, 34, 56, 255]);
        let (layer, dest) = bg.foreground(&pixels, SIZE).unwrap();
        assert_eq!(dest, RectI::new(0, H as i32 - 1, W as u32, 1));
        assert_eq!(&layer.rgba8.as_slice()[..4], &[0; 4]);
        assert_eq!(&layer.rgba8.as_slice()[W * 4 - 4..], &pixels[last..]);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
#[ignore = "requires a native wgpu adapter"]
fn overlay_lifecycle() {
    use crate::presentation::SIZE;
    let output = SceneOutput::open(None, SceneRequirements::SpritesWithNativeRaster, || {
        Ok(shinki_emu_sdk::native_wgpu_instance().unwrap())
    })
    .unwrap();
    let mut gpu = Gpu {
        output,
        logical: SIZE,
        resident: None,
        overlay: None,
        columns: Vec::new(),
    };
    let image = BackgroundImage::from(Image {
        w: W,
        h: H,
        rgba: vec![255; W * H * 4],
    });
    for (i, rows) in [1, 1, 3, 0, 2, 2].into_iter().enumerate() {
        let mut pixels = image.pixels().to_vec();
        pixels[..rows * W * 4].fill(0);
        gpu.present(i as u64 + 1, &pixels, image.background(0, 0), SIZE)
            .unwrap_or_else(|e| panic!("frame {}: {e:?}", i + 1));
    }
}
