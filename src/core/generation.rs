use std::path::{Path, PathBuf};

use super::{AppCore, CoreJob, DEFAULT_SIZE, TitleFor, parse_size_str};
use crate::api::{
    self, ChatAttachmentRef, ChatParams, ChatTurn, EditRequest, GenerateRequest, GenerationOutcome,
};
use crate::db::{
    AssistantResult, ImageMode, ImageRecord, ReferenceRecord, Role, SentRequest, Status,
};
use crate::storage::{self, AttachmentKind};

pub(crate) struct ImageRetry {
    original: Vec<crate::db::Message>,
    target: crate::db::Message,
    args: GenerationDispatchArgs,
}

pub(crate) struct PendingImageSend {
    pub(crate) topic_id: i64,
    pub(crate) draft: Option<i64>,
    pub(crate) prompt: String,
    pub(crate) sent: SentRequest,
    pub(crate) mode: ImageMode,
    pub(crate) stored_refs: Vec<ReferenceRecord>,
    args: GenerationDispatchArgs,
}
impl ImageRetry {
    pub(crate) fn affected(&self) -> usize {
        self.original
            .iter()
            .filter(|m| m.id > self.target.id)
            .count()
    }
}

#[derive(Clone)]
struct GenerationDispatchArgs {
    topic_id: i64,
    user_id: i64,
    provider_id: i64,
    model: String,
    prompt: String,
    size: String,
    mode: ImageMode,
    count: u8,
    references: Vec<ReferenceRecord>,
    mask: Option<ReferenceRecord>,
    history: Vec<ChatTurn>,
}

pub(crate) struct ImageInput {
    pub mode: ImageMode,
    pub references: Vec<ReferenceRecord>,
    pub mask: Option<ReferenceRecord>,
    pub automatic: bool,
}

fn usable_image(path: &str) -> bool {
    use std::io::Read;
    let mut header = [0; 12];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok()
        && storage::detect_format(&header).is_some()
}

fn successful_rounds(
    messages: &[crate::db::Message],
    topic_id: i64,
    cutoff: Option<i64>,
) -> impl DoubleEndedIterator<Item = (&crate::db::Message, &crate::db::Message)> {
    messages.windows(2).filter_map(move |pair| {
        let (user, answer) = (&pair[0], &pair[1]);
        (user.topic_id == topic_id
            && answer.topic_id == topic_id
            && user.role == Role::User
            && answer.role == Role::Assistant
            && user.status == Status::Success
            && answer.status == Status::Success
            && answer.parent_id == Some(user.id)
            && cutoff.is_none_or(|end| user.id < end && answer.id < end))
        .then_some((user, answer))
    })
}

impl AppCore {
    pub fn reload_topics(&mut self) {
        match self.db.list_topics() {
            Ok(t) => self.topics = t,
            Err(err) => self.report(err),
        }
    }

    pub fn reload_messages(&mut self) {
        self.messages = match self.current_topic {
            Some(id) => self.db.list_messages(id).unwrap_or_else(|err| {
                self.banner = Some(err);
                Vec::new()
            }),
            None => Vec::new(),
        };
    }

    pub fn select_topic(&mut self, id: Option<i64>) {
        self.topic_drafts.on_select(id);
        self.topic_references_draft.on_select(id);
        self.current_topic = id;
        self.body_cache.clear();
        if let Some(t) = id.and_then(|id| self.topics.iter().find(|t| t.id == id)) {
            self.chat_model = t.last_provider_id.zip(t.last_model_id.clone());
            self.chat_size = t.last_size.clone().unwrap_or_else(|| DEFAULT_SIZE.into());
            self.image_mode = t.last_mode;
            self.image_count = t.last_count.clamp(1, 4);
        }
        self.image_carry_context = match id {
            Some(id) => self.db.topic_carry_context(id).unwrap_or_else(|e| {
                self.report(e);
                false
            }),
            None => true,
        };
        self.sync_custom_size_from_chat_size();
        self.ensure_chat_model();
        self.reload_messages();
    }

    // 同步更新工具栏与话题缓存；持久化失败时两者均保持原值。
    fn set_image_selection(
        &mut self,
        model: Option<(i64, String)>,
        size: String,
        mode: ImageMode,
        count: u8,
    ) {
        if let Some(id) = self.current_topic {
            let selected = model.as_ref().map(|(pid, m)| (*pid, m.as_str()));
            if let Err(e) = self
                .db
                .save_topic_selection(id, selected, &size, mode, count)
            {
                self.sync_custom_size_from_chat_size();
                return self.report(e);
            }
            if let Some(topic) = self.topics.iter_mut().find(|t| t.id == id) {
                (topic.last_provider_id, topic.last_model_id) = model.clone().unzip();
                topic.last_size = Some(size.clone());
                topic.last_mode = mode;
                topic.last_count = count;
            }
        }
        self.chat_model = model;
        self.chat_size = size;
        self.image_mode = mode;
        self.image_count = count;
        self.sync_custom_size_from_chat_size();
    }

    pub fn set_image_mode(&mut self, mode: ImageMode) {
        if self.image_mode == mode {
            return;
        }
        let model = self.image_model_for(mode);
        self.set_image_selection(model, self.chat_size.clone(), mode, self.image_count);
    }

    pub fn set_image_count(&mut self, count: u8) {
        let count = count.clamp(1, 4);
        if self.image_count != count {
            self.set_image_selection(
                self.chat_model.clone(),
                self.chat_size.clone(),
                self.image_mode,
                count,
            );
        }
    }

    pub fn set_image_model(&mut self, model: (i64, String)) {
        self.set_image_selection(
            Some(model),
            self.chat_size.clone(),
            self.image_mode,
            self.image_count,
        );
    }

    pub fn set_image_size(&mut self, size: String) {
        self.set_image_selection(
            self.chat_model.clone(),
            size,
            self.image_mode,
            self.image_count,
        );
    }

    pub fn set_image_carry_context(&mut self, on: bool) {
        if let Some(id) = self.current_topic
            && let Err(e) = self.db.set_topic_carry_context(id, on)
        {
            return self.report(e);
        }
        self.image_carry_context = on;
    }

    pub fn add_topic_reference_file(&mut self, path: &Path) -> bool {
        let current = self.topic_references_draft.references(self.current_topic);
        if current.len() >= 4 {
            self.report("最多添加 4 张参考图");
            return false;
        }
        let dir = self.db.attachments_dir();
        let att = match storage::import_attachment_file(&dir, path) {
            Ok(a) => a,
            Err(e) => {
                self.report(e);
                return false;
            }
        };
        if att.kind != AttachmentKind::Image {
            let _ = std::fs::remove_file(&att.local_path);
            self.report("参考图仅支持 PNG/JPG/WEBP/GIF 图片");
            return false;
        }
        self.topic_references_draft.push_reference(
            self.current_topic,
            ReferenceRecord {
                role: "reference".into(),
                local_path: att.local_path.display().to_string(),
                filename: att.filename,
                mime_type: att.mime_type,
            },
        );
        true
    }

    pub fn add_topic_reference_existing(&mut self, local_path: &str) -> bool {
        let current = self.topic_references_draft.references(self.current_topic);
        if current.len() >= 4 {
            self.report("最多添加 4 张参考图");
            return false;
        }
        let path = Path::new(local_path);
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                self.report(format!("无法读取图片文件：{e}"));
                return false;
            }
        };
        let Some(format) = storage::detect_format(&bytes) else {
            self.report("参考图仅支持 PNG/JPG/WEBP/GIF 图片");
            return false;
        };
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("reference.png")
            .to_string();
        let mime_type = match format {
            storage::ImageFormat::Png => "image/png",
            storage::ImageFormat::Jpeg => "image/jpeg",
            storage::ImageFormat::Webp => "image/webp",
            storage::ImageFormat::Gif => "image/gif",
        };
        self.topic_references_draft.push_reference(
            self.current_topic,
            ReferenceRecord {
                role: "reference".into(),
                local_path: local_path.to_string(),
                filename,
                mime_type: mime_type.to_string(),
            },
        );
        true
    }

    pub fn set_topic_mask_file(&mut self, path: &Path) -> bool {
        let dir = self.db.attachments_dir();
        let att = match storage::import_attachment_file(&dir, path) {
            Ok(a) => a,
            Err(e) => {
                self.report(e);
                return false;
            }
        };
        if att.mime_type != "image/png" {
            let _ = std::fs::remove_file(&att.local_path);
            self.report("蒙版仅支持 PNG 图片");
            return false;
        }
        self.topic_references_draft.set_mask(
            self.current_topic,
            ReferenceRecord {
                role: "mask".into(),
                local_path: att.local_path.display().to_string(),
                filename: att.filename,
                mime_type: att.mime_type,
            },
        );
        true
    }

    pub fn clear_topic_mask(&mut self) {
        self.topic_references_draft.clear_mask(self.current_topic);
    }

    pub fn remove_topic_reference(&mut self, index: usize) {
        self.topic_references_draft
            .remove_reference(self.current_topic, index);
    }

    pub fn sync_custom_size_from_chat_size(&mut self) {
        if let Some((w, h)) = parse_size_str(&self.chat_size) {
            self.custom_width = w.to_string();
            self.custom_height = h.to_string();
        }
    }

    pub fn apply_custom_size(&mut self) {
        let w = self
            .custom_width
            .trim()
            .parse::<u32>()
            .unwrap_or(1024)
            .clamp(16, 8192);
        let h = self
            .custom_height
            .trim()
            .parse::<u32>()
            .unwrap_or(1024)
            .clamp(16, 8192);
        self.set_image_size(format!("{w}x{h}"));
    }

    pub fn delete_topic(&mut self, id: i64) {
        if let Err(err) = self.db.delete_topic(id) {
            return self.report(err);
        }
        self.generating.remove(&id);
        self.pending_generations.remove(&id);
        self.image_retries.remove(&id);
        self.reload_topics();
        let active = self.current_topic == Some(id);
        let next = if active {
            self.topics.first().map(|t| t.id)
        } else {
            self.current_topic
        };
        self.topic_drafts.on_delete(id, next);
        self.topic_references_draft.on_delete(id, next);
        if active {
            self.select_topic(next);
        }
    }

    // ---------- 生图 ----------

    /// 获取话题中最近一张成功生成且仍存在于磁盘的图片，供续聊/编辑自动续接上下文。
    pub fn latest_topic_image(&self, topic_id: i64) -> Option<ReferenceRecord> {
        self.latest_topic_image_before(topic_id, None)
    }

    /// 获取话题中在 `before_message_id` 之前最近一张成功生成且仍存在于磁盘的图片。
    pub fn latest_topic_image_before(
        &self,
        topic_id: i64,
        before_message_id: Option<i64>,
    ) -> Option<ReferenceRecord> {
        let list = if self.current_topic == Some(topic_id) {
            std::borrow::Cow::Borrowed(&self.messages)
        } else {
            std::borrow::Cow::Owned(self.db.list_messages(topic_id).unwrap_or_default())
        };
        for (_, m) in successful_rounds(&list, topic_id, before_message_id).rev() {
            for img in m.images.iter().rev() {
                let p = Path::new(&img.local_path);
                if usable_image(&img.local_path) {
                    let filename = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("image.png")
                        .to_string();
                    let mime_type = match img.format.to_ascii_uppercase().as_str() {
                        "JPEG" | "JPG" => "image/jpeg",
                        "WEBP" => "image/webp",
                        "GIF" => "image/gif",
                        _ => "image/png",
                    };
                    return Some(ReferenceRecord {
                        role: "reference".into(),
                        local_path: img.local_path.clone(),
                        filename,
                        mime_type: mime_type.into(),
                    });
                }
            }
        }
        None
    }

    /// 在多轮改图（`/images/edits`）时将本话题前序用户提示词作为上下文注入请求 prompt，
    /// 避免仅发简短修改指令导致原有视觉风格、配色与文案细节丢失。
    fn compose_edit_prompt(
        &self,
        topic_id: i64,
        before_message_id: Option<i64>,
        current_prompt: &str,
    ) -> String {
        let list = if self.current_topic == Some(topic_id) {
            std::borrow::Cow::Borrowed(&self.messages)
        } else {
            std::borrow::Cow::Owned(self.db.list_messages(topic_id).unwrap_or_default())
        };
        if !self.image_carry_context {
            return current_prompt.to_owned();
        }
        let prior: Vec<_> = successful_rounds(&list, topic_id, before_message_id)
            .map(|(u, _)| u.content.trim())
            .filter(|p| !p.is_empty())
            .collect();
        let Some(first) = prior.first() else {
            return current_prompt.to_owned();
        };
        const PREFIX: &str = "请严格基于提供的参考图进行局部修改，沿用原图及前序需求中未要求改动部分的视觉风格、主题配色、文案与整体布局。\n\n【前序对话需求背景】\n";
        const SUFFIX: &str = "\n\n【本次修改要求】\n";
        let budget = 4000 - PREFIX.chars().count() - SUFFIX.chars().count();
        // 先为首轮保留摘要，从最近轮次向前填充，剩余额度归还首轮。
        let mut left = budget - 3 - first.chars().take(512).count();
        let mut tail = Vec::new();
        for (i, text) in prior.iter().enumerate().skip(1).rev() {
            let label = format!("\n{}. ", i + 1);
            if left <= label.len() {
                break;
            }
            let snippet: String = text.chars().take(left - label.len()).collect();
            left -= label.len() + snippet.chars().count();
            tail.push(format!("{label}{snippet}"));
        }
        let summary: String = first.chars().take(512 + left).collect();
        let mut prompt = format!("{PREFIX}1. {summary}");
        prompt.extend(tail.into_iter().rev());
        prompt.push_str(SUFFIX);
        prompt.push_str(current_prompt);
        prompt
    }

    pub(crate) fn image_input(&self) -> ImageInput {
        self.resolve_image_input(
            self.image_mode,
            self.current_topic,
            None,
            self.topic_references_draft.references(self.current_topic),
            self.topic_references_draft.mask(self.current_topic),
        )
    }

    fn resolve_image_input(
        &self,
        mode: ImageMode,
        topic: Option<i64>,
        cutoff: Option<i64>,
        refs: &[ReferenceRecord],
        mask: Option<&ReferenceRecord>,
    ) -> ImageInput {
        let mut references = if mode == ImageMode::Generate {
            Vec::new()
        } else {
            refs.to_vec()
        };
        let mut automatic = false;
        if self.image_carry_context
            && references.is_empty()
            && let Some(prev) = topic.and_then(|id| self.latest_topic_image_before(id, cutoff))
        {
            references.push(prev);
            automatic = true;
        }
        ImageInput {
            mode: if automatic && mode == ImageMode::Generate {
                ImageMode::Edit
            } else {
                mode
            },
            references,
            mask: mask.filter(|_| mode == ImageMode::Edit).cloned(),
            automatic,
        }
    }

    pub fn add_topic_reference_bytes(&mut self, filename: &str, bytes: &[u8]) -> bool {
        let current = self.topic_references_draft.references(self.current_topic);
        if current.len() >= 4 {
            self.report("最多添加 4 张参考图");
            return false;
        }
        let dir = self.db.attachments_dir();
        let att = match storage::save_attachment_bytes(&dir, filename, bytes) {
            Ok(a) => a,
            Err(e) => {
                self.report(e);
                return false;
            }
        };
        if att.kind != AttachmentKind::Image {
            let _ = std::fs::remove_file(&att.local_path);
            self.report("参考图仅支持 PNG/JPG/WEBP/GIF 图片");
            return false;
        }
        self.topic_references_draft.push_reference(
            self.current_topic,
            ReferenceRecord {
                role: "reference".into(),
                local_path: att.local_path.display().to_string(),
                filename: att.filename,
                mime_type: att.mime_type,
            },
        );
        true
    }

    /// 发送不可用时返回原因；可用时返回 `None`。
    pub fn send_blocker(&self) -> Option<&'static str> {
        self.send_blocker_for(&self.image_input())
    }

    pub(crate) fn send_blocker_for(&self, input: &ImageInput) -> Option<&'static str> {
        if self.chat_model.is_none() {
            return Some("请先在设置中添加供应商并保留模型");
        }
        if self
            .current_topic
            .is_some_and(|t| self.generating.contains(&t))
        {
            return Some("当前话题正在生成中");
        }
        if self.topic_drafts.get(self.current_topic).trim().is_empty() {
            return Some("请输入图片描述");
        }
        if input.mode == ImageMode::Edit && input.references.is_empty() {
            return Some("请先添加至少一张参考图");
        }
        if input
            .references
            .iter()
            .chain(&input.mask)
            .any(|r| !usable_image(&r.local_path))
        {
            return Some("参考图或蒙版不可用，请重新选择");
        }
        None
    }

    pub fn send(&mut self) {
        let input = self.image_input();
        if self.send_blocker_for(&input).is_some() {
            return;
        }
        let Some((provider_id, model)) = self.chat_model.clone() else {
            return;
        };
        let draft = self.current_topic;
        let prompt = self.topic_drafts.get(draft).trim().to_owned();
        let topic_id = match self.current_topic {
            Some(id) => id,
            None => match self.db.create_topic() {
                Ok(t) => t.id,
                Err(err) => return self.report(err),
            },
        };
        let size = self.chat_size.clone();
        let count = self.image_count.clamp(1, 4);

        let ImageInput {
            mode: effective_mode,
            references: effective_refs,
            mask: draft_mask,
            ..
        } = input;
        let mut stored_refs = effective_refs.clone();
        if let Some(ref m) = draft_mask {
            stored_refs.push(m.clone());
        }

        let wire_prompt = if effective_mode == ImageMode::Edit {
            self.compose_edit_prompt(topic_id, None, &prompt)
        } else {
            prompt.clone()
        };

        let mut history = Vec::new();
        let sent = match effective_mode {
            ImageMode::Generate => {
                let req = GenerateRequest {
                    model: model.clone(),
                    prompt: prompt.clone(),
                    size: size.clone(),
                    n: count,
                };
                SentRequest {
                    provider_id,
                    model_id: model.clone(),
                    size: size.clone(),
                    request_json: api::generation_body(&req).to_string(),
                }
            }
            ImageMode::Edit => {
                let ref_names: Vec<&str> =
                    effective_refs.iter().map(|r| r.filename.as_str()).collect();
                let mask_name = draft_mask.as_ref().map(|m| m.filename.as_str());
                let req_json = serde_json::json!({
                    "model": model,
                    "prompt": wire_prompt,
                    "size": size,
                    "n": count,
                    "references": ref_names,
                    "mask": mask_name,
                });
                SentRequest {
                    provider_id,
                    model_id: model.clone(),
                    size: size.clone(),
                    request_json: req_json.to_string(),
                }
            }
            ImageMode::Chat => {
                history = self.build_chat_mode_history(topic_id, None, &prompt, &effective_refs);
                let Some(p) = self.provider(provider_id) else {
                    return self.report("供应商不存在");
                };
                let (_, redacted) = match api::chat_body_multimodal(
                    p.kind,
                    &model,
                    "",
                    &history,
                    &ChatParams::default(),
                ) {
                    Ok(pair) => pair,
                    Err(e) => return self.report(e),
                };
                SentRequest {
                    provider_id,
                    model_id: model.clone(),
                    size: size.clone(),
                    request_json: redacted.to_string(),
                }
            }
        };

        if draft.is_none()
            && !self.image_carry_context
            && let Err(err) = self.db.set_topic_carry_context(topic_id, false)
        {
            return self.report(err);
        }
        let pending = PendingImageSend {
            topic_id,
            draft,
            prompt,
            sent,
            mode: effective_mode,
            stored_refs,
            args: GenerationDispatchArgs {
                topic_id,
                user_id: 0,
                provider_id,
                model,
                prompt: wire_prompt,
                size,
                mode: effective_mode,
                count,
                references: effective_refs,
                mask: draft_mask,
                history,
            },
        };
        if self.needs_image_send_consent(topic_id, provider_id, effective_mode) {
            self.image_send_prompt = Some(pending);
            return;
        }
        self.commit_image_send(pending);
    }

    fn commit_image_send(&mut self, mut pending: PendingImageSend) {
        let user_id = match self.db.add_user_message_ex(
            pending.topic_id,
            &pending.prompt,
            &pending.sent,
            pending.mode,
            &pending.stored_refs,
        ) {
            Ok(id) => id,
            Err(err) => return self.report(err),
        };
        pending.args.user_id = user_id;
        if let Err(err) = self.db.set_topic_selection_ex(
            pending.topic_id,
            pending.args.provider_id,
            &pending.args.model,
            &pending.args.size,
            pending.mode,
            pending.args.count,
        ) {
            self.report(err);
        }
        self.topic_drafts.clear_active(pending.draft);
        self.topic_references_draft.clear_active(pending.draft);
        self.current_topic = Some(pending.topic_id);
        self.topic_drafts.on_select(self.current_topic);
        self.topic_references_draft.on_select(self.current_topic);
        self.dispatch_generation(pending.args);
    }

    fn needs_image_send_consent(&self, topic_id: i64, provider_id: i64, mode: ImageMode) -> bool {
        if !self.image_carry_context || !matches!(mode, ImageMode::Chat | ImageMode::Edit) {
            return false;
        }
        // 助手消息由 `add_pending_assistant` 创建时尚未带供应商字段；跨供应商判断应以
        // 每轮已持久化的用户请求为准，不能把所有历史助手的 NULL provider_id 误判为跨供应商。
        successful_rounds(&self.messages, topic_id, None)
            .any(|(user, _assistant)| user.provider_id != Some(provider_id))
    }

    pub(crate) fn image_send_consent_details(&self) -> Option<(String, String, usize, usize)> {
        let pending = self.image_send_prompt.as_ref()?;
        let provider = self.provider(pending.args.provider_id)?.name.clone();
        let rounds = pending.args.history.len().saturating_sub(1) / 2;
        let refs = pending
            .args
            .history
            .iter()
            .map(|turn| turn.attachments.len())
            .sum();
        Some((provider, pending.args.model.clone(), rounds, refs))
    }

    pub fn confirm_image_send(&mut self) {
        let Some(pending) = self.image_send_prompt.take() else {
            return;
        };
        if self.current_topic != Some(pending.topic_id) {
            return self.report("话题已变化，请重新发送");
        }
        self.commit_image_send(pending);
    }

    pub fn cancel_image_send(&mut self) {
        self.image_send_prompt = None;
    }

    /// 用某条用户消息重新生成，成功后替换已确认的后续历史。
    /// 若该消息之前已有生成图且开启“续聊携带上图”，自动携带前序图片与前序提示词上下文。
    pub fn retry(&mut self, user_message_id: i64) {
        self.retry_with_content(user_message_id, None);
    }

    /// 编辑生图用户消息正文并执行与 `retry` 完全一致的覆盖截断与续聊上下文重发。
    pub fn edit_and_retry_image(&mut self, user_message_id: i64, new_content: String) {
        let trimmed = new_content.trim().to_owned();
        if trimmed.is_empty() {
            return self.report("请输入图片描述");
        }
        self.retry_with_content(user_message_id, Some(trimmed));
    }

    /// 从指定助手消息分叉一个新生图话题并立即切换过去。
    pub fn fork_topic_from(&mut self, message_id: i64) -> Option<i64> {
        let topic_id = self.current_topic?;
        if self.generating.contains(&topic_id) {
            self.report("当前话题正在生成中，请稍后再试");
            return None;
        }
        match self.db.fork_topic_up_to(topic_id, message_id) {
            Ok(forked) => {
                let id = forked.id;
                self.reload_topics();
                self.select_topic(Some(id));
                Some(id)
            }
            Err(err) => {
                self.report(err);
                None
            }
        }
    }

    fn retry_with_content(&mut self, user_message_id: i64, edited_content: Option<String>) {
        let Some(user) = self
            .messages
            .iter()
            .find(|m| m.id == user_message_id && m.role == Role::User)
            .cloned()
        else {
            return;
        };
        if self.generating.contains(&user.topic_id) {
            return self.report("当前话题正在生成中，请稍后再试");
        }
        let (Some(provider_id), Some(model)) = (user.provider_id, user.model_id.clone()) else {
            return self.report("该消息缺少模型信息，无法重试");
        };
        if self.current_topic != Some(user.topic_id) || self.image_retry_prompt.is_some() {
            return;
        }
        if !self.provider(provider_id).is_some_and(|p| {
            p.enabled
                && !p.api_key.trim().is_empty()
                && !p.base_url.trim().is_empty()
                && (user.mode == ImageMode::Chat || p.kind.is_openai_compatible())
        }) || !self
            .models
            .get(&provider_id)
            .is_some_and(|models| models.contains(&model))
        {
            return self.report("原供应商或模型不可用，请检查设置");
        }
        let topic_id = user.topic_id;
        let prompt_text = edited_content
            .as_deref()
            .unwrap_or(&user.content)
            .to_owned();
        let size = user.size.clone().unwrap_or_else(|| DEFAULT_SIZE.into());
        // 重试只复用目标轮的有效张数；旧记录缺失或越界时不增加请求量。
        #[derive(serde::Deserialize)]
        struct SavedCount {
            n: u8,
        }
        let count = user
            .request_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<SavedCount>(raw).ok())
            .map(|request| request.n)
            .filter(|n| (1..=4).contains(n))
            .unwrap_or(1);
        let refs: Vec<_> = user
            .references
            .iter()
            .filter(|r| r.role == "reference")
            .cloned()
            .collect();
        let mask = user.references.iter().find(|r| r.role == "mask");
        let ImageInput {
            mode: effective_mode,
            references: refs,
            mask,
            ..
        } = self.resolve_image_input(
            user.mode,
            Some(topic_id),
            Some(user_message_id),
            &refs,
            mask,
        );

        let wire_prompt = if effective_mode == ImageMode::Edit {
            self.compose_edit_prompt(topic_id, Some(user_message_id), &prompt_text)
        } else {
            prompt_text.clone()
        };

        let mut stored_refs = refs.clone();
        if let Some(ref m) = mask {
            stored_refs.push(m.clone());
        }

        let mut history = Vec::new();
        let request_json = match effective_mode {
            ImageMode::Generate => api::generation_body(&GenerateRequest {
                model: model.clone(),
                prompt: prompt_text.clone(),
                size: size.clone(),
                n: count,
            })
            .to_string(),
            ImageMode::Edit => {
                let ref_names: Vec<&str> = refs.iter().map(|r| r.filename.as_str()).collect();
                let mask_name = mask.as_ref().map(|m| m.filename.as_str());
                serde_json::json!({
                    "model": model,
                    "prompt": wire_prompt,
                    "size": size,
                    "n": count,
                    "references": ref_names,
                    "mask": mask_name,
                })
                .to_string()
            }
            ImageMode::Chat => {
                history = self.build_chat_mode_history(
                    topic_id,
                    Some(user_message_id),
                    &prompt_text,
                    &refs,
                );
                let Some(p) = self.provider(provider_id) else {
                    return self.report("供应商不存在");
                };
                match api::chat_body_multimodal(
                    p.kind,
                    &model,
                    "",
                    &history,
                    &ChatParams::default(),
                ) {
                    Ok((_, redacted)) => redacted.to_string(),
                    Err(e) => return self.report(e),
                }
            }
        };

        let mut target = user;
        target.mode = effective_mode;
        target.content = prompt_text;
        target.references = stored_refs;
        target.request_json = Some(request_json);
        if effective_mode == ImageMode::Edit && refs.is_empty() {
            return self.report("没有可用的参考图，原历史已保留");
        }
        if target
            .references
            .iter()
            .any(|r| !usable_image(&r.local_path))
        {
            return self.report("原参考图或蒙版不可用，原历史已保留");
        }
        let args = GenerationDispatchArgs {
            topic_id,
            user_id: user_message_id,
            provider_id,
            model,
            prompt: wire_prompt,
            size,
            mode: effective_mode,
            count,
            references: refs,
            mask,
            history,
        };
        let retry = ImageRetry {
            original: self.messages.clone(),
            target,
            args,
        };
        if retry
            .original
            .iter()
            .any(|m| m.id > user_message_id && m.parent_id != Some(user_message_id))
        {
            self.image_retry_prompt = Some(retry);
        } else {
            self.dispatch_image_retry(retry);
        }
    }

    pub fn confirm_image_retry(&mut self, branch: bool) {
        let Some(mut retry) = self.image_retry_prompt.take() else {
            return;
        };
        let tid = retry.target.topic_id;
        if self.current_topic != Some(tid)
            || self.generating.contains(&tid)
            || self.db.list_messages(tid).as_ref() != Ok(&retry.original)
        {
            return self.report("话题已变化，请重新操作");
        }
        if branch {
            let end = retry
                .original
                .iter()
                .find(|m| m.parent_id == Some(retry.target.id))
                .map_or(retry.target.id, |m| m.id);
            let Some(tid) = self.fork_topic_from(end) else {
                return;
            };
            let Some(user) = self.messages.iter().rev().find(|m| m.role == Role::User) else {
                return self.report("分支消息不可用");
            };
            retry.original = self.messages.clone();
            retry.target.id = user.id;
            retry.target.topic_id = tid;
            retry.args.user_id = user.id;
            retry.args.topic_id = tid;
        }
        self.dispatch_image_retry(retry);
    }

    fn dispatch_image_retry(&mut self, retry: ImageRetry) {
        let args = retry.args.clone();
        self.image_retries.insert(args.topic_id, retry);
        self.dispatch_generation(args);
    }

    fn build_chat_mode_history(
        &self,
        topic_id: i64,
        before_message_id: Option<i64>,
        next_prompt: &str,
        next_references: &[ReferenceRecord],
    ) -> Vec<ChatTurn> {
        let attachment = |r: &ReferenceRecord| ChatAttachmentRef {
            kind: AttachmentKind::Image,
            filename: r.filename.clone(),
            mime_type: r.mime_type.clone(),
            local_path: PathBuf::from(&r.local_path),
            size_bytes: std::fs::metadata(&r.local_path).map_or(0, |m| m.len()),
        };
        let mut turns = Vec::new();
        if self.image_carry_context {
            let mut seen: std::collections::HashSet<_> = next_references
                .iter()
                .map(|r| r.local_path.as_str())
                .collect();
            for (u, a) in successful_rounds(&self.messages, topic_id, before_message_id) {
                turns.push(ChatTurn {
                    role: Role::User,
                    text: u.content.clone(),
                    attachments: u
                        .references
                        .iter()
                        .filter(|r| {
                            r.role == "reference"
                                && seen.insert(&r.local_path)
                                && usable_image(&r.local_path)
                        })
                        .map(attachment)
                        .collect(),
                });
                turns.push(ChatTurn {
                    role: Role::Assistant,
                    text: a
                        .assistant_text
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "[已生成图片]".into()),
                    attachments: Vec::new(),
                });
            }
        }
        turns.push(ChatTurn {
            role: Role::User,
            text: next_prompt.to_string(),
            attachments: next_references.iter().map(attachment).collect(),
        });
        turns
    }

    fn dispatch_generation(&mut self, args: GenerationDispatchArgs) {
        let GenerationDispatchArgs {
            topic_id,
            user_id,
            provider_id,
            model,
            prompt,
            size,
            mode,
            count,
            references,
            mask,
            history,
        } = args;
        let Some(p) = self.provider(provider_id).cloned() else {
            return self.report("供应商不存在");
        };
        let assistant_id = if self.image_retries.contains_key(&topic_id) {
            let id = self.next_preview_id;
            self.next_preview_id -= 1;
            id
        } else {
            match self.db.add_pending_assistant(topic_id, user_id) {
                Ok(id) => id,
                Err(err) => return self.report(err),
            }
        };
        self.generating.insert(topic_id);
        self.pending_generations.insert(topic_id, assistant_id);
        if p.base_url.trim().is_empty() || p.api_key.trim().is_empty() {
            self.finish_generation(
                topic_id,
                assistant_id,
                GenerationOutcome {
                    error: Some(format!("供应商「{}」缺少 API Base URL 或 API Key", p.name)),
                    ..Default::default()
                },
                None,
            );
            return;
        }
        self.reload_topics();
        self.reload_messages();
        let dir = storage::expand_tilde(&self.settings.image_dir);

        match mode {
            ImageMode::Generate => {
                let req = GenerateRequest {
                    model,
                    prompt,
                    size,
                    n: count,
                };
                self.spawn(move || {
                    let outcome = api::generate_images(&p.base_url, &p.api_key, &req, &dir);
                    CoreJob::Generation {
                        topic_id,
                        assistant_id,
                        outcome,
                        assistant_text: None,
                    }
                });
            }
            ImageMode::Edit => {
                let req = EditRequest {
                    model,
                    prompt,
                    size,
                    n: count,
                    references: references
                        .into_iter()
                        .map(|r| PathBuf::from(r.local_path))
                        .collect(),
                    mask: mask.map(|m| PathBuf::from(m.local_path)),
                };
                self.spawn(move || {
                    let outcome = api::edit_images(&p.base_url, &p.api_key, &req, &dir);
                    CoreJob::Generation {
                        topic_id,
                        assistant_id,
                        outcome,
                        assistant_text: None,
                    }
                });
            }
            ImageMode::Chat => {
                self.spawn(move || {
                    let chat_outcome = api::generate_images_via_chat(
                        p.kind,
                        &p.base_url,
                        &p.api_key,
                        &model,
                        &history,
                        &dir,
                    );
                    CoreJob::Generation {
                        topic_id,
                        assistant_id,
                        outcome: chat_outcome.outcome,
                        assistant_text: chat_outcome.assistant_text,
                    }
                });
            }
        }
    }

    /// 停止当前生图任务：立即标记该条待回复消息为 Interrupted 并忽略迟到的后台结果。
    pub fn stop_generation(&mut self, topic_id: i64) {
        self.generating.remove(&topic_id);
        let Some(assistant_id) = self.pending_generations.remove(&topic_id) else {
            return;
        };
        if self.image_retries.remove(&topic_id).is_some() {
            if self.current_topic == Some(topic_id) {
                self.reload_messages();
            }
            return;
        }
        let result = AssistantResult {
            status: Status::Interrupted,
            http_status: None,
            response_body: None,
            error: None,
            failures: Vec::new(),
            images: Vec::new(),
        };
        if let Err(err) = self.db.finish_assistant(assistant_id, &result) {
            self.report(err);
        }
        self.reload_topics();
        if self.current_topic == Some(topic_id) {
            self.reload_messages();
        }
    }

    /// 删除单条生图消息（生成中时阻止）。
    pub fn delete_image_message(&mut self, message_id: i64) {
        let Some(topic_id) = self.current_topic else {
            return;
        };
        if self.generating.contains(&topic_id) {
            return self.report("正在生成中，无法删除消息");
        }
        if !self.messages.iter().any(|m| m.id == message_id) {
            return self.report("目标消息不在当前记录中");
        }
        if let Err(err) = self.db.delete_image_message(message_id) {
            return self.report(err);
        }
        self.reload_messages();
    }

    pub(super) fn finish_generation(
        &mut self,
        topic_id: i64,
        assistant_id: i64,
        outcome: GenerationOutcome,
        assistant_text: Option<String>,
    ) {
        if self.pending_generations.get(&topic_id) != Some(&assistant_id) {
            if assistant_id < 0 {
                for img in outcome.images {
                    let _ = std::fs::remove_file(img.path);
                }
            }
            return;
        }
        self.pending_generations.remove(&topic_id);
        self.generating.remove(&topic_id);
        let status = if !outcome.images.is_empty()
            || (outcome.error.is_none() && assistant_text.is_some())
        {
            Status::Success
        } else {
            Status::Error
        };
        let result = AssistantResult {
            status,
            http_status: outcome.http_status,
            response_body: outcome.response_body,
            error: outcome.error,
            failures: outcome.failures,
            images: outcome
                .images
                .into_iter()
                .map(|i| ImageRecord {
                    local_path: i.path.display().to_string(),
                    format: i.format,
                    width: i.width,
                    height: i.height,
                    source_field: i.source_field,
                    origin: i.origin,
                })
                .collect(),
        };
        if let Some(retry) = self.image_retries.remove(&topic_id) {
            let commit = if status == Status::Success {
                self.db.commit_image_retry(
                    &retry.original,
                    &retry.target,
                    &result,
                    assistant_text.as_deref(),
                )
            } else {
                Err(result.error.unwrap_or_else(|| "没有收到有效结果".into()))
            };
            if let Err(err) = commit {
                // 仅回收本次请求通过 create_new 创建、未提交的输出，不触碰历史图或用户原件。
                for img in result.images {
                    let _ = std::fs::remove_file(img.local_path);
                }
                self.report(format!("重试失败，原历史已保留：{err}"));
            }
            self.reload_topics();
            if self.current_topic == Some(topic_id) {
                self.reload_messages();
            }
            return;
        }
        if let Err(err) =
            self.db
                .finish_assistant_ex(assistant_id, &result, assistant_text.as_deref())
        {
            self.report(err);
        }
        self.body_cache.remove(&assistant_id);
        self.auto_title(TitleFor::Topic(topic_id));
        self.reload_topics();
        if self.current_topic == Some(topic_id) {
            self.reload_messages();
        }
    }

    pub fn toggle_raw(&mut self, message_id: i64) {
        if !self.raw_open.remove(&message_id) {
            self.raw_open.insert(message_id);
        }
    }

    /// 测试与状态检查用：当前是否有生图请求进行中。
    pub fn is_generating(&self) -> bool {
        !self.generating.is_empty()
    }
}

#[cfg(test)]
#[test]
fn m5_retry_count_preview_preserves_old_edit_and_toolbar() {
    use crate::{
        core::NoopNotifier,
        db::{Db, ProviderKind},
    };
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = Db::open(&dir.path().join("edit.db")).unwrap();
    let pid = db
        .add_provider(
            "标识",
            "http://127.0.0.1:1",
            "local-placeholder",
            ProviderKind::OpenAI,
        )
        .unwrap();
    db.set_provider_models(pid, &["labels".into()]).unwrap();
    let tid = db.create_topic().unwrap().id;
    let input = dir.path().join("label.png");
    image::RgbaImage::new(3, 3).save(&input).unwrap();
    let req = SentRequest {
        provider_id: pid,
        model_id: "labels".into(),
        size: "1024x1024".into(),
        request_json: r#"{"n":3}"#.into(),
    };
    let uid = db
        .add_user_message_ex(
            tid,
            "橙色标签改为绿色",
            &req,
            ImageMode::Edit,
            &[ReferenceRecord {
                role: "reference".into(),
                local_path: input.display().to_string(),
                filename: "label.png".into(),
                mime_type: "image/png".into(),
            }],
        )
        .unwrap();
    db.add_user_message(tid, "去掉边框", &req).unwrap();
    let mut app = AppCore::new(db, None, std::sync::Arc::new(NoopNotifier));
    app.set_image_count(1);
    app.retry(uid);
    let preview = app.image_retry_prompt.as_ref().unwrap();
    assert_eq!(preview.args.count, 3);
    assert_eq!(app.image_count, 1);
    assert!(!app.is_generating());
}

#[cfg(test)]
#[test]
fn m5_carry_history_is_paired_recent_and_bounded() {
    use crate::{core::NoopNotifier, db::Db};
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = Db::open(&dir.path().join("labels.db")).unwrap();
    let tid = db.create_topic().unwrap().id;
    let req = SentRequest {
        provider_id: 1,
        model_id: "labels".into(),
        size: "1024x1024".into(),
        request_json: "{}".into(),
    };
    let mut cutoff = 0;
    for (prompt, status) in [
        ("首轮：蓝色物流箱".to_owned(), Status::Success),
        ("作废的紫色".into(), Status::Error),
        ("取消的灰色".into(), Status::Interrupted),
        ("橙色标签📦".repeat(1000), Status::Success),
        ("最新：添加定位孔".into(), Status::Success),
        ("目标：尚未发送".into(), Status::Success),
    ] {
        cutoff = db.add_user_message(tid, &prompt, &req).unwrap();
        let aid = db.add_pending_assistant(tid, cutoff).unwrap();
        db.finish_assistant_ex(
            aid,
            &AssistantResult {
                status,
                http_status: None,
                response_body: None,
                error: None,
                images: vec![],
                failures: vec![],
            },
            Some("仓储标识设计"),
        )
        .unwrap();
    }
    let mut app = AppCore::new(db, None, std::sync::Arc::new(NoopNotifier));
    let current = "去掉文字。".repeat(900);
    let edit = app.compose_edit_prompt(tid, Some(cutoff), &current);
    assert!(edit.ends_with(&current));
    let history = edit.strip_suffix(&current).unwrap();
    assert!(history.chars().count() <= 4000);
    assert!(history.contains("蓝色物流箱") && history.contains("定位孔"));
    assert!(
        !history.contains("紫色") && !history.contains("灰色") && !history.contains("尚未发送")
    );
    app.set_image_carry_context(false);
    assert_eq!(app.compose_edit_prompt(tid, None, &current), current);
    assert_eq!(
        app.build_chat_mode_history(tid, None, "添加定位孔", &[])
            .len(),
        1
    );
}
