//! 设置表单由当前页签与实体共同绑定。持久化、模型拉取和删除复用 AppCore。
use super::{Confirm, ImagerView, theme::*};
use crate::{
    api,
    core::{Fetch, ModelsPurpose, Page, SettingsTab},
    db::{
        CmdQBehavior, DEFAULT_IMAGE_DIR, ProviderKind, ThemePreference, UI_FONT_SIZE_MAX,
        UI_FONT_SIZE_MIN,
    },
    storage,
    title::DEFAULT_TITLE_PROMPT,
};
use gpui::{AnyElement, Div, Entity, Focusable, ScrollHandle, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme, Disableable, FocusTrapElement, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    menu::{DropdownMenu, PopupMenuItem},
    slider::{Slider, SliderEvent, SliderState},
    switch::Switch,
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct SettingsPageState {
    pub inputs: HashMap<String, Entity<InputState>>,
    pub textareas: HashMap<String, Entity<TextareaState>>,
    pub editing_provider: Option<i64>,
    pub editing_assistant: Option<i64>,
    pub assistant_param_error: Option<String>,
    pub provider_dialog: bool,
    pub provider_error: Option<String>,
    pub font_filter: String,
    pub model_search: Option<Entity<InputState>>,
    pub models_provider: Option<i64>,
    pub last_tab: Option<SettingsTab>,
    pub scroll: ScrollHandle,
    font_open: bool,
    font_slider: Option<Entity<SliderState>>,
    picking_folder: bool,
}

const TABS: [(SettingsTab, &str, &str); 4] = [
    (SettingsTab::Preferences, "settings-preferences", "偏好设置"),
    (SettingsTab::Title, "settings-title", "话题标题"),
    (SettingsTab::Providers, "settings-providers", "供应商"),
    (SettingsTab::Assistants, "settings-assistants", "助手"),
];

fn control_button(id: &'static str) -> Button {
    Button::new(id)
        .debug_selector(move || id.into())
        .h(px(CONTROL_HEIGHT))
        .rounded(px(CONTROL_RADIUS))
}

fn button(id: &'static str, label: impl Into<gpui::SharedString>) -> Button {
    control_button(id).label(label)
}

fn dropdown_button(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    accessibility_label: impl Into<gpui::SharedString>,
) -> Button {
    let label = label.into();
    Button::new(id)
        .debug_selector(move || id.into())
        .accessibility_label(accessibility_label)
        .h(px(CONTROL_HEIGHT))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(color(BORDER))
        .w_full()
        .child(
            row()
                .w_full()
                .justify_between()
                .child(div().min_w_0().truncate().child(label))
                .child(
                    gpui_component::Icon::new(IconName::ChevronDown)
                        .size(px(14.))
                        .text_color(color(MUTED)),
                ),
        )
}
fn column() -> Div {
    div().flex().flex_col().min_w_0().gap(px(12.))
}
fn row() -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(8.))
        .flex_none()
}
fn card(cx: &gpui::App) -> Div {
    column()
        .flex_none()
        .p(px(16.))
        .bg(surface(CHAT_BG, cx))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(surface(BORDER_LIGHT, cx))
}
fn heading(label: impl Into<gpui::SharedString>) -> Div {
    div()
        .min_w_0()
        .truncate()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(label.into())
}
fn hint(label: impl Into<gpui::SharedString>) -> Div {
    div().text_color(color(MUTED)).child(label.into())
}
fn field(label: &'static str, control: impl IntoElement) -> Div {
    row()
        .child(div().w(px(88.)).flex_none().child(label))
        .child(div().min_w_0().flex_1().child(control))
}

impl SettingsPageState {
    fn input(&self, key: &str, label: &'static str) -> Input {
        Styled::h(
            Input::new(&self.inputs[key]).small().aria_label(label),
            px(CONTROL_HEIGHT),
        )
        .py_0()
    }

    fn bind(
        &mut self,
        key: &'static str,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<ImagerView>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(matches!(key, "provider-key" | "new-key"))
                .placeholder(match key {
                    "provider-url" | "new-url" => "https://example.com/v1",
                    "font-filter" => "搜索字体",
                    "image-dir" => DEFAULT_IMAGE_DIR,
                    "new-name" => "请输入名称",
                    "assistant-temperature" => "默认（0.0–2.0）",
                    "assistant-max-tokens" => "默认（64–128000）",
                    "assistant-history-limit" => "不限（1–100 轮）",
                    _ => "",
                })
                .default_value(initial.to_owned())
        });
        cx.subscribe_in(
            &input,
            window,
            move |v, input, event: &InputEvent, w, cx| {
                // 旧控件可能仍有排队中的 Change/Blur，不能写入新实体。
                if v.settings_state.inputs.get(key) != Some(input) {
                    return;
                }
                let editor = input.read(cx);
                match event {
                    InputEvent::Change => {
                        let value = editor.value().to_string();
                        let core = &mut v.core;
                        match key {
                            "image-dir" => {
                                if !value.trim().is_empty() {
                                    core.settings.image_dir = value;
                                    core.save_settings();
                                }
                            }
                            "font-filter" => v.settings_state.font_filter = value,
                            "provider-name" | "provider-url" | "provider-key" => {
                                let Some(p) = core.providers.iter_mut().find(|p| {
                                    Some(p.id) == v.settings_state.editing_provider
                                        && Some(p.id) == core.selected_provider
                                }) else {
                                    return;
                                };
                                let id = p.id;
                                match key {
                                    "provider-name" if value.trim().is_empty() => {
                                        return cx.notify();
                                    }
                                    "provider-name" => p.name = value,
                                    "provider-url" => p.base_url = value,
                                    _ => p.api_key = value,
                                }
                                if key != "provider-name" {
                                    core.title_fetch.remove(&id);
                                }
                                core.save_provider(id);
                            }
                            "assistant-name" if !value.trim().is_empty() => {
                                if let Some(a) = core.assistants.iter_mut().find(|a| {
                                    Some(a.id) == v.settings_state.editing_assistant
                                        && Some(a.id) == core.settings_assistant
                                }) {
                                    a.name = value;
                                    let id = a.id;
                                    core.save_assistant(id);
                                }
                            }
                            "assistant-temperature"
                            | "assistant-max-tokens"
                            | "assistant-history-limit" => {
                                let trimmed = value.trim();
                                let Some(a) = core.assistants.iter_mut().find(|a| {
                                    Some(a.id) == v.settings_state.editing_assistant
                                        && Some(a.id) == core.settings_assistant
                                }) else {
                                    return;
                                };
                                let id = a.id;
                                let err = match key {
                                    "assistant-temperature" => {
                                        if trimmed.is_empty() {
                                            a.temperature = None;
                                            None
                                        } else {
                                            match trimmed.parse::<f64>() {
                                                Ok(t) if (0.0..=2.0).contains(&t) => {
                                                    a.temperature = Some(t);
                                                    None
                                                }
                                                _ => Some("温度需为 0.0 至 2.0 之间的数字".into()),
                                            }
                                        }
                                    }
                                    "assistant-max-tokens" => {
                                        if trimmed.is_empty() {
                                            a.max_tokens = None;
                                            None
                                        } else {
                                            match trimmed.parse::<u32>() {
                                                Ok(m) if (64..=128_000).contains(&m) => {
                                                    a.max_tokens = Some(m);
                                                    None
                                                }
                                                _ => {
                                                    Some("最大输出需为 64 至 128000 的整数".into())
                                                }
                                            }
                                        }
                                    }
                                    _ => {
                                        if trimmed.is_empty() {
                                            a.history_limit = None;
                                            None
                                        } else {
                                            match trimmed.parse::<u32>() {
                                                Ok(h) if (1..=100).contains(&h) => {
                                                    a.history_limit = Some(h);
                                                    None
                                                }
                                                _ => Some("历史轮数需为 1 至 100 的整数".into()),
                                            }
                                        }
                                    }
                                };
                                v.settings_state.assistant_param_error = err.clone();
                                if err.is_none() {
                                    core.save_assistant(id);
                                }
                            }
                            "new-name" => v.settings_state.provider_error = None,
                            _ => {}
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    } if key.starts_with("new-") && !editor.is_composing() => {
                        submit_provider(v, w, cx);
                    }
                    InputEvent::Blur | InputEvent::PressEnter { .. }
                        if editor.value().trim().is_empty() =>
                    {
                        let saved = match key {
                            "image-dir" => {
                                return set_directory(v, DEFAULT_IMAGE_DIR.to_owned(), w, cx);
                            }
                            "provider-name" => v
                                .settings_state
                                .editing_provider
                                .and_then(|id| v.core.provider(id))
                                .map(|p| p.name.clone()),
                            "assistant-name" => v
                                .core
                                .assistants
                                .iter()
                                .find(|a| Some(a.id) == v.settings_state.editing_assistant)
                                .map(|a| a.name.clone()),
                            _ => None,
                        };
                        if let Some(saved) = saved {
                            input.update(cx, |i, cx| i.set_value(saved, w, cx));
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            },
        )
        .detach();
        self.inputs.insert(key.into(), input);
    }

    fn bind_prompt(
        &mut self,
        key: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<ImagerView>,
    ) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(if key == "title-prompt" { 6 } else { 10 })
                .placeholder(if key == "title-prompt" {
                    "请输入标题提示词"
                } else {
                    "留空则不发送系统提示词"
                })
                .default_value(value.to_owned())
        });
        cx.subscribe(&input, move |v, input, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change)
                || v.settings_state.textareas.get(key) != Some(&input)
            {
                return;
            }
            let value = input.read(cx).value().to_string();
            if key == "title-prompt" {
                v.core.settings.title_prompt = value;
                v.core.save_settings();
            } else if let Some(a) = v.core.assistants.iter_mut().find(|a| {
                Some(a.id) == v.settings_state.editing_assistant
                    && Some(a.id) == v.core.settings_assistant
            }) {
                a.system_prompt = value;
                let id = a.id;
                v.core.save_assistant(id);
            }
            cx.notify();
        })
        .detach();
        self.textareas.insert(key.into(), input);
    }
}

fn sync_editors(v: &mut ImagerView, w: &mut Window, cx: &mut Context<ImagerView>) {
    let core = &mut v.core;
    let state = &mut v.settings_state;
    let tab = core.settings_tab;
    let provider = core
        .selected_provider
        .filter(|_| tab == SettingsTab::Providers);
    let assistant = core
        .settings_assistant
        .filter(|_| tab == SettingsTab::Assistants);
    if (
        state.last_tab,
        state.editing_provider,
        state.editing_assistant,
    ) == (Some(tab), provider, assistant)
    {
        return;
    }
    // 实体切换时隔离选区、撤销历史和密钥显隐状态，后台刷新时保持当前编辑器。
    *state = SettingsPageState {
        last_tab: Some(tab),
        editing_provider: provider,
        editing_assistant: assistant,
        ..Default::default()
    };
    core.show_key = false;
    match tab {
        SettingsTab::Preferences => {
            if core.font_families.is_none() {
                core.request_font_list();
            }
            state.bind("image-dir", &core.settings.image_dir, w, cx);
            state.bind("font-filter", "", w, cx);
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(UI_FONT_SIZE_MIN as f32)
                    .max(UI_FONT_SIZE_MAX as f32)
                    .step(1.)
                    .default_value(core.settings.ui_font_size as f32)
            });
            cx.subscribe(&slider, |v, slider, event: &SliderEvent, cx| {
                if v.settings_state.font_slider.as_ref() == Some(&slider)
                    && let SliderEvent::Change(value) = event
                {
                    v.core.set_font_size(value.start().round() as u8);
                    v.sync_theme(cx);
                    cx.notify();
                }
            })
            .detach();
            state.font_slider = Some(slider);
        }
        SettingsTab::Title => state.bind_prompt("title-prompt", &core.settings.title_prompt, w, cx),
        SettingsTab::Providers => {
            if let Some(p) = provider.and_then(|id| core.provider(id)) {
                state.bind("provider-name", &p.name, w, cx);
                state.bind("provider-url", &p.base_url, w, cx);
                state.bind("provider-key", &p.api_key, w, cx);
            }
        }
        SettingsTab::Assistants => {
            if let Some(a) = core.assistants.iter().find(|a| Some(a.id) == assistant) {
                state.bind("assistant-name", &a.name, w, cx);
                state.bind_prompt("system-prompt", &a.system_prompt, w, cx);
                let temp = a.temperature.map(|v| format!("{v}")).unwrap_or_default();
                let max_t = a.max_tokens.map(|v| v.to_string()).unwrap_or_default();
                let hist = a.history_limit.map(|v| v.to_string()).unwrap_or_default();
                state.bind("assistant-temperature", &temp, w, cx);
                state.bind("assistant-max-tokens", &max_t, w, cx);
                state.bind("assistant-history-limit", &hist, w, cx);
            }
        }
    }
}

pub fn render(v: &mut ImagerView, window: &mut Window, cx: &mut Context<ImagerView>) -> AnyElement {
    sync_editors(v, window, cx);
    let tab = v.core.settings_tab;
    // 沿用按钮的小字号；按实际字形排版宽度共用一列，避免按字数估算。
    let label_size = cx.theme().font_size * 0.875;
    let style = gpui::TextStyle {
        font_family: cx.theme().font_family.clone(),
        font_weight: gpui::FontWeight::MEDIUM,
        ..Default::default()
    };
    let label_width = TABS
        .iter()
        .map(|&(_, _, label)| {
            window
                .text_system()
                .shape_line(label.into(), label_size, &[style.to_run(label.len())], None)
                .width
        })
        .fold(px(0.), gpui::Pixels::max)
        .ceil();
    let nav = column()
        .flex_none()
        .w(px(148.))
        .h_full()
        .gap(px(6.))
        .px(px(10.))
        .py(px(18.))
        .bg(surface(PANEL_BG, cx))
        .border_r_1()
        .border_color(surface(BORDER, cx))
        .children(TABS.into_iter().map(|(target, id, label)| {
            control_button(id)
                .ghost()
                .w_full()
                .selected(tab == target)
                .accessibility_label(label)
                .child(
                    div()
                        .debug_selector(move || format!("{id}-label"))
                        .w(label_width)
                        .max_w_full()
                        .min_w_0()
                        .text_size(label_size)
                        .font_weight(style.font_weight)
                        .text_left()
                        .truncate()
                        .child(label),
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.core.settings_tab = target;
                    cx.notify();
                }))
        }));
    let mut content = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .bg(surface(GROUPED_BG, cx))
        .child(nav);
    let body = match tab {
        SettingsTab::Preferences => preferences(v, cx),
        SettingsTab::Title => title_settings(v, cx),
        SettingsTab::Providers => {
            content = content.child(entity_list(v, true, cx));
            provider_detail(v, cx)
        }
        SettingsTab::Assistants => {
            content = content.child(entity_list(v, false, cx));
            assistant_detail(v, cx)
        }
    };
    content
        .child(
            column()
                .id("settings-content")
                .flex_1()
                .min_h_0()
                .h_full()
                .p(px(18.))
                .overflow_y_scroll()
                .track_scroll(&v.settings_state.scroll)
                .child(body),
        )
        .into_any_element()
}

fn set_directory(v: &mut ImagerView, path: String, w: &mut Window, cx: &mut Context<ImagerView>) {
    v.settings_state.inputs["image-dir"].update(cx, |i, cx| i.set_value(path.clone(), w, cx));
    v.core.settings.image_dir = path;
    v.core.save_settings();
    cx.notify();
}

fn pick_directory(v: &mut ImagerView, w: &mut Window, cx: &mut Context<ImagerView>) {
    if v.settings_state.picking_folder {
        return;
    }
    let editor = v.settings_state.inputs["image-dir"].clone();
    let original = editor.read(cx).value();
    let start = storage::expand_tilde(&original);
    v.settings_state.picking_folder = true;
    cx.notify();
    let task = cx
        .background_executor()
        .spawn(async move { rfd::FileDialog::new().set_directory(start).pick_folder() });
    cx.spawn_in(w, async move |view, cx| {
        let chosen = task.await;
        let _ = cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                // 关闭窗口、切换页面、手动输入新路径后，忽略迟到的对话框结果。
                if v.settings_state.inputs.get("image-dir") != Some(&editor) {
                    return;
                }
                v.settings_state.picking_folder = false;
                if let Some(path) = chosen
                    && editor.read(cx).value() == original
                {
                    set_directory(v, path.display().to_string(), w, cx);
                }
                cx.notify();
            })
        });
    })
    .detach();
}

fn set_font(
    v: &mut ImagerView,
    font: Option<String>,
    w: &mut Window,
    cx: &mut Context<ImagerView>,
) {
    v.core.set_ui_font(font);
    v.sync_theme(cx);
    v.settings_state.font_open = false;
    v.settings_state.font_filter.clear();
    v.settings_state.inputs["font-filter"].update(cx, |i, cx| i.set_value("", w, cx));
    cx.notify();
}

fn preferences(v: &ImagerView, cx: &mut Context<ImagerView>) -> Div {
    let state = &v.settings_state;
    let settings = &v.core.settings;
    let size = settings.ui_font_size;
    let step = |id, label, delta: i8| {
        let next = size.saturating_add_signed(delta);
        button(id, label)
            .disabled(!(UI_FONT_SIZE_MIN..=UI_FONT_SIZE_MAX).contains(&next))
            .on_click(cx.listener(move |v, _, w, cx| {
                if let Some(slider) = &v.settings_state.font_slider {
                    slider.update(cx, |slider, cx| slider.set_value(f32::from(next), w, cx));
                }
                v.core.set_font_size(next);
                v.sync_theme(cx);
                cx.notify();
            }))
    };
    let directory = card(cx)
        .child(heading("图片保存目录"))
        .child(
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(state.input("image-dir", "图片保存目录")),
                )
                .child(
                    button("pick-dir", "选择目录")
                        .disabled(state.picking_folder)
                        .on_click(cx.listener(|v, _, w, cx| pick_directory(v, w, cx))),
                )
                .child(
                    button("reset-dir", "恢复默认")
                        .ghost()
                        .on_click(cx.listener(|v, _, w, cx| {
                            set_directory(v, DEFAULT_IMAGE_DIR.to_owned(), w, cx)
                        })),
                ),
        )
        .child(
            hint(format!(
                "实际路径：{}",
                storage::expand_tilde(&settings.image_dir).display()
            ))
            .truncate(),
        );
    let slider = state.font_slider.as_ref().expect("preferences slider");
    let current_theme = settings.ui_theme;
    let theme_buttons = row().children(ThemePreference::ALL.into_iter().map(|pref| {
        let id = match pref {
            ThemePreference::Light => "theme-light",
            ThemePreference::Dark => "theme-dark",
            ThemePreference::System => "theme-system",
        };
        button(id, pref.label())
            .selected(current_theme == pref)
            .on_click(cx.listener(move |v, _, w, cx| {
                v.core.set_theme(pref);
                v.sync_theme_with_window(w, cx);
                cx.notify();
            }))
    }));
    let appearance = card(cx)
        .child(heading("外观"))
        .child(field("主题模式", theme_buttons))
        .child(field(
            "界面字号",
            row()
                .child(step("font-decrease", "−", -1))
                .child(
                    div()
                        .id("font-slider")
                        .debug_selector(|| "font-slider".into())
                        .flex_1()
                        .min_w_0()
                        .child(Slider::new(slider).accessibility_label("界面字号").w_full()),
                )
                .child(step("font-increase", "+", 1))
                .child(hint(format!("{size} pt"))),
        ))
        .child(field(
            "界面字体",
            dropdown_button(
                "font-picker",
                settings
                    .ui_font
                    .as_deref()
                    .unwrap_or("自动（系统默认）")
                    .to_owned(),
                "界面字体",
            )
            .on_click(cx.listener(|v, _, w, cx| {
                let s = &mut v.settings_state;
                s.font_open = !s.font_open;
                if s.font_open {
                    s.inputs["font-filter"].focus_handle(cx).focus(w, cx);
                }
                cx.notify();
            })),
        ))
        .when(state.font_open, |d| {
            let query = state.font_filter.trim().to_lowercase();
            let fonts = v.core.font_families.as_deref().unwrap_or_default();
            let filtered = fonts
                .iter()
                .filter(|name| name.to_lowercase().contains(&query))
                .collect::<Vec<_>>();
            let list = column()
                .id("font-choices")
                .max_h(px(168.))
                .overflow_y_scroll()
                .gap(px(3.))
                .child(
                    button("font-auto", "自动（系统默认）")
                        .ghost()
                        .flex_none()
                        .selected(settings.ui_font.is_none())
                        .on_click(cx.listener(|v, _, w, cx| set_font(v, None, w, cx))),
                )
                .when(filtered.is_empty(), |d| {
                    d.child(hint(if v.core.font_families.is_some() {
                        "没有匹配的字体"
                    } else {
                        "正在加载中文字体…"
                    }))
                })
                .children(filtered.into_iter().enumerate().map(|(index, name)| {
                    let name = name.clone();
                    Button::new(("font-choice", index))
                        .debug_selector(|| "font-option".into())
                        .ghost()
                        .flex_none()
                        .label(name.clone())
                        .truncate()
                        .selected(settings.ui_font.as_ref() == Some(&name))
                        .on_click(
                            cx.listener(move |v, _, w, cx| set_font(v, Some(name.clone()), w, cx)),
                        )
                }));
            d.child(state.input("font-filter", "搜索字体")).child(list)
        });
    let current_cmd_q = settings.cmd_q_behavior;
    let cmd_q_buttons = row().children(CmdQBehavior::ALL.into_iter().map(|behavior| {
        let id = match behavior {
            CmdQBehavior::HideToTray => "cmd-q-hide",
            CmdQBehavior::Quit => "cmd-q-quit",
        };
        button(id, behavior.label())
            .selected(current_cmd_q == behavior)
            .on_click(cx.listener(move |v, _, _, cx| {
                v.core.set_cmd_q_behavior(behavior);
                cx.notify();
            }))
    }));
    let behavior_card = card(cx)
        .child(heading("应用行为"))
        .child(field("Cmd+Q 行为", cmd_q_buttons))
        .child(hint("最小化到菜单栏后可通过右上角菜单栏图标恢复窗口或退出"));
    column()
        .flex_none()
        .child(heading("偏好设置"))
        .child(directory)
        .child(appearance)
        .child(behavior_card)
}

fn fetch_error(error: &str) -> String {
    // 远端响应正文和 URL 均不可信，可能回显认证信息。只呈现固定原因和数值状态码。
    let reason = if let Some((code, _)) =
        error.strip_prefix("HTTP ").and_then(|s| s.split_once(':'))
        && code.len() == 3
        && code.bytes().all(|b| b.is_ascii_digit())
    {
        format!("HTTP {code}")
    } else if error == "请先填写 API Base URL 和 API Key" {
        error.to_owned()
    } else if error.starts_with("请求超时") {
        "请求超时，请重试".into()
    } else if error.starts_with("返回中没有模型") || error.starts_with("模型列表不是 JSON")
    {
        "供应商未返回有效的模型列表".into()
    } else {
        "请检查网络及供应商配置".into()
    };
    format!("获取模型失败：{reason}")
}

fn title_settings(v: &mut ImagerView, cx: &mut Context<ImagerView>) -> Div {
    let current = v.core.settings.title_provider_id;
    let provider = current.and_then(|id| v.core.provider(id));
    let disabled = provider.is_some_and(|p| !p.enabled);
    let none = "未启用（截取消息文字）";
    let shown = provider.map_or_else(
        || none.to_owned(),
        |p| {
            if disabled {
                format!("{}（已禁用）", p.name)
            } else {
                p.name.clone()
            }
        },
    );
    let choices = std::iter::once((None, none.to_owned()))
        .chain(
            v.core
                .providers
                .iter()
                .filter(|p| p.enabled)
                .map(|p| (Some(p.id), p.name.clone())),
        )
        .collect::<Vec<_>>();
    let weak = cx.weak_entity();
    let picker = dropdown_button("title-provider", shown, "标题供应商").dropdown_menu(
        move |mut menu, _, _| {
            for (id, label) in &choices {
                let id = *id;
                let view = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(current == id)
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |v, cx| {
                                if v.core.settings.title_provider_id == id {
                                    return;
                                }
                                v.core.settings.title_provider_id = id;
                                v.core.settings.title_model_id.clear();
                                v.core.save_settings();
                                if let Some(id) = id {
                                    v.core.fetch_models(id, ModelsPurpose::Title);
                                }
                                cx.notify();
                            });
                        }),
                );
            }
            menu.scrollable(true).max_h(px(280.))
        },
    );
    let mut models = card(cx).child(field("标题供应商", picker));
    if let Some(id) = current.filter(|_| !disabled && provider.is_some()) {
        if !v.core.title_fetch.contains_key(&id) {
            v.core.fetch_models(id, ModelsPurpose::Title);
        }
        let fetch = v.core.title_fetch.get(&id);
        let loading = matches!(fetch, Some(Fetch::Loading(_)));
        let list = match fetch {
            Some(Fetch::Done(list)) => list.clone(),
            _ => Vec::new(),
        };
        let saved = v.core.settings.title_model_id.clone();
        let caption = if saved.is_empty() {
            "请选择标题模型".to_owned()
        } else if matches!(fetch, Some(Fetch::Done(_))) && !list.contains(&saved) {
            format!("{saved}（不在最新列表中）")
        } else {
            saved.clone()
        };
        let weak = cx.weak_entity();
        let picker = dropdown_button("title-model", caption, "标题模型")
            .disabled(list.is_empty())
            .dropdown_menu(move |mut menu, _, _| {
                for item in &list {
                    let view = weak.clone();
                    let model = item.clone();
                    menu = menu.item(
                        PopupMenuItem::new(item.clone())
                            .checked(item == &saved)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |v, cx| {
                                    if v.core.settings.title_provider_id == Some(id) {
                                        v.core.settings.title_model_id = model.clone();
                                        v.core.save_settings();
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu.scrollable(true).max_h(px(280.))
            });
        models = models.child(field(
            "标题模型",
            row().child(div().min_w_0().flex_1().child(picker)).child(
                button(
                    "fetch-title",
                    if loading {
                        "拉取中…"
                    } else {
                        "拉取模型"
                    },
                )
                .disabled(loading)
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.core.fetch_models(id, ModelsPurpose::Title);
                    cx.notify();
                })),
            ),
        ));
        if let Some(Fetch::Failed(error)) = fetch {
            models = models.child(div().text_color(color(ERROR)).child(fetch_error(error)));
        }
    }
    let prompt = card(cx)
        .child(
            row().justify_between().child(heading("标题提示词")).child(
                button("reset-title", "恢复默认")
                    .ghost()
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.settings_state.textareas["title-prompt"]
                            .update(cx, |i, cx| i.set_value(DEFAULT_TITLE_PROMPT, w, cx));
                        v.core.settings.title_prompt = DEFAULT_TITLE_PROMPT.into();
                        v.core.save_settings();
                        cx.notify();
                    })),
            ),
        )
        .child(hint(if v.core.settings.title_prompt.contains("{prompt}") {
            "{prompt} 会被替换为首条消息。"
        } else {
            "提示词中没有 {prompt}，首条消息将追加到末尾。"
        }))
        .child(
            Textarea::new(&v.settings_state.textareas["title-prompt"])
                .aria_label("标题提示词")
                .h(px(180.))
                .w_full(),
        );
    column()
        .flex_none()
        .child(heading("话题标题"))
        .child(models)
        .child(prompt)
}

fn entity_list(v: &ImagerView, providers: bool, cx: &mut Context<ImagerView>) -> Div {
    let (title, add, list) = if providers {
        let add = button("add-provider", "+ 添加供应商")
            .primary()
            .on_click(cx.listener(|v, _, w, cx| {
                v.core.begin_add_provider();
                v.previous_focus = w.focused(cx);
                cx.notify();
            }));
        let list = v
            .core
            .providers
            .iter()
            .map(|p| {
                let id = p.id;
                let detail = format!(
                    "{} · {}",
                    p.kind.label(),
                    if p.enabled { "已启用" } else { "已禁用" }
                );
                Button::new(("provider", id as u64))
                    .accessibility_label(format!("{}，{detail}", p.name))
                    .ghost()
                    .w_full()
                    .flex_none()
                    .h(px(60.))
                    .selected(v.core.selected_provider == Some(id))
                    .child(
                        column()
                            .flex_1()
                            .gap(px(2.))
                            .child(heading(p.name.clone()))
                            .child(hint(detail)),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.core.selected_provider = Some(id);
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        ("供应商列表", add, list)
    } else {
        let add = button("add-assistant", "+ 新建助手")
            .primary()
            .on_click(cx.listener(|v, _, _, cx| {
                v.core.add_assistant();
                cx.notify();
            }));
        let list = v
            .core
            .assistants
            .iter()
            .map(|a| {
                let id = a.id;
                let label = if a.is_default {
                    format!("默认 · {}", a.name)
                } else {
                    a.name.clone()
                };
                let selector = if a.is_default {
                    "default-assistant"
                } else {
                    "custom-assistant"
                };
                Button::new(("assistant", id as u64))
                    .debug_selector(move || selector.into())
                    .ghost()
                    .w_full()
                    .flex_none()
                    .label(label)
                    .truncate()
                    .selected(v.core.settings_assistant == Some(id))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.core.settings_assistant = Some(id);
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        ("助手列表", add, list)
    };
    column()
        .w(px(202.))
        .flex_none()
        .h_full()
        .px(px(12.))
        .py(px(18.))
        .bg(surface(CHAT_BG, cx))
        .border_r_1()
        .border_color(color(BORDER_LIGHT))
        .child(heading(title))
        .child(add.w_full())
        .child(
            column()
                .id(if providers {
                    "provider-list"
                } else {
                    "assistant-list"
                })
                .flex_1()
                .min_h_0()
                .gap(px(4.))
                .overflow_y_scroll()
                .children(list),
        )
}

fn assistant_detail(v: &ImagerView, cx: &mut Context<ImagerView>) -> Div {
    let state = &v.settings_state;
    let Some(a) = v
        .core
        .assistants
        .iter()
        .find(|a| Some(a.id) == state.editing_assistant)
    else {
        return hint("选择或新建一个助手");
    };
    let id = a.id;
    column()
        .flex_none()
        .child(
            row()
                .justify_between()
                .child(heading(if a.is_default {
                    "默认助手"
                } else {
                    "助手详情"
                }))
                .when(!a.is_default, |d| {
                    d.child(
                        button("delete-assistant", "删除助手")
                            .danger()
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.open_confirm(Confirm::DeleteAssistant(id), cx)
                            })),
                    )
                }),
        )
        .child(
            card(cx)
                .child(heading("名称"))
                .child(state.input("assistant-name", "助手名称"))
                .when(
                    state.inputs["assistant-name"]
                        .read(cx)
                        .value()
                        .trim()
                        .is_empty(),
                    |d| d.child(div().text_color(color(ERROR)).child("请填写助手名称")),
                )
                .child(heading("系统提示词"))
                .child(
                    Textarea::new(&state.textareas["system-prompt"])
                        .aria_label("系统提示词")
                        .h(px(200.))
                        .w_full(),
                ),
        )
        .child({
            let current_effort = a.reasoning_effort.clone();
            let effort_buttons = row().children(
                [
                    (None, "reasoning-none", "默认"),
                    (Some("low"), "reasoning-low", "low"),
                    (Some("medium"), "reasoning-medium", "medium"),
                    (Some("high"), "reasoning-high", "high"),
                ]
                .into_iter()
                .map(|(val, btn_id, label)| {
                    let selected = current_effort.as_deref() == val;
                    button(btn_id, label)
                        .selected(selected)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if let Some(a) = v.core.assistants.iter_mut().find(|a| a.id == id) {
                                a.reasoning_effort = val.map(String::from);
                                v.core.save_assistant(id);
                                cx.notify();
                            }
                        }))
                }),
            );
            card(cx)
                .child(heading("模型参数"))
                .child(field(
                    "温度",
                    div()
                        .debug_selector(|| "assistant-temperature".into())
                        .child(state.input("assistant-temperature", "温度")),
                ))
                .child(field(
                    "最大输出",
                    div()
                        .debug_selector(|| "assistant-max-tokens".into())
                        .child(state.input("assistant-max-tokens", "最大输出 Token")),
                ))
                .child(field(
                    "历史轮数",
                    div()
                        .debug_selector(|| "assistant-history-limit".into())
                        .child(state.input("assistant-history-limit", "历史携带轮数")),
                ))
                .child(field("推理强度", effort_buttons))
                .when_some(state.assistant_param_error.as_ref(), |d, err| {
                    d.child(div().text_color(color(ERROR)).child(err.clone()))
                })
        })
}

fn provider_fields(
    v: &ImagerView,
    id: Option<i64>,
    kind: ProviderKind,
    cx: &mut Context<ImagerView>,
) -> Div {
    let state = &v.settings_state;
    let (name, url, key, openai, openai_chat, claude) = if id.is_some() {
        (
            "provider-name",
            "provider-url",
            "provider-key",
            "provider-openai",
            "provider-openai-chat",
            "provider-claude",
        )
    } else {
        (
            "new-name",
            "new-url",
            "new-key",
            "new-openai",
            "new-openai-chat",
            "new-claude",
        )
    };
    let kinds = row().children(ProviderKind::ALL.into_iter().map(|target| {
        let btn_id = match target {
            ProviderKind::OpenAI => openai,
            ProviderKind::OpenAIChat => openai_chat,
            ProviderKind::Anthropic => claude,
        };
        button(btn_id, target.label())
            .selected(kind == target)
            .on_click(cx.listener(move |v, _, _, cx| {
                if let Some(id) = id {
                    if let Some(p) = v.core.providers.iter_mut().find(|p| p.id == id) {
                        p.kind = target;
                        v.core.title_fetch.remove(&id);
                        v.core.save_provider(id);
                    }
                } else if let Some(draft) = &mut v.core.new_provider {
                    draft.kind = target;
                }
                cx.notify();
            }))
    }));
    column()
        .flex_none()
        .child(field("名称 *", state.input(name, "供应商名称")))
        .when(
            id.is_some() && state.inputs[name].read(cx).value().trim().is_empty(),
            |d| d.child(div().text_color(color(ERROR)).child("请填写供应商名称")),
        )
        .child(field("类型", kinds))
        .child(field("API URL", state.input(url, "API Base URL")))
        .child(field(
            "API Key",
            row()
                .child(div().flex_1().min_w_0().child(state.input(key, "API Key")))
                .when(id.is_some(), |d| {
                    d.child(
                        icon_button(
                            "show-key",
                            if v.core.show_key {
                                IconName::EyeOff
                            } else {
                                IconName::Eye
                            },
                            if v.core.show_key {
                                "隐藏密钥"
                            } else {
                                "显示密钥"
                            },
                            cx,
                        )
                        .debug_selector(|| "show-key".into())
                        .on_click(cx.listener(|v, _, w, cx| {
                            v.core.show_key = !v.core.show_key;
                            v.settings_state.inputs["provider-key"]
                                .update(cx, |i, cx| i.set_masked(!v.core.show_key, w, cx));
                            cx.notify();
                        })),
                    )
                }),
        ))
}

fn provider_detail(v: &ImagerView, cx: &mut Context<ImagerView>) -> Div {
    let Some(p) = v.core.selected_provider.and_then(|id| v.core.provider(id)) else {
        return hint("选择或添加一个供应商");
    };
    let id = p.id;
    let saved = v
        .core
        .models
        .get(&id)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let header = row()
        .child(heading("供应商详情").flex_1())
        .child(
            div().debug_selector(|| "provider-enabled".into()).child(
                Switch::new("provider-enabled")
                    .checked(p.enabled)
                    .label(if p.enabled { "已启用" } else { "已禁用" })
                    .on_click(cx.listener(move |v, enabled: &bool, _, cx| {
                        if let Some(p) = v.core.providers.iter_mut().find(|p| p.id == id) {
                            p.enabled = *enabled;
                            v.core.save_provider(id);
                            cx.notify();
                        }
                    })),
            ),
        )
        .child(button("delete-provider", "删除供应商").danger().on_click(
            cx.listener(move |v, _, _, cx| v.open_confirm(Confirm::DeleteProvider(id), cx)),
        ));
    let connection = card(cx)
        .child(provider_fields(v, Some(id), p.kind, cx))
        .when(!p.base_url.trim().is_empty(), |d| {
            let endpoints: &[(&str, &str)] = match p.kind {
                ProviderKind::OpenAI => &[("生图", "/images/generations"), ("聊天", "/responses")],
                ProviderKind::OpenAIChat => &[
                    ("生图", "/images/generations"),
                    ("聊天", "/chat/completions"),
                ],
                ProviderKind::Anthropic => &[("聊天", "/messages")],
            };
            d.children(endpoints.iter().map(|(name, path)| {
                hint(format!("{name}  {}", api::join_url(&p.base_url, path))).whitespace_normal()
            }))
        });
    let models = card(cx)
        .child(
            row()
                .justify_between()
                .child(heading(format!("已保留模型 · {}", saved.len())))
                .child(
                    button("choose-models", "选择模型")
                        .primary()
                        .on_click(cx.listener(move |v, _, w, cx| {
                            v.previous_focus = w.focused(cx);
                            v.core.open_models_dialog(id);
                            cx.notify();
                        })),
                ),
        )
        .when(saved.is_empty(), |d| d.child(hint("尚未保留模型")))
        .children(saved.iter().enumerate().map(|(index, model)| {
            let model = model.clone();
            row()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .child(model.clone()),
                )
                .child(
                    icon_button(("remove-model", index), IconName::Minus, "移除模型", cx)
                        .debug_selector(move || format!("remove-model-{index}"))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if let Some(saved) = v.core.models.get(&id) {
                                let keep = saved.iter().filter(|m| **m != model).cloned().collect();
                                v.core.set_models(id, keep);
                                cx.notify();
                            }
                        })),
                )
        }));
    column()
        .flex_none()
        .child(header)
        .child(connection)
        .child(models)
}

fn close_dialog(v: &mut ImagerView, w: &mut Window, cx: &mut Context<ImagerView>) {
    v.core.close_models_dialog();
    v.core.new_provider = None;
    let state = &mut v.settings_state;
    state.model_search = None;
    state.models_provider = None;
    state.provider_dialog = false;
    state.provider_error = None;
    state.inputs.retain(|key, _| !key.starts_with("new-"));
    if let Some(focus) = v.previous_focus.take() {
        focus.focus(w, cx);
    }
    cx.notify();
}

fn submit_provider(v: &mut ImagerView, w: &mut Window, cx: &mut Context<ImagerView>) {
    let Some(mut draft) = v.core.new_provider.take() else {
        return;
    };
    let inputs = &v.settings_state.inputs;
    draft.name = inputs["new-name"].read(cx).value().to_string();
    draft.base_url = inputs["new-url"].read(cx).value().to_string();
    draft.api_key = inputs["new-key"].read(cx).value().to_string();
    match v.core.add_provider(&draft) {
        Ok(()) => close_dialog(v, w, cx),
        Err(error) => {
            v.core.new_provider = Some(draft);
            v.settings_state.provider_error = Some(error);
            inputs["new-name"].focus_handle(cx).focus(w, cx);
            cx.notify();
        }
    }
}

fn matching<'a>(models: &'a [String], query: &str) -> impl Iterator<Item = &'a String> + use<'a> {
    let terms = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    models.iter().filter(move |name| {
        if terms.is_empty() {
            return true;
        }
        let name = name.to_lowercase();
        terms.iter().all(|term| name.contains(term))
    })
}

fn save_models(v: &mut ImagerView, id: i64, w: &mut Window, cx: &mut Context<ImagerView>) {
    let Some(Fetch::Done(list)) = v.core.provider_fetch.get(&id) else {
        return;
    };
    let Some(selected) = v.core.fetch_selection.get(&id) else {
        return;
    };
    // 顺序采用本次远端列表，末尾保留本次未返回的已选模型。
    let mut seen = HashSet::new();
    let chosen = list
        .iter()
        .chain(v.core.models.get(&id).into_iter().flatten())
        .filter(|m| selected.contains(*m) && seen.insert(*m))
        .cloned()
        .collect();
    v.core.set_models(id, chosen);
    close_dialog(v, w, cx);
}

fn models_body(v: &mut ImagerView, id: i64, w: &mut Window, cx: &mut Context<ImagerView>) -> Div {
    let cancel = button("cancel-settings", "取消")
        .ghost()
        .on_click(cx.listener(|v, _, w, cx| close_dialog(v, w, cx)));
    let state = &mut v.settings_state;
    if state.models_provider != Some(id) {
        state.models_provider = Some(id);
        state.model_search = None;
        v.modal_focus.focus(w, cx);
    }
    let Some(Fetch::Done(list)) = v.core.provider_fetch.get(&id) else {
        let mut actions = row().justify_end().child(cancel);
        let status = match v.core.provider_fetch.get(&id) {
            Some(Fetch::Failed(error)) => {
                actions = actions.child(button("retry-models", "重试").primary().on_click(
                    cx.listener(move |v, _, _, cx| {
                        v.core.fetch_models(id, ModelsPurpose::Provider);
                        cx.notify();
                    }),
                ));
                div().text_color(color(ERROR)).child(fetch_error(error))
            }
            _ => hint("正在获取模型列表…"),
        };
        return column()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(status),
            )
            .child(actions);
    };
    let search = state.model_search.get_or_insert_with(|| {
        let search =
            cx.new(|cx| InputState::new(w, cx).placeholder("筛选模型，空格分隔多个关键字"));
        cx.subscribe(&search, move |v, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && v.settings_state.model_search.as_ref() == Some(&input)
            {
                v.core
                    .model_filter
                    .insert(id, input.read(cx).value().to_string());
                cx.notify();
            }
        })
        .detach();
        search.focus_handle(cx).focus(w, cx);
        search
    });
    let query = search.read(cx).value();
    let visible = matching(list, &query).collect::<Vec<_>>();
    let selected = v.core.fetch_selection.entry(id).or_insert_with(|| {
        v.core
            .models
            .get(&id)
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    });
    let in_list_selected = list
        .iter()
        .filter(|m| selected.contains(m.as_str()))
        .count();
    let extra_selected = selected.len().saturating_sub(in_list_selected);
    let summary = if extra_selected > 0 {
        format!(
            "显示 {} / 共 {} 个模型，已选 {} (列表 {}，保留 {})",
            visible.len(),
            list.len(),
            selected.len(),
            in_list_selected,
            extra_selected
        )
    } else {
        format!(
            "显示 {} / 共 {} 个模型，已选 {}",
            visible.len(),
            list.len(),
            selected.len()
        )
    };
    let rows = column()
        .id("model-options")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .border_1()
        .border_color(color(BORDER))
        .rounded(px(CONTROL_RADIUS))
        .p(px(10.))
        .when(visible.is_empty(), |d| d.child(hint("没有匹配的模型")))
        .children(visible.into_iter().enumerate().map(|(index, model)| {
            let model = model.clone();
            Checkbox::new(("model", index))
                .when(index == 0, |c| c.debug_selector(|| "model-first".into()))
                .flex_none()
                .label(model.clone())
                .checked(selected.contains(&model))
                .on_click(cx.listener(move |v, on: &bool, _, cx| {
                    if let Some(selection) = v.core.fetch_selection.get_mut(&id) {
                        if *on {
                            selection.insert(model.clone());
                        } else {
                            selection.remove(&model);
                        }
                        cx.notify();
                    }
                }))
        }));
    let bulk = |key, label, select| {
        button(key, label).on_click(cx.listener(move |v, _, _, cx| {
            if let Some(Fetch::Done(list)) = v.core.provider_fetch.get(&id)
                && let Some(selection) = v.core.fetch_selection.get_mut(&id)
            {
                let query = v.core.model_filter.get(&id).map_or("", String::as_str);
                for name in matching(list, query) {
                    if select {
                        selection.insert(name.clone());
                    } else {
                        selection.remove(name);
                    }
                }
                cx.notify();
            }
        }))
    };
    column()
        .flex_1()
        .min_h_0()
        .child(
            Styled::h(
                Input::new(search).small().aria_label("筛选模型"),
                px(CONTROL_HEIGHT),
            )
            .py_0(),
        )
        .child(hint(summary))
        .child(rows)
        .child(
            row()
                .child(bulk("select-matching", "全选", true))
                .child(bulk("clear-matching", "清空", false))
                .child(div().flex_1())
                .child(cancel)
                .child(
                    button("save-models", "保存所选")
                        .primary()
                        .on_click(cx.listener(move |v, _, w, cx| save_models(v, id, w, cx))),
                ),
        )
}

/// 壳层每帧调用，包括离开设置页后，离开时清理隐藏的表单和弹窗。
pub fn render_modals(
    v: &mut ImagerView,
    window: &mut Window,
    cx: &mut Context<ImagerView>,
) -> Option<AnyElement> {
    if v.core.page != Page::Settings || v.core.settings_tab != SettingsTab::Providers {
        if v.core.new_provider.is_some() || v.core.models_dialog.is_some() {
            close_dialog(v, window, cx);
        }
        if v.core.page != Page::Settings && v.settings_state.last_tab.is_some() {
            v.settings_state = Default::default();
            v.core.show_key = false;
        }
        return None;
    }
    let (title, body, models) = if let Some(draft) = &v.core.new_provider {
        let s = &mut v.settings_state;
        if !s.provider_dialog {
            s.provider_dialog = true;
            s.bind("new-name", &draft.name, window, cx);
            s.bind("new-url", &draft.base_url, window, cx);
            s.bind("new-key", &draft.api_key, window, cx);
            s.inputs["new-name"].focus_handle(cx).focus(window, cx);
        }
        let body = column()
            .child(provider_fields(v, None, draft.kind, cx))
            .children(
                v.settings_state
                    .provider_error
                    .as_ref()
                    .map(|error| div().text_color(color(ERROR)).child(error.clone())),
            )
            .child(
                row()
                    .justify_end()
                    .child(
                        button("cancel-settings", "取消")
                            .ghost()
                            .on_click(cx.listener(|v, _, w, cx| close_dialog(v, w, cx))),
                    )
                    .child(
                        button("submit-provider", "添加")
                            .primary()
                            .on_click(cx.listener(|v, _, w, cx| submit_provider(v, w, cx))),
                    ),
            );
        ("添加供应商".to_owned(), body, false)
    } else {
        let id = v.core.models_dialog?;
        let Some(provider) = v.core.provider(id) else {
            close_dialog(v, window, cx);
            return None;
        };
        (
            format!("选择模型 · {}", provider.name),
            models_body(v, id, window, cx),
            true,
        )
    };
    let panel = column()
        .id("settings-dialog")
        .debug_selector(|| "settings-dialog".into())
        .w(px(if models { 560. } else { 460. }))
        .max_w(window.viewport_size().width * 0.9)
        .max_h(window.viewport_size().height * 0.9)
        .when(models, |d| {
            let max_h = window.viewport_size().height * 0.9;
            let h = match v
                .core
                .models_dialog
                .and_then(|id| v.core.provider_fetch.get(&id))
            {
                Some(Fetch::Done(list)) => {
                    let target = px(260. + list.len() as f32 * 44.);
                    if target < max_h { target } else { max_h }
                }
                _ => px(240.),
            };
            d.h(h)
        })
        .p(px(20.))
        .rounded(px(CARD_RADIUS))
        .shadow_lg()
        .bg(surface(CHAT_BG, cx))
        .role(gpui::Role::Dialog)
        .aria_label(title.clone())
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, w, cx| {
            if e.keystroke.key == "escape" {
                close_dialog(v, w, cx);
                cx.stop_propagation();
            }
        }))
        .child(heading(title).flex_none())
        .child(body)
        .focus_trap("settings-trap", &v.modal_focus);
    Some(
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(gpui::rgba(0x00000044))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|v, _, w, cx| close_dialog(v, w, cx)),
            )
            .child(panel)
            .into_any_element(),
    )
}
#[cfg(test)]
mod tests {
    // gpui-migration-and-groups AC-006 / BN-004. No upstream credentials or network.
    use super::*;
    use crate::core::{Fetch, Page};
    use crate::db::{DEFAULT_IMAGE_DIR, Db, ProviderKind};
    use crate::title::DEFAULT_TITLE_PROMPT;
    use gpui::{EntityInputHandler, TestAppContext, VisualTestContext, size};
    use gpui_component::ActiveTheme;

    fn fixture(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<ImagerView>, VisualTestContext) {
        cx.update(gpui_component::init);
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = Db::open(&dir.path().join("settings.db")).unwrap();
        let mut view = None;
        let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let app = cx.new(|cx| {
                let mut v = ImagerView::new(db, None, window, cx);
                v.core.page = Page::Settings;
                v.core.font_families = Some(Vec::new());
                v
            });
            view = Some(app.clone());
            gpui_component::Root::new(app, window, cx)
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        settle(&mut visual);
        (dir, view.unwrap(), visual)
    }

    fn settle(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|w, cx| w.draw(cx).clear(cx));
        cx.run_until_parked();
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        assert!(
            bounds.left() >= px(0.)
                && bounds.right() <= px(900.)
                && bounds.top() >= px(0.)
                && bounds.bottom() <= px(600.),
            "{selector}: {bounds:?}"
        );
        cx.simulate_click(bounds.center(), Default::default());
        settle(cx);
    }

    fn edit(view: &Entity<ImagerView>, field: &str, text: &str, cx: &mut VisualTestContext) {
        cx.update(|w, cx| {
            let state = &view.read(cx).settings_state;
            if let Some(input) = state.inputs.get(field).cloned() {
                input.update(cx, |i, cx| {
                    i.focus(w, cx);
                    i.replace_text_in_range(Some(0..i.value().encode_utf16().count()), text, w, cx);
                });
            } else {
                state.textareas[field].clone().update(cx, |i, cx| {
                    i.focus(w, cx);
                    i.replace_text_in_range(Some(0..i.value().encode_utf16().count()), text, w, cx);
                });
            }
        });
        settle(cx);
    }

    #[test]
    fn keyword_filter_is_conjunctive_and_case_insensitive() {
        let list = ["GPT-4o-mini", "GPT-image", "mini"].map(String::from);
        assert_eq!(matching(&list, "   ").count(), 3);
        assert_eq!(
            matching(&list, " Mini  gPt ").collect::<Vec<_>>(),
            [&list[0]]
        );
        assert_eq!(matching(&list, "image mini").count(), 0);
    }

    #[test]
    fn model_error_does_not_echo_remote_response() {
        assert_eq!(
            fetch_error("HTTP 401: untrusted response"),
            "获取模型失败：HTTP 401"
        );
        assert!(!fetch_error("网络错误：untrusted response").contains("untrusted"));
    }

    // Root 在绘制后将虚拟系统字体解析为具体字体名，无头平台只有一个替代字体。
    fn system_family(cx: &gpui::App) -> gpui::SharedString {
        let system = cx.text_system();
        system
            .get_font_for_id(system.resolve_font(&gpui::font(SYSTEM_FONT)))
            .map_or_else(|| SYSTEM_FONT.into(), |font| font.family)
    }

    // gpui-migration-and-groups AC-010 / BN-009：更改字号时整列重新居中，短标签不能单独居中。
    #[gpui::test]
    fn navigation_labels_share_one_centered_column(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        let mut previous_width = px(0.);
        for size in UI_FONT_SIZE_MIN..=UI_FONT_SIZE_MAX {
            view.update(&mut cx, |v, cx| {
                v.core.set_font_size(size);
                cx.notify();
            });
            settle(&mut cx);
            let column = cx.debug_bounds("settings-preferences-label").unwrap();
            assert!(column.size.width > previous_width);
            previous_width = column.size.width;
            for ((_, id, _), selector) in TABS.into_iter().zip([
                "settings-preferences-label",
                "settings-title-label",
                "settings-providers-label",
                "settings-assistants-label",
            ]) {
                let row = cx.debug_bounds(id).unwrap();
                let label = cx.debug_bounds(selector).unwrap();
                assert_eq!(row.size.height, px(32.));
                assert_eq!(label.left(), column.left(), "{id} at {size}pt");
                assert!(label.right() <= column.right() && column.right() < row.right());
                assert!((column.center().x - row.center().x).abs() <= px(2.));
                assert!((label.center().y - row.center().y).abs() <= px(2.));
            }
        }
    }

    #[gpui::test]
    fn navigation_preferences_and_title_restore(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        for (selector, tab) in [
            ("settings-title", SettingsTab::Title),
            ("settings-assistants", SettingsTab::Assistants),
            ("settings-providers", SettingsTab::Providers),
            ("settings-preferences", SettingsTab::Preferences),
        ] {
            click(&mut cx, selector);
            assert_eq!(view.read_with(&cx, |v, _| v.core.settings_tab), tab);
        }
        let family = view.update(&mut cx, |v, cx| {
            let name = cx
                .text_system()
                .all_font_names()
                .into_iter()
                .next()
                .unwrap_or_else(|| "测试字体".into());
            v.core.font_families = Some(vec![name.clone()]);
            cx.notify();
            name
        });
        settle(&mut cx);
        edit(&view, "image-dir", "~/pictures", &mut cx);
        cx.simulate_keystrokes("enter");
        settle(&mut cx);
        view.read_with(&cx, |v, _| {
            assert_eq!(v.core.db.load_settings().unwrap().image_dir, "~/pictures")
        });
        click(&mut cx, "reset-dir");
        click(&mut cx, "font-increase");
        click(&mut cx, "font-picker");
        edit(&view, "font-filter", "no such font", &mut cx);
        assert!(cx.debug_bounds("font-option").is_none());
        edit(&view, "font-filter", "", &mut cx);
        click(&mut cx, "font-option");
        view.read_with(&cx, |v, cx| {
            let saved = v.core.db.load_settings().unwrap();
            assert_eq!(saved.image_dir, DEFAULT_IMAGE_DIR);
            assert_eq!(saved.ui_font_size, crate::db::DEFAULT_UI_FONT_SIZE + 1);
            assert_eq!(cx.theme().font_size, px(f32::from(saved.ui_font_size)));
            assert_eq!(saved.ui_font.as_ref(), Some(&family));
            let expected = if cx.text_system().all_font_names().contains(&family) {
                gpui::SharedString::from(family.clone())
            } else {
                system_family(cx)
            };
            assert_eq!(cx.theme().font_family, expected);
        });
        click(&mut cx, "font-picker");
        click(&mut cx, "font-auto");
        view.read_with(&cx, |v, cx| {
            assert_eq!(cx.theme().font_family, system_family(cx));
            assert!(v.core.db.load_settings().unwrap().ui_font.is_none());
        });
        click(&mut cx, "settings-title");
        edit(&view, "title-prompt", "摘要\n{prompt}", &mut cx);
        view.read_with(&cx, |v, _| {
            assert_eq!(
                v.core.db.load_settings().unwrap().title_prompt,
                "摘要\n{prompt}"
            )
        });
        click(&mut cx, "reset-title");
        view.read_with(&cx, |v, cx| {
            assert_eq!(v.core.settings.title_prompt, DEFAULT_TITLE_PROMPT);
            assert_eq!(
                v.core.db.load_settings().unwrap().title_prompt,
                DEFAULT_TITLE_PROMPT
            );
            assert_eq!(
                v.settings_state.textareas["title-prompt"].read(cx).value(),
                DEFAULT_TITLE_PROMPT
            );
        });
    }

    #[gpui::test]
    fn slider_pointer_and_keyboard_persist_bounds(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        click(&mut cx, "settings-preferences");
        click(&mut cx, "font-slider");
        for (key, size) in [("", 15), ("end", 18), ("home", 12)] {
            if !key.is_empty() {
                cx.simulate_keystrokes(key);
                settle(&mut cx);
            }
            view.read_with(&cx, |v, cx| {
                assert_eq!(v.core.db.load_settings().unwrap().ui_font_size, size);
                assert_eq!(cx.theme().font_size, px(f32::from(size)));
            });
        }
    }

    #[gpui::test]
    fn title_provider_fetch_selection_and_disable(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        let id = view.update(&mut cx, |v, cx| {
            let id = v
                .core
                .db
                .add_provider("offline", "", "", ProviderKind::OpenAI)
                .unwrap();
            let disabled = v
                .core
                .db
                .add_provider("disabled", "", "", ProviderKind::OpenAI)
                .unwrap();
            v.core.reload_providers();
            v.core
                .providers
                .iter_mut()
                .find(|p| p.id == disabled)
                .unwrap()
                .enabled = false;
            v.core.save_provider(disabled);
            cx.notify();
            id
        });
        click(&mut cx, "settings-title");
        click(&mut cx, "title-provider");
        cx.simulate_keystrokes("up enter");
        settle(&mut cx);
        view.update(&mut cx, |v, cx| {
            assert_eq!(
                v.core.db.load_settings().unwrap().title_provider_id,
                Some(id)
            );
            assert!(matches!(v.core.title_fetch[&id], Fetch::Failed(_)));
            v.core
                .title_fetch
                .insert(id, Fetch::Done(vec!["text".to_owned()]));
            cx.notify();
        });
        settle(&mut cx);
        click(&mut cx, "title-model");
        cx.simulate_keystrokes("down enter");
        settle(&mut cx);
        view.read_with(&cx, |v, _| {
            assert_eq!(v.core.db.load_settings().unwrap().title_model_id, "text")
        });
        click(&mut cx, "title-provider");
        cx.simulate_keystrokes("down enter");
        settle(&mut cx);
        view.read_with(&cx, |v, _| {
            let settings = v.core.db.load_settings().unwrap();
            assert!(settings.title_provider_id.is_none());
            assert!(settings.title_model_id.is_empty());
        });
    }

    #[gpui::test]
    fn provider_dialog_validates_and_rebinds_details(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        click(&mut cx, "add-provider");
        cx.simulate_input("   ");
        click(&mut cx, "submit-provider");
        view.read_with(&cx, |v, _| {
            assert!(v.settings_state.provider_error.is_some());
            assert!(v.core.db.list_providers().unwrap().is_empty());
        });
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        view.read_with(&cx, |v, _| assert!(v.core.new_provider.is_none()));
        click(&mut cx, "add-provider");
        cx.simulate_input("first");
        click(&mut cx, "new-claude");
        edit(&view, "new-key", "offline-placeholder", &mut cx);
        click(&mut cx, "submit-provider");
        view.read_with(&cx, |v, _| {
            assert!(v.core.db.list_providers().unwrap()[0].api_key == "offline-placeholder");
        });
        edit(&view, "provider-key", "edited-placeholder", &mut cx);
        edit(&view, "provider-name", "one", &mut cx);
        edit(&view, "provider-url", "https://example.invalid/v1", &mut cx);
        click(&mut cx, "show-key");
        view.read_with(&cx, |v, _| {
            let providers = v.core.db.list_providers().unwrap();
            assert_eq!(providers[0].kind, ProviderKind::Anthropic);
            assert_eq!(providers[0].name, "one");
            assert_eq!(providers[0].base_url, "https://example.invalid/v1");
            assert!(providers[0].api_key == "edited-placeholder");
            assert!(v.core.show_key);
        });
        click(&mut cx, "add-provider");
        cx.simulate_input("second");
        cx.simulate_keystrokes("enter");
        settle(&mut cx);
        view.read_with(&cx, |v, cx| {
            assert!(!v.core.show_key);
            assert_eq!(v.core.providers.len(), 2);
            assert_eq!(v.core.selected_provider, Some(v.core.providers[1].id));
            assert_eq!(
                v.settings_state.inputs["provider-name"].read(cx).value(),
                "second"
            );
            assert_eq!(v.settings_state.inputs["provider-url"].read(cx).value(), "");
        });
        click(&mut cx, "delete-provider");
        click(&mut cx, "confirm-delete");
        view.read_with(&cx, |v, cx| {
            assert_eq!(
                v.settings_state.inputs["provider-name"].read(cx).value(),
                "one"
            );
            assert_eq!(v.core.providers.len(), 1);
        });
    }

    #[gpui::test]
    fn filtered_selection_commit_cancel_and_escape(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        let id = view.update(&mut cx, |v, cx| {
            let id = v
                .core
                .db
                .add_provider("offline", "", "", ProviderKind::OpenAI)
                .unwrap();
            v.core.reload_providers();
            v.core.selected_provider = Some(id);
            v.core
                .set_models(id, vec!["other".into(), "retired".into()]);
            cx.notify();
            id
        });
        settle(&mut cx);
        for action in ["cancel-settings", "escape", "save-models"] {
            click(&mut cx, "choose-models");
            click(&mut cx, "retry-models");
            view.update(&mut cx, |v, cx| {
                assert!(matches!(v.core.provider_fetch[&id], Fetch::Failed(_)));
                let models = ["GPT-mini", "gpt-4-mini", "gpt", "other"];
                v.core
                    .provider_fetch
                    .insert(id, Fetch::Done(models.map(String::from).to_vec()));
                v.core
                    .fetch_selection
                    .insert(id, v.core.models[&id].iter().cloned().collect());
                cx.notify();
            });
            settle(&mut cx);
            cx.simulate_input(" miNI  gPt ");
            settle(&mut cx);
            click(&mut cx, "model-first");
            view.read_with(&cx, |v, _| {
                assert!(v.core.fetch_selection[&id].contains("GPT-mini"))
            });
            click(&mut cx, "select-matching");
            view.read_with(&cx, |v, _| {
                let selection = &v.core.fetch_selection[&id];
                assert_eq!(selection.len(), 4);
                assert!(!selection.contains("gpt"));
            });
            click(&mut cx, "clear-matching");
            view.read_with(&cx, |v, _| {
                let selection = &v.core.fetch_selection[&id];
                assert_eq!(selection.len(), 2);
                assert!(selection.contains("other") && selection.contains("retired"));
            });
            click(&mut cx, "select-matching");
            if action == "escape" {
                cx.update(|w, cx| {
                    view.read(cx)
                        .settings_state
                        .model_search
                        .as_ref()
                        .unwrap()
                        .focus_handle(cx)
                        .focus(w, cx);
                });
                settle(&mut cx);
                cx.simulate_keystrokes("escape");
                settle(&mut cx);
            } else {
                click(&mut cx, action);
            }
            view.read_with(&cx, |v, _| {
                assert!(v.core.models_dialog.is_none());
                assert!(v.settings_state.model_search.is_none());
                assert!(!v.core.fetch_selection.contains_key(&id));
                let saved = v.core.db.provider_models(id).unwrap();
                if action == "save-models" {
                    assert_eq!(saved, ["GPT-mini", "gpt-4-mini", "other", "retired"]);
                } else {
                    assert_eq!(saved, ["other", "retired"]);
                }
            });
        }
    }

    #[gpui::test]
    fn assistant_edit_is_isolated_and_default_is_protected(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        click(&mut cx, "settings-assistants");
        click(&mut cx, "default-assistant");
        assert!(cx.debug_bounds("delete-assistant").is_none());
        click(&mut cx, "add-assistant");
        edit(&view, "assistant-name", "Editor", &mut cx);
        edit(&view, "system-prompt", "第一行\n第二行", &mut cx);
        click(&mut cx, "default-assistant");
        view.read_with(&cx, |v, cx| {
            let saved = v.core.db.list_assistants().unwrap();
            assert!(saved[0].is_default);
            assert_eq!(saved[1].name, "Editor");
            assert_eq!(saved[1].system_prompt, "第一行\n第二行");
            assert_eq!(
                v.settings_state.inputs["assistant-name"]
                    .read(cx)
                    .value()
                    .as_ref(),
                saved[0].name
            );
            assert_eq!(
                v.settings_state.textareas["system-prompt"]
                    .read(cx)
                    .value()
                    .as_ref(),
                saved[0].system_prompt
            );
        });
        click(&mut cx, "custom-assistant");
        click(&mut cx, "delete-assistant");
        view.read_with(&cx, |v, _| {
            assert!(matches!(
                v.core.confirm,
                Some(crate::core::Confirm::DeleteAssistant(_))
            ))
        });
        click(&mut cx, "confirm-delete");
        view.read_with(&cx, |v, _| {
            assert_eq!(v.core.db.list_assistants().unwrap().len(), 1)
        });
    }
}
