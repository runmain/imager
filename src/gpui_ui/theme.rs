//! Shared semantic colors. All pages inherit the selected system font and size.
use gpui::{App, Div, ElementId, Hsla, SharedString, div, prelude::*, px, rgb};
use gpui_component::{
    Icon, Selectable, Theme, ThemeMode,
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
pub const CONTROL_RADIUS: f32 = 8.;
pub const TOOLBAR_HEIGHT: f32 = 50.;
pub const CONTROL_HEIGHT: f32 = 32.;
pub const HOVER_BG: u32 = 0xf0f1f3;
pub const CARD_RADIUS: f32 = 10.;
pub const SYSTEM_FONT: &str = ".SystemUIFont";

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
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
                .foreground(color(MUTED))
                .hover(color(HOVER_BG))
                .hover_foreground(color(ACCENT))
                .active(color(ACCENT_BG)),
        )
        .size(px(28.))
        .px_0()
        .rounded(px(6.))
        .child(Icon::new(icon).size(px(16.)))
        .accessibility_label(label)
        .tooltip(label)
}

pub(super) fn segmented_track() -> Div {
    div()
        .flex()
        .items_center()
        .flex_none()
        .h(px(CONTROL_HEIGHT))
        .p(px(3.))
        .gap(px(2.))
        .bg(color(BORDER_LIGHT))
        .rounded(px(9.))
}

pub(super) fn segment(id: &'static str, label: impl Into<SharedString>, selected: bool) -> Button {
    let label = label.into();
    Button::new(id)
        .debug_selector(|| id.into())
        .ghost()
        .accessibility_label(label.clone())
        .w(px(82.))
        .h(px(26.))
        .rounded(px(6.))
        .px(px(4.))
        .text_color(color(MUTED))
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
            b.bg(color(CHAT_BG))
                .text_color(color(ACCENT_HOVER))
                .shadow_xs()
        })
}

/// Apply through Theme::update so Component and Base input/scrollbar tokens agree.
/// CoreText resolves the default system family, CJK fallbacks and font weights.
pub fn apply_theme(cx: &mut App, ui_font: Option<&str>, ui_font_size: u8) {
    if Theme::global(cx).mode != ThemeMode::Light {
        Theme::change(ThemeMode::Light, None, cx);
    }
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
        c.background = color(CHAT_BG);
        c.foreground = color(TEXT);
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
        c.button = color(CHAT_BG);
        c.button_hover = color(HOVER_BG);
        c.button_active = color(ACCENT_BG);
        c.button_foreground = color(TEXT);
        c.secondary_foreground = color(TEXT);
        c.secondary_active = color(ACCENT_BG);
        c.button_secondary = c.button;
        c.button_secondary_hover = c.button_hover;
        c.button_secondary_active = c.button_active;
        c.button_secondary_foreground = c.button_foreground;
        c.accent = color(ACCENT_BG);
        c.list_active = color(ACCENT_BG);
        c.list_active_border = color(ACCENT_BG);
        c.list_hover = color(HOVER_BG);
        c.list_highlight_foreground = color(ACCENT);
        c.popover = color(CHAT_BG);
        c.popover_foreground = color(TEXT);
        c.selection = color(ACCENT).opacity(0.16);
        c.accent_foreground = color(ACCENT);
        c.caret = color(ACCENT);
        c.ring = color(ACCENT);
        c.border = color(BORDER);
        c.input = color(BORDER);
        c.muted = color(GROUPED_BG);
        c.muted_foreground = color(MUTED);
        c.sidebar = color(PANEL_BG);
        c.sidebar_foreground = color(TEXT);
        c.sidebar_border = color(BORDER);
        c.sidebar_accent = color(ACCENT_BG);
        c.sidebar_accent_foreground = color(ACCENT);
        c.sidebar_primary = color(ACCENT);
        c.sidebar_primary_foreground = color(CHAT_BG);
        c.danger = color(ERROR);
        c.button_danger = c.danger;
        c.button_danger_foreground = color(CHAT_BG);
        c.button_danger_hover = color(0xb91c1c);
        c.button_danger_active = color(0x991b1b);
        c.warning = color(WARN);
        c.slider_bar = color(BORDER_LIGHT);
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
