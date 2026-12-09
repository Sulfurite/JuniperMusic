// The Spring look adapts Spicy Lyrics (GamerNation12/spicetify-extensions, spicy-lyrics at
// 8ee3121b: css/Lyrics/Mixed.css and utils/Lyrics/Animator), AGPL-3.0.
// See assets/third-party/spicy-lyrics/LICENSE.

use super::animation::{
    BLUR_MULTIPLIER, Cue, Kind, LineLook, MAX_BLUR, Mode, Phase, gradient_width, idle, line_look,
};
use super::{Clock, LineOptions, LineState, Motion, Origin, VocalText};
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
    peniko::{BrushRef, Color, Fill, Gradient},
};

#[derive(Clone, PartialEq)]
struct VocalStyle {
    visual: VocalText,
    font_size: f32,
    /// Size of the lead vocal: transforms are relative to it, as `--DefaultLyricsSize` is.
    lyric_size: f32,
    mode: Mode,
    opposite: bool,
    state: LineState,
    /// Manual scrolling shows every row unblurred, as the WebView build does.
    sharp: bool,
    minimal: bool,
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
        lyric_size: options.font_size,
        mode: options.mode(),
        opposite,
        state,
        sharp: (clock.manual_scroll)() || !options.blur,
        minimal: options.minimal,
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
        groups: Vec::new(),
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
    #[allow(clippy::type_complexity)]
    layout: Option<(VocalStyle, (u32, u32), f64, Layout<usize>)>,
    /// Inputs of the cached fragment.
    last: Option<(VocalStyle, u64, (u32, u32), f64)>,
    /// Springs of each segment (syllable or letter).
    motions: Vec<Motion>,
    /// Springs of each letter group as a whole.
    groups: Vec<Motion>,
    /// Glyphs in canvas-local physical pixels, appended to the window scene each frame.
    fragment: Scene,
}

/// The font of the DOM text the vocal is painted over (spicy-lyrics.css): the lead vocal is in
/// `.lyric-line` (weight 720, letter-spacing -.034em), a background vocal in `.lyric-bg-line`
/// (weight 600). The painted text must break into the same lines as that text, which sizes the
/// row: with other metrics a line near the column's width wrapped in one and not the other,
/// so its second line overlapped the next row or left a gap, and the row jumped as it became
/// active.
fn font(background: bool) -> (f32, f32) {
    if background { (600.0, 0.0) } else { (720.0, -0.034) }
}

fn layout(style: &VocalStyle, width: u32, height: u32, scale: f32) -> Layout<usize> {
    let vocal = &style.visual.0;
    held_layout(width, height, style.font_size * scale, |width| {
        let ranges = vocal.segments.iter().map(|segment| segment.range.clone());
        text_layout(&vocal.text, ranges, vocal.background, style.font_size, style.opposite, width, scale)
    })
}

/// The layout breaking into as many lines as the DOM row holds. The DOM breaks the text at
/// the column's exact width, the canvas gets it cut to whole pixels: a line that filled the
/// column broke one word early here, and the extra line ran over the next row. Within a pixel
/// either way of the canvas, the width that gives the DOM's line count wins.
fn held_layout(width: u32, height: u32, line_height: f32, lay: impl Fn(f32) -> Layout<usize>) -> Layout<usize> {
    let held = (height as f32 / (line_height * 1.26)).round() as usize;
    let width = width as f32;
    let first = lay(width);
    if first.len() == held {
        return first;
    }
    let other = if first.len() > held { width + 1.0 } else { (width - 1.0).max(1.0) };
    let second = lay(other);
    if second.len() == held { second } else { first }
}

fn text_layout(
    text: &str,
    segments: impl Iterator<Item = std::ops::Range<usize>>,
    background: bool,
    font_size: f32,
    opposite: bool,
    width: f32,
    scale: f32,
) -> Layout<usize> {
    FONTS.with_borrow_mut(|(fonts, context)| {
        let (weight, tracking) = font(background);
        let mut builder = context.ranged_builder(fonts, text, scale, true);
        builder.push_default(StyleProperty::FontStack(
            "Inter, Segoe UI, sans-serif".into(),
        ));
        builder.push_default(StyleProperty::FontWeight(parley::FontWeight::new(weight)));
        builder.push_default(StyleProperty::FontSize(font_size));
        builder.push_default(StyleProperty::LetterSpacing(tracking * font_size));
        builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
            1.26,
        )));
        builder.push_default(StyleProperty::OverflowWrap(parley::OverflowWrap::Anywhere));
        for (index, range) in segments.enumerate() {
            builder.push(StyleProperty::Brush(index), range);
        }
        let mut result = builder.build(text);
        result.break_all_lines(Some(width));
        result.align(
            Some(width),
            if opposite {
                Alignment::End
            } else {
                Alignment::Start
            },
            AlignmentOptions::default(),
        );
        result
    })
}

/// How many lines the painter breaks a lead vocal into at `width` CSS pixels.
#[cfg(test)]
pub(in crate::desktop) fn painted_lines(text: &str, font_size: f32, width: f64, height: f64) -> usize {
    held_layout(width as u32, height as u32, font_size, |width| {
        text_layout(text, std::iter::once(0..text.len()), false, font_size, false, width, 1.0)
    })
    .len()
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
        height: u32,
        scale: f64,
    ) -> bool {
        if width == 0 {
            return true;
        }
        let style = self.style.borrow().clone();
        let frame = self.clock.frame.get();
        let live = style.state.active || style.state.settling;
        let position = if live { frame.position } else { 0 };
        let key = (style.clone(), position, (width, height), scale);
        if self.last.as_ref() != Some(&key) {
            self.draw(&style, frame, (width, height), scale);
            self.last = Some(key);
        }
        scene.append(&self.fragment, Some(transform));
        if !*self.painted.peek() {
            self.painted.set(true);
        }
        true
    }
}

/// Text colours of Mixed.css: `--gradient-alpha` (sung) and `--gradient-alpha-end` (unsung).
fn shades(background: bool, line_synced: bool, simple: bool) -> (f32, f32) {
    match (background, line_synced, simple) {
        (true, _, _) => (0.6, 0.3),
        (false, true, false) => (0.85, 0.35),
        (false, true, true) => (1.0, 0.35),
        (false, false, false) => (0.85, 0.5),
        (false, false, true) => (1.0, 0.3),
    }
}

/// The look of a line that is not being animated.
fn resting_look(mode: Mode, sung: bool, line_synced: bool, minimal: bool) -> LineLook {
    let cue = Cue {
        start: 1,
        end: 2,
        letter: None,
    };
    line_look(cue, if sung { 10_000 } else { 0 }, mode, line_synced, minimal)
}

/// Scales by `scale` around `origin` and then moves by `lift` pixels.
fn around(origin: (f64, f64), scale: f64, lift: f64) -> Affine {
    Affine::translate((origin.0, origin.1 + lift))
        * Affine::scale(scale)
        * Affine::translate((-origin.0, -origin.1))
}

impl Painter {
    fn draw(&mut self, style: &VocalStyle, frame: super::Frame, size: (u32, u32), scale: f64) {
        if !self.layout.as_ref().is_some_and(|(old, s, sc, _)| {
            same_layout(old, style) && *s == size && *sc == scale
        }) {
            let fresh = layout(style, size.0, size.1, scale as f32);
            self.layout = Some((style.clone(), size, scale, fresh));
            self.motions.clear();
            self.groups.clear();
        }
        let Some((_, _, _, text)) = &self.layout else {
            return;
        };
        self.fragment.reset();
        let vocal = &style.visual.0;
        let mode = style.mode;
        let spring = mode.renderer == LyricsRenderer::Spring;
        self.motions
            .resize_with(vocal.segments.len(), Motion::default);
        self.groups.resize_with(vocal.groups.len(), Motion::default);
        let live = style.state.active || style.state.settling;
        let samples: Vec<_> = if live {
            self.motions
                .iter_mut()
                .zip(&vocal.segments)
                .map(|(motion, segment)| {
                    motion.sample(vocal.kind(segment), segment.cue, frame, mode)
                })
                .collect()
        } else {
            Vec::new()
        };
        let sung = style.state.past;
        // Letter groups also move as a whole (word springs around their letters).
        let group_moves: Vec<_> = self
            .groups
            .iter_mut()
            .zip(&vocal.groups)
            .map(|(motion, group)| {
                if !group.letters || !spring {
                    (1.0, 0.0)
                } else if live {
                    let visual = motion.sample(Kind::Group, group.cue, frame, mode);
                    (visual.scale, visual.lift)
                } else {
                    idle(Kind::Group, mode, sung)
                }
            })
            .collect();
        // Every vocal of a row (lead or background) has its own state, as each is a
        // separate upstream line.
        let phase = if live {
            Phase::at(frame.position, vocal.cue.start, vocal.cue.end)
        } else if sung {
            Phase::Sung
        } else {
            Phase::NotSung
        };
        let singing = matches!(phase, Phase::Active(_));
        let look = if live {
            line_look(vocal.cue, frame.position, mode, vocal.line_synced, style.minimal)
        } else {
            resting_look(mode, sung, vocal.line_synced, style.minimal)
        };
        let (lit, unlit) = shades(vocal.background, vocal.line_synced, mode.simple);
        let opacity = look.opacity as f32;
        // `--BlurAmount`: 1.25 px per line from the active one; vocals of an active row that
        // are not being sung sit one line away.
        let blur = if style.sharp || singing {
            0.0
        } else {
            let distance = if live {
                style.state.distance.max(1)
            } else {
                style.state.distance
            };
            (distance as f64 * BLUR_MULTIPLIER).min(MAX_BLUR) * scale
        };
        let em = f64::from(style.lyric_size) * scale;
        let height = f64::from(text.height());
        let line_origin = (
            if style.opposite != text.is_rtl() {
                f64::from(size.0)
            } else {
                0.0
            },
            height * 0.5,
        );
        let line_transform = around(line_origin, look.scale, 0.0);
        let bloom = mode.renderer == LyricsRenderer::Bloom;
        let fragment = &mut self.fragment;
        let color = |alpha: f32| Color::new([1.0, 1.0, 1.0, alpha.clamp(0.0, 1.0)]);
        for line in text.lines() {
            let row_edge = bloom.then(|| bloom_row_edge(&line, vocal, frame.position, f64::from(style.font_size) * f64::from(scale as f32) * 0.882));
            let mut extents = vec![(f64::MAX, f64::MIN); vocal.groups.len()];
            for item in line.items() {
                if let PositionedLayoutItem::GlyphRun(glyphs) = item
                    && let Some(segment) = vocal.segments.get(glyphs.style().brush)
                {
                    let extent = &mut extents[segment.group];
                    let offset = f64::from(glyphs.offset());
                    extent.0 = extent.0.min(offset);
                    extent.1 = extent.1.max(offset + f64::from(glyphs.advance()));
                }
            }
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else {
                    continue;
                };
                let index = glyphs.style().brush;
                let Some(segment) = vocal.segments.get(index) else {
                    continue;
                };
                let run = glyphs.run();
                let offset = f64::from(glyphs.offset());
                let advance = f64::from(glyphs.advance()).max(1.0);
                let baseline = f64::from(glyphs.baseline());
                let font_size = f64::from(run.font_size());
                let mut draw = |brush: BrushRef<'_>, transform: Affine, swell: Option<Affine>| {
                    fragment
                        .draw_glyphs(run.font())
                        .font_size(run.font_size())
                        .normalized_coords(run.normalized_coords())
                        .transform(transform)
                        .glyph_transform(swell)
                        .brush(brush)
                        .draw(
                            Fill::NonZero,
                            glyphs.positioned_glyphs().map(|g| Glyph {
                                id: g.id,
                                x: g.x,
                                y: g.y,
                            }),
                        );
                };
                if bloom {
                    paint_bloom(
                        &mut draw,
                        samples.get(index),
                        style,
                        vocal,
                        frame.position,
                        row_edge.unwrap_or((0.0, false)),
                        (font_size, scale, blur),
                    );
                    continue;
                }
                let kind = vocal.kind(segment);
                let group = &vocal.groups[segment.group];
                // Inline-block boxes scale around the middle of their line box.
                let middle = baseline - 0.36 * font_size;
                let (piece_scale, piece_lift) = samples
                    .get(index)
                    .map_or_else(|| idle(kind, mode, sung), |s| (s.scale, s.lift));
                let mut transform = line_transform;
                if kind == Kind::Letter {
                    let (group_scale, group_lift) = group_moves[segment.group];
                    let (left, right) = extents[segment.group];
                    transform = transform
                        * around(((left + right) * 0.5, middle), group_scale, group_lift * em)
                        * around((offset + advance * 0.5, middle), piece_scale, piece_lift * em);
                } else if kind == Kind::Word {
                    let (left, right) = extents[segment.group];
                    let origin = match (group.origin, run.is_rtl()) {
                        (Origin::Left, false) | (Origin::Right, true) => left,
                        (Origin::Right, false) | (Origin::Left, true) => right,
                        (Origin::Center, _) => (left + right) * 0.5,
                    };
                    transform *= around((origin, middle), piece_scale, piece_lift * em);
                }
                if !singing {
                    // Mixed.css: unsung and sung lines are drawn only by their text-shadow.
                    let alpha = opacity * if matches!(phase, Phase::Sung) { lit } else { unlit };
                    if blur > 0.0 {
                        for shift in halo(blur * 0.72) {
                            draw(color(alpha / 8.0).into(), transform * Affine::translate(shift), None);
                        }
                        draw(color(alpha * 0.4).into(), transform, None);
                    } else {
                        draw(color(alpha).into(), transform, None);
                    }
                    continue;
                }
                let sample = &samples[index];
                let edge = gradient_width(kind, mode.simple);
                let fill = if kind == Kind::Line {
                    // A 180° gradient over the whole line.
                    let top = height * sample.sweep;
                    Gradient::new_linear((0.0, top), (0.0, top + height * edge))
                } else if run.is_rtl() {
                    let start = offset + advance * (1.0 - sample.sweep);
                    Gradient::new_linear((start, 0.0), (start - advance * edge, 0.0))
                } else {
                    let start = offset + advance * sample.sweep;
                    Gradient::new_linear((start, 0.0), (start + advance * edge, 0.0))
                };
                if sample.glow > 0.004 {
                    // Spicy's glow is a blurred text-shadow; drawn here as sharp copies around
                    // the word, it covered the whole word at once and hid the fill. It shines
                    // from the sung part only, fading out with the fill's edge.
                    let radius = sample.glow_blur * scale;
                    let alpha = sample.glow as f32 * opacity;
                    for (ring, weight) in [(0.35, 0.09), (0.8, 0.045)] {
                        let shine = fill.clone().with_stops([color(alpha * weight), color(0.0)]);
                        for shift in halo(radius * ring) {
                            draw((&shine).into(), transform * Affine::translate(shift), None);
                        }
                    }
                }
                let gradient = fill.with_stops([color(lit * opacity), color(unlit * opacity)]);
                draw((&gradient).into(), transform, None);
            }
        }
    }
}

/// Juniper's own Bloom renderer.
fn paint_bloom(
    draw: &mut impl FnMut(BrushRef<'_>, Affine, Option<Affine>),
    sample: Option<&super::animation::Visual>,
    style: &VocalStyle,
    vocal: &super::VocalData,
    position: u64,
    (lit_to, rtl): (f64, bool),
    (font_size, scale, blur): (f64, f64, f64),
) {
    let color = |alpha: f64| Color::new([1.0, 1.0, 1.0, alpha as f32]);
    let Some(sample) = sample else {
        // A sung row dims from its lit white over a moment, not in one frame.
        let alpha = if style.state.past {
            let since = position.saturating_sub(vocal.cue.end) as f64 / BLOOM_DIM_MILLIS;
            let t = since.clamp(0.0, 1.0);
            0.35 + 0.65 * (1.0 - t * t * (3.0 - 2.0 * t))
        } else {
            0.45
        };
        if blur > 0.0 {
            for shift in halo(blur * 0.72) {
                draw(color(alpha / 8.0).into(), Affine::translate(shift), None);
            }
            draw(color(alpha * 0.4).into(), Affine::IDENTITY, None);
        } else {
            draw(color(alpha).into(), Affine::IDENTITY, None);
        }
        return;
    };
    let shift = Affine::translate((sample.spread * font_size, sample.lift * font_size));
    let swell = Some(Affine::scale(sample.scale));
    if sample.glow > 0.02 {
        for offset in halo((2.0 + sample.glow * 3.0) * scale) {
            draw(
                color(sample.glow * 0.055).into(),
                shift * Affine::translate(offset),
                swell,
            );
        }
    }
    let edge = font_size * 0.882;
    let gradient = if rtl {
        Gradient::new_linear((lit_to, 0.0), (lit_to - edge, 0.0))
    } else {
        Gradient::new_linear((lit_to, 0.0), (lit_to + edge, 0.0))
    }
        .with_stops([
            color(1.0),
            color(if vocal.background { 0.28 } else { 0.43 }),
        ]);
    draw((&gradient).into(), shift, swell);
}

/// How long a sung Bloom row takes to dim.
const BLOOM_DIM_MILLIS: f64 = 400.0;

/// Where the lit part of one row of a Bloom line ends, in the row's pixels, and whether the
/// row runs right to left (lit from the right). Each glyph run belongs to one segment: a
/// sung segment is lit to its far side, the one being sung up to its share of its own width
/// (the soft edge, `edge` wide, enters just before its first letter and leaves past its last),
/// and the row is lit up to the furthest of them. Measured in pixels of the glyphs where they
/// stand, so the light sits on the word being sung in any font and in rows aligned right.
fn bloom_row_edge(line: &parley::layout::Line<'_, usize>, vocal: &super::VocalData, position: u64, edge: f64) -> (f64, bool) {
    let mut runs = Vec::new();
    for item in line.items() {
        if let PositionedLayoutItem::GlyphRun(glyphs) = item
            && let Some(segment) = vocal.segments.get(glyphs.style().brush)
        {
            let offset = f64::from(glyphs.offset());
            runs.push(BloomRun {
                left: offset,
                right: offset + f64::from(glyphs.advance()),
                start: segment.cue.start,
                end: segment.cue.end,
                rtl: glyphs.run().is_rtl(),
            });
        }
    }
    bloom_edge(&runs, position, edge)
}

#[derive(Clone, Copy, Debug)]
struct BloomRun {
    left: f64,
    right: f64,
    start: u64,
    end: u64,
    rtl: bool,
}

fn bloom_edge(runs: &[BloomRun], position: u64, edge: f64) -> (f64, bool) {
    let rtl = !runs.is_empty() && runs.iter().all(|run| run.rtl);
    let reach = |run: &BloomRun| -> Option<f64> {
        if position < run.start {
            return None;
        }
        let width = run.right - run.left;
        let share = if position >= run.end || run.end <= run.start {
            1.0
        } else {
            (position - run.start) as f64 / (run.end - run.start) as f64
        };
        // How far into the run, from its reading start, the light has come.
        let lit = share * (width + edge) - edge;
        Some(if rtl { run.right - lit } else { run.left + lit })
    };
    let reached = runs.iter().filter_map(reach);
    let lit_to = if rtl { reached.reduce(f64::min) } else { reached.reduce(f64::max) };
    let fallback = || {
        let start = if rtl { runs.iter().map(|run| run.right).reduce(f64::max) } else { runs.iter().map(|run| run.left).reduce(f64::min) };
        let start = start.unwrap_or(0.0);
        if rtl { start + edge } else { start - edge }
    };
    (lit_to.unwrap_or_else(fallback), rtl)
}

fn halo(radius: f64) -> [(f64, f64); 8] {
    std::array::from_fn(|i| {
        let (sin, cos) = (i as f64 * std::f64::consts::TAU / 8.0).sin_cos();
        (radius * cos, radius * sin)
    })
}

#[cfg(test)]
mod tests {
    use super::{BloomRun, bloom_edge};

    fn run(left: f64, right: f64, start: u64, end: u64) -> BloomRun {
        BloomRun { left, right, start, end, rtl: false }
    }

    /// Two words, the second narrow and the first wide, in a row aligned right (its glyphs
    /// start at x = 600): the light follows each word's own pixels and ends where it ends.
    #[test]
    fn the_bloom_light_sits_on_the_word_being_sung() {
        let row = [run(600.0, 700.0, 1000, 2000), run(712.0, 740.0, 2000, 2400)];
        let edge = 30.0;
        let at = |ms| bloom_edge(&row, ms, edge).0;
        assert_eq!(at(500), 570.0, "nothing lit before the row starts");
        assert!(at(1000) <= 600.0 && at(1001) > 570.0, "the first letter lights as its word starts");
        assert!((at(1500) - (600.0 + 0.5 * 130.0 - 30.0)).abs() < 1e-9, "halfway through the first word");
        assert_eq!(at(2000), 700.0, "the first word is lit to its end when the second starts");
        assert!(at(2200) > 700.0 && at(2200) < 740.0, "the second word is lit as it is sung");
        assert_eq!(at(2400), 740.0);
        assert_eq!(at(9000), 740.0);
        let mut last = f64::MIN;
        for ms in (0..3000).step_by(10) {
            assert!(at(ms) >= last, "the light only moves forward");
            last = at(ms);
        }
    }

    #[test]
    fn a_right_to_left_row_lights_from_the_right() {
        let row = [BloomRun { left: 300.0, right: 400.0, start: 0, end: 1000, rtl: true }];
        let (before, rtl) = bloom_edge(&row, 0, 20.0);
        assert!(rtl);
        assert_eq!(before, 420.0);
        assert_eq!(bloom_edge(&row, 1000, 20.0).0, 300.0);
        assert!(bloom_edge(&row, 500, 20.0).0 < 400.0);
    }

    /// A wrapped line: the second row's words have not started while the first is sung.
    #[test]
    fn a_wrapped_bloom_line_lights_its_rows_in_order() {
        let second = [run(0.0, 150.0, 2000, 3000)];
        assert_eq!(bloom_edge(&second, 1500, 30.0).0, -30.0);
        assert!(bloom_edge(&second, 2500, 30.0).0 > 0.0);
    }
}
