use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{AppCore, CoreJob, TalkTab, TitleFor};
use crate::api::{self, ChatOutcome, ChatParams};
use crate::db::{ChatAttachment, ChatMessage, NewAttachment, Provider, Role, Status};

pub(crate) struct ChatRetry {
    original: Vec<ChatMessage>,
    target: ChatMessage,
    index: usize,
    provider: Provider,
    model: String,
    wire: serde_json::Value,
    edited_attachments: Option<Vec<NewAttachment>>,
}
impl ChatRetry {
    pub(crate) fn affected(&self) -> usize {
        self.original.len() - self.index - 1
    }
}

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
        // 重试仅投影到当前视图，旧问答（含后续轮次）一直留在库内。
        if let Some(cid) = self.current_conversation
            && let Some(retry) = self.chat_retries.get(&cid)
            && let Some(&id) = self.pending_replies.get(&cid)
        {
            self.chat_messages = retry.original[..retry.index].to_vec();
            let mut preview = retry.target.clone();
            if let Some(attachments) = &retry.edited_attachments {
                preview.attachments = attachments
                    .iter()
                    .enumerate()
                    .map(|(i, a)| ChatAttachment {
                        id: -(i as i64 + 1),
                        message_id: preview.id,
                        kind: a.kind,
                        filename: a.filename.clone(),
                        mime_type: a.mime_type.clone(),
                        local_path: a.local_path.clone(),
                        size_bytes: a.size_bytes,
                        width: a.width,
                        height: a.height,
                    })
                    .collect();
            }
            self.chat_messages.push(preview);
            self.chat_messages.push(ChatMessage {
                id,
                conversation_id: cid,
                provider_id: Some(retry.provider.id),
                reply_to: Some(retry.target.id),
                role: Role::Assistant,
                status: Status::Pending,
                model_id: Some(retry.model.clone()),
                content: String::new(),
                thinking: String::new(),
                created_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                request_json: None,
                http_status: None,
                error: None,
                response_body: None,
                input_tokens: None,
                output_tokens: None,
                attachments: vec![],
            });
        }
    }

    /// 选中助手并切到它的对话列表，默认打开最近的对话。
    pub fn select_assistant(&mut self, id: Option<i64>) {
        if self.talk_assistant != id && self.current_conversation.is_none() {
            self.conversation_drafts.clear_active(None);
            self.chat_attachments_draft.clear_active(None);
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
        self.chat_attachments_draft.on_select(id);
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
        self.chat_attachments_draft.on_delete(id, next);
        if active {
            self.select_conversation(next);
        }
    }

    fn forget_stream(&mut self, conversation_id: i64) {
        self.chat_retries.remove(&conversation_id);
        self.chatting.remove(&conversation_id);
        self.chat_cancels.remove(&conversation_id);
        if let Some(message_id) = self.pending_replies.remove(&conversation_id) {
            self.streaming.remove(&message_id);
            self.streaming_thinking.remove(&message_id);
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
            self.chat_attachments_draft
                .on_delete(c.id, self.current_conversation);
        }
    }

    // ---------- 聊天：附件管理 ----------

    pub fn add_chat_attachment_file(&mut self, path: &std::path::Path) -> bool {
        let draft = self.chat_attachments_draft.get(self.current_conversation);
        let result = self.import_chat_attachment(draft, path);
        self.push_chat_attachment(result)
    }

    pub(crate) fn import_chat_attachment(
        &self,
        draft: &[NewAttachment],
        path: &std::path::Path,
    ) -> Result<NewAttachment, String> {
        self.prepare_chat_attachment(draft, |dir, remaining| {
            crate::storage::import_attachment_with_budget(dir, path, remaining)
        })
    }

    pub fn add_chat_attachment_bytes(&mut self, filename: &str, bytes: &[u8]) -> bool {
        let draft = self.chat_attachments_draft.get(self.current_conversation);
        let result = self.prepare_chat_attachment(draft, |dir, remaining| {
            crate::storage::check_attachment_budget(bytes.len() as u64, remaining)?;
            crate::storage::save_attachment_bytes(dir, filename, bytes)
        });
        self.push_chat_attachment(result)
    }

    fn prepare_chat_attachment(
        &self,
        draft: &[NewAttachment],
        save: impl FnOnce(&std::path::Path, u64) -> Result<crate::storage::SavedAttachment, String>,
    ) -> Result<NewAttachment, String> {
        use crate::storage::{MAX_ATTACHMENTS_PER_MESSAGE, MAX_TOTAL_ATTACHMENT_BYTES};
        if draft.len() >= MAX_ATTACHMENTS_PER_MESSAGE {
            return Err(format!(
                "单条消息最多添加 {MAX_ATTACHMENTS_PER_MESSAGE} 个附件"
            ));
        }
        let remaining = draft
            .iter()
            .fold(MAX_TOTAL_ATTACHMENT_BYTES as u64, |left, a| {
                left.saturating_sub(a.size_bytes)
            });
        let saved = save(&self.db.attachments_dir(), remaining)?;
        Ok(NewAttachment {
            kind: saved.kind,
            filename: saved.filename,
            mime_type: saved.mime_type,
            local_path: saved.local_path.to_string_lossy().to_string(),
            size_bytes: saved.size_bytes,
            width: saved.width,
            height: saved.height,
        })
    }

    fn push_chat_attachment(&mut self, attachment: Result<NewAttachment, String>) -> bool {
        match attachment {
            Ok(a) => {
                self.chat_attachments_draft
                    .push(self.current_conversation, a);
                true
            }
            Err(err) => {
                self.report(err);
                false
            }
        }
    }

    pub fn remove_chat_attachment(&mut self, index: usize) {
        self.chat_attachments_draft
            .remove(self.current_conversation, index);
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
            && self
                .chat_attachments_draft
                .get(self.current_conversation)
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
        let draft = self.current_conversation;
        let prompt = self.conversation_drafts.get(draft).trim().to_owned();
        self.send_chat_impl(None, prompt, true);
    }

    fn send_chat_impl(
        &mut self,
        target_conversation: Option<i64>,
        prompt: String,
        clear_draft: bool,
    ) {
        let (Some((provider_id, model)), Some(assistant_id)) =
            (self.talk_model.clone(), self.talk_assistant)
        else {
            return;
        };
        let Some(p) = self.provider(provider_id).cloned() else {
            return self.report("供应商不存在");
        };
        let assistant = self
            .assistants
            .iter()
            .find(|a| a.id == assistant_id)
            .cloned();
        let system = assistant
            .as_ref()
            .map(|a| a.system_prompt.clone())
            .unwrap_or_default();
        let history_limit = assistant.as_ref().and_then(|a| a.history_limit);
        let params = ChatParams {
            temperature: assistant.as_ref().and_then(|a| a.temperature),
            max_tokens: assistant.as_ref().and_then(|a| a.max_tokens),
            reasoning_effort: assistant.as_ref().and_then(|a| a.reasoning_effort.clone()),
        };

        let conversation_id = match target_conversation.or(self.current_conversation) {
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
        let attachments = self
            .chat_attachments_draft
            .get(self.current_conversation)
            .to_vec();
        let history = api::build_multimodal_history(&stored, &prompt, &attachments, history_limit);
        let (wire_body, redacted_body) =
            match api::chat_body_multimodal(p.kind, &model, &system, &history, &params) {
                Ok(bodies) => bodies,
                Err(err) => return self.report(err),
            };
        if let Err(err) = self.db.add_chat_user_with_attachments(
            conversation_id,
            &prompt,
            provider_id,
            &model,
            &redacted_body.to_string(),
            &attachments,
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
        if clear_draft {
            self.conversation_drafts
                .clear_active(self.current_conversation);
            self.chat_attachments_draft
                .clear_active(self.current_conversation);
        }
        self.current_conversation = Some(conversation_id);
        self.conversation_drafts
            .on_select(self.current_conversation);
        self.chat_attachments_draft
            .on_select(self.current_conversation);
        self.start_chat_request(conversation_id, message_id, p, wire_body);
    }

    fn start_chat_request(
        &mut self,
        conversation_id: i64,
        message_id: i64,
        p: Provider,
        wire_body: serde_json::Value,
    ) {
        self.chatting.insert(conversation_id);
        self.pending_replies.insert(conversation_id, message_id);
        let cancel = Arc::new(AtomicBool::new(false));
        self.chat_cancels.insert(conversation_id, cancel.clone());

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
        self.streaming_thinking.insert(message_id, String::new());
        self.reload_conversations();
        self.reload_chat_messages();

        let (tx, notifier) = (self.tx.clone(), self.notifier.clone());
        let cancel_thread = cancel;
        self.spawn(move || {
            let outcome = api::stream_chat_with_control(
                p.kind,
                &p.base_url,
                &p.api_key,
                &wire_body,
                &cancel_thread,
                &mut |d| {
                    if tx
                        .send(CoreJob::ChatDelta {
                            message_id,
                            delta: d.to_owned(),
                        })
                        .is_ok()
                    {
                        notifier.notify();
                    }
                },
                &mut |t| {
                    if tx
                        .send(CoreJob::ChatThinkingDelta {
                            message_id,
                            delta: t.to_owned(),
                        })
                        .is_ok()
                    {
                        notifier.notify();
                    }
                },
            );
            CoreJob::ChatDone {
                conversation_id,
                message_id,
                outcome,
            }
        });
    }

    /// 停止生成（Abort）：置位取消令牌，立即保存已收到的文本与思考并标记 Interrupted，解除 chatting。
    pub fn stop_chat(&mut self, conversation_id: i64) {
        if let Some(cancel) = self.chat_cancels.get(&conversation_id) {
            cancel.store(true, Ordering::Relaxed);
        }
        let Some(&message_id) = self.pending_replies.get(&conversation_id) else {
            return;
        };
        if self.chat_retries.contains_key(&conversation_id) {
            self.forget_stream(conversation_id);
            if self.current_conversation == Some(conversation_id) {
                self.reload_chat_messages();
            }
            return;
        }
        let text = self.streaming.remove(&message_id).unwrap_or_default();
        let thinking = self
            .streaming_thinking
            .remove(&message_id)
            .unwrap_or_default();
        self.chatting.remove(&conversation_id);
        self.chat_cancels.remove(&conversation_id);
        self.pending_replies.remove(&conversation_id);

        if let Err(err) = self.db.finish_chat_ex(
            message_id,
            Status::Interrupted,
            &text,
            None,
            None,
            &thinking,
            None,
            None,
            None,
        ) {
            self.report(err);
        }
        self.reload_conversations();
        if self.current_conversation == Some(conversation_id) {
            self.reload_chat_messages();
        }
    }

    pub fn regenerate_chat(&mut self, id: i64) {
        self.prepare_chat_retry(id, Role::Assistant, None);
    }

    pub fn retry_chat_user(&mut self, id: i64) {
        self.prepare_chat_retry(id, Role::User, None);
    }

    /// 从指定助手消息分叉一个新聊天对话并立即切换过去。
    pub fn fork_conversation_from(&mut self, message_id: i64) -> Option<i64> {
        let conversation_id = self.current_conversation?;
        if self.chatting.contains(&conversation_id) {
            self.report("当前对话正在生成中，请稍后再试");
            return None;
        }
        match self.db.fork_conversation_up_to(conversation_id, message_id) {
            Ok(forked) => {
                let id = forked.id;
                self.reload_conversations();
                self.select_conversation(Some(id));
                Some(id)
            }
            Err(err) => {
                self.report(err);
                None
            }
        }
    }

    pub fn edit_and_resend_chat(&mut self, id: i64, text: String) {
        self.prepare_chat_retry(id, Role::User, Some((text, None)));
    }

    pub(crate) fn resend_chat_edit(
        &mut self,
        id: i64,
        text: String,
        attachments: Vec<NewAttachment>,
    ) {
        self.prepare_chat_retry(id, Role::User, Some((text, Some(attachments))));
    }

    fn prepare_chat_retry(
        &mut self,
        id: i64,
        role: Role,
        edited: Option<(String, Option<Vec<NewAttachment>>)>,
    ) {
        let Some(cid) = self.current_conversation else {
            return;
        };
        if self.chatting.contains(&cid) || self.retry_prompt.is_some() {
            return self.report("对话正在处理中");
        }
        let original = match self.db.list_chat_messages(cid) {
            Ok(list) => list,
            Err(err) => return self.report(err),
        };
        let Some(pos) = original.iter().position(|m| m.id == id && m.role == role) else {
            return self.report("目标消息不属于当前对话");
        };
        let Some(index) = pos
            .checked_sub(usize::from(role == Role::Assistant))
            .filter(|&i| {
                original[i].role == Role::User
                    && (role == Role::User || original[pos].reply_to == Some(original[i].id))
            })
        else {
            return self.report("没有对应的用户消息");
        };
        let mut target = original[index].clone();
        let original_attachments: Vec<_> =
            target.attachments.iter().map(NewAttachment::from).collect();
        let edited_attachments = edited.and_then(|(text, attachments)| {
            target.content = text.trim().to_owned();
            attachments.filter(|a| *a != original_attachments)
        });
        let attachments = edited_attachments
            .as_deref()
            .unwrap_or(&original_attachments);
        if target.content.trim().is_empty() && attachments.is_empty() {
            return self.report("请输入内容或保留附件");
        }
        let Some((pid, model)) = self.talk_model.clone() else {
            return self.report("请先选择模型");
        };
        let Some(provider) = self
            .provider(pid)
            .filter(|p| {
                p.enabled
                    && !p.base_url.trim().is_empty()
                    && !p.api_key.trim().is_empty()
                    && self
                        .talk_models()
                        .iter()
                        .any(|(id, _, m)| *id == pid && m == &model)
            })
            .cloned()
        else {
            return self.report("当前供应商或模型不可用，请检查设置");
        };
        let Some(assistant) = self
            .assistants
            .iter()
            .find(|a| Some(a.id) == self.talk_assistant)
        else {
            return self.report("请先选择助手");
        };
        if !self
            .conversations
            .iter()
            .any(|c| c.id == cid && c.assistant_id == assistant.id)
        {
            return self.report("对话不属于当前助手");
        }
        let params = ChatParams {
            temperature: assistant.temperature,
            max_tokens: assistant.max_tokens,
            reasoning_effort: assistant.reasoning_effort.clone(),
        };
        let history = api::build_multimodal_history(
            &original[..index],
            &target.content,
            attachments,
            assistant.history_limit,
        );
        let (wire, redacted) = match api::chat_body_multimodal(
            provider.kind,
            &model,
            &assistant.system_prompt,
            &history,
            &params,
        ) {
            Ok(b) => b,
            Err(err) => return self.report(err),
        };
        target.request_json = Some(redacted.to_string());
        target.provider_id = Some(provider.id);
        target.model_id = Some(model.clone());
        let retry = ChatRetry {
            original,
            target,
            index,
            provider,
            model,
            wire,
            edited_attachments,
        };
        if retry.affected() > 1
            || retry
                .original
                .get(index + 1)
                .is_some_and(|m| m.reply_to != Some(retry.target.id))
        {
            self.retry_prompt = Some(retry);
        } else {
            self.dispatch_chat_retry(retry);
        }
    }

    pub fn confirm_chat_retry(&mut self, branch: bool) {
        let Some(mut retry) = self.retry_prompt.take() else {
            return;
        };
        let cid = retry.target.conversation_id;
        if self.current_conversation != Some(cid)
            || self.chatting.contains(&cid)
            || self.talk_model.as_ref() != Some(&(retry.provider.id, retry.model.clone()))
            || self.provider(retry.provider.id) != Some(&retry.provider)
            || self.db.list_chat_messages(cid).as_ref() != Ok(&retry.original)
        {
            return self.report("对话或模型已变化，请重新操作");
        }
        if branch {
            let end = retry
                .original
                .get(retry.index + 1)
                .filter(|m| m.reply_to == Some(retry.target.id))
                .map_or(retry.target.id, |m| m.id);
            let Some(new_cid) = self.fork_conversation_from(end) else {
                return;
            };
            retry.original = self.chat_messages.clone();
            let Some(user) = retry.original.get(retry.index) else {
                return self.report("分支消息不可用");
            };
            retry.target.id = user.id;
            retry.target.conversation_id = new_cid;
            retry.target.attachments = user.attachments.clone();
            self.talk_model = Some((retry.provider.id, retry.model.clone()));
        }
        self.dispatch_chat_retry(retry);
    }

    fn dispatch_chat_retry(&mut self, mut retry: ChatRetry) {
        let cid = retry.target.conversation_id;
        // SQLite 分配正 ID，临时流使用不重复的负 ID，隔离停止后的迟到事件。
        let id = self.next_preview_id;
        self.next_preview_id -= 1;
        let wire = retry.wire.take();
        let provider = retry.provider.clone();
        self.chat_retries.insert(cid, retry);
        self.start_chat_request(cid, id, provider, wire);
    }

    /// 删除单条聊天消息（若正在生成中则阻止）。
    pub fn delete_chat_message(&mut self, message_id: i64) {
        let Some(conversation_id) = self.current_conversation else {
            return;
        };
        if self.chatting.contains(&conversation_id) {
            return self.report("正在生成中，无法删除消息");
        }
        if !self.chat_messages.iter().any(|m| m.id == message_id) {
            return self.report("目标消息不在当前记录中");
        }
        if let Err(err) = self.db.delete_chat_message(message_id) {
            return self.report(err);
        }
        self.reload_chat_messages();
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
        let retry = self.chat_retries.remove(&conversation_id);
        self.forget_stream(conversation_id);
        if let Some(retry) = retry {
            if let Some(error) = &outcome.error {
                self.report(format!("重试失败，原历史已保留：{error}"));
            } else if outcome.cancelled || outcome.text.trim().is_empty() {
                self.report("没有收到有效正文，原历史已保留");
            } else if let Err(err) = self.db.commit_chat_retry(
                &retry.original,
                &retry.target,
                retry.provider.id,
                &retry.model,
                retry.edited_attachments.as_deref(),
                &outcome,
            ) {
                self.report(err);
            }
            self.reload_conversations();
            if self.current_conversation == Some(conversation_id) {
                self.reload_chat_messages();
            }
            return;
        }
        let status = if outcome.cancelled {
            Status::Interrupted
        } else if outcome.error.is_none() {
            Status::Success
        } else {
            Status::Error
        };
        if let Err(err) = self.db.finish_chat_ex(
            message_id,
            status,
            &outcome.text,
            outcome.http_status,
            outcome.error.as_deref(),
            &outcome.thinking,
            None,
            outcome.input_tokens,
            outcome.output_tokens,
        ) {
            self.report(err);
        }
        if !outcome.cancelled {
            self.auto_title(TitleFor::Conversation(conversation_id));
        }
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
