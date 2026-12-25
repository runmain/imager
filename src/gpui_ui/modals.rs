//! Single active shared dialog, with focus confinement and Escape/cancel restoration.
use super::{Confirm, GroupScope, ImagerView, MoveTarget, RenameTarget, theme::*};
use crate::db::{SearchHit, SearchKind};
use gpui::{AnyElement, Entity, Focusable, Window, div, prelude::*, px, relative};
use gpui_component::{
    Disableable, FocusTrapElement, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
};

pub struct SearchModal {
    pub input: Entity<InputState>,
    pub hits: Vec<SearchHit>,
}

pub struct CreateGroupModal {
    pub scope: GroupScope,
    pub parent_id: Option<i64>,
    pub assistant_id: Option<i64>,
    pub input: Entity<InputState>,
}
pub struct RenameModal {
    pub target: RenameTarget,
    pub input: Entity<InputState>,
}
pub struct MoveGroupModal {
    pub target: MoveTarget,
    pub current_group_id: i64,
    pub assistant_id: Option<i64>,
}
pub struct ToastState {
    pub text: String,
}

impl ImagerView {
    pub fn has_modal(&self) -> bool {
        self.core.confirm.is_some()
            || self.core.retry_prompt.is_some()
            || self.core.image_retry_prompt.is_some()
            || self.core.image_send_prompt.is_some()
            || self.rename_input.is_some()
            || self.create_group.is_some()
            || self.move_group.is_some()
            || self.search_modal.is_some()
    }

    fn prepare_modal(&mut self, window: Option<&Window>, cx: &mut Context<Self>) {
        if !self.has_modal() {
            self.previous_focus = window.and_then(|w| w.focused(cx));
        }
        self.create_group = None;
        self.rename_input = None;
        self.move_group = None;
        self.search_modal = None;
        self.core.confirm = None;
        self.core.retry_prompt = None;
        self.core.image_retry_prompt = None;
        self.core.cancel_image_send();
    }

    pub fn cancel_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.create_group = None;
        self.rename_input = None;
        self.move_group = None;
        self.search_modal = None;
        self.core.confirm = None;
        self.core.retry_prompt = None;
        self.core.image_retry_prompt = None;
        self.core.cancel_image_send();
        if let Some(focus) = self.previous_focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_modal(Some(window), cx);
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索话题、对话或消息内容…"));
        cx.subscribe_in(
            &input,
            window,
            |v, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    let hits = v.core.search(&query);
                    if let Some(m) = &mut v.search_modal {
                        m.hits = hits;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } if !input.read(cx).is_composing() => {
                    if let Some(hit) = v
                        .search_modal
                        .as_ref()
                        .and_then(|m| m.hits.first())
                        .cloned()
                    {
                        v.core.jump_to_search_hit(&hit);
                        v.sync_composers(window, cx);
                        v.cancel_modal(window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        input.focus_handle(cx).focus(window, cx);
        self.search_modal = Some(SearchModal {
            input,
            hits: Vec::new(),
        });
        cx.notify();
    }

    pub fn open_create_group(
        &mut self,
        scope: GroupScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_create_group_under(scope, None, window, cx);
    }

    pub fn open_create_group_under(
        &mut self,
        scope: GroupScope,
        parent_id: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_modal(Some(window), cx);
        let input = self.modal_input(String::new(), window, cx);
        self.create_group = Some(CreateGroupModal {
            scope,
            parent_id,
            assistant_id: self.core.talk_assistant,
            input,
        });
        cx.notify();
    }

    pub fn open_create_subgroup(
        &mut self,
        scope: GroupScope,
        parent_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_create_group_under(scope, Some(parent_id), window, cx);
    }

    pub fn open_rename(
        &mut self,
        target: RenameTarget,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_modal(Some(window), cx);
        let input = self.modal_input(initial, window, cx);
        self.rename_input = Some(RenameModal { target, input });
        cx.notify();
    }

    fn modal_input(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(value)
                .placeholder("请输入名称")
        });
        cx.subscribe_in(
            &input,
            window,
            |v, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } if !input.read(cx).is_composing() => {
                    v.submit_modal(window, cx);
                }
                _ => {}
            },
        )
        .detach();
        input.focus_handle(cx).focus(window, cx);
        input
    }

    pub fn open_move_group(
        &mut self,
        target: MoveTarget,
        current_group_id: i64,
        cx: &mut Context<Self>,
    ) {
        if let MoveTarget::TopicGroup(id) | MoveTarget::ConversationGroup(id) = target
            && !self
                .groups(target.scope())
                .iter()
                .any(|g| g.id == id && !g.is_default)
        {
            return;
        }
        self.prepare_modal(None, cx);
        self.move_group = Some(MoveGroupModal {
            target,
            current_group_id,
            assistant_id: self.core.talk_assistant,
        });
        cx.notify();
    }

    pub fn open_confirm(&mut self, confirm: Confirm, cx: &mut Context<Self>) {
        let group = match confirm {
            Confirm::DeleteTopicGroup(id) => Some((GroupScope::Image, id)),
            Confirm::DeleteConversationGroup(id) => Some((GroupScope::Chat, id)),
            Confirm::DeleteAssistant(id)
                if !self
                    .core
                    .assistants
                    .iter()
                    .any(|a| a.id == id && !a.is_default) =>
            {
                return;
            }
            _ => None,
        };
        if let Some((scope, id)) = group {
            let Some(row) = self
                .groups(scope)
                .into_iter()
                .find(|g| g.id == id && !g.is_default)
            else {
                return;
            };
            if row.has_children {
                self.core.report("请先移走所有子分组");
                cx.notify();
                return;
            }
        }
        self.prepare_modal(None, cx);
        self.core.confirm = Some(confirm);
        cx.notify();
    }

    pub fn submit_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = &self.create_group {
            let name = m.input.read(cx).value();
            if name.trim().is_empty() {
                return;
            }
            match m.scope {
                GroupScope::Image => self.core.create_topic_group_under(&name, m.parent_id),
                GroupScope::Chat if m.assistant_id == self.core.talk_assistant => {
                    self.core
                        .create_conversation_group_under(&name, m.parent_id);
                }
                GroupScope::Chat => self.core.report("助手已切换，请重新打开分组窗口"),
            }
        } else if let Some(m) = &self.rename_input {
            let name = m.input.read(cx).value().to_string();
            if name.trim().is_empty() {
                return;
            }
            self.core.rename(m.target, &name);
        } else if self.core.confirm.is_some() {
            self.submit_confirm(window, cx);
            return;
        } else {
            return;
        }
        self.cancel_modal(window, cx);
    }

    pub fn submit_move_group_to(&mut self, target_parent: Option<i64>, cx: &mut Context<Self>) {
        let Some(modal) = self.move_group.as_ref() else {
            return;
        };
        if modal.target.scope() == GroupScope::Chat
            && modal.assistant_id != self.core.talk_assistant
        {
            self.core.report("助手已切换，请重新选择移动目标");
            cx.notify();
            return;
        }
        if let Some(id) = target_parent
            && !self
                .move_destinations(modal.target)
                .iter()
                .any(|g| g.id == id)
        {
            self.core.report("目标分组不存在");
            cx.notify();
            return;
        }
        match (modal.target, target_parent) {
            (MoveTarget::Topic(id), Some(group)) => self.core.move_topic_to_group(id, group),
            (MoveTarget::Conversation(id), Some(group)) => {
                self.core.move_conversation_to_group(id, group)
            }
            (MoveTarget::TopicGroup(id), parent) => self.core.move_topic_group(id, parent),
            (MoveTarget::ConversationGroup(id), parent) => {
                self.core.move_conversation_group(id, parent)
            }
            (MoveTarget::Topic(_) | MoveTarget::Conversation(_), None) => return,
        }
        self.move_group = None;
        cx.notify();
    }

    // 渲染与提交使用同一棵候选树；移动分组时 Core 会排除整棵源子树。
    fn move_destinations(&self, target: MoveTarget) -> Vec<crate::core::GroupRow<'_>> {
        use crate::core::GroupList;
        match target {
            MoveTarget::TopicGroup(id) => self.core.topic_group_rows(GroupList::Targets(Some(id))),
            MoveTarget::ConversationGroup(id) => self
                .core
                .conversation_group_rows(GroupList::Targets(Some(id))),
            MoveTarget::Topic(_) | MoveTarget::Conversation(_) => self.groups(target.scope()),
        }
    }

    pub fn submit_move_group(&mut self, group: i64, cx: &mut Context<Self>) {
        self.submit_move_group_to(Some(group), cx);
    }

    pub fn submit_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.core.confirm.take() {
            Some(Confirm::DeleteProvider(id)) => self.core.delete_provider(id),
            Some(Confirm::DeleteTopic(id)) => self.core.delete_topic(id),
            Some(Confirm::DeleteConversation(id)) => self.core.delete_conversation(id),
            Some(Confirm::DeleteAssistant(id)) => self.core.delete_assistant(id),
            Some(Confirm::DeleteTopicGroup(id)) => self.core.delete_topic_group(id),
            Some(Confirm::DeleteConversationGroup(id)) => self.core.delete_conversation_group(id),
            None => return,
        }
        self.sync_composers(window, cx);
        self.cancel_modal(window, cx);
    }
}

pub fn render(
    view: &mut ImagerView,
    window: &mut Window,
    cx: &mut Context<ImagerView>,
) -> Option<AnyElement> {
    if !view.has_modal() {
        return None;
    }
    if view.rename_input.is_none()
        && view.create_group.is_none()
        && view.search_modal.is_none()
        && !view.modal_focus.contains_focused(window, cx)
    {
        if view.previous_focus.is_none() {
            view.previous_focus = window.focused(cx);
        }
        view.modal_focus.focus(window, cx);
    }
    let cancel = Button::new("modal-cancel")
        .debug_selector(|| "modal-cancel".into())
        .label("取消")
        .rounded(px(CONTROL_RADIUS))
        .on_click(cx.listener(|v, _, window, cx| v.cancel_modal(window, cx)));
    let affected = view
        .core
        .retry_prompt
        .as_ref()
        .map(|r| r.affected())
        .or_else(|| view.core.image_retry_prompt.as_ref().map(|r| r.affected()));
    let (title, body, footer) = if let Some(affected) = affected {
        let body = div()
            .child(format!(
                "重试成功后将替换所选消息之后的 {affected} 条消息。选择在分支重试可保留原历史。"
            ))
            .into_any_element();
        let buttons = div()
            .flex()
            .gap(px(8.))
            .child(
                Button::new("retry-branch")
                    .debug_selector(|| "retry-branch".into())
                    .label("在分支重试")
                    .on_click(cx.listener(|v, _, window, cx| {
                        if v.core.image_retry_prompt.is_some() {
                            v.core.confirm_image_retry(true);
                        } else {
                            v.core.confirm_chat_retry(true);
                        }
                        v.cancel_modal(window, cx);
                        v.sync_composers(window, cx);
                    })),
            )
            .child(
                Button::new("retry-replace")
                    .debug_selector(|| "retry-replace".into())
                    .label("覆盖重试")
                    .danger()
                    .on_click(cx.listener(|v, _, window, cx| {
                        if v.core.image_retry_prompt.is_some() {
                            v.core.confirm_image_retry(false);
                        } else {
                            v.core.confirm_chat_retry(false);
                        }
                        v.cancel_modal(window, cx);
                    })),
            );
        ("确认重试范围", body, actions(cancel, buttons))
    } else if let Some((provider, model, rounds, refs)) = view.core.image_send_consent_details() {
        let body = div()
            .child(format!(
                "当前请求将切换到供应商「{provider}」的模型「{model}」，并发送 {rounds} 轮历史提示词及 {refs} 张历史图片。仅确认本次请求，取消不会写入消息或发起请求。"
            ))
            .into_any_element();
        let buttons = div().flex().gap(px(8.)).child(
            Button::new("image-consent-confirm")
                .debug_selector(|| "image-consent-confirm".into())
                .label("允许本次发送")
                .primary()
                .on_click(cx.listener(|v, _, window, cx| {
                    v.core.confirm_image_send();
                    v.cancel_modal(window, cx);
                    v.sync_composers(window, cx);
                })),
        );
        ("确认跨供应商发送", body, actions(cancel, buttons))
    } else if let Some(m) = &view.search_modal {
        let query = m.input.read(cx).value().to_string();
        let mut results = div()
            .id("search-results")
            .max_h(px(300.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.));
        if query.trim().is_empty() {
            results = results.child(
                div()
                    .debug_selector(|| "search-empty".into())
                    .py(px(16.))
                    .text_color(surface(MUTED, cx))
                    .text_center()
                    .child("输入关键字以搜索历史生图话题与聊天记录"),
            );
        } else if m.hits.is_empty() {
            results = results.child(
                div()
                    .debug_selector(|| "search-empty".into())
                    .py(px(16.))
                    .text_color(surface(MUTED, cx))
                    .text_center()
                    .child("未找到匹配项"),
            );
        } else {
            results = results.children(m.hits.iter().enumerate().map(|(idx, hit)| {
                let hit_clone = hit.clone();
                let tag = match hit.kind {
                    SearchKind::Topic => "生图",
                    SearchKind::Conversation => "聊天",
                };
                Button::new(("search-hit", idx))
                    .debug_selector(move || format!("search-hit-{idx}"))
                    .ghost()
                    .w_full()
                    .h(px(52.))
                    .px(px(10.))
                    .rounded(px(CONTROL_RADIUS))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .flex_none()
                                            .px(px(5.))
                                            .py(px(1.))
                                            .rounded(px(4.))
                                            .bg(surface(ACCENT_BG, cx))
                                            .text_color(color(ACCENT))
                                            .text_size(px(11.))
                                            .child(tag),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(hit.title.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(surface(MUTED, cx))
                                    .child(hit.snippet.clone()),
                            ),
                    )
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.core.jump_to_search_hit(&hit_clone);
                        v.sync_composers(window, cx);
                        v.cancel_modal(window, cx);
                    }))
            }));
        }
        let body = div()
            .debug_selector(|| "search-modal".into())
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .debug_selector(|| "search-input".into())
                    .child(Input::new(&m.input).aria_label("全局搜索")),
            )
            .child(results)
            .into_any_element();
        ("全局搜索", body, actions(cancel, div()))
    } else if let Some(m) = &view.create_group {
        let empty = m.input.read(cx).value().trim().is_empty();
        let title = if m.parent_id.is_some() {
            "新建子分组"
        } else {
            "新建分组"
        };
        (
            title,
            name_input(&m.input, empty, "请填写分组名称", cx),
            actions(cancel, save_button(empty, cx)),
        )
    } else if let Some(m) = &view.rename_input {
        let empty = m.input.read(cx).value().trim().is_empty();
        (
            "重命名",
            name_input(
                &m.input,
                empty,
                match m.target {
                    RenameTarget::Title(_) => "请填写标题",
                    _ => "请填写分组名称",
                },
                cx,
            ),
            actions(cancel, save_button(empty, cx)),
        )
    } else if let Some(m) = &view.move_group {
        let (moving_group, current) = match m.target {
            MoveTarget::TopicGroup(id) => {
                let Some(group) = view.core.topic_groups.iter().find(|g| g.id == id) else {
                    view.cancel_modal(window, cx);
                    return None;
                };
                (true, group.parent_id)
            }
            MoveTarget::ConversationGroup(id) => {
                let Some(group) = view.core.conversation_groups.iter().find(|g| g.id == id) else {
                    view.cancel_modal(window, cx);
                    return None;
                };
                (true, group.parent_id)
            }
            MoveTarget::Topic(_) | MoveTarget::Conversation(_) => (false, Some(m.current_group_id)),
        };
        let (title, marker) = if moving_group {
            ("移动分组", "当前父组")
        } else {
            ("移动到分组", "当前分组")
        };
        let groups = view
            .move_destinations(m.target)
            .into_iter()
            .map(|g| (Some(g.id), g.name, g.depth + usize::from(moving_group)));
        let destinations = moving_group
            .then_some((None, "顶层", 0))
            .into_iter()
            .chain(groups);
        let body = div()
            .id("move-groups")
            .max_h(px(300.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(destinations.map(|(id, name, depth)| {
                move_button(id, name, depth, (current == id).then_some(marker), cx)
            }))
            .into_any_element();
        (title, body, actions(cancel, div()))
    } else {
        let (title, detail) = confirm_text(view, view.core.confirm?);
        (
            title,
            div()
                .text_size(px(f32::from(view.core.settings.ui_font_size)))
                .text_color(surface(MUTED, cx))
                .line_height(relative(1.4))
                .child(detail)
                .into_any_element(),
            actions(
                cancel,
                Button::new("confirm-delete")
                    .debug_selector(|| "confirm-delete".into())
                    .label("删除")
                    .danger()
                    .rounded(px(CONTROL_RADIUS))
                    .on_click(cx.listener(|v, _, window, cx| v.submit_confirm(window, cx))),
            ),
        )
    };
    let content = div()
        .id("shared-modal-content")
        .flex()
        .flex_col()
        .gap(px(18.))
        .w(px(420.))
        .max_w(window.viewport_size().width * 0.9)
        .max_h(window.viewport_size().height * 0.85)
        .p(px(22.))
        .bg(surface(CHAT_BG, cx))
        .rounded(px(14.))
        .border_1()
        .border_color(surface(BORDER_LIGHT, cx))
        .shadow_xl()
        .role(gpui::Role::Dialog)
        .aria_label(title)
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, window, cx| {
            if e.keystroke.key == "escape" {
                v.cancel_modal(window, cx);
                cx.stop_propagation();
            }
        }))
        .child(
            div()
                .flex_none()
                .text_size(px(f32::from(view.core.settings.ui_font_size) + 3.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(surface(TEXT, cx))
                .child(title),
        )
        .child(div().flex_1().min_h_0().child(body))
        .child(div().flex_none().child(footer))
        .focus_trap("shared-modal", &view.modal_focus);
    Some(
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000030))
            .occlude()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|v, _, window, cx| v.cancel_modal(window, cx)),
            )
            .child(content)
            .into_any_element(),
    )
}

fn move_button(
    id: Option<i64>,
    name: &str,
    depth: usize,
    marker: Option<&'static str>,
    cx: &Context<ImagerView>,
) -> Button {
    let button = match id {
        Some(id) => Button::new(("move-to", id as u64)),
        None => Button::new("move-to-root"),
    };
    let label = marker.map_or_else(|| name.to_owned(), |mark| format!("{name} · {mark}"));
    button
        .accessibility_label(label)
        .w_full()
        .min_h(px(CONTROL_HEIGHT))
        .py(px(4.))
        .px(px(10.))
        .rounded(px(CONTROL_RADIUS))
        .when(marker.is_some(), |b| {
            b.bg(surface(ACCENT_BG, cx))
                .text_color(color(ACCENT))
                .font_weight(gpui::FontWeight::MEDIUM)
        })
        .when(marker.is_none(), |b| {
            b.ghost()
                .text_color(surface(TEXT, cx))
                .debug_selector(move || {
                    if id.is_some() {
                        "move-destination".into()
                    } else {
                        "move-destination-root".into()
                    }
                })
        })
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_between()
                .min_w_0()
                .gap(px(8.))
                // 深树只限制缩进，不限制层数，给名称和当前标记留出可点击空间。
                .pl(px(depth.min(8) as f32 * 16.))
                .child(
                    div()
                        .debug_selector(move || match id {
                            Some(id) => format!("move-to-{id}"),
                            None => "move-to-root".into(),
                        })
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_left()
                        .child(name.to_owned()),
                )
                .when_some(marker, |d, mark| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(color(ACCENT))
                            .child(mark),
                    )
                }),
        )
        .on_click(cx.listener(move |v, _, window, cx| {
            v.submit_move_group_to(id, cx);
            if v.move_group.is_none() {
                v.cancel_modal(window, cx);
            }
        }))
}

fn name_input(
    input: &Entity<InputState>,
    empty: bool,
    hint: &'static str,
    cx: &gpui::App,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            Styled::h(
                Input::new(input).small().aria_label("名称"),
                px(CONTROL_HEIGHT),
            )
            .py_0(),
        )
        .when(empty, |d| {
            d.child(
                div()
                    .text_size(px(12.))
                    .text_color(surface(MUTED, cx))
                    .child(hint),
            )
        })
        .into_any_element()
}
fn actions(cancel: impl IntoElement, action: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.))
        .child(cancel)
        .child(action)
        .into_any_element()
}
fn save_button(disabled: bool, cx: &Context<ImagerView>) -> Button {
    Button::new("modal-save")
        .debug_selector(|| "modal-save".into())
        .label("保存")
        .primary()
        .rounded(px(CONTROL_RADIUS))
        .disabled(disabled)
        .on_click(cx.listener(|v, _, window, cx| v.submit_modal(window, cx)))
}
fn confirm_text(view: &ImagerView, confirm: Confirm) -> (&'static str, String) {
    match confirm {
        Confirm::DeleteTopic(id) => (
            "删除话题",
            format!(
                "确定删除话题「{}」？只删除对话记录，已保存的图片文件不受影响。",
                view.core
                    .topics
                    .iter()
                    .find(|t| t.id == id)
                    .map_or("", |t| &t.title)
            ),
        ),
        Confirm::DeleteConversation(id) => (
            "删除对话",
            format!(
                "确定删除对话「{}」？其全部消息会一并删除。",
                view.core
                    .conversations
                    .iter()
                    .find(|c| c.id == id)
                    .map_or("", |c| &c.title)
            ),
        ),
        Confirm::DeleteProvider(id) => (
            "删除供应商",
            format!(
                "确定删除供应商「{}」？其保留模型会一并删除。",
                view.core.provider(id).map_or("", |p| &p.name)
            ),
        ),
        Confirm::DeleteAssistant(id) => (
            "删除助手",
            format!(
                "确定删除助手「{}」？它的全部对话与消息会一并删除。",
                view.core
                    .assistants
                    .iter()
                    .find(|a| a.id == id)
                    .map_or("", |a| &a.name)
            ),
        ),
        Confirm::DeleteTopicGroup(id) | Confirm::DeleteConversationGroup(id) => {
            let scope = if matches!(confirm, Confirm::DeleteTopicGroup(_)) {
                GroupScope::Image
            } else {
                GroupScope::Chat
            };
            let name = view
                .groups(scope)
                .into_iter()
                .find(|g| g.id == id)
                .map_or("", |g| g.name);
            (
                "删除分组",
                format!("确定删除分组「{name}」？组内的话题/对话将移回 default 分组，不会被删除。"),
            )
        }
    }
}

pub fn render_toast(view: &ImagerView) -> Option<AnyElement> {
    let toast = view.toast.as_ref()?;
    Some(
        div()
            .absolute()
            .bottom(px(28.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .px(px(18.))
                    .py(px(9.))
                    .rounded(px(12.))
                    .bg(gpui::rgba(0x1e293be6))
                    .text_color(color(CHAT_BG))
                    .text_size(px(13.))
                    .shadow_lg()
                    .border_1()
                    .border_color(gpui::rgba(0xffffff1a))
                    .child(toast.text.clone()),
            )
            .into_any_element(),
    )
}
