use super::{AppCore, CoreJob, DEFAULT_SIZE, TitleFor, parse_size_str};
use crate::api::{self, GenerateRequest, GenerationOutcome};
use crate::db::{AssistantResult, ImageRecord, Role, SentRequest, Status};
use crate::storage;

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
        self.current_topic = id;
        self.body_cache.clear();
        if let Some(t) = id.and_then(|id| self.topics.iter().find(|t| t.id == id)) {
            self.chat_model = t.last_provider_id.zip(t.last_model_id.clone());
            self.chat_size = t.last_size.clone().unwrap_or_else(|| DEFAULT_SIZE.into());
        }
        self.sync_custom_size_from_chat_size();
        self.ensure_chat_model();
        self.reload_messages();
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
        self.custom_width = w.to_string();
        self.custom_height = h.to_string();
        self.chat_size = format!("{w}x{h}");
    }

    pub fn delete_topic(&mut self, id: i64) {
        if let Err(err) = self.db.delete_topic(id) {
            return self.report(err);
        }
        self.generating.remove(&id);
        self.reload_topics();
        let active = self.current_topic == Some(id);
        let next = if active {
            self.topics.first().map(|t| t.id)
        } else {
            self.current_topic
        };
        self.topic_drafts.on_delete(id, next);
        if active {
            self.select_topic(next);
        }
    }

    // ---------- 生图 ----------

    /// 发送不可用时返回原因；可用时返回 `None`。
    pub fn send_blocker(&self) -> Option<&'static str> {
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
        None
    }

    pub fn send(&mut self) {
        if self.send_blocker().is_some() {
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
        let req = GenerateRequest {
            model: model.clone(),
            prompt: prompt.clone(),
            size: size.clone(),
        };
        let sent = SentRequest {
            provider_id,
            model_id: model.clone(),
            size: size.clone(),
            request_json: api::generation_body(&req).to_string(),
        };
        let user_id = match self.db.add_user_message(topic_id, &prompt, &sent) {
            Ok(id) => id,
            Err(err) => return self.report(err),
        };
        if let Err(err) = self
            .db
            .set_topic_selection(topic_id, provider_id, &model, &size)
        {
            self.report(err);
        }
        self.topic_drafts.clear_active(draft);
        self.current_topic = Some(topic_id);
        self.topic_drafts.on_select(self.current_topic);
        self.start_generation(topic_id, user_id, provider_id, req);
    }

    /// 用某条用户消息的原始 prompt / 模型 / 尺寸重新生成。
    pub fn retry(&mut self, user_message_id: i64) {
        let Some(user) = self
            .messages
            .iter()
            .find(|m| m.id == user_message_id && m.role == Role::User)
        else {
            return;
        };
        if self.generating.contains(&user.topic_id) {
            return self.report("当前话题正在生成中，请稍后再试");
        }
        let (Some(provider_id), Some(model)) = (user.provider_id, user.model_id.clone()) else {
            return self.report("该消息缺少模型信息，无法重试");
        };
        if self.provider(provider_id).is_none() {
            return self.report("该消息使用的供应商已被删除，无法重试");
        }
        let req = GenerateRequest {
            model,
            prompt: user.content.clone(),
            size: user.size.clone().unwrap_or_else(|| DEFAULT_SIZE.into()),
        };
        let topic_id = user.topic_id;
        self.start_generation(topic_id, user_message_id, provider_id, req);
    }

    fn start_generation(
        &mut self,
        topic_id: i64,
        user_id: i64,
        provider_id: i64,
        req: GenerateRequest,
    ) {
        let Some(p) = self.provider(provider_id).cloned() else {
            return self.report("供应商不存在");
        };
        let assistant_id = match self.db.add_pending_assistant(topic_id, user_id) {
            Ok(id) => id,
            Err(err) => return self.report(err),
        };
        self.generating.insert(topic_id);
        if p.base_url.trim().is_empty() || p.api_key.trim().is_empty() {
            self.finish_generation(
                topic_id,
                assistant_id,
                GenerationOutcome {
                    error: Some(format!("供应商「{}」缺少 API Base URL 或 API Key", p.name)),
                    ..Default::default()
                },
            );
            return;
        }
        self.reload_topics();
        self.reload_messages();
        let dir = storage::expand_tilde(&self.settings.image_dir);
        self.spawn(move || CoreJob::Generation {
            topic_id,
            assistant_id,
            outcome: api::generate_images(&p.base_url, &p.api_key, &req, &dir),
        });
    }

    pub(super) fn finish_generation(
        &mut self,
        topic_id: i64,
        assistant_id: i64,
        outcome: GenerationOutcome,
    ) {
        if !self.generating.remove(&topic_id) {
            return;
        }
        let result = AssistantResult {
            status: if outcome.images.is_empty() {
                Status::Error
            } else {
                Status::Success
            },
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
        if let Err(err) = self.db.finish_assistant(assistant_id, &result) {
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
