use super::{AppCore, CoreJob, RenameTarget, TitleFor};
use crate::api;
use crate::db::{Provider, Role};
use crate::title::{self, TitleSource};

impl AppCore {
    pub fn rename(&mut self, target: impl Into<RenameTarget>, name: &str) {
        let target = match target.into() {
            RenameTarget::TopicGroup(id) => return self.rename_topic_group(id, name),
            RenameTarget::ConversationGroup(id) => return self.rename_conversation_group(id, name),
            RenameTarget::Title(target) => target,
        };
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if let Err(err) = self.set_title(target, name, TitleSource::Manual, None) {
            return self.report(err);
        }
        self.reload_topics();
        self.reload_conversations();
    }

    // ---------- 标题 ----------

    fn first_prompt(&self, target: TitleFor) -> Option<String> {
        match target {
            TitleFor::Topic(id) => self
                .db
                .list_messages(id)
                .ok()?
                .into_iter()
                .find(|m| m.role == Role::User)
                .map(|m| m.content),
            TitleFor::Conversation(id) => self
                .db
                .list_chat_messages(id)
                .ok()?
                .into_iter()
                .find(|m| m.role == Role::User)
                .map(|m| {
                    if m.content.trim().is_empty()
                        && let Some(first) = m.attachments.first()
                    {
                        first.filename.clone()
                    } else {
                        m.content
                    }
                }),
        }
    }

    /// 当前标题与来源；对象已删除时为 `None`。
    fn current_title(&self, target: TitleFor) -> Option<(String, TitleSource)> {
        match target {
            TitleFor::Topic(id) => self
                .db
                .get_topic(id)
                .ok()?
                .map(|t| (t.title, t.title_source)),
            TitleFor::Conversation(id) => self
                .db
                .get_conversation(id)
                .ok()?
                .map(|c| (c.title, c.title_source)),
        }
    }

    fn set_title(
        &self,
        target: TitleFor,
        title: &str,
        source: TitleSource,
        error: Option<&str>,
    ) -> Result<(), String> {
        match target {
            TitleFor::Topic(id) => self.db.set_topic_title(id, title, source, error),
            TitleFor::Conversation(id) => self.db.set_conversation_title(id, title, source, error),
        }
    }

    /// 首次收到返回：先写兜底标题（同时标记已触发，避免重复），再按配置调用标题接口。
    pub(super) fn auto_title(&mut self, target: TitleFor) {
        let Some((_, source)) = self.current_title(target) else {
            return;
        };
        if !title::should_auto_generate(source) {
            return;
        }
        let prompt = self.first_prompt(target).unwrap_or_default();
        let fallback = title::fallback_title(&prompt);
        match self.title_target() {
            Ok((p, model)) => {
                if let Err(err) = self.set_title(target, &fallback, TitleSource::Fallback, None) {
                    return self.report(err);
                }
                self.spawn_title(target, false, p, model, &prompt);
            }
            Err(reason) => {
                if let Err(err) =
                    self.set_title(target, &fallback, TitleSource::Fallback, Some(&reason))
                {
                    self.report(err);
                }
            }
        }
    }

    fn title_target(&self) -> Result<(Provider, String), String> {
        let enabled = self
            .settings
            .title_provider_id
            .and_then(|id| self.provider(id))
            .map(|p| p.enabled);
        let target = title::resolve_target(
            self.settings.title_provider_id,
            &self.settings.title_model_id,
            enabled,
        )?;
        let p = self
            .provider(target.provider_id)
            .cloned()
            .ok_or("标题供应商不存在")?;
        Ok((p, target.model))
    }

    fn spawn_title(&self, target: TitleFor, force: bool, p: Provider, model: String, prompt: &str) {
        let input = title::build_input(&self.settings.title_prompt, prompt);
        self.spawn(move || CoreJob::Title {
            target,
            force,
            result: api::generate_title(p.kind, &p.base_url, &p.api_key, &model, &input),
        });
    }

    /// 手动“重新生成标题”。
    pub fn regenerate_title(&mut self, target: TitleFor) {
        let Some(prompt) = self.first_prompt(target) else {
            return self.report("还没有消息，无法生成标题");
        };
        match self.title_target() {
            Ok((p, model)) => self.spawn_title(target, true, p, model, &prompt),
            Err(reason) => self.report(format!("无法生成标题：{reason}")),
        }
    }

    pub(super) fn finish_title(
        &mut self,
        target: TitleFor,
        force: bool,
        result: Result<String, String>,
    ) {
        let Some((current, source)) = self.current_title(target) else {
            return;
        };
        if !title::should_apply(source, force) {
            return;
        }
        let outcome = match result
            .and_then(|raw| title::clean_title(&raw).ok_or_else(|| "标题接口返回为空".into()))
        {
            Ok(t) => self.set_title(target, &t, TitleSource::Generated, None),
            Err(reason) => self.set_title(target, &current, source, Some(&reason)),
        };
        if let Err(err) = outcome {
            self.report(err);
        }
        self.reload_topics();
        self.reload_conversations();
    }
}
