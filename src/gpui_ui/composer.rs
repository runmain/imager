//! 生图与聊天独立保存编辑器。全宽 Textarea 自行滚动，悬浮操作独占底部安全区。
use gpui::{App, Div, Entity, Focusable, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme, Disableable, Size,
    button::{Button, ButtonVariants},
    input::{Enter, InputEvent, Textarea, TextareaState},
};

use super::{ImagerView, theme::*};
use crate::core::{AppCore, DraftStore, Page};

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
fn row_limit(window: &Window, cx: &App) -> usize {
    let available = input_max_height(window.viewport_size().height.into())
        - 2. * f32::from(Size::default().input_py());
    ((available / line_height(cx)).floor() as usize).max(3)
}

impl Composer {
    pub(super) fn create(
        scope: ComposerScope,
        core: &AppCore,
        window: &mut Window,
        cx: &mut Context<ImagerView>,
    ) -> Entity<Self> {
        let (drafts, key) = scope.drafts(core);
        let max_rows = row_limit(window, cx);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(match scope {
                    ComposerScope::Image => "描述想生成的图片…",
                    ComposerScope::Chat => "输入消息…",
                })
                .auto_grow(3, max_rows)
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

impl ImagerView {
    pub fn composer(&self, scope: ComposerScope) -> &Entity<Composer> {
        match scope {
            ComposerScope::Image => &self.image_composer,
            ComposerScope::Chat => &self.chat_composer,
        }
    }

    pub fn sync_composers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let limit = row_limit(window, cx);
        for scope in [ComposerScope::Image, ComposerScope::Chat] {
            let (store, key) = scope.drafts(&self.core);
            let composer = self.composer(scope);
            let state = composer.read(cx);
            if state.last_synced_revision == store.revision && state.max_rows == limit {
                continue;
            }
            composer.update(cx, |state, cx| {
                state.input.update(cx, |input, cx| {
                    if state.last_synced_revision != store.revision {
                        // set_value 同时重置选区、滚动和撤销栈，且不发出 Change。
                        input.set_value(store.get(key).to_owned(), window, cx);
                        state.last_synced_revision = store.revision;
                    }
                    if state.max_rows != limit {
                        input.set_auto_grow(3, limit, cx);
                        state.max_rows = limit;
                    }
                });
            });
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
        let input = &self.composer(scope).read(cx).input;
        let focused = input.focus_handle(cx).is_focused(window);
        let blocker = scope.blocker(&self.core);
        let editor = Textarea::new(input)
            .aria_label(label)
            .w_full()
            .appearance(false)
            .bordered(false)
            .text_size(cx.theme().font_size)
            .line_height(px(line_height(cx)))
            .min_h(px(84. - CHROME))
            .max_h(px(input_max_height(height)));
        let action = Button::new(send)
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
            );
        div()
            .flex_none()
            .w_full()
            .px(px(24.))
            .pt(px(6.))
            .pb(px(16.))
            .child(
                div()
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
                    .bg(color(CHAT_BG))
                    .border_1()
                    .border_color(color(if focused { ACCENT } else { BORDER }))
                    .child(editor)
                    .child(
                        div()
                            .absolute()
                            .right(px(14.))
                            .bottom(px(SEND_BOTTOM))
                            .child(action),
                    ),
            )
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
