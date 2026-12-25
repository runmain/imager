//! Shared grouped sidebar. Scope is resolved from Core at render time; IDs remain stable across renames.
use super::{Confirm, ImagerView, RenameTarget, TitleFor, theme::*};
use gpui::{AnyElement, Context, WeakEntity, Window, div, prelude::*, px};
use gpui_component::{
    Icon, IconName,
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupScope {
    Image,
    Chat,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveTarget {
    Topic(i64),
    Conversation(i64),
    TopicGroup(i64),
    ConversationGroup(i64),
}
impl MoveTarget {
    pub fn scope(self) -> GroupScope {
        match self {
            Self::Topic(_) | Self::TopicGroup(_) => GroupScope::Image,
            Self::Conversation(_) | Self::ConversationGroup(_) => GroupScope::Chat,
        }
    }
    pub fn title_target(self) -> TitleFor {
        match self {
            Self::Topic(id) => TitleFor::Topic(id),
            Self::Conversation(id) => TitleFor::Conversation(id),
            Self::TopicGroup(_) | Self::ConversationGroup(_) => unreachable!("分组不生成标题"),
        }
    }
    pub fn delete_confirm(self) -> Confirm {
        match self {
            Self::Topic(id) => Confirm::DeleteTopic(id),
            Self::Conversation(id) => Confirm::DeleteConversation(id),
            Self::TopicGroup(id) => Confirm::DeleteTopicGroup(id),
            Self::ConversationGroup(id) => Confirm::DeleteConversationGroup(id),
        }
    }
}
impl GroupScope {
    pub fn rename_target(self, id: i64) -> RenameTarget {
        match self {
            Self::Image => RenameTarget::TopicGroup(id),
            Self::Chat => RenameTarget::ConversationGroup(id),
        }
    }
    pub fn delete_confirm(self, id: i64) -> Confirm {
        match self {
            Self::Image => Confirm::DeleteTopicGroup(id),
            Self::Chat => Confirm::DeleteConversationGroup(id),
        }
    }
}

pub use crate::core::GroupRow;
pub type Group<'a> = GroupRow<'a>;
#[derive(Clone)]
pub struct SidebarEntry {
    pub target: MoveTarget,
    pub group_id: i64,
    pub title: String,
    pub selected: bool,
    pub generating: bool,
}

impl ImagerView {
    pub fn groups(&self, scope: GroupScope) -> Vec<GroupRow<'_>> {
        match scope {
            GroupScope::Image => self
                .core
                .topic_group_rows(crate::core::GroupList::Targets(None)),
            GroupScope::Chat => self
                .core
                .conversation_group_rows(crate::core::GroupList::Targets(None)),
        }
    }

    pub fn sidebar_groups(&self, scope: GroupScope) -> Vec<GroupRow<'_>> {
        match scope {
            GroupScope::Image => self.core.topic_group_rows(crate::core::GroupList::Sidebar),
            GroupScope::Chat => self
                .core
                .conversation_group_rows(crate::core::GroupList::Sidebar),
        }
    }

    pub fn toggle_group(&mut self, scope: GroupScope, id: i64, cx: &mut Context<Self>) {
        match scope {
            GroupScope::Image => self.core.toggle_topic_group_collapsed(id),
            GroupScope::Chat => self.core.toggle_conversation_group_collapsed(id),
        }
        cx.notify();
    }
    pub fn new_in_group(
        &mut self,
        scope: GroupScope,
        group: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (scope, group) {
            (GroupScope::Image, None) => self.core.new_topic(),
            (GroupScope::Chat, None) => self.core.new_conversation(),
            (GroupScope::Image, Some(_)) => self.core.new_topic_in_group(group),
            (GroupScope::Chat, Some(_)) => self.core.new_conversation_in_group(group),
        }
        self.sync_composers(window, cx);
        cx.notify();
    }
    pub fn sidebar_entries(&self, scope: GroupScope) -> Vec<SidebarEntry> {
        match scope {
            GroupScope::Image => self
                .core
                .topics
                .iter()
                .map(|t| SidebarEntry {
                    target: MoveTarget::Topic(t.id),
                    group_id: t.group_id,
                    title: t.title.clone(),
                    selected: Some(t.id) == self.core.current_topic,
                    generating: self.core.generating.contains(&t.id),
                })
                .collect(),
            GroupScope::Chat => self
                .core
                .conversations
                .iter()
                .map(|c| SidebarEntry {
                    target: MoveTarget::Conversation(c.id),
                    group_id: c.group_id,
                    title: c.title.clone(),
                    selected: Some(c.id) == self.core.current_conversation,
                    generating: self.core.chatting.contains(&c.id),
                })
                .collect(),
        }
    }
}

pub fn render(
    view: &ImagerView,
    scope: GroupScope,
    _: &mut Window,
    cx: &mut Context<ImagerView>,
) -> AnyElement {
    let mut entries = std::collections::HashMap::<i64, Vec<SidebarEntry>>::new();
    for entry in view.sidebar_entries(scope) {
        entries.entry(entry.group_id).or_default().push(entry);
    }
    let groups = view.sidebar_groups(scope);
    let (title, create) = match scope {
        GroupScope::Image => ("话题", "新建话题"),
        GroupScope::Chat => (
            view.core
                .assistants
                .iter()
                .find(|a| Some(a.id) == view.core.talk_assistant)
                .map_or("未选择助手", |a| a.name.as_str()),
            "新建对话",
        ),
    };
    let header = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(3.))
        .h(px(if scope == GroupScope::Image {
            TOOLBAR_HEIGHT
        } else {
            40.
        }))
        .pl(px(16.))
        .pr(px(10.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .child(
            icon_button(
                "new-entry",
                gpui_kit_assets::IconName::SquarePen,
                create,
                cx,
            )
            .debug_selector(|| "new-entry".into())
            .on_click(cx.listener(move |v, _, window, cx| v.new_in_group(scope, None, window, cx))),
        )
        .child(
            icon_button(
                "new-group",
                gpui_kit_assets::IconName::FolderPlus,
                "新建分组",
                cx,
            )
            .debug_selector(|| "new-group".into())
            .on_click(cx.listener(move |v, _, window, cx| v.open_create_group(scope, window, cx))),
        );
    let list = div()
        .id("group-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(8.))
        .pb(px(12.))
        .children(groups.into_iter().map(|group| {
            let id = group.id;
            let name = group.name.to_owned();
            let is_default = group.is_default;
            let has_children = group.has_children;
            let children = entries.remove(&id).unwrap_or_default();
            let count = children.len();
            let weak = cx.weak_entity();
            let menu_name = name.clone();
            let menu_view = weak.clone();
            let menu_name_button = name.clone();
            let head = div()
                .id(("group", id as u64))
                .group("sidebar-group")
                .h(px(32.))
                .px(px(4.))
                .text_color(surface(MUTED, cx))
                .text_size(px(12.))
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded(px(CONTROL_RADIUS))
                .hover(|d| d.bg(surface(BORDER_LIGHT, cx)))
                .child(
                    div()
                        .id(("toggle-group", id as u64))
                        .debug_selector(move || format!("toggle-group-{id}"))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .role(gpui::Role::Button)
                        .aria_label(format!(
                            "{}分组 {name}，{count} 项",
                            if group.collapsed { "展开" } else { "折叠" }
                        ))
                        .focusable()
                        .tab_stop(true)
                        .child(
                            Icon::new(if group.collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(14.)),
                        )
                        .h_full()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px(px(6.))
                                .text_size(px(11.))
                                .rounded_full()
                                .bg(surface(BORDER_LIGHT, cx))
                                .child(count.to_string()),
                        )
                        .on_click(cx.listener(move |v, _, _, cx| v.toggle_group(scope, id, cx)))
                        .on_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, _, cx| {
                            if e.keystroke.key == "enter" || e.keystroke.key == "space" {
                                v.toggle_group(scope, id, cx);
                            }
                        })),
                )
                .child(
                    div()
                        .id(("group-more", id as u64))
                        .focusable()
                        .tab_stop(false)
                        .opacity(0.22)
                        .group_hover("sidebar-group", |d| d.opacity(1.))
                        .in_focus(|d| d.opacity(1.))
                        .child(
                            icon_button(
                                ("group-menu", id as u64),
                                IconName::Ellipsis,
                                "分组操作",
                                cx,
                            )
                            .debug_selector(move || format!("group-menu-{id}"))
                            .dropdown_menu(move |menu, _, _| {
                                group_menu(
                                    menu,
                                    menu_view.clone(),
                                    scope,
                                    id,
                                    &menu_name_button,
                                    is_default,
                                    has_children,
                                )
                            }),
                        ),
                )
                .context_menu(move |menu, _, _| {
                    group_menu(
                        menu,
                        weak.clone(),
                        scope,
                        id,
                        &menu_name,
                        is_default,
                        has_children,
                    )
                });
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .mb(px(8.))
                .when(group.depth > 0, |d| {
                    d.pl(px((group.depth.min(5) as f32) * 10.))
                })
                .child(head)
                .when(!group.collapsed, |d| {
                    d.children(children.into_iter().map(|e| entry_row(e, cx)))
                })
        }));
    div()
        .when(scope == GroupScope::Image, |d| {
            d.flex_none()
                .w(px(240.))
                .h_full()
                .border_r_1()
                .border_color(surface(BORDER, cx))
        })
        // Chat owns the column and tab strip. Leave the remainder to its scrolling list.
        .when(scope == GroupScope::Chat, |d| d.flex_1().min_h_0().w_full())
        .flex()
        .flex_col()
        .bg(surface(PANEL_BG, cx))
        .child(header)
        .child(list)
        .into_any_element()
}

fn group_menu(
    mut menu: PopupMenu,
    view: WeakEntity<ImagerView>,
    scope: GroupScope,
    id: i64,
    name: &str,
    is_default: bool,
    has_children: bool,
) -> PopupMenu {
    let new = view.clone();
    let rename = view.clone();
    let initial = name.to_owned();
    menu = menu
        .item(
            PopupMenuItem::new("在此分组新建").on_click(move |_, window, cx| {
                let _ = new.update(cx, |v, cx| v.new_in_group(scope, Some(id), window, cx));
            }),
        )
        .item(
            PopupMenuItem::new("重命名分组").on_click(move |_, window, cx| {
                let _ = rename.update(cx, |v, cx| {
                    v.open_rename(scope.rename_target(id), initial.clone(), window, cx)
                });
            }),
        );
    let sub = view.clone();
    menu = menu.item(
        PopupMenuItem::new("新建子分组").on_click(move |_, window, cx| {
            let _ = sub.update(cx, |v, cx| v.open_create_subgroup(scope, id, window, cx));
        }),
    );
    if !is_default {
        let mv = view.clone();
        let move_target = match scope {
            GroupScope::Image => MoveTarget::TopicGroup(id),
            GroupScope::Chat => MoveTarget::ConversationGroup(id),
        };
        menu = menu.item(PopupMenuItem::new("移动分组…").on_click(move |_, _, cx| {
            let _ = mv.update(cx, |v, cx| {
                v.open_move_group(move_target, id, cx);
            });
        }));
        let delete = if has_children {
            PopupMenuItem::new("请先移走所有子分组")
        } else {
            PopupMenuItem::new("删除分组").danger()
        };
        menu = menu.item(delete.on_click(move |_, _, cx| {
            let _ = view.update(cx, |v, cx| v.open_confirm(scope.delete_confirm(id), cx));
        }));
    }
    menu
}

fn entry_row(entry: SidebarEntry, cx: &mut Context<ImagerView>) -> AnyElement {
    let target = entry.target;
    let key = match target {
        MoveTarget::Topic(id) | MoveTarget::Conversation(id) => id as u64,
        _ => 0,
    };
    let weak = cx.weak_entity();
    let action_view = weak.clone();
    let action_entry = entry.clone();
    let tip = entry.title.clone();
    div()
        .id(("entry", key))
        .group("sidebar-entry")
        .flex()
        .items_center()
        .gap(px(4.))
        .pl(px(22.))
        .pr(px(4.))
        .h(px(34.))
        .rounded(px(CONTROL_RADIUS))
        .when(entry.selected, |d| {
            d.bg(surface(ACCENT_BG, cx)).text_color(color(ACCENT))
        })
        .when(!entry.selected, |d| {
            d.hover(|d| d.bg(surface(BORDER_LIGHT, cx)))
        })
        .child(
            div()
                .id(("select-entry", key))
                .debug_selector(move || format!("select-entry-{key}"))
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .role(gpui::Role::Button)
                .aria_label(entry.title.clone())
                .aria_selected(entry.selected)
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .flex()
                .h_full()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(entry.title.clone()),
                )
                .when(entry.generating, |d| {
                    d.child(
                        div()
                            .text_color(color(ACCENT))
                            .text_size(px(12.))
                            .flex_none()
                            .child("生成中"),
                    )
                })
                .on_click(cx.listener(move |v, _, window, cx| select_entry(v, target, window, cx)))
                .on_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
                    if e.keystroke.key == "enter" || e.keystroke.key == "space" {
                        select_entry(v, target, window, cx);
                    }
                })),
        )
        .child(
            div()
                .id(("entry-more", key))
                .focusable()
                .tab_stop(false)
                .opacity(if entry.selected { 0.65 } else { 0. })
                .group_hover("sidebar-entry", |d| d.opacity(1.))
                .in_focus(|d| d.opacity(1.))
                .child(
                    icon_button(
                        ("entry-menu", key),
                        IconName::Ellipsis,
                        match target {
                            MoveTarget::Topic(_) => "话题操作",
                            MoveTarget::Conversation(_) => "对话操作",
                            MoveTarget::TopicGroup(_) => "生图分组操作",
                            MoveTarget::ConversationGroup(_) => "对话分组操作",
                        },
                        cx,
                    )
                    .debug_selector(move || format!("entry-menu-{key}"))
                    .dropdown_menu(move |menu, _, _| {
                        entry_menu(menu, action_view.clone(), action_entry.clone())
                    }),
                ),
        )
        .context_menu(move |menu, _, _| entry_menu(menu, weak.clone(), entry.clone()))
        .into_any_element()
}
fn select_entry(
    view: &mut ImagerView,
    target: MoveTarget,
    window: &mut Window,
    cx: &mut Context<ImagerView>,
) {
    match target {
        MoveTarget::Topic(id) => view.core.select_topic(Some(id)),
        MoveTarget::Conversation(id) => view.core.select_conversation(Some(id)),
        _ => {}
    }
    view.sync_composers(window, cx);
    cx.notify();
}
fn entry_menu(menu: PopupMenu, view: WeakEntity<ImagerView>, entry: SidebarEntry) -> PopupMenu {
    let target = entry.target;
    let rename = view.clone();
    let regenerate = view.clone();
    let move_to = view.clone();
    menu.item(PopupMenuItem::new("重命名").on_click(move |_, window, cx| {
        let _ = rename.update(cx, |v, cx| {
            v.open_rename(
                target.title_target().into(),
                entry.title.clone(),
                window,
                cx,
            )
        });
    }))
    .item(
        PopupMenuItem::new("重新生成标题").on_click(move |_, _, cx| {
            let _ = regenerate.update(cx, |v, cx| {
                v.core.regenerate_title(target.title_target());
                cx.notify();
            });
        }),
    )
    .item(PopupMenuItem::new("移动到分组…").on_click(move |_, _, cx| {
        let _ = move_to.update(cx, |v, cx| v.open_move_group(target, entry.group_id, cx));
    }))
    .item(
        PopupMenuItem::new("删除")
            .danger()
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |v, cx| v.open_confirm(target.delete_confirm(), cx));
            }),
    )
}
