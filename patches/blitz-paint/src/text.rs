use anyrender::PaintScene;
use blitz_dom::{BaseDocument, node::TextBrush, util::ToColorColor};
use kurbo::{Affine, Point, Size, Stroke};
use parley::{GlyphRun, Line, PositionedLayoutItem};
use peniko::Fill;
use skrifa::{
    FontRef, MetadataProvider as _,
    instance::{NormalizedCoord, Size as FontSize},
};
use style::values::computed::TextDecorationLine;

/// Draws `lines`. With `limit`, text past that size gives way to an ellipsis: lines that do not
/// fit the height are dropped, and the last visible line is cut when it is too wide or followed by
/// dropped lines.
pub(crate) fn stroke_text<'a>(
    scale: f64,
    scene: &mut impl PaintScene,
    lines: impl Iterator<Item = Line<'a, TextBrush>>,
    doc: &BaseDocument,
    base: Affine,
    pos: Point,
    limit: Option<Size>,
) {
    let transform = base * Affine::translate((pos.x * scale, pos.y * scale));
    let mut lines = lines.enumerate().peekable();
    while let Some((index, line)) = lines.next() {
        let hidden = |line: &Line<'_, TextBrush>| {
            // Half a line may stick out: line boxes are often taller than the box they are in.
            let metrics = line.metrics();
            let middle = f64::from(metrics.min_coord + metrics.max_coord) / 2.0;
            limit.is_some_and(|limit| middle > limit.height)
        };
        if index > 0 && hidden(&line) {
            break;
        }
        let cut = limit.and_then(|limit| {
            let width = f64::from(line.metrics().offset + line.metrics().advance
                - line.metrics().trailing_whitespace);
            let more = lines.peek().is_some_and(|(_, next)| hidden(next));
            (more || width > limit.width + 0.5).then_some(limit.width as f32)
        });
        let mut done = false;
        for item in line.items() {
            if done {
                break;
            }
            if let PositionedLayoutItem::GlyphRun(glyph_run) = item {
                let mut x = glyph_run.offset();
                let y = glyph_run.baseline();
                let ellipsis = cut.and_then(|end| Ellipsis::new(&glyph_run, end));

                let run = glyph_run.run();
                let font = run.font();
                let font_size = run.font_size();
                let metrics = run.metrics();
                let style = glyph_run.style();
                let synthesis = run.synthesis();
                let glyph_xform = synthesis
                    .skew()
                    .map(|angle| Affine::skew(angle.to_radians().tan() as f64, 0.0));

                // Styles
                let styles = doc
                    .get_node(style.brush.id)
                    .unwrap()
                    .primary_styles()
                    .unwrap();
                let itext_styles = styles.get_inherited_text();
                let text_styles = styles.get_text();
                let text_color = itext_styles.color.as_color_color();
                let text_decoration_color = text_styles
                    .text_decoration_color
                    .as_absolute()
                    .map(ToColorColor::as_color_color)
                    .unwrap_or(text_color);
                let text_decoration_brush = anyrender::Paint::from(text_decoration_color);
                let text_decoration_line = text_styles.text_decoration_line;
                let has_underline = text_decoration_line.contains(TextDecorationLine::UNDERLINE);
                let has_strikethrough =
                    text_decoration_line.contains(TextDecorationLine::LINE_THROUGH);

                let mut glyphs: Vec<_> = glyph_run
                    .glyphs()
                    .map(|glyph| {
                        let gx = x + glyph.x;
                        let gy = y - glyph.y;
                        x += glyph.advance;

                        anyrender::Glyph {
                            id: glyph.id as _,
                            x: gx,
                            y: gy,
                        }
                    })
                    .collect();
                let mut end = x;
                if let Some(ellipsis) = ellipsis
                    && (x > ellipsis.start || is_last(&line, &glyph_run))
                {
                    // Keep whole glyphs, and no space before the ellipsis.
                    let mut kept = glyph_run.offset();
                    let mut count = 0;
                    for glyph in glyph_run.glyphs() {
                        if kept + glyph.advance > ellipsis.start {
                            break;
                        }
                        kept += glyph.advance;
                        count += 1;
                    }
                    glyphs.truncate(count);
                    glyphs.push(anyrender::Glyph { id: ellipsis.glyph, x: kept, y });
                    end = kept + ellipsis.advance;
                    done = true;
                }

                scene.draw_glyphs(
                    font,
                    font_size,
                    true, // hint
                    run.normalized_coords(),
                    Fill::NonZero,
                    &anyrender::Paint::from(text_color),
                    1.0, // alpha
                    transform,
                    glyph_xform,
                    glyphs.into_iter(),
                );

                let mut draw_decoration_line =
                    |offset: f32, size: f32, brush: &anyrender::Paint| {
                        let x = glyph_run.offset() as f64;
                        let w = (end - glyph_run.offset()) as f64;
                        let y = (glyph_run.baseline() - offset + size / 2.0) as f64;
                        let line = kurbo::Line::new((x, y), (x + w, y));
                        scene.stroke(&Stroke::new(size as f64), transform, brush, None, &line)
                    };

                if has_underline {
                    let offset = metrics.underline_offset;
                    let size = metrics.underline_size;

                    // TODO: intercept line when crossing an descending character like "gqy"
                    draw_decoration_line(offset, size, &text_decoration_brush);
                }
                if has_strikethrough {
                    let offset = metrics.strikethrough_offset;
                    let size = metrics.strikethrough_size;

                    draw_decoration_line(offset, size, &text_decoration_brush);
                }
            }
        }
    }
}

/// "…" in the font of one run.
struct Ellipsis {
    glyph: u32,
    advance: f32,
    /// Text must end here to leave room for the ellipsis.
    start: f32,
}

impl Ellipsis {
    fn new(glyph_run: &GlyphRun<'_, TextBrush>, limit: f32) -> Option<Self> {
        let run = glyph_run.run();
        let font = run.font();
        let font_ref = FontRef::from_index(font.data.data(), font.index).ok()?;
        let glyph = font_ref.charmap().map('…')?;
        let coords: Vec<_> = run
            .normalized_coords()
            .iter()
            .map(|coord| NormalizedCoord::from_bits(*coord))
            .collect();
        let advance = font_ref
            .glyph_metrics(FontSize::new(run.font_size()), coords.as_slice())
            .advance_width(glyph)?;
        Some(Self {
            glyph: glyph.to_u32(),
            advance,
            start: limit - advance,
        })
    }
}

fn is_last(line: &Line<'_, TextBrush>, glyph_run: &GlyphRun<'_, TextBrush>) -> bool {
    let end = glyph_run.offset() + glyph_run.advance();
    let metrics = line.metrics();
    end >= metrics.offset + metrics.advance - metrics.trailing_whitespace - 0.5
}
