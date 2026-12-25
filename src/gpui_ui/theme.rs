//! Shared semantic colors. All pages inherit the selected system font, size, and theme.
use crate::db::ThemePreference;
use gpui::{App, Div, ElementId, Hsla, SharedString, WindowAppearance, div, prelude::*, px, rgb};
use gpui_component::{
    ActiveTheme, Icon, Selectable, Theme, ThemeMode,
    button::{Button, ButtonCustomVariant, ButtonVariants},
};

pub const ACCENT: u32 = 0x059669;
pub const ACCENT_HOVER: u32 = 0x047857;
pub const ACCENT_BG: u32 = 0xecfdf5;
pub const PANEL_BG: u32 = 0xf6f7f9;
pub const CHAT_BG: u32 = 0xffffff;
pub const GROUPED_BG: u32 = 0xf8f9fa;
pub const BORDER: u32 = 0xe2e4e9;
pub const BORDER_LIGHT: u32 = 0xebedf0;
pub const TEXT: u32 = 0x1e293b;
pub const MUTED: u32 = 0x64748b;
pub const ERROR: u32 = 0xdc2626;
pub const ERROR_BG: u32 = 0xfef2f2;
pub const WARN: u32 = 0xd97706;
pub const WARN_BG: u32 = 0xfffbeb;
pub const USER_BUBBLE: u32 = ACCENT_BG;
pub const ASSISTANT_BUBBLE: u32 = 0xf8fafc;
pub const ASSISTANT_BORDER: u32 = 0xe2e8f0;
pub const CODE_BG: u32 = 0xf8f9fb;
pub const INLINE_CODE_BG: u32 = 0xe9edf2;
pub const CONTROL_RADIUS: f32 = 8.;
pub const TOOLBAR_HEIGHT: f32 = 50.;
pub const CONTROL_HEIGHT: f32 = 32.;
pub const HOVER_BG: u32 = 0xf0f1f3;
pub const CARD_RADIUS: f32 = 10.;
pub const SYSTEM_FONT: &str = ".SystemUIFont";

// Dark palette tokens
pub const DARK_CHAT_BG: u32 = 0x111418;
pub const DARK_PANEL_BG: u32 = 0x171b21;
pub const DARK_GROUPED_BG: u32 = 0x14181e;
pub const DARK_BORDER: u32 = 0x2b323d;
pub const DARK_BORDER_LIGHT: u32 = 0x222831;
pub const DARK_TEXT: u32 = 0xe5e9f0;
pub const DARK_MUTED: u32 = 0x94a3b8;
pub const DARK_ACCENT_BG: u32 = 0x0f2e24;
pub const DARK_ACCENT_TEXT: u32 = 0x6ee7b7;
pub const DARK_HOVER_BG: u32 = 0x232a34;
pub const DARK_ASSISTANT_BUBBLE: u32 = 0x1a2029;
pub const DARK_ASSISTANT_BORDER: u32 = 0x2b3442;
pub const DARK_CODE_BG: u32 = 0x161b22;
pub const DARK_ERROR_BG: u32 = 0x32171b;
pub const DARK_WARN_BG: u32 = 0x332711;

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Resolve a semantic color token according to the active theme mode (Light vs Dark).
pub fn surface(hex: u32, cx: &App) -> Hsla {
    if !cx.theme().mode.is_dark() {
        return color(hex);
    }
    let mapped = match hex {
        CHAT_BG => DARK_CHAT_BG,
        PANEL_BG => DARK_PANEL_BG,
        GROUPED_BG => DARK_GROUPED_BG,
        BORDER => DARK_BORDER,
        BORDER_LIGHT => DARK_BORDER_LIGHT,
        TEXT => DARK_TEXT,
        MUTED => DARK_MUTED,
        ACCENT_BG => DARK_ACCENT_BG,
        HOVER_BG => DARK_HOVER_BG,
        ASSISTANT_BUBBLE => DARK_ASSISTANT_BUBBLE,
        ASSISTANT_BORDER => DARK_ASSISTANT_BORDER,
        CODE_BG => DARK_CODE_BG,
        INLINE_CODE_BG => DARK_BORDER,
        ACCENT_HOVER => DARK_ACCENT_TEXT,
        ERROR_BG => DARK_ERROR_BG,
        WARN_BG => DARK_WARN_BG,
        other => other,
    };
    color(mapped)
}

pub fn resolve_theme_mode(pref: ThemePreference, appearance: WindowAppearance) -> ThemeMode {
    match pref {
        ThemePreference::Light => ThemeMode::Light,
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::System => match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
        },
    }
}

/// Button forwards its accessibility_label to the underlying accessible button.
/// Keep it explicit alongside the tooltip even for controls with no visible text.
pub(super) fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: &'static str,
    cx: &App,
) -> Button {
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(surface(MUTED, cx))
                .hover(surface(HOVER_BG, cx))
                .hover_foreground(color(ACCENT))
                .active(surface(ACCENT_BG, cx)),
        )
        .size(px(28.))
        .px_0()
        .rounded(px(6.))
        .child(Icon::new(icon).size(px(16.)))
        .accessibility_label(label)
        .tooltip(label)
}

pub(super) fn segmented_track(cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .flex_none()
        .h(px(CONTROL_HEIGHT))
        .p(px(3.))
        .gap(px(2.))
        .bg(surface(BORDER_LIGHT, cx))
        .rounded(px(9.))
}

pub(super) fn segment(
    id: &'static str,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Button {
    let label = label.into();
    Button::new(id)
        .debug_selector(|| id.into())
        .ghost()
        .accessibility_label(label.clone())
        .w(px(82.))
        .h(px(26.))
        .rounded(px(6.))
        .px(px(4.))
        .text_color(surface(MUTED, cx))
        .selected(selected)
        .aria_selected(selected)
        .child(
            div()
                .w_full()
                .text_center()
                .text_size(px(12.))
                .truncate()
                .child(label),
        )
        .when(selected, |b| {
            b.bg(surface(CHAT_BG, cx))
                .text_color(surface(ACCENT_HOVER, cx))
                .shadow_xs()
        })
}

/// Apply through Theme::update so Component and Base input/scrollbar tokens agree.
/// CoreText resolves the default system family, CJK fallbacks and font weights.
pub fn apply_theme(cx: &mut App, ui_font: Option<&str>, ui_font_size: u8) {
    apply_theme_with_mode(cx, ui_font, ui_font_size, ThemeMode::Light);
}

pub fn apply_theme_with_mode(
    cx: &mut App,
    ui_font: Option<&str>,
    ui_font_size: u8,
    mode: ThemeMode,
) {
    if Theme::global(cx).mode != mode {
        Theme::change(mode, None, cx);
    }
    let dark = mode.is_dark();
    let (bg, fg, panel, grouped, border, border_light, muted, accent_bg, hover_bg) = if dark {
        (
            DARK_CHAT_BG,
            DARK_TEXT,
            DARK_PANEL_BG,
            DARK_GROUPED_BG,
            DARK_BORDER,
            DARK_BORDER_LIGHT,
            DARK_MUTED,
            DARK_ACCENT_BG,
            DARK_HOVER_BG,
        )
    } else {
        (
            CHAT_BG,
            TEXT,
            PANEL_BG,
            GROUPED_BG,
            BORDER,
            BORDER_LIGHT,
            MUTED,
            ACCENT_BG,
            HOVER_BG,
        )
    };
    Theme::update(cx, |theme| {
        theme.font_family = ui_font
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(SYSTEM_FONT)
            .to_owned()
            .into();
        theme.font_size = px(f32::from(crate::db::clamp_font_size(ui_font_size)));
        theme.radius = px(CONTROL_RADIUS);
        theme.radius_lg = px(CARD_RADIUS);
        let c = &mut theme.colors;
        c.background = color(bg);
        c.foreground = color(fg);
        c.primary = color(ACCENT);
        c.primary_hover = color(ACCENT_HOVER);
        c.primary_active = color(ACCENT_HOVER);
        c.primary_foreground = color(CHAT_BG);
        // Button variants have their own resolved tokens. The fallback to primary
        // is evaluated only when loading a theme file, not on subsequent updates.
        c.button_primary = c.primary;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button_primary_foreground = c.primary_foreground;
        c.button = color(bg);
        c.button_hover = color(hover_bg);
        c.button_active = color(accent_bg);
        c.button_foreground = color(fg);
        c.secondary_foreground = color(fg);
        c.secondary_active = color(accent_bg);
        c.button_secondary = c.button;
        c.button_secondary_hover = c.button_hover;
        c.button_secondary_active = c.button_active;
        c.button_secondary_foreground = c.button_foreground;
        c.accent = color(accent_bg);
        c.list_active = color(accent_bg);
        c.list_active_border = color(accent_bg);
        c.list_hover = color(hover_bg);
        c.list_highlight_foreground = color(ACCENT);
        c.popover = color(bg);
        c.popover_foreground = color(fg);
        c.selection = color(ACCENT).opacity(0.22);
        c.accent_foreground = color(ACCENT);
        c.caret = color(ACCENT);
        c.ring = color(ACCENT);
        c.border = color(border);
        c.input = color(border);
        c.muted = color(grouped);
        c.muted_foreground = color(muted);
        c.sidebar = color(panel);
        c.sidebar_foreground = color(fg);
        c.sidebar_border = color(border);
        c.sidebar_accent = color(accent_bg);
        c.sidebar_accent_foreground = color(ACCENT);
        c.sidebar_primary = color(ACCENT);
        c.sidebar_primary_foreground = color(CHAT_BG);
        c.danger = color(ERROR);
        c.button_danger = c.danger;
        c.button_danger_foreground = color(CHAT_BG);
        c.button_danger_hover = color(0xb91c1c);
        c.button_danger_active = color(0x991b1b);
        c.warning = color(WARN);
        c.slider_bar = color(border_light);
        c.slider_thumb = color(ACCENT);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn theme_and_font_size_follow_preferences(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            apply_theme(cx, None, 0);
            assert_eq!(Theme::global(cx).font_size, px(12.));
            assert_eq!(Theme::global(cx).font_family, SYSTEM_FONT);
            assert_eq!(Theme::global(cx).primary, color(ACCENT));
            apply_theme(cx, Some("PingFang SC"), 24);
            assert_eq!(Theme::global(cx).font_size, px(18.));
            assert_eq!(Theme::global(cx).font_family, "PingFang SC");
        });
    }
}
