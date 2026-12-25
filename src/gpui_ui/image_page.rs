//! 生图工作区。选择、请求和草稿归 Core，编辑器与当前话题的缩略图归页面。
use super::{GroupScope, ImagerView, sidebar_groups, theme::*};
use crate::core::{Page, SIZES, SettingsTab};
use crate::db::{ImageMode, ImageRecord, Message, Role, Status};
use gpui::{
    AnyElement, Div, Entity, Focusable, RenderImage, ScrollHandle, SharedString, Window, div, img,
    prelude::*, px, relative,
};
use gpui_component::{
    Disableable, IconName, IndexPath, Selectable, Sizable,
    button::{Button, ButtonVariants},
    input::{Enter, Input, InputEvent, InputState, Textarea, TextareaState},
    select::{Select, SelectEvent, SelectItem, SelectState},
    spinner::Spinner,
    tooltip::Tooltip,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

const THUMB_SIDE: u32 = 1024;
const RESPONSE_LIMIT: usize = 20_000;

pub enum ImageResource {
    Loading,
    Ready(Arc<RenderImage>),
    Failed(String),
}

#[derive(Clone, PartialEq)]
struct ModelChoice {
    key: (i64, String),
    provider: String,
}

impl SelectItem for ModelChoice {
    type Value = (i64, String);

    fn title(&self) -> SharedString {
        format!("{} ({})", self.key.1, self.provider).into()
    }

    fn value(&self) -> &Self::Value {
        &self.key
    }
}

#[derive(Default)]
pub struct ImagePageState {
    pub images: HashMap<String, ImageResource>,
    pub message_scroll: ScrollHandle,
    pub width_input: Option<Entity<InputState>>,
    pub height_input: Option<Entity<InputState>>,
    pub size_revision: Option<(String, String)>,
    pub editing_message: Option<(i64, Entity<TextareaState>)>,
    model_choices: Vec<ModelChoice>,
    model_select: Option<Entity<SelectState<Vec<ModelChoice>>>>,
    topic: Option<i64>,
    last_message: Option<(i64, Status)>,
    reduced: HashSet<String>,
    decoding: usize,
}

pub fn render(
    view: &mut ImagerView,
    window: &mut Window,
    cx: &mut Context<ImagerView>,
) -> AnyElement {
    let state = &mut view.image_state;
    if state.topic != view.core.current_topic {
        state.topic = view.core.current_topic;
        state.size_revision = None;
        state.last_message = None;
        state.editing_message = None;
        let preview = view
            .viewer
            .as_ref()
            .and_then(|viewer| viewer.image.as_ref());
        for (_, resource) in state.images.drain() {
            if let ImageResource::Ready(image) = resource
                && !preview.is_some_and(|current| Arc::ptr_eq(current, &image))
            {
                cx.drop_image(image, Some(window));
            }
        }
        state.reduced.clear();
    }
    if view.core.image_mode != ImageMode::Generate {
        for r in view
            .core
            .topic_references_draft
            .references(view.core.current_topic)
        {
            state.request_thumbnail(&r.local_path, cx);
        }
    }
    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .child(sidebar_groups::render(view, GroupScope::Image, window, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(options(view, window, cx))
                .child(mode_bar(view, cx))
                .child(messages(view, cx))
                .child(view.render_image_composer(window, cx)),
        )
        .into_any_element()
}

fn model_picker(
    view: &mut ImagerView,
    window: &mut Window,
    cx: &mut Context<ImagerView>,
) -> AnyElement {
    let items: Vec<_> = view
        .core
        .available_models()
        .into_iter()
        .map(|(id, provider, model)| ModelChoice {
            key: (id, model),
            provider,
        })
        .collect();
    let state = &mut view.image_state;
    if items.is_empty() {
        state.model_select = None;
        state.model_choices.clear();
        return div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(color(WARN))
            .text_size(px(13.))
            .child(div().min_w_0().truncate().child("暂无可用的 OpenAI 模型"))
            .child(
                Button::new("image-settings")
                    .debug_selector(|| "image-settings".into())
                    .label("去设置")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.core.settings_tab = SettingsTab::Providers;
                        v.navigate(Page::Settings, cx);
                    })),
            )
            .into_any_element();
    }
    let selected = items
        .iter()
        .position(|i| Some(&i.key) == view.core.chat_model.as_ref())
        .map(IndexPath::new);
    if state.model_choices != items {
        state.model_choices = items.clone();
        let picker = cx.new(|cx| SelectState::new(items, selected, window, cx));
        cx.subscribe(
            &picker,
            |v, picker, event: &SelectEvent<Vec<ModelChoice>>, cx| {
                if let SelectEvent::Confirm(Some(key)) = event
                    && v.image_state.model_select.as_ref() == Some(&picker)
                    && v.image_state.topic == v.core.current_topic
                    && v.core.page == Page::Chat
                {
                    v.core.set_image_model(key.clone());
                    cx.notify();
                }
            },
        )
        .detach();
        state.model_select = Some(picker);
    }
    let picker = state.model_select.as_ref().expect("nonempty model list");
    if picker.read(cx).selected_value() != view.core.chat_model.as_ref() {
        picker.update(cx, |state, cx| {
            state.set_selected_index(selected, window, cx)
        });
    }
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .when(window.viewport_size().width >= px(1040.), |d| {
            d.child(
                div()
                    .flex_none()
                    .text_color(surface(MUTED, cx))
                    .child("模型"),
            )
        })
        .child(
            div()
                .debug_selector(|| "image-model".into())
                .flex_1()
                .min_w_0()
                .h(px(CONTROL_HEIGHT))
                .child(
                    Select::new(picker)
                        .h(px(CONTROL_HEIGHT))
                        .py_0()
                        .text_size(px(13.))
                        .accessibility_label("生图模型")
                        .menu_width(px(340.))
                        .placeholder("选择模型"),
                ),
        )
        .into_any_element()
}

fn dimension_input(
    width: bool,
    window: &mut Window,
    cx: &mut Context<ImagerView>,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(if width { "宽" } else { "高" })
            .validate(|text, _| {
                text.trim_start_matches('-')
                    .bytes()
                    .all(|b| b.is_ascii_digit())
            })
    });
    cx.subscribe_in(
        &input,
        window,
        move |v, input, event: &InputEvent, window, cx| {
            let commit = matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
            if (!commit && !matches!(event, InputEvent::Change))
                || input.read(cx).is_composing()
                || v.image_state.topic != v.core.current_topic
                || v.image_state.size_revision.is_none()
            {
                return;
            }
            let value = input.read(cx).value();
            if !commit && (value.is_empty() || value == "-") {
                return;
            }
            let core = &mut v.core;
            let field = if width {
                &mut core.custom_width
            } else {
                &mut core.custom_height
            };
            *field = if value.starts_with('-') {
                "0".into()
            } else if !value.is_empty() && value.parse::<u32>().is_err() {
                "8192".into()
            } else {
                value.to_string()
            };
            core.apply_custom_size();
            // 编辑时只夹紧领域值，保留尚未输完的首位数字；回车或失焦再规范化显示。
            v.image_state.size_revision =
                Some((core.custom_width.clone(), core.custom_height.clone()));
            let canonical = if width {
                &core.custom_width
            } else {
                &core.custom_height
            };
            if commit && value.as_ref() != canonical {
                input.update(cx, |input, cx| {
                    input.set_value(canonical.clone(), window, cx)
                });
            }
            cx.notify();
        },
    )
    .detach();
    input
}

fn options(view: &mut ImagerView, window: &mut Window, cx: &mut Context<ImagerView>) -> Div {
    let picker = model_picker(view, window, cx);
    let state = &mut view.image_state;
    let w = state
        .width_input
        .get_or_insert_with(|| dimension_input(true, window, cx));
    let h = state
        .height_input
        .get_or_insert_with(|| dimension_input(false, window, cx));
    let pair = (
        view.core.custom_width.clone(),
        view.core.custom_height.clone(),
    );
    if state.size_revision.as_ref() != Some(&pair) {
        w.update(cx, |i, cx| i.set_value(pair.0.clone(), window, cx));
        h.update(cx, |i, cx| i.set_value(pair.1.clone(), window, cx));
        state.size_revision = Some(pair);
    }
    let sizes = segmented_track(cx).children(SIZES.iter().map(|&size| {
        segment(
            size,
            size.replace('x', "×"),
            view.core.chat_size == size,
            cx,
        )
        .w(px(82.))
        .text_size(px(12.))
        .on_click(cx.listener(move |v, _, _, cx| {
            v.core.set_image_size(size.into());
            v.image_state.size_revision = None;
            cx.notify();
        }))
    }));
    let dimension = |state: &Entity<InputState>, key: &'static str, label: &'static str| {
        div()
            .debug_selector(|| key.into())
            .w(px(60.))
            .h(px(CONTROL_HEIGHT))
            .child(
                Styled::h(
                    Input::new(state).small().aria_label(label),
                    px(CONTROL_HEIGHT),
                )
                .py_0()
                .text_size(px(13.))
                .text_center(),
            )
    };
    div()
        .debug_selector(|| "image-options".into())
        .flex_none()
        .flex()
        .w_full()
        .h(px(TOOLBAR_HEIGHT))
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .border_b_1()
        .border_color(surface(BORDER_LIGHT, cx))
        .child(div().flex_1().min_w_0().child(picker))
        .when(window.viewport_size().width >= px(1040.), |d| {
            d.child(
                div()
                    .flex_none()
                    .text_color(surface(MUTED, cx))
                    .child("尺寸"),
            )
        })
        .child(sizes)
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.))
                .on_action(|_: &Enter, _, cx| cx.stop_propagation())
                .child(dimension(w, "custom-width", "自定义宽度"))
                .child(div().text_color(surface(MUTED, cx)).child("×"))
                .child(dimension(h, "custom-height", "自定义高度")),
        )
}

const ASPECT_PRESETS: &[(&str, &str, &str)] = &[
    ("ratio-1-1", "1:1", "1024x1024"),
    ("ratio-16-9", "16:9", "1792x1024"),
    ("ratio-9-16", "9:16", "1024x1792"),
    ("ratio-3-2", "3:2", "1536x1024"),
    ("ratio-2-3", "2:3", "1024x1536"),
];

fn mode_bar(view: &ImagerView, cx: &mut Context<ImagerView>) -> Div {
    let mode = view.core.image_mode;
    let count = view.core.image_count;
    let mode_switch = segmented_track(cx).children(ImageMode::ALL.into_iter().map(|m| {
        let id = match m {
            ImageMode::Generate => "image-mode-generate",
            ImageMode::Edit => "image-mode-edit",
            ImageMode::Chat => "image-mode-chat",
        };
        segment(id, m.label(), mode == m, cx)
            .w(px(54.))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.core.set_image_mode(m);
                cx.notify();
            }))
    }));
    let mut bar = div()
        .debug_selector(|| "image-mode-bar".into())
        .flex_none()
        .flex()
        .w_full()
        .h(px(38.))
        .items_center()
        .gap(px(10.))
        .px(px(16.))
        .bg(surface(PANEL_BG, cx))
        .border_b_1()
        .border_color(surface(BORDER_LIGHT, cx))
        .child(mode_switch);

    if mode != ImageMode::Chat {
        let ratios = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .children(ASPECT_PRESETS.iter().map(|&(id, label, dim)| {
                let selected = view.core.chat_size == dim;
                Button::new(id)
                    .debug_selector(move || id.into())
                    .label(label)
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .ghost()
                    .selected(selected)
                    .when(selected, |b| {
                        b.bg(surface(ACCENT_BG, cx))
                            .text_color(surface(ACCENT_HOVER, cx))
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.core.set_image_size(dim.into());
                        v.image_state.size_revision = None;
                        cx.notify();
                    }))
            }));
        let counts = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(surface(MUTED, cx))
                    .child("张数"),
            )
            .children((1u8..=4u8).map(|n| {
                let id: &'static str = match n {
                    1 => "image-count-1",
                    2 => "image-count-2",
                    3 => "image-count-3",
                    _ => "image-count-4",
                };
                Button::new(id)
                    .debug_selector(move || id.into())
                    .label(format!("{n}"))
                    .h(px(24.))
                    .w(px(26.))
                    .px_0()
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .ghost()
                    .selected(count == n)
                    .when(count == n, |b| {
                        b.bg(surface(ACCENT_BG, cx))
                            .text_color(surface(ACCENT_HOVER, cx))
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.core.set_image_count(n);
                        cx.notify();
                    }))
            }));
        bar = bar.child(ratios).child(div().flex_1()).child(counts);
    } else {
        bar = bar.child(div().flex_1());
    }
    let carrying = view.core.image_carry_context;
    bar = bar.child(
        Button::new("image-carry-context")
            .debug_selector(|| "image-carry-context".into())
            .label(if carrying {
                "续聊：开"
            } else {
                "续聊：关"
            })
            .h(px(24.))
            .px(px(8.))
            .rounded(px(6.))
            .text_size(px(12.))
            .ghost()
            .selected(carrying)
            .when(carrying, |b| {
                b.bg(surface(ACCENT_BG, cx))
                    .text_color(surface(ACCENT_HOVER, cx))
            })
            .tooltip("开启后可沿用成功轮次的要求和上图；关闭后只发送本次输入")
            .on_click(cx.listener(|v, _, _, cx| {
                v.core.set_image_carry_context(!v.core.image_carry_context);
                cx.notify();
            })),
    );
    bar
}

/// GPUI 的 RenderImage 使用 BGRA，缩略图和预览共用后台解码逻辑。
pub(super) fn decode_image(
    path: &str,
    thumbnail: bool,
) -> Result<(Arc<RenderImage>, bool), String> {
    let image = image::open(path).map_err(|e| format!("无法读取本地图片 {path}：{e}"))?;
    Ok(render_image(image, thumbnail))
}

pub(super) fn render_image(
    image: image::DynamicImage,
    thumbnail: bool,
) -> (Arc<RenderImage>, bool) {
    let reduced = thumbnail && image.width().max(image.height()) > THUMB_SIDE;
    let mut pixels = if reduced {
        image.thumbnail(THUMB_SIDE, THUMB_SIDE)
    } else {
        image
    }
    .into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    (
        Arc::new(RenderImage::new([image::Frame::new(pixels)])),
        reduced,
    )
}

impl ImagePageState {
    pub(super) fn contains_image(&self, image: &Arc<RenderImage>) -> bool {
        self.images.values().any(|resource| {
            matches!(resource, ImageResource::Ready(cached) if Arc::ptr_eq(cached, image))
        })
    }

    pub(super) fn original(&self, path: &str) -> Option<Arc<RenderImage>> {
        match self.images.get(path) {
            Some(ImageResource::Ready(image)) if !self.reduced.contains(path) => {
                Some(image.clone())
            }
            _ => None,
        }
    }

    fn request_thumbnail(&mut self, path: &str, cx: &mut Context<ImagerView>) {
        // 同时解码的原图数量有界，避免长话题瞬间占用大量内存。
        if self.decoding >= 2 || self.images.contains_key(path) {
            return;
        }
        self.decoding += 1;
        self.images.insert(path.to_owned(), ImageResource::Loading);
        let topic = self.topic;
        let path = path.to_owned();
        let source = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { decode_image(&source, true) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |view, cx| {
                let state = &mut view.image_state;
                state.decoding -= 1;
                if state.topic == topic
                    && matches!(state.images.get(&path), Some(ImageResource::Loading))
                {
                    let resource = match result {
                        Ok((image, reduced)) => {
                            if reduced {
                                state.reduced.insert(path.clone());
                            }
                            ImageResource::Ready(image)
                        }
                        Err(e) => ImageResource::Failed(e),
                    };
                    state.images.insert(path, resource);
                    if state.at_bottom() {
                        state.message_scroll.scroll_to_bottom();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn at_bottom(&self) -> bool {
        self.message_scroll.offset().y + self.message_scroll.max_offset().y <= px(1.)
    }
}

fn messages(view: &mut ImagerView, cx: &mut Context<ImagerView>) -> AnyElement {
    let core = &mut view.core;
    let state = &mut view.image_state;
    if core.messages.is_empty() {
        return div()
            .debug_selector(|| "image-empty".into())
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .text_color(surface(MUTED, cx))
            .child(if core.current_topic.is_none() {
                "在下方输入描述，开始一个新话题"
            } else {
                "输入描述，生成第一张图片"
            })
            .into_any_element();
    }
    let last = core.messages.last().map(|m| (m.id, m.status));
    if state.last_message != last && (state.last_message.is_none() || state.at_bottom()) {
        state.message_scroll.scroll_to_bottom();
    }
    state.last_message = last;
    let editing = state.editing_message.clone();
    div()
        .id("image-messages")
        .debug_selector(|| "image-messages".into())
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .overflow_y_scroll()
        .track_scroll(&state.message_scroll)
        .flex()
        .flex_col()
        .gap(px(18.))
        .px(px(24.))
        .py(px(16.))
        .children(core.messages.iter().map(|m| {
            let busy = core.generating.contains(&m.topic_id);
            let raw = core.raw_open.contains(&m.id);
            let row = div()
                .id(("image-message", m.id as u64))
                .flex_none()
                .min_w_0()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.));
            match m.role {
                Role::User => {
                    let msg_id = m.id;
                    let mut user_row = row.items_end().child(meta(
                        format!(
                            "{} · {} · {} · {}",
                            m.mode.label(),
                            m.model_id.as_deref().unwrap_or("—"),
                            m.size.as_deref().unwrap_or("—"),
                            m.created_at
                        ),
                        cx,
                    ));
                    if !m.references.is_empty() {
                        user_row = user_row.child(
                            div()
                                .max_w(relative(0.75))
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap(px(6.))
                                .children(m.references.iter().enumerate().map(|(idx, r)| {
                                    let tag = if r.role == "mask" {
                                        "蒙版"
                                    } else {
                                        "参考图"
                                    };
                                    div()
                                        .id(("image-msg-ref", idx))
                                        .debug_selector(|| "image-msg-ref".into())
                                        .px(px(8.))
                                        .py(px(4.))
                                        .rounded(px(6.))
                                        .bg(surface(PANEL_BG, cx))
                                        .border_1()
                                        .border_color(surface(BORDER, cx))
                                        .text_size(px(12.))
                                        .child(format!("{tag}：{}", r.filename))
                                })),
                        );
                    }
                    if let Some((_, editor)) = editing.as_ref().filter(|(eid, _)| *eid == msg_id) {
                        let editor_save = editor.clone();
                        user_row
                            .child(
                                div()
                                    .w(relative(0.75))
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .p(px(12.))
                                    .bg(surface(CHAT_BG, cx))
                                    .border_1()
                                    .border_color(color(ACCENT))
                                    .rounded(px(CARD_RADIUS))
                                    .child(
                                        div().debug_selector(|| "image-edit-input".into()).child(
                                            Textarea::new(editor)
                                                .aria_label("编辑提示词")
                                                .w_full()
                                                .min_h(px(72.)),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .justify_end()
                                            .gap(px(8.))
                                            .child(
                                                Button::new("image-edit-cancel")
                                                    .debug_selector(|| "image-edit-cancel".into())
                                                    .label("取消")
                                                    .small()
                                                    .ghost()
                                                    .on_click(cx.listener(|v, _, _, cx| {
                                                        v.image_state.editing_message = None;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("image-edit-save")
                                                    .debug_selector(|| "image-edit-save".into())
                                                    .label("保存并重试")
                                                    .small()
                                                    .primary()
                                                    .disabled(busy)
                                                    .on_click(cx.listener(move |v, _, _, cx| {
                                                        let text = editor_save
                                                            .read(cx)
                                                            .value()
                                                            .to_string();
                                                        if text.trim().is_empty() {
                                                            v.core.report("请输入图片描述");
                                                            cx.notify();
                                                            return;
                                                        }
                                                        v.image_state.editing_message = None;
                                                        v.core.edit_and_retry_image(msg_id, text);
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            )
                            .into_any_element()
                    } else {
                        let initial_text = m.content.clone();
                        user_row
                            .child(
                                div()
                                    .max_w(relative(0.75))
                                    .min_w_0()
                                    .rounded(px(CARD_RADIUS))
                                    .bg(surface(USER_BUBBLE, cx))
                                    .px(px(14.))
                                    .py(px(10.))
                                    .child(m.content.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(4.))
                                    .child(
                                        icon_button(
                                            ("edit-image-msg", msg_id as u64),
                                            gpui_kit_assets::IconName::SquarePen,
                                            "编辑并重试",
                                            cx,
                                        )
                                        .debug_selector(move || format!("image-edit-{msg_id}"))
                                        .disabled(busy)
                                        .on_click(
                                            cx.listener(move |v, _, window, cx| {
                                                let initial = initial_text.clone();
                                                let editor = cx.new(|cx| {
                                                    TextareaState::new(window, cx)
                                                        .rows(3)
                                                        .default_value(initial)
                                                });
                                                editor.focus_handle(cx).focus(window, cx);
                                                v.image_state.editing_message =
                                                    Some((msg_id, editor));
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(copy_button(msg_id, false, cx))
                                    .child(retry_button(msg_id, false, busy, cx))
                                    .child(delete_image_msg_button(msg_id, busy, cx)),
                            )
                            .into_any_element()
                    }
                }
                Role::Assistant => {
                    let row = row.child(meta(format!("画图 · {}", m.created_at), cx));
                    match m.status {
                        Status::Pending => row.child(
                            loading("生成中…", cx).debug_selector(|| "image-pending".into()),
                        ),
                        Status::Interrupted => row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_color(color(WARN))
                                .child("生成已中断")
                                .when_some(m.parent_id, |d, id| {
                                    d.child(retry_button(id, true, busy, cx))
                                }),
                        ),
                        Status::Success | Status::Error => {
                            let mut row = row;
                            if !raw {
                                if let Some(text) =
                                    m.assistant_text.as_deref().filter(|s| !s.trim().is_empty())
                                {
                                    row = row.child(
                                        div()
                                            .debug_selector(|| "image-assistant-text".into())
                                            .max_w(relative(0.85))
                                            .p(px(12.))
                                            .rounded(px(CARD_RADIUS))
                                            .bg(surface(ASSISTANT_BUBBLE, cx))
                                            .border_1()
                                            .border_color(surface(ASSISTANT_BORDER, cx))
                                            .whitespace_normal()
                                            .child(text.to_owned()),
                                    );
                                }
                                for (i, image) in m.images.iter().enumerate() {
                                    row = row.child(thumbnail(image, i, state, cx)).child(
                                        image_actions(
                                            image,
                                            i,
                                            m.id,
                                            i + 1 == m.images.len(),
                                            busy,
                                            cx,
                                        ),
                                    );
                                }
                                if !m.failures.is_empty() {
                                    row = row.child(
                                        div()
                                            .debug_selector(|| "image-partial".into())
                                            .p(px(10.))
                                            .rounded(px(CARD_RADIUS))
                                            .bg(surface(WARN_BG, cx))
                                            .text_color(color(WARN))
                                            .child(format!(
                                                "以下图片来源获取失败：\n{}",
                                                m.failures.join("\n")
                                            )),
                                    );
                                }
                            }
                            let has_prose_only = m.images.is_empty()
                                && m.status == Status::Success
                                && m.assistant_text
                                    .as_deref()
                                    .is_some_and(|s| !s.trim().is_empty());
                            if raw || (m.images.is_empty() && !has_prose_only) {
                                row = row
                                    .child(response_block(m, raw, &mut core.body_cache, cx))
                                    .child(div().flex().child(raw_toggle(m.id, raw, cx)));
                            } else if has_prose_only {
                                row = row.child(div().flex().child(raw_toggle(m.id, raw, cx)));
                            }
                            row
                        }
                    }
                    .into_any_element()
                }
            }
        }))
        .into_any_element()
}

fn meta(label: String, cx: &gpui::App) -> Div {
    div()
        .max_w_full()
        .truncate()
        .text_size(px(12.))
        .text_color(surface(MUTED, cx))
        .child(label)
}

pub(super) fn loading(label: &'static str, cx: &gpui::App) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_color(surface(MUTED, cx))
        .child(Spinner::new().small().color(color(ACCENT)))
        .child(label)
}

fn copy_button(id: i64, response: bool, cx: &mut Context<ImagerView>) -> Button {
    let key = if response {
        "copy-response"
    } else {
        "copy-prompt"
    };
    icon_button(
        key,
        IconName::Copy,
        if response {
            "复制返回内容"
        } else {
            "复制提示词"
        },
        cx,
    )
    .debug_selector(|| key.into())
    .on_click(cx.listener(move |v, _, _, cx| {
        if let Some(m) = v.core.messages.iter().find(|m| m.id == id) {
            if response {
                if let Some(text) = m.response_body.as_ref().or(m.error.as_ref()) {
                    v.copy_text(text.clone(), "已复制返回内容", cx);
                }
            } else {
                v.copy_text(m.content.clone(), "已复制提示词", cx);
            }
        }
    }))
}

fn retry_button(id: i64, interrupted: bool, busy: bool, cx: &mut Context<ImagerView>) -> Button {
    let key = if interrupted {
        "retry-interrupted"
    } else {
        "retry-prompt"
    };
    icon_button(key, gpui_kit_assets::IconName::RotateCcw, "重试", cx)
        .debug_selector(|| key.into())
        .disabled(busy)
        .on_click(cx.listener(move |v, _, _, cx| {
            v.core.retry(id);
            cx.notify();
        }))
}

fn raw_toggle(id: i64, raw: bool, cx: &Context<ImagerView>) -> Button {
    icon_button(
        "raw-toggle",
        gpui_kit_assets::IconName::Code,
        "原始结果",
        cx,
    )
    .debug_selector(|| "image-raw-toggle".into())
    .selected(raw)
    .toggled(raw)
    .when(raw, |b| {
        b.bg(surface(ACCENT_BG, cx)).text_color(color(ACCENT))
    })
    .on_click(cx.listener(move |v, _, _, cx| {
        v.core.toggle_raw(id);
        cx.notify();
    }))
}

fn response_block(
    m: &Message,
    raw: bool,
    cache: &mut HashMap<i64, String>,
    cx: &mut Context<ImagerView>,
) -> Div {
    let headline = match (&m.error, m.http_status) {
        (Some(error), Some(code)) if !error.starts_with("HTTP") => format!("HTTP {code} · {error}"),
        (Some(error), _) => error
            .lines()
            .next()
            .unwrap_or(error)
            .chars()
            .take(200)
            .collect(),
        (None, Some(code)) => format!("HTTP {code}"),
        _ if raw => "无 HTTP 状态".into(),
        _ => "生成失败".into(),
    };
    div()
        .debug_selector(|| if raw { "image-raw" } else { "image-error" }.into())
        .p(px(10.))
        .rounded(px(CARD_RADIUS))
        .bg(surface(if raw { CODE_BG } else { ERROR_BG }, cx))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(surface(if raw { MUTED } else { ERROR }, cx))
                        .child(headline),
                )
                .when(m.response_body.is_some() || m.error.is_some(), |d| {
                    d.child(copy_button(m.id, true, cx))
                }),
        )
        .when_some(m.response_body.as_deref(), |d, body| {
            let shown = cache.entry(m.id).or_insert_with(|| display_body(body));
            d.child(div().mt(px(6.)).child(shown.clone()))
        })
        .when(raw && m.response_body.is_none(), |d| d.child("没有响应体"))
}

fn display_body(body: &str) -> String {
    // 限制显示与格式化成本，复制始终取未截断的原文。
    let pretty = (body.len() <= RESPONSE_LIMIT * 4)
        .then(|| serde_json::from_str::<serde_json::Value>(body).ok())
        .flatten()
        .and_then(|value| serde_json::to_string_pretty(&value).ok());
    let text = pretty.as_deref().unwrap_or(body);
    if let Some((end, _)) = text.char_indices().nth(RESPONSE_LIMIT) {
        format!("{}\n…（已截断，完整内容见数据库）", &text[..end])
    } else {
        text.to_owned()
    }
}

fn thumbnail(
    image: &ImageRecord,
    index: usize,
    state: &mut ImagePageState,
    cx: &mut Context<ImagerView>,
) -> AnyElement {
    let path = &image.local_path;
    state.request_thumbnail(path, cx);
    let mut block = div()
        .id(("message-image", index))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(4.));
    match state.images.get(path) {
        Some(ImageResource::Ready(data)) => {
            let size = data.size(0).to_pixels(1.);
            let scale = (px(512.) / size.width.max(size.height)).min(1.);
            let shown = size.map(|side| side * scale);
            let tip = match (image.width, image.height) {
                (Some(w), Some(h)) => format!("{} · {w}×{h}\n{path}", image.format.to_uppercase()),
                _ => format!("{}\n{path}", image.format.to_uppercase()),
            };
            let open = path.clone();
            let key_open = path.clone();
            block = block.child(
                img(data.clone())
                    .id("thumbnail")
                    .debug_selector(|| "image-thumbnail".into())
                    .w(shown.width)
                    .h(shown.height)
                    .rounded(px(CARD_RADIUS))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label("预览原图")
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .focusable()
                    .tab_stop(true)
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.set_viewer(Some(open.clone()), Some(window), cx);
                    }))
                    .on_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            v.set_viewer(Some(key_open.clone()), Some(window), cx);
                            cx.stop_propagation();
                        }
                    })),
            );
        }
        Some(ImageResource::Failed(message)) => {
            block = block.child(
                div()
                    .debug_selector(|| "thumbnail-error".into())
                    .text_color(color(ERROR))
                    .child(message.clone()),
            );
        }
        _ => block = block.child(loading("正在加载图片…", cx)),
    }
    block.into_any_element()
}

fn image_actions(
    image: &ImageRecord,
    index: usize,
    id: i64,
    last: bool,
    busy: bool,
    cx: &Context<ImagerView>,
) -> impl IntoElement {
    let open = image.local_path.clone();
    let copy = open.clone();
    let folder = open.clone();
    let use_ref = open.clone();
    div()
        .id(("image-actions", index))
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            icon_button("image-open", IconName::Maximize, "打开图片", cx)
                .debug_selector(|| "image-open".into())
                .on_click(cx.listener(move |v, _, window, cx| {
                    v.set_viewer(Some(open.clone()), Some(window), cx);
                })),
        )
        .child(
            icon_button("copy-image", IconName::Copy, "复制图片", cx)
                .debug_selector(|| "copy-image".into())
                .on_click(cx.listener(move |v, _, _, cx| v.copy_image_file(copy.clone(), cx))),
        )
        .child(
            icon_button("image-folder", IconName::FolderOpen, "打开所在目录", cx)
                .debug_selector(|| "image-folder".into())
                .on_click(cx.listener(move |v, _, _, cx| {
                    if let Some(parent) = Path::new(&folder).parent() {
                        v.open_path(if parent.as_os_str().is_empty() {
                            Path::new(".")
                        } else {
                            parent
                        });
                        cx.notify();
                    }
                })),
        )
        .child(
            icon_button("image-use-as-ref", IconName::Plus, "用作参考图", cx)
                .debug_selector(|| "image-use-as-ref".into())
                .on_click(cx.listener(move |v, _, _, cx| {
                    if v.core.add_topic_reference_existing(&use_ref) {
                        if v.core.image_mode == ImageMode::Generate {
                            v.core.set_image_mode(ImageMode::Edit);
                        }
                        v.show_toast("已添加到参考图", cx);
                    }
                    cx.notify();
                })),
        )
        .when(last, |d| {
            d.child(raw_toggle(id, false, cx))
                .child(fork_topic_button(id, busy, cx))
                .child(delete_image_msg_button(id, busy, cx))
        })
}

fn fork_topic_button(id: i64, busy: bool, cx: &Context<ImagerView>) -> Button {
    icon_button(
        ("fork-topic", id as u64),
        gpui_kit_assets::IconName::GitFork,
        "Fork 为新话题",
        cx,
    )
    .debug_selector(move || format!("image-fork-{id}"))
    .disabled(busy)
    .on_click(cx.listener(move |v, _, window, cx| {
        if v.core.fork_topic_from(id).is_some() {
            v.sync_composers(window, cx);
            v.show_toast("已 Fork 到新话题", cx);
        }
        cx.notify();
    }))
}

fn delete_image_msg_button(id: i64, busy: bool, cx: &Context<ImagerView>) -> Button {
    icon_button(
        ("delete-image-msg", id as u64),
        IconName::Delete,
        "删除消息",
        cx,
    )
    .debug_selector(move || format!("image-delete-{id}"))
    .disabled(busy)
    .on_click(cx.listener(move |v, _, _, cx| {
        v.core.delete_image_message(id);
        cx.notify();
    }))
}

#[cfg(test)]
pub(super) mod test_ui {
    use super::*;
    use crate::db::Db;
    use gpui::{TestAppContext, VisualTestContext, size};

    pub fn fixture(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<ImagerView>, VisualTestContext) {
        cx.update(gpui_component::init);
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = Db::open(&dir.path().join("image.db")).unwrap();
        let mut app = None;
        let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let view = cx.new(|cx| ImagerView::new(db, None, window, cx));
            app = Some(view.clone());
            gpui_component::Root::new(view, window, cx)
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        // GPUI 只为激活的窗口分发 Focus / Blur。
        visual.update(|window, _| window.activate_window());
        settle(&mut visual);
        (dir, app.unwrap(), visual)
    }

    pub fn settle(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }

    pub fn click(cx: &mut VisualTestContext, name: &'static str) {
        let bounds = cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"));
        assert!(
            bounds.left() >= px(0.)
                && bounds.right() <= px(900.)
                && bounds.top() >= px(0.)
                && bounds.bottom() <= px(600.),
            "{name}: {bounds:?}"
        );
        cx.simulate_click(bounds.center(), Default::default());
        settle(cx);
    }
}

#[cfg(test)]
mod tests {
    // gpui-migration-and-groups AC-006 / BN-006. Blank provider credentials keep retries offline.
    use super::{test_ui::*, *};
    use crate::core::{Page, SettingsTab};
    use crate::db::{AssistantResult, ImageRecord, ProviderKind, SentRequest, Status};
    use gpui::{EntityInputHandler, TestAppContext, VisualTestContext};

    fn topic(view: &mut ImagerView) -> (i64, i64) {
        let c = &mut view.core;
        let provider =
            c.db.add_provider("本地", "", "", ProviderKind::OpenAI)
                .unwrap();
        c.db.set_provider_models(provider, &["first".into(), "second".into()])
            .unwrap();
        c.reload_providers();
        c.new_topic();
        (c.current_topic.unwrap(), provider)
    }

    fn pending(view: &mut ImagerView) -> i64 {
        let (topic, provider_id) = topic(view);
        let c = &mut view.core;
        let user =
            c.db.add_user_message(
                topic,
                "青山",
                &SentRequest {
                    provider_id,
                    model_id: "first".into(),
                    size: "1024x1024".into(),
                    request_json: "{}".into(),
                },
            )
            .unwrap();
        let id = c.db.add_pending_assistant(topic, user).unwrap();
        c.reload_messages();
        id
    }

    #[test]
    fn thumbnails_preserve_bgra_and_only_reuse_full_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.png");
        image::RgbaImage::from_pixel(2048, 8, image::Rgba([10, 20, 30, 255]))
            .save(&path)
            .unwrap();
        let path = path.to_str().unwrap();
        let (thumb, reduced) = decode_image(path, true).unwrap();
        assert!(reduced);
        assert_eq!(thumb.size(0).width.0, 1024);
        assert_eq!(thumb.size(0).height.0, 4);
        assert_eq!(&thumb.as_bytes(0).unwrap()[..4], &[30, 20, 10, 255]);
        let (full, reduced) = decode_image(path, false).unwrap();
        assert!(!reduced);
        assert_eq!(full.size(0).width.0, 2048);
    }

    #[test]
    fn long_responses_are_truncated_at_a_character_boundary() {
        let limit = "长".repeat(20_000);
        assert_eq!(display_body(&limit), limit);
        let shown = display_body(&format!("{limit}尾"));
        assert!(shown.starts_with(&limit) && shown.contains("已截断") && !shown.contains('尾'));
    }

    #[gpui::test]
    fn message_scrolling_keeps_composer_and_options_in_place(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        view.update(&mut cx, |v, cx| {
            pending(v);
            v.core.messages[0].content = "长消息\n".repeat(80);
            v.core.set_font_size(18);
            cx.notify();
        });
        settle(&mut cx);
        let list = cx.debug_bounds("image-messages").unwrap();
        let composer = cx.debug_bounds("image-composer").unwrap();
        let options = cx.debug_bounds("image-model").unwrap();
        assert!(list.top() >= options.bottom() && list.bottom() <= composer.top());
        let scroll = view.read_with(&cx, |v, _| v.image_state.message_scroll.clone());
        assert!(scroll.max_offset().y > px(0.));
        let old = scroll.offset().y;
        cx.simulate_event(gpui::ScrollEvent {
            position: list.center(),
            delta: gpui::ScrollDelta::Lines(gpui::point(0., 5.)),
            ..Default::default()
        });
        settle(&mut cx);
        assert!(scroll.offset().y > old);
        assert_eq!(cx.debug_bounds("image-composer").unwrap(), composer);
        assert_eq!(cx.debug_bounds("image-model").unwrap(), options);
        assert!(cx.debug_bounds("image-send").unwrap().bottom() <= px(600.));
    }

    #[gpui::test]
    fn missing_model_links_to_provider_settings(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        assert!(cx.debug_bounds("image-empty").is_some());
        click(&mut cx, "image-settings");
        view.read_with(&cx, |v, _| {
            assert_eq!(v.core.page, Page::Settings);
            assert_eq!(v.core.settings_tab, SettingsTab::Providers);
        });
    }

    fn edit(input: &Entity<InputState>, text: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            input.update(cx, |i, cx| {
                i.focus(window, cx);
                i.replace_text_in_range(
                    Some(0..i.value().encode_utf16().count()),
                    text,
                    window,
                    cx,
                );
            })
        });
        settle(cx);
    }

    #[gpui::test]
    fn models_and_dimensions_persist_per_topic(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        let (active, provider) = view.update(&mut cx, |v, cx| {
            let c = &mut v.core;
            for kind in [ProviderKind::Anthropic, ProviderKind::OpenAI] {
                let id = c.db.add_provider("不可选", "", "", kind).unwrap();
                c.db.set_provider_models(id, &["excluded".into()]).unwrap();
                if kind == ProviderKind::OpenAI {
                    let mut p =
                        c.db.list_providers()
                            .unwrap()
                            .into_iter()
                            .find(|p| p.id == id)
                            .unwrap();
                    p.enabled = false;
                    c.db.update_provider(&p).unwrap();
                }
            }
            cx.notify();
            topic(v)
        });
        settle(&mut cx);
        click(&mut cx, "image-model");
        cx.simulate_keystrokes("down enter");
        settle(&mut cx);
        assert_eq!(
            view.read_with(&cx, |v, _| v.core.chat_model.clone()),
            Some((provider, "second".into()))
        );
        let (w, h) = view.read_with(&cx, |v, _| {
            (
                v.image_state.width_input.clone().unwrap(),
                v.image_state.height_input.clone().unwrap(),
            )
        });
        for value in ["2048x2048", "4096x4096", "1024x1024"] {
            let side = value.split_once('x').unwrap().0;
            click(&mut cx, value);
            view.read_with(&cx, |v, cx| {
                assert_eq!(v.core.chat_size, value);
                assert_eq!(
                    v.core.db.get_topic(active).unwrap().unwrap().last_size,
                    Some(value.into())
                );
                assert_eq!(w.read(cx).value(), side);
                assert_eq!(h.read(cx).value(), side);
            });
        }
        edit(&w, "1", &mut cx);
        assert_eq!(
            view.read_with(&cx, |v, _| v.core.chat_size.clone()),
            "16x1024"
        );
        edit(&h, "9999", &mut cx);
        assert_eq!(w.read_with(&cx, |i, _| i.value()), "16");
        cx.simulate_keystrokes("enter");
        settle(&mut cx);
        assert_eq!(h.read_with(&cx, |i, _| i.value()), "8192");
        let other = view.update(&mut cx, |v, cx| {
            let saved = v.core.db.get_topic(active).unwrap().unwrap();
            assert_eq!(saved.last_model_id.as_deref(), Some("second"));
            assert_eq!(saved.last_size.as_deref(), Some("16x8192"));
            let other = v.core.db.create_topic().unwrap().id;
            v.core.reload_topics();
            v.core.select_topic(Some(other));
            cx.notify();
            other
        });
        settle(&mut cx);
        assert_eq!(w.read_with(&cx, |i, _| i.value()), "1024");
        view.update(&mut cx, |v, cx| {
            v.core.select_topic(Some(active));
            assert_eq!(v.core.db.get_topic(other).unwrap().unwrap().last_size, None);
            cx.notify();
        });
        settle(&mut cx);
        assert_eq!(h.read_with(&cx, |i, _| i.value()), "8192");
    }

    #[gpui::test]
    fn pending_interrupted_retry_and_copy(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        view.update(&mut cx, |v, cx| {
            pending(v);
            v.core.generating.insert(v.core.current_topic.unwrap());
            cx.notify();
        });
        settle(&mut cx);
        assert!(cx.debug_bounds("image-pending").is_some());
        click(&mut cx, "copy-prompt");
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("青山")
        );
        click(&mut cx, "retry-prompt");
        view.update(&mut cx, |v, cx| {
            assert_eq!(v.core.messages.len(), 2);
            assert!(v.core.banner.is_none());
            v.core.generating.clear();
            v.core.db.mark_pending_interrupted().unwrap();
            v.core.reload_messages();
            cx.notify();
        });
        settle(&mut cx);
        click(&mut cx, "retry-interrupted");
        view.read_with(&cx, |v, _| {
            let msgs = &v.core.messages;
            assert_eq!(msgs.len(), 2);
            assert_eq!(msgs[1].parent_id, Some(msgs[0].id));
            // 无凭据时必须保留旧的中断状态，错误在横幅中提示。
            assert_eq!(msgs[1].status, Status::Interrupted);
            assert!(v.core.banner.is_some());
        });
        assert!(cx.debug_bounds("retry-interrupted").is_some());
        assert!(cx.debug_bounds("banner-message").is_some());
    }

    #[gpui::test]
    fn plain_error_text_is_copyable_and_missing_images_are_reported(cx: &mut TestAppContext) {
        let (dir, view, mut cx) = fixture(cx);
        let body = "请稍后再试";
        let id = view.update(&mut cx, |v, cx| {
            let id = pending(v);
            let m = v.core.messages.last_mut().unwrap();
            m.status = Status::Error;
            m.http_status = Some(503);
            m.response_body = Some(body.into());
            cx.notify();
            id
        });
        settle(&mut cx);
        assert!(cx.debug_bounds("image-error").is_some());
        view.read_with(&cx, |v, _| assert_eq!(v.core.body_cache[&id], body));
        click(&mut cx, "copy-response");
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(body)
        );
        let missing = dir.path().join("absent.png").display().to_string();
        view.update(&mut cx, |v, cx| {
            let m = v.core.messages.last_mut().unwrap();
            m.status = Status::Success;
            m.images.push(ImageRecord {
                local_path: missing.clone(),
                format: "png".into(),
                width: None,
                height: None,
                source_field: "data".into(),
                origin: None,
            });
            cx.notify();
        });
        settle(&mut cx);
        view.read_with(&cx, |v, _| {
            assert!(
                matches!(&v.image_state.images[&missing], ImageResource::Failed(e) if !e.is_empty())
            )
        });
        assert!(cx.debug_bounds("thumbnail-error").is_some());
    }

    #[gpui::test]
    fn topic_switch_releases_only_unshared_atlas_entries(cx: &mut TestAppContext) {
        let (dir, view, mut cx) = fixture(cx);
        let paths = ["shared.png", "other.png"].map(|name| {
            let path = dir.path().join(name);
            image::RgbaImage::new(32, 16).save(&path).unwrap();
            path.display().to_string()
        });
        let message_id = view.update(&mut cx, |v, cx| {
            let id = pending(v);
            let message = v.core.messages.last_mut().unwrap();
            message.status = Status::Success;
            for path in &paths {
                message.images.push(ImageRecord {
                    local_path: path.clone(),
                    format: "png".into(),
                    width: None,
                    height: None,
                    source_field: "data".into(),
                    origin: None,
                });
            }
            cx.notify();
            id
        });
        settle(&mut cx);
        // 保留额外的 Arc，避免 GPUI 回收最后一个引用时掩盖缺失的 drop_image。
        let [shared, other] = view.read_with(&cx, |v, _| {
            paths
                .each_ref()
                .map(|path| v.image_state.original(path).unwrap())
        });
        assert!(
            cx.update(|w, _| w.has_image_atlas_entry(&shared) && w.has_image_atlas_entry(&other))
        );
        view.update(&mut cx, |v, cx| v.open_viewer(paths[0].clone(), cx));
        settle(&mut cx);
        click(&mut cx, "close-viewer");
        view.update(&mut cx, |v, cx| {
            v.core.raw_open.insert(message_id);
            cx.notify();
        });
        settle(&mut cx);
        assert!(cx.update(|w, _| w.has_image_atlas_entry(&shared)));
        view.update(&mut cx, |v, cx| v.open_viewer(paths[0].clone(), cx));
        settle(&mut cx);
        view.update(&mut cx, |v, cx| {
            assert!(Arc::ptr_eq(
                v.viewer.as_ref().unwrap().image.as_ref().unwrap(),
                &shared
            ));
            v.core.select_topic(None);
            cx.notify();
        });
        settle(&mut cx);
        assert!(view.read_with(&cx, |v, _| v.image_state.images.is_empty()));
        assert!(!cx.update(|w, _| w.has_image_atlas_entry(&other)));
        assert!(cx.update(|w, _| w.has_image_atlas_entry(&shared)));
        click(&mut cx, "close-viewer");
        assert!(!cx.update(|w, _| w.has_image_atlas_entry(&shared)));
    }

    #[gpui::test]
    fn thumbnail_partial_failure_raw_and_clipboard(cx: &mut TestAppContext) {
        let (dir, view, mut cx) = fixture(cx);
        let path = dir.path().join("small.png");
        image::RgbaImage::from_pixel(64, 32, image::Rgba([23, 56, 90, 255]))
            .save(&path)
            .unwrap();
        let path = path.display().to_string();
        let body = r#"{"data":"本地"}"#;
        let id = view.update(&mut cx, |v, cx| {
            let id = pending(v);
            v.core
                .db
                .finish_assistant(
                    id,
                    &AssistantResult {
                        status: Status::Success,
                        http_status: Some(200),
                        error: None,
                        response_body: Some(body.into()),
                        failures: vec!["另一个来源失败".into()],
                        images: vec![ImageRecord {
                            local_path: path.clone(),
                            format: "png".into(),
                            width: Some(64),
                            height: Some(32),
                            source_field: "data".into(),
                            origin: None,
                        }],
                    },
                )
                .unwrap();
            v.core.reload_messages();
            cx.notify();
            id
        });
        settle(&mut cx);
        assert!(cx.debug_bounds("image-partial").is_some());
        assert!(cx.debug_bounds("image-folder").is_some());
        // Reject the external launch at the OS boundary and verify the exact folder and error.
        view.update(&mut cx, |v, _| {
            v.launch_path = |_| Err(std::io::Error::other("mock-open"));
        });
        click(&mut cx, "image-folder");
        view.read_with(&cx, |v, _| {
            assert_eq!(
                v.core.banner,
                Some(format!(
                    "无法打开 {}：mock-open",
                    Path::new(&path).parent().unwrap().display()
                ))
            );
        });
        click(&mut cx, "copy-image");
        assert!(matches!(
            cx.read_from_clipboard().unwrap().entries[0],
            gpui::ClipboardEntry::Image(_)
        ));
        click(&mut cx, "image-raw-toggle");
        assert!(cx.debug_bounds("image-thumbnail").is_none());
        view.read_with(&cx, |v, _| {
            assert_eq!(v.core.body_cache[&id], "{\n  \"data\": \"本地\"\n}")
        });
        click(&mut cx, "copy-response");
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(body)
        );
        click(&mut cx, "image-raw-toggle");
        click(&mut cx, "image-thumbnail");
        view.read_with(&cx, |v, _| {
            let ImageResource::Ready(image) = &v.image_state.images[&path] else {
                panic!("thumbnail")
            };
            let viewer = v.viewer.as_ref().unwrap();
            assert_eq!(viewer.path, path);
            assert!(Arc::ptr_eq(image, viewer.image.as_ref().unwrap()));
        });
    }
}
