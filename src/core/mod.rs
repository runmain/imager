//! 无窗口也可使用的应用状态。后台只投递结果，状态和数据库都由调用 poll_jobs 的线程更新。

mod chat;
pub mod drafts;
pub mod export;
mod generation;
mod groups;
#[cfg(test)]
mod tests;
mod titles;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::api::{self, ChatOutcome, GenerationOutcome};
use crate::db::{
    Assistant, ChatMessage, CmdQBehavior, Conversation, ConversationGroup, Db, ImageMode, Message,
    Provider, ProviderKind, SearchHit, SearchKind, Settings, ThemePreference, Topic, TopicGroup,
};
use crate::{storage, title};
pub use drafts::{AttachmentDraftStore, DraftStore, ReferenceDraftStore};
pub use groups::{GroupList, GroupRow};

pub trait Notifier: Send + Sync + 'static {
    fn notify(&self);
}

#[derive(Default)]
pub struct NoopNotifier;

impl Notifier for NoopNotifier {
    fn notify(&self) {}
}

pub const SIZES: &[&str] = &["1024x1024", "2048x2048", "4096x4096"];
pub const DEFAULT_SIZE: &str = "1024x1024";
/// 解析形如 "1024x1024" 或 "128x128" 的尺寸字符串。
pub fn parse_size_str(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.split_once('x')?;
    let w: u32 = w.trim().parse().ok()?;
    let h: u32 = h.trim().parse().ok()?;
    if w > 0 && h > 0 { Some((w, h)) } else { None }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// 生图。
    Chat,
    /// 助手聊天。
    Talk,
    Settings,
}

/// 聊天页左栏页签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TalkTab {
    Assistants,
    Conversations,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Preferences,
    Title,
    Providers,
    Assistants,
}

/// 模型列表拉取状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetch {
    /// 只有当前供应商、当前用途仍在等待的请求可以写回。
    Loading(u64),
    Done(Vec<String>),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelsPurpose {
    Provider,
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    DeleteProvider(i64),
    DeleteTopic(i64),
    DeleteConversation(i64),
    DeleteAssistant(i64),
    DeleteTopicGroup(i64),
    DeleteConversationGroup(i64),
}

/// 重命名 / 标题的作用对象：生图话题或聊天对话。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleFor {
    Topic(i64),
    Conversation(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameTarget {
    Title(TitleFor),
    TopicGroup(i64),
    ConversationGroup(i64),
}

impl From<TitleFor> for RenameTarget {
    fn from(target: TitleFor) -> Self {
        Self::Title(target)
    }
}

pub enum CoreJob {
    Models {
        provider_id: i64,
        purpose: ModelsPurpose,
        request_id: u64,
        result: Result<Vec<String>, String>,
    },
    Generation {
        topic_id: i64,
        assistant_id: i64,
        outcome: GenerationOutcome,
        assistant_text: Option<String>,
    },
    Title {
        target: TitleFor,
        force: bool,
        result: Result<String, String>,
    },
    /// 聊天流式增量（`message_id` 为生成中的助手消息）。
    ChatDelta {
        message_id: i64,
        delta: String,
    },
    ChatThinkingDelta {
        message_id: i64,
        delta: String,
    },
    ChatDone {
        conversation_id: i64,
        message_id: i64,
        outcome: ChatOutcome,
    },
    FontList(Vec<String>),
}

/// “添加供应商”窗口中的草稿。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewProvider {
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub kind: ProviderKind,
}

pub struct AppCore {
    pub confirm: Option<Confirm>,
    pub db: Db,
    pub page: Page,
    pub settings_tab: SettingsTab,
    pub banner: Option<String>,

    pub providers: Vec<Provider>,
    pub models: HashMap<i64, Vec<String>>,
    pub settings: Settings,

    pub topics: Vec<Topic>,
    pub current_topic: Option<i64>,
    pub messages: Vec<Message>,
    pub topic_groups: Vec<TopicGroup>,
    pub topic_drafts: DraftStore,
    pub topic_references_draft: ReferenceDraftStore,
    pub image_mode: ImageMode,
    pub image_count: u8,
    /// 生图模式下，若当前话题已有历史生成图，续聊时默认自动携带上一张图走编辑接口。
    pub image_carry_context: bool,
    pub chat_model: Option<(i64, String)>,
    pub chat_size: String,
    pub custom_width: String,
    pub custom_height: String,
    pub generating: HashSet<i64>,
    /// 话题到生成中助手消息 ID 的映射，供停止生成与迟到结果隔离。
    pending_generations: HashMap<i64, i64>,
    image_retries: HashMap<i64, generation::ImageRetry>,
    pub(crate) image_retry_prompt: Option<generation::ImageRetry>,
    pub(crate) image_send_prompt: Option<generation::PendingImageSend>,

    pub assistants: Vec<Assistant>,
    pub talk_tab: TalkTab,
    pub talk_assistant: Option<i64>,
    pub conversations: Vec<Conversation>,
    pub current_conversation: Option<i64>,
    pub chat_messages: Vec<ChatMessage>,
    pub conversation_groups: Vec<ConversationGroup>,
    pub conversation_drafts: DraftStore,
    pub chat_attachments_draft: AttachmentDraftStore,
    pub talk_model: Option<(i64, String)>,
    /// 生成中的对话。
    pub chatting: HashSet<i64>,
    /// 生成中助手消息已收到的文本。
    pub streaming: HashMap<i64, String>,
    /// 生成中助手消息已收到的推理/思考过程文本。
    pub streaming_thinking: HashMap<i64, String>,
    /// 对话对应的取消标志。
    chat_cancels: HashMap<i64, Arc<AtomicBool>>,
    /// 对话到生成中回复的映射。删除非当前对话时也能马上停止接收该回复的增量。
    pending_replies: HashMap<i64, i64>,
    chat_retries: HashMap<i64, chat::ChatRetry>,
    pub(crate) retry_prompt: Option<chat::ChatRetry>,
    next_preview_id: i64,
    /// 设置 → 助手 中选中的助手。
    pub settings_assistant: Option<i64>,

    pub selected_provider: Option<i64>,
    pub show_key: bool,
    model_request_seq: u64,
    pub provider_fetch: HashMap<i64, Fetch>,
    pub fetch_selection: HashMap<i64, HashSet<String>>,
    /// 拉取列表的筛选文字（按供应商）；关闭“选择模型”弹窗时清空。
    pub model_filter: HashMap<i64, String>,
    /// 正在显示“选择模型”弹窗的供应商。
    pub models_dialog: Option<i64>,
    pub title_fetch: HashMap<i64, Fetch>,

    pub new_provider: Option<NewProvider>,
    pub body_cache: HashMap<i64, String>,
    /// 展开了“原始结果”的助手消息。
    pub raw_open: HashSet<i64>,
    /// 可显示中文的系统字体族；`None` 表示尚未枚举或正在枚举。
    pub font_families: Option<Vec<String>>,
    font_list_requested: bool,
    tx: Sender<CoreJob>,
    rx: Receiver<CoreJob>,
    notifier: Arc<dyn Notifier>,
}

/// 聊天可用的模型：排除 ID 含 image / video（不区分大小写）的生图、视频模型。
pub fn is_chat_model(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    !m.contains("image") && !m.contains("video")
}

/// 默认数据库位置：`~/.config/imageclient/imageclient.db`。
pub fn default_db_path() -> PathBuf {
    storage::expand_tilde("~/.config/imageclient/imageclient.db")
}

impl AppCore {
    pub fn new(db: Db, backup: Option<PathBuf>, notifier: Arc<dyn Notifier>) -> Self {
        let (tx, rx) = channel();
        let mut app = Self {
            confirm: None,
            db,
            page: Page::Chat,
            settings_tab: SettingsTab::Providers,
            banner: backup.map(|p| format!("数据库无法读取，已备份为 {} 并新建空库", p.display())),
            providers: Vec::new(),
            models: HashMap::new(),
            settings: Settings {
                image_dir: crate::db::DEFAULT_IMAGE_DIR.into(),
                title_provider_id: None,
                title_model_id: String::new(),
                title_prompt: title::DEFAULT_TITLE_PROMPT.into(),
                ui_font: None,
                ui_font_size: crate::db::DEFAULT_UI_FONT_SIZE,
                ui_theme: ThemePreference::Light,
                cmd_q_behavior: CmdQBehavior::HideToTray,
            },
            topics: Vec::new(),
            current_topic: None,
            messages: Vec::new(),
            topic_groups: Vec::new(),
            topic_drafts: DraftStore::default(),
            topic_references_draft: ReferenceDraftStore::default(),
            image_mode: ImageMode::default(),
            image_count: 1,
            image_carry_context: true,
            chat_model: None,
            chat_size: DEFAULT_SIZE.into(),
            custom_width: "1024".into(),
            custom_height: "1024".into(),
            generating: HashSet::new(),
            pending_generations: HashMap::new(),
            image_retries: HashMap::new(),
            image_retry_prompt: None,
            image_send_prompt: None,
            assistants: Vec::new(),
            talk_tab: TalkTab::Assistants,
            talk_assistant: None,
            conversations: Vec::new(),
            current_conversation: None,
            chat_messages: Vec::new(),
            conversation_groups: Vec::new(),
            conversation_drafts: DraftStore::default(),
            chat_attachments_draft: AttachmentDraftStore::default(),
            talk_model: None,
            chatting: HashSet::new(),
            streaming: HashMap::new(),
            streaming_thinking: HashMap::new(),
            chat_cancels: HashMap::new(),
            pending_replies: HashMap::new(),
            chat_retries: HashMap::new(),
            retry_prompt: None,
            next_preview_id: -1,
            settings_assistant: None,
            selected_provider: None,
            show_key: false,
            model_request_seq: 0,
            provider_fetch: HashMap::new(),
            fetch_selection: HashMap::new(),
            model_filter: HashMap::new(),
            models_dialog: None,
            title_fetch: HashMap::new(),
            new_provider: None,
            body_cache: HashMap::new(),
            raw_open: HashSet::new(),
            font_families: None,
            font_list_requested: false,
            tx,
            rx,
            notifier,
        };
        if let Err(err) = app.db.mark_pending_interrupted() {
            app.report(err);
        }
        app.reload_providers();
        match app.db.load_settings() {
            Ok(s) => app.settings = s,
            Err(err) => app.report(err),
        }
        app.reload_topic_groups();
        app.reload_topics();
        let first = app.topics.first().map(|t| t.id);
        app.select_topic(first);
        app.selected_provider = app.providers.first().map(|p| p.id);
        app.reload_assistants();
        let first = app.assistants.first().map(|a| a.id);
        app.select_assistant(first);
        app.talk_tab = TalkTab::Assistants;
        app
    }

    pub fn report(&mut self, err: impl Into<String>) {
        self.banner = Some(err.into());
    }

    fn spawn(&self, work: impl FnOnce() -> CoreJob + Send + 'static) {
        let tx = self.tx.clone();
        let notifier = self.notifier.clone();
        std::thread::spawn(move || {
            if tx.send(work()).is_ok() {
                notifier.notify();
            }
        });
    }

    // ---------- 数据刷新 ----------

    pub fn reload_providers(&mut self) {
        match self.db.list_providers() {
            Ok(list) => self.providers = list,
            Err(err) => return self.report(err),
        }
        self.models.clear();
        for p in &self.providers {
            match self.db.provider_models(p.id) {
                Ok(m) => {
                    self.models.insert(p.id, m);
                }
                Err(err) => self.banner = Some(err),
            }
        }
    }

    pub fn provider(&self, id: i64) -> Option<&Provider> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// 生图可选模型：当 image_mode == Chat 时返回全部启用供应商的模型；当 Generate | Edit 时返回 OpenAI 兼容供应商的模型。
    pub fn available_models(&self) -> Vec<(i64, String, String)> {
        self.models_for_image_mode(self.image_mode)
    }

    fn models_for_image_mode(&self, mode: ImageMode) -> Vec<(i64, String, String)> {
        if mode == ImageMode::Chat {
            self.enabled_models(|_| true)
        } else {
            self.enabled_models(|p| p.kind.is_openai_compatible())
        }
    }

    /// 聊天可选模型：全部已启用供应商的保留模型，排除生图 / 视频模型。
    pub fn talk_models(&self) -> Vec<(i64, String, String)> {
        let mut models = self.enabled_models(|_| true);
        models.retain(|(_, _, m)| is_chat_model(m));
        models
    }

    fn enabled_models(&self, keep: impl Fn(&Provider) -> bool) -> Vec<(i64, String, String)> {
        self.providers
            .iter()
            .filter(|p| p.enabled && keep(p))
            .flat_map(|p| {
                self.models
                    .get(&p.id)
                    .into_iter()
                    .flatten()
                    .map(move |m| (p.id, p.name.clone(), m.clone()))
            })
            .collect()
    }

    /// 模式、供应商或模型变化后，只在原有选择不可用时回退。
    fn image_model_for(&self, mode: ImageMode) -> Option<(i64, String)> {
        let available = self.models_for_image_mode(mode);
        self.chat_model
            .clone()
            .filter(|(p, m)| available.iter().any(|(id, _, name)| p == id && m == name))
            .or_else(|| available.into_iter().next().map(|(p, _, m)| (p, m)))
    }

    pub fn ensure_chat_model(&mut self) {
        self.chat_model = self.image_model_for(self.image_mode);
        self.ensure_talk_model();
    }

    /// 聊天模型失效时回退到第一个可用模型。
    pub fn ensure_talk_model(&mut self) {
        let available = self.talk_models();
        let valid = self
            .talk_model
            .as_ref()
            .is_some_and(|(pid, m)| available.iter().any(|(p, _, am)| p == pid && am == m));
        if !valid {
            self.talk_model = available.first().map(|(p, _, m)| (*p, m.clone()));
        }
    }

    // ---------- 供应商 / 设置 ----------

    /// 打开“添加供应商”窗口。
    pub fn begin_add_provider(&mut self) {
        self.new_provider = Some(NewProvider::default());
    }

    /// 提交添加窗口；名称为空等错误返回原因，由窗口展示。
    pub fn add_provider(&mut self, draft: &NewProvider) -> Result<(), String> {
        let id = self
            .db
            .add_provider(&draft.name, &draft.base_url, &draft.api_key, draft.kind)?;
        self.reload_providers();
        self.selected_provider = Some(id);
        self.show_key = false;
        Ok(())
    }

    /// 名称为空的中间编辑状态不落库，失焦后由界面恢复原名称。
    pub fn save_provider(&mut self, id: i64) {
        let Some(p) = self.provider(id).cloned() else {
            return;
        };
        if p.name.trim().is_empty() {
            return;
        }
        if let Err(err) = self.db.update_provider(&p) {
            self.report(err);
        }
        self.ensure_chat_model();
    }

    pub fn delete_provider(&mut self, id: i64) {
        if let Err(err) = self.db.delete_provider(id) {
            return self.report(err);
        }
        self.provider_fetch.remove(&id);
        self.model_filter.remove(&id);
        if self.models_dialog == Some(id) {
            self.close_models_dialog();
        }
        self.title_fetch.remove(&id);
        self.reload_providers();
        if let Ok(s) = self.db.load_settings() {
            self.settings = s;
        }
        self.selected_provider = self.providers.first().map(|p| p.id);
        self.ensure_chat_model();
    }

    /// 打开“选择模型”弹窗并开始拉取该供应商的模型列表。
    pub fn open_models_dialog(&mut self, provider_id: i64) {
        self.close_models_dialog();
        self.models_dialog = Some(provider_id);
        self.fetch_models(provider_id, ModelsPurpose::Provider);
    }

    /// 关闭“选择模型”弹窗：丢弃拉取结果、未保存的勾选与筛选文字。
    pub fn close_models_dialog(&mut self) {
        if let Some(id) = self.models_dialog.take() {
            self.provider_fetch.remove(&id);
            self.fetch_selection.remove(&id);
            self.model_filter.remove(&id);
        }
    }

    pub fn fetch_models(&mut self, provider_id: i64, purpose: ModelsPurpose) {
        let Some(p) = self.provider(provider_id).cloned() else {
            return;
        };
        let state = match purpose {
            ModelsPurpose::Provider => &mut self.provider_fetch,
            ModelsPurpose::Title => &mut self.title_fetch,
        };
        if p.base_url.trim().is_empty() || p.api_key.trim().is_empty() {
            state.insert(
                provider_id,
                Fetch::Failed("请先填写 API Base URL 和 API Key".into()),
            );
            return;
        }
        self.model_request_seq += 1;
        let request_id = self.model_request_seq;
        state.insert(provider_id, Fetch::Loading(request_id));
        self.spawn(move || CoreJob::Models {
            provider_id,
            purpose,
            request_id,
            result: api::list_models(p.kind, &p.base_url, &p.api_key),
        });
    }

    pub fn set_models(&mut self, provider_id: i64, models: Vec<String>) {
        if let Err(err) = self.db.set_provider_models(provider_id, &models) {
            return self.report(err);
        }
        self.models.insert(provider_id, models);
        self.ensure_chat_model();
    }

    pub fn save_settings(&mut self) {
        if let Err(err) = self.db.save_settings(&self.settings) {
            self.report(err);
        }
    }

    // ---------- 界面字体 / 字号 ----------

    /// 后台枚举一次可显示中文的系统字体（打开偏好设置时触发）。
    pub fn request_font_list(&mut self) {
        if !self.font_list_requested {
            self.font_list_requested = true;
            self.spawn(|| CoreJob::FontList(crate::fonts::chinese_families()));
        }
    }

    pub fn set_ui_font(&mut self, font: Option<String>) {
        if self.settings.ui_font == font {
            return;
        }
        self.settings.ui_font = font;
        self.save_settings();
    }

    pub fn set_font_size(&mut self, size: u8) {
        let size = crate::db::clamp_font_size(size);
        if self.settings.ui_font_size == size {
            return;
        }
        self.settings.ui_font_size = size;
        self.save_settings();
    }

    pub fn set_theme(&mut self, theme: ThemePreference) {
        if self.settings.ui_theme == theme {
            return;
        }
        self.settings.ui_theme = theme;
        self.save_settings();
    }

    pub fn set_cmd_q_behavior(&mut self, behavior: CmdQBehavior) {
        if self.settings.cmd_q_behavior == behavior {
            return;
        }
        self.settings.cmd_q_behavior = behavior;
        self.save_settings();
    }

    pub fn search(&self, query: &str) -> Vec<SearchHit> {
        self.db.search(query, 50).unwrap_or_default()
    }

    pub fn jump_to_search_hit(&mut self, hit: &SearchHit) {
        match hit.kind {
            SearchKind::Topic => {
                self.page = Page::Chat;
                self.reload_topics();
                self.select_topic(Some(hit.id));
            }
            SearchKind::Conversation => {
                self.page = Page::Talk;
                if let Some(aid) = hit.assistant_id {
                    self.select_assistant(Some(aid));
                }
                self.talk_tab = TalkTab::Conversations;
                self.select_conversation(Some(hit.id));
            }
        }
    }

    pub fn export_current_conversation(&self, path: &Path) -> Result<(), String> {
        let Some(conv_id) = self.current_conversation else {
            return Err("当前未选择对话，无法导出".into());
        };
        let Some(conv) = self.conversations.iter().find(|c| c.id == conv_id) else {
            return Err("找不到当前对话".into());
        };
        let Some(assistant) = self.assistants.iter().find(|a| a.id == conv.assistant_id) else {
            return Err("找不到对话所属助手".into());
        };
        let messages = self.db.list_chat_messages(conv_id)?;
        export::export_conversation_to_path(path, conv, assistant, &messages)
    }

    pub fn poll_jobs(&mut self) {
        while let Ok(job) = self.rx.try_recv() {
            match job {
                CoreJob::Models {
                    provider_id,
                    purpose,
                    request_id,
                    result,
                } => {
                    let state = match purpose {
                        ModelsPurpose::Provider if self.models_dialog != Some(provider_id) => {
                            continue;
                        }
                        ModelsPurpose::Provider => &mut self.provider_fetch,
                        ModelsPurpose::Title => &mut self.title_fetch,
                    };
                    let Some(fetch) = state.get_mut(&provider_id) else {
                        continue;
                    };
                    if *fetch != Fetch::Loading(request_id) {
                        continue;
                    }
                    *fetch = match result {
                        Ok(list) => {
                            if purpose == ModelsPurpose::Provider {
                                // 同一弹窗内重拉时，保留用户正在编辑的勾选和筛选词。
                                self.fetch_selection.entry(provider_id).or_insert_with(|| {
                                    self.models
                                        .get(&provider_id)
                                        .into_iter()
                                        .flatten()
                                        .cloned()
                                        .collect()
                                });
                            }
                            Fetch::Done(list)
                        }
                        Err(err) => Fetch::Failed(err),
                    };
                }
                CoreJob::Generation {
                    topic_id,
                    assistant_id,
                    outcome,
                    assistant_text,
                } => {
                    self.finish_generation(topic_id, assistant_id, outcome, assistant_text);
                }
                CoreJob::Title {
                    target,
                    force,
                    result,
                } => self.finish_title(target, force, result),
                CoreJob::ChatDelta { message_id, delta } => {
                    if let Some(text) = self.streaming.get_mut(&message_id) {
                        text.push_str(&delta);
                    }
                }
                CoreJob::ChatThinkingDelta { message_id, delta } => {
                    if self.streaming.contains_key(&message_id) {
                        self.streaming_thinking
                            .entry(message_id)
                            .or_default()
                            .push_str(&delta);
                    }
                }
                CoreJob::ChatDone {
                    conversation_id,
                    message_id,
                    outcome,
                } => {
                    self.finish_chat(conversation_id, message_id, outcome);
                }
                CoreJob::FontList(list) => self.font_families = Some(list),
            }
        }
    }
}
