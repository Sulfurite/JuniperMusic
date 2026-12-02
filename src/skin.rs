use crate::model::Theme;
use eframe::egui::{
    self, Color32, FontFamily, FontId, Margin, Pos2, Rect, Response, Stroke, StrokeKind, Ui, Vec2,
    vec2,
};

#[derive(Clone, Copy)]
pub struct Palette {
    pub base: Color32,
    pub rail: Color32,
    pub tile: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
}

impl Palette {
    pub fn new(dark: bool, accent: [u8; 3]) -> Self {
        let c = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
        let (base, rail, tile, line, text, dim) = if dark {
            (
                [27, 27, 27],
                [31, 31, 31],
                [42, 42, 42],
                [55, 55, 55],
                [236, 236, 236],
                [163, 163, 163],
            )
        } else {
            (
                [249, 249, 250],
                [240, 240, 242],
                [231, 231, 234],
                [216, 216, 220],
                [27, 27, 31],
                [89, 89, 97],
            )
        };
        let raw = c(accent);
        let background = c(base);
        let target = c(text);
        let mut accent = raw;
        for _ in 0..20 {
            if contrast(accent, background) >= 4.5 {
                break;
            }
            accent = mix(accent, target, 0.15);
        }
        let black = c([16, 21, 17]);
        let white = c([255, 255, 255]);
        let on_accent = if contrast(accent, black) >= 4.5 {
            black
        } else {
            white
        };
        Self {
            base: background,
            rail: c(rail),
            tile: c(tile),
            line: c(line),
            text: target,
            dim: c(dim),
            accent,
            on_accent,
        }
    }

    pub fn selected(self) -> Color32 {
        mix(self.rail, self.accent, 0.16)
    }
}

pub fn theme(theme: Theme) -> egui::ThemePreference {
    match theme {
        Theme::System => egui::ThemePreference::System,
        Theme::Light => egui::ThemePreference::Light,
        Theme::Dark => egui::ThemePreference::Dark,
    }
}

pub fn install_fonts(context: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Inter".into(),
        egui::FontData::from_static(include_bytes!("../assets/Inter.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "Inter".into());
    fonts.font_data.insert(
        "Inter Semibold".into(),
        egui::FontData::from_static(include_bytes!("../assets/Inter-Semibold.ttf")).into(),
    );
    fonts.families.insert(
        FontFamily::Name("Inter Semibold".into()),
        vec!["Inter Semibold".into(), "Inter".into()],
    );
    context.set_fonts(fonts);
}

pub fn heading(text: impl Into<String>, size: f32) -> egui::RichText {
    egui::RichText::new(text).font(FontId::new(size, FontFamily::Name("Inter Semibold".into())))
}

pub fn install(
    context: &egui::Context,
    colors: Palette,
    dark: bool,
    animations: bool,
    glass: bool,
) {
    let mut style = (*context.style()).clone();
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, FontId::proportional(25.0));
    style.spacing.item_spacing = vec2(8.0, 7.0);
    style.spacing.interact_size = vec2(40.0, 30.0);
    style.spacing.button_padding = vec2(10., 5.);
    style.animation_time = if animations { 0.14 } else { 0.0 };
    style.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    style.visuals.panel_fill = colors.base;
    style.visuals.window_fill = if glass {
        Color32::from_rgba_unmultiplied(colors.tile.r(), colors.tile.g(), colors.tile.b(), 236)
    } else {
        colors.rail
    };
    style.visuals.window_stroke = Stroke::new(1.0_f32, colors.line);
    style.visuals.extreme_bg_color = colors.tile;
    style.visuals.override_text_color = Some(colors.text);
    style.visuals.widgets.inactive.weak_bg_fill = colors.tile;
    style.visuals.widgets.inactive.bg_fill = colors.tile;
    style.visuals.widgets.hovered.weak_bg_fill = colors.selected();
    style.visuals.widgets.hovered.bg_fill = colors.selected();
    style.visuals.widgets.active.weak_bg_fill = colors.selected();
    style.visuals.widgets.active.bg_fill = colors.selected();
    style.visuals.widgets.inactive.corner_radius = 6.into();
    style.visuals.widgets.hovered.corner_radius = 6.into();
    style.visuals.widgets.active.corner_radius = 6.into();
    style.visuals.selection.bg_fill = colors.selected();
    style.visuals.selection.stroke = Stroke::new(1.3_f32, colors.accent);
    context.set_style(style);
}

pub fn mix(a: Color32, b: Color32, amount: f32) -> Color32 {
    let component =
        |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount).round() as u8;
    Color32::from_rgb(
        component(a.r(), b.r()),
        component(a.g(), b.g()),
        component(a.b(), b.b()),
    )
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let light = |color: Color32| {
        let [r, g, b, _] = color.to_array();
        let gamma = |v| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * gamma(r) + 0.7152 * gamma(g) + 0.0722 * gamma(b)
    };
    let a = light(a);
    let b = light(b);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[derive(Clone, Copy)]
pub enum Icon {
    Note,
    Browse,
    Home,
    Back,
    Close,
    Minimize,
    Maximize,
    Search,
    Lyrics,
    Lossless,
    Info,
    Star,
    Library,
    More,
    Heart,
    List,
    Settings,
    Panel,
    Play,
    Pause,
    Previous,
    Next,
    Shuffle,
    Repeat,
    RepeatOne,
    Volume,
    VolumeMuted,
    Mini,
}

pub fn icon_button(
    ui: &mut Ui,
    colors: Palette,
    icon: Icon,
    label: &str,
    size: Vec2,
    active: bool,
) -> Response {
    let response = ui.add_sized(size, egui::Button::new(" ").frame(false));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let hovered = response.hovered() || response.has_focus();
    let rect = pressed_rect(ui, &response);
    if hovered {
        ui.painter().rect_filled(rect, 6, colors.tile);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.shrink(1.0),
            6,
            Stroke::new(1.3_f32, colors.accent),
            StrokeKind::Inside,
        );
    }
    let foreground = if !ui.is_enabled() {
        colors.dim
    } else if active {
        colors.accent
    } else {
        colors.text
    };
    icon.paint(
        ui,
        rect.center(),
        23.0 * rect.width() / response.rect.width(),
        foreground,
    );
    response.on_hover_text(label)
}

impl Icon {
    pub fn paint(self, ui: &Ui, center: Pos2, size: f32, color: Color32) {
        let painter = ui.painter();
        let at = |x, y| center + vec2(x * size / 24.0, y * size / 24.0);
        let stroke = Stroke::new((size / 12.0).max(1.25), color);
        let line = |points: &[(f32, f32)]| {
            painter.add(egui::Shape::line(
                points.iter().map(|&(x, y)| at(x, y)).collect(),
                stroke,
            ));
        };
        let poly = |points: &[(f32, f32)]| {
            painter.add(egui::Shape::convex_polygon(
                points.iter().map(|&(x, y)| at(x, y)).collect(),
                color,
                Stroke::NONE,
            ));
        };
        let outline = |x, y, w, h, r| {
            painter.rect_stroke(
                Rect::from_min_size(at(x, y), vec2(w, h) * (size / 24.0)),
                r,
                stroke,
                StrokeKind::Inside,
            );
        };
        match self {
            Self::Play => poly(&[(-6.0, -8.5), (9.0, 0.0), (-6.0, 8.5)]),
            Self::Pause => {
                for x in [-5.0, 1.7] {
                    painter.rect_filled(
                        Rect::from_min_max(at(x, -7.0), at(x + 3.4, 7.0)),
                        1,
                        color,
                    );
                }
            }
            Self::Previous => {
                poly(&[(0., -7.5), (-10., 0.), (0., 7.5)]);
                poly(&[(9., -7.5), (-1., 0.), (9., 7.5)]);
            }
            Self::Next => {
                poly(&[(-9., -7.5), (1., 0.), (-9., 7.5)]);
                poly(&[(0., -7.5), (10., 0.), (0., 7.5)]);
            }
            Self::Note => {
                line(&[(-1.0, 5.0), (-1.0, -7.0), (7.0, -9.0), (7.0, 2.0)]);
                painter.circle_filled(at(-4.0, 6.0), size * 0.14, color);
                painter.circle_filled(at(4.0, 3.0), size * 0.14, color);
            }
            Self::Browse => {
                for x in [-9.0, 1.0] {
                    for y in [-9.0, 1.0] {
                        outline(x, y, 8.0, 8.0, 2);
                    }
                }
            }
            Self::Search => {
                painter.circle_stroke(at(-2.0, -2.0), size * 0.26, stroke);
                line(&[(2.5, 2.5), (8.0, 8.0)]);
            }
            Self::Lossless => {
                for offset in [-5., 0., 5.] {
                    let points = (0..21)
                        .map(|index| {
                            let x = index as f32 / 20.0;
                            at(
                                (x - 0.5) * 12. + offset,
                                (x * std::f32::consts::TAU).sin() * 4.0,
                            )
                        })
                        .collect();
                    painter.add(egui::Shape::line(points, stroke));
                }
            }
            Self::Lyrics => {
                line(&[
                    (-8., -7.),
                    (8., -7.),
                    (8., 4.),
                    (1., 4.),
                    (-4., 8.),
                    (-4., 4.),
                    (-8., 4.),
                    (-8., -7.),
                ]);
                line(&[(-4., -2.), (4., -2.)]);
                line(&[(-4., 1.), (1., 1.)]);
            }
            Self::Info => {
                painter.circle_stroke(center, size * 0.38, stroke);
                painter.circle_filled(at(0., -3.5), 1.1, color);
                line(&[(0., 0.), (0., 5.)]);
            }
            Self::Star => line(&[
                (0., -9.),
                (2.7, -3.),
                (9., -2.),
                (4.4, 2.7),
                (6., 9.),
                (0., 5.8),
                (-6., 9.),
                (-4.4, 2.7),
                (-9., -2.),
                (-2.7, -3.),
                (0., -9.),
            ]),
            Self::Library => {
                line(&[(-6., -10.), (7., -10.)]);
                line(&[(-8., -7.), (8., -7.)]);
                outline(-10., -4., 20., 14., 2);
                line(&[(1., 4.), (1., -1.), (5., 0.)]);
                painter.circle_filled(at(-1.3, 5.), size * 0.085, color);
            }
            Self::More => {
                for x in [-5., 0., 5.] {
                    painter.circle_filled(at(x, 0.), size * 0.067, color);
                }
            }
            Self::Heart => line(&[
                (0., 7.),
                (-8., -0.5),
                (-8., -4.5),
                (-5., -7.),
                (-2., -7.),
                (0., -4.),
                (2., -7.),
                (5., -7.),
                (8., -4.5),
                (8., -0.5),
                (0., 7.),
            ]),
            Self::List => {
                for y in [-6., 0., 6.] {
                    painter.circle_filled(at(-7., y), size * 0.06, color);
                    line(&[(-3., y), (8., y)]);
                }
            }
            Self::Settings => {
                for (y, x) in [(-6., 3.), (0., -3.), (6., 4.)] {
                    line(&[(-8., y), (8., y)]);
                    painter.circle_filled(at(x, y), size * 0.105, color);
                }
            }
            Self::Panel | Self::Mini => {
                outline(-9., -7., 18., 14., 2);
                if matches!(self, Self::Panel) {
                    line(&[(-3., -7.), (-3., 7.)]);
                } else {
                    outline(0., 0., 7., 5., 1);
                }
            }
            Self::Shuffle => {
                line(&[(-9., 6.), (-5., 6.), (3., -6.), (9., -6.)]);
                line(&[(5., -9.), (9., -6.), (5., -3.)]);
                line(&[(-9., -6.), (-5., -6.), (-2., -2.)]);
                line(&[(2., 2.), (5., 6.), (9., 6.)]);
                line(&[(5., 3.), (9., 6.), (5., 9.)]);
            }
            Self::Repeat | Self::RepeatOne => {
                line(&[(-8., 0.), (-8., -5.), (7., -5.)]);
                line(&[(4., -8.), (8., -5.), (4., -2.)]);
                line(&[(8., 0.), (8., 5.), (-7., 5.)]);
                line(&[(-4., 2.), (-8., 5.), (-4., 8.)]);
                if matches!(self, Self::RepeatOne) {
                    line(&[(0., -2.), (0., 2.)]);
                }
            }
            Self::Volume | Self::VolumeMuted => {
                line(&[
                    (-8., -3.),
                    (-4., -3.),
                    (1., -7.),
                    (1., 7.),
                    (-4., 3.),
                    (-8., 3.),
                    (-8., -3.),
                ]);
                if matches!(self, Self::VolumeMuted) {
                    line(&[(5., -3.), (10., 3.)]);
                    line(&[(10., -3.), (5., 3.)]);
                } else {
                    line(&[(4., -4.), (6., 0.), (4., 4.)]);
                    line(&[(7., -7.), (10., 0.), (7., 7.)]);
                }
            }
            Self::Home => {
                line(&[(-9., -1.), (0., -9.), (9., -1.)]);
                line(&[(-7., -2.), (-7., 8.), (7., 8.), (7., -2.)]);
                line(&[(-2., 8.), (-2., 2.), (2., 2.), (2., 8.)]);
            }
            Self::Back => line(&[(3., -7.), (-4., 0.), (3., 7.)]),
            Self::Close => {
                line(&[(-5., -5.), (5., 5.)]);
                line(&[(-5., 5.), (5., -5.)]);
            }
            Self::Minimize => line(&[(-5., 0.), (5., 0.)]),
            Self::Maximize => outline(-5., -5., 10., 10., 1),
        }
    }
}

pub fn field(
    ui: &mut Ui,
    p: Palette,
    editor: egui::TextEdit<'_>,
    width: f32,
    search: bool,
) -> Response {
    let left = if search { 37 } else { 12 };
    let (rect, _) = ui.allocate_exact_size(vec2(width, 41.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 9, p.tile);
    let reply = ui.put(
        rect,
        editor
            .frame(false)
            .margin(Margin {
                left,
                right: 12,
                top: 11,
                bottom: 10,
            })
            .min_size(rect.size()),
    );
    let rim = if reply.has_focus() {
        p.accent
    } else if reply.hovered() {
        p.dim
    } else {
        p.line
    };
    ui.painter()
        .rect_stroke(rect, 9, Stroke::new(1.0_f32, rim), StrokeKind::Inside);
    if search {
        Icon::Search.paint(ui, rect.left_center() + vec2(19., 0.), 17., p.dim);
    }
    reply
}

pub fn pill(ui: &mut Ui, p: Palette, label: &str, icon: Option<Icon>, enabled: bool) -> Response {
    let label = ui.painter().layout_no_wrap(
        label.into(),
        FontId::new(14.0, FontFamily::Name("Inter Semibold".into())),
        p.text,
    );
    let action = ui.add_enabled(
        enabled,
        egui::Button::new(" ").frame(false).min_size(vec2(
            label.size().x + if icon.is_some() { 48. } else { 30. },
            35.,
        )),
    );
    action
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label.text()));
    let rect = pressed_rect(ui, &action);
    let fill = if action.hovered() && enabled {
        p.selected()
    } else {
        p.tile
    };
    ui.painter().rect_filled(rect, 18, fill);
    if action.has_focus() {
        ui.painter()
            .rect_stroke(rect, 18, Stroke::new(1.3_f32, p.accent), StrokeKind::Inside);
    }
    let color = if enabled { p.text } else { p.dim };
    if let Some(icon) = icon {
        icon.paint(ui, rect.left_center() + vec2(17., 0.), 16., color);
    }
    let pos = if icon.is_some() {
        rect.left_center() + vec2(33., -label.size().y * 0.5)
    } else {
        rect.center() - label.size() * 0.5
    };
    ui.painter()
        .galley_with_override_text_color(pos, label, color);
    action
}

pub fn circle_button(
    ui: &mut Ui,
    p: Palette,
    icon: Icon,
    title: &str,
    size: f32,
    enabled: bool,
) -> Response {
    let action = ui.add_enabled(
        enabled,
        egui::Button::new(" ")
            .frame(false)
            .min_size(vec2(size, size)),
    );
    action.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
    let rect = pressed_rect(ui, &action);
    let radius = rect.width() * 0.5;
    ui.painter().circle_filled(
        rect.center(),
        radius,
        if action.hovered() && enabled {
            p.selected()
        } else {
            p.tile
        },
    );
    if action.has_focus() {
        ui.painter()
            .circle_stroke(rect.center(), radius - 1., Stroke::new(1.3_f32, p.accent));
    }
    icon.paint(ui, rect.center(), 18., if enabled { p.text } else { p.dim });
    action.on_hover_text(title)
}

fn pressed_rect(ui: &Ui, reply: &Response) -> Rect {
    if ui.style().animation_time <= 0.0 {
        return reply.rect;
    }
    let t = ui.ctx().animate_bool_with_time(
        reply.id.with("press"),
        reply.is_pointer_button_down_on(),
        0.12,
    );
    Rect::from_center_size(reply.rect.center(), reply.rect.size() * (1.0 - t * 0.03))
}

#[cfg(windows)]
pub fn system_allows_animations() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, parameter: u32, value: *mut i32, flags: u32) -> i32;
    }
    let mut enabled = 1;
    // SPI_GETCLIENTAREAANIMATION writes one BOOL into the provided pointer.
    unsafe { SystemParametersInfoW(0x1042, 0, &mut enabled, 0) == 0 || enabled != 0 }
}

#[cfg(not(windows))]
pub fn system_allows_animations() -> bool {
    true
}

pub fn menu_row(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let colors = ui.visuals();
    let normal = colors.widgets.inactive.fg_stroke.color;
    let inactive = colors.weak_text_color();
    let selected = colors.selection.bg_fill;
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), 30.),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text));
    if response.hovered() && enabled || response.has_focus() {
        ui.painter().rect_filled(rect, 5, selected);
    }
    let color = if enabled { normal } else { inactive };
    let mut label = egui::text::LayoutJob::simple(
        text.into(),
        FontId::proportional(14.),
        color,
        rect.width() - 20.0,
    );
    label.wrap.max_rows = 1;
    label.break_on_newline = false;
    let label = ui.fonts(|fonts| fonts.layout_job(label));
    ui.painter().galley(
        rect.left_center() + vec2(10., -label.size().y * 0.5),
        label,
        color,
    );
    response
}
