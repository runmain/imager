//! 生图与聊天独立保存编辑器。全宽 Textarea 自行滚动，悬浮操作独占底部安全区。
use gpui::{
    App, ClipboardEntry, ClipboardItem, Div, Entity, ExternalPaths, Focusable, Window, div,
    prelude::*, px,
};
use gpui_component::{
    ActiveTheme, Disableable, IconName, Size,
    button::{Button, ButtonVariants},
    input::{Enter, InputEvent, Textarea, TextareaState},
};

use super::{ImagerView, image_page::ImageResource, theme::*};
use crate::core::{AppCore, DraftStore, Page};
use crate::db::ImageMode;
use crate::storage::AttachmentKind;
use gpui::img;

const CHIP_BAR_HEIGHT: f32 = 36.;
const SEND_HEIGHT: f32 = 28.;
const SEND_BOTTOM: f32 = 8.;
const SAFE_AREA: f32 = SEND_HEIGHT + SEND_BOTTOM + 2.;
const CHROME: f32 = SAFE_AREA + 2.; // top and bottom borders

pub fn composer_max_height(window_height: f32) -> f32 {
    (window_height * 0.28).clamp(120., 220.)
}

pub fn input_max_height(window_height: f32) -> f32 {
    composer_max_height(window_height) - CHROME
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerScope {
    Image,
    Chat,
}

impl ComposerScope {
    fn drafts(self, core: &AppCore) -> (&DraftStore, Option<i64>) {
        match self {
            Self::Image => (&core.topic_drafts, core.current_topic),
            Self::Chat => (&core.conversation_drafts, core.current_conversation),
        }
    }

    fn blocker(self, core: &AppCore) -> Option<&'static str> {
        match self {
            Self::Image => core.send_blocker(),
            Self::Chat => core.talk_send_blocker(),
        }
    }

    fn is_active(self, page: Page) -> bool {
        matches!(
            (self, page),
            (Self::Image, Page::Chat) | (Self::Chat, Page::Talk)
        )
    }
}

pub struct Composer {
    pub input: Entity<TextareaState>,
    pub last_synced_revision: u64,
    max_rows: usize,
}

fn line_height(cx: &App) -> f32 {
    (f32::from(cx.theme().font_size) * 1.4).ceil()
}

// Textarea 用行数作为内部最小高度，因而仅裁剪外框会让末行落在视口外。
fn row_limit(editor_height: f32, cx: &App) -> usize {
    let available = editor_height - 2. * f32::from(Size::default().input_py());
    ((available / line_height(cx)).floor() as usize).max(1)
}

impl Composer {
    pub(super) fn create(
        scope: ComposerScope,
        core: &AppCore,
        window: &mut Window,
        cx: &mut Context<ImagerView>,
    ) -> Entity<Self> {
        let (drafts, key) = scope.drafts(core);
        let max_rows = row_limit(input_max_height(window.viewport_size().height.into()), cx);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(match scope {
                    ComposerScope::Image => "描述想生成的图片…",
                    ComposerScope::Chat => "输入消息…",
                })
                .auto_grow(3.min(max_rows), max_rows)
                .submit_on_enter(true)
                .default_value(drafts.get(key).to_owned())
        });
        cx.subscribe_in(
            &input,
            window,
            move |view, input, event: &InputEvent, window, cx| {
                let editor = input.read(cx);
                match event {
                    InputEvent::Change => {
                        // 已切换槽位但尚未同步时，不把排队中的旧编辑写到新对象。
                        if scope.drafts(&view.core).0.revision
                            != view.composer(scope).read(cx).last_synced_revision
                        {
                            return;
                        }
                        let value = editor.value().to_string();
                        let core = &mut view.core;
                        match scope {
                            ComposerScope::Image => {
                                core.topic_drafts.set(core.current_topic, value)
                            }
                            ComposerScope::Chat => core
                                .conversation_drafts
                                .set(core.current_conversation, value),
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    } if !window.modifiers().modified() && !editor.is_composing() => {
                        view.send_composer(scope, window, cx);
                    }
                    InputEvent::Focus | InputEvent::Blur => cx.notify(),
                    _ => {}
                }
            },
        )
        .detach();
        cx.new(|_| Self {
            input,
            last_synced_revision: drafts.revision,
            max_rows,
        })
    }
}

pub(super) fn attachment_chips(
    chat_attachments: &[crate::db::NewAttachment],
    editing: bool,
    cx: &Context<ImagerView>,
) -> impl IntoElement + use<> {
    let row_id = if editing {
        "chat-edit-attachments"
    } else {
        "chat-draft-attachments"
    };
    div()
        .id(row_id)
        .debug_selector(move || row_id.into())
        .w_full()
        .h(px(CHIP_BAR_HEIGHT))
        .px(px(10.))
        .pt(px(6.))
        .flex()
        .items_center()
        .gap(px(6.))
        .overflow_x_scroll()
        .children(chat_attachments.iter().enumerate().map(|(idx, att)| {
            let tag = match att.kind {
                AttachmentKind::Image => "图",
                AttachmentKind::Pdf => "PDF",
                AttachmentKind::Text => "文",
            };
            div()
                .id(("chat-draft-att", idx))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(8.))
                .h(px(26.))
                .rounded(px(6.))
                .bg(surface(PANEL_BG, cx))
                .border_1()
                .border_color(surface(BORDER, cx))
                .text_size(px(12.))
                .child(div().text_color(surface(ACCENT_HOVER, cx)).child(tag))
                .child(div().max_w(px(140.)).truncate().child(att.filename.clone()))
                .child(
                    Button::new(("chat-remove-att", idx))
                        .debug_selector(move || {
                            if editing {
                                format!("chat-edit-remove-{idx}")
                            } else {
                                format!("chat-remove-attachment-{idx}")
                            }
                        })
                        .ghost()
                        .size(px(18.))
                        .px_0()
                        .accessibility_label("移除附件")
                        .child("×")
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if editing {
                                if let Some(edit) = &mut v.chat_state.editing_message
                                    && idx < edit.attachments.len()
                                {
                                    edit.attachments.remove(idx);
                                }
                            } else {
                                v.core.remove_chat_attachment(idx);
                            }
                            cx.notify();
                        })),
                )
        }))
}

impl ImagerView {
    pub fn composer(&self, scope: ComposerScope) -> &Entity<Composer> {
        match scope {
            ComposerScope::Image => &self.image_composer,
            ComposerScope::Chat => &self.chat_composer,
        }
    }

    pub fn sync_composers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for scope in [ComposerScope::Image, ComposerScope::Chat] {
            let (store, key) = scope.drafts(&self.core);
            let composer = self.composer(scope);
            if composer.read(cx).last_synced_revision != store.revision {
                composer.update(cx, |state, cx| {
                    // set_value 同时重置选区、滚动和撤销栈，且不发出 Change。
                    state.input.update(cx, |input, cx| {
                        input.set_value(store.get(key).to_owned(), window, cx);
                    });
                    state.last_synced_revision = store.revision;
                });
            }
        }
    }

    fn send_composer(&mut self, scope: ComposerScope, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.composer(scope).read(cx);
        if !scope.is_active(self.core.page)
            || scope.blocker(&self.core).is_some()
            || self.has_modal()
            || self.viewer.is_some()
            || editor.input.read(cx).is_composing()
            || editor.last_synced_revision != scope.drafts(&self.core).0.revision
        {
            return;
        }
        match scope {
            ComposerScope::Image => self.core.send(),
            ComposerScope::Chat => self.core.send_chat(),
        }
        self.sync_composers(window, cx);
        cx.notify();
    }

    fn paste_clipboard_item_for_chat(
        &mut self,
        item: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> bool {
        let image = item.entries.iter().find_map(|entry| match entry {
            ClipboardEntry::Image(img) => Some(img.clone()),
            _ => None,
        });
        let Some(image) = image else {
            return false;
        };
        let ext = match image.format {
            gpui::ImageFormat::Png => "png",
            gpui::ImageFormat::Jpeg => "jpg",
            gpui::ImageFormat::Webp => "webp",
            gpui::ImageFormat::Gif => "gif",
            _ => "png",
        };
        let name = format!("clipboard.{ext}");
        let added = self.core.add_chat_attachment_bytes(&name, image.bytes());
        cx.notify();
        added
    }

    pub fn paste_clipboard_image_for_chat(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        self.paste_clipboard_item_for_chat(&item, cx)
    }

    pub fn pick_chat_attachments(&mut self, cx: &mut Context<Self>) {
        self.pick_chat_files(None, cx);
    }

    pub(super) fn pick_chat_files(
        &mut self,
        editor: Option<Entity<TextareaState>>,
        cx: &mut Context<Self>,
    ) {
        let conversation = self.core.current_conversation;
        let assistant = self.core.talk_assistant;
        let pick = cx
            .background_executor()
            .spawn(async { rfd::FileDialog::new().pick_files() });
        cx.spawn(async move |view, cx| {
            if let Some(paths) = pick.await {
                let _ = view.update(cx, |v, cx| {
                    if conversation != v.core.current_conversation
                        || assistant != v.core.talk_assistant
                    {
                        return;
                    }
                    if let Some(editor) = editor {
                        // 文件对话框返回时，原来的编辑器可能已取消或已被替换。
                        let Some(edit) = v
                            .chat_state
                            .editing_message
                            .as_mut()
                            .filter(|e| e.editor == editor)
                        else {
                            return;
                        };
                        for path in paths {
                            match v.core.import_chat_attachment(&edit.attachments, &path) {
                                Ok(file) => edit.attachments.push(file),
                                Err(error) => v.core.report(error),
                            }
                        }
                    } else {
                        for path in paths {
                            v.core.add_chat_attachment_file(&path);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn paste_clipboard_item_for_topic(
        &mut self,
        item: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> bool {
        let image = item.entries.iter().find_map(|entry| match entry {
            ClipboardEntry::Image(img) => Some(img.clone()),
            _ => None,
        });
        let Some(image) = image else {
            return false;
        };
        let ext = match image.format {
            gpui::ImageFormat::Png => "png",
            gpui::ImageFormat::Jpeg => "jpg",
            gpui::ImageFormat::Webp => "webp",
            gpui::ImageFormat::Gif => "gif",
            _ => "png",
        };
        let name = format!("clipboard.{ext}");
        let added = self.core.add_topic_reference_bytes(&name, image.bytes());
        if added && self.core.image_mode == ImageMode::Generate {
            self.core.set_image_mode(ImageMode::Edit);
        }
        cx.notify();
        added
    }

    pub fn paste_clipboard_image_for_topic(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        self.paste_clipboard_item_for_topic(&item, cx)
    }

    pub fn pick_topic_references(&mut self, cx: &mut Context<Self>) {
        let pick = cx.background_executor().spawn(async {
            rfd::FileDialog::new()
                .add_filter("图片", &["png", "jpg", "jpeg", "webp", "gif"])
                .pick_files()
        });
        cx.spawn(async move |view, cx| {
            if let Some(paths) = pick.await {
                let _ = view.update(cx, |v, cx| {
                    for path in paths {
                        v.core.add_topic_reference_file(&path);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn pick_topic_mask(&mut self, cx: &mut Context<Self>) {
        let pick = cx.background_executor().spawn(async {
            rfd::FileDialog::new()
                .add_filter("PNG 蒙版", &["png"])
                .pick_file()
        });
        cx.spawn(async move |view, cx| {
            if let Some(path) = pick.await {
                let _ = view.update(cx, |v, cx| {
                    v.core.set_topic_mask_file(&path);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn render_image_composer(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.render_composer(ComposerScope::Image, window, cx)
    }

    pub fn render_chat_composer(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.render_composer(ComposerScope::Chat, window, cx)
    }

    fn render_composer(
        &self,
        scope: ComposerScope,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (card, send, label) = match scope {
            ComposerScope::Image => ("image-composer", "image-send", "图片描述"),
            ComposerScope::Chat => ("chat-composer", "chat-send", "消息内容"),
        };
        let height = window.viewport_size().height.into();
        let image_input = (scope == ComposerScope::Image).then(|| self.core.image_input());
        let blocker = match &image_input {
            Some(input) => self.core.send_blocker_for(input),
            None => self.core.talk_send_blocker(),
        };
        let chat_attachments = if scope == ComposerScope::Chat {
            self.core
                .chat_attachments_draft
                .get(self.core.current_conversation)
        } else {
            &[]
        };
        let topic_refs = image_input
            .as_ref()
            .filter(|i| !i.automatic)
            .map(|i| i.references.as_slice())
            .unwrap_or_default();
        let topic_mask = image_input.as_ref().and_then(|i| i.mask.as_ref());
        let has_chip_bar =
            !chat_attachments.is_empty() || !topic_refs.is_empty() || topic_mask.is_some();
        let att_bar_height = if has_chip_bar { CHIP_BAR_HEIGHT } else { 0. };
        let editor_height = (input_max_height(height) - att_bar_height).max(40.);
        let limit = row_limit(editor_height, cx);
        let composer = self.composer(scope);
        if composer.read(cx).max_rows != limit {
            composer.update(cx, |state, cx| {
                state.input.update(cx, |input, cx| {
                    input.set_auto_grow(3.min(limit), limit, cx);
                });
                state.max_rows = limit;
            });
        }
        let input = &composer.read(cx).input;
        let focused = input.focus_handle(cx).is_focused(window);
        let mut editor = Textarea::new(input)
            .aria_label(label)
            .w_full()
            .appearance(false)
            .bordered(false)
            .text_size(cx.theme().font_size)
            .line_height(px(line_height(cx)))
            .min_h(px((84. - CHROME - att_bar_height).max(24.)))
            .max_h(px(editor_height));
        let view = cx.entity().downgrade();
        editor = match scope {
            ComposerScope::Chat => editor.on_paste(move |item, _, cx| {
                view.update(cx, |view, cx| view.paste_clipboard_item_for_chat(item, cx))
                    .unwrap_or(false)
            }),
            ComposerScope::Image => editor.on_paste(move |item, _, cx| {
                view.update(cx, |view, cx| view.paste_clipboard_item_for_topic(item, cx))
                    .unwrap_or(false)
            }),
        };
        let chat_streaming_id = (scope == ComposerScope::Chat)
            .then_some(self.core.current_conversation)
            .flatten()
            .filter(|id| self.core.chatting.contains(id));
        let image_generating_id = (scope == ComposerScope::Image)
            .then_some(self.core.current_topic)
            .flatten()
            .filter(|id| self.core.generating.contains(id));
        let stop_square = |id: &'static str| {
            Button::new(id)
                .debug_selector(move || id.into())
                .size(px(SEND_HEIGHT))
                .px_0()
                .rounded(px(7.))
                .danger()
                .accessibility_label("停止生成")
                .tooltip("停止生成")
                .child(div().size(px(10.)).rounded(px(2.)).bg(color(CHAT_BG)))
        };
        let action = if let Some(conv_id) = chat_streaming_id {
            stop_square("chat-stop").on_click(cx.listener(move |view, _, _, cx| {
                view.core.stop_chat(conv_id);
                cx.notify();
            }))
        } else if let Some(topic_id) = image_generating_id {
            stop_square("image-stop").on_click(cx.listener(move |view, _, _, cx| {
                view.core.stop_generation(topic_id);
                cx.notify();
            }))
        } else {
            Button::new(send)
                .debug_selector(|| send.into())
                .label("发送")
                .h(px(SEND_HEIGHT))
                .min_w(px(58.))
                .rounded(px(14.))
                .primary()
                .disabled(blocker.is_some())
                .tooltip(blocker.unwrap_or("Enter 发送，Shift+Enter 换行"))
                .on_click(
                    cx.listener(move |view, _, window, cx| view.send_composer(scope, window, cx)),
                )
        };
        let mut inner = div()
            .id(card)
            .debug_selector(|| card.into())
            // Input emits PressEnter then propagates submit actions. Consume them
            // here so the platform cannot insert a second newline as text input.
            .on_action(|_: &Enter, _, cx| cx.stop_propagation())
            .relative()
            .w_full()
            .pb(px(SAFE_AREA))
            .min_h(px(84.))
            .max_h(px(composer_max_height(height)))
            .rounded(px(CARD_RADIUS))
            .bg(surface(CHAT_BG, cx))
            .border_1()
            .border_color(if focused {
                color(ACCENT)
            } else {
                surface(BORDER, cx)
            });

        if scope == ComposerScope::Chat {
            inner = inner.on_drop(cx.listener(|view, paths: &ExternalPaths, _, cx| {
                for path in paths.paths() {
                    view.core.add_chat_attachment_file(path);
                }
                cx.notify();
            }));
            if !chat_attachments.is_empty() {
                inner = inner.child(attachment_chips(chat_attachments, false, cx));
            }
        } else {
            // Image composer: support drag-drop, Cmd+V clipboard image paste & reference chip bar
            inner = inner.on_drop(cx.listener(|view, paths: &ExternalPaths, _, cx| {
                let mut any = false;
                for path in paths.paths() {
                    any |= view.core.add_topic_reference_file(path);
                }
                if any && view.core.image_mode == ImageMode::Generate {
                    view.core.set_image_mode(ImageMode::Edit);
                }
                cx.notify();
            }));
            if !topic_refs.is_empty() || topic_mask.is_some() {
                let mut chips = div()
                    .id("image-draft-references")
                    .debug_selector(|| "image-draft-references".into())
                    .w_full()
                    .h(px(CHIP_BAR_HEIGHT))
                    .px(px(10.))
                    .pt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .overflow_x_scroll()
                    .children(topic_refs.iter().enumerate().map(|(idx, r)| {
                        div()
                            .id(("image-draft-ref", idx))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(8.))
                            .h(px(26.))
                            .rounded(px(6.))
                            .bg(surface(PANEL_BG, cx))
                            .border_1()
                            .border_color(surface(BORDER, cx))
                            .text_size(px(12.))
                            .children(match self.image_state.images.get(&r.local_path) {
                                Some(ImageResource::Ready(data)) => {
                                    Some(img(data.clone()).size(px(20.)).rounded(px(4.)))
                                }
                                _ => None,
                            })
                            .child(div().text_color(surface(ACCENT_HOVER, cx)).child("参考图"))
                            .child(div().max_w(px(130.)).truncate().child(r.filename.clone()))
                            .child(
                                Button::new(("image-remove-ref", idx))
                                    .debug_selector(move || format!("image-remove-ref-{idx}"))
                                    .ghost()
                                    .size(px(18.))
                                    .px_0()
                                    .accessibility_label("移除参考图")
                                    .child("×")
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.core.remove_topic_reference(idx);
                                        cx.notify();
                                    })),
                            )
                    }));
                if let Some(mask) = topic_mask {
                    chips = chips.child(
                        div()
                            .id("image-draft-mask")
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(8.))
                            .h(px(26.))
                            .rounded(px(6.))
                            .bg(surface(WARN_BG, cx))
                            .border_1()
                            .border_color(color(WARN))
                            .text_size(px(12.))
                            .child(div().text_color(color(WARN)).child("蒙版"))
                            .child(
                                div()
                                    .max_w(px(120.))
                                    .truncate()
                                    .child(mask.filename.clone()),
                            )
                            .child(
                                Button::new("image-remove-mask")
                                    .debug_selector(|| "image-remove-mask".into())
                                    .ghost()
                                    .size(px(18.))
                                    .px_0()
                                    .accessibility_label("移除蒙版")
                                    .child("×")
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.core.clear_topic_mask();
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                inner = inner.child(chips);
            }
        }

        inner = inner.child(editor);

        if scope == ComposerScope::Chat {
            inner = inner.child(
                div()
                    .absolute()
                    .left(px(10.))
                    .bottom(px(SEND_BOTTOM))
                    .child(
                        icon_button("chat-attach-btn", IconName::Plus, "添加附件", cx)
                            .debug_selector(|| "chat-attach-btn".into())
                            .disabled(chat_streaming_id.is_some())
                            .on_click(cx.listener(|v, _, _, cx| v.pick_chat_attachments(cx))),
                    ),
            );
        } else if let Some(input) = &image_input {
            let auto_prev = input.references.first().filter(|_| input.automatic);
            let destination = self
                .core
                .chat_model
                .as_ref()
                .and_then(|(id, _)| self.core.provider(*id))
                .map_or("未选供应商", |p| p.name.as_str());
            let action = if input.mode == ImageMode::Chat {
                "对话改图"
            } else {
                input.mode.label()
            };
            let mut tools = div()
                .absolute()
                .left(px(10.))
                .bottom(px(SEND_BOTTOM))
                .flex()
                .items_center()
                .gap(px(6.));
            if self.core.image_mode != ImageMode::Generate {
                tools = tools.child(
                    icon_button("image-ref-btn", IconName::Plus, "添加参考图", cx)
                        .debug_selector(|| "image-ref-btn".into())
                        .on_click(cx.listener(|v, _, _, cx| v.pick_topic_references(cx))),
                );
            }
            if self.core.image_mode == ImageMode::Edit {
                tools = tools.child(
                    Button::new("image-mask-btn")
                        .debug_selector(|| "image-mask-btn".into())
                        .label(if topic_mask.is_some() {
                            "更换蒙版"
                        } else {
                            "蒙版"
                        })
                        .h(px(28.))
                        .px(px(8.))
                        .ghost()
                        .text_size(px(12.))
                        .tooltip("选择 PNG 透明蒙版图（可选）")
                        .on_click(cx.listener(|v, _, _, cx| v.pick_topic_mask(cx))),
                );
            }
            if let Some(prev) = auto_prev {
                let thumb = match self.image_state.images.get(&prev.local_path) {
                    Some(ImageResource::Ready(data)) => Some(
                        img(data.clone())
                            .size(px(20.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(surface(BORDER, cx)),
                    ),
                    _ => None,
                };
                tools = tools.child(
                    div()
                        .debug_selector(|| "image-auto-prev-hint".into())
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(6.))
                        .h(px(24.))
                        .rounded(px(6.))
                        .bg(surface(PANEL_BG, cx))
                        .border_1()
                        .border_color(surface(BORDER, cx))
                        .text_size(px(11.))
                        .text_color(surface(MUTED, cx))
                        .children(thumb)
                        .child("沿用上图"),
                );
            }
            tools = tools.child(
                div()
                    .debug_selector(|| "image-effective-mode".into())
                    .text_size(px(12.))
                    .text_color(surface(MUTED, cx))
                    .max_w(px(180.))
                    .truncate()
                    .child(format!("本次{action} · {destination}")),
            );
            inner = inner.child(tools);
        }

        inner = inner.child(
            div()
                .absolute()
                .right(px(14.))
                .bottom(px(SEND_BOTTOM))
                .child(action),
        );

        div()
            .flex_none()
            .w_full()
            .px(px(24.))
            .pt(px(6.))
            .pb(px(16.))
            .child(inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composer_height_clamps_for_all_supported_window_sizes() {
        // gpui-migration-and-groups AC-001 / BN-001
        for (window, expected) in [
            (0.0, 120.0),
            (600.0, 168.0),
            (820.0, 220.0),
            (1400.0, 220.0),
        ] {
            assert_eq!(composer_max_height(window), expected);
            assert_eq!(input_max_height(window), expected - 40.0);
        }
    }
}
