//! 分组操作只刷新侧栏数据；移动和删除分组不会重新选择成员或重置其草稿。

use std::collections::HashMap;

use super::{AppCore, Page};
use crate::db::DbResult;

/// 侧栏尊重折叠状态；选择目标时展开整棵树，并排除正在移动的子树。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupList {
    Sidebar,
    Targets(Option<i64>),
}

#[derive(Clone, Copy, Debug)]
pub struct GroupRow<'a> {
    pub id: i64,
    pub name: &'a str,
    pub parent_id: Option<i64>,
    pub collapsed: bool,
    pub is_default: bool,
    pub depth: usize,
    pub has_children: bool,
}

// DB 已按同级顺序返回分组。显式栈避免深树递归，每个节点至多入栈一次。
fn ordered_rows<'a>(
    groups: impl Iterator<Item = GroupRow<'a>>,
    mode: GroupList,
) -> Vec<GroupRow<'a>> {
    let mut children = HashMap::<_, Vec<_>>::new();
    for g in groups {
        children.entry(g.parent_id).or_default().push(g);
    }
    let mut stack = children.remove(&None).unwrap_or_default();
    stack.reverse();
    let mut rows = Vec::new();
    while let Some(mut row) = stack.pop() {
        if mode == GroupList::Targets(Some(row.id)) {
            continue;
        }
        if let Some(branch) = children.remove(&Some(row.id)) {
            row.has_children = true;
            if mode != GroupList::Sidebar || !row.collapsed {
                stack.extend(branch.into_iter().rev().map(|child| GroupRow {
                    depth: row.depth + 1,
                    ..child
                }));
            }
        }
        rows.push(row);
    }
    rows
}

impl AppCore {
    pub fn topic_group_rows(&self, mode: GroupList) -> Vec<GroupRow<'_>> {
        ordered_rows(
            self.topic_groups.iter().map(|g| GroupRow {
                id: g.id,
                name: &g.name,
                parent_id: g.parent_id,
                collapsed: g.collapsed,
                is_default: g.is_default,
                depth: 0,
                has_children: false,
            }),
            mode,
        )
    }

    pub fn conversation_group_rows(&self, mode: GroupList) -> Vec<GroupRow<'_>> {
        ordered_rows(
            self.conversation_groups.iter().map(|g| GroupRow {
                id: g.id,
                name: &g.name,
                parent_id: g.parent_id,
                collapsed: g.collapsed,
                is_default: g.is_default,
                depth: 0,
                has_children: false,
            }),
            mode,
        )
    }

    pub fn reload_topic_groups(&mut self) {
        match self.db.list_topic_groups() {
            Ok(groups) => self.topic_groups = groups,
            Err(err) => self.report(err),
        }
    }

    pub fn create_topic_group(&mut self, name: &str) {
        self.create_topic_group_under(name, None);
    }

    pub fn create_topic_group_under(&mut self, name: &str, parent_id: Option<i64>) {
        match self.db.create_topic_group_under(name, parent_id) {
            Ok(_) => self.reload_topic_groups(),
            Err(err) => self.report(err),
        }
    }

    pub fn move_topic_group(&mut self, id: i64, parent_id: Option<i64>) {
        match self.db.move_topic_group(id, parent_id) {
            Ok(()) => self.reload_topic_groups(),
            Err(err) => self.report(err),
        }
    }

    pub fn rename_topic_group(&mut self, id: i64, name: &str) {
        match self.db.rename_topic_group(id, name) {
            Ok(()) => self.reload_topic_groups(),
            Err(err) => self.report(err),
        }
    }

    pub fn toggle_topic_group_collapsed(&mut self, id: i64) {
        let Some(group) = self.topic_groups.iter().find(|g| g.id == id) else {
            return self.report("生图分组不存在");
        };
        match self.db.set_topic_group_collapsed(id, !group.collapsed) {
            Ok(()) => self.reload_topic_groups(),
            Err(err) => self.report(err),
        }
    }

    pub fn delete_topic_group(&mut self, id: i64) {
        if let Err(err) = self.db.delete_topic_group(id) {
            self.reload_topic_groups();
            return self.report(err);
        }
        self.reload_topic_groups();
        self.reload_topics();
    }

    pub fn move_topic_to_group(&mut self, topic_id: i64, group_id: i64) {
        if let Err(err) = self
            .db
            .in_topic_group(group_id, || self.db.move_topic_to_group(topic_id, group_id))
        {
            return self.report(err);
        }
        self.reload_topic_groups();
        self.reload_topics();
    }

    pub fn new_topic(&mut self) {
        let group = self
            .topics
            .iter()
            .find(|t| Some(t.id) == self.current_topic)
            .map(|t| t.group_id);
        self.new_topic_in_group(group);
    }

    pub fn new_topic_in_group(&mut self, group_id: Option<i64>) {
        match self.find_or_create_topic(group_id) {
            Ok(id) => {
                self.reload_topic_groups();
                self.reload_topics();
                self.select_topic(Some(id));
                self.page = Page::Chat;
            }
            Err(err) => self.report(err),
        }
    }

    fn find_or_create_topic(&self, group: Option<i64>) -> DbResult<i64> {
        let group = match group {
            Some(id) => id,
            None => self.db.default_topic_group_id()?,
        };
        self.db
            .in_topic_group(group, || match self.db.empty_topic_in_group(group)? {
                Some(id) => Ok(id),
                None => Ok(self.db.create_topic_in_group(Some(group))?.id),
            })
    }

    pub fn reload_conversation_groups(&mut self) {
        self.conversation_groups = match self.talk_assistant {
            Some(id) => self.db.list_conversation_groups(id).unwrap_or_else(|err| {
                self.report(err);
                Vec::new()
            }),
            None => Vec::new(),
        };
    }

    pub fn create_conversation_group(&mut self, name: &str) {
        self.create_conversation_group_under(name, None);
    }

    pub fn create_conversation_group_under(&mut self, name: &str, parent_id: Option<i64>) {
        let Some(assistant_id) = self.talk_assistant else {
            return self.report("请先选择助手");
        };
        match self
            .db
            .create_conversation_group_under(assistant_id, name, parent_id)
        {
            Ok(_) => self.reload_conversation_groups(),
            Err(err) => self.report(err),
        }
    }

    pub fn move_conversation_group(&mut self, id: i64, parent_id: Option<i64>) {
        let Some(assistant_id) = self.talk_assistant else {
            return self.report("请先选择助手");
        };
        match self.db.move_conversation_group(assistant_id, id, parent_id) {
            Ok(()) => self.reload_conversation_groups(),
            Err(err) => self.report(err),
        }
    }

    pub fn rename_conversation_group(&mut self, id: i64, name: &str) {
        if !self.conversation_groups.iter().any(|g| g.id == id) {
            return self.report("当前助手下没有该分组");
        }
        match self.db.rename_conversation_group(id, name) {
            Ok(()) => self.reload_conversation_groups(),
            Err(err) => self.report(err),
        }
    }

    pub fn toggle_conversation_group_collapsed(&mut self, id: i64) {
        let Some(group) = self.conversation_groups.iter().find(|g| g.id == id) else {
            return self.report("当前助手下没有该分组");
        };
        match self
            .db
            .set_conversation_group_collapsed(id, !group.collapsed)
        {
            Ok(()) => self.reload_conversation_groups(),
            Err(err) => self.report(err),
        }
    }

    pub fn delete_conversation_group(&mut self, id: i64) {
        if !self.conversation_groups.iter().any(|g| g.id == id) {
            return self.report("当前助手下没有该分组");
        }
        if let Err(err) = self.db.delete_conversation_group(id) {
            self.reload_conversation_groups();
            return self.report(err);
        }
        self.reload_conversation_groups();
        self.reload_conversations();
    }

    pub fn move_conversation_to_group(&mut self, conv_id: i64, group_id: i64) {
        if !self.conversations.iter().any(|c| c.id == conv_id) {
            return self.report("当前助手下没有该对话");
        }
        let Some(assistant_id) = self.talk_assistant else {
            return self.report("请先选择助手");
        };
        if let Err(err) = self.db.in_conversation_group(assistant_id, group_id, || {
            self.db.move_conversation_to_group(conv_id, group_id)
        }) {
            return self.report(err);
        }
        self.reload_conversation_groups();
        self.reload_conversations();
    }

    pub fn new_conversation(&mut self) {
        let group = self
            .conversations
            .iter()
            .find(|c| Some(c.id) == self.current_conversation)
            .map(|c| c.group_id);
        self.new_conversation_in_group(group);
    }

    pub fn new_conversation_in_group(&mut self, group_id: Option<i64>) {
        let Some(assistant_id) = self.talk_assistant else {
            return self.report("请先选择助手");
        };
        match self.find_or_create_conversation(assistant_id, group_id) {
            Ok(id) => {
                self.reload_conversation_groups();
                self.reload_conversations();
                self.select_conversation(Some(id));
            }
            Err(err) => self.report(err),
        }
    }

    fn find_or_create_conversation(&self, assistant_id: i64, group: Option<i64>) -> DbResult<i64> {
        let group = match group {
            Some(id) => id,
            None => self.db.default_conversation_group_id(assistant_id)?,
        };
        self.db.in_conversation_group(assistant_id, group, || {
            match self.db.empty_conversation_in_group(assistant_id, group)? {
                Some(id) => Ok(id),
                None => Ok(self
                    .db
                    .create_conversation_in_group(assistant_id, Some(group))?
                    .id),
            }
        })
    }
}
