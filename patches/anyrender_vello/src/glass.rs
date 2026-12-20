//! CSS `backdrop-filter`.
//!
//! The window scene is cut at every element whose backdrop was already painted. Each cut renders
//! the scene so far, blurs the region under the element, and draws it back as glass: a rounded
//! rectangle that bends the backdrop along its edge and carries a thin highlight. The rest of the
//! scene is then rendered over it. Frames without such elements stay a single Vello pass.

use backdrop_filter::BackdropFilter;
use bytemuck::{Pod, Zeroable};
use kurbo::{Affine, BezPath, Rect, Shape};
use peniko::BlendMode;
use vello::Scene;
use wgpu::util::DeviceExt as _;

/// Past this many rectangles, painted areas are merged into one.
const MAX_PAINTED: usize = 96;
const LEVELS: usize = 3;
const UNIFORM_STRIDE: u64 = 256;

struct Layer {
    blend: BlendMode,
    alpha: f32,
    transform: Affine,
    clip: BezPath,
    /// Window bounds of this layer and all of its parents.
    bounds: Rect,
}

pub(crate) struct Glass {
    rect: Rect,
    clip: Rect,
    filter: BackdropFilter,
    alpha: f32,
}

/// Scene content and the glass that is drawn over it.
pub(crate) struct Segment {
    pub scene: Scene,
    pub glass: Vec<Glass>,
}

/// Cuts the scene of one frame while it is painted.
#[derive(Default)]
pub(crate) struct Splitter {
    pub segments: Vec<Segment>,
    layers: Vec<Layer>,
    /// Window areas painted since the last cut.
    painted: Vec<Rect>,
    /// Finished scenes keep their buffers for the next frame.
    spare: Vec<Scene>,
}

impl Splitter {
    pub fn reset(&mut self) {
        for mut segment in self.segments.drain(..) {
            segment.scene.reset();
            self.spare.push(segment.scene);
        }
        self.layers.clear();
        self.painted.clear();
    }

    pub fn push_layer(
        &mut self,
        blend: BlendMode,
        alpha: f32,
        transform: Affine,
        clip: &impl Shape,
    ) {
        let mut bounds = transform.transform_rect_bbox(clip.bounding_box());
        if let Some(parent) = self.layers.last() {
            bounds = bounds.intersect(parent.bounds);
        }
        self.layers.push(Layer {
            blend,
            alpha,
            transform,
            clip: clip.to_path(0.1),
            bounds,
        });
    }

    pub fn pop_layer(&mut self) {
        self.layers.pop();
    }

    pub fn painted(&mut self, transform: Affine, shape: Rect) {
        let mut rect = transform.transform_rect_bbox(shape);
        if let Some(layer) = self.layers.last() {
            rect = rect.intersect(layer.bounds);
        }
        if rect.width() <= 0.0
            || rect.height() <= 0.0
            || self.painted.iter().any(|known| contains(*known, rect))
        {
            return;
        }
        if self.painted.len() >= MAX_PAINTED {
            let all = self.painted.drain(..).fold(rect, |all, next| all.union(next));
            self.painted.push(all);
        } else {
            self.painted.push(rect);
        }
    }

    pub fn glass(
        &mut self,
        scene: &mut Scene,
        transform: Affine,
        shape: Rect,
        filter: BackdropFilter,
    ) {
        let rect = transform.transform_rect_bbox(shape);
        let clip = self
            .layers
            .last()
            .map_or(rect, |layer| rect.intersect(layer.bounds));
        if clip.width() < 1.0 || clip.height() < 1.0 {
            return;
        }
        let scale = transform.determinant().abs().sqrt() as f32;
        let filter = BackdropFilter {
            blur: filter.blur * scale,
            radii: filter.radii.map(|radius| radius * scale),
            ..filter
        };
        let alpha = self.layers.iter().map(|layer| layer.alpha).product();
        let glass = Glass { rect, clip, filter, alpha };

        let reach = f64::from(filter.blur) * 3.0;
        let reach = rect.inflate(reach, reach);
        let covered = self
            .painted
            .iter()
            .any(|painted| painted.overlaps(reach));
        // Nothing was painted here since the last cut, so this glass shows the same backdrop.
        if !covered && let Some(segment) = self.segments.last_mut() {
            segment.glass.push(glass);
            return;
        }
        let next = self.spare.pop().unwrap_or_default();
        let mut below = std::mem::replace(scene, next);
        // Close open clip/blend layers on the finished segment so Vello emits CMD_END_CLIP
        // and composites them onto the backdrop on partial 16x16 edge tiles.
        for _ in 0..self.layers.len() {
            below.pop_layer();
        }
        self.segments.push(Segment { scene: below, glass: vec![glass] });
        self.painted.clear();
        // Re-open the same layers on the next segment.
        for layer in &self.layers {
            scene.push_layer(layer.blend, layer.alpha, layer.transform, &layer.clip);
        }
    }
}

fn contains(outer: Rect, inner: Rect) -> bool {
    outer.x0 <= inner.x0 && outer.y0 <= inner.y0 && outer.x1 >= inner.x1 && outer.y1 >= inner.y1
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    /// Glass rectangle in window pixels: x, y, width, height.
    rect: [f32; 4],
    radii: [f32; 4],
    /// Sampled pixels are clamped to this source area: x0, y0, x1, y1.
    bounds: [f32; 4],
    /// Blur step in source pixels: x, y; then the Gaussian deviation.
    step: [f32; 4],
    /// Saturation, brightness, contrast, opacity.
    color: [f32; 4],
    /// Source pixels per window pixel, then the lens width in window pixels.
    lens: [f32; 4],
}

/// Pipelines and textures, created with the first glass element.
pub(crate) struct GlassRenderer {
    down: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
    over: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    textures: Option<Textures>,
}

struct Textures {
    size: (u32, u32),
    overlay: wgpu::TextureView,
    /// Two textures per level, at 1/2, 1/4 and 1/8 of the window.
    levels: [[wgpu::TextureView; 2]; LEVELS],
}

struct Pass<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    source: &'a wgpu::TextureView,
    target: &'a wgpu::TextureView,
    area: Rect,
    uniforms: Uniforms,
    clear: bool,
}

impl GlassRenderer {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("glass.wgsl"));
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Glass"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(size_of::<Uniforms>() as u64),
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    2,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Glass"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = |entry: &str, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview: None,
                cache: None,
            })
        };
        Self {
            down: pipeline("down", None),
            blur: pipeline("blur", None),
            glass: pipeline("glass", Some(wgpu::BlendState::ALPHA_BLENDING)),
            // Vello stores separate alpha, which is what ALPHA_BLENDING expects.
            over: pipeline("over", Some(wgpu::BlendState::ALPHA_BLENDING)),
            layout,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            textures: None,
        }
    }

    /// The transparent texture for the scene over the glass, of the window's size.
    pub fn overlay(&mut self, device: &wgpu::Device, size: (u32, u32)) -> wgpu::TextureView {
        self.textures(device, size).overlay.clone()
    }

    fn textures(&mut self, device: &wgpu::Device, size: (u32, u32)) -> &Textures {
        if self.textures.as_ref().is_none_or(|textures| textures.size != size) {
            let texture = |(width, height): (u32, u32), usage| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("Glass"),
                        size: wgpu::Extent3d {
                            width: width.max(1),
                            height: height.max(1),
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            self.textures = Some(Textures {
                size,
                overlay: texture(size, wgpu::TextureUsages::STORAGE_BINDING),
                levels: std::array::from_fn(|level| {
                    std::array::from_fn(|_| {
                        texture(
                            level_size(size, level),
                            wgpu::TextureUsages::RENDER_ATTACHMENT,
                        )
                    })
                }),
            });
        }
        self.textures.as_ref().unwrap()
    }

    /// Draws the glass of one segment onto `target`, which holds everything below it.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        glass: &[Glass],
    ) {
        self.textures(device, size);
        for glass in glass {
            let passes = self.passes(target, size, glass);
            self.run(device, encoder, &passes);
        }
    }

    fn passes<'a>(
        &'a self,
        target: &'a wgpu::TextureView,
        size: (u32, u32),
        glass: &Glass,
    ) -> Vec<Pass<'a>> {
        let textures = self.textures.as_ref().expect("glass textures");
        let window = Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1));
        let visible = glass.clip.intersect(window);
        if visible.width() < 1.0 || visible.height() < 1.0 {
            return Vec::new();
        }
        let filter = glass.filter;
        // Blur at the smallest size that keeps the kernel short and the result smooth.
        let top = match filter.blur {
            blur if blur <= 4.0 => 0,
            blur if blur <= 12.0 => 1,
            _ => 2,
        };
        let shortest = glass.rect.width().min(glass.rect.height()) as f32;
        let radius = filter
            .radii
            .into_iter()
            .fold(0.0, f32::max)
            .min(shortest / 2.0);
        // Square edges are bars and shades; only rounded glass bends its backdrop.
        let lens = if radius > 0.0 {
            (radius * 0.9).clamp(6.0, 26.0).min(shortest * 0.4)
        } else {
            0.0
        };
        let margin = f64::from(filter.blur) * 2.5 + 8.0;
        let region = visible.inflate(margin, margin).intersect(window);
        let area = |level: usize| {
            let scale = 1.0 / f64::from(2u32 << level);
            let (width, height) = level_size(size, level);
            Rect::new(
                (region.x0 * scale).floor().max(0.0),
                (region.y0 * scale).floor().max(0.0),
                (region.x1 * scale).ceil().min(f64::from(width)),
                (region.y1 * scale).ceil().min(f64::from(height)),
            )
        };
        let bounds = |rect: Rect| {
            [
                rect.x0 as f32 + 0.5,
                rect.y0 as f32 + 0.5,
                rect.x1 as f32 - 0.5,
                rect.y1 as f32 - 0.5,
            ]
        };
        let base = Uniforms {
            rect: [
                glass.rect.x0 as f32,
                glass.rect.y0 as f32,
                glass.rect.width() as f32,
                glass.rect.height() as f32,
            ],
            radii: filter.radii,
            bounds: [0.0; 4],
            step: [0.0; 4],
            color: [filter.saturate, filter.brightness, filter.contrast, glass.alpha],
            lens: [0.0; 4],
        };
        let mut passes = Vec::new();
        for level in 0..=top {
            let (source, source_area) = if level == 0 {
                (target, region)
            } else {
                (&textures.levels[level - 1][0], area(level - 1))
            };
            passes.push(Pass {
                pipeline: &self.down,
                source,
                target: &textures.levels[level][0],
                area: area(level),
                uniforms: Uniforms { bounds: bounds(source_area), ..base },
                clear: true,
            });
        }
        let scale = (2u32 << top) as f32;
        let deviation = filter.blur / scale;
        if deviation > 0.2 {
            let levels = &textures.levels[top];
            for (from, to, x, y) in [(0, 1, 1.0, 0.0), (1, 0, 0.0, 1.0)] {
                passes.push(Pass {
                    pipeline: &self.blur,
                    source: &levels[from],
                    target: &levels[to],
                    area: area(top),
                    uniforms: Uniforms {
                        bounds: bounds(area(top)),
                        step: [x, y, deviation, 0.0],
                        ..base
                    },
                    clear: true,
                });
            }
        }
        passes.push(Pass {
            pipeline: &self.glass,
            source: &textures.levels[top][0],
            target,
            area: visible,
            uniforms: Uniforms {
                bounds: bounds(area(top)),
                lens: [1.0 / scale, lens, 0.0, 0.0],
                ..base
            },
            clear: false,
        });
        passes
    }

    /// Puts the scene painted after the glass over it.
    pub fn composite(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let textures = self.textures.as_ref().expect("glass textures");
        self.run(
            device,
            encoder,
            &[Pass {
                pipeline: &self.over,
                source: &textures.overlay,
                target,
                area: Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1)),
                uniforms: Uniforms::zeroed(),
                clear: false,
            }],
        );
    }

    fn run(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, passes: &[Pass<'_>]) {
        if passes.is_empty() {
            return;
        }
        let mut bytes = vec![0; passes.len() * UNIFORM_STRIDE as usize];
        for (slot, pass) in bytes.chunks_mut(UNIFORM_STRIDE as usize).zip(passes) {
            slot[..size_of::<Uniforms>()].copy_from_slice(bytemuck::bytes_of(&pass.uniforms));
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Glass uniforms"),
            contents: &bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        for (index, pass) in passes.iter().enumerate() {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Glass"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &buffer,
                            offset: 0,
                            size: wgpu::BufferSize::new(size_of::<Uniforms>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(pass.source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Glass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: pass.target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if pass.clear {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            let (x, y) = (pass.area.x0.floor().max(0.0), pass.area.y0.floor().max(0.0));
            let texture = pass.target.texture();
            render.set_scissor_rect(
                x as u32,
                y as u32,
                ((pass.area.x1.ceil() - x) as u32).min(texture.width() - x as u32),
                ((pass.area.y1.ceil() - y) as u32).min(texture.height() - y as u32),
            );
            render.set_pipeline(pass.pipeline);
            render.set_bind_group(0, &group, &[(index as u64 * UNIFORM_STRIDE) as u32]);
            render.draw(0..3, 0..1);
        }
    }
}

fn level_size(window: (u32, u32), level: usize) -> (u32, u32) {
    (
        window.0.div_ceil(2 << level).max(1),
        window.1.div_ceil(2 << level).max(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glass(splitter: &mut Splitter, scene: &mut Scene, rect: Rect) {
        let filter = BackdropFilter { blur: 10.0, ..BackdropFilter::default() };
        splitter.glass(scene, Affine::IDENTITY, rect, filter);
    }

    #[test]
    fn glass_over_the_same_backdrop_shares_one_cut() {
        let mut splitter = Splitter::default();
        let mut scene = Scene::new();
        splitter.painted(Affine::IDENTITY, Rect::new(0.0, 0.0, 800.0, 600.0));
        glass(&mut splitter, &mut scene, Rect::new(0.0, 0.0, 100.0, 100.0));
        // The content of the first glass does not reach the second.
        splitter.painted(Affine::IDENTITY, Rect::new(10.0, 10.0, 90.0, 90.0));
        glass(&mut splitter, &mut scene, Rect::new(300.0, 300.0, 400.0, 400.0));
        assert_eq!(splitter.segments.len(), 1);
        assert_eq!(splitter.segments[0].glass.len(), 2);

        // A shade over the window is part of the next glass' backdrop.
        splitter.painted(Affine::IDENTITY, Rect::new(0.0, 0.0, 800.0, 600.0));
        glass(&mut splitter, &mut scene, Rect::new(200.0, 80.0, 600.0, 400.0));
        assert_eq!(splitter.segments.len(), 2);
        splitter.reset();
        assert!(splitter.segments.is_empty());
        assert_eq!(splitter.spare.len(), 2);
    }

    #[test]
    fn glass_outside_its_clip_is_dropped() {
        let mut splitter = Splitter::default();
        let mut scene = Scene::new();
        splitter.push_layer(
            peniko::Mix::Normal.into(),
            0.5,
            Affine::IDENTITY,
            &Rect::new(0.0, 0.0, 50.0, 50.0),
        );
        glass(&mut splitter, &mut scene, Rect::new(60.0, 0.0, 90.0, 40.0));
        assert!(splitter.segments.is_empty());
        glass(&mut splitter, &mut scene, Rect::new(20.0, 20.0, 90.0, 40.0));
        assert_eq!(splitter.segments[0].glass[0].clip, Rect::new(20.0, 20.0, 50.0, 40.0));
        assert_eq!(splitter.segments[0].glass[0].alpha, 0.5);
    }

    #[test]
    fn glass_cut_closes_open_layers_on_finished_segment() {
        let mut splitter = Splitter::default();
        let mut scene = Scene::new();
        let clip = Rect::new(0.0, 0.0, 1465.0, 764.0);
        splitter.push_layer(peniko::Mix::Normal.into(), 1.0, Affine::IDENTITY, &clip);
        scene.push_layer(peniko::Mix::Normal, 1.0, Affine::IDENTITY, &clip);
        splitter.painted(Affine::IDENTITY, clip);
        glass(&mut splitter, &mut scene, Rect::new(0.0, 0.0, 1465.0, 61.0));
        assert_eq!(splitter.segments.len(), 1);
        assert_eq!(splitter.segments[0].scene.encoding().n_open_clips, 0);
        assert_eq!(scene.encoding().n_open_clips, 1);
    }
}
