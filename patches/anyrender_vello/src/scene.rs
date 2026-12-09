// Modified by JuniperMusic to track custom texture ownership, scale backing textures and let
// custom sources draw straight into the scene.
use anyrender::{CustomPaint, NormalizedCoord, Paint, PaintRef, PaintScene};
use kurbo::{Affine, Rect, Shape, Stroke};
use peniko::{BlendMode, BrushRef, Color, Fill, FontData, ImageBrush, StyleRef};
use rustc_hash::FxHashMap;
use vello::Renderer as VelloRenderer;

use backdrop_filter::BackdropFilter;

use crate::custom_paint_source::{CustomPaintCtx, RegisteredPaintSource};
use crate::glass::Splitter;
use crate::image_cache::Uploads;

pub struct VelloScenePainter<'r, 's> {
    pub(crate) renderer: Option<&'r mut VelloRenderer>,
    pub(crate) custom_paint_sources: Option<&'r mut FxHashMap<u64, RegisteredPaintSource>>,
    pub(crate) inner: &'s mut vello::Scene,
    /// Cuts the scene at `backdrop-filter` elements; `None` paints them without a backdrop.
    pub(crate) splitter: Option<&'r mut Splitter>,
    /// Keeps pictures on the GPU between frames; `None` lets Vello upload them each frame.
    pub(crate) uploads: Option<Uploads<'r>>,
}

impl VelloScenePainter<'_, '_> {
    pub fn new<'s>(scene: &'s mut vello::Scene) -> VelloScenePainter<'static, 's> {
        VelloScenePainter {
            renderer: None,
            custom_paint_sources: None,
            inner: scene,
            splitter: None,
            uploads: None,
        }
    }

    fn render_custom_source(
        &mut self,
        custom_paint: CustomPaint,
        transform: Affine,
    ) -> Option<peniko::ImageBrush> {
        let (Some(renderer), Some(custom_paint_sources)) =
            (&mut self.renderer, &mut self.custom_paint_sources)
        else {
            return None;
        };

        let CustomPaint {
            source_id,
            width,
            height,
            scale,
        } = custom_paint;

        // Render custom paint source
        let source = custom_paint_sources.get_mut(&source_id)?;
        if source.source.paint(self.inner, transform, width, height, scale) {
            return None;
        }
        let ctx = CustomPaintCtx::new(renderer, &mut source.textures);
        let texture_handle = source.source.render(ctx, width, height, scale)?;

        // Return dummy image
        Some(ImageBrush::new(texture_handle.0))
    }
}

impl PaintScene for VelloScenePainter<'_, '_> {
    fn reset(&mut self) {
        self.inner.reset();
        if let Some(splitter) = &mut self.splitter {
            splitter.reset();
        }
    }

    fn push_layer(
        &mut self,
        blend: impl Into<BlendMode>,
        alpha: f32,
        transform: Affine,
        clip: &impl Shape,
    ) {
        let blend = blend.into();
        if let Some(splitter) = &mut self.splitter {
            splitter.push_layer(blend, alpha, transform, clip);
        }
        self.inner.push_layer(blend, alpha, transform, clip);
    }

    fn push_clip_layer(&mut self, transform: Affine, clip: &impl Shape) {
        #[allow(deprecated, reason = "the clip layer of anyrender 0.6")]
        self.push_layer(peniko::Mix::Clip, 1.0, transform, clip);
    }

    fn pop_layer(&mut self) {
        if let Some(splitter) = &mut self.splitter {
            splitter.pop_layer();
        }
        self.inner.pop_layer();
    }

    fn stroke<'a>(
        &mut self,
        style: &Stroke,
        transform: Affine,
        paint_ref: impl Into<PaintRef<'a>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
    ) {
        let paint_ref: PaintRef<'_> = paint_ref.into();
        let brush_ref: BrushRef<'_> = paint_ref.into();
        if let Some(splitter) = &mut self.splitter {
            let width = style.width;
            splitter.painted(transform, shape.bounding_box().inflate(width, width));
        }
        self.inner
            .stroke(style, transform, brush_ref, brush_transform, shape);
    }

    fn fill<'a>(
        &mut self,
        style: Fill,
        transform: Affine,
        paint: impl Into<PaintRef<'a>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
    ) {
        let paint: PaintRef<'_> = paint.into();
        if let Paint::Custom(custom) = &paint
            && let Some(filter) = custom.downcast_ref::<BackdropFilter>()
        {
            if let Some(splitter) = &mut self.splitter {
                splitter.glass(self.inner, transform, shape.bounding_box(), *filter);
            }
            return;
        }
        if let Some(splitter) = &mut self.splitter {
            splitter.painted(transform, shape.bounding_box());
        }

        let brush_ref: BrushRef<'_> = match paint {
            Paint::Solid(color) => BrushRef::Solid(color),
            Paint::Gradient(gradient) => BrushRef::Gradient(gradient),
            Paint::Image(image) => {
                if let (Some(renderer), Some(uploads)) = (&mut self.renderer, &mut self.uploads) {
                    uploads.keep(renderer, image.image);
                }
                BrushRef::Image(image)
            }
            Paint::Custom(custom_paint) => {
                let Some(custom_paint) = custom_paint.downcast_ref::<CustomPaint>() else {
                    return;
                };
                let Some(image) = self.render_custom_source(*custom_paint, transform) else {
                    return;
                };
                let scale = Affine::scale_non_uniform(
                    f64::from(custom_paint.width) / f64::from(image.image.width),
                    f64::from(custom_paint.height) / f64::from(image.image.height),
                );
                self.inner.fill(
                    style,
                    transform,
                    BrushRef::Image(image.as_ref()),
                    Some(brush_transform.unwrap_or(Affine::IDENTITY) * scale),
                    shape,
                );
                return;
            }
        };

        self.inner
            .fill(style, transform, brush_ref, brush_transform, shape);
    }

    fn draw_glyphs<'a, 's: 'a>(
        &'a mut self,
        font: &'a FontData,
        font_size: f32,
        hint: bool,
        normalized_coords: &'a [NormalizedCoord],
        style: impl Into<StyleRef<'a>>,
        paint: impl Into<PaintRef<'a>>,
        brush_alpha: f32,
        transform: Affine,
        glyph_transform: Option<Affine>,
        glyphs: impl Iterator<Item = anyrender::Glyph>,
    ) {
        let glyphs: Vec<_> = glyphs.collect();
        if let Some(splitter) = &mut self.splitter {
            // Outlines are not measured here; an em around each origin covers them.
            let em = f64::from(font_size);
            let area = glyphs
                .iter()
                .map(|glyph| {
                    let (x, y) = (f64::from(glyph.x), f64::from(glyph.y));
                    Rect::new(x - em * 0.5, y - em * 1.2, x + em * 1.5, y + em * 0.5)
                })
                .reduce(|area, glyph| area.union(glyph));
            if let Some(area) = area {
                splitter.painted(transform, area);
            }
        }
        self.inner
            .draw_glyphs(font)
            .font_size(font_size)
            .hint(hint)
            .normalized_coords(normalized_coords)
            .brush(paint.into())
            .brush_alpha(brush_alpha)
            .transform(transform)
            .glyph_transform(glyph_transform)
            .draw(
                style,
                glyphs.into_iter().map(|g: anyrender::Glyph| vello::Glyph {
                    id: g.id,
                    x: g.x,
                    y: g.y,
                }),
            );
    }

    fn draw_box_shadow(
        &mut self,
        transform: Affine,
        rect: Rect,
        brush: Color,
        radius: f64,
        std_dev: f64,
    ) {
        if let Some(splitter) = &mut self.splitter {
            let reach = std_dev * 2.5;
            splitter.painted(transform, rect.inflate(reach, reach));
        }
        self.inner
            .draw_blurred_rounded_rect(transform, rect, brush, radius, std_dev);
    }
}
