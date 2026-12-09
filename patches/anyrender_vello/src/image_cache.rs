// Added by JuniperMusic: keeps decoded pictures on the GPU between frames.
//
// Vello builds its image atlas anew for every frame and writes every picture of the scene
// into it from the CPU, through the upload memory of the process. With a page of covers that
// was hundreds of megabytes a frame: the window scrolled at a few frames a second and the
// process held gigabytes of upload buffers. A picture now goes to its own texture once, and
// Vello copies that texture into the atlas on the GPU (`Renderer::override_image`).

use peniko::{ImageData, ImageFormat};
use rustc_hash::FxHashMap;
use vello::Renderer;

/// Frames a picture stays on the GPU after it was last drawn.
const KEEP_FRAMES: u64 = 180;
/// The most texture memory the cache holds; the longest unused pictures leave first.
const BUDGET_BYTES: u64 = 384 << 20;

struct Entry {
    image: ImageData,
    texture: wgpu::Texture,
    bytes: u64,
    used: u64,
}

#[derive(Default)]
pub(crate) struct ImageTextures {
    entries: FxHashMap<u64, Entry>,
    bytes: u64,
    frame: u64,
}

pub(crate) struct Uploads<'r> {
    pub textures: &'r mut ImageTextures,
    pub device: &'r wgpu::Device,
    pub queue: &'r wgpu::Queue,
}

impl Uploads<'_> {
    /// Makes sure `image` is on the GPU for this frame, so Vello copies it from there.
    pub(crate) fn keep(&mut self, renderer: &mut Renderer, image: &ImageData) {
        let id = image.data.id();
        let frame = self.textures.frame;
        if let Some(entry) = self.textures.entries.get_mut(&id) {
            entry.used = frame;
            return;
        }
        let bytes = u64::from(image.width) * u64::from(image.height) * 4;
        let max = self.device.limits().max_texture_dimension_2d;
        // A texture registered by a paint source has no CPU data: Vello already copies it.
        if image.format != ImageFormat::Rgba8
            || image.width == 0
            || image.height == 0
            || image.width > max
            || image.height > max
            || image.data.data().len() as u64 != bytes
        {
            return;
        }
        let size = wgpu::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Juniper picture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            image.data.data(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            size,
        );
        renderer.override_image(
            image,
            Some(wgpu::TexelCopyTextureInfoBase {
                texture: texture.clone(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            }),
        );
        self.textures.bytes += bytes;
        self.textures.entries.insert(
            id,
            Entry {
                image: image.clone(),
                texture,
                bytes,
                used: frame,
            },
        );
    }
}

impl ImageTextures {
    /// Ends a frame: pictures not drawn for a while, and the oldest ones over the budget,
    /// leave the GPU (and Vello forgets their textures).
    pub(crate) fn end_frame(&mut self, renderer: &mut Renderer) {
        let frame = self.frame;
        self.frame += 1;
        let stale: Vec<u64> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.used + KEEP_FRAMES < frame)
            .map(|(&id, _)| id)
            .collect();
        for id in stale {
            self.remove(renderer, id);
        }
        if self.bytes > BUDGET_BYTES {
            let mut order: Vec<(u64, u64)> = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.used != frame)
                .map(|(&id, entry)| (entry.used, id))
                .collect();
            order.sort_unstable();
            for (_, id) in order {
                if self.bytes <= BUDGET_BYTES {
                    break;
                }
                self.remove(renderer, id);
            }
        }
    }

    fn remove(&mut self, renderer: &mut Renderer, id: u64) {
        if let Some(entry) = self.entries.remove(&id) {
            renderer.override_image(&entry.image, None);
            self.bytes -= entry.bytes;
            entry.texture.destroy();
        }
    }

    /// The renderer is gone (the window was suspended): its textures went with it.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}
