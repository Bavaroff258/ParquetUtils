use egui::{Color32, CornerRadius, Stroke, epaint::Shadow};

const ICON_PNG: &[u8] = include_bytes!("../assets/app_icon.png");

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontSettings {
    pub ui_size: f32,
    pub view_size: f32,
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            ui_size: 14.0,
            view_size: 13.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Chiaro",
            Self::Dark => "Scuro",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TLogTPalette {
    pub canvas: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub stripe: Color32,
    pub border: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
    pub brand_navy: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub selection_bg: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub pq_badge_bg: Color32,
    pub pq_badge_fg: Color32,
    pub csv_badge_bg: Color32,
    pub csv_badge_fg: Color32,
}

impl TLogTPalette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self {
                canvas: Color32::from_rgb(245, 248, 252),
                panel: Color32::from_rgb(255, 255, 255),
                card: Color32::from_rgb(255, 255, 255),
                stripe: Color32::from_rgb(237, 244, 250),
                border: Color32::from_rgb(209, 223, 236),
                text_primary: Color32::from_rgb(11, 26, 43),
                text_muted: Color32::from_rgb(82, 105, 127),
                brand_navy: Color32::from_rgb(9, 24, 40),
                accent: Color32::from_rgb(14, 107, 168),
                accent_hover: Color32::from_rgb(24, 143, 209),
                selection_bg: Color32::from_rgb(214, 236, 250),
                success: Color32::from_rgb(16, 122, 72),
                warning: Color32::from_rgb(168, 92, 8),
                danger: Color32::from_rgb(185, 44, 44),
                pq_badge_bg: Color32::from_rgb(222, 239, 252),
                pq_badge_fg: Color32::from_rgb(11, 75, 120),
                csv_badge_bg: Color32::from_rgb(224, 244, 234),
                csv_badge_fg: Color32::from_rgb(16, 110, 65),
            },
            ThemeMode::Dark => Self {
                canvas: Color32::from_rgb(9, 20, 33),
                panel: Color32::from_rgb(14, 29, 46),
                card: Color32::from_rgb(16, 33, 52),
                stripe: Color32::from_rgb(19, 38, 60),
                border: Color32::from_rgb(33, 60, 88),
                text_primary: Color32::from_rgb(234, 242, 250),
                text_muted: Color32::from_rgb(137, 165, 192),
                brand_navy: Color32::from_rgb(214, 235, 252),
                accent: Color32::from_rgb(26, 148, 214),
                accent_hover: Color32::from_rgb(56, 172, 232),
                selection_bg: Color32::from_rgb(20, 74, 116),
                success: Color32::from_rgb(76, 208, 136),
                warning: Color32::from_rgb(240, 178, 76),
                danger: Color32::from_rgb(240, 106, 106),
                pq_badge_bg: Color32::from_rgb(20, 68, 108),
                pq_badge_fg: Color32::from_rgb(154, 215, 252),
                csv_badge_bg: Color32::from_rgb(20, 78, 56),
                csv_badge_fg: Color32::from_rgb(142, 230, 184),
            },
        }
    }
}

pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode, fonts: FontSettings) {
    let egui_theme = match mode {
        ThemeMode::Light => egui::Theme::Light,
        ThemeMode::Dark => egui::Theme::Dark,
    };
    let p = TLogTPalette::for_mode(mode);
    let mut style = (*ctx.style_of(egui_theme)).clone();

    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::proportional((fonts.ui_size - 2.5).max(9.0)),
    );
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::proportional(fonts.ui_size),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::proportional(fonts.ui_size),
    );
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::proportional(fonts.ui_size + 4.0),
    );
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        egui::FontId::monospace(fonts.view_size),
    );

    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.window_margin = egui::Margin::same(10);
    style.spacing.interact_size.y = (fonts.ui_size * 1.7).max(22.0);

    let mut visuals = match mode {
        ThemeMode::Light => egui::Visuals::light(),
        ThemeMode::Dark => egui::Visuals::dark(),
    };

    visuals.dark_mode = mode == ThemeMode::Dark;
    visuals.override_text_color = Some(p.text_primary);
    visuals.weak_text_color = Some(p.text_muted);
    visuals.panel_fill = p.canvas;
    visuals.window_fill = p.panel;
    visuals.window_stroke = Stroke::new(1.0, p.border);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.faint_bg_color = p.stripe;
    visuals.extreme_bg_color = p.card;
    visuals.text_edit_bg_color = Some(p.card);
    visuals.hyperlink_color = p.accent;
    visuals.warn_fg_color = p.warning;
    visuals.error_fg_color = p.danger;
    visuals.window_shadow = Shadow {
        offset: [0, 2],
        blur: 10,
        spread: 0,
        color: Color32::from_black_alpha(if mode == ThemeMode::Light { 24 } else { 90 }),
    };

    visuals.selection.bg_fill = p.selection_bg;
    visuals.selection.stroke = Stroke::new(1.5, p.accent);

    let r6 = CornerRadius::same(6);
    visuals.widgets.noninteractive.bg_fill = p.panel;
    visuals.widgets.noninteractive.weak_bg_fill = p.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.noninteractive.corner_radius = r6;

    let btn_bg = match mode {
        ThemeMode::Light => Color32::from_rgb(235, 242, 249),
        ThemeMode::Dark => Color32::from_rgb(22, 43, 66),
    };
    let btn_hover = match mode {
        ThemeMode::Light => Color32::from_rgb(218, 232, 245),
        ThemeMode::Dark => Color32::from_rgb(30, 58, 88),
    };

    visuals.widgets.inactive.weak_bg_fill = btn_bg;
    visuals.widgets.inactive.bg_fill = p.card;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.inactive.corner_radius = r6;

    visuals.widgets.hovered.weak_bg_fill = btn_hover;
    visuals.widgets.hovered.bg_fill = btn_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.hovered.corner_radius = r6;

    visuals.widgets.active.weak_bg_fill = p.accent;
    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.accent_hover);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.corner_radius = r6;

    visuals.widgets.open.weak_bg_fill = btn_hover;
    visuals.widgets.open.bg_fill = btn_hover;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.open.corner_radius = r6;

    style.visuals = visuals;
    ctx.set_style_of(egui_theme, style);
    ctx.set_theme(egui_theme);
}

pub fn primary_button<'a>(label: &str, p: &TLogTPalette) -> egui::Button<'a> {
    let text = egui::RichText::new(label).color(Color32::WHITE).strong();
    egui::Button::new(text)
        .fill(p.accent)
        .stroke(Stroke::new(1.0, p.accent_hover))
        .corner_radius(CornerRadius::same(6))
}

pub fn card_frame(p: &TLogTPalette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(12))
}

pub fn badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(fg).small().strong());
        });
}

pub fn load_logo_icon() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(ICON_PNG).ok()
}

pub fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let icon = load_logo_icon()?;
    let color_image = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    Some(ctx.load_texture("app_icon", color_image, egui::TextureOptions::LINEAR))
}

pub fn draw_logo_badge(
    ui: &mut egui::Ui,
    tex: Option<&egui::TextureHandle>,
    size: f32,
    border: Color32,
) {
    let Some(texture) = tex else {
        return;
    };
    egui::Frame::new()
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(6))
        .show(ui, |ui| {
            let img = egui::Image::new(texture)
                .fit_to_exact_size(egui::vec2(size, size))
                .corner_radius(CornerRadius::same(5));
            ui.add(img);
        });
}

pub fn header_panel_frame(p: &TLogTPalette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.panel)
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(egui::Margin::symmetric(12, 8))
}

pub fn sidebar_panel_frame(p: &TLogTPalette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.panel)
        .inner_margin(egui::Margin::same(10))
}

pub fn tab_button(
    ui: &mut egui::Ui,
    selected: bool,
    label: &str,
    p: &TLogTPalette,
) -> egui::Response {
    let (fill, text_color, stroke) = if selected {
        (p.accent, Color32::WHITE, Stroke::new(1.0, p.accent_hover))
    } else {
        (
            Color32::TRANSPARENT,
            p.text_primary,
            Stroke::new(1.0, Color32::TRANSPARENT),
        )
    };
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(text_color).strong())
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(6)),
    )
}
