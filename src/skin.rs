use crate::model::Theme;
use eframe::egui::{
    self, Color32, FontFamily, FontId, Pos2, Rect, Response, Stroke, StrokeKind, Ui, Vec2, vec2,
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
                [21, 24, 23],
                [26, 30, 28],
                [34, 40, 37],
                [49, 57, 52],
                [237, 241, 235],
                [165, 178, 166],
            )
        } else {
            (
                [249, 250, 247],
                [239, 243, 237],
                [230, 236, 228],
                [213, 222, 212],
                [31, 41, 33],
                [79, 98, 84],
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
    context.set_fonts(fonts);
}

pub fn install(context: &egui::Context, colors: Palette, dark: bool) {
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
    style.spacing.interact_size = vec2(40.0, 29.0);
    style.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    style.visuals.panel_fill = colors.base;
    style.visuals.window_fill = colors.rail;
    style.visuals.extreme_bg_color = colors.tile;
    style.visuals.override_text_color = Some(colors.text);
    style.visuals.widgets.inactive.weak_bg_fill = colors.tile;
    style.visuals.widgets.inactive.bg_fill = colors.tile;
    style.visuals.widgets.hovered.weak_bg_fill = colors.selected();
    style.visuals.widgets.hovered.bg_fill = colors.selected();
    style.visuals.widgets.active.weak_bg_fill = colors.selected();
    style.visuals.widgets.active.bg_fill = colors.selected();
    style.visuals.selection.bg_fill = colors.selected();
    style.visuals.selection.stroke = Stroke::new(1.3_f32, colors.accent);
    context.set_style(style);
}

fn mix(a: Color32, b: Color32, amount: f32) -> Color32 {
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
    Search,
    Spark,
    Library,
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
    Mini,
    Expand,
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
    let background = if active {
        colors.accent
    } else if response.hovered() || response.has_focus() {
        colors.selected()
    } else {
        Color32::TRANSPARENT
    };
    ui.painter()
        .rect_filled(response.rect, if active { 18 } else { 8 }, background);
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.shrink(1.0),
            8,
            Stroke::new(1.4_f32, colors.accent),
            StrokeKind::Inside,
        );
    }
    let foreground = if active {
        colors.on_accent
    } else if ui.is_enabled() {
        colors.text
    } else {
        colors.dim
    };
    icon.paint(ui, response.rect.center(), 19.0, foreground);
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
            Self::Play => poly(&[(-4.5, -7.0), (7.0, 0.0), (-4.5, 7.0)]),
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
                poly(&[(4.0, -6.0), (-5.0, 0.0), (4.0, 6.0)]);
                line(&[(-6.8, -6.0), (-6.8, 6.0)]);
            }
            Self::Next => {
                poly(&[(-4.0, -6.0), (5.0, 0.0), (-4.0, 6.0)]);
                line(&[(6.8, -6.0), (6.8, 6.0)]);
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
            Self::Spark => line(&[
                (0., -10.),
                (2.7, -2.7),
                (10., 0.),
                (2.7, 2.7),
                (0., 10.),
                (-2.7, 2.7),
                (-10., 0.),
                (-2.7, -2.7),
                (0., -10.),
            ]),
            Self::Library => {
                outline(-8., -8., 16., 16., 2);
                line(&[(-3., -7.), (-3., 7.)]);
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
            Self::Volume => {
                line(&[
                    (-8., -3.),
                    (-4., -3.),
                    (1., -7.),
                    (1., 7.),
                    (-4., 3.),
                    (-8., 3.),
                    (-8., -3.),
                ]);
                line(&[(4., -4.), (6., 0.), (4., 4.)]);
                line(&[(7., -7.), (10., 0.), (7., 7.)]);
            }
            Self::Expand => {
                line(&[(1., -8.), (8., -8.), (8., -1.)]);
                line(&[(-1., 8.), (-8., 8.), (-8., 1.)]);
                line(&[(-8., 8.), (8., -8.)]);
            }
        }
    }
}
