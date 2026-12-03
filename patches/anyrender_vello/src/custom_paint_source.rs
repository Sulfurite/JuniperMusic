// Modified by JuniperMusic to track texture ownership for each custom paint source and to let a
// source draw straight into the window scene.
use kurbo::Affine;
use peniko::ImageData;
use vello::{Renderer as VelloRenderer, Scene};
use wgpu::{Texture, TextureFormat, TextureUsages};
pub use wgpu_context::DeviceHandle;

pub trait CustomPaintSource: 'static {
    fn resume(&mut self, device_handle: &DeviceHandle);
    fn suspend(&mut self);
    fn render(
        &mut self,
        ctx: CustomPaintCtx<'_>,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Option<TextureHandle>;

    /// Draws the canvas content into the window scene. `transform` maps the canvas' top-left corner,
    /// in physical pixels, to the window; `width` and `height` are physical pixels. Return `false`
    /// to fall back to [`CustomPaintSource::render`]. Drawing here needs no texture, no second
    /// Vello pass and no copy into Vello's image atlas.
    fn paint(
        &mut self,
        _scene: &mut Scene,
        _transform: Affine,
        _width: u32,
        _height: u32,
        _scale: f64,
    ) -> bool {
        false
    }
}

pub(crate) struct RegisteredPaintSource {
    pub source: Box<dyn CustomPaintSource>,
    pub textures: Vec<TextureHandle>,
}

pub struct CustomPaintCtx<'r> {
    pub(crate) renderer: &'r mut VelloRenderer,
    textures: &'r mut Vec<TextureHandle>,
}

#[derive(Clone, PartialEq)]
pub struct TextureHandle(pub ImageData);

impl CustomPaintCtx<'_> {
    pub(crate) fn new<'a>(
        renderer: &'a mut VelloRenderer,
        textures: &'a mut Vec<TextureHandle>,
    ) -> CustomPaintCtx<'a> {
        CustomPaintCtx { renderer, textures }
    }

    pub fn register_texture(&mut self, texture: Texture) -> Option<TextureHandle> {
        // Vello copies the whole RGBA texture into a single-sample image atlas.
        if texture.format() != TextureFormat::Rgba8Unorm
            || texture.sample_count() != 1
            || !texture.usage().contains(TextureUsages::COPY_SRC)
        {
            eprintln!("Vello rejected an incompatible custom paint texture: {texture:?}");
            return None;
        }
        let handle = TextureHandle(self.renderer.register_texture(texture));
        self.textures.push(handle.clone());
        Some(handle)
    }

    pub fn unregister_texture(&mut self, handle: TextureHandle) {
        self.textures.retain(|registered| registered != &handle);
        self.renderer.unregister_texture(handle.0);
    }
}
