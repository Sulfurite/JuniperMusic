use super::{Clock, LineOptions, LineState, Motion, VocalText, linear_sweep};
use crate::model::LyricsRenderer;
use dioxus::{
    native::{CustomPaintCtx, CustomPaintSource, DeviceHandle, TextureHandle, use_wgpu},
    prelude::*,
};
use parley::{
    Alignment, AlignmentOptions, FontContext, Layout, LayoutContext, LineHeight,
    PositionedLayoutItem, StyleProperty,
};
use std::{cell::RefCell, rc::Rc, sync::Arc};
use vello::{
    Glyph, Scene,
    kurbo::Affine,
    peniko::{Color, Fill, Gradient},
};

#[derive(Clone, PartialEq)]
struct VocalStyle {
    visual: VocalText,
    font_size: f32,
    renderer: LyricsRenderer,
    animate: bool,
    opposite: bool,
    state: LineState,
    /// Manual scrolling shows every row unblurred, as the WebView build does.
    sharp: bool,
}

thread_local! {
    static FONTS: RefCell<(FontContext, LayoutContext<usize>)> = RefCell::new({
        let mut fonts = FontContext::new();
        fonts.collection.register_fonts(parley::fontique::Blob::new(Arc::new(
            include_bytes!("../../../assets/Inter.ttf").as_slice()
        )), None);
        (fonts, LayoutContext::new())
    });
}

/// Paints one lyric vocal straight into the window scene. The DOM keeps the same text with a
/// transparent colour for layout, hit testing and accessibility.
#[component]
pub(super) fn NativeVocal(
    visual: VocalText,
    options: LineOptions,
    clock: Clock,
    state: LineState,
    opposite: bool,
    scale: f32,
) -> Element {
    let font_size = options.font_size * scale;
    let style = VocalStyle {
        visual: visual.clone(),
        font_size,
        renderer: options.renderer,
        animate: options.animate,
        opposite,
        state,
        sharp: (clock.manual_scroll)(),
    };
    let live_style = use_hook(|| Rc::new(RefCell::new(style.clone())));
    *live_style.borrow_mut() = style;
    let painted = use_signal(|| false);
    let id = use_wgpu(move || Painter {
        style: live_style,
        clock,
        painted,
        layout: None,
        last: None,
        motions: Vec::new(),
        fragment: Scene::new(),
    });
    rsx! {
        span { class: "lyric-vocal lyric-gpu-row", style: "font-size:{font_size}px;line-height:1.26;",
            "data-gpu-painted": painted().to_string(),
            "{visual.0.text}"
            canvas { "aria-hidden": "true", "data-paint-source": "{id}" }
        }
    }
}

struct Painter {
    style: Rc<RefCell<VocalStyle>>,
    clock: Clock,
    painted: Signal<bool>,
    /// Text layout for (style, width, scale); rebuilt only when one of them changes.
    layout: Option<(VocalStyle, u32, f64, Layout<usize>)>,
    /// Inputs of the cached fragment.
    last: Option<(VocalStyle, u64, u32, f64)>,
    motions: Vec<Motion>,
    /// Glyphs in canvas-local physical pixels, appended to the window scene each frame.
    fragment: Scene,
}

fn layout(style: &VocalStyle, width: f32, scale: f32) -> Layout<usize> {
    FONTS.with_borrow_mut(|(fonts, context)| {
        let vocal = &style.visual.0;
        let mut builder = context.ranged_builder(fonts, &vocal.text, scale, true);
        builder.push_default(StyleProperty::FontStack(
            "Inter, Segoe UI, sans-serif".into(),
        ));
        builder.push_default(StyleProperty::FontWeight(parley::FontWeight::new(
            if vocal.background { 600.0 } else { 700.0 },
        )));
        builder.push_default(StyleProperty::FontSize(style.font_size));
        builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
            1.26,
        )));
        builder.push_default(StyleProperty::OverflowWrap(parley::OverflowWrap::Anywhere));
        for (index, segment) in vocal.segments.iter().enumerate() {
            builder.push(StyleProperty::Brush(index), segment.range.clone());
        }
        let mut result = builder.build(&vocal.text);
        result.break_all_lines(Some(width));
        result.align(
            Some(width),
            if style.opposite {
                Alignment::End
            } else {
                Alignment::Start
            },
            AlignmentOptions::default(),
        );
        result
    })
}

/// Layout depends on the text, alignment and size, not on the playback state.
fn same_layout(a: &VocalStyle, b: &VocalStyle) -> bool {
    a.visual == b.visual && a.opposite == b.opposite && a.font_size == b.font_size
}

impl CustomPaintSource for Painter {
    fn resume(&mut self, _device: &DeviceHandle) {}

    fn suspend(&mut self) {
        self.last = None;
    }

    fn render(
        &mut self,
        _ctx: CustomPaintCtx<'_>,
        _width: u32,
        _height: u32,
        _scale: f64,
    ) -> Option<TextureHandle> {
        None
    }

    fn paint(
        &mut self,
        scene: &mut Scene,
        transform: Affine,
        width: u32,
        _height: u32,
        scale: f64,
    ) -> bool {
        if width == 0 {
            return true;
        }
        let style = self.style.borrow().clone();
        let frame = self.clock.frame.get();
        let live = style.state.active || style.state.settling;
        let position = if live { frame.position } else { 0 };
        let key = (style.clone(), position, width, scale);
        if self.last.as_ref() != Some(&key) {
            self.draw(&style, frame, width, scale);
            self.last = Some(key);
        }
        scene.append(&self.fragment, Some(transform));
        if !*self.painted.peek() {
            self.painted.set(true);
        }
        true
    }
}

impl Painter {
    fn draw(&mut self, style: &VocalStyle, frame: super::Frame, width: u32, scale: f64) {
        if !self.layout.as_ref().is_some_and(|(old, w, s, _)| {
            same_layout(old, style) && *w == width && *s == scale
        }) {
            let fresh = layout(style, width as f32, scale as f32);
            self.layout = Some((style.clone(), width, scale, fresh));
            self.motions.clear();
        }
        let Some((_, _, _, text)) = &self.layout else {
            return;
        };
        self.fragment.reset();
        let vocal = &style.visual.0;
        self.motions
            .resize_with(vocal.segments.len(), Motion::default);
        let active = style.state.active || style.state.settling;
        let samples: Vec<_> = if active {
            self.motions
                .iter_mut()
                .zip(&vocal.segments)
                .map(|(motion, segment)| {
                    motion.sample(
                        segment.cue,
                        frame,
                        style.renderer,
                        style.animate,
                        vocal.line_synced,
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        let bloom = style.renderer == LyricsRenderer::Bloom;
        let fragment = &mut self.fragment;
        for line in text.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else {
                    continue;
                };
                let run = glyphs.run();
                let color = |alpha| Color::new([1.0, 1.0, 1.0, alpha]);
                let offset = f64::from(glyphs.offset());
                let width = f64::from(glyphs.advance()).max(1.0);
                let baseline = f64::from(glyphs.baseline());
                let font_size = f64::from(run.font_size());
                let mut draw =
                    |brush: vello::peniko::BrushRef<'_>, shift: (f64, f64), swell: f64| {
                        fragment
                            .draw_glyphs(run.font())
                            .font_size(run.font_size())
                            .normalized_coords(run.normalized_coords())
                            .glyph_transform(Some(Affine::scale(swell)))
                            .brush(brush)
                            .draw(
                                Fill::NonZero,
                                glyphs.positioned_glyphs().map(|g| Glyph {
                                    id: u32::from(g.id),
                                    x: g.x + shift.0 as f32,
                                    y: g.y + shift.1 as f32,
                                }),
                            );
                    };
                if let Some(sample) = samples.get(glyphs.style().brush) {
                    let shift = (sample.spread * font_size, sample.lift * font_size);
                    if sample.glow > 0.02 {
                        for (x, y) in halo((2.0 + sample.glow * 3.0) * scale) {
                            draw(
                                color((sample.glow * 0.055) as f32).into(),
                                (shift.0 + x, shift.1 + y),
                                sample.scale,
                            );
                        }
                    }
                    let gradient = if bloom {
                        let highlight = (-0.5 + 1.5 * linear_sweep(vocal, frame.position))
                            * f64::from(line.metrics().advance);
                        Gradient::new_linear((highlight, 0.0), (highlight + font_size * 0.882, 0.0))
                    } else if vocal.line_synced {
                        let edge =
                            baseline - font_size + (sample.sweep + 0.2) / 1.2 * font_size * 1.2;
                        Gradient::new_linear((0.0, edge), (0.0, edge + font_size * 0.2))
                    } else {
                        let edge = offset + width * sample.sweep;
                        Gradient::new_linear((edge, 0.0), (edge + width * 0.2, 0.0))
                    }
                    .with_stops([
                        color(1.0),
                        color(if vocal.background { 0.28 } else { 0.43 }),
                    ]);
                    draw((&gradient).into(), shift, sample.scale);
                } else {
                    let alpha = if bloom {
                        if style.state.past { 0.35 } else { 0.45 }
                    } else {
                        0.5
                    };
                    let radius = if style.sharp {
                        0.0
                    } else {
                        (style.state.distance as f64 * 1.25).min(6.83) * scale
                    };
                    if radius > 0.0 {
                        for shift in halo(radius * 0.72) {
                            draw(color(alpha / 8.0).into(), shift, 1.0);
                        }
                        draw(color(alpha * 0.4).into(), (0.0, 0.0), 1.0);
                    } else {
                        draw(color(alpha).into(), (0.0, 0.0), 1.0);
                    }
                }
            }
        }
    }
}

fn halo(radius: f64) -> [(f64, f64); 8] {
    std::array::from_fn(|i| {
        let (sin, cos) = (i as f64 * std::f64::consts::TAU / 8.0).sin_cos();
        (radius * cos, radius * sin)
    })
}
