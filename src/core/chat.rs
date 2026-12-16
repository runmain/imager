use super::{AppCore, CoreJob, TalkTab, TitleFor};
use crate::api::{self, ChatOutcome};
use crate::db::{Role, Status};

impl AppCore {
    // ---------- 聊天：助手 / 对话 ----------

    pub fn reload_assistants(&mut self) {
        match self.db.list_assistants() {
            Ok(list) => {
                // 设置的详情选择与聊天会话独立；仅在初次载入或原助手被删除时回退。
                if !list.iter().any(|a| Some(a.id) == self.settings_assistant) {
                    self.settings_assistant = list.first().map(|a| a.id);
                }
                self.assistants = list;
            }
            Err(err) => self.report(err),
        }
    }

    pub fn reload_conversations(&mut self) {
        self.conversations = match self.talk_assistant {
            Some(id) => self.db.list_conversations(id).unwrap_or_else(|err| {
                self.banner = Some(err);
                Vec::new()
            }),
            None => Vec::new(),
        };
    }

    pub fn reload_chat_messages(&mut self) {
        self.chat_messages = match self.current_conversation {
            Some(id) => self.db.list_chat_messages(id).unwrap_or_else(|err| {
                self.banner = Some(err);
                Vec::new()
            }),
            None => Vec::new(),
        };
    }

    /// 选中助手并切到它的对话列表，默认打开最近的对话。
    pub fn select_assistant(&mut self, id: Option<i64>) {
        if self.talk_assistant != id && self.current_conversation.is_none() {
            self.conversation_drafts.clear_active(None);
        }
        self.talk_assistant = id;
        self.talk_tab = TalkTab::Conversations;
        self.reload_conversation_groups();
        self.reload_conversations();
        let first = self.conversations.first().map(|c| c.id);
        self.select_conversation(first);
    }

    pub fn select_conversation(&mut self, id: Option<i64>) {
        self.conversation_drafts.on_select(id);
        self.current_conversation = id;
        if let Some(c) = id.and_then(|id| self.conversations.iter().find(|c| c.id == id))
            && let Some(sel) = c.last_provider_id.zip(c.last_model_id.clone())
        {
            self.talk_model = Some(sel);
        }
        self.ensure_talk_model();
        self.reload_chat_messages();
    }

    pub fn delete_conversation(&mut self, id: i64) {
        if let Err(err) = self.db.delete_conversation(id) {
            return self.report(err);
        }
        self.forget_stream(id);
        self.reload_conversations();
        let active = self.current_conversation == Some(id);
        let next = if active {
            self.conversations.first().map(|c| c.id)
        } else {
            self.current_conversation
        };
        self.conversation_drafts.on_delete(id, next);
        if active {
            self.select_conversation(next);
        }
    }

    fn forget_stream(&mut self, conversation_id: i64) {
        self.chatting.remove(&conversation_id);
        if let Some(message_id) = self.pending_replies.remove(&conversation_id) {
            self.streaming.remove(&message_id);
        }
    }

    /// 设置 → 助手：新增一个助手并选中。
    pub fn add_assistant(&mut self) {
        match self.db.add_assistant("新助手", "") {
            Ok(id) => {
                self.reload_assistants();
                self.settings_assistant = Some(id);
            }
            Err(err) => self.report(err),
        }
    }

    /// 名称为空的中间编辑状态不落库。
    pub fn save_assistant(&mut self, id: i64) {
        let Some(a) = self.assistants.iter().find(|a| a.id == id).cloned() else {
            return;
        };
        if a.name.trim().is_empty() {
            return;
        }
        if let Err(err) = self.db.update_assistant(&a) {
            self.report(err);
        }
    }

    pub fn delete_assistant(&mut self, id: i64) {
        let removed = match self.db.list_conversations(id) {
            Ok(list) => list,
            Err(err) => return self.report(err),
        };
        if let Err(err) = self.db.delete_assistant(id) {
            return self.report(err);
        }
        self.reload_assistants();
        if self.talk_assistant == Some(id) {
            let first = self.assistants.first().map(|a| a.id);
            self.select_assistant(first);
            self.talk_tab = TalkTab::Assistants;
        }
        for c in removed {
            self.forget_stream(c.id);
            self.conversation_drafts
                .on_delete(c.id, self.current_conversation);
        }
    }

    // ---------- 聊天：发送 ----------

    pub fn talk_send_blocker(&self) -> Option<&'static str> {
        if self.talk_model.is_none() {
            return Some("请先在设置中添加供应商并保留模型");
        }
        if self.talk_assistant.is_none() {
            return Some("请先选择助手");
        }
        if self
            .current_conversation
            .is_some_and(|c| self.chatting.contains(&c))
        {
            return Some("当前对话正在生成中");
        }
        if self
            .conversation_drafts
            .get(self.current_conversation)
            .trim()
            .is_empty()
        {
            return Some("请输入内容");
        }
        None
    }

    pub fn send_chat(&mut self) {
        if self.talk_send_blocker().is_some() {
            return;
        }
        let (Some((provider_id, model)), Some(assistant_id)) =
            (self.talk_model.clone(), self.talk_assistant)
        else {
            return;
        };
        let Some(p) = self.provider(provider_id).cloned() else {
            return self.report("供应商不存在");
        };
        let system = self
            .assistants
            .iter()
            .find(|a| a.id == assistant_id)
            .map(|a| a.system_prompt.clone())
            .unwrap_or_default();
        let draft = self.current_conversation;
        let prompt = self.conversation_drafts.get(draft).trim().to_owned();
        let conversation_id = match self.current_conversation {
            Some(id) => id,
            None => match self.db.create_conversation(assistant_id) {
                Ok(c) => c.id,
                Err(err) => return self.report(err),
            },
        };
        let stored = match self.db.list_chat_messages(conversation_id) {
            Ok(m) => m,
            Err(err) => return self.report(err),
        };
        let triples: Vec<(Role, &str, Status)> = stored
            .iter()
            .map(|m| (m.role, m.content.as_str(), m.status))
            .collect();
        let history = api::build_history(&triples, &prompt);
        let body = api::chat_body(p.kind, &model, &system, &history);
        if let Err(err) = self.db.add_chat_user(
            conversation_id,
            &prompt,
            provider_id,
            &model,
            &body.to_string(),
        ) {
            return self.report(err);
        }
        if let Err(err) = self
            .db
            .set_conversation_model(conversation_id, provider_id, &model)
        {
            self.report(err);
        }
        let message_id = match self.db.add_chat_pending(conversation_id) {
            Ok(id) => id,
            Err(err) => return self.report(err),
        };
        self.conversation_drafts.clear_active(draft);
        self.current_conversation = Some(conversation_id);
        self.conversation_drafts
            .on_select(self.current_conversation);
        self.chatting.insert(conversation_id);
        self.pending_replies.insert(conversation_id, message_id);
        if p.base_url.trim().is_empty() || p.api_key.trim().is_empty() {
            let error = Some(format!("供应商「{}」缺少 API Base URL 或 API Key", p.name));
            return self.finish_chat(
                conversation_id,
                message_id,
                ChatOutcome {
                    error,
                    ..Default::default()
                },
            );
        }
        self.streaming.insert(message_id, String::new());
        self.reload_conversations();
        self.reload_chat_messages();

        let (tx, notifier) = (self.tx.clone(), self.notifier.clone());
        self.spawn(move || {
            let outcome = api::stream_chat(p.kind, &p.base_url, &p.api_key, &body, &mut |d| {
                if tx
                    .send(CoreJob::ChatDelta {
                        message_id,
                        delta: d.to_owned(),
                    })
                    .is_ok()
                {
                    notifier.notify();
                }
            });
            CoreJob::ChatDone {
                conversation_id,
                message_id,
                outcome,
            }
        });
    }

    pub(super) fn finish_chat(
        &mut self,
        conversation_id: i64,
        message_id: i64,
        outcome: ChatOutcome,
    ) {
        if self.pending_replies.get(&conversation_id) != Some(&message_id) {
            return;
        }
        self.forget_stream(conversation_id);
        let status = if outcome.error.is_none() {
            Status::Success
        } else {
            Status::Error
        };
        if let Err(err) = self.db.finish_chat(
            message_id,
            status,
            &outcome.text,
            outcome.http_status,
            outcome.error.as_deref(),
        ) {
            self.report(err);
        }
        self.auto_title(TitleFor::Conversation(conversation_id));
        self.reload_conversations();
        if self.current_conversation == Some(conversation_id) {
            self.reload_chat_messages();
        }
    }

    /// 测试与状态检查用：是否有聊天请求进行中。
    pub fn is_chatting(&self) -> bool {
        !self.chatting.is_empty()
    }
}
