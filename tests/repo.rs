use imageclient::db::*;
use imageclient::title::{DEFAULT_TITLE_PROMPT, TitleSource};

const KEY: &str = "sk-test-SECRET-123";

fn fresh() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sub").join("imageclient.db");
    (dir, path)
}

// AC-001, AC-002, AC-003
#[test]
fn providers_roundtrip_across_reopen() {
    let (_d, path) = fresh();
    {
        let (db, bak) = Db::open(&path).unwrap();
        assert!(bak.is_none());
        let a = db
            .add_provider("A", "https://a/v1", KEY, ProviderKind::OpenAI)
            .unwrap();
        let b = db
            .add_provider("B", "https://b/v1/", "k2", ProviderKind::OpenAI)
            .unwrap();
        let mut pb = db
            .list_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.id == b)
            .unwrap();
        assert!(pb.enabled, "new provider enabled by default");
        pb.enabled = false;
        pb.name = "B2".into();
        db.update_provider(&pb).unwrap();
        db.set_provider_models(a, &["m1".into(), "m2".into()])
            .unwrap();
        db.set_provider_models(a, &["m2".into()]).unwrap();
    }
    let (db, _) = Db::open(&path).unwrap();
    let ps = db.list_providers().unwrap();
    assert_eq!(ps.len(), 2);
    assert_eq!(ps[0].name, "A");
    assert_eq!(ps[0].api_key, KEY);
    assert_eq!(ps[1].name, "B2");
    assert!(!ps[1].enabled);
    assert_eq!(db.provider_models(ps[0].id).unwrap(), vec!["m2"]);
}

// AC-001：供应商名称必填
#[test]
fn provider_name_required() {
    let (_d, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    assert!(
        db.add_provider("   ", "https://a", KEY, ProviderKind::OpenAI)
            .unwrap_err()
            .contains("名称")
    );
    let id = db
        .add_provider("  A  ", "https://a", KEY, ProviderKind::OpenAI)
        .unwrap();
    let mut p = db.list_providers().unwrap().remove(0);
    assert_eq!(p.name, "A", "name is trimmed");
    p.name = "".into();
    assert!(db.update_provider(&p).unwrap_err().contains("名称"));
    assert_eq!(db.list_providers().unwrap()[0].name, "A");
    assert_eq!(db.list_providers().unwrap()[0].id, id);
}

// AC-012
#[cfg(unix)]
#[test]
fn db_file_is_0600() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, path) = fresh();
    let _ = Db::open(&path).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

// BN-007
#[test]
fn corrupt_db_is_backed_up_not_overwritten() {
    let (_d, path) = fresh();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"this is not sqlite at all, garbage garbage garbage").unwrap();
    let (db, bak) = Db::open(&path).unwrap();
    let bak = bak.expect("backup path returned");
    assert_eq!(bak.parent(), path.parent());
    assert!(
        bak.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("imageclient.db.bak.")
    );
    assert_eq!(
        std::fs::read(&bak).unwrap(),
        b"this is not sqlite at all, garbage garbage garbage"
    );
    assert!(db.list_providers().unwrap().is_empty());
}

#[test]
fn exclusive_lock_does_not_back_up_or_replace_the_database() {
    let (_dir, path) = fresh();
    {
        let (db, _) = Db::open(&path).unwrap();
        db.add_provider("keep", "", "", ProviderKind::OpenAI)
            .unwrap();
    }
    let original = std::fs::read(&path).unwrap();
    let owner = rusqlite::Connection::open(&path).unwrap();
    owner.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let err = Db::open(&path)
        .err()
        .expect("locked database must fail to open");
    assert!(err.contains("locked") || err.contains("busy"), "{err}");
    assert!(std::fs::read(&path).unwrap() == original);
    assert!(
        std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .all(|entry| {
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains(".bak.")
            })
    );
    owner.execute_batch("ROLLBACK").unwrap();
    let (db, backup) = Db::open(&path).unwrap();
    assert!(backup.is_none());
    assert_eq!(db.list_providers().unwrap()[0].name, "keep");
}

#[test]
fn quick_check_failure_backs_up_the_original_database() {
    let (_dir, path) = fresh();
    drop(Db::open(&path).unwrap());
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE invalid (n INTEGER CHECK (n > 0));
         PRAGMA ignore_check_constraints = ON;
         INSERT INTO invalid VALUES (-1);",
        )
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    let (db, backup) = Db::open(&path).unwrap();
    assert!(std::fs::read(backup.unwrap()).unwrap() == original);
    assert!(db.list_providers().unwrap().is_empty());
}

// AC-004, AC-015
#[test]
fn settings_defaults_and_roundtrip() {
    let (_d, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let s = db.load_settings().unwrap();
    assert_eq!(s.image_dir, DEFAULT_IMAGE_DIR);
    assert_eq!(s.title_provider_id, None);
    assert_eq!(s.title_prompt, DEFAULT_TITLE_PROMPT);
    assert_eq!(s.ui_font, None, "默认字体为“自动”");
    assert_eq!(s.ui_font_size, DEFAULT_UI_FONT_SIZE);
    let p = db
        .add_provider("T", "https://t", KEY, ProviderKind::OpenAI)
        .unwrap();
    let new = Settings {
        image_dir: "/tmp/x".into(),
        title_provider_id: Some(p),
        title_model_id: "gpt-4o-mini".into(),
        title_prompt: "自定义 {prompt}".into(),
        ui_font: Some("PingFang SC".into()),
        ui_font_size: 16,
        ui_theme: imageclient::db::ThemePreference::Light,
        cmd_q_behavior: imageclient::db::CmdQBehavior::HideToTray,
    };
    db.save_settings(&new).unwrap();
    drop(db);
    let (db, _) = Db::open(&path).unwrap();
    assert_eq!(db.load_settings().unwrap(), new);

    // 删除被引用的供应商 → 标题供应商设置清空
    db.delete_provider(p).unwrap();
    assert_eq!(db.load_settings().unwrap().title_provider_id, None);

    // BN-013：字号超出 12–18 时钳制；字体可恢复为“自动”
    for (stored, expect) in [(30u8, UI_FONT_SIZE_MAX), (5, UI_FONT_SIZE_MIN)] {
        let s = Settings {
            ui_font: None,
            ui_font_size: stored,
            ..new.clone()
        };
        db.save_settings(&s).unwrap();
        let loaded = db.load_settings().unwrap();
        assert_eq!(loaded.ui_font_size, expect);
        assert_eq!(loaded.ui_font, None);
    }
}

// AC-005, AC-013, AC-014, BN-001, Q-1
#[test]
fn topics_messages_roundtrip() {
    let (_d, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let pid = db
        .add_provider("A", "https://a", KEY, ProviderKind::OpenAI)
        .unwrap();
    let t = db.create_topic().unwrap();
    assert_eq!(t.title, "新话题");
    assert_eq!(t.title_source, TitleSource::Default);

    let sent = SentRequest {
        provider_id: pid,
        model_id: "m".into(),
        size: "1024x1024".into(),
        request_json: r#"{"model":"m","prompt":"猫","n":1}"#.into(),
    };
    let u = db.add_user_message(t.id, "猫", &sent).unwrap();
    let a = db.add_pending_assistant(t.id, u).unwrap();
    let a2 = db.add_pending_assistant(t.id, u).unwrap();
    db.finish_assistant(
        a,
        &AssistantResult {
            status: Status::Success,
            http_status: Some(200),
            response_body: Some(r#"{"data":[{"b64_json":"<base64 10 bytes -> /p.png>"}]}"#.into()),
            error: None,
            failures: vec!["下载失败：HTTP 404".into()],
            images: vec![ImageRecord {
                local_path: "/p.png".into(),
                format: "PNG".into(),
                width: Some(2),
                height: Some(3),
                source_field: "b64_json".into(),
                origin: None,
            }],
        },
    )
    .unwrap();
    db.set_topic_title(t.id, "橘猫", TitleSource::Generated, None)
        .unwrap();
    db.set_topic_selection(t.id, pid, "m", "2048x2048").unwrap();
    drop(db);

    // 模拟重启
    let (db, _) = Db::open(&path).unwrap();
    assert_eq!(db.mark_pending_interrupted().unwrap(), 1);
    let topic = db.get_topic(t.id).unwrap().unwrap();
    assert_eq!(topic.title, "橘猫");
    assert_eq!(topic.title_source, TitleSource::Generated);
    assert_eq!(topic.last_size.as_deref(), Some("2048x2048"));

    let msgs = db.list_messages(t.id).unwrap();
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[0].role, Role::User);
    assert_eq!(msgs[0].content, "猫");
    assert_eq!(
        msgs[0].request_json.as_deref(),
        Some(sent.request_json.as_str())
    );
    assert_eq!(msgs[0].model_id.as_deref(), Some("m"));
    assert_eq!(msgs[1].status, Status::Success);
    assert_eq!(msgs[1].parent_id, Some(u));
    assert_eq!(msgs[1].http_status, Some(200));
    assert_eq!(msgs[1].images.len(), 1);
    assert_eq!(msgs[1].images[0].width, Some(2));
    assert_eq!(msgs[1].failures, vec!["下载失败：HTTP 404"]);
    assert_eq!(msgs[2].id, a2);
    assert_eq!(msgs[2].status, Status::Interrupted);

    // BN-001：Key 只存在于 providers 表
    for m in &msgs {
        assert!(!format!("{m:?}").contains(KEY));
    }

    db.delete_topic(t.id).unwrap();
    assert!(db.get_topic(t.id).unwrap().is_none());
    assert!(db.list_messages(t.id).unwrap().is_empty());
}

#[test]
fn topics_listed_newest_first() {
    let (_d, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let t1 = db.create_topic().unwrap();
    let t2 = db.create_topic().unwrap();
    let ids: Vec<i64> = db.list_topics().unwrap().iter().map(|t| t.id).collect();
    assert_eq!(ids, vec![t2.id, t1.id]);
}

// ---------- assistant-chat ----------

/// v1 时期的完整建表语句（冻结的历史 schema，用于迁移测试）。
const SCHEMA_V1: &str = r#"
CREATE TABLE providers (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, base_url TEXT NOT NULL, api_key TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1, sort INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE TABLE provider_models (id INTEGER PRIMARY KEY AUTOINCREMENT, provider_id INTEGER NOT NULL REFERENCES providers(id) ON DELETE CASCADE, model_id TEXT NOT NULL, created_at TEXT NOT NULL, UNIQUE(provider_id, model_id));
CREATE TABLE preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE topics (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, title_source TEXT NOT NULL DEFAULT 'default', title_error TEXT, last_provider_id INTEGER, last_model_id TEXT, last_size TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, topic_id INTEGER NOT NULL REFERENCES topics(id) ON DELETE CASCADE, parent_id INTEGER, role TEXT NOT NULL, content TEXT NOT NULL, provider_id INTEGER, model_id TEXT, size TEXT, request_json TEXT, status TEXT NOT NULL, http_status INTEGER, response_body TEXT, error TEXT, failures TEXT, created_at TEXT NOT NULL);
CREATE INDEX idx_messages_topic ON messages(topic_id, id);
CREATE TABLE message_images (id INTEGER PRIMARY KEY AUTOINCREMENT, message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE, local_path TEXT NOT NULL, format TEXT NOT NULL, width INTEGER, height INTEGER, source TEXT NOT NULL, origin TEXT, created_at TEXT NOT NULL);
CREATE INDEX idx_images_message ON message_images(message_id);
"#;

// assistant-chat AC-002, AC-004, BN-005：v1 库迁移后数据保留，供应商类型为 OpenAI，存在 default 助手
#[test]
fn migrate_v1_to_v2_keeps_data_and_defaults_kind() {
    let (_d, path) = fresh();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(SCHEMA_V1).unwrap();
        c.execute_batch(
            "INSERT INTO providers (name, base_url, api_key, created_at, updated_at) VALUES ('旧网关', 'https://old', 'k', 't', 't');
             INSERT INTO topics (title, created_at, updated_at) VALUES ('旧话题', 't', 't');
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let (db, _) = Db::open(&path).unwrap();
    let ps = db.list_providers().unwrap();
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].name, "旧网关");
    assert_eq!(ps[0].api_key, "k");
    assert_eq!(ps[0].kind, ProviderKind::OpenAI);
    assert_eq!(db.list_topics().unwrap()[0].title, "旧话题");
    let assistants = db.list_assistants().unwrap();
    assert_eq!(assistants.len(), 1);
    assert_eq!(assistants[0].name, "default");
    assert_eq!(assistants[0].system_prompt, "");
    assert!(assistants[0].is_default);
    assert_eq!(
        db.list_topics().unwrap()[0].group_id,
        db.default_topic_group_id().unwrap()
    );
    assert!(db.list_conversation_groups(assistants[0].id).unwrap()[0].is_default);
}

// assistant-chat AC-002
#[test]
fn provider_kind_roundtrip() {
    let (_d, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let id = db
        .add_provider("C", "https://c", KEY, ProviderKind::Anthropic)
        .unwrap();
    assert_eq!(
        db.list_providers().unwrap()[0].kind,
        ProviderKind::Anthropic
    );
    let mut p = db.list_providers().unwrap().remove(0);
    p.kind = ProviderKind::OpenAI;
    db.update_provider(&p).unwrap();
    drop(db);
    let (db, _) = Db::open(&path).unwrap();
    let p = db
        .list_providers()
        .unwrap()
        .into_iter()
        .find(|p| p.id == id)
        .unwrap();
    assert_eq!(p.kind, ProviderKind::OpenAI);
}

// assistant-chat AC-004, BN-001
#[test]
fn default_assistant_exists_and_undeletable() {
    let (_d, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let def = db.list_assistants().unwrap().remove(0);
    assert!(def.is_default);
    assert!(db.delete_assistant(def.id).is_err(), "default 助手不能删除");
    assert_eq!(db.list_assistants().unwrap().len(), 1);

    let id = db.add_assistant("翻译", "你是翻译").unwrap();
    let mut a = db
        .list_assistants()
        .unwrap()
        .into_iter()
        .find(|a| a.id == id)
        .unwrap();
    assert!(!a.is_default);
    a.name = "翻译2".into();
    a.system_prompt = "translate".into();
    db.update_assistant(&a).unwrap();
    let a2 = db
        .list_assistants()
        .unwrap()
        .into_iter()
        .find(|a| a.id == id)
        .unwrap();
    assert_eq!(
        (a2.name.as_str(), a2.system_prompt.as_str()),
        ("翻译2", "translate")
    );
    assert!(db.add_assistant("  ", "").is_err(), "名称必填");
    // 重开不重复插入 default
    drop(db);
    let (db, _) = Db::open(&path).unwrap();
    assert_eq!(
        db.list_assistants()
            .unwrap()
            .iter()
            .filter(|a| a.is_default)
            .count(),
        1
    );
}

// assistant-chat AC-009, AC-012
#[test]
fn conversations_messages_and_cascade() {
    let (_d, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let pid = db
        .add_provider("A", "https://a", KEY, ProviderKind::OpenAI)
        .unwrap();
    let aid = db.add_assistant("助手", "sys").unwrap();
    let c = db.create_conversation(aid).unwrap();
    assert_eq!(c.assistant_id, aid);
    assert_eq!(c.title_source, TitleSource::Default);
    let u = db
        .add_chat_user(c.id, "你好", pid, "m", r#"{"model":"m"}"#)
        .unwrap();
    let a = db.add_chat_pending(c.id).unwrap();
    let a2 = db.add_chat_pending(c.id).unwrap();
    db.finish_chat(a, Status::Success, "你好呀", Some(200), None)
        .unwrap();
    db.set_conversation_model(c.id, pid, "m").unwrap();
    db.set_conversation_title(c.id, "问候", TitleSource::Generated, None)
        .unwrap();
    drop(db);

    let (db, _) = Db::open(&path).unwrap();
    assert!(db.mark_pending_interrupted().unwrap() >= 1);
    let conv = db.get_conversation(c.id).unwrap().unwrap();
    assert_eq!(conv.title, "问候");
    assert_eq!(conv.last_model_id.as_deref(), Some("m"));
    let msgs = db.list_chat_messages(c.id).unwrap();
    assert_eq!(msgs.len(), 3);
    assert_eq!(
        (msgs[0].id, msgs[0].role, msgs[0].content.as_str()),
        (u, Role::User, "你好")
    );
    assert_eq!(msgs[0].request_json.as_deref(), Some(r#"{"model":"m"}"#));
    assert_eq!(
        (msgs[1].status, msgs[1].content.as_str()),
        (Status::Success, "你好呀")
    );
    assert_eq!((msgs[2].id, msgs[2].status), (a2, Status::Interrupted));
    assert_eq!(db.list_conversations(aid).unwrap().len(), 1);

    db.delete_assistant(aid).unwrap();
    assert!(
        db.get_conversation(c.id).unwrap().is_none(),
        "删除助手级联删除对话"
    );
    assert!(db.list_chat_messages(c.id).unwrap().is_empty());
}

// gpui-migration-and-groups AC-003 / BN-004。冻结 v2 增量，独立于当前迁移实现。
const SCHEMA_V2: &str = r#"
ALTER TABLE providers ADD COLUMN kind TEXT NOT NULL DEFAULT 'openai';
CREATE TABLE assistants (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, system_prompt TEXT NOT NULL DEFAULT '', is_default INTEGER NOT NULL DEFAULT 0, sort INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE TABLE conversations (id INTEGER PRIMARY KEY AUTOINCREMENT, assistant_id INTEGER NOT NULL REFERENCES assistants(id) ON DELETE CASCADE, title TEXT NOT NULL, title_source TEXT NOT NULL DEFAULT 'default', title_error TEXT, last_provider_id INTEGER, last_model_id TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX idx_conversations_assistant ON conversations(assistant_id, updated_at);
CREATE TABLE chat_messages (id INTEGER PRIMARY KEY AUTOINCREMENT, conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, role TEXT NOT NULL, content TEXT NOT NULL, provider_id INTEGER, model_id TEXT, request_json TEXT, status TEXT NOT NULL, http_status INTEGER, error TEXT, created_at TEXT NOT NULL);
CREATE INDEX idx_chat_messages_conversation ON chat_messages(conversation_id, id);
PRAGMA user_version = 2;
"#;

fn seed_v2(path: &std::path::Path) -> rusqlite::Connection {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute_batch(SCHEMA_V1).unwrap();
    c.execute_batch(SCHEMA_V2).unwrap();
    c.execute_batch(
        "INSERT INTO providers VALUES (2,'网关','http://localhost','fixture',1,7,'a','b','anthropic');
         INSERT INTO provider_models VALUES (3,2,'m','a');
         INSERT INTO preferences VALUES ('ui_font_size','16');
         INSERT INTO assistants VALUES (4,'default','系统',1,0,'a','b'),(9,'翻译','翻译提示',0,1,'a','b');
         INSERT INTO topics VALUES (7,'猫','manual',NULL,2,'m','512x512','a','b'),
                                   (8,'海','default',NULL,NULL,NULL,NULL,'a','c');
         INSERT INTO messages VALUES (5,7,NULL,'user','猫',2,'m','512x512','{}','success',NULL,NULL,NULL,NULL,'a'),
                                     (6,7,5,'assistant','',NULL,NULL,NULL,NULL,'success',200,'{}',NULL,'[]','b');
         INSERT INTO message_images VALUES (8,6,'cat.png','png',2,3,'b64_json',NULL,'a');
         INSERT INTO conversations VALUES (10,4,'问候','manual',NULL,2,'m','a','b'),
                                          (11,9,'翻译','default',NULL,NULL,NULL,'b','c');
         INSERT INTO chat_messages VALUES (12,10,'user','早',2,'m','{}','success',NULL,NULL,'a'),
                                          (13,10,'assistant','早上好',NULL,NULL,NULL,'success',200,NULL,'b'),
                                          (14,11,'user','译文',2,'m','{}','success',NULL,NULL,'c');",
    ).unwrap();
    c
}

/// 按表、主键、旧列逐值比较，包括 Db 查询未暴露的字段。
fn legacy_data(c: &rusqlite::Connection) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
    [
        "providers",
        "provider_models",
        "preferences",
        "assistants",
        "topics",
        "messages",
        "message_images",
        "conversations",
        "chat_messages",
    ]
    .into_iter()
    .map(|table| {
        let mut stmt = c
            .prepare(&format!("SELECT * FROM {table} ORDER BY 1"))
            .unwrap();
        let n = stmt
            .column_names()
            .take_while(|&name| !matches!(name, "group_id" | "temperature" | "mode" | "thinking"))
            .count();
        stmt.query_map([], |r| {
            (0..n).map(|i| r.get(i)).collect::<rusqlite::Result<_>>()
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    })
    .collect()
}

#[test]
fn migrate_v2_to_v4_preserves_all_rows_and_assigns_defaults_once() {
    let (_dir, path) = fresh();
    let before = legacy_data(&seed_v2(&path));
    for _ in 0..2 {
        let (db, backup) = Db::open(&path).unwrap();
        assert!(backup.is_none());
        let c = rusqlite::Connection::open(&path).unwrap();
        assert_eq!(
            c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            5
        );
        assert_eq!(legacy_data(&c), before);
        assert_eq!(
            db.list_messages(7).unwrap()[1].images[0].local_path,
            "cat.png"
        );
        assert_eq!(db.list_chat_messages(10).unwrap()[1].content, "早上好");
        assert_eq!(db.list_chat_messages(11).unwrap()[0].content, "译文");
        for (table, count) in [("topic_groups", 1), ("conversation_groups", 2)] {
            let sql = format!(
                "SELECT count(*) FROM {table} WHERE name='default' AND is_default=1 AND sort=0 AND collapsed=0"
            );
            assert_eq!(
                c.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap(),
                count
            );
        }
        // 直接核对物理外键，避免查询时的 NULL 兜底掩盖漏迁记录。
        for sql in [
            "SELECT count(*) FROM topics t JOIN topic_groups g ON t.group_id=g.id AND g.is_default=1",
            "SELECT count(*) FROM conversations c JOIN conversation_groups g ON c.group_id=g.id AND g.assistant_id=c.assistant_id AND g.is_default=1",
        ] {
            assert_eq!(c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(), 2);
        }
        assert!(
            !c.prepare("PRAGMA foreign_key_check")
                .unwrap()
                .exists([])
                .unwrap()
        );
    }
}

#[test]
fn failed_v3_migration_rolls_back_without_replacing_v2_database() {
    let (_dir, path) = fresh();
    let c = seed_v2(&path);
    let before = legacy_data(&c);
    c.execute_batch("CREATE INDEX idx_conversations_group ON conversations(id)")
        .unwrap();
    drop(c);
    assert!(
        Db::open(&path).is_err(),
        "迁移冲突必须报告错误，不能将旧库当成损坏库重建"
    );
    let c = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert!(c.prepare("SELECT * FROM topic_groups").is_err());
    assert!(c.prepare("SELECT group_id FROM topics").is_err());
    assert_eq!(legacy_data(&c), before);
}

// gpui-migration-and-groups AC-003 / AC-004 / AC-005 / BN-003
#[test]
fn topic_groups_roundtrip_and_rehome_members_without_deleting_images() {
    let (_dir, path) = fresh();
    drop(seed_v2(&path));
    let (db, _) = Db::open(&path).unwrap();
    let default = db.default_topic_group_id().unwrap();
    let first = db.create_topic().unwrap();
    assert_eq!(first.group_id, default);
    let messages = db.list_messages(7).unwrap();
    assert_eq!(
        db.create_topic_group("  \n ").unwrap_err(),
        "请填写分组名称"
    );
    let group = db.create_topic_group("  画集  ").unwrap();
    assert_eq!(db.list_topic_groups().unwrap()[1].name, "画集");
    assert_eq!(
        db.rename_topic_group(group, " ").unwrap_err(),
        "请填写分组名称"
    );
    db.rename_topic_group(group, " 新画集 ").unwrap();
    db.set_topic_group_collapsed(group, true).unwrap();
    let other = db.create_topic_in_group(Some(group)).unwrap();
    assert_eq!(other.group_id, group);
    assert!(db.create_topic_in_group(Some(-1)).is_err());
    db.move_topic_to_group(7, group).unwrap();
    db.move_topic_to_group(7, default).unwrap();
    assert_eq!(db.get_topic(7).unwrap().unwrap().group_id, default);
    db.move_topic_to_group(7, group).unwrap();
    assert!(db.move_topic_to_group(7, -1).is_err());
    assert_eq!(
        db.delete_topic_group(default).unwrap_err(),
        "默认分组不能删除"
    );
    drop(db);
    let (db, _) = Db::open(&path).unwrap();
    let groups = db.list_topic_groups().unwrap();
    assert_eq!(groups.len(), 2);
    assert!(groups[0].is_default && groups[0].id == default);
    assert_eq!(groups[1].name, "新画集");
    assert!(groups[1].collapsed && !groups[1].is_default);
    assert_eq!(db.get_topic(7).unwrap().unwrap().group_id, group);
    db.delete_topic_group(group).unwrap();
    assert_eq!(db.list_topic_groups().unwrap().len(), 1);
    let c = rusqlite::Connection::open(&path).unwrap();
    for id in [7, other.id] {
        assert_eq!(
            c.query_row("SELECT group_id FROM topics WHERE id=?1", [id], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            default
        );
    }
    assert_eq!(db.list_messages(7).unwrap(), messages);
    assert_eq!(db.list_topics().unwrap().len(), 4);
}

#[test]
fn conversation_groups_roundtrip_reject_other_assistants_and_preserve_messages() {
    let (_dir, path) = fresh();
    drop(seed_v2(&path));
    let (db, _) = Db::open(&path).unwrap();
    let default = db.default_conversation_group_id(9).unwrap();
    let messages = db.list_chat_messages(11).unwrap();
    let aid = db.add_assistant("另一助手", "").unwrap();
    let foreign = db.default_conversation_group_id(aid).unwrap();
    let groups = db.list_conversation_groups(aid).unwrap();
    assert_eq!(groups.len(), 1);
    assert!(groups[0].is_default && !groups[0].collapsed);
    assert_eq!(groups[0].name, "default");
    assert_eq!(
        (groups[0].assistant_id, groups[0].id, groups[0].sort),
        (aid, foreign, 0)
    );
    assert_eq!(db.create_conversation(aid).unwrap().group_id, foreign);
    assert_eq!(
        db.create_conversation_group(9, " ").unwrap_err(),
        "请填写分组名称"
    );
    let group = db.create_conversation_group(9, " 文章 ").unwrap();
    assert_eq!(db.list_conversation_groups(9).unwrap()[1].name, "文章");
    assert_eq!(
        db.rename_conversation_group(group, "\t").unwrap_err(),
        "请填写分组名称"
    );
    db.rename_conversation_group(group, " 新文章 ").unwrap();
    db.set_conversation_group_collapsed(group, true).unwrap();
    let other = db.create_conversation_in_group(9, Some(group)).unwrap();
    assert_eq!(other.group_id, group);
    assert!(
        db.create_conversation_in_group(9, Some(foreign))
            .unwrap_err()
            .contains("助手")
    );
    assert!(db.create_conversation_in_group(9, Some(-1)).is_err());
    db.move_conversation_to_group(11, group).unwrap();
    db.move_conversation_to_group(11, default).unwrap();
    assert_eq!(db.get_conversation(11).unwrap().unwrap().group_id, default);
    db.move_conversation_to_group(11, group).unwrap();
    assert!(
        db.move_conversation_to_group(11, foreign)
            .unwrap_err()
            .contains("助手")
    );
    assert!(db.move_conversation_to_group(11, -1).is_err());
    assert_eq!(
        db.delete_conversation_group(default).unwrap_err(),
        "默认分组不能删除"
    );
    drop(db);
    let (db, _) = Db::open(&path).unwrap();
    let groups = db.list_conversation_groups(9).unwrap();
    assert_eq!(groups.len(), 2);
    assert!(groups[0].is_default && groups[0].id == default);
    assert_eq!(groups[1].name, "新文章");
    assert!(groups[1].collapsed && !groups[1].is_default);
    assert_eq!(db.get_conversation(11).unwrap().unwrap().group_id, group);
    db.delete_conversation_group(group).unwrap();
    assert_eq!(db.list_conversation_groups(9).unwrap().len(), 1);
    assert_eq!(db.list_conversations(9).unwrap().len(), 2);
    let c = rusqlite::Connection::open(&path).unwrap();
    for id in [11, other.id] {
        assert_eq!(
            c.query_row(
                "SELECT group_id FROM conversations WHERE id=?1",
                [id],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            default
        );
    }
    assert_eq!(db.list_chat_messages(11).unwrap(), messages);
    assert_eq!(db.default_conversation_group_id(aid).unwrap(), foreign);
    db.delete_assistant(aid).unwrap();
    assert!(db.list_conversation_groups(aid).unwrap().is_empty());
}

#[test]
fn group_writes_roll_back_when_a_later_statement_fails() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let aid = db.list_assistants().unwrap()[0].id;
    let tg = db.create_topic_group("图").unwrap();
    let topic = db.create_topic_in_group(Some(tg)).unwrap();
    let cg = db.create_conversation_group(aid, "聊").unwrap();
    let conv = db.create_conversation_in_group(aid, Some(cg)).unwrap();
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch(
        "CREATE TRIGGER stop_topic BEFORE DELETE ON topic_groups BEGIN SELECT RAISE(ABORT, 'stop'); END;
         CREATE TRIGGER stop_chat BEFORE DELETE ON conversation_groups BEGIN SELECT RAISE(ABORT, 'stop'); END;
         CREATE TRIGGER stop_group BEFORE INSERT ON conversation_groups BEGIN SELECT RAISE(ABORT, 'stop'); END;",
    ).unwrap();
    assert!(db.delete_topic_group(tg).is_err());
    assert!(db.delete_conversation_group(cg).is_err());
    assert!(db.add_assistant("不可提交", "").is_err());
    assert_eq!(db.get_topic(topic.id).unwrap().unwrap(), topic);
    assert_eq!(db.get_conversation(conv.id).unwrap().unwrap(), conv);
    assert_eq!(db.list_assistants().unwrap().len(), 1);
}

#[test]
fn null_group_ids_read_as_scoped_defaults() {
    let (_dir, path) = fresh();
    drop(seed_v2(&path));
    let (db, _) = Db::open(&path).unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("UPDATE topics SET group_id=NULL; UPDATE conversations SET group_id=NULL;")
        .unwrap();
    assert_eq!(
        db.get_topic(7).unwrap().unwrap().group_id,
        db.default_topic_group_id().unwrap()
    );
    for aid in [4, 9] {
        assert_eq!(
            db.list_conversations(aid).unwrap()[0].group_id,
            db.default_conversation_group_id(aid).unwrap()
        );
    }
}

// 冻结的 v3 夹具，包括自定义分组、已折叠状态及不连续的主键。
fn seed_v3(path: &std::path::Path) -> rusqlite::Connection {
    let c = seed_v2(path);
    c.execute_batch(
        "CREATE TABLE topic_groups (
           id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL,
           is_default INTEGER NOT NULL DEFAULT 0, sort INTEGER NOT NULL DEFAULT 0,
           collapsed INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
         CREATE UNIQUE INDEX idx_topic_default ON topic_groups(is_default) WHERE is_default=1;
         ALTER TABLE topics ADD COLUMN group_id INTEGER REFERENCES topic_groups(id) ON DELETE SET NULL;
         CREATE INDEX idx_topics_group ON topics(group_id,updated_at);
         INSERT INTO topic_groups VALUES (1,'default',1,0,0,'a','b'),(17,'相册',0,5,1,'c','d');
         UPDATE topics SET group_id=CASE id WHEN 7 THEN 17 ELSE 1 END;
         CREATE TABLE conversation_groups (
           id INTEGER PRIMARY KEY AUTOINCREMENT, assistant_id INTEGER NOT NULL REFERENCES assistants(id) ON DELETE CASCADE,
           name TEXT NOT NULL, is_default INTEGER NOT NULL DEFAULT 0, sort INTEGER NOT NULL DEFAULT 0,
           collapsed INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
         CREATE UNIQUE INDEX idx_conversation_default ON conversation_groups(assistant_id) WHERE is_default=1;
         ALTER TABLE conversations ADD COLUMN group_id INTEGER REFERENCES conversation_groups(id) ON DELETE SET NULL;
         CREATE INDEX idx_conversations_group ON conversations(assistant_id,group_id,updated_at);
         INSERT INTO conversation_groups VALUES (1,4,'default',1,0,0,'a','b'),(3,9,'default',1,0,0,'a','b'),(17,9,'笔记',0,7,1,'c','d');
         UPDATE conversations SET group_id=CASE id WHEN 11 THEN 17 ELSE 1 END;
         PRAGMA user_version=3;"
    ).unwrap();
    c
}

// gpui-migration-and-groups AC-003, AC-009, BN-004.
#[test]
fn v4_upgrades_v3_in_place_once_and_preserves_membership_and_order() {
    let (_dir, path) = fresh();
    let before = legacy_data(&seed_v3(&path));
    for _ in 0..2 {
        let (db, backup) = Db::open(&path).unwrap();
        assert!(backup.is_none());
        let c = rusqlite::Connection::open(&path).unwrap();
        assert_eq!(
            c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            5
        );
        assert_eq!(legacy_data(&c), before);
        for table in ["topic_groups", "conversation_groups"] {
            let sql = format!("SELECT count(*) FROM {table} WHERE parent_id IS NOT NULL");
            assert_eq!(c.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0);
            let sql = format!(
                "SELECT updated_at FROM {table} WHERE id=17 AND collapsed=1 AND created_at='c'"
            );
            assert_eq!(
                c.query_row(&sql, [], |r| r.get::<_, String>(0)).unwrap(),
                "d"
            );
        }
        let images = db.list_topic_groups().unwrap();
        let chats = db.list_conversation_groups(9).unwrap();
        assert_eq!(images.len(), 2);
        assert_eq!(chats.len(), 2);
        assert_eq!(
            (images[1].id, images[1].sort, images[1].name.as_str()),
            (17, 5, "相册")
        );
        assert_eq!(
            (chats[1].id, chats[1].sort, chats[1].name.as_str()),
            (17, 7, "笔记")
        );
        assert_eq!(db.get_topic(7).unwrap().unwrap().group_id, 17);
        assert_eq!(db.get_topic(8).unwrap().unwrap().group_id, 1);
        assert_eq!(db.get_conversation(11).unwrap().unwrap().group_id, 17);
        assert_eq!(db.get_conversation(10).unwrap().unwrap().group_id, 1);
        assert!(
            !c.prepare("PRAGMA foreign_key_check")
                .unwrap()
                .exists([])
                .unwrap()
        );
    }
}

#[test]
fn v4_schema_conflict_rolls_back_both_group_tables() {
    let (_dir, path) = fresh();
    let c = seed_v3(&path);
    let before = legacy_data(&c);
    c.execute_batch("CREATE INDEX idx_conversation_groups_parent ON conversations(id)")
        .unwrap();
    assert!(Db::open(&path).is_err(), "冲突不能导致部分迁移或静默跳过");
    assert_eq!(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
    assert!(c.prepare("SELECT parent_id FROM topic_groups").is_err());
    assert!(
        c.prepare("SELECT parent_id FROM conversation_groups")
            .is_err()
    );
    assert_eq!(legacy_data(&c), before);
}

// 用独立连接模拟弹出确认后才新增子组。旧实现即使只靠外键拒绝也不能代替业务错误。
#[test]
fn v4_delete_rechecks_children_before_touching_direct_members() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let a = db.list_assistants().unwrap()[0].id;
    let image = db.create_topic_group("画册").unwrap();
    let chat = db.create_conversation_group(a, "对话").unwrap();
    let t = db.create_topic_in_group(Some(image)).unwrap();
    let c = db.create_conversation_in_group(a, Some(chat)).unwrap();
    let peer = rusqlite::Connection::open(&path).unwrap();
    peer.execute("INSERT INTO topic_groups (name,parent_id,created_at,updated_at) VALUES ('子组',?1,'a','b')",[image]).unwrap();
    peer.execute("INSERT INTO conversation_groups (name,assistant_id,parent_id,created_at,updated_at) VALUES ('子组',?1,?2,'a','b')",[a,chat]).unwrap();
    peer.execute_batch("CREATE TRIGGER no_topic_update BEFORE UPDATE ON topics BEGIN SELECT RAISE(ABORT,'不应移动话题'); END;
        CREATE TRIGGER no_chat_update BEFORE UPDATE ON conversations BEGIN SELECT RAISE(ABORT,'不应移动对话'); END;").unwrap();
    assert_eq!(
        db.delete_topic_group(image).unwrap_err(),
        "请先移走所有子分组"
    );
    assert_eq!(
        db.delete_conversation_group(chat).unwrap_err(),
        "请先移走所有子分组"
    );
    assert_eq!(db.get_topic(t.id).unwrap().unwrap(), t);
    assert_eq!(db.get_conversation(c.id).unwrap().unwrap(), c);
    assert_eq!(db.list_topic_groups().unwrap().len(), 3);
    assert_eq!(db.list_conversation_groups(a).unwrap().len(), 3);
}

// gpui-migration-and-groups AC-008/009, BN-003/007/008.
#[test]
fn v4_move_subtrees_and_delete_only_after_all_children_leave() {
    let (_dir, path) = fresh();
    drop(seed_v3(&path));
    let (db, _) = Db::open(&path).unwrap();
    let history = legacy_data(&rusqlite::Connection::open(&path).unwrap());
    let b = db.create_topic_group_under("  B ", Some(17)).unwrap();
    let c = db.create_topic_group_under("C", Some(b)).unwrap();
    let d = db.create_topic_group_under("B", Some(17)).unwrap();
    let nested = db.create_topic_in_group(Some(c)).unwrap();
    let groups = db.list_topic_groups().unwrap();
    assert_eq!(groups[2].name, "B");
    assert!(!groups[1].collapsed);
    assert!(db.create_topic_group_under("x", Some(-1)).is_err());
    assert!(db.create_topic_group_under(" ", Some(b)).is_err());
    assert!(db.move_topic_group(1, Some(b)).is_err());
    assert!(db.move_topic_group(-1, None).is_err());
    for dest in [-1, 17, b, c] {
        assert!(db.move_topic_group(17, Some(dest)).is_err());
    }
    assert_eq!(db.list_topic_groups().unwrap(), groups);
    assert!(db.delete_topic_group(17).is_err());
    db.move_topic_group(b, None).unwrap();
    assert_eq!(db.delete_topic_group(17).unwrap_err(), "请先移走所有子分组");
    assert_eq!(db.get_topic(7).unwrap().unwrap().group_id, 17);
    db.move_topic_group(d, Some(b)).unwrap();
    db.delete_topic_group(17).unwrap();
    assert_eq!(db.get_topic(7).unwrap().unwrap().group_id, 1);
    let child = db
        .create_conversation_group_under(9, "B", Some(17))
        .unwrap();
    let grandchild = db
        .create_conversation_group_under(9, "C", Some(child))
        .unwrap();
    let foreign = db.default_conversation_group_id(4).unwrap();
    let chats = db.list_conversation_groups(9).unwrap();
    assert!(
        db.create_conversation_group_under(9, "X", Some(foreign))
            .is_err()
    );
    assert!(db.move_conversation_group(4, child, None).is_err());
    assert!(db.move_conversation_group(9, 3, Some(17)).is_err());
    for dest in [-1, 17, child, grandchild, foreign] {
        assert!(db.move_conversation_group(9, 17, Some(dest)).is_err());
    }
    assert_eq!(
        db.delete_conversation_group(17).unwrap_err(),
        "请先移走所有子分组"
    );
    assert_eq!(db.get_conversation(11).unwrap().unwrap().group_id, 17);
    assert_eq!(db.list_conversation_groups(9).unwrap(), chats);
    db.move_conversation_group(9, child, None).unwrap();
    db.delete_conversation_group(17).unwrap();
    drop(db);
    let (db, _) = Db::open(&path).unwrap();
    let groups = db.list_topic_groups().unwrap();
    assert_eq!(
        groups
            .iter()
            .map(|g| (g.id, g.parent_id))
            .collect::<Vec<_>>(),
        [(1, None), (b, None), (c, Some(b)), (d, Some(b))]
    );
    assert_eq!(db.get_topic(nested.id).unwrap().unwrap(), nested);
    assert_eq!(db.get_conversation(11).unwrap().unwrap().group_id, 3);
    let chats = db.list_conversation_groups(9).unwrap();
    assert_eq!(
        chats
            .iter()
            .map(|g| (g.id, g.parent_id))
            .collect::<Vec<_>>(),
        [(3, None), (child, None), (grandchild, Some(child))]
    );
    assert_eq!(db.list_chat_messages(11).unwrap()[0].content, "译文");
    db.delete_topic(nested.id).unwrap();
    assert_eq!(
        legacy_data(&rusqlite::Connection::open(&path).unwrap()),
        history
    );
    db.delete_assistant(9).unwrap();
    assert!(db.list_conversation_groups(9).unwrap().is_empty());
    assert_eq!(db.list_conversation_groups(4).unwrap().len(), 1);
}

#[test]
fn v4_failure_rolls_back_path_expansion_and_reparenting() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let a = db.create_topic_group("A").unwrap();
    let b = db.create_topic_group_under("B", Some(a)).unwrap();
    let source = db.create_topic_group("来源").unwrap();
    db.set_topic_group_collapsed(a, true).unwrap();
    db.set_topic_group_collapsed(b, true).unwrap();
    let before = db.list_topic_groups().unwrap();
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute_batch("CREATE TRIGGER fail_move BEFORE UPDATE OF parent_id ON topic_groups BEGIN SELECT RAISE(ABORT,'move'); END;
    CREATE TRIGGER fail_add BEFORE INSERT ON topic_groups BEGIN SELECT RAISE(ABORT,'create'); END;").unwrap();
    assert!(db.move_topic_group(source, Some(b)).is_err());
    assert!(db.create_topic_group_under("C", Some(b)).is_err());
    assert_eq!(db.list_topic_groups().unwrap(), before);
}

// multimodal-chat-and-image-edit M1: Schema v5 migration and data persistence
#[test]
fn migrate_v4_to_v5_preserves_all_rows_and_extends_columns() {
    let (_dir, path) = fresh();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        r#"
        CREATE TABLE providers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            base_url TEXT NOT NULL,
            api_key TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            sort INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'openai'
        );
        INSERT INTO providers (name, base_url, api_key, kind, created_at, updated_at)
        VALUES ('TestProvider', 'https://api.openai.com', 'test-key', 'openai', '2026-01-01', '2026-01-01');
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
        CREATE TABLE topic_groups (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            is_default INTEGER NOT NULL DEFAULT 0,
            sort INTEGER NOT NULL DEFAULT 0,
            collapsed INTEGER NOT NULL DEFAULT 0,
            parent_id INTEGER REFERENCES topic_groups(id) ON DELETE NO ACTION,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        INSERT INTO topic_groups (name, is_default, created_at, updated_at) VALUES ('default', 1, '2026-01-01', '2026-01-01');
        CREATE TABLE topics (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            group_id INTEGER REFERENCES topic_groups(id) ON DELETE SET NULL,
            title TEXT NOT NULL,
            title_source TEXT NOT NULL DEFAULT 'default',
            title_error TEXT,
            last_provider_id INTEGER,
            last_model_id TEXT,
            last_size TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        INSERT INTO topics (title, created_at, updated_at) VALUES ('T1', '2026-01-01', '2026-01-01');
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
        INSERT INTO messages (topic_id, role, content, status, created_at) VALUES (1, 'user', 'hi', 'success', '2026-01-01');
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
        CREATE TABLE assistants (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            system_prompt TEXT NOT NULL DEFAULT '',
            is_default INTEGER NOT NULL DEFAULT 0,
            sort INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        INSERT INTO assistants (name, system_prompt, is_default, created_at, updated_at)
        VALUES ('default', 'system', 1, '2026-01-01', '2026-01-01');
        CREATE TABLE conversation_groups (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            assistant_id INTEGER NOT NULL REFERENCES assistants(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            is_default INTEGER NOT NULL DEFAULT 0,
            sort INTEGER NOT NULL DEFAULT 0,
            collapsed INTEGER NOT NULL DEFAULT 0,
            parent_id INTEGER REFERENCES conversation_groups(id) ON DELETE NO ACTION,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        INSERT INTO conversation_groups (assistant_id, name, is_default, created_at, updated_at)
        VALUES (1, 'default', 1, '2026-01-01', '2026-01-01');
        CREATE TABLE conversations (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            assistant_id INTEGER NOT NULL REFERENCES assistants(id) ON DELETE CASCADE,
            group_id INTEGER REFERENCES conversation_groups(id) ON DELETE SET NULL,
            title TEXT NOT NULL,
            title_source TEXT NOT NULL DEFAULT 'default',
            title_error TEXT,
            last_provider_id INTEGER,
            last_model_id TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        INSERT INTO conversations (assistant_id, title, created_at, updated_at) VALUES (1, 'C1', '2026-01-01', '2026-01-01');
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
        INSERT INTO chat_messages (conversation_id, role, content, status, created_at)
        VALUES (1, 'user', 'hello', 'success', '2026-01-01');
        PRAGMA user_version = 4;
    "#,
    )
    .unwrap();
    drop(conn);

    let (db, bak) = Db::open(&path).unwrap();
    assert!(bak.is_none());

    // Check user_version is 5
    let raw = rusqlite::Connection::open(&path).unwrap();
    let v: i64 = raw
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 5);

    // Check Assistant fields
    let assts = db.list_assistants().unwrap();
    assert_eq!(assts.len(), 1);
    assert_eq!(assts[0].temperature, None);
    assert_eq!(assts[0].max_tokens, None);
    assert_eq!(assts[0].history_limit, None);
    assert_eq!(assts[0].reasoning_effort, None);

    // Check ChatMessage fields
    let msgs = db.list_chat_messages(1).unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].thinking, "");
    assert_eq!(msgs[0].response_body, None);
    assert_eq!(msgs[0].input_tokens, None);
    assert_eq!(msgs[0].output_tokens, None);

    // Check tables chat_attachments and message_references exist
    let count: i64 = raw
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('chat_attachments', 'message_references')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
}

#[test]
fn assistant_params_validation_and_update() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let aid = db.add_assistant("ParamTest", "sys").unwrap();
    let mut a = db
        .list_assistants()
        .unwrap()
        .into_iter()
        .find(|x| x.id == aid)
        .unwrap();

    // Invalid temperature
    a.temperature = Some(2.1);
    assert!(db.update_assistant(&a).unwrap_err().contains("temperature"));
    a.temperature = Some(-0.1);
    assert!(db.update_assistant(&a).unwrap_err().contains("temperature"));
    a.temperature = Some(0.7);

    // Invalid max_tokens
    a.max_tokens = Some(63);
    assert!(db.update_assistant(&a).unwrap_err().contains("max_tokens"));
    a.max_tokens = Some(128_001);
    assert!(db.update_assistant(&a).unwrap_err().contains("max_tokens"));
    a.max_tokens = Some(4096);

    // Invalid history_limit
    a.history_limit = Some(0);
    assert!(
        db.update_assistant(&a)
            .unwrap_err()
            .contains("history_limit")
    );
    a.history_limit = Some(101);
    assert!(
        db.update_assistant(&a)
            .unwrap_err()
            .contains("history_limit")
    );
    a.history_limit = Some(10);

    // Invalid reasoning_effort
    a.reasoning_effort = Some("invalid".into());
    assert!(
        db.update_assistant(&a)
            .unwrap_err()
            .contains("reasoning_effort")
    );
    a.reasoning_effort = Some("medium".into());

    // Valid save
    db.update_assistant(&a).unwrap();
    let reloaded = db
        .list_assistants()
        .unwrap()
        .into_iter()
        .find(|x| x.id == aid)
        .unwrap();
    assert_eq!(reloaded.temperature, Some(0.7));
    assert_eq!(reloaded.max_tokens, Some(4096));
    assert_eq!(reloaded.history_limit, Some(10));
    assert_eq!(reloaded.reasoning_effort.as_deref(), Some("medium"));
}

#[test]
fn chat_delete_and_edit_truncate_atomic() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let aid = db.list_assistants().unwrap()[0].id;
    let conv = db.create_conversation(aid).unwrap();
    let pid = db
        .add_provider(
            "P1",
            "https://api.openai.com",
            "k",
            ProviderKind::OpenAIChat,
        )
        .unwrap();

    let u1 = db.add_chat_user(conv.id, "q1", pid, "m", "{}").unwrap();
    let a1 = db.add_chat_pending(conv.id).unwrap();
    db.finish_chat(a1, Status::Success, "ans1", Some(200), None)
        .unwrap();

    let u2 = db.add_chat_user(conv.id, "q2", pid, "m", "{}").unwrap();
    let a2 = db.add_chat_pending(conv.id).unwrap();
    db.finish_chat(a2, Status::Success, "ans2", Some(200), None)
        .unwrap();

    assert_eq!(db.list_chat_messages(conv.id).unwrap().len(), 4);

    // Edit u2 and truncate
    db.edit_chat_user_and_truncate(conv.id, u2, "new_q2", pid, "m2", "{\"new\":1}")
        .unwrap();
    let msgs = db.list_chat_messages(conv.id).unwrap();
    assert_eq!(msgs.len(), 3); // u1, a1, u2
    assert_eq!(msgs[2].id, u2);
    assert_eq!(msgs[2].content, "new_q2");
    assert_eq!(msgs[2].model_id.as_deref(), Some("m2"));
    assert_eq!(msgs[2].request_json.as_deref(), Some("{\"new\":1}"));

    // Delete a single message
    db.delete_chat_message(msgs[1].id).unwrap(); // delete a1
    let msgs2 = db.list_chat_messages(conv.id).unwrap();
    assert_eq!(msgs2.len(), 2);
    assert_eq!(msgs2[0].id, u1);
    assert_eq!(msgs2[1].id, u2);

    // Delete messages from
    let a2_new = db.add_chat_pending(conv.id).unwrap();
    let _u3 = db.add_chat_user(conv.id, "q3", pid, "m", "{}").unwrap();
    assert_eq!(db.list_chat_messages(conv.id).unwrap().len(), 4);
    db.delete_chat_messages_from(conv.id, a2_new).unwrap();
    let msgs3 = db.list_chat_messages(conv.id).unwrap();
    assert_eq!(msgs3.len(), 2);
    assert_eq!(msgs3[0].id, u1);
    assert_eq!(msgs3[1].id, u2);
}

#[test]
fn provider_kind_openai_chat_and_compatibility() {
    assert_eq!(ProviderKind::ALL.len(), 3);
    assert!(ProviderKind::OpenAI.is_openai_compatible());
    assert!(ProviderKind::OpenAIChat.is_openai_compatible());
    assert!(!ProviderKind::Anthropic.is_openai_compatible());

    assert_eq!(ProviderKind::OpenAI.as_str(), "openai");
    assert_eq!(ProviderKind::OpenAIChat.as_str(), "openai_chat");
    assert_eq!(ProviderKind::Anthropic.as_str(), "anthropic");

    assert_eq!(ProviderKind::parse("openai"), ProviderKind::OpenAI);
    assert_eq!(ProviderKind::parse("openai_chat"), ProviderKind::OpenAIChat);
    assert_eq!(ProviderKind::parse("anthropic"), ProviderKind::Anthropic);
    assert_eq!(ProviderKind::parse("unknown"), ProviderKind::OpenAI);

    assert_eq!(ProviderKind::OpenAI.label(), "OpenAI");
    assert_eq!(ProviderKind::OpenAIChat.label(), "OpenAI Chat");
    assert_eq!(ProviderKind::Anthropic.label(), "Claude");
}

#[test]
fn chat_attachments_crud_and_cascade() {
    let temp = tempfile::tempdir().unwrap();
    let db_path = temp.path().join("data.db");
    let (db, _) = Db::open(&db_path).unwrap();

    assert_eq!(db.attachments_dir(), temp.path().join("attachments"));

    let pid = db
        .add_provider("test_p", "https://api.test", "key", ProviderKind::OpenAI)
        .unwrap();
    let aid = db.add_assistant("Attach Asst", "sys").unwrap();
    let conv = db.create_conversation(aid).unwrap();

    let new_atts = vec![
        imageclient::db::NewAttachment {
            kind: imageclient::storage::AttachmentKind::Image,
            filename: "photo.png".into(),
            mime_type: "image/png".into(),
            local_path: "/tmp/photo.png".into(),
            size_bytes: 1024,
            width: Some(100),
            height: Some(200),
        },
        imageclient::db::NewAttachment {
            kind: imageclient::storage::AttachmentKind::Text,
            filename: "readme.txt".into(),
            mime_type: "text/plain".into(),
            local_path: "/tmp/readme.txt".into(),
            size_bytes: 50,
            width: None,
            height: None,
        },
    ];

    let user_id = db
        .add_chat_user_with_attachments(conv.id, "Here are files", pid, "gpt-4", "{}", &new_atts)
        .unwrap();

    let msgs = db.list_chat_messages(conv.id).unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].id, user_id);
    assert_eq!(msgs[0].attachments.len(), 2);
    assert_eq!(msgs[0].attachments[0].filename, "photo.png");
    assert_eq!(msgs[0].attachments[0].width, Some(100));
    assert_eq!(msgs[0].attachments[0].height, Some(200));
    assert_eq!(msgs[0].attachments[1].filename, "readme.txt");
    assert_eq!(msgs[0].attachments[1].size_bytes, 50);

    // Verify cascade when message is deleted
    db.delete_chat_message(user_id).unwrap();
    assert_eq!(db.list_chat_messages(conv.id).unwrap().len(), 0);

    // Check directly in chat_attachments table that rows were removed
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM chat_attachments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);

    // Re-add and verify cascade on conversation delete
    let user_id2 = db
        .add_chat_user_with_attachments(conv.id, "Second", pid, "gpt-4", "{}", &new_atts)
        .unwrap();
    assert!(user_id2 > 0);
    let count_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM chat_attachments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count_before, 2);

    db.delete_conversation(conv.id).unwrap();
    let count_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM chat_attachments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count_after, 0);
}

#[test]
fn m3_topic_mode_count_and_message_references_cascade() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let pid = db
        .add_provider("P1", "https://api.openai.com", "k", ProviderKind::OpenAI)
        .unwrap();
    let topic = db.create_topic().unwrap();
    assert_eq!(topic.last_mode, ImageMode::Generate);
    assert_eq!(topic.last_count, 1);

    db.set_topic_selection_ex(topic.id, pid, "dall-e-3", "1024x1024", ImageMode::Edit, 3)
        .unwrap();
    let t_updated = db.get_topic(topic.id).unwrap().unwrap();
    assert_eq!(t_updated.last_mode, ImageMode::Edit);
    assert_eq!(t_updated.last_count, 3);

    db.set_topic_mode_count(topic.id, ImageMode::Chat, 4)
        .unwrap();
    let t_chat = db.get_topic(topic.id).unwrap().unwrap();
    assert_eq!(t_chat.last_mode, ImageMode::Chat);
    assert_eq!(t_chat.last_count, 4);

    let sent = SentRequest {
        provider_id: pid,
        model_id: "dall-e-3".into(),
        size: "1024x1024".into(),
        request_json: "{}".into(),
    };
    let refs = vec![
        ReferenceRecord {
            role: "reference".into(),
            local_path: "/tmp/ref1.png".into(),
            filename: "ref1.png".into(),
            mime_type: "image/png".into(),
        },
        ReferenceRecord {
            role: "mask".into(),
            local_path: "/tmp/mask.png".into(),
            filename: "mask.png".into(),
            mime_type: "image/png".into(),
        },
    ];

    let user_msg_id = db
        .add_user_message_ex(topic.id, "Edit this image", &sent, ImageMode::Edit, &refs)
        .unwrap();

    let asst_msg_id = db.add_pending_assistant(topic.id, user_msg_id).unwrap();
    let asst_res = AssistantResult {
        status: Status::Success,
        http_status: Some(200),
        response_body: Some("{}".into()),
        error: None,
        failures: Vec::new(),
        images: vec![ImageRecord {
            local_path: "/tmp/out.png".into(),
            format: "PNG".into(),
            width: Some(1024),
            height: Some(1024),
            source_field: "b64_json".into(),
            origin: None,
        }],
    };
    db.finish_assistant_ex(asst_msg_id, &asst_res, Some("Here is your edited image!"))
        .unwrap();

    let msgs = db.list_messages(topic.id).unwrap();
    assert_eq!(msgs.len(), 2);
    let u = &msgs[0];
    assert_eq!(u.id, user_msg_id);
    assert_eq!(u.mode, ImageMode::Edit);
    assert_eq!(u.references.len(), 2);
    assert_eq!(u.references[0].role, "reference");
    assert_eq!(u.references[0].filename, "ref1.png");
    assert_eq!(u.references[1].role, "mask");
    assert_eq!(u.references[1].filename, "mask.png");

    let a = &msgs[1];
    assert_eq!(a.id, asst_msg_id);
    assert_eq!(
        a.assistant_text.as_deref(),
        Some("Here is your edited image!")
    );
    assert_eq!(a.images.len(), 1);

    // Test cascade delete on topic deletion
    let conn = rusqlite::Connection::open(&path).unwrap();
    let ref_count: i64 = conn
        .query_row("SELECT count(*) FROM message_references", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ref_count, 2);

    db.delete_topic(topic.id).unwrap();
    let ref_count_after: i64 = conn
        .query_row("SELECT count(*) FROM message_references", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ref_count_after, 0);
}

#[test]
fn m4_theme_preference_and_global_search() {
    use imageclient::db::{SearchKind, ThemePreference};

    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    assert_eq!(db.load_settings().unwrap().ui_theme, ThemePreference::Light);

    for theme in [ThemePreference::Dark, ThemePreference::System] {
        let mut s = db.load_settings().unwrap();
        s.ui_theme = theme;
        db.save_settings(&s).unwrap();
        assert_eq!(db.load_settings().unwrap().ui_theme, theme);
    }

    let pid = db
        .add_provider("P", "https://p", KEY, ProviderKind::OpenAI)
        .unwrap();
    let topic = db.create_topic().unwrap();
    db.set_topic_title(topic.id, "赛博朋克夜景", TitleSource::Manual, None)
        .unwrap();
    db.add_user_message(
        topic.id,
        "100% 纯手工_霓虹\\城市",
        &SentRequest {
            provider_id: pid,
            model_id: "img".into(),
            size: "1024x1024".into(),
            request_json: "{}".into(),
        },
    )
    .unwrap();

    let other_a = db.add_assistant("翻译官", "").unwrap();
    let conv = db.create_conversation(other_a).unwrap();
    db.set_conversation_title(conv.id, "架构讨论", TitleSource::Manual, None)
        .unwrap();
    db.add_chat_user(conv.id, "聊聊赛博朋克与 Rust 异步", pid, "chat", "{}")
        .unwrap();

    // Empty query never full-table scans
    assert!(db.search("   ", 50).unwrap().is_empty());

    // Cross-module search matches both topic title and chat message
    let both = db.search("赛博朋克", 50).unwrap();
    assert_eq!(both.len(), 2);
    assert!(
        both.iter()
            .any(|h| h.kind == SearchKind::Topic && h.id == topic.id)
    );
    assert!(both.iter().any(|h| {
        h.kind == SearchKind::Conversation && h.id == conv.id && h.assistant_id == Some(other_a)
    }));

    // Wildcard escaping: literal `%` and `_` and `\` must NOT match unrelated rows
    let pct = db.search("100%", 50).unwrap();
    assert_eq!(pct.len(), 1);
    assert_eq!(pct[0].kind, SearchKind::Topic);
    assert!(db.search("%", 50).unwrap().len() == 1);
    assert!(db.search("___", 50).unwrap().is_empty());
    assert_eq!(db.search("\\城市", 50).unwrap().len(), 1);
}

#[allow(dead_code)]
mod common;

// multimodal-chat-and-image-edit AC-008 / BN-006
#[test]
fn m5_chat_retry_late_sql_failure_rolls_back_both_rows() {
    use imageclient::core::{AppCore, NoopNotifier};
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let server = common::MockServer::start(vec![(
        "/responses",
        common::Reply::json(200, r#"{"output_text":"15×5=75件。"}"#),
    )]);
    let pid = db
        .add_provider("仓库", &server.base, KEY, ProviderKind::OpenAI)
        .unwrap();
    db.set_provider_models(pid, &["text".into()]).unwrap();
    let cid = db.create_conversation(1).unwrap().id;
    let uid = db
        .add_chat_user(cid, "12件每天，5天备多少？", pid, "text", "{}")
        .unwrap();
    let aid = db.add_chat_pending(cid).unwrap();
    db.finish_chat(aid, Status::Success, "备60件。", Some(200), None)
        .unwrap();
    let original = db.list_chat_messages(cid).unwrap();
    let peer = rusqlite::Connection::open(&path).unwrap();
    peer.execute_batch("CREATE TRIGGER stop_reply BEFORE INSERT ON chat_messages WHEN NEW.role='assistant' BEGIN SELECT RAISE(ABORT, '禁止写入回复'); END;").unwrap();
    let mut app = AppCore::new(db, None, std::sync::Arc::new(NoopNotifier));
    app.edit_and_resend_chat(uid, "每天改为15件，5天备多少？".into());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.is_chatting() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.poll_jobs();
    }
    assert!(
        app.banner
            .as_deref()
            .is_some_and(|s| s.contains("禁止写入回复"))
    );
    assert_eq!(app.db.list_chat_messages(cid).unwrap(), original);
}

#[test]
fn m5_image_retry_rollback_when_image_link_fails() {
    use base64::Engine;
    use imageclient::core::{AppCore, NoopNotifier};
    let png = base64::engine::general_purpose::STANDARD.encode(common::tiny_png());
    let srv = common::MockServer::start(vec![(
        "/images/generations",
        common::Reply::json(
            200,
            &serde_json::json!({"data":[{"b64_json":png}]}).to_string(),
        ),
    )]);
    let (d, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let mut settings = db.load_settings().unwrap();
    settings.image_dir = d.path().join("images").display().to_string();
    db.save_settings(&settings).unwrap();
    let pid = db
        .add_provider("图像服务", &srv.base, KEY, ProviderKind::OpenAI)
        .unwrap();
    db.set_provider_models(pid, &["image-test".into()]).unwrap();
    let t = db.create_topic().unwrap();
    let uid = db
        .add_user_message(
            t.id,
            "蓝色物流箱图标",
            &SentRequest {
                provider_id: pid,
                model_id: "image-test".into(),
                size: "1024x1024".into(),
                request_json: "{}".into(),
            },
        )
        .unwrap();
    let id = db.add_pending_assistant(t.id, uid).unwrap();
    db.finish_assistant_ex(
        id,
        &AssistantResult {
            status: Status::Success,
            http_status: Some(200),
            response_body: None,
            error: None,
            failures: vec![],
            images: vec![],
        },
        Some("蓝色物流箱。"),
    )
    .unwrap();
    let before = db.list_messages(t.id).unwrap();
    let peer = rusqlite::Connection::open(&path).unwrap();
    peer.execute_batch("CREATE TRIGGER abort_links BEFORE INSERT ON message_images BEGIN SELECT RAISE(ABORT, '关联失败'); END;").unwrap();
    let mut app = AppCore::new(db, None, std::sync::Arc::new(NoopNotifier));
    app.edit_and_retry_image(uid, "橙色物流箱图标".into());
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.is_generating() {
        assert!(std::time::Instant::now() < limit);
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.poll_jobs();
    }
    assert_eq!(srv.recorded().len(), 1);
    assert_eq!(app.db.list_messages(t.id).unwrap(), before);
    assert!(
        app.banner
            .as_deref()
            .is_some_and(|s| s.contains("关联失败"))
    );
    assert!(
        std::fs::read_dir(settings.image_dir)
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn m5_pair_fork_preserves_each_provider_and_checks_cutoff() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let c = db.create_conversation(1).unwrap().id;
    let mut end = 0;
    for (p, m, q, a) in [
        (11, "orders", "交期7天，日均12件，需求量？", "84件。"),
        (12, "inventory", "再加两天安全库存呢？", "合计108件。"),
    ] {
        db.add_chat_user(c, q, p, m, "{}").unwrap();
        end = db.add_chat_pending(c).unwrap();
        db.finish_chat_ex(
            end,
            Status::Success,
            a,
            Some(200),
            None,
            "按需求天数计算",
            Some("计算完成"),
            Some(18),
            Some(8),
        )
        .unwrap();
        db.set_conversation_model(c, p, m).unwrap();
    }
    let fork = db.fork_conversation_up_to(c, end).unwrap();
    let peer = rusqlite::Connection::open(path).unwrap();
    let provider = |id: i64| {
        peer.query_row(
            "SELECT provider_id FROM chat_messages WHERE conversation_id=?1 ORDER BY id LIMIT 1",
            [id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(provider(fork.id), provider(c));
    let copied = db.list_chat_messages(fork.id).unwrap();
    assert_eq!(copied[1].response_body.as_deref(), Some("计算完成"));
    assert_eq!(copied[1].input_tokens, Some(18));
    assert!(db.fork_conversation_up_to(c, copied[1].id).is_err());
    let topic = db.create_topic().unwrap();
    assert!(db.fork_topic_up_to(topic.id, 9999).is_err());
}

#[test]
fn m5_pair_fork_detaches_image_reply_if_user_deleted() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let tid = db.create_topic().unwrap().id;
    let uid = db
        .add_user_message(
            tid,
            "仓储区图标",
            &SentRequest {
                provider_id: 11,
                model_id: "sign".into(),
                size: "1024x1024".into(),
                request_json: "{}".into(),
            },
        )
        .unwrap();
    let aid = db.add_pending_assistant(tid, uid).unwrap();
    db.delete_image_message(uid).unwrap();
    let fork = db.fork_topic_up_to(tid, aid).unwrap();
    for id in [tid, fork.id] {
        let messages = db.list_messages(id).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].parent_id, None);
    }
}

#[test]
fn m5_topic_state_partial_selection_and_fork_keep_options() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let id = db.create_topic().unwrap().id;
    db.set_topic_mode_count(id, ImageMode::Edit, 3).unwrap();
    db.set_topic_selection(id, 1, "sign", "2048x2048").unwrap();
    let topic = db.get_topic(id).unwrap().unwrap();
    assert_eq!((topic.last_mode, topic.last_count), (ImageMode::Edit, 3));
    let peer = rusqlite::Connection::open(&path).unwrap();
    let key = |id: i64| format!("image_carry_context:{id}");
    peer.execute(
        "INSERT INTO preferences(key,value) VALUES(?1,'0')",
        [key(id)],
    )
    .unwrap();
    let uid = db
        .add_user_message(
            id,
            "冷藏区标识",
            &SentRequest {
                provider_id: 1,
                model_id: "sign".into(),
                size: "2048x2048".into(),
                request_json: "{}".into(),
            },
        )
        .unwrap();
    let aid = db.add_pending_assistant(id, uid).unwrap();
    let fork = db.fork_topic_up_to(id, aid).unwrap();
    let off = |id: i64| {
        peer.query_row(
            "SELECT EXISTS(SELECT 1 FROM preferences WHERE key=?1 AND value='0')",
            [key(id)],
            |r| r.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert!(off(fork.id));
    db.delete_topic(fork.id).unwrap();
    assert!(!off(fork.id));
    assert!(off(id));
}

#[test]
fn m5_desktop_search_image_explanation_centers_literal_match() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let t = db.create_topic().unwrap();
    let pid = db
        .add_provider("仓储设计", "", "", ProviderKind::OpenAI)
        .unwrap();
    let user = db
        .add_user_message(
            t.id,
            "物流箱标识",
            &SentRequest {
                provider_id: pid,
                model_id: "img".into(),
                size: "1024x1024".into(),
                request_json: "{}".into(),
            },
        )
        .unwrap();
    let reply = db.add_pending_assistant(t.id, user).unwrap();
    let note = format!(
        "{} 冷藏标识 Zone_20% 已留白。",
        "蓝色物流箱配橙色标签。".repeat(10)
    );
    db.finish_assistant_ex(
        reply,
        &AssistantResult {
            status: Status::Success,
            http_status: None,
            response_body: None,
            error: None,
            images: vec![],
            failures: vec![],
        },
        Some(&note),
    )
    .unwrap();
    let hits = db.search("zone_20%", 50).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, t.id);
    assert!(hits[0].snippet.contains("Zone_20%"));
    assert!(hits[0].snippet.chars().count() <= 82);
    assert!(db.search("Zone___%", 50).unwrap().is_empty());
    assert_eq!(db.search("物流箱", 50).unwrap().len(), 1);
}

#[test]
fn m5_inline_shared_attachment_survives_source_deletion() {
    let (_dir, path) = fresh();
    let (db, _) = Db::open(&path).unwrap();
    let pid = db
        .add_provider("仓库", "", "", ProviderKind::OpenAI)
        .unwrap();
    let cid = db.create_conversation(1).unwrap().id;
    let bytes = b"stock\n76";
    let file =
        imageclient::storage::save_attachment_bytes(&db.attachments_dir(), "stock.csv", bytes)
            .unwrap();
    let mid = db
        .add_chat_user_with_attachments(
            cid,
            "复核库存",
            pid,
            "chat",
            "{}",
            &[imageclient::db::NewAttachment {
                kind: file.kind,
                filename: "stock.csv".into(),
                mime_type: file.mime_type,
                local_path: file.local_path.display().to_string(),
                size_bytes: file.size_bytes,
                width: None,
                height: None,
            }],
        )
        .unwrap();
    let fork = db.fork_conversation_up_to(cid, mid).unwrap();
    db.delete_chat_message(mid).unwrap();
    assert!(db.list_chat_messages(cid).unwrap().is_empty());
    let shared = &db.list_chat_messages(fork.id).unwrap()[0].attachments[0];
    assert_eq!(std::path::Path::new(&shared.local_path), file.local_path);
    assert_eq!(std::fs::read(&shared.local_path).unwrap(), bytes);
}
