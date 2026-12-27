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
    rgba: OwnedPixelBuffer,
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
        let mut rgba = vec![0; (end - top) * W * 4];
        for (i, dest) in rgba.as_chunks_mut::<{ W * 4 }>().0.iter_mut().enumerate() {
            let row = rows[top + i].as_slice();
            let base = self.row(top + i);
            if row == base {
                continue;
            }
            for ((dst, src), bg) in dest
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(row.as_chunks::<4>().0)
                .zip(base.as_chunks::<4>().0)
            {
                if src != bg {
                    *dst = [src[0], src[1], src[2], 255];
                }
            }
        }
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
}

#[cfg(not(target_arch = "wasm32"))]
struct Resident {
    id: String,
    // Pin the allocation so its address cannot be reused after a load/restore.
    pixels: OwnedPixelBuffer,
    target: Extent,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Gpu {
    output: SceneOutput,
    logical: Extent,
    resident: Option<Resident>,
    overlay: Option<(String, Extent)>,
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
            texture_id,
            source: Some(crop),
            destination: RectI::new(0, 0, raster.width, raster.height),
            opacity: 1.0,
            blend: BlendMode::Alpha,
        });
        let foreground = can_layer.then(|| bg.foreground(pixels, raster)).flatten();
        // Resource IDs survive scene submissions. A resize needs a new ID:
        // releasing and uploading the same ID in one frame is also invalid.
        let mut overlay = None;
        if let Some((frame, destination)) = foreground {
            let size = Extent {
                width: frame.width,
                height: frame.height,
            };
            let id = if let Some((id, _)) = self.overlay.as_ref().filter(|(_, old)| *old == size) {
                commands.push(SceneCommand::UpdateTextureRegion {
                    resource_id: id.clone(),
                    x: 0,
                    y: 0,
                    width: size.width,
                    height: size.height,
                    rgba8: frame.rgba8,
                });
                id.clone()
            } else {
                let id = format!("sdat/overlay/{sequence}");
                commands.push(SceneCommand::UploadTexture {
                    resource_id: id.clone(),
                    frame,
                });
                id
            };
            overlay = Some((id.clone(), size));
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
        if let Some((id, _)) = self.overlay.as_ref().filter(|_| self.overlay != overlay) {
            commands.push(SceneCommand::ReleaseResource {
                resource_id: id.clone(),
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
