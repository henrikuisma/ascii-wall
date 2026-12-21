use egui::{Color32, CornerRadius, Stroke, Style, Visuals};

/// Obsidian Black & Dark Charcoal base paired with Crimson (#B4182D),
/// Deep Wine (#54162B), and Sunset Peach (#FDA481) accents.
pub const BG_VOID: Color32 = Color32::from_rgb(10, 10, 12); // #0A0A0C (deep black)
pub const BG_RAIL: Color32 = Color32::from_rgb(15, 15, 18); // #0F0F12
pub const BG_PANEL: Color32 = Color32::from_rgb(19, 19, 23); // #131317
pub const BG_CARD: Color32 = Color32::from_rgb(25, 25, 30); // #19191E (dark charcoal)
pub const BG_CONTROL: Color32 = Color32::from_rgb(34, 34, 40); // #222228
pub const BG_CONTROL_HOVER: Color32 = Color32::from_rgb(46, 46, 54); // #2E2E36

pub const BORDER_HAIRLINE: Color32 = Color32::from_rgb(44, 44, 52); // #2C2C34
pub const BORDER_ELEVATED: Color32 = Color32::from_rgb(64, 64, 74); // #40404A

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(244, 241, 242);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(168, 166, 174);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(112, 110, 118);

/// Crimson (#B4182D) + Deep Wine (#54162B) — primary CTAs & signature buttons.
pub const ACCENT_SUNSET: Color32 = Color32::from_rgb(180, 24, 45); // #B4182D
pub const ACCENT_SUNSET_SOFT: Color32 = Color32::from_rgb(84, 22, 43); // #54162B

/// Sunset Peach (#FDA481) — warm glowing active tabs, chips, and rail highlights.
pub const ACCENT_DUSK: Color32 = Color32::from_rgb(253, 164, 129); // #FDA481
pub const ACCENT_DUSK_SOFT: Color32 = Color32::from_rgb(84, 22, 43); // #54162B
pub const ACCENT_DUSK_TEXT: Color32 = Color32::from_rgb(255, 224, 210);

pub const STATUS_MINT: Color32 = Color32::from_rgb(98, 220, 156);
pub const STATUS_MINT_BG: Color32 = Color32::from_rgb(18, 40, 32);
pub const STATUS_CORAL: Color32 = Color32::from_rgb(253, 164, 129); // #FDA481

/// Refined Emerald Green — unmistakable "Set Wallpaper" primary activation buttons.
pub const ACTION_GREEN: Color32 = Color32::from_rgb(31, 136, 86); // #1F8856
pub const ACTION_GREEN_HOVER: Color32 = Color32::from_rgb(38, 158, 100); // #269E64
pub const ACTION_GREEN_SOFT: Color32 = Color32::from_rgb(22, 82, 54); // #165236
pub const ACTION_GREEN_SOFT_HOVER: Color32 = Color32::from_rgb(29, 104, 69); // #1D6845
pub const ACTION_GREEN_BORDER: Color32 = Color32::from_rgb(52, 178, 118); // #34B276

pub fn apply_studio_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut style: Style = (*ctx.style_of(egui::Theme::Dark)).clone();
    let mut visuals = Visuals::dark();

    visuals.window_fill = BG_PANEL;
    visuals.panel_fill = BG_VOID;
    visuals.faint_bg_color = BG_PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(6, 6, 8);

    visuals.window_stroke = Stroke::new(1.0, BORDER_ELEVATED);
    visuals.window_corner_radius = CornerRadius::same(10);

    let r = CornerRadius::same(6);

    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_HAIRLINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = r;

    visuals.widgets.inactive.bg_fill = BG_CONTROL;
    visuals.widgets.inactive.weak_bg_fill = BG_CONTROL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_HAIRLINE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = r;

    visuals.widgets.hovered.bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_DUSK);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = r;

    visuals.widgets.active.bg_fill = ACCENT_SUNSET_SOFT;
    visuals.widgets.active.weak_bg_fill = ACCENT_SUNSET_SOFT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_DUSK);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, ACCENT_DUSK_TEXT);
    visuals.widgets.active.corner_radius = r;

    visuals.selection.bg_fill = ACCENT_SUNSET_SOFT;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT_DUSK);

    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 9.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.slider_width = 132.0;

    ctx.set_style_of(egui::Theme::Dark, style);
}
