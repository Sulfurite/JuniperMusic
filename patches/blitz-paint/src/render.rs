mod background;
mod box_shadow;
mod form_controls;

use std::any::Any;

use super::kurbo_css::{CssBox, Edge};
use crate::color::{Color, ToColorColor};
use crate::debug_overlay::render_debug_overlay;
use crate::kurbo_css::NonUniformRoundedRectRadii;
use crate::layers::{maybe_pop_layer, maybe_push_layer, maybe_with_layer};
use crate::sizing::compute_object_fit;
use anyrender::{CustomPaint, Paint, PaintScene};
use backdrop_filter::BackdropFilter;
use blitz_dom::node::{
    ListItemLayout, ListItemLayoutPosition, Marker, NodeData, RasterImageData, TextInputData,
    TextNodeData,
};
use blitz_dom::{BaseDocument, ElementData, Node, local_name};
use blitz_traits::devtools::DevtoolSettings;

use euclid::Transform3D;
use style::values::computed::BorderCornerRadius;
use style::values::specified::text::TextOverflowSide;
use style::{
    dom::TElement,
    properties::{
        ComputedValues, generated::longhands::visibility::computed_value::T as StyloVisibility,
        style_structs::Font,
    },
    values::{
        computed::{CSSPixelLength, Overflow},
        specified::{BorderStyle, OutlineStyle, image::ImageRendering},
    },
};

use kurbo::{self, Affine, Insets, Point, Rect, Stroke, Vec2};
use peniko::{self, Fill, ImageData, ImageSampler};
use style::values::generics::color::GenericColor;
use taffy::Layout;

const SELECTION: Color = Color::from_rgba8(10, 132, 255, 110);

/// A short-lived struct which holds a bunch of parameters for rendering a scene so
/// that we don't have to pass them down as parameters
pub struct BlitzDomPainter<'dom> {
    /// Input parameters (read only) for generating the Scene
    pub(crate) dom: &'dom BaseDocument,
    pub(crate) scale: f64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) devtools: DevtoolSettings,
}

impl BlitzDomPainter<'_> {
    fn node_position(&self, node: usize, location: Point) -> (Layout, Point) {
        let layout = self.layout(node);
        let pos = location + Vec2::new(layout.location.x as f64, layout.location.y as f64);
        (layout, pos)
    }

    fn layout(&self, child: usize) -> Layout {
        self.dom.as_ref().tree()[child].unrounded_layout
        // self.dom.tree()[child].final_layout
    }

    /// Draw the current tree to current render surface
    /// Eventually we'll want the surface itself to be passed into the render function, along with things like the viewport
    ///
    /// This assumes styles are resolved and layout is complete.
    /// Make sure you do those before trying to render
    pub fn paint_scene(&self, scene: &mut impl PaintScene) {
        // Simply render the document (the root element (note that this is not the same as the root node)))
        scene.reset();
        release_image_blobs();
        let viewport_scroll = self.dom.as_ref().viewport_scroll();

        let root_element = self.dom.as_ref().root_element();
        let root_id = root_element.id;
        let bg_width = (self.width as f32).max(root_element.final_layout.size.width);
        let bg_height = (self.height as f32).max(root_element.final_layout.size.height);

        let background_color = {
            let html_color = root_element
                .primary_styles()
                .map(|s| s.clone_background_color())
                .unwrap_or(GenericColor::TRANSPARENT_BLACK);
            if html_color == GenericColor::TRANSPARENT_BLACK {
                root_element
                    .children
                    .iter()
                    .find_map(|id| {
                        self.dom
                            .as_ref()
                            .get_node(*id)
                            .filter(|node| node.data.is_element_with_tag_name(&local_name!("body")))
                    })
                    .and_then(|body| body.primary_styles())
                    .map(|style| {
                        let current_color = style.clone_color();
                        style
                            .clone_background_color()
                            .resolve_to_absolute(&current_color)
                    })
            } else {
                let current_color = root_element.primary_styles().unwrap().clone_color();
                Some(html_color.resolve_to_absolute(&current_color))
            }
        };

        if let Some(bg_color) = background_color {
            let bg_color = bg_color.as_srgb_color();
            let rect = Rect::from_origin_size((0.0, 0.0), (bg_width as f64, bg_height as f64));
            scene.fill(Fill::NonZero, Affine::IDENTITY, bg_color, None, &rect);
        }

        self.render_element(
            scene,
            root_id,
            Point {
                x: -viewport_scroll.x,
                y: -viewport_scroll.y,
            },
            Affine::IDENTITY,
        );

        // Render debug overlay
        if self.devtools.highlight_hover {
            if let Some(node_id) = self.dom.as_ref().get_hover_node_id() {
                render_debug_overlay(scene, self.dom, node_id, self.scale);
            }
        }
    }

    /// Renders a node, but is guaranteed that the node is an element
    /// This is because the font_size is calculated from layout resolution and all text is rendered directly here, instead
    /// of a separate text stroking phase.
    ///
    /// In Blitz, text styling gets its attributes from its container element/resolved styles
    /// In other libraries, text gets its attributes from a `text` element - this is not how HTML works.
    ///
    /// Approaching rendering this way guarantees we have all the styles we need when rendering text with not having
    /// to traverse back to the parent for its styles, or needing to pass down styles
    ///
    /// `parent` holds the CSS transforms of the ancestors, in physical pixels.
    fn render_element(
        &self,
        scene: &mut impl PaintScene,
        node_id: usize,
        location: Point,
        parent: Affine,
    ) {
        let node = &self.dom.as_ref().tree()[node_id];

        // Early return if the element is hidden
        if matches!(node.style.display, taffy::Display::None) {
            return;
        }

        // Only draw elements with a style
        if node.primary_styles().is_none() {
            return;
        }

        // Hide inputs with type=hidden
        // Implemented here rather than using the style engine for performance reasons
        if node.local_name() == "input" && node.attr(local_name!("type")) == Some("hidden") {
            return;
        }

        // Hide elements with a visibility style other than visible
        if node
            .primary_styles()
            .unwrap()
            .get_inherited_box()
            .visibility
            != StyloVisibility::Visible
        {
            return;
        }

        let opacity = node.primary_styles().unwrap().get_effects().opacity;
        if opacity == 0.0 {
            return;
        }
        let has_opacity = opacity < 1.0;

        // TODO: account for overflow_x vs overflow_y
        let styles = &node.primary_styles().unwrap();
        let overflow_x = styles.get_box().overflow_x;
        let overflow_y = styles.get_box().overflow_y;
        let is_image = node
            .element_data()
            .and_then(|e| e.raster_image_data())
            .is_some();
        let should_clip = is_image
            || !matches!(overflow_x, Overflow::Visible)
            || !matches!(overflow_y, Overflow::Visible);

        // Apply padding/border offset to inline root
        let (layout, box_position) = self.node_position(node_id, location);
        let taffy::Layout {
            size,
            border,
            padding,
            content_size,
            ..
        } = node.final_layout;
        let scaled_pb = (padding + border).map(f64::from);
        let content_position = kurbo::Point {
            x: box_position.x + scaled_pb.left,
            y: box_position.y + scaled_pb.top,
        };
        let content_box_size = kurbo::Size {
            width: (size.width as f64 - scaled_pb.left - scaled_pb.right) * self.scale,
            height: (size.height as f64 - scaled_pb.top - scaled_pb.bottom) * self.scale,
        };

        // Don't render things that are out of view
        let scaled_y = box_position.y * self.scale;
        let scaled_content_height = content_size.height.max(size.height) as f64 * self.scale;
        if scaled_y > self.height as f64 || scaled_y + scaled_content_height < 0.0 {
            return;
        }
        // Nor what a horizontal shelf has scrolled past the window's sides. Only without
        // transforms on the way, which could carry the box back into view.
        let scaled_x = box_position.x * self.scale;
        let scaled_content_width = content_size.width.max(size.width) as f64 * self.scale;
        if parent == Affine::IDENTITY
            && styles.get_box().transform.0.is_empty()
            && (scaled_x > self.width as f64 || scaled_x + scaled_content_width < 0.0)
        {
            return;
        }

        // Optimise zero-area (/very small area) clips by not rendering at all
        let clip_area = content_box_size.width * content_box_size.height;
        if should_clip && clip_area < 0.01 {
            return;
        }

        let mut cx = self.element_cx(node, layout, box_position, parent);

        // Opacity covers the box itself, and does not clip overflowing content.
        let window = Rect::new(0.0, 0.0, self.width as f64, self.height as f64);
        let opacity_layer =
            maybe_push_layer(scene, has_opacity, opacity, Affine::IDENTITY, &window);

        // Painted first: the shadow lies outside the box, so it is not part of the backdrop.
        cx.draw_backdrop(scene);
        cx.draw_outline(scene);
        cx.draw_outset_box_shadow(scene);
        cx.draw_background(scene);
        cx.draw_border(scene);

        let clip = &cx.frame.padding_box_path();

        // Juniper: fade the scrolling content itself, including native lyric canvases.
        // Isolate it from the artwork below so DestIn never erases the background.
        let edge_fade = should_clip
            && node.attr(blitz_dom::LocalName::from("data-fade-edges")) == Some("true");
        let fixed_transform = cx.transform;
        if edge_fade {
            scene.push_layer(peniko::Mix::Normal, 1.0, fixed_transform, clip);
        }
        maybe_with_layer(scene, should_clip, 1.0, cx.transform, clip, |scene| {
            cx.draw_inset_box_shadow(scene);
            cx.stroke_devtools(scene);

            // Now that background has been drawn, offset pos and cx in order to draw our contents scrolled
            let content_position = Point {
                x: content_position.x - node.scroll_offset.x,
                y: content_position.y - node.scroll_offset.y,
            };
            cx.pos = Point {
                x: cx.pos.x - node.scroll_offset.x,
                y: cx.pos.y - node.scroll_offset.y,
            };
            cx.transform = cx.transform.pre_translate(Vec2 {
                x: -node.scroll_offset.x * self.scale,
                y: -node.scroll_offset.y * self.scale,
            });
            cx.draw_image(scene);
            #[cfg(feature = "svg")]
            cx.draw_svg(scene);
            cx.draw_canvas(scene);
            cx.draw_input(scene);

            cx.draw_text_input_text(scene, content_position);
            cx.draw_inline_layout(scene, content_position);
            cx.draw_marker(scene, content_position);
            cx.draw_children(scene);
        });
        if edge_fade {
            let height = f64::from(size.height) * self.scale;
            let bounds = Rect::new(0.0, 0.0, f64::from(size.width) * self.scale, height);
            let edge = (72.0 * self.scale / height).min(0.22) as f32;
            let solid = Color::from_rgba8(0, 0, 0, 255);
            let mask = peniko::Gradient::new_linear((0.0, 0.0), (0.0, height)).with_stops([
                (edge * 0.15, Color::TRANSPARENT), (edge, solid), (1.0 - edge, solid),
                (1.0 - edge * 0.15, Color::TRANSPARENT),
            ]);
            scene.push_layer(peniko::Compose::DestIn, 1.0, fixed_transform, &bounds);
            scene.fill(Fill::NonZero, fixed_transform, &mask, None, &bounds);
            scene.pop_layer();
            scene.pop_layer();
        }
        cx.draw_scrollbar(scene);
        maybe_pop_layer(scene, opacity_layer);
    }

    fn render_node(
        &self,
        scene: &mut impl PaintScene,
        node_id: usize,
        location: Point,
        parent: Affine,
    ) {
        let node = &self.dom.as_ref().tree()[node_id];

        match &node.data {
            NodeData::Element(_) | NodeData::AnonymousBlock(_) => {
                self.render_element(scene, node_id, location, parent)
            }
            NodeData::Text(TextNodeData { .. }) => {
                // Text nodes should never be rendered directly
                // (they should always be rendered as part of an inline layout)
                // unreachable!()
            }
            NodeData::Document => {}
            // NodeData::Doctype => {}
            NodeData::Comment => {} // NodeData::ProcessingInstruction { .. } => {}
        }
    }

    fn element_cx<'w>(
        &'w self,
        node: &'w Node,
        layout: Layout,
        box_position: Point,
        parent: Affine,
    ) -> ElementCx<'w> {
        let style = node
            .stylo_element_data
            .borrow()
            .as_ref()
            .map(|element_data| element_data.styles.primary().clone())
            .unwrap_or(
                ComputedValues::initial_values_with_font_override(Font::initial_values()).to_arc(),
            );

        let scale = self.scale;

        // todo: maybe cache this so we don't need to constantly be figuring it out
        // It is quite a bit of math to calculate during render/traverse
        // Also! we can cache the bezpaths themselves, saving us a bunch of work
        let frame = create_css_rect(&style, &layout, scale);

        // the bezpaths for every element are (potentially) cached (not yet, tbd)
        // By performing the transform, we prevent the cache from becoming invalid when the page shifts around
        let origin = Affine::translate(box_position.to_vec2() * scale);
        let mut own = Affine::IDENTITY;

        // Apply CSS transform property (where transforms are 2d)
        //
        // TODO: Handle hit testing correctly for transformed nodes
        let reference = euclid::Rect::new(
            euclid::Point2D::origin(),
            euclid::Size2D::new(
                CSSPixelLength::new(layout.size.width),
                CSSPixelLength::new(layout.size.height),
            ),
        );
        let (t, has_3d) = &style
            .get_box()
            .transform
            .to_transform_3d_matrix(Some(&reference))
            .unwrap_or((Transform3D::default(), false));
        if !has_3d && !style.get_box().transform.0.is_empty() {
            // See: https://drafts.csswg.org/css-transforms-2/#two-dimensional-subset
            // And https://docs.rs/kurbo/latest/kurbo/struct.Affine.html#method.new
            let kurbo_transform =
                Affine::new([
                    t.m11 as f64,
                    t.m12 as f64,
                    t.m21 as f64,
                    t.m22 as f64,
                    t.m41 as f64 * scale,
                    t.m42 as f64 * scale,
                ]);

            // Apply the transform origin by:
            //   - Translating by the origin offset
            //   - Applying our transform
            //   - Translating by the inverse of the origin offset
            let transform_origin = &style.get_box().transform_origin;
            let origin_translation = Affine::translate(Vec2 {
                x: transform_origin
                    .horizontal
                    .resolve(CSSPixelLength::new(layout.size.width))
                    .px() as f64
                    * scale,
                y: transform_origin
                    .vertical
                    .resolve(CSSPixelLength::new(layout.size.height))
                    .px() as f64
                    * scale,
            });
            own = origin_translation * kurbo_transform * origin_translation.inverse();
        }
        let base = parent * origin * own * origin.inverse();
        let transform = base * origin;

        let element = node.element_data().unwrap();

        ElementCx {
            context: self,
            frame,
            scale,
            style,
            pos: box_position,
            node,
            element,
            base,
            transform,
            #[cfg(feature = "svg")]
            svg: element.svg_data(),
            text_input: element.text_input_data(),
            list_item: element.list_item_data.as_deref(),
            devtools: &self.devtools,
        }
    }
}

fn to_image_quality(image_rendering: ImageRendering) -> peniko::ImageQuality {
    match image_rendering {
        ImageRendering::Auto => peniko::ImageQuality::Medium,
        ImageRendering::CrispEdges => peniko::ImageQuality::Low,
        ImageRendering::Pixelated => peniko::ImageQuality::Low,
    }
}

// One blob per decoded picture, so the picture keeps its id from frame to frame: a renderer
// keys its GPU copy by that id, and a new id each frame (a new `Blob` per paint) made Vello
// upload every picture again on every frame, and never reuse a texture it had made.
thread_local! {
    static BLOBS: std::cell::RefCell<std::collections::HashMap<usize, (std::sync::Arc<Vec<u8>>, peniko::Blob<u8>)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// The blob of a decoded picture, the same for every paint of it.
fn image_blob(data: &std::sync::Arc<Vec<u8>>) -> peniko::Blob<u8> {
    BLOBS.with_borrow_mut(|blobs| {
        let key = std::sync::Arc::as_ptr(data) as usize;
        match blobs.get(&key) {
            Some((kept, blob)) if std::sync::Arc::ptr_eq(kept, data) => blob.clone(),
            _ => {
                let blob = peniko::Blob::new(data.clone() as std::sync::Arc<dyn AsRef<[u8]> + Send + Sync>);
                blobs.insert(key, (data.clone(), blob.clone()));
                blob
            }
        }
    })
}

/// Drops the blobs of pictures no node holds any more: the cache's own entry keeps two
/// references (its copy and the blob's), and a renderer's copy of the blob a third.
pub(crate) fn release_image_blobs() {
    BLOBS.with_borrow_mut(|blobs| blobs.retain(|_, (data, _)| std::sync::Arc::strong_count(data) > 2));
}

pub(crate) fn image_blob_count() -> usize {
    BLOBS.with_borrow(|blobs| blobs.len())
}

fn to_peniko_image(image: &RasterImageData, quality: peniko::ImageQuality) -> peniko::ImageBrush {
    peniko::ImageBrush {
        image: ImageData {
            data: image_blob(&image.data),
            format: peniko::ImageFormat::Rgba8,
            width: image.width,
            height: image.height,
            alpha_type: peniko::ImageAlphaType::Alpha,
        },
        sampler: ImageSampler {
            x_extend: peniko::Extend::Repeat,
            y_extend: peniko::Extend::Repeat,
            quality,
            alpha: 1.0,
        },
    }
}

/// A context of loaded and hot data to draw the element from
struct ElementCx<'a> {
    context: &'a BlitzDomPainter<'a>,
    frame: CssBox,
    style: style::servo_arc::Arc<ComputedValues>,
    pos: Point,
    scale: f64,
    node: &'a Node,
    element: &'a ElementData,
    /// The CSS transforms of this element and its ancestors, in window pixels.
    base: Affine,
    /// `base`, with this element's border box at the origin.
    transform: Affine,
    #[cfg(feature = "svg")]
    svg: Option<&'a usvg::Tree>,
    text_input: Option<&'a TextInputData>,
    list_item: Option<&'a ListItemLayout>,
    devtools: &'a DevtoolSettings,
}

/// Converts parley BoundingBox into peniko Rect
fn convert_rect(rect: &parley::BoundingBox) -> kurbo::Rect {
    peniko::kurbo::Rect::new(rect.x0, rect.y0, rect.x1, rect.y1)
}

impl ElementCx<'_> {
    fn draw_inline_layout(&self, scene: &mut impl PaintScene, pos: Point) {
        if self.node.flags.is_inline_root() {
            let text_layout = self.element
                .inline_layout_data
                .as_ref()
                .unwrap_or_else(|| {
                    panic!("Tried to render node marked as inline root that does not have an inline layout: {:?}", self.node);
                });

            // Render text
            let limit = self.ellipsis_limit();
            crate::text::stroke_text(
                self.scale,
                scene,
                text_layout.layout.lines(),
                self.context.dom,
                self.base,
                pos,
                limit,
            );
        }
    }

    /// The content box that `text-overflow: ellipsis` keeps the text in, in physical pixels.
    fn ellipsis_limit(&self) -> Option<kurbo::Size> {
        let style = self.style.get_box();
        let clipped = !matches!(style.overflow_x, Overflow::Visible);
        let sides = &self.style.get_text().text_overflow;
        (clipped && sides.second == TextOverflowSide::Ellipsis)
            .then(|| self.frame.content_box.size())
    }

    fn draw_text_input_text(&self, scene: &mut impl PaintScene, pos: Point) {
        // Render the text in text inputs
        if let Some(input_data) = self.text_input {
            let layout = &self.node.final_layout;
            let content_height = layout.size.height
                - layout.padding.top - layout.padding.bottom - layout.border.top - layout.border.bottom;
            let pos = Point {
                x: pos.x,
                y: pos.y + f64::from(input_data.line_offset(content_height, self.scale as f32)),
            };
            let transform =
                self.base * Affine::translate((pos.x * self.scale, pos.y * self.scale));
            let text = self.style.clone_color().as_srgb_color();

            if self.node.is_focussed() {
                // Render selection/caret
                for (rect, _line_idx) in input_data.editor.selection_geometry().iter() {
                    scene.fill(
                        Fill::NonZero,
                        transform,
                        SELECTION,
                        None,
                        &convert_rect(rect),
                    );
                }
                if let Some(cursor) = input_data.editor.cursor_geometry(1.5) {
                    scene.fill(
                        Fill::NonZero,
                        transform,
                        text,
                        None,
                        &convert_rect(&cursor),
                    );
                };
            }

            // Render text
            crate::text::stroke_text(
                self.scale,
                scene,
                input_data.editor.try_layout().unwrap().lines(),
                self.context.dom,
                self.base,
                pos,
                None,
            );
        }
    }

    fn draw_marker(&self, scene: &mut impl PaintScene, pos: Point) {
        if let Some(ListItemLayout {
            marker,
            position: ListItemLayoutPosition::Outside(layout),
        }) = self.list_item
        {
            // Right align and pad the bullet when rendering outside
            let x_padding = match marker {
                Marker::Char(_) => 8.0,
                Marker::String(_) => 0.0,
            };
            let x_offset = -(layout.full_width() / layout.scale() + x_padding);

            // Align the marker with the baseline of the first line of text in the list item
            let y_offset = if let Some(first_text_line) = &self
                .element
                .inline_layout_data
                .as_ref()
                .and_then(|text_layout| text_layout.layout.lines().next())
            {
                (first_text_line.metrics().baseline
                    - layout.lines().next().unwrap().metrics().baseline)
                    / layout.scale()
            } else {
                0.0
            };

            let pos = Point {
                x: pos.x + x_offset as f64,
                y: pos.y + y_offset as f64,
            };

            crate::text::stroke_text(
                self.scale,
                scene,
                layout.lines(),
                self.context.dom,
                self.base,
                pos,
                None,
            );
        }
    }

    fn draw_children(&self, scene: &mut impl PaintScene) {
        if let Some(children) = &*self.node.paint_children.borrow() {
            for child_id in children {
                self.render_node(scene, *child_id, self.pos, self.base);
            }
        }
    }

    #[cfg(feature = "svg")]
    fn draw_svg(&self, scene: &mut impl PaintScene) {
        use style::properties::generated::longhands::object_fit::computed_value::T as ObjectFit;

        let Some(svg) = self.svg else {
            return;
        };

        let width = self.frame.content_box.width() as u32;
        let height = self.frame.content_box.height() as u32;
        let svg_size = svg.size();

        let x = self.frame.content_box.origin().x;
        let y = self.frame.content_box.origin().y;

        // let object_fit = self.style.clone_object_fit();
        let object_position = self.style.clone_object_position();

        // Apply object-fit algorithm
        let container_size = taffy::Size {
            width: width as f32,
            height: height as f32,
        };
        let object_size = taffy::Size {
            width: svg_size.width(),
            height: svg_size.height(),
        };
        let paint_size = compute_object_fit(container_size, Some(object_size), ObjectFit::Contain);

        // Compute object-position
        let x_offset = object_position.horizontal.resolve(
            CSSPixelLength::new(container_size.width - paint_size.width) / self.scale as f32,
        ) * self.scale as f32;
        let y_offset = object_position.vertical.resolve(
            CSSPixelLength::new(container_size.height - paint_size.height) / self.scale as f32,
        ) * self.scale as f32;
        let x = x + x_offset.px() as f64;
        let y = y + y_offset.px() as f64;

        let x_scale = paint_size.width as f64 / object_size.width as f64;
        let y_scale = paint_size.height as f64 / object_size.height as f64;

        let transform = self
            .transform
            .pre_translate(Vec2 { x, y })
            .pre_scale_non_uniform(x_scale, y_scale);

        anyrender_svg::render_svg_tree(scene, svg, transform);
    }

    fn draw_image(&self, scene: &mut impl PaintScene) {
        if let Some(image) = self.element.raster_image_data() {
            let width = self.frame.content_box.width() as u32;
            let height = self.frame.content_box.height() as u32;
            let x = self.frame.content_box.origin().x;
            let y = self.frame.content_box.origin().y;

            let object_fit = self.style.clone_object_fit();
            let object_position = self.style.clone_object_position();
            let image_rendering = self.style.clone_image_rendering();
            let quality = to_image_quality(image_rendering);

            // Apply object-fit algorithm
            let container_size = taffy::Size {
                width: width as f32,
                height: height as f32,
            };
            let object_size = taffy::Size {
                width: image.width as f32,
                height: image.height as f32,
            };
            let paint_size = compute_object_fit(container_size, Some(object_size), object_fit);

            // Compute object-position
            let x_offset = object_position.horizontal.resolve(
                CSSPixelLength::new(container_size.width - paint_size.width) / self.scale as f32,
            ) * self.scale as f32;
            let y_offset = object_position.vertical.resolve(
                CSSPixelLength::new(container_size.height - paint_size.height) / self.scale as f32,
            ) * self.scale as f32;
            let x = x + x_offset.px() as f64;
            let y = y + y_offset.px() as f64;

            let x_scale = paint_size.width as f64 / object_size.width as f64;
            let y_scale = paint_size.height as f64 / object_size.height as f64;
            let transform = self
                .transform
                .pre_translate(Vec2 { x, y })
                .pre_scale_non_uniform(x_scale, y_scale);

            // Padded, not repeated: a picture is drawn once, and a repeating sampler fills
            // the pixel row (or column) its edge cuts through from the opposite edge. Vello's
            // GPU shader samples at the pixel's corner, so between pixels (a touchpad scroll,
            // 125 % or 150 % scaling) that row came out nearly opaque: a strip of a cover's
            // bottom along its top.
            let mut brush = to_peniko_image(image, quality);
            brush.sampler.x_extend = peniko::Extend::Pad;
            brush.sampler.y_extend = peniko::Extend::Pad;
            scene.draw_image(brush.as_ref(), transform);
        }
    }

    fn draw_canvas(&self, scene: &mut impl PaintScene) {
        if let Some(custom_paint_source) = self.element.canvas_data() {
            let width = self.frame.content_box.width() as u32;
            let height = self.frame.content_box.height() as u32;
            let x = self.frame.content_box.origin().x;
            let y = self.frame.content_box.origin().y;

            let transform = self.transform.pre_translate(Vec2 { x, y });

            scene.fill(
                Fill::NonZero,
                transform,
                // TODO: replace `Arc<dyn Any>` with `CustomPaint` in API?
                Paint::Custom(&CustomPaint {
                    source_id: custom_paint_source.custom_paint_source_id,
                    width,
                    height,
                    scale: self.scale,
                } as &(dyn Any + Send + Sync)),
                None,
                &Rect::from_origin_size((0.0, 0.0), (width as f64, height as f64)),
            );
        }
    }

    /// `backdrop-filter`: the renderer replaces this fill by the filtered backdrop.
    fn draw_backdrop(&self, scene: &mut impl PaintScene) {
        use style::values::generics::effects::Filter;

        let filters = &self.style.get_effects().backdrop_filter.0;
        if filters.is_empty() {
            return;
        }
        let radii = &self.frame.border_radii;
        let mut backdrop = BackdropFilter {
            radii: [radii.top_left, radii.top_right, radii.bottom_right, radii.bottom_left]
                .map(|radius| radius.x as f32),
            ..BackdropFilter::default()
        };
        for filter in filters.iter() {
            match filter {
                Filter::Blur(length) => backdrop.blur += length.px() * self.scale as f32,
                Filter::Saturate(amount) => backdrop.saturate *= amount.0,
                Filter::Brightness(amount) => backdrop.brightness *= amount.0,
                Filter::Contrast(amount) => backdrop.contrast *= amount.0,
                _ => {}
            }
        }
        scene.fill(
            Fill::NonZero,
            self.transform,
            Paint::Custom(&backdrop as &(dyn Any + Send + Sync)),
            None,
            &self.frame.border_box,
        );
    }

    /// A thin overlay thumb for vertically scrolling boxes. It takes no layout space.
    fn draw_scrollbar(&self, scene: &mut impl PaintScene) {
        if !matches!(self.style.get_box().overflow_y, Overflow::Auto | Overflow::Scroll) {
            return;
        }
        // Stylo leaves `scrollbar-width` to Gecko; `--scrollbar: none` hides the thumb (the
        // box still scrolls with the wheel and the keyboard), `--scrollbar: hover` shows it only
        // while the pointer is over the box, like an overlay scrollbar.
        let hovered = self.node.scrollbar_active();
        match self.scrollbar_mode().as_deref() {
            Some("none") => return,
            Some("hover") if !hovered => return,
            _ => {}
        }
        let Some(thumb) = self.node.scrollbar_thumb() else {
            return;
        };
        let mut color = self.style.clone_color().as_srgb_color();
        color.components[3] *= if hovered { 0.42 } else { 0.2 };
        let rect = Rect::new(
            f64::from(thumb.x),
            f64::from(thumb.y),
            f64::from(thumb.x + thumb.width),
            f64::from(thumb.y + thumb.height),
        )
        .scale_from_origin(self.scale);
        // `self.transform` has moved with the scrolled content by now.
        let transform = self.base * Affine::translate((self.pos.to_vec2() + self.node_scroll()) * self.scale);
        let radius = rect.width() / 2.0;
        scene.fill(Fill::NonZero, transform, color, None, &rect.to_rounded_rect(radius));
    }

    fn scrollbar_mode(&self) -> Option<String> {
        let name = style::Atom::from("scrollbar");
        let properties = self.style.custom_properties();
        let value = properties.inherited.get(&name).or_else(|| properties.non_inherited.get(&name))?;
        Some(value.as_universal()?.css.trim().to_owned())
    }

    fn node_scroll(&self) -> Vec2 {
        Vec2::new(self.node.scroll_offset.x, self.node.scroll_offset.y)
    }

    fn stroke_devtools(&self, scene: &mut impl PaintScene) {
        if self.devtools.show_layout {
            let shape = &self.frame.border_box;
            let stroke = Stroke::new(self.scale);

            let stroke_color = match self.node.style.display {
                taffy::Display::Block => Color::new([1.0, 0.0, 0.0, 1.0]),
                taffy::Display::Flex => Color::new([0.0, 1.0, 0.0, 1.0]),
                taffy::Display::Grid => Color::new([0.0, 0.0, 1.0, 1.0]),
                taffy::Display::None => Color::new([0.0, 0.0, 1.0, 1.0]),
            };

            scene.stroke(&stroke, self.transform, stroke_color, None, &shape);
        }
    }

    /// Stroke a border
    ///
    /// The border-style property specifies what kind of border to display.
    ///
    /// The following values are allowed:
    /// ❌ dotted - Defines a dotted border
    /// ❌ dashed - Defines a dashed border
    /// ✅ solid - Defines a solid border
    /// ❌ double - Defines a double border
    /// ❌ groove - Defines a 3D grooved border.
    /// ❌ ridge - Defines a 3D ridged border.
    /// ❌ inset - Defines a 3D inset border.
    /// ❌ outset - Defines a 3D outset border.
    /// ✅ none - Defines no border
    /// ✅ hidden - Defines a hidden border
    ///
    /// The border-style property can have from one to four values (for the top border, right border, bottom border, and the left border).
    fn draw_border(&self, sb: &mut impl PaintScene) {
        for edge in [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left] {
            self.draw_border_edge(sb, edge);
        }
    }

    /// The border-style property specifies what kind of border to display.
    ///
    /// [Border](https://www.w3schools.com/css/css_border.asp)
    ///
    /// The following values are allowed:
    /// - ❌ dotted: Defines a dotted border
    /// - ❌ dashed: Defines a dashed border
    /// - ✅ solid: Defines a solid border
    /// - ❌ double: Defines a double border
    /// - ❌ groove: Defines a 3D grooved border*
    /// - ❌ ridge: Defines a 3D ridged border*
    /// - ❌ inset: Defines a 3D inset border*
    /// - ❌ outset: Defines a 3D outset border*
    /// - ✅ none: Defines no border
    /// - ✅ hidden: Defines a hidden border
    ///
    /// [*] The effect depends on the border-color value
    fn draw_border_edge(&self, sb: &mut impl PaintScene, edge: Edge) {
        let style = &*self.style;
        let border = style.get_border();
        let path = self.frame.border_edge_shape(edge);

        let current_color = style.clone_color();
        let color = match edge {
            Edge::Top => border
                .border_top_color
                .resolve_to_absolute(&current_color)
                .as_srgb_color(),
            Edge::Right => border
                .border_right_color
                .resolve_to_absolute(&current_color)
                .as_srgb_color(),
            Edge::Bottom => border
                .border_bottom_color
                .resolve_to_absolute(&current_color)
                .as_srgb_color(),
            Edge::Left => border
                .border_left_color
                .resolve_to_absolute(&current_color)
                .as_srgb_color(),
        };

        let alpha = color.components[3];
        if alpha != 0.0 {
            sb.fill(Fill::NonZero, self.transform, color, None, &path);
        }
    }

    /// ❌ dotted - Defines a dotted border
    /// ❌ dashed - Defines a dashed border
    /// ✅ solid - Defines a solid border
    /// ❌ double - Defines a double border
    /// ❌ groove - Defines a 3D grooved border. The effect depends on the border-color value
    /// ❌ ridge - Defines a 3D ridged border. The effect depends on the border-color value
    /// ❌ inset - Defines a 3D inset border. The effect depends on the border-color value
    /// ❌ outset - Defines a 3D outset border. The effect depends on the border-color value
    /// ✅ none - Defines no border
    /// ✅ hidden - Defines a hidden border
    fn draw_outline(&self, scene: &mut impl PaintScene) {
        let outline = self.style.get_outline();

        let current_color = self.style.clone_color();
        let color = outline
            .outline_color
            .resolve_to_absolute(&current_color)
            .as_srgb_color();

        let style = match outline.outline_style {
            OutlineStyle::Auto => return,
            OutlineStyle::BorderStyle(style) => style,
        };

        let path = match style {
            BorderStyle::None | BorderStyle::Hidden => return,
            BorderStyle::Solid => self.frame.outline(),

            // TODO: Implement other border styles
            BorderStyle::Inset
            | BorderStyle::Groove
            | BorderStyle::Outset
            | BorderStyle::Ridge
            | BorderStyle::Dotted
            | BorderStyle::Dashed
            | BorderStyle::Double => self.frame.outline(),
        };

        scene.fill(Fill::NonZero, self.transform, color, None, &path);
    }
}
impl<'a> std::ops::Deref for ElementCx<'a> {
    type Target = BlitzDomPainter<'a>;
    fn deref(&self) -> &Self::Target {
        self.context
    }
}

fn insets_from_taffy_rect(input: taffy::Rect<f64>) -> Insets {
    Insets {
        x0: input.left,
        y0: input.top,
        x1: input.right,
        y1: input.bottom,
    }
}

/// Convert Stylo and Taffy types into Kurbo types
fn create_css_rect(style: &ComputedValues, layout: &Layout, scale: f64) -> CssBox {
    // Resolve and rescale
    // We have to scale since document pixels are not same same as rendered pixels
    let width: f64 = layout.size.width as f64;
    let height: f64 = layout.size.height as f64;
    let border_box = Rect::new(0.0, 0.0, width * scale, height * scale);
    let border = insets_from_taffy_rect(layout.border.map(|p| p as f64 * scale));
    let padding = insets_from_taffy_rect(layout.padding.map(|p| p as f64 * scale));
    let outline_width = style.get_outline().outline_width.to_f64_px() * scale;

    // Resolve the radii to a length. need to downscale since the radii are in document pixels
    let resolve_w = CSSPixelLength::new(width as _);
    let resolve_h = CSSPixelLength::new(height as _);
    let resolve_radii = |radius: &BorderCornerRadius| -> Vec2 {
        Vec2 {
            x: scale * radius.0.width.0.resolve(resolve_w).px() as f64,
            y: scale * radius.0.height.0.resolve(resolve_h).px() as f64,
        }
    };
    let s_border = style.get_border();
    let border_radii = NonUniformRoundedRectRadii {
        top_left: resolve_radii(&s_border.border_top_left_radius),
        top_right: resolve_radii(&s_border.border_top_right_radius),
        bottom_right: resolve_radii(&s_border.border_bottom_right_radius),
        bottom_left: resolve_radii(&s_border.border_bottom_left_radius),
    };

    CssBox::new(border_box, border, padding, outline_width, border_radii)
}
