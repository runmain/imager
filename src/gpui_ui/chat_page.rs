//! 助手和对话由 Core 选择；聊天页只保留当前消息流的排版与滚动状态。
use super::{GroupScope, ImagerView, markdown, sidebar_groups, theme::*};
use crate::core::{AppCore, Page, SettingsTab, TalkTab};
use crate::db::{Assistant, ChatMessage, Role, Status};
use gpui::{
    Anchor, AnyElement, Div, FontWeight, ScrollHandle, Window, div, point, prelude::*, px, relative,
};
use gpui_component::{
    ActiveTheme, IconName, Sizable,
    button::Button,
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    spinner::Spinner,
};

#[derive(Default)]
pub struct ChatPageState {
    pub markdown_cache: markdown::Cache,
    pub message_scroll: ScrollHandle,
    pub last_stream_len: usize,
    pub last_conversation: Option<i64>,
    last_message: Option<(i64, Status)>,
    following: bool,
}

pub fn render(
    view: &mut ImagerView,
    window: &mut Window,
    cx: &mut Context<ImagerView>,
) -> AnyElement {
    let core = &view.core;
    let assistant = core
        .assistants
        .iter()
        .find(|a| Some(a.id) == core.talk_assistant);
    let name = assistant.map_or("未选择助手", |a| a.name.as_str());
    let sidebar = match core.talk_tab {
        TalkTab::Assistants => assistant_list(core, cx),
        TalkTab::Conversations => sidebar_groups::render(view, GroupScope::Chat, window, cx),
    };
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .font_family(cx.theme().font_family.clone())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(240.))
                .h_full()
                .bg(color(PANEL_BG))
                .border_r_1()
                .border_color(color(BORDER))
                .child(tabs(core.talk_tab, cx))
                .child(sidebar),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .h_full()
                .child(header(core, name, cx))
                .child(messages(core, &mut view.chat_state, assistant, window, cx))
                .child(view.render_chat_composer(window, cx)),
        )
        .into_any_element()
}

fn tabs(active: TalkTab, cx: &Context<ImagerView>) -> Div {
    div()
        .h(px(TOOLBAR_HEIGHT))
        .flex()
        .flex_none()
        .items_center()
        .px(px(12.))
        .child(
            segmented_track().w_full().children(
                [
                    (TalkTab::Assistants, "助手", "assistants"),
                    (TalkTab::Conversations, "话题", "conversations"),
                ]
                .into_iter()
                .map(|(tab, label, id)| {
                    segment(id, label, tab == active)
                        .flex_1()
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.core.talk_tab = tab;
                            cx.notify();
                        }))
                }),
            ),
        )
}

fn avatar(name: &str) -> Div {
    let initial: String = name
        .trim()
        .chars()
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    div()
        .flex_none()
        .size(px(30.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(color(ACCENT_BG))
        .text_color(color(ACCENT_HOVER))
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(14.))
        .child(initial)
}

fn summary(assistant: &Assistant) -> String {
    let prompt = assistant.system_prompt.trim();
    if prompt.is_empty() {
        "未设置系统提示词".into()
    } else {
        prompt
            .chars()
            .take(120)
            .collect::<String>()
            .replace(['\r', '\n'], " ")
    }
}

fn assistant_list(core: &AppCore, cx: &Context<ImagerView>) -> AnyElement {
    div()
        .id("assistant-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(8.))
        .pb(px(12.))
        .children(core.assistants.iter().map(|a| {
            let id = a.id;
            let selected = core.talk_assistant == Some(id);
            let select =
                move |v: &mut ImagerView, window: &mut Window, cx: &mut Context<ImagerView>| {
                    v.core.select_assistant(Some(id));
                    v.sync_composers(window, cx);
                    cx.notify();
                };
            div()
                .id(("assistant", id as u64))
                .debug_selector(|| format!("chat-assistant-{id}"))
                .role(gpui::Role::Button)
                .aria_label(a.name.clone())
                .aria_selected(selected)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(9.))
                .p(px(9.))
                .mb(px(4.))
                .rounded(px(CARD_RADIUS))
                .border_1()
                .border_color(color(if selected { BORDER } else { PANEL_BG }))
                .when(selected, |d| {
                    d.bg(color(CHAT_BG)).text_color(color(ACCENT_HOVER))
                })
                .hover(|d| d.bg(color(ACCENT_BG)))
                .focus_visible(|d| d.border_color(color(ACCENT)))
                .child(avatar(&a.name))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(a.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .mt(px(3.))
                                .text_size(px(12.))
                                .text_color(color(MUTED))
                                .child(summary(a)),
                        ),
                )
                .on_click(cx.listener(move |v, _, window, cx| select(v, window, cx)))
                .on_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
                    if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                        select(v, window, cx);
                    }
                }))
        }))
        .into_any_element()
}

fn header(core: &AppCore, name: &str, cx: &Context<ImagerView>) -> Div {
    let title = core
        .conversations
        .iter()
        .find(|c| Some(c.id) == core.current_conversation)
        .map_or(crate::title::DEFAULT_CONVERSATION_TITLE, |c| {
            c.title.as_str()
        });
    div()
        .debug_selector(|| "chat-options".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .px(px(20.))
        .h(px(TOOLBAR_HEIGHT))
        .border_b_1()
        .border_color(color(BORDER_LIGHT))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color(MUTED))
                .text_size(px(12.))
                .child(format!("助手 · {name}")),
        )
        .child(model_picker(core, cx))
}

fn model_picker(core: &AppCore, cx: &Context<ImagerView>) -> AnyElement {
    let models = core.talk_models();
    if models.is_empty() {
        return div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(color(WARN))
                    .child("暂无可用聊天模型"),
            )
            .child(
                Button::new("chat-model-settings")
                    .debug_selector(|| "chat-model-settings".into())
                    .label("前往设置")
                    .small()
                    .outline()
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.core.settings_tab = SettingsTab::Providers;
                        v.navigate(Page::Settings, cx);
                    })),
            )
            .into_any_element();
    }
    let selected = core.talk_model.clone();
    let current = models.iter().find(|(id, _, model)| {
        selected
            .as_ref()
            .is_some_and(|(p, m)| p == id && m == model)
    });
    let (label, tooltip) = current.map_or_else(
        || ("选择模型".into(), "选择聊天模型".into()),
        |(_, provider, model)| (model.clone(), format!("{provider} / {model}")),
    );
    let view = cx.weak_entity();
    Button::new("chat-model")
        .debug_selector(|| "chat-model".into())
        .w(px(216.))
        .flex_none()
        .h(px(CONTROL_HEIGHT))
        .accessibility_label("聊天模型")
        .child(
            div()
                .flex()
                .items_center()
                .w_full()
                .min_w_0()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(
                    gpui_component::Icon::new(IconName::ChevronDown)
                        .size(px(14.))
                        .text_color(color(MUTED)),
                ),
        )
        .tooltip(tooltip)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let mut menu = menu.min_w(px(216.)).max_w(px(400.)).scrollable(true);
            for (id, provider, model) in &models {
                let view = view.clone();
                let choice = (*id, model.clone());
                menu = menu.item(
                    PopupMenuItem::new(format!("{provider} / {model}"))
                        .checked(selected.as_ref() == Some(&choice))
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |v, cx| {
                                v.core.talk_model = Some(choice.clone());
                                v.core.ensure_talk_model();
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

// A delta is ephemeral: once the reply finishes the stored body is authoritative.
fn content<'a>(core: &'a AppCore, message: &'a ChatMessage) -> &'a str {
    if message.status == Status::Pending
        && let Some(delta) = core.streaming.get(&message.id)
    {
        return delta;
    }
    &message.content
}

impl ChatPageState {
    fn follow_tail(&mut self, core: &AppCore, window: &Window, cx: &Context<ImagerView>) {
        let last = core.chat_messages.last();
        let key = last.map(|m| (m.id, m.status));
        let len = last
            .filter(|m| m.status == Status::Pending)
            .map_or(0, |m| content(core, m).len());
        let switched = self.last_conversation != core.current_conversation;
        let changed = switched || key != self.last_message || len > self.last_stream_len;
        if switched {
            self.markdown_cache = markdown::Cache::default();
            self.message_scroll.set_offset(Default::default());
        }
        if last.is_none() {
            self.following = false;
        } else if changed || self.following {
            // 新高度要到布局后才能获知。每帧追随最新的底边，流式更新共用一次动画。
            let y = self.message_scroll.offset().y;
            let distance = self.message_scroll.max_offset().y + y;
            self.following = !cx.reduce_motion() && (changed || distance > px(1.));
            if self.following {
                if !switched {
                    self.message_scroll
                        .set_offset(point(px(0.), y - distance * 0.45));
                }
                window.request_animation_frame();
            } else {
                self.message_scroll.scroll_to_bottom();
            }
        }
        self.last_conversation = core.current_conversation;
        self.last_message = key;
        self.last_stream_len = len;
    }
}

fn messages(
    core: &AppCore,
    state: &mut ChatPageState,
    assistant: Option<&Assistant>,
    window: &Window,
    cx: &Context<ImagerView>,
) -> AnyElement {
    state.follow_tail(core, window, cx);
    if core.chat_messages.is_empty() {
        return div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .debug_selector(|| "chat-empty".into())
            .child(
                div()
                    .max_w(relative(0.85))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(9.))
                    .when_some(assistant, |d, a| {
                        d.child(avatar(&a.name))
                            .child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(a.name.clone()),
                            )
                            .when(!a.system_prompt.trim().is_empty(), |d| {
                                d.child(
                                    div()
                                        .max_w_full()
                                        .truncate()
                                        .text_color(color(MUTED))
                                        .child(summary(a)),
                                )
                            })
                    })
                    .child(
                        div()
                            .text_color(color(MUTED))
                            .child(if assistant.is_some() {
                                "输入消息开始对话，Shift + Enter 换行"
                            } else {
                                "请先在左侧选择助手"
                            }),
                    ),
            )
            .into_any_element();
    }
    let mut model = None;
    div()
        .id("chat-messages")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(&state.message_scroll)
        .vertical_scrollbar(&state.message_scroll)
        .child(
            div()
                .w_full()
                .px(px(24.))
                .py(px(16.))
                .children(core.chat_messages.iter().map(|message| {
                    let body = content(core, message);
                    let user = message.role == Role::User;
                    let mut row = div()
                        .id(("chat-message", message.id as u64))
                        .flex()
                        .flex_col()
                        .w_full()
                        .min_w_0()
                        .gap(px(6.))
                        .mb(px(16.));
                    if user {
                        model = message.model_id.as_deref();
                        row = row.items_end().child(
                            div()
                                .max_w(relative(0.75))
                                .min_w_0()
                                .px(px(14.))
                                .py(px(10.))
                                .bg(color(USER_BUBBLE))
                                .rounded(px(CARD_RADIUS))
                                .line_height(relative(1.6))
                                .child(body.to_owned()),
                        );
                    } else {
                        let label = message.model_id.as_deref().or(model).unwrap_or("助手");
                        row = row.child(reply_header(label, &message.created_at));
                        if !body.is_empty() {
                            let blocks = state.markdown_cache.get(message.id, body);
                            row = row.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .bg(color(ASSISTANT_BUBBLE))
                                    .border_1()
                                    .border_color(color(ASSISTANT_BORDER))
                                    .rounded(px(CARD_RADIUS))
                                    .px(px(16.))
                                    .py(px(12.))
                                    .child(markdown::render_blocks(&blocks, window, cx)),
                            );
                        }
                        row = row.children(status_line(message, body.is_empty()));
                    }
                    if !body.is_empty() {
                        let id = message.id;
                        let (selector, action) = if user {
                            ("chat-copy-message", "复制消息")
                        } else {
                            ("chat-copy-reply", "复制回复")
                        };
                        row = row.child(
                            icon_button(selector, IconName::Copy, action, cx)
                                .debug_selector(|| selector.into())
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if let Some(m) =
                                        v.core.chat_messages.iter().find(|m| m.id == id)
                                    {
                                        v.copy_text(content(&v.core, m).to_owned(), "已复制", cx);
                                    }
                                })),
                        );
                    }
                    row
                })),
        )
        .into_any_element()
}

fn reply_header(model: &str, time: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(avatar(model.rsplit('/').next().unwrap_or(model)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(model.to_owned()),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(color(MUTED))
                        .child(time.to_owned()),
                ),
        )
}

fn status_line(message: &ChatMessage, empty: bool) -> Option<Div> {
    match message.status {
        Status::Pending => Some(
            div()
                .debug_selector(|| "chat-pending".into())
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(color(MUTED))
                .child(Spinner::new().xsmall().color(color(ACCENT)))
                .child(if empty {
                    "思考中…"
                } else {
                    "生成中…"
                }),
        ),
        Status::Error | Status::Interrupted => {
            let (selector, label, fg, bg) = if message.status == Status::Interrupted {
                ("chat-interrupted", "回复已中断", WARN, WARN_BG)
            } else {
                ("chat-error", "回复失败", ERROR, ERROR_BG)
            };
            let text = match message.error.as_deref().filter(|s| !s.trim().is_empty()) {
                Some(reason) => format!("{label}：{reason}"),
                None => label.to_owned(),
            };
            Some(
                div()
                    .debug_selector(|| selector.into())
                    .p(px(10.))
                    .rounded(px(CARD_RADIUS))
                    .bg(color(bg))
                    .text_color(color(fg))
                    .child(text),
            )
        }
        Status::Success => None,
    }
}

#[cfg(test)]
pub(super) mod tests {
    // gpui-migration-and-groups: AC-001/002/004/005/006, BN-001/002/006.
    use super::*;
    use crate::core::{Page, SettingsTab};
    use crate::db::{Db, ProviderKind, Status};
    use gpui::{Entity, TestAppContext, VisualTestContext, size};

    pub(crate) fn fixture(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<ImagerView>, VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = Db::open(&dir.path().join("talk.db")).unwrap();
        let mut view = None;
        let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let app = cx.new(|cx| {
                let mut view = ImagerView::new(db, None, window, cx);
                view.core.page = Page::Talk;
                view
            });
            view = Some(app.clone());
            gpui_component::Root::new(app, window, cx)
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        settle(&mut visual);
        (dir, view.unwrap(), visual)
    }

    pub(crate) fn settle(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|w, cx| w.draw(cx).clear(cx));
        cx.run_until_parked();
    }

    pub(crate) fn click(cx: &mut VisualTestContext, selector: &'static str) {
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

    pub(crate) fn reply(v: &mut ImagerView, text: &str) -> i64 {
        v.core.new_conversation();
        let id = v.core.current_conversation.unwrap();
        let message = v.core.db.add_chat_pending(id).unwrap();
        v.core
            .db
            .finish_chat(message, Status::Success, text, Some(200), None)
            .unwrap();
        v.core.reload_chat_messages();
        message
    }

    #[gpui::test]
    fn assistant_switch_loads_only_its_groups_conversation_and_draft(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        let (assistant, group, conversation) = view.update(&mut cx, |v, cx| {
            let core = &mut v.core;
            core.create_conversation_group("甲组");
            core.new_conversation();
            core.conversation_drafts
                .set(core.current_conversation, "甲稿".into());
            let assistant = core.db.add_assistant("乙", "逐项解释\n用短句").unwrap();
            let group = core
                .db
                .create_conversation_group(assistant, "乙组")
                .unwrap();
            let conversation = core
                .db
                .create_conversation_in_group(assistant, Some(group))
                .unwrap()
                .id;
            core.conversation_drafts
                .set(Some(conversation), "乙稿".into());
            core.reload_assistants();
            cx.notify();
            (assistant, group, conversation)
        });
        settle(&mut cx);
        assert!(cx.debug_bounds("chat-empty").is_some());
        click(&mut cx, "chat-assistant-2");
        assert!(cx.debug_bounds("new-group").is_some());
        view.read_with(&cx, |v, cx| {
            assert_eq!(v.core.talk_tab, TalkTab::Conversations);
            assert_eq!(v.core.talk_assistant, Some(assistant));
            assert_eq!(v.core.current_conversation, Some(conversation));
            assert_eq!(v.core.conversation_groups.len(), 2);
            assert!(
                v.core
                    .conversation_groups
                    .iter()
                    .all(|g| g.assistant_id == assistant)
            );
            assert_eq!(v.sidebar_entries(GroupScope::Chat)[0].group_id, group);
            assert_eq!(v.chat_composer.read(cx).input.read(cx).value(), "乙稿");
        });
        click(&mut cx, "assistants");
        assert!(cx.debug_bounds("new-group").is_none());
        click(&mut cx, "chat-assistant-1");
        view.read_with(&cx, |v, cx| {
            assert_eq!(v.core.conversation_groups[1].name, "甲组");
            assert_eq!(v.chat_composer.read(cx).input.read(cx).value(), "甲稿");
        });
    }

    #[gpui::test]
    fn model_menu_selects_chat_models_only_and_empty_state_opens_providers(
        cx: &mut TestAppContext,
    ) {
        let (_dir, view, mut cx) = fixture(cx);
        let second = view.update(&mut cx, |v, cx| {
            let core = &mut v.core;
            let a = core
                .db
                .add_provider("A", "", "", ProviderKind::OpenAI)
                .unwrap();
            let b = core
                .db
                .add_provider("B", "", "", ProviderKind::Anthropic)
                .unwrap();
            core.reload_providers();
            core.set_models(a, vec!["a-IMAGE-x".into(), "chat".into()]);
            core.set_models(b, vec!["b-ViDeO".into(), "chat".into()]);
            assert_eq!(
                core.talk_models(),
                vec![
                    (a, "A".into(), "chat".into()),
                    (b, "B".into(), "chat".into())
                ]
            );
            assert_eq!(core.available_models().len(), 2);
            cx.notify();
            b
        });
        settle(&mut cx);
        click(&mut cx, "chat-model");
        cx.simulate_keystrokes("up enter");
        settle(&mut cx);
        view.update(&mut cx, |v, cx| {
            assert_eq!(v.core.talk_model, Some((second, "chat".into())));
            for provider in v.core.providers.clone() {
                v.core
                    .set_models(provider.id, vec!["Video".into(), "gpt-image".into()]);
            }
            assert!(v.core.talk_model.is_none());
            cx.notify();
        });
        settle(&mut cx);
        assert!(cx.debug_bounds("chat-model").is_none());
        click(&mut cx, "chat-model-settings");
        view.read_with(&cx, |v, _| {
            assert_eq!(v.core.page, Page::Settings);
            assert_eq!(v.core.settings_tab, SettingsTab::Providers);
        });
    }

    #[gpui::test]
    fn streaming_and_finished_replies_copy_the_visible_source(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        let message = view.update(&mut cx, |v, cx| {
            let core = &mut v.core;
            let p = core
                .db
                .add_provider("offline", "", "", ProviderKind::OpenAI)
                .unwrap();
            core.new_conversation();
            let id = core.current_conversation.unwrap();
            core.db
                .add_chat_user(id, "**原始问题**", p, "chat", "{}")
                .unwrap();
            let message = core.db.add_chat_pending(id).unwrap();
            core.chatting.insert(id);
            core.streaming.insert(message, String::new());
            core.reload_chat_messages();
            cx.notify();
            message
        });
        settle(&mut cx);
        assert!(cx.debug_bounds("chat-pending").is_some());
        assert!(cx.debug_bounds("chat-copy-reply").is_none());
        click(&mut cx, "chat-copy-message");
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "**原始问题**"
        );
        for text in ["**增", "**增量**\n正文"] {
            view.update(&mut cx, |v, cx| {
                v.core.streaming.insert(message, text.into());
                cx.notify();
            });
            settle(&mut cx);
            assert!(cx.debug_bounds("chat-pending").is_some());
            click(&mut cx, "chat-copy-reply");
            assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), text);
            view.read_with(&cx, |v, _| {
                assert_eq!(v.chat_state.last_stream_len, text.len())
            });
        }
        for (status, indicator) in [
            (Status::Error, "chat-error"),
            (Status::Interrupted, "chat-interrupted"),
            (Status::Success, "chat-copy-reply"),
        ] {
            view.update(&mut cx, |v, cx| {
                v.core
                    .db
                    .finish_chat(message, status, "最终 *原文*", None, None)
                    .unwrap();
                v.core.reload_chat_messages();
                cx.notify();
            });
            settle(&mut cx);
            assert!(cx.debug_bounds("chat-pending").is_none());
            assert!(cx.debug_bounds(indicator).is_some(), "{status:?}");
            click(&mut cx, "chat-copy-reply");
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "最终 *原文*"
            );
        }
    }

    #[test]
    fn assistant_summary_is_single_line_and_unicode_safe() {
        let mut a = Assistant {
            id: 1,
            name: "名称".into(),
            system_prompt: "  \n  ".into(),
            is_default: false,
        };
        assert_eq!(summary(&a), "未设置系统提示词");
        a.system_prompt = format!("  甲\n{}  ", "🪴".repeat(200));
        let s = summary(&a);
        assert!(s.starts_with("甲 🪴"));
        assert_eq!(s.chars().count(), 120);
    }

    #[gpui::test]
    fn conversation_and_stream_growth_animate_to_the_latest_extent(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let (message, scroll) = view.update(&mut cx, |v, cx| {
            let id = reply(v, "");
            v.core.chat_messages[0].status = Status::Pending;
            v.core.streaming.insert(id, "第一段\n".repeat(60));
            cx.notify();
            (id, v.chat_state.message_scroll.clone())
        });
        for lines in [60, 100] {
            let start = scroll.offset().y;
            if lines == 100 {
                view.update(&mut cx, |v, cx| {
                    v.core.streaming.insert(message, "第一段\n".repeat(lines));
                    cx.notify();
                });
            }
            settle(&mut cx);
            let mut intermediate = false;
            let mut last = start;
            for _ in 0..24 {
                cx.update(|window, cx| {
                    window.simulate_next_frame(cx);
                });
                settle(&mut cx);
                let y = scroll.offset().y;
                assert!(y <= last);
                intermediate |= y < start && y > -scroll.max_offset().y;
                last = y;
                if y == -scroll.max_offset().y {
                    break;
                }
            }
            assert!(intermediate, "{lines} lines jumped directly to the bottom");
            assert_eq!(last, -scroll.max_offset().y);
            assert!(!view.read_with(&cx, |v, _| v.chat_state.following));
        }
    }

    #[gpui::test]
    fn new_content_follows_the_tail_but_idle_frames_preserve_scroll(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        let (conversation, message, scroll) = view.update(&mut cx, |v, cx| {
            let message = reply(v, &"line\n".repeat(55));
            cx.notify();
            (
                v.core.current_conversation,
                message,
                v.chat_state.message_scroll.clone(),
            )
        });
        settle(&mut cx);
        assert!(scroll.max_offset().y > px(0.));
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        scroll.set_offset(Default::default());
        view.update(&mut cx, |_, cx| cx.notify());
        settle(&mut cx);
        assert_eq!(scroll.offset().y, px(0.));
        view.update(&mut cx, |v, cx| {
            v.core.chat_messages[0].status = Status::Pending;
            v.core.streaming.insert(message, "more\n".repeat(80));
            cx.notify();
        });
        settle(&mut cx);
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        let send = cx.debug_bounds("chat-send").unwrap();
        assert!(send.top() >= scroll.bounds().bottom() && send.bottom() <= px(600.));
        view.update(&mut cx, |v, cx| {
            v.core.new_conversation();
            cx.notify();
        });
        settle(&mut cx);
        assert!(cx.debug_bounds("chat-empty").is_some());
        view.update(&mut cx, |v, cx| {
            v.core.select_conversation(conversation);
            cx.notify();
        });
        settle(&mut cx);
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        assert_eq!(scroll.max_offset().x, px(0.));
    }
}
