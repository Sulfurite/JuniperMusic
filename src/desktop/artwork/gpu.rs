use dioxus::native::{CustomPaintCtx, CustomPaintSource, DeviceHandle, TextureHandle, use_wgpu};

use super::LatestFrame;
use crate::motion::DecodedFrame;

fn bounded_canvas(width: u32, height: u32, large: bool) -> (u32, u32) {
    let limit: u32 = if large { 1440 } else { 768 };
    let edge = width.max(height);
    if edge <= limit {
        return (width, height);
    }
    let scale =
        |side| ((u64::from(side) * u64::from(limit)) / u64::from(edge)).max(1) as u32;
    (scale(width), scale(height))
}

pub(super) fn use_frame_source(latest: LatestFrame, large: bool) -> u64 {
    #[cfg(test)]
    TEST_FRAME.with_borrow_mut(|slot| *slot = Some(latest.clone()));
    use_wgpu(move || VideoPainter { latest, large, gpu: None })
}

struct VideoPainter {
    latest: LatestFrame,
    large: bool,
    gpu: Option<VideoGpu>,
}

impl CustomPaintSource for VideoPainter {
    fn resume(&mut self, device: &DeviceHandle) {
        self.gpu = Some(VideoGpu::new(device));
    }

    fn suspend(&mut self) {
        self.gpu = None;
    }

    fn render(
        &mut self,
        mut ctx: CustomPaintCtx<'_>,
        width: u32,
        height: u32,
        _scale: f64,
    ) -> Option<TextureHandle> {
        let gpu = self.gpu.as_mut()?;
        if width == 0 || height == 0 {
            if let Some(target) = gpu.target.take() {
                ctx.unregister_texture(target.handle);
            }
            return None;
        }
        let (width, height) = bounded_canvas(width, height, self.large);
        let frame = self.latest.take();
        if let Some(frame) = frame.as_ref() {
            gpu.upload(frame);
        }
        let input = gpu.input.as_ref()?;
        let resizing = gpu
            .target
            .as_ref()
            .is_none_or(|target| target.size.width != width || target.size.height != height);
        if resizing {
            if let Some(target) = gpu.target.take() {
                ctx.unregister_texture(target.handle);
            }
            gpu.target = gpu.create_target(&mut ctx, width, height);
        }
        let target = gpu.target.as_ref()?;
        if frame.is_some() || resizing {
            gpu.paint(input, target);
        }
        Some(target.handle.clone())
    }
}

struct VideoGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    dimensions: wgpu::Buffer,
    input: Option<InputFrame>,
    target: Option<OutputFrame>,
}

struct InputFrame {
    texture: wgpu::Texture,
    bindings: wgpu::BindGroup,
}

struct OutputFrame {
    size: wgpu::Extent3d,
    view: wgpu::TextureView,
    handle: TextureHandle,
}

impl VideoGpu {
    fn new(handle: &DeviceHandle) -> Self {
        let device = handle.device.clone();
        let queue = handle.queue.clone();
        let source = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("animated artwork crop"),
            source: wgpu::ShaderSource::Wgsl(include_str!("cover.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("animated artwork crop"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &source,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &source,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let dimensions = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("animated artwork canvas dimensions"),
            size: 8,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            device,
            queue,
            pipeline,
            sampler,
            dimensions,
            input: None,
            target: None,
        }
    }

    fn upload(&mut self, frame: &DecodedFrame) {
        let size = wgpu::Extent3d {
            width: frame.width,
            height: frame.height,
            depth_or_array_layers: 1,
        };
        let input = self.input.get_or_insert_with(|| {
            Self::create_input(
                &self.device,
                &self.pipeline,
                &self.sampler,
                &self.dimensions,
                size,
            )
        });
        if input.texture.size() != size {
            *input = Self::create_input(
                &self.device,
                &self.pipeline,
                &self.sampler,
                &self.dimensions,
                size,
            );
        }
        self.queue.write_texture(
            input.texture.as_image_copy(),
            &frame.bgra,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(frame.width * 4),
                rows_per_image: Some(frame.height),
            },
            size,
        );
        #[cfg(test)]
        super::UPLOADS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn create_input(
        device: &wgpu::Device,
        pipeline: &wgpu::RenderPipeline,
        sampler: &wgpu::Sampler,
        dimensions: &wgpu::Buffer,
        size: wgpu::Extent3d,
    ) -> InputFrame {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("animated artwork decoded frame"),
            size,
            dimension: wgpu::TextureDimension::D2,
            mip_level_count: 1,
            sample_count: 1,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("animated artwork inputs"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: dimensions.as_entire_binding(),
                },
            ],
        });
        InputFrame { texture, bindings }
    }

    fn create_target(&self, ctx: &mut CustomPaintCtx<'_>, width: u32, height: u32) -> Option<OutputFrame> {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("animated artwork canvas"),
            size,
            dimension: wgpu::TextureDimension::D2,
            mip_level_count: 1,
            sample_count: 1,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&(width as f32).to_ne_bytes());
        bytes[4..].copy_from_slice(&(height as f32).to_ne_bytes());
        self.queue.write_buffer(&self.dimensions, 0, &bytes);
        let view = texture.create_view(&Default::default());
        let handle = ctx.register_texture(texture)?;
        Some(OutputFrame { size, view, handle })
    }

    fn paint(&self, input: &InputFrame, target: &OutputFrame) {
        let mut commands = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("animated artwork crop"),
            });
        {
            let mut pass = commands.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("animated artwork crop"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &input.bindings, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(commands.finish()));
    }
}

#[cfg(test)]
mod tests {
    use super::bounded_canvas;

    #[test]
    fn bounds_gpu_backing_without_distorting_canvas_aspect() {
        assert_eq!(bounded_canvas(350, 280, false), (350, 280));
        assert_eq!(bounded_canvas(2560, 1440, false), (768, 432));
        assert_eq!(bounded_canvas(2560, 1440, true), (1440, 810));
        assert_eq!(bounded_canvas(1440, 2560, true), (810, 1440));
        assert_eq!(bounded_canvas(1, u32::MAX, true), (1, 1440));
    }
}

// A single cover in the headless fixture. Take from the actual decoder
// mailbox and exercise the texture write without creating a desktop window.
#[cfg(test)]
thread_local! {
    static TEST_FRAME: std::cell::RefCell<Option<LatestFrame>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn upload_probe() -> impl FnMut() {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let mut gpu = VideoGpu::new(&DeviceHandle { instance, adapter, device, queue });
    move || {
        if let Some(frame) = TEST_FRAME.with_borrow(|slot| slot.as_ref().and_then(LatestFrame::take)) {
            gpu.upload(&frame);
            gpu.queue.submit([]);
        }
    }
}
