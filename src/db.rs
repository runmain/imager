//! SQLite 持久化：供应商、模型、偏好、生图话题 / 消息 / 图片记录、聊天助手 / 对话 / 消息。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, OptionalExtension};

use crate::storage::AttachmentKind;
use crate::title::TitleSource;

pub const PREF_IMAGE_DIR: &str = "image_dir";
pub const PREF_TITLE_PROVIDER: &str = "title_provider_id";
pub const PREF_TITLE_MODEL: &str = "title_model_id";
pub const PREF_TITLE_PROMPT: &str = "title_prompt";
pub const PREF_UI_FONT: &str = "ui_font";
pub const PREF_UI_FONT_SIZE: &str = "ui_font_size";
pub const PREF_UI_THEME: &str = "ui_theme";
pub const PREF_CMD_Q_BEHAVIOR: &str = "cmd_q_behavior";
pub const DEFAULT_IMAGE_DIR: &str = "~/.images/";
pub const DEFAULT_UI_FONT_SIZE: u8 = 13;
pub const UI_FONT_SIZE_MIN: u8 = 12;
pub const UI_FONT_SIZE_MAX: u8 = 18;

/// 供应商协议类型：决定模型列表、对话与标题请求的格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProviderKind {
    /// OpenAI 兼容：Bearer 鉴权，对话走 `/responses`。
    #[default]
    OpenAI,
    /// OpenAI Chat：Bearer 鉴权，对话走 `/chat/completions`。
    OpenAIChat,
    /// Anthropic：`x-api-key` 鉴权，对话走 `/messages`。
    Anthropic,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 3] = [
        ProviderKind::OpenAI,
        ProviderKind::OpenAIChat,
        ProviderKind::Anthropic,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::OpenAI => "openai",
            ProviderKind::OpenAIChat => "openai_chat",
            ProviderKind::Anthropic => "anthropic",
        }
    }

    pub fn parse(s: &str) -> ProviderKind {
        match s {
            "anthropic" => ProviderKind::Anthropic,
            "openai_chat" => ProviderKind::OpenAIChat,
            _ => ProviderKind::OpenAI,
        }
    }

    /// 供应商是否为 OpenAI 兼容（支持 Bearer 鉴权及生图/编辑）。
    pub fn is_openai_compatible(self) -> bool {
        matches!(self, Self::OpenAI | Self::OpenAIChat)
    }

    /// 界面显示名。
    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::OpenAI => "OpenAI",
            ProviderKind::OpenAIChat => "OpenAI Chat",
            ProviderKind::Anthropic => "Claude",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub id: i64,
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub enabled: bool,
    pub kind: ProviderKind,
}

/// 聊天助手：名称 + 系统提示词 + 模型参数；`is_default` 的助手不可删除。
#[derive(Debug, Clone, PartialEq)]
pub struct Assistant {
    pub id: i64,
    pub name: String,
    pub system_prompt: String,
    pub is_default: bool,
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub history_limit: Option<u32>,
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicGroup {
    pub id: i64,
    pub name: String,
    pub is_default: bool,
    pub sort: i64,
    pub collapsed: bool,
    pub parent_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationGroup {
    pub id: i64,
    pub assistant_id: i64,
    pub name: String,
    pub is_default: bool,
    pub sort: i64,
    pub collapsed: bool,
    pub parent_id: Option<i64>,
}

/// 聊天对话，归属某个助手。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub id: i64,
    pub group_id: i64,
    pub assistant_id: i64,
    pub title: String,
    pub title_source: TitleSource,
    pub title_error: Option<String>,
    pub last_provider_id: Option<i64>,
    pub last_model_id: Option<String>,
    pub updated_at: String,
}

/// 聊天消息；助手消息的 `content` 为回复正文（Markdown）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub id: i64,
    pub conversation_id: i64,
    pub provider_id: Option<i64>,
    pub reply_to: Option<i64>,
    pub role: Role,
    pub content: String,
    pub model_id: Option<String>,
    pub request_json: Option<String>,
    pub status: Status,
    pub http_status: Option<u16>,
    pub error: Option<String>,
    pub thinking: String,
    pub response_body: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub created_at: String,
    pub attachments: Vec<ChatAttachment>,
}

// v5 无父列。显式的空关联也要随 Fork 保存，不能因新 ID 连续而把孤立回复配给别的问题。
const CHAT_REPLY_V1: &str = "imager:reply:v1:";

fn chat_reply_body(parent: Option<i64>, body: Option<&str>) -> String {
    format!(
        "{CHAT_REPLY_V1}{}",
        serde_json::json!({"reply_to":parent, "body":body})
    )
}

#[derive(serde::Deserialize)]
struct StoredReply {
    reply_to: Option<i64>,
    body: Option<String>,
}

fn stored_reply(raw: Option<&str>) -> Option<StoredReply> {
    serde_json::from_str(raw?.strip_prefix(CHAT_REPLY_V1)?).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatAttachment {
    pub id: i64,
    pub message_id: i64,
    pub kind: AttachmentKind,
    pub filename: String,
    pub mime_type: String,
    pub local_path: String,
    pub size_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAttachment {
    pub kind: AttachmentKind,
    pub filename: String,
    pub mime_type: String,
    pub local_path: String,
    pub size_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl From<&ChatAttachment> for NewAttachment {
    fn from(a: &ChatAttachment) -> Self {
        Self {
            kind: a.kind,
            filename: a.filename.clone(),
            mime_type: a.mime_type.clone(),
            local_path: a.local_path.clone(),
            size_bytes: a.size_bytes,
            width: a.width,
            height: a.height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemePreference {
    #[default]
    Light,
    Dark,
    System,
}

impl ThemePreference {
    pub const ALL: [ThemePreference; 3] = [
        ThemePreference::Light,
        ThemePreference::Dark,
        ThemePreference::System,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
            ThemePreference::System => "system",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "dark" => ThemePreference::Dark,
            "system" => ThemePreference::System,
            _ => ThemePreference::Light,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemePreference::Light => "浅色",
            ThemePreference::Dark => "深色",
            ThemePreference::System => "跟随系统",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Topic,
    Conversation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub kind: SearchKind,
    pub id: i64,
    pub assistant_id: Option<i64>,
    pub title: String,
    pub snippet: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CmdQBehavior {
    #[default]
    HideToTray,
    Quit,
}

impl CmdQBehavior {
    pub const ALL: [CmdQBehavior; 2] = [CmdQBehavior::HideToTray, CmdQBehavior::Quit];

    pub fn as_str(self) -> &'static str {
        match self {
            CmdQBehavior::HideToTray => "hide_to_tray",
            CmdQBehavior::Quit => "quit",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "quit" => CmdQBehavior::Quit,
            _ => CmdQBehavior::HideToTray,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CmdQBehavior::HideToTray => "最小化到菜单栏",
            CmdQBehavior::Quit => "退出程序",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub image_dir: String,
    pub title_provider_id: Option<i64>,
    pub title_model_id: String,
    pub title_prompt: String,
    /// 界面字体族名；`None` 为“自动”（系统字体）。
    pub ui_font: Option<String>,
    /// 界面正文字号，12–18。
    pub ui_font_size: u8,
    /// 界面主题偏好。
    pub ui_theme: ThemePreference,
    /// Cmd+Q 行为（默认最小化到菜单栏）。
    pub cmd_q_behavior: CmdQBehavior,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageMode {
    #[default]
    Generate,
    Edit,
    Chat,
}

impl ImageMode {
    pub const ALL: [ImageMode; 3] = [ImageMode::Generate, ImageMode::Edit, ImageMode::Chat];

    pub fn as_str(self) -> &'static str {
        match self {
            ImageMode::Generate => "generate",
            ImageMode::Edit => "edit",
            ImageMode::Chat => "chat",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "edit" => ImageMode::Edit,
            "chat" => ImageMode::Chat,
            _ => ImageMode::Generate,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ImageMode::Generate => "生图",
            ImageMode::Edit => "编辑",
            ImageMode::Chat => "对话",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceRecord {
    pub role: String,
    pub local_path: String,
    pub filename: String,
    pub mime_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    pub id: i64,
    pub group_id: i64,
    pub title: String,
    pub title_source: TitleSource,
    pub title_error: Option<String>,
    pub last_provider_id: Option<i64>,
    pub last_model_id: Option<String>,
    pub last_size: Option<String>,
    pub last_mode: ImageMode,
    pub last_count: u8,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending,
    Success,
    Error,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRecord {
    pub local_path: String,
    pub format: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub source_field: String,
    pub origin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: i64,
    pub topic_id: i64,
    pub parent_id: Option<i64>,
    pub role: Role,
    pub content: String,
    pub provider_id: Option<i64>,
    pub model_id: Option<String>,
    pub size: Option<String>,
    pub request_json: Option<String>,
    pub status: Status,
    pub http_status: Option<u16>,
    pub response_body: Option<String>,
    pub error: Option<String>,
    pub failures: Vec<String>,
    pub images: Vec<ImageRecord>,
    pub mode: ImageMode,
    pub assistant_text: Option<String>,
    pub references: Vec<ReferenceRecord>,
    pub created_at: String,
}

/// 用户消息中记录的发送内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentRequest {
    pub provider_id: i64,
    pub model_id: String,
    pub size: String,
    pub request_json: String,
}

/// 助手消息的最终结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantResult {
    pub status: Status,
    pub http_status: Option<u16>,
    pub response_body: Option<String>,
    pub error: Option<String>,
    pub failures: Vec<String>,
    pub images: Vec<ImageRecord>,
}

/// 供应商名称必填，去掉首尾空白。
fn required_name(name: &str) -> DbResult<&str> {
    let name = name.trim();
    if name.is_empty() {
        Err("请填写供应商名称".into())
    } else {
        Ok(name)
    }
}

fn required_group_name(name: &str) -> DbResult<&str> {
    let name = name.trim();
    if name.is_empty() {
        Err("请填写分组名称".into())
    } else {
        Ok(name)
    }
}

fn require_updated(count: usize, missing: &str) -> DbResult<()> {
    if count == 0 {
        Err(missing.into())
    } else {
        Ok(())
    }
}

pub struct Db {
    conn: Connection,
    path: PathBuf,
}

pub type DbResult<T> = Result<T, String>;

fn e(err: rusqlite::Error) -> String {
    format!("数据库错误：{err}")
}

fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

const SCHEMA_VERSION: i64 = 5;
const DEFAULT_ASSISTANT_NAME: &str = "default";

const SCHEMA_V1: &str = r#"
CREATE TABLE providers (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    base_url TEXT NOT NULL,
    api_key TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    sort INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE provider_models (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    provider_id INTEGER NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    model_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE(provider_id, model_id)
);
CREATE TABLE preferences (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE topics (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    title_source TEXT NOT NULL DEFAULT 'default',
    title_error TEXT,
    last_provider_id INTEGER,
    last_model_id TEXT,
    last_size TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    topic_id INTEGER NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
    parent_id INTEGER,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    provider_id INTEGER,
    model_id TEXT,
    size TEXT,
    request_json TEXT,
    status TEXT NOT NULL,
    http_status INTEGER,
    response_body TEXT,
    error TEXT,
    failures TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_messages_topic ON messages(topic_id, id);
CREATE TABLE message_images (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    local_path TEXT NOT NULL,
    format TEXT NOT NULL,
    width INTEGER,
    height INTEGER,
    source TEXT NOT NULL,
    origin TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_images_message ON message_images(message_id);
"#;

/// v2：供应商类型；聊天助手、对话、消息。
const SCHEMA_V2: &str = r#"
ALTER TABLE providers ADD COLUMN kind TEXT NOT NULL DEFAULT 'openai';
CREATE TABLE assistants (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    system_prompt TEXT NOT NULL DEFAULT '',
    is_default INTEGER NOT NULL DEFAULT 0,
    sort INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE conversations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    assistant_id INTEGER NOT NULL REFERENCES assistants(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    title_source TEXT NOT NULL DEFAULT 'default',
    title_error TEXT,
    last_provider_id INTEGER,
    last_model_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX idx_conversations_assistant ON conversations(assistant_id, updated_at);
CREATE TABLE chat_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    provider_id INTEGER,
    model_id TEXT,
    request_json TEXT,
    status TEXT NOT NULL,
    http_status INTEGER,
    error TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_chat_messages_conversation ON chat_messages(conversation_id, id);
"#;

/// v3：只追加分组与归属列，保留历史项的时间、排序和所有关联记录。
const SCHEMA_V3: &str = r#"
CREATE TABLE topic_groups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    sort INTEGER NOT NULL DEFAULT 0,
    collapsed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_topic_default ON topic_groups(is_default) WHERE is_default = 1;
INSERT INTO topic_groups (name, is_default, created_at, updated_at)
VALUES ('default', 1, datetime('now','localtime'), datetime('now','localtime'));
ALTER TABLE topics ADD COLUMN group_id INTEGER REFERENCES topic_groups(id) ON DELETE SET NULL;
UPDATE topics SET group_id = (SELECT id FROM topic_groups WHERE is_default = 1);
CREATE INDEX idx_topics_group ON topics(group_id, updated_at);

CREATE TABLE conversation_groups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    assistant_id INTEGER NOT NULL REFERENCES assistants(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    sort INTEGER NOT NULL DEFAULT 0,
    collapsed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_conversation_default ON conversation_groups(assistant_id) WHERE is_default = 1;
INSERT INTO conversation_groups (assistant_id, name, is_default, created_at, updated_at)
SELECT id, 'default', 1, datetime('now','localtime'), datetime('now','localtime') FROM assistants;
ALTER TABLE conversations ADD COLUMN group_id INTEGER REFERENCES conversation_groups(id) ON DELETE SET NULL;
UPDATE conversations SET group_id = (
    SELECT id FROM conversation_groups WHERE assistant_id = conversations.assistant_id AND is_default = 1
);
CREATE INDEX idx_conversations_group ON conversations(assistant_id, group_id, updated_at);
"#;

// NO ACTION 在语句结束时检查，允许删除助手时由同一条语句清理完整的私有树。
const SCHEMA_V4: &str = r#"
ALTER TABLE topic_groups ADD COLUMN parent_id INTEGER REFERENCES topic_groups(id) ON DELETE NO ACTION;
CREATE INDEX idx_topic_groups_parent ON topic_groups(parent_id);
ALTER TABLE conversation_groups ADD COLUMN parent_id INTEGER REFERENCES conversation_groups(id) ON DELETE NO ACTION;
CREATE INDEX idx_conversation_groups_parent ON conversation_groups(parent_id);
"#;

const SCHEMA_V5: &str = r#"
ALTER TABLE assistants ADD COLUMN temperature REAL;
ALTER TABLE assistants ADD COLUMN max_tokens INTEGER;
ALTER TABLE assistants ADD COLUMN history_limit INTEGER;
ALTER TABLE assistants ADD COLUMN reasoning_effort TEXT;

ALTER TABLE chat_messages ADD COLUMN thinking TEXT NOT NULL DEFAULT '';
ALTER TABLE chat_messages ADD COLUMN response_body TEXT;
ALTER TABLE chat_messages ADD COLUMN input_tokens INTEGER;
ALTER TABLE chat_messages ADD COLUMN output_tokens INTEGER;

CREATE TABLE chat_attachments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id INTEGER NOT NULL REFERENCES chat_messages(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    local_path TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    width INTEGER,
    height INTEGER,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_chat_attachments_message ON chat_attachments(message_id);

ALTER TABLE topics ADD COLUMN last_mode TEXT NOT NULL DEFAULT 'generate';
ALTER TABLE topics ADD COLUMN last_count INTEGER NOT NULL DEFAULT 1;
ALTER TABLE messages ADD COLUMN mode TEXT NOT NULL DEFAULT 'generate';
ALTER TABLE messages ADD COLUMN assistant_text TEXT;

CREATE TABLE message_references (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    local_path TEXT NOT NULL,
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_message_references_message ON message_references(message_id);
"#;

#[derive(Clone, Copy)]
enum GroupTree {
    Image,
    Chat(i64),
}

fn role_str(r: Role) -> &'static str {
    match r {
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

fn parse_role(s: &str) -> Role {
    if s == "user" {
        Role::User
    } else {
        Role::Assistant
    }
}

fn status_str(s: Status) -> &'static str {
    match s {
        Status::Pending => "pending",
        Status::Success => "success",
        Status::Error => "error",
        Status::Interrupted => "interrupted",
    }
}

fn parse_status(s: &str) -> Status {
    match s {
        "pending" => Status::Pending,
        "success" => Status::Success,
        "interrupted" => Status::Interrupted,
        _ => Status::Error,
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) -> DbResult<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|err| format!("无法设置数据库文件权限 {}：{err}", path.display()))
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) -> DbResult<()> {
    Ok(())
}

fn try_open(path: &Path) -> Result<Connection, rusqlite::Error> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "foreign_keys", true)?;
    // 损坏或非 SQLite 文件在第一次真正读取时报错
    let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
            Some(check),
        ));
    }
    Ok(conn)
}

fn migrate(conn: &Connection) -> Result<(), rusqlite::Error> {
    let tx = conn.unchecked_transaction()?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 1 {
        tx.execute_batch(SCHEMA_V1)?;
    }
    if version < 2 {
        tx.execute_batch(SCHEMA_V2)?;
        tx.execute(
            "INSERT INTO assistants (name, is_default, created_at, updated_at) VALUES (?1, 1, ?2, ?2)",
            (DEFAULT_ASSISTANT_NAME, now()),
        )?;
    }
    if version < 3 {
        tx.execute_batch(SCHEMA_V3)?;
    }
    if version < 4 {
        tx.execute_batch(SCHEMA_V4)?;
    }
    if version < 5 {
        tx.execute_batch(SCHEMA_V5)?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    tx.commit()
}

impl Db {
    /// 打开数据库；文件损坏时改名备份并新建空库，返回备份路径。
    pub fn open(path: &Path) -> DbResult<(Db, Option<PathBuf>)> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("无法创建数据目录 {}：{err}", parent.display()))?;
        }
        let existed = path.exists();
        let (conn, backup) = match try_open(path) {
            Ok(conn) => (conn, None),
            Err(err)
                if existed
                    && matches!(
                        err.sqlite_error_code(),
                        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
                    ) =>
            {
                let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
                let mut name = path.as_os_str().to_owned();
                name.push(format!(".bak.{stamp}"));
                let backup = PathBuf::from(name);
                std::fs::rename(path, &backup).map_err(|re| {
                    format!(
                        "数据库无法打开（{err}），且备份失败 {}：{re}",
                        backup.display()
                    )
                })?;
                (try_open(path).map_err(e)?, Some(backup))
            }
            Err(err) => return Err(e(err)),
        };
        // 迁移失败不是文件损坏。回滚后原样保留旧库并报告错误，不能走备份重建分支。
        migrate(&conn).map_err(e)?;
        restrict_permissions(path)?;
        Ok((
            Db {
                conn,
                path: path.to_path_buf(),
            },
            backup,
        ))
    }

    pub fn attachments_dir(&self) -> PathBuf {
        self.path
            .parent()
            .unwrap_or(Path::new("."))
            .join("attachments")
    }

    pub fn add_provider(
        &self,
        name: &str,
        base_url: &str,
        api_key: &str,
        kind: ProviderKind,
    ) -> DbResult<i64> {
        let name = required_name(name)?;
        let ts = now();
        self.conn
            .execute(
                "INSERT INTO providers (name, base_url, api_key, enabled, kind, sort, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 1, ?4, COALESCE((SELECT MAX(sort) + 1 FROM providers), 0), ?5, ?5)",
                (name, base_url.trim(), api_key.trim(), kind.as_str(), &ts),
            )
            .map_err(e)?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_provider(&self, p: &Provider) -> DbResult<()> {
        let name = required_name(&p.name)?;
        self.conn
            .execute(
                "UPDATE providers SET name = ?1, base_url = ?2, api_key = ?3, enabled = ?4, kind = ?5, updated_at = ?6
                 WHERE id = ?7",
                (name, &p.base_url, &p.api_key, p.enabled, p.kind.as_str(), now(), p.id),
            )
            .map_err(e)?;
        Ok(())
    }

    /// 删除供应商及其模型；若被标题设置引用则清空该设置。
    pub fn delete_provider(&self, id: i64) -> DbResult<()> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        tx.execute("DELETE FROM providers WHERE id = ?1", [id])
            .map_err(e)?;
        let referenced: Option<String> = tx
            .query_row(
                "SELECT value FROM preferences WHERE key = ?1",
                [PREF_TITLE_PROVIDER],
                |r| r.get(0),
            )
            .optional()
            .map_err(e)?;
        if referenced.as_deref() == Some(id.to_string().as_str()) {
            tx.execute(
                "DELETE FROM preferences WHERE key IN (?1, ?2)",
                (PREF_TITLE_PROVIDER, PREF_TITLE_MODEL),
            )
            .map_err(e)?;
        }
        tx.commit().map_err(e)
    }

    pub fn list_providers(&self) -> DbResult<Vec<Provider>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, base_url, api_key, enabled, kind FROM providers ORDER BY sort, id")
            .map_err(e)?;
        stmt.query_map([], |r| {
            Ok(Provider {
                id: r.get(0)?,
                name: r.get(1)?,
                base_url: r.get(2)?,
                api_key: r.get(3)?,
                enabled: r.get(4)?,
                kind: ProviderKind::parse(&r.get::<_, String>(5)?),
            })
        })
        .map_err(e)?
        .collect::<Result<_, _>>()
        .map_err(e)
    }

    /// 用 `models` 整体替换该供应商的保留模型。
    pub fn set_provider_models(&self, provider_id: i64, models: &[String]) -> DbResult<()> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        tx.execute(
            "DELETE FROM provider_models WHERE provider_id = ?1",
            [provider_id],
        )
        .map_err(e)?;
        let ts = now();
        for m in models {
            tx.execute(
                "INSERT OR IGNORE INTO provider_models (provider_id, model_id, created_at) VALUES (?1, ?2, ?3)",
                (provider_id, m, &ts),
            )
            .map_err(e)?;
        }
        tx.commit().map_err(e)
    }

    pub fn provider_models(&self, provider_id: i64) -> DbResult<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT model_id FROM provider_models WHERE provider_id = ?1 ORDER BY id")
            .map_err(e)?;
        stmt.query_map([provider_id], |r| r.get(0))
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)
    }

    fn get_pref(&self, key: &str) -> DbResult<Option<String>> {
        self.conn
            .query_row("SELECT value FROM preferences WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(e)
    }

    fn set_pref(&self, key: &str, value: Option<&str>) -> DbResult<()> {
        match value {
            Some(v) => self.conn.execute(
                "INSERT INTO preferences (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                (key, v),
            ),
            None => self
                .conn
                .execute("DELETE FROM preferences WHERE key = ?1", [key]),
        }
        .map_err(e)?;
        Ok(())
    }

    pub fn load_settings(&self) -> DbResult<Settings> {
        Ok(Settings {
            image_dir: self
                .get_pref(PREF_IMAGE_DIR)?
                .unwrap_or_else(|| DEFAULT_IMAGE_DIR.into()),
            title_provider_id: self
                .get_pref(PREF_TITLE_PROVIDER)?
                .and_then(|v| v.parse().ok()),
            title_model_id: self.get_pref(PREF_TITLE_MODEL)?.unwrap_or_default(),
            title_prompt: self
                .get_pref(PREF_TITLE_PROMPT)?
                .unwrap_or_else(|| crate::title::DEFAULT_TITLE_PROMPT.into()),
            ui_font: self.get_pref(PREF_UI_FONT)?.filter(|v| !v.is_empty()),
            ui_font_size: self
                .get_pref(PREF_UI_FONT_SIZE)?
                .and_then(|v| v.parse::<u8>().ok())
                .map_or(DEFAULT_UI_FONT_SIZE, clamp_font_size),
            ui_theme: self
                .get_pref(PREF_UI_THEME)?
                .as_deref()
                .map_or(ThemePreference::Light, ThemePreference::parse),
            cmd_q_behavior: self
                .get_pref(PREF_CMD_Q_BEHAVIOR)?
                .as_deref()
                .map_or(CmdQBehavior::HideToTray, CmdQBehavior::parse),
        })
    }

    pub fn save_settings(&self, s: &Settings) -> DbResult<()> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        self.set_pref(PREF_IMAGE_DIR, Some(&s.image_dir))?;
        self.set_pref(
            PREF_TITLE_PROVIDER,
            s.title_provider_id.map(|v| v.to_string()).as_deref(),
        )?;
        self.set_pref(PREF_TITLE_MODEL, Some(&s.title_model_id))?;
        self.set_pref(PREF_TITLE_PROMPT, Some(&s.title_prompt))?;
        self.set_pref(PREF_UI_FONT, s.ui_font.as_deref())?;
        self.set_pref(
            PREF_UI_FONT_SIZE,
            Some(&clamp_font_size(s.ui_font_size).to_string()),
        )?;
        self.set_pref(PREF_UI_THEME, Some(s.ui_theme.as_str()))?;
        self.set_pref(PREF_CMD_Q_BEHAVIOR, Some(s.cmd_q_behavior.as_str()))?;
        tx.commit().map_err(e)
    }

    // 校验从目标到根的整条路径。展开与实际写入共用连接和事务，任一环节失败全部回滚。
    fn with_group_path<T>(
        &self,
        tree: GroupTree,
        mut target: Option<i64>,
        moving: Option<i64>,
        write: impl FnOnce() -> DbResult<T>,
    ) -> DbResult<T> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        let mut seen = HashSet::new();
        let (query, owner) = match tree {
            GroupTree::Image => (
                "SELECT parent_id, collapsed, NULL FROM topic_groups WHERE id = ?1",
                None,
            ),
            GroupTree::Chat(id) => (
                "SELECT parent_id, collapsed, assistant_id FROM conversation_groups WHERE id = ?1",
                Some(id),
            ),
        };
        let mut stmt = tx.prepare_cached(query).map_err(e)?;
        while let Some(id) = target {
            if moving == Some(id) || !seen.insert(id) {
                return Err("不能将分组移动到自身或其子分组".into());
            }
            let (parent, collapsed, assistant): (Option<i64>, bool, Option<i64>) = stmt
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()
                .map_err(e)?
                .ok_or("目标分组不存在")?;
            if assistant != owner {
                return Err("目标分组属于其他助手".into());
            }
            if collapsed {
                match tree {
                    GroupTree::Image => self.set_topic_group_collapsed(id, false)?,
                    GroupTree::Chat(_) => self.set_conversation_group_collapsed(id, false)?,
                }
            }
            target = parent;
        }
        drop(stmt);
        let result = write()?;
        tx.commit().map_err(e)?;
        Ok(result)
    }

    fn require_leaf(&self, tree: GroupTree, id: i64) -> DbResult<()> {
        let query = match tree {
            GroupTree::Image => "SELECT EXISTS(SELECT 1 FROM topic_groups WHERE parent_id = ?1)",
            GroupTree::Chat(_) => {
                "SELECT EXISTS(SELECT 1 FROM conversation_groups WHERE parent_id = ?1)"
            }
        };
        if self
            .conn
            .query_row(query, [id], |r| r.get::<_, bool>(0))
            .map_err(e)?
        {
            return Err("请先移走所有子分组".into());
        }
        Ok(())
    }

    pub(crate) fn in_topic_group<T>(
        &self,
        id: i64,
        write: impl FnOnce() -> DbResult<T>,
    ) -> DbResult<T> {
        self.with_group_path(GroupTree::Image, Some(id), None, write)
    }

    pub(crate) fn in_conversation_group<T>(
        &self,
        assistant: i64,
        id: i64,
        write: impl FnOnce() -> DbResult<T>,
    ) -> DbResult<T> {
        self.with_group_path(GroupTree::Chat(assistant), Some(id), None, write)
    }

    // ---------- 生图分组 ----------

    pub fn default_topic_group_id(&self) -> DbResult<i64> {
        self.conn
            .query_row(
                "SELECT id FROM topic_groups WHERE is_default = 1",
                [],
                |r| r.get(0),
            )
            .map_err(e)
    }

    pub fn list_topic_groups(&self) -> DbResult<Vec<TopicGroup>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, is_default, sort, collapsed, parent_id FROM topic_groups ORDER BY is_default DESC, sort, id",
        ).map_err(e)?;
        stmt.query_map([], |r| {
            Ok(TopicGroup {
                id: r.get(0)?,
                name: r.get(1)?,
                is_default: r.get(2)?,
                sort: r.get(3)?,
                collapsed: r.get(4)?,
                parent_id: r.get(5)?,
            })
        })
        .map_err(e)?
        .collect::<Result<_, _>>()
        .map_err(e)
    }

    pub fn create_topic_group(&self, name: &str) -> DbResult<i64> {
        self.create_topic_group_under(name, None)
    }

    pub fn create_topic_group_under(&self, name: &str, parent_id: Option<i64>) -> DbResult<i64> {
        let name = required_group_name(name)?;
        self.with_group_path(GroupTree::Image, parent_id, None, || {
            self.conn
                .execute(
                    "INSERT INTO topic_groups (name, parent_id, sort, created_at, updated_at)
                 VALUES (?1, ?2, (SELECT MAX(sort) + 1 FROM topic_groups), ?3, ?3)",
                    (name, parent_id, now()),
                )
                .map_err(e)?;
            Ok(self.conn.last_insert_rowid())
        })
    }

    pub fn move_topic_group(&self, id: i64, parent_id: Option<i64>) -> DbResult<()> {
        self.with_group_path(GroupTree::Image, parent_id, Some(id), || {
            if self.topic_group_is_default(id)? {
                return Err("默认分组不能移动".into());
            }
            let count = self
                .conn
                .execute(
                    "UPDATE topic_groups SET parent_id = ?1, updated_at = ?2 WHERE id = ?3",
                    (parent_id, now(), id),
                )
                .map_err(e)?;
            require_updated(count, "生图分组不存在")
        })
    }

    pub fn rename_topic_group(&self, id: i64, name: &str) -> DbResult<()> {
        let count = self
            .conn
            .execute(
                "UPDATE topic_groups SET name = ?1, updated_at = ?2 WHERE id = ?3",
                (required_group_name(name)?, now(), id),
            )
            .map_err(e)?;
        require_updated(count, "生图分组不存在")
    }

    pub fn set_topic_group_collapsed(&self, id: i64, collapsed: bool) -> DbResult<()> {
        let count = self
            .conn
            .execute(
                "UPDATE topic_groups SET collapsed = ?1, updated_at = ?2 WHERE id = ?3",
                (collapsed, now(), id),
            )
            .map_err(e)?;
        require_updated(count, "生图分组不存在")
    }

    fn topic_group_is_default(&self, id: i64) -> DbResult<bool> {
        self.conn
            .query_row(
                "SELECT is_default FROM topic_groups WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(e)?
            .ok_or_else(|| "生图分组不存在".into())
    }

    pub fn delete_topic_group(&self, id: i64) -> DbResult<()> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        if self.topic_group_is_default(id)? {
            return Err("默认分组不能删除".into());
        }
        self.require_leaf(GroupTree::Image, id)?;
        tx.execute(
            "UPDATE topics SET group_id = ?1 WHERE group_id = ?2",
            [self.default_topic_group_id()?, id],
        )
        .map_err(e)?;
        tx.execute("DELETE FROM topic_groups WHERE id = ?1", [id])
            .map_err(e)?;
        tx.commit().map_err(e)
    }

    pub fn move_topic_to_group(&self, topic_id: i64, group_id: i64) -> DbResult<()> {
        self.topic_group_is_default(group_id)?;
        let count = self
            .conn
            .execute(
                "UPDATE topics SET group_id = ?1 WHERE id = ?2",
                [group_id, topic_id],
            )
            .map_err(e)?;
        require_updated(count, "话题不存在")
    }

    // ---------- 生图话题 ----------

    pub fn create_topic(&self) -> DbResult<Topic> {
        self.create_topic_in_group(None)
    }

    pub fn create_topic_in_group(&self, group_id: Option<i64>) -> DbResult<Topic> {
        let group_id = match group_id {
            Some(id) => {
                self.topic_group_is_default(id)?;
                id
            }
            None => self.default_topic_group_id()?,
        };
        self.conn.execute(
            "INSERT INTO topics (title, group_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            (crate::title::DEFAULT_TOPIC_TITLE, group_id, now()),
        ).map_err(e)?;
        let id = self.conn.last_insert_rowid();
        self.get_topic(id)?
            .ok_or_else(|| "新建话题后读取失败".to_string())
    }

    /// 查找组内最近的空话题，避免为判空逐个加载消息和图片。
    pub fn empty_topic_in_group(&self, group_id: i64) -> DbResult<Option<i64>> {
        self.conn
            .query_row(
                "SELECT id FROM topics WHERE group_id = ?1
             AND NOT EXISTS (SELECT 1 FROM messages WHERE topic_id = topics.id)
             ORDER BY updated_at DESC, id DESC LIMIT 1",
                [group_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(e)
    }

    const TOPIC_COLS: &'static str = "id, title, title_source, title_error, last_provider_id, last_model_id,
        last_size, created_at, updated_at, COALESCE(group_id, (SELECT id FROM topic_groups WHERE is_default = 1)), last_mode, last_count";

    fn row_topic(r: &rusqlite::Row) -> rusqlite::Result<Topic> {
        let mode_str: String = r.get(10).unwrap_or_else(|_| "generate".into());
        let count_val: i64 = r.get(11).unwrap_or(1);
        Ok(Topic {
            id: r.get(0)?,
            title: r.get(1)?,
            title_source: TitleSource::parse(&r.get::<_, String>(2)?),
            title_error: r.get(3)?,
            last_provider_id: r.get(4)?,
            last_model_id: r.get(5)?,
            last_size: r.get(6)?,
            created_at: r.get(7)?,
            updated_at: r.get(8)?,
            group_id: r.get(9)?,
            last_mode: ImageMode::parse(&mode_str),
            last_count: (count_val as u8).clamp(1, 4),
        })
    }

    pub fn list_topics(&self) -> DbResult<Vec<Topic>> {
        let sql = format!(
            "SELECT {} FROM topics ORDER BY updated_at DESC, id DESC",
            Self::TOPIC_COLS
        );
        let mut stmt = self.conn.prepare(&sql).map_err(e)?;
        stmt.query_map([], Self::row_topic)
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)
    }

    pub fn get_topic(&self, id: i64) -> DbResult<Option<Topic>> {
        let sql = format!("SELECT {} FROM topics WHERE id = ?1", Self::TOPIC_COLS);
        self.conn
            .query_row(&sql, [id], Self::row_topic)
            .optional()
            .map_err(e)
    }

    pub fn delete_image_message(&self, message_id: i64) -> DbResult<()> {
        self.conn
            .execute("DELETE FROM messages WHERE id = ?1", [message_id])
            .map_err(e)?;
        Ok(())
    }

    /// 成功响应、原请求和文件关联在同一事务提交，失败时保留整个历史。
    pub(crate) fn commit_image_retry(
        &self,
        original: &[Message],
        target: &Message,
        result: &AssistantResult,
        assistant_text: Option<&str>,
    ) -> DbResult<()> {
        let ts = now();
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        let topic_id = target.topic_id;
        let user_message_id = target.id;
        if self.list_messages(topic_id)? != original {
            return Err("话题已变化，本次重试未覆盖历史".into());
        }
        require_updated(tx.execute(
            "UPDATE messages SET content=?1, mode=?2, request_json=?3 WHERE id=?4 AND topic_id=?5 AND role='user'",
            (&target.content,target.mode.as_str(),&target.request_json,user_message_id,topic_id),
        ).map_err(e)?,"需要重试的消息已不存在")?;
        tx.execute(
            "DELETE FROM messages WHERE topic_id = ?1 AND id > ?2",
            (topic_id, user_message_id),
        )
        .map_err(e)?;
        let references = &target.references;
        tx.execute(
            "DELETE FROM message_references WHERE message_id = ?1",
            [user_message_id],
        )
        .map_err(e)?;
        for r in references {
            tx.execute(
                "INSERT INTO message_references (message_id, role, local_path, filename, mime_type, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                (
                    user_message_id,
                    &r.role,
                    &r.local_path,
                    &r.filename,
                    &r.mime_type,
                    &ts,
                ),
            )
            .map_err(e)?;
        }
        let reply_id = self.add_pending_assistant(topic_id, user_message_id)?;
        self.write_image_result(reply_id, result, assistant_text)?;
        tx.commit().map_err(e)
    }

    /// 从指定消息（含）分叉一个新生图话题：在同分组内事务拷贝截至该消息的全部历史、图片与参考图。
    pub fn fork_topic_up_to(&self, source_topic_id: i64, up_to_message_id: i64) -> DbResult<Topic> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        let source = self
            .get_topic(source_topic_id)?
            .ok_or_else(|| "找不到原话题".to_string())?;
        let messages: Vec<Message> = self
            .list_messages(source_topic_id)?
            .into_iter()
            .filter(|m| m.id <= up_to_message_id)
            .collect();
        if messages.last().map(|m| m.id) != Some(up_to_message_id) {
            return Err("分支切点不属于当前话题".into());
        }
        let ts = now();
        let title = format!("{} · 分支", source.title);
        tx.execute(
            "INSERT INTO topics (group_id, title, title_source, last_provider_id, last_model_id, last_size, last_mode, last_count, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
            (
                source.group_id,
                &title,
                TitleSource::Manual.as_str(),
                source.last_provider_id,
                source.last_model_id.as_deref(),
                source.last_size.as_deref(),
                source.last_mode.as_str(),
                i64::from(source.last_count.clamp(1, 4)),
                &ts,
            ),
        )
        .map_err(e)?;
        let new_topic_id = tx.last_insert_rowid();
        if !self.topic_carry_context(source_topic_id)? {
            self.set_topic_carry_context(new_topic_id, false)?;
        }
        let mut id_map = std::collections::HashMap::<i64, i64>::new();
        for m in &messages {
            let new_parent = m.parent_id.and_then(|pid| id_map.get(&pid).copied());
            let failures_json = if m.failures.is_empty() {
                None
            } else {
                serde_json::to_string(&m.failures).ok()
            };
            tx.execute(
                "INSERT INTO messages (topic_id, parent_id, role, content, provider_id, model_id, size, request_json, status, http_status, response_body, error, failures, mode, assistant_text, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                (
                    new_topic_id,
                    new_parent,
                    role_str(m.role),
                    &m.content,
                    m.provider_id,
                    m.model_id.as_deref(),
                    m.size.as_deref(),
                    m.request_json.as_deref(),
                    status_str(m.status),
                    m.http_status,
                    m.response_body.as_deref(),
                    m.error.as_deref(),
                    failures_json.as_deref(),
                    m.mode.as_str(),
                    m.assistant_text.as_deref(),
                    &m.created_at,
                ),
            )
            .map_err(e)?;
            let new_msg_id = tx.last_insert_rowid();
            id_map.insert(m.id, new_msg_id);
            for img in &m.images {
                tx.execute(
                    "INSERT INTO message_images (message_id, local_path, format, width, height, source, origin, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    (
                        new_msg_id,
                        &img.local_path,
                        &img.format,
                        img.width,
                        img.height,
                        &img.source_field,
                        img.origin.as_deref(),
                        &m.created_at,
                    ),
                )
                .map_err(e)?;
            }
            for r in &m.references {
                tx.execute(
                    "INSERT INTO message_references (message_id, role, local_path, filename, mime_type, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    (
                        new_msg_id,
                        &r.role,
                        &r.local_path,
                        &r.filename,
                        &r.mime_type,
                        &m.created_at,
                    ),
                )
                .map_err(e)?;
            }
        }
        tx.commit().map_err(e)?;
        self.get_topic(new_topic_id)?
            .ok_or_else(|| "Fork 话题后读取失败".to_string())
    }

    /// 从指定聊天消息（含）分叉一个新对话：在同助手、同分组内事务拷贝截至该消息的全部历史、思考、用量与附件。
    pub fn fork_conversation_up_to(
        &self,
        source_conv_id: i64,
        up_to_message_id: i64,
    ) -> DbResult<Conversation> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        let source = self
            .get_conversation(source_conv_id)?
            .ok_or_else(|| "找不到原对话".to_string())?;
        let messages: Vec<ChatMessage> = self
            .list_chat_messages(source_conv_id)?
            .into_iter()
            .filter(|m| m.id <= up_to_message_id)
            .collect();
        if messages.last().map(|m| m.id) != Some(up_to_message_id) {
            return Err("分支切点不属于当前对话".into());
        }
        let ts = now();
        let title = format!("{} · 分支", source.title);
        tx.execute(
            "INSERT INTO conversations (assistant_id, group_id, title, title_source, last_provider_id, last_model_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            (
                source.assistant_id,
                source.group_id,
                &title,
                TitleSource::Manual.as_str(),
                source.last_provider_id,
                source.last_model_id.as_deref(),
                &ts,
            ),
        )
        .map_err(e)?;
        let new_conv_id = tx.last_insert_rowid();
        let mut id_map = std::collections::HashMap::new();
        for m in &messages {
            let body = (m.role == Role::Assistant).then(|| {
                let parent = m.reply_to.and_then(|id| id_map.get(&id).copied());
                chat_reply_body(parent, m.response_body.as_deref())
            });
            tx.execute(
                "INSERT INTO chat_messages (conversation_id, role, content, provider_id, model_id, request_json, status, http_status, error, thinking, response_body, input_tokens, output_tokens, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                (
                    new_conv_id,
                    role_str(m.role),
                    &m.content,
                    m.provider_id,
                    m.model_id.as_deref(),
                    m.request_json.as_deref(),
                    status_str(m.status),
                    m.http_status,
                    m.error.as_deref(),
                    &m.thinking,
                    body.as_deref().or(m.response_body.as_deref()),
                    m.input_tokens.map(|v| v as i64),
                    m.output_tokens.map(|v| v as i64),
                    &m.created_at,
                ),
            )
            .map_err(e)?;
            let new_msg_id = tx.last_insert_rowid();
            id_map.insert(m.id, new_msg_id);
            for att in &m.attachments {
                tx.execute(
                    "INSERT INTO chat_attachments (message_id, kind, filename, mime_type, local_path, size_bytes, width, height, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    (
                        new_msg_id,
                        att.kind.as_str(),
                        &att.filename,
                        &att.mime_type,
                        &att.local_path,
                        att.size_bytes as i64,
                        att.width,
                        att.height,
                        &m.created_at,
                    ),
                )
                .map_err(e)?;
            }
        }
        tx.commit().map_err(e)?;
        self.get_conversation(new_conv_id)?
            .ok_or_else(|| "Fork 对话后读取失败".to_string())
    }

    pub fn set_topic_title(
        &self,
        id: i64,
        title: &str,
        source: TitleSource,
        error: Option<&str>,
    ) -> DbResult<()> {
        self.conn
            .execute(
                "UPDATE topics SET title = ?1, title_source = ?2, title_error = ?3 WHERE id = ?4",
                (title, source.as_str(), error, id),
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn set_topic_selection(
        &self,
        id: i64,
        provider_id: i64,
        model_id: &str,
        size: &str,
    ) -> DbResult<()> {
        self.conn
            .execute(
                "UPDATE topics SET last_provider_id=?1, last_model_id=?2, last_size=?3 WHERE id=?4",
                (provider_id, model_id, size, id),
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn set_topic_selection_ex(
        &self,
        id: i64,
        provider_id: i64,
        model_id: &str,
        size: &str,
        mode: ImageMode,
        count: u8,
    ) -> DbResult<()> {
        self.save_topic_selection(id, Some((provider_id, model_id)), size, mode, count)
    }

    pub(crate) fn save_topic_selection(
        &self,
        id: i64,
        model: Option<(i64, &str)>,
        size: &str,
        mode: ImageMode,
        count: u8,
    ) -> DbResult<()> {
        let (provider_id, model_id) = model.unzip();
        let changed = self.conn.execute(
            "UPDATE topics SET last_provider_id = ?1, last_model_id = ?2, last_size = ?3, last_mode = ?4, last_count = ?5 WHERE id = ?6",
            (provider_id,model_id,size,mode.as_str(),count.clamp(1,4),id)
        ).map_err(e)?;
        if changed != 1 {
            return Err("话题已不存在，无法保存选项".into());
        }
        Ok(())
    }

    pub fn set_topic_mode_count(&self, id: i64, mode: ImageMode, count: u8) -> DbResult<()> {
        let count = count.clamp(1, 4);
        self.conn
            .execute(
                "UPDATE topics SET last_mode = ?1, last_count = ?2 WHERE id = ?3",
                (mode.as_str(), count, id),
            )
            .map_err(e)?;
        Ok(())
    }

    pub(crate) fn topic_carry_context(&self, id: i64) -> DbResult<bool> {
        Ok(self
            .get_pref(&format!("image_carry_context:{id}"))?
            .is_none_or(|v| v == "1"))
    }

    pub(crate) fn set_topic_carry_context(&self, id: i64, on: bool) -> DbResult<()> {
        // 缺省开启，仅记录主动关闭的话题。
        self.set_pref(&format!("image_carry_context:{id}"), (!on).then_some("0"))
    }

    /// 删除话题及其消息记录；不删除图片文件。
    pub fn delete_topic(&self, id: i64) -> DbResult<()> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        tx.execute("DELETE FROM topics WHERE id = ?1", [id])
            .map_err(e)?;
        self.set_pref(&format!("image_carry_context:{id}"), None)?;
        tx.commit().map_err(e)
    }

    fn touch_topic(&self, id: i64, ts: &str) -> DbResult<()> {
        self.conn
            .execute("UPDATE topics SET updated_at = ?1 WHERE id = ?2", (ts, id))
            .map_err(e)?;
        Ok(())
    }

    pub fn add_user_message(
        &self,
        topic_id: i64,
        content: &str,
        sent: &SentRequest,
    ) -> DbResult<i64> {
        self.add_user_message_ex(topic_id, content, sent, ImageMode::Generate, &[])
    }

    pub fn add_user_message_ex(
        &self,
        topic_id: i64,
        content: &str,
        sent: &SentRequest,
        mode: ImageMode,
        references: &[ReferenceRecord],
    ) -> DbResult<i64> {
        let ts = now();
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        tx.execute(
            "INSERT INTO messages (topic_id, role, content, provider_id, model_id, size, request_json, status, mode, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            (
                topic_id,
                role_str(Role::User),
                content,
                sent.provider_id,
                &sent.model_id,
                &sent.size,
                &sent.request_json,
                status_str(Status::Success),
                mode.as_str(),
                &ts,
            ),
        )
        .map_err(e)?;
        let id = tx.last_insert_rowid();
        for r in references {
            tx.execute(
                "INSERT INTO message_references (message_id, role, local_path, filename, mime_type, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                (id, &r.role, &r.local_path, &r.filename, &r.mime_type, &ts),
            )
            .map_err(e)?;
        }
        tx.execute(
            "UPDATE topics SET updated_at = ?1 WHERE id = ?2",
            (&ts, topic_id),
        )
        .map_err(e)?;
        tx.commit().map_err(e)?;
        Ok(id)
    }

    pub fn add_pending_assistant(&self, topic_id: i64, parent_id: i64) -> DbResult<i64> {
        let ts = now();
        self.conn
            .execute(
                "INSERT INTO messages (topic_id, parent_id, role, content, status, created_at)
                 VALUES (?1, ?2, ?3, '', ?4, ?5)",
                (
                    topic_id,
                    parent_id,
                    role_str(Role::Assistant),
                    status_str(Status::Pending),
                    &ts,
                ),
            )
            .map_err(e)?;
        let id = self.conn.last_insert_rowid();
        self.touch_topic(topic_id, &ts)?;
        Ok(id)
    }

    pub fn finish_assistant(&self, id: i64, r: &AssistantResult) -> DbResult<()> {
        self.finish_assistant_ex(id, r, None)
    }

    pub fn finish_assistant_ex(
        &self,
        id: i64,
        r: &AssistantResult,
        assistant_text: Option<&str>,
    ) -> DbResult<()> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        self.write_image_result(id, r, assistant_text)?;
        tx.commit().map_err(e)
    }

    fn write_image_result(
        &self,
        id: i64,
        r: &AssistantResult,
        assistant_text: Option<&str>,
    ) -> DbResult<()> {
        let tx = &self.conn;
        let failures = serde_json::to_string(&r.failures).map_err(|err| err.to_string())?;
        tx.execute(
            "UPDATE messages SET status = ?1, http_status = ?2, response_body = ?3, error = ?4, failures = ?5, assistant_text = ?6
             WHERE id = ?7",
            (status_str(r.status), r.http_status, &r.response_body, &r.error, failures, assistant_text, id),
        )
        .map_err(e)?;
        let ts = now();
        for img in &r.images {
            tx.execute(
                "INSERT INTO message_images (message_id, local_path, format, width, height, source, origin, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                (id, &img.local_path, &img.format, img.width, img.height, &img.source_field, &img.origin, &ts),
            )
            .map_err(e)?;
        }
        Ok(())
    }

    pub fn list_messages(&self, topic_id: i64) -> DbResult<Vec<Message>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, topic_id, parent_id, role, content, provider_id, model_id, size, request_json,
                        status, http_status, response_body, error, failures, mode, assistant_text, created_at
                 FROM messages WHERE topic_id = ?1 ORDER BY id",
            )
            .map_err(e)?;
        let mut messages: Vec<Message> = stmt
            .query_map([topic_id], |r| {
                let failures: Option<String> = r.get(13)?;
                let mode_str: String = r.get(14).unwrap_or_else(|_| "generate".into());
                let assistant_text: Option<String> = r.get(15)?;
                Ok(Message {
                    id: r.get(0)?,
                    topic_id: r.get(1)?,
                    parent_id: r.get(2)?,
                    role: parse_role(&r.get::<_, String>(3)?),
                    content: r.get(4)?,
                    provider_id: r.get(5)?,
                    model_id: r.get(6)?,
                    size: r.get(7)?,
                    request_json: r.get(8)?,
                    status: parse_status(&r.get::<_, String>(9)?),
                    http_status: r.get(10)?,
                    response_body: r.get(11)?,
                    error: r.get(12)?,
                    failures: failures
                        .and_then(|f| serde_json::from_str(&f).ok())
                        .unwrap_or_default(),
                    images: Vec::new(),
                    mode: ImageMode::parse(&mode_str),
                    assistant_text,
                    references: Vec::new(),
                    created_at: r.get(16)?,
                })
            })
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)?;

        // v5 的 parent_id 没有外键，历史中可能残留已删除或跨话题的父 ID。
        let mut users = HashSet::new();
        for m in &mut messages {
            if m.role == Role::User {
                users.insert(m.id);
            } else {
                m.parent_id = m.parent_id.filter(|id| users.contains(id));
            }
        }

        let mut img_stmt = self
            .conn
            .prepare(
                "SELECT i.message_id, i.local_path, i.format, i.width, i.height, i.source, i.origin
                 FROM message_images i JOIN messages m ON m.id = i.message_id
                 WHERE m.topic_id = ?1 ORDER BY i.id",
            )
            .map_err(e)?;
        let rows = img_stmt
            .query_map([topic_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    ImageRecord {
                        local_path: r.get(1)?,
                        format: r.get(2)?,
                        width: r.get(3)?,
                        height: r.get(4)?,
                        source_field: r.get(5)?,
                        origin: r.get(6)?,
                    },
                ))
            })
            .map_err(e)?;
        for row in rows {
            let (mid, img) = row.map_err(e)?;
            if let Some(m) = messages.iter_mut().find(|m| m.id == mid) {
                m.images.push(img);
            }
        }

        let mut ref_stmt = self
            .conn
            .prepare(
                "SELECT r.message_id, r.role, r.local_path, r.filename, r.mime_type
                 FROM message_references r JOIN messages m ON m.id = r.message_id
                 WHERE m.topic_id = ?1 ORDER BY r.id ASC",
            )
            .map_err(e)?;
        let ref_rows = ref_stmt
            .query_map([topic_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    ReferenceRecord {
                        role: r.get(1)?,
                        local_path: r.get(2)?,
                        filename: r.get(3)?,
                        mime_type: r.get(4)?,
                    },
                ))
            })
            .map_err(e)?;
        for row in ref_rows {
            let (mid, reference) = row.map_err(e)?;
            if let Some(m) = messages.iter_mut().find(|m| m.id == mid) {
                m.references.push(reference);
            }
        }

        Ok(messages)
    }

    /// 启动时把遗留的 pending 消息（生图与聊天）改为 interrupted，返回条数。
    pub fn mark_pending_interrupted(&self) -> DbResult<usize> {
        let mut n = 0;
        for table in ["messages", "chat_messages"] {
            n += self
                .conn
                .execute(
                    &format!("UPDATE {table} SET status = ?1, error = '应用退出，请求已中断' WHERE status = ?2"),
                    (status_str(Status::Interrupted), status_str(Status::Pending)),
                )
                .map_err(e)?;
        }
        Ok(n)
    }

    // ---------- 聊天助手 ----------

    pub fn list_assistants(&self) -> DbResult<Vec<Assistant>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, system_prompt, is_default, temperature, max_tokens, history_limit, reasoning_effort FROM assistants ORDER BY is_default DESC, sort, id")
            .map_err(e)?;
        stmt.query_map([], |r| {
            Ok(Assistant {
                id: r.get(0)?,
                name: r.get(1)?,
                system_prompt: r.get(2)?,
                is_default: r.get(3)?,
                temperature: r.get(4)?,
                max_tokens: r.get(5)?,
                history_limit: r.get(6)?,
                reasoning_effort: r.get(7)?,
            })
        })
        .map_err(e)?
        .collect::<Result<_, _>>()
        .map_err(e)
    }

    pub fn add_assistant(&self, name: &str, system_prompt: &str) -> DbResult<i64> {
        let name = required_assistant_name(name)?;
        let ts = now();
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        tx.execute(
            "INSERT INTO assistants (name, system_prompt, is_default, sort, created_at, updated_at)
             VALUES (?1, ?2, 0, COALESCE((SELECT MAX(sort) + 1 FROM assistants), 0), ?3, ?3)",
            (name, system_prompt, &ts),
        )
        .map_err(e)?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO conversation_groups (assistant_id, name, is_default, created_at, updated_at)
             VALUES (?1, 'default', 1, ?2, ?2)",
            (id, &ts),
        ).map_err(e)?;
        tx.commit().map_err(e)?;
        Ok(id)
    }

    pub fn update_assistant(&self, a: &Assistant) -> DbResult<()> {
        let name = required_assistant_name(&a.name)?;
        if let Some(t) = a.temperature
            && !(0.0..=2.0).contains(&t)
        {
            return Err("temperature 参数必须在 0.0 至 2.0 之间".into());
        }
        if let Some(m) = a.max_tokens
            && !(64..=128_000).contains(&m)
        {
            return Err("max_tokens 参数必须在 64 至 128000 之间".into());
        }
        if let Some(h) = a.history_limit
            && !(1..=100).contains(&h)
        {
            return Err("history_limit 参数必须在 1 至 100 之间".into());
        }
        if let Some(ref r) = a.reasoning_effort
            && !matches!(r.as_str(), "low" | "medium" | "high")
        {
            return Err("reasoning_effort 必须为 low、medium 或 high".into());
        }
        self.conn
            .execute(
                "UPDATE assistants SET name = ?1, system_prompt = ?2, temperature = ?3, max_tokens = ?4, history_limit = ?5, reasoning_effort = ?6, updated_at = ?7 WHERE id = ?8",
                (name, &a.system_prompt, a.temperature, a.max_tokens, a.history_limit, &a.reasoning_effort, now(), a.id),
            )
            .map_err(e)?;
        Ok(())
    }

    /// 删除助手及其全部对话与消息；默认助手不可删除。
    pub fn delete_assistant(&self, id: i64) -> DbResult<()> {
        let is_default: Option<bool> = self
            .conn
            .query_row(
                "SELECT is_default FROM assistants WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(e)?;
        if is_default == Some(true) {
            return Err("默认助手不能删除".into());
        }
        self.conn
            .execute("DELETE FROM assistants WHERE id = ?1", [id])
            .map_err(e)?;
        Ok(())
    }

    // ---------- 聊天分组 ----------

    pub fn default_conversation_group_id(&self, assistant_id: i64) -> DbResult<i64> {
        self.conn
            .query_row(
                "SELECT id FROM conversation_groups WHERE assistant_id = ?1 AND is_default = 1",
                [assistant_id],
                |r| r.get(0),
            )
            .map_err(e)
    }

    pub fn list_conversation_groups(&self, assistant_id: i64) -> DbResult<Vec<ConversationGroup>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, assistant_id, name, is_default, sort, collapsed, parent_id FROM conversation_groups
             WHERE assistant_id = ?1 ORDER BY is_default DESC, sort, id",
        ).map_err(e)?;
        stmt.query_map([assistant_id], |r| {
            Ok(ConversationGroup {
                id: r.get(0)?,
                assistant_id: r.get(1)?,
                name: r.get(2)?,
                is_default: r.get(3)?,
                sort: r.get(4)?,
                collapsed: r.get(5)?,
                parent_id: r.get(6)?,
            })
        })
        .map_err(e)?
        .collect::<Result<_, _>>()
        .map_err(e)
    }

    pub fn create_conversation_group(&self, assistant_id: i64, name: &str) -> DbResult<i64> {
        self.create_conversation_group_under(assistant_id, name, None)
    }

    pub fn create_conversation_group_under(
        &self,
        assistant_id: i64,
        name: &str,
        parent_id: Option<i64>,
    ) -> DbResult<i64> {
        let name = required_group_name(name)?;
        self.with_group_path(GroupTree::Chat(assistant_id), parent_id, None, || {
            self.conn.execute(
                "INSERT INTO conversation_groups (assistant_id, name, parent_id, sort, created_at, updated_at)
                 VALUES (?1, ?2, ?3, (SELECT MAX(sort) + 1 FROM conversation_groups WHERE assistant_id = ?1), ?4, ?4)",
                (assistant_id, name, parent_id, now()),
            ).map_err(e)?;
            Ok(self.conn.last_insert_rowid())
        })
    }

    pub fn move_conversation_group(
        &self,
        assistant_id: i64,
        id: i64,
        parent_id: Option<i64>,
    ) -> DbResult<()> {
        self.with_group_path(GroupTree::Chat(assistant_id), parent_id, Some(id), || {
            let (owner, is_default) = self.conversation_group_owner(id)?;
            if owner != assistant_id {
                return Err("当前助手下没有该分组".into());
            }
            if is_default {
                return Err("默认分组不能移动".into());
            }
            let count = self
                .conn
                .execute(
                    "UPDATE conversation_groups SET parent_id = ?1, updated_at = ?2 WHERE id = ?3",
                    (parent_id, now(), id),
                )
                .map_err(e)?;
            require_updated(count, "聊天分组不存在")
        })
    }

    pub fn rename_conversation_group(&self, id: i64, name: &str) -> DbResult<()> {
        let count = self
            .conn
            .execute(
                "UPDATE conversation_groups SET name = ?1, updated_at = ?2 WHERE id = ?3",
                (required_group_name(name)?, now(), id),
            )
            .map_err(e)?;
        require_updated(count, "聊天分组不存在")
    }

    pub fn set_conversation_group_collapsed(&self, id: i64, collapsed: bool) -> DbResult<()> {
        let count = self
            .conn
            .execute(
                "UPDATE conversation_groups SET collapsed = ?1, updated_at = ?2 WHERE id = ?3",
                (collapsed, now(), id),
            )
            .map_err(e)?;
        require_updated(count, "聊天分组不存在")
    }

    fn conversation_group_owner(&self, id: i64) -> DbResult<(i64, bool)> {
        self.conn
            .query_row(
                "SELECT assistant_id, is_default FROM conversation_groups WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(e)?
            .ok_or_else(|| "聊天分组不存在".into())
    }

    pub fn delete_conversation_group(&self, id: i64) -> DbResult<()> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        let (assistant_id, is_default) = self.conversation_group_owner(id)?;
        if is_default {
            return Err("默认分组不能删除".into());
        }
        self.require_leaf(GroupTree::Chat(assistant_id), id)?;
        let default = self.default_conversation_group_id(assistant_id)?;
        tx.execute(
            "UPDATE conversations SET group_id = ?1 WHERE group_id = ?2",
            [default, id],
        )
        .map_err(e)?;
        tx.execute("DELETE FROM conversation_groups WHERE id = ?1", [id])
            .map_err(e)?;
        tx.commit().map_err(e)
    }

    pub fn move_conversation_to_group(&self, conv_id: i64, group_id: i64) -> DbResult<()> {
        let (owner, _) = self.conversation_group_owner(group_id)?;
        let count = self
            .conn
            .execute(
                "UPDATE conversations SET group_id = ?1 WHERE id = ?2 AND assistant_id = ?3",
                [group_id, conv_id, owner],
            )
            .map_err(e)?;
        require_updated(count, "对话不存在或目标分组属于其他助手")
    }

    // ---------- 聊天对话 ----------

    const CONV_COLS: &'static str =
        "id, assistant_id, title, title_source, title_error, last_provider_id,
        last_model_id, updated_at, COALESCE(group_id, (SELECT id FROM conversation_groups
        WHERE assistant_id = conversations.assistant_id AND is_default = 1))";

    fn row_conversation(r: &rusqlite::Row) -> rusqlite::Result<Conversation> {
        Ok(Conversation {
            id: r.get(0)?,
            assistant_id: r.get(1)?,
            title: r.get(2)?,
            title_source: TitleSource::parse(&r.get::<_, String>(3)?),
            title_error: r.get(4)?,
            last_provider_id: r.get(5)?,
            last_model_id: r.get(6)?,
            updated_at: r.get(7)?,
            group_id: r.get(8)?,
        })
    }

    pub fn create_conversation(&self, assistant_id: i64) -> DbResult<Conversation> {
        self.create_conversation_in_group(assistant_id, None)
    }

    pub fn create_conversation_in_group(
        &self,
        assistant_id: i64,
        group_id: Option<i64>,
    ) -> DbResult<Conversation> {
        let group_id = match group_id {
            Some(id) => {
                if self.conversation_group_owner(id)?.0 != assistant_id {
                    return Err("目标分组属于其他助手".into());
                }
                id
            }
            None => self.default_conversation_group_id(assistant_id)?,
        };
        self.conn
            .execute(
                "INSERT INTO conversations (assistant_id, title, group_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)",
                (
                    assistant_id,
                    crate::title::DEFAULT_CONVERSATION_TITLE,
                    group_id,
                    now(),
                ),
            )
            .map_err(e)?;
        let id = self.conn.last_insert_rowid();
        self.get_conversation(id)?
            .ok_or_else(|| "新建对话后读取失败".to_string())
    }

    pub fn empty_conversation_in_group(
        &self,
        assistant_id: i64,
        group_id: i64,
    ) -> DbResult<Option<i64>> {
        self.conn
            .query_row(
                "SELECT id FROM conversations WHERE assistant_id = ?1 AND group_id = ?2
             AND NOT EXISTS (SELECT 1 FROM chat_messages WHERE conversation_id = conversations.id)
             ORDER BY updated_at DESC, id DESC LIMIT 1",
                [assistant_id, group_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(e)
    }

    /// 该助手的对话，最近更新在前。
    pub fn list_conversations(&self, assistant_id: i64) -> DbResult<Vec<Conversation>> {
        let sql = format!(
            "SELECT {} FROM conversations WHERE assistant_id = ?1 ORDER BY updated_at DESC, id DESC",
            Self::CONV_COLS
        );
        let mut stmt = self.conn.prepare(&sql).map_err(e)?;
        stmt.query_map([assistant_id], Self::row_conversation)
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)
    }

    pub fn get_conversation(&self, id: i64) -> DbResult<Option<Conversation>> {
        let sql = format!(
            "SELECT {} FROM conversations WHERE id = ?1",
            Self::CONV_COLS
        );
        self.conn
            .query_row(&sql, [id], Self::row_conversation)
            .optional()
            .map_err(e)
    }

    pub fn set_conversation_title(
        &self,
        id: i64,
        title: &str,
        source: TitleSource,
        error: Option<&str>,
    ) -> DbResult<()> {
        self.conn
            .execute(
                "UPDATE conversations SET title = ?1, title_source = ?2, title_error = ?3 WHERE id = ?4",
                (title, source.as_str(), error, id),
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn set_conversation_model(
        &self,
        id: i64,
        provider_id: i64,
        model_id: &str,
    ) -> DbResult<()> {
        self.conn
            .execute(
                "UPDATE conversations SET last_provider_id = ?1, last_model_id = ?2 WHERE id = ?3",
                (provider_id, model_id, id),
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn delete_conversation(&self, id: i64) -> DbResult<()> {
        self.conn
            .execute("DELETE FROM conversations WHERE id = ?1", [id])
            .map_err(e)?;
        Ok(())
    }

    /// 是否还没有任何消息（用于复用空对话）。
    pub fn conversation_is_empty(&self, id: i64) -> DbResult<bool> {
        let n: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM chat_messages WHERE conversation_id = ?1",
                [id],
                |r| r.get(0),
            )
            .map_err(e)?;
        Ok(n == 0)
    }

    fn touch_conversation(&self, id: i64, ts: &str) -> DbResult<()> {
        self.conn
            .execute(
                "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
                (ts, id),
            )
            .map_err(e)?;
        Ok(())
    }

    // ---------- 聊天消息 ----------

    /// 记录用户消息与本次发送的请求体（不含 Key）。
    pub fn add_chat_user(
        &self,
        conversation_id: i64,
        content: &str,
        provider_id: i64,
        model_id: &str,
        request_json: &str,
    ) -> DbResult<i64> {
        self.add_chat_user_with_attachments(
            conversation_id,
            content,
            provider_id,
            model_id,
            request_json,
            &[],
        )
    }

    fn insert_chat_attachments(
        tx: &rusqlite::Transaction<'_>,
        msg_id: i64,
        attachments: &[NewAttachment],
        ts: &str,
    ) -> DbResult<()> {
        for att in attachments {
            tx.execute(
                "INSERT INTO chat_attachments (message_id, kind, filename, mime_type, local_path, size_bytes, width, height, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                (
                    msg_id,
                    att.kind.as_str(),
                    &att.filename,
                    &att.mime_type,
                    &att.local_path,
                    att.size_bytes as i64,
                    att.width,
                    att.height,
                    ts,
                ),
            )
            .map_err(e)?;
        }
        Ok(())
    }

    /// 记录用户消息与附件及请求体（原子事务）。
    pub fn add_chat_user_with_attachments(
        &self,
        conversation_id: i64,
        content: &str,
        provider_id: i64,
        model_id: &str,
        request_json: &str,
        attachments: &[NewAttachment],
    ) -> DbResult<i64> {
        let ts = now();
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        tx.execute(
            "INSERT INTO chat_messages (conversation_id, role, content, provider_id, model_id, request_json, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            (
                conversation_id,
                role_str(Role::User),
                content,
                provider_id,
                model_id,
                request_json,
                status_str(Status::Success),
                &ts,
            ),
        )
        .map_err(e)?;
        let msg_id = tx.last_insert_rowid();

        Self::insert_chat_attachments(&tx, msg_id, attachments, &ts)?;

        tx.execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            (&ts, conversation_id),
        )
        .map_err(e)?;

        tx.commit().map_err(e)?;
        Ok(msg_id)
    }

    pub fn add_chat_pending(&self, conversation_id: i64) -> DbResult<i64> {
        let ts = now();
        let parent = self.conn.query_row(
            "SELECT id,role,provider_id,model_id FROM chat_messages WHERE conversation_id=?1 ORDER BY id DESC LIMIT 1",
            [conversation_id],|r| Ok((r.get::<_,i64>(0)?, r.get::<_,String>(1)?, r.get::<_,Option<i64>>(2)?, r.get::<_,Option<String>>(3)?))
        ).optional().map_err(e)?.filter(|r| r.1 == "user");
        let body = chat_reply_body(parent.as_ref().map(|r| r.0), None);
        self.conn.execute(
            "INSERT INTO chat_messages (conversation_id, role, content, status, created_at, provider_id, model_id, response_body)
             VALUES (?1, ?2, '', ?3, ?4, ?5, ?6, ?7)",
            (conversation_id, role_str(Role::Assistant), status_str(Status::Pending), &ts,
             parent.as_ref().and_then(|r|r.2), parent.and_then(|r|r.3),body)
        ).map_err(e)?;
        let id = self.conn.last_insert_rowid();
        self.touch_conversation(conversation_id, &ts)?;
        Ok(id)
    }

    pub fn finish_chat(
        &self,
        id: i64,
        status: Status,
        content: &str,
        http_status: Option<u16>,
        error: Option<&str>,
    ) -> DbResult<()> {
        self.finish_chat_ex(
            id,
            status,
            content,
            http_status,
            error,
            "",
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish_chat_ex(
        &self,
        id: i64,
        status: Status,
        content: &str,
        http_status: Option<u16>,
        error: Option<&str>,
        thinking: &str,
        response_body: Option<&str>,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
    ) -> DbResult<()> {
        let current: Option<String> = self
            .conn
            .query_row(
                "SELECT response_body FROM chat_messages WHERE id=?1 AND role='assistant'",
                [id],
                |r| r.get(0),
            )
            .map_err(e)?;
        let stored =
            stored_reply(current.as_deref()).map(|r| chat_reply_body(r.reply_to, response_body));
        let response_body = stored.as_deref().or(response_body);
        self.conn
            .execute(
                "UPDATE chat_messages
                 SET status = ?1, content = ?2, http_status = ?3, error = ?4,
                     thinking = ?5, response_body = ?6, input_tokens = ?7, output_tokens = ?8
                 WHERE id = ?9",
                (
                    status_str(status),
                    content,
                    http_status,
                    error,
                    thinking,
                    response_body,
                    input_tokens.map(|v| v as i64),
                    output_tokens.map(|v| v as i64),
                    id,
                ),
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn delete_chat_message(&self, message_id: i64) -> DbResult<()> {
        self.conn
            .execute("DELETE FROM chat_messages WHERE id = ?1", [message_id])
            .map_err(e)?;
        Ok(())
    }

    pub fn update_chat_user_request(
        &self,
        user_message_id: i64,
        provider_id: i64,
        model_id: &str,
        request_json: &str,
    ) -> DbResult<()> {
        self.conn
            .execute(
                "UPDATE chat_messages SET provider_id = ?1, model_id = ?2, request_json = ?3 WHERE id = ?4",
                (provider_id, model_id, request_json, user_message_id),
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn delete_chat_messages_from(
        &self,
        conversation_id: i64,
        from_id_inclusive: i64,
    ) -> DbResult<()> {
        self.conn
            .execute(
                "DELETE FROM chat_messages WHERE conversation_id = ?1 AND id >= ?2",
                (conversation_id, from_id_inclusive),
            )
            .map_err(e)?;
        self.touch_conversation(conversation_id, &now())?;
        Ok(())
    }

    /// 在短事务中验证待覆盖的版本；网络请求和临时预览均不占用写锁。
    pub(crate) fn commit_chat_retry(
        &self,
        original: &[ChatMessage],
        target: &ChatMessage,
        provider_id: i64,
        model: &str,
        edited_attachments: Option<&[NewAttachment]>,
        reply: &crate::api::ChatOutcome,
    ) -> DbResult<()> {
        let cid = target.conversation_id;
        let request = target.request_json.as_deref().ok_or("缺少重试请求")?;
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        if self.list_chat_messages(cid)? != original {
            return Err("对话已变化，本次重试未覆盖历史".into());
        }
        self.write_chat_edit(cid, target.id, &target.content, provider_id, model, request)?;
        if let Some(attachments) = edited_attachments {
            tx.execute(
                "DELETE FROM chat_attachments WHERE message_id = ?1",
                [target.id],
            )
            .map_err(e)?;
            Self::insert_chat_attachments(&tx, target.id, attachments, &now())?;
        }
        self.set_conversation_model(cid, provider_id, model)?;
        let id = self.add_chat_pending(cid)?;
        self.finish_chat_ex(
            id,
            Status::Success,
            &reply.text,
            reply.http_status,
            None,
            &reply.thinking,
            None,
            reply.input_tokens,
            reply.output_tokens,
        )?;
        tx.commit().map_err(e)
    }

    pub fn edit_chat_user_and_truncate(
        &self,
        conversation_id: i64,
        user_message_id: i64,
        new_content: &str,
        provider_id: i64,
        model_id: &str,
        request_json: &str,
    ) -> DbResult<()> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        self.write_chat_edit(
            conversation_id,
            user_message_id,
            new_content,
            provider_id,
            model_id,
            request_json,
        )?;
        tx.commit().map_err(e)
    }

    fn write_chat_edit(
        &self,
        conversation_id: i64,
        user_message_id: i64,
        new_content: &str,
        provider_id: i64,
        model_id: &str,
        request_json: &str,
    ) -> DbResult<()> {
        let ts = now();
        let tx = &self.conn;
        let role: Option<String> = tx
            .query_row(
                "SELECT role FROM chat_messages WHERE id = ?1 AND conversation_id = ?2",
                (user_message_id, conversation_id),
                |r| r.get(0),
            )
            .optional()
            .map_err(e)?;
        match role.as_deref() {
            Some("user") => {}
            Some(_) => return Err("只能编辑用户消息".into()),
            None => return Err("消息不存在或不归属该对话".into()),
        }
        tx.execute(
            "UPDATE chat_messages
             SET content = ?1, provider_id = ?2, model_id = ?3, request_json = ?4
             WHERE id = ?5",
            (
                new_content,
                provider_id,
                model_id,
                request_json,
                user_message_id,
            ),
        )
        .map_err(e)?;
        tx.execute(
            "DELETE FROM chat_messages WHERE conversation_id = ?1 AND id > ?2",
            (conversation_id, user_message_id),
        )
        .map_err(e)?;
        tx.execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            (&ts, conversation_id),
        )
        .map_err(e)?;
        Ok(())
    }

    pub fn list_chat_messages(&self, conversation_id: i64) -> DbResult<Vec<ChatMessage>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, conversation_id, role, content, model_id, request_json, status, http_status, error,
                        thinking, response_body, input_tokens, output_tokens, created_at, provider_id
                 FROM chat_messages WHERE conversation_id = ?1 ORDER BY id",
            )
            .map_err(e)?;
        let mut messages = stmt
            .query_map([conversation_id], |r| {
                Ok(ChatMessage {
                    id: r.get(0)?,
                    conversation_id: r.get(1)?,
                    provider_id: r.get(14)?,
                    reply_to: None,
                    role: parse_role(&r.get::<_, String>(2)?),
                    content: r.get(3)?,
                    model_id: r.get(4)?,
                    request_json: r.get(5)?,
                    status: parse_status(&r.get::<_, String>(6)?),
                    http_status: r.get(7)?,
                    error: r.get(8)?,
                    thinking: r.get(9)?,
                    response_body: r.get(10)?,
                    input_tokens: r.get::<_, Option<i64>>(11)?.map(|v| v as u64),
                    output_tokens: r.get::<_, Option<i64>>(12)?.map(|v| v as u64),
                    created_at: r.get(13)?,
                    attachments: Vec::new(),
                })
            })
            .map_err(e)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(e)?;

        if messages.is_empty() {
            return Ok(messages);
        }

        let mut previous_user = None;
        for m in &mut messages {
            if m.role == Role::User {
                previous_user = Some(m.id);
                continue;
            }
            let prev = previous_user.take();
            if let Some(stored) = stored_reply(m.response_body.as_deref()) {
                m.reply_to = stored.reply_to.filter(|id| Some(*id) == prev);
                m.response_body = stored.body;
            } else {
                // 旧库只接受相邻且 ID 连续的问答；删除造成的间隙不可跨越。
                m.reply_to = prev.filter(|id| id.checked_add(1) == Some(m.id));
            }
        }

        let mut att_stmt = self
            .conn
            .prepare(
                "SELECT a.id, a.message_id, a.kind, a.filename, a.mime_type, a.local_path, a.size_bytes, a.width, a.height
                 FROM chat_attachments a
                 JOIN chat_messages m ON m.id = a.message_id
                 WHERE m.conversation_id = ?1
                 ORDER BY a.id ASC",
            )
            .map_err(e)?;

        let attachments = att_stmt
            .query_map([conversation_id], |r| {
                Ok(ChatAttachment {
                    id: r.get(0)?,
                    message_id: r.get(1)?,
                    kind: AttachmentKind::parse(&r.get::<_, String>(2)?),
                    filename: r.get(3)?,
                    mime_type: r.get(4)?,
                    local_path: r.get(5)?,
                    size_bytes: r.get::<_, i64>(6)? as u64,
                    width: r.get(7)?,
                    height: r.get(8)?,
                })
            })
            .map_err(e)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(e)?;

        use std::collections::HashMap;
        let mut map: HashMap<i64, Vec<ChatAttachment>> = HashMap::new();
        for att in attachments {
            map.entry(att.message_id).or_default().push(att);
        }

        for msg in &mut messages {
            if let Some(atts) = map.remove(&msg.id) {
                msg.attachments = atts;
            }
        }

        Ok(messages)
    }

    /// 搜索标题、消息正文及生图说明，通配符按原文匹配。
    pub fn search(&self, query: &str, limit: usize) -> DbResult<Vec<SearchHit>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let escaped = q
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        let max_hits = limit.clamp(1, 50);

        let mut hits = Vec::new();
        let mut topic_stmt = self
            .conn
            .prepare(
                "SELECT t.id, t.title, t.updated_at,
                        (SELECT CASE WHEN m.content LIKE ?1 ESCAPE '\\'
                                     THEN m.content ELSE m.assistant_text END
                         FROM messages m
                         WHERE m.topic_id = t.id AND (m.content LIKE ?1 ESCAPE '\\'
                             OR m.assistant_text LIKE ?1 ESCAPE '\\')
                         ORDER BY m.id DESC LIMIT 1) AS matched_msg
                 FROM topics t
                 WHERE t.title LIKE ?1 ESCAPE '\\'
                    OR EXISTS (SELECT 1 FROM messages m WHERE m.topic_id = t.id
                               AND (m.content LIKE ?1 ESCAPE '\\' OR m.assistant_text LIKE ?1 ESCAPE '\\'))
                 ORDER BY t.updated_at DESC, t.id DESC
                 LIMIT ?2",
            )
            .map_err(e)?;
        let topic_rows = topic_stmt
            .query_map((&pattern, max_hits as i64), |r| {
                let id: i64 = r.get(0)?;
                let title: String = r.get(1)?;
                let updated_at: String = r.get(2)?;
                let matched_msg: Option<String> = r.get(3)?;
                let snippet = make_snippet(matched_msg.as_deref().unwrap_or(&title), q);
                Ok(SearchHit {
                    kind: SearchKind::Topic,
                    id,
                    assistant_id: None,
                    title,
                    snippet,
                    updated_at,
                })
            })
            .map_err(e)?;
        for row in topic_rows {
            hits.push(row.map_err(e)?);
        }

        let mut conv_stmt = self
            .conn
            .prepare(
                "SELECT c.id, c.assistant_id, c.title, c.updated_at,
                        (SELECT cm.content FROM chat_messages cm
                         WHERE cm.conversation_id = c.id AND cm.content LIKE ?1 ESCAPE '\\'
                         ORDER BY cm.id DESC LIMIT 1) AS matched_msg
                 FROM conversations c
                 WHERE c.title LIKE ?1 ESCAPE '\\'
                    OR EXISTS (SELECT 1 FROM chat_messages cm WHERE cm.conversation_id = c.id AND cm.content LIKE ?1 ESCAPE '\\')
                 ORDER BY c.updated_at DESC, c.id DESC
                 LIMIT ?2",
            )
            .map_err(e)?;
        let conv_rows = conv_stmt
            .query_map((&pattern, max_hits as i64), |r| {
                let id: i64 = r.get(0)?;
                let assistant_id: i64 = r.get(1)?;
                let title: String = r.get(2)?;
                let updated_at: String = r.get(3)?;
                let matched_msg: Option<String> = r.get(4)?;
                let snippet = make_snippet(matched_msg.as_deref().unwrap_or(&title), q);
                Ok(SearchHit {
                    kind: SearchKind::Conversation,
                    id,
                    assistant_id: Some(assistant_id),
                    title,
                    snippet,
                    updated_at,
                })
            })
            .map_err(e)?;
        for row in conv_rows {
            hits.push(row.map_err(e)?);
        }

        hits.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)));
        hits.truncate(max_hits);
        Ok(hits)
    }
}

fn make_snippet(text: &str, query: &str) -> String {
    const LIMIT: usize = 80;
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let needle = query.split_whitespace().collect::<Vec<_>>().join(" ");
    // SQLite LIKE 的默认大小写折叠仅限 ASCII；按字符取上下文，不截断 UTF-8。
    let pos = single
        .to_ascii_lowercase()
        .find(&needle.to_ascii_lowercase())
        .unwrap_or(0);
    let context = LIMIT.saturating_sub(needle.chars().count()).min(8);
    let skip = single[..pos].chars().count().saturating_sub(context);
    let mut chars = single.chars().skip(skip);
    let mut out = String::new();
    if skip > 0 {
        out.push('…');
    }
    out.extend(chars.by_ref().take(LIMIT));
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// 助手名称必填，去掉首尾空白。
fn required_assistant_name(name: &str) -> DbResult<&str> {
    let name = name.trim();
    if name.is_empty() {
        Err("请填写助手名称".into())
    } else {
        Ok(name)
    }
}

/// 字号限制在 12–18。
pub fn clamp_font_size(size: u8) -> u8 {
    size.clamp(UI_FONT_SIZE_MIN, UI_FONT_SIZE_MAX)
}
