// gpui-migration-and-groups AC-002 / BN-002
use super::*;
use crate::db::Status;
use std::sync::atomic::Ordering;

fn fixture() -> (tempfile::TempDir, AppCore) {
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = Db::open(&dir.path().join("core.db")).unwrap();
    let provider = db
        .add_provider("本地", "", "", ProviderKind::OpenAI)
        .unwrap();
    db.set_provider_models(provider, &["text".into()]).unwrap();
    (dir, AppCore::new(db, None, Arc::new(NoopNotifier)))
}

fn topic_text(app: &mut AppCore) -> &mut String {
    app.topic_drafts.get_mut(app.current_topic)
}

fn conversation_text(app: &mut AppCore) -> &mut String {
    app.conversation_drafts.get_mut(app.current_conversation)
}

#[test]
fn topic_switch_and_send_only_clear_the_submitted_draft() {
    let (_dir, mut app) = fixture();
    app.new_topic();
    let a = app.current_topic;
    *topic_text(&mut app) = "留在 A".into();
    let b = app.db.create_topic().unwrap().id;
    app.reload_topics();
    app.select_topic(Some(b));
    assert!(topic_text(&mut app).is_empty());
    *topic_text(&mut app) = "发送 B".into();
    app.select_topic(a);
    assert_eq!(topic_text(&mut app), "留在 A");
    app.select_topic(Some(b));
    let before = app.topic_drafts.revision;
    app.send();
    assert!(app.topic_drafts.revision > before);
    assert_eq!(app.messages[0].content, "发送 B");
    assert!(topic_text(&mut app).is_empty());
    app.select_topic(a);
    assert_eq!(topic_text(&mut app), "留在 A");
}

#[test]
fn conversation_switch_and_send_only_clear_the_submitted_draft() {
    let (_dir, mut app) = fixture();
    app.new_conversation();
    let a = app.current_conversation;
    *conversation_text(&mut app) = "草稿 A".into();
    let b = app
        .db
        .create_conversation(app.talk_assistant.unwrap())
        .unwrap()
        .id;
    app.reload_conversations();
    app.select_conversation(Some(b));
    assert!(conversation_text(&mut app).is_empty());
    *conversation_text(&mut app) = "消息 B".into();
    app.select_conversation(a);
    assert_eq!(conversation_text(&mut app), "草稿 A");
    app.select_conversation(Some(b));
    let before = app.conversation_drafts.revision;
    app.send_chat();
    assert!(app.conversation_drafts.revision > before);
    assert_eq!(app.chat_messages[0].content, "消息 B");
    assert!(conversation_text(&mut app).is_empty());
    app.select_conversation(a);
    assert_eq!(conversation_text(&mut app), "草稿 A");
}

#[test]
fn deleting_last_topic_drops_long_draft_before_new_topic() {
    let (_dir, mut app) = fixture();
    app.new_topic();
    let id = app.current_topic.unwrap();
    *topic_text(&mut app) = "旧草稿\n".repeat(500);
    let before = app.topic_drafts.revision;
    app.delete_topic(id);
    assert!(app.topic_drafts.revision > before);
    assert_eq!(app.topic_drafts.get(Some(id)), "");
    let deleted = app.topic_drafts.revision;
    app.new_topic();
    assert!(app.topic_drafts.revision > deleted);
    assert_ne!(app.current_topic, Some(id));
    assert!(topic_text(&mut app).is_empty());
}

#[test]
fn deleting_last_conversation_drops_long_draft_before_new_conversation() {
    let (_dir, mut app) = fixture();
    app.new_conversation();
    let id = app.current_conversation.unwrap();
    *conversation_text(&mut app) = "旧会话\n".repeat(500);
    let before = app.conversation_drafts.revision;
    app.delete_conversation(id);
    assert!(app.conversation_drafts.revision > before);
    assert_eq!(app.conversation_drafts.get(Some(id)), "");
    let deleted = app.conversation_drafts.revision;
    app.new_conversation();
    assert!(app.conversation_drafts.revision > deleted);
    assert_ne!(app.current_conversation, Some(id));
    assert!(conversation_text(&mut app).is_empty());
}

#[test]
fn unassigned_drafts_survive_blocked_sends_then_clear_on_insert() {
    let (_dir, mut app) = fixture();
    *topic_text(&mut app) = "  ".into();
    *conversation_text(&mut app) = "\n".into();
    app.send();
    app.send_chat();
    assert!(app.current_topic.is_none() && app.current_conversation.is_none());
    assert_eq!(topic_text(&mut app), "  ");
    assert_eq!(conversation_text(&mut app), "\n");
    *topic_text(&mut app) = "图".into();
    *conversation_text(&mut app) = "聊天".into();
    app.send();
    assert_eq!(app.messages[0].content, "图");
    assert_eq!(app.topic_drafts.get(None), "");
    assert_eq!(conversation_text(&mut app), "聊天");
    app.send_chat();
    assert_eq!(app.chat_messages[0].content, "聊天");
    assert_eq!(app.conversation_drafts.get(None), "");
    assert!(topic_text(&mut app).is_empty() && conversation_text(&mut app).is_empty());
}

// gpui-migration-and-groups AC-006: a usable detail editor independent of active chat.
#[test]
fn settings_selects_a_valid_assistant_without_switching_chat() {
    let (_dir, mut app) = fixture();
    let default = app.talk_assistant.unwrap();
    assert_eq!(app.settings_assistant, Some(default));
    app.new_conversation();
    let active = app.current_conversation;
    app.add_assistant();
    let custom = app.settings_assistant.unwrap();
    assert_ne!(custom, default);
    app.reload_assistants();
    assert_eq!(app.settings_assistant, Some(custom));
    app.delete_assistant(custom);
    assert_eq!(app.settings_assistant, Some(default));
    assert_eq!(app.talk_assistant, Some(default));
    assert_eq!(app.current_conversation, active);
}

#[test]
fn deleting_an_assistant_drops_its_drafts_and_preserves_the_other_assistant() {
    let (_dir, mut app) = fixture();
    let first = app.talk_assistant;
    app.new_conversation();
    *conversation_text(&mut app) = "保留".into();
    app.add_assistant();
    let second = app.settings_assistant.unwrap();
    app.select_assistant(Some(second));
    assert!(conversation_text(&mut app).is_empty());
    app.new_conversation();
    let removed = app.current_conversation;
    *conversation_text(&mut app) = "丢弃".into();
    app.select_assistant(first);
    app.delete_assistant(second);
    assert_eq!(app.conversation_drafts.get(removed), "");
    assert_eq!(conversation_text(&mut app), "保留");
}

// gpui-migration-and-groups AC-004 / AC-005 / BN-003
#[test]
fn topic_groups_reuse_only_within_group_and_move_without_reselecting() {
    let (_dir, mut app) = fixture();
    let default = app.topic_groups[0].id;
    app.new_topic();
    let first = app.current_topic.unwrap();
    *topic_text(&mut app) = "第一张".into();
    app.create_topic_group("其他");
    let group = app.topic_groups[1].id;
    app.rename_topic_group(group, "专辑");
    assert_eq!(app.topic_groups[1].name, "专辑");
    app.new_topic_in_group(Some(group));
    let second = app.current_topic.unwrap();
    assert_ne!(first, second);
    assert!(topic_text(&mut app).is_empty());
    *topic_text(&mut app) = "第二张".into();
    app.new_topic();
    assert_eq!(app.current_topic, Some(second));
    assert_eq!(topic_text(&mut app), "第二张");
    app.send();
    app.new_topic();
    let third = app.current_topic.unwrap();
    assert_ne!(third, second);
    assert_eq!(app.db.get_topic(third).unwrap().unwrap().group_id, group);
    app.new_topic_in_group(None);
    assert_eq!(app.current_topic, Some(first));
    assert_eq!(topic_text(&mut app), "第一张");
    app.select_topic(Some(second));
    let messages = app.messages.clone();
    app.toggle_topic_group_collapsed(group);
    assert!(app.topic_groups[1].collapsed);
    app.move_topic_to_group(first, group);
    assert!(!app.topic_groups[1].collapsed);
    assert!(!app.db.list_topic_groups().unwrap()[1].collapsed);
    assert_eq!(
        app.topics.iter().find(|t| t.id == first).unwrap().group_id,
        group
    );
    assert_eq!(app.current_topic, Some(second));
    assert_eq!(app.messages, messages);
    app.delete_topic_group(group);
    assert!(app.topics.iter().all(|t| t.group_id == default));
    assert_eq!(app.topic_drafts.get(Some(first)), "第一张");
    assert_eq!(app.messages, messages);
}

#[test]
fn conversation_groups_are_scoped_and_move_without_resetting_selection() {
    let (_dir, mut app) = fixture();
    let owner = app.talk_assistant.unwrap();
    let default = app.conversation_groups[0].id;
    app.new_conversation();
    let first = app.current_conversation.unwrap();
    *conversation_text(&mut app) = "草稿".into();
    app.create_conversation_group("片段");
    let group = app.conversation_groups[1].id;
    app.rename_conversation_group(group, "收集");
    assert_eq!(app.conversation_groups[1].name, "收集");
    app.new_conversation_in_group(Some(group));
    let second = app.current_conversation.unwrap();
    assert_ne!(first, second);
    assert!(conversation_text(&mut app).is_empty());
    app.new_conversation();
    assert_eq!(app.current_conversation, Some(second));
    *conversation_text(&mut app) = "发送".into();
    app.send_chat();
    app.new_conversation();
    let third = app.current_conversation.unwrap();
    assert_ne!(third, second);
    assert_eq!(
        app.db.get_conversation(third).unwrap().unwrap().group_id,
        group
    );
    app.new_conversation_in_group(None);
    assert_eq!(app.current_conversation, Some(first));
    assert_eq!(conversation_text(&mut app), "草稿");
    app.toggle_conversation_group_collapsed(group);
    assert!(app.conversation_groups[1].collapsed);
    app.move_conversation_to_group(first, group);
    assert!(!app.conversation_groups[1].collapsed);
    assert!(!app.db.list_conversation_groups(owner).unwrap()[1].collapsed);
    assert_eq!(app.current_conversation, Some(first));
    assert_eq!(conversation_text(&mut app), "草稿");
    app.add_assistant();
    app.select_assistant(app.settings_assistant);
    assert_eq!(app.conversation_groups.len(), 1);
    assert_ne!(app.conversation_groups[0].id, default);
    app.select_assistant(Some(owner));
    assert!(app.conversations.iter().all(|c| c.group_id == group));
    app.delete_conversation_group(group);
    assert!(app.conversations.iter().all(|c| c.group_id == default));
}

// gpui-migration-and-groups BN-006
#[test]
fn model_fallback_honors_provider_kind_enabled_and_media_filters() {
    let (_dir, mut app) = fixture();
    let openai = app.providers[0].id;
    let other = app
        .db
        .add_provider("Claude", "", "", ProviderKind::Anthropic)
        .unwrap();
    app.reload_providers();
    app.set_models(other, vec!["claude".into(), "VIDEO-1".into()]);
    app.set_models(openai, vec!["ImAgE-1".into()]);
    assert_eq!(app.chat_model, Some((openai, "ImAgE-1".into())));
    assert_eq!(app.talk_model, Some((other, "claude".into())));
    app.providers[0].enabled = false;
    app.save_provider(openai);
    assert!(app.chat_model.is_none());
    assert!(app.available_models().is_empty());
    assert_eq!(
        app.talk_models(),
        [(other, "Claude".into(), "claude".into())]
    );
}

#[test]
fn late_model_results_preserve_the_new_list_selection_and_filter() {
    let (_dir, mut app) = fixture();
    let id = app.providers[0].id;
    app.models_dialog = Some(id);
    app.provider_fetch.insert(id, Fetch::Loading(2));
    let result = |request_id, model: &str| CoreJob::Models {
        provider_id: id,
        purpose: ModelsPurpose::Provider,
        request_id,
        result: Ok(vec![model.into()]),
    };
    app.tx.send(result(2, "new")).unwrap();
    app.poll_jobs();
    assert_eq!(app.provider_fetch[&id], Fetch::Done(vec!["new".into()]));
    app.fetch_selection
        .get_mut(&id)
        .unwrap()
        .insert("new".into());
    app.model_filter.insert(id, "ne".into());
    app.tx.send(result(1, "old")).unwrap();
    app.poll_jobs();
    assert_eq!(app.provider_fetch[&id], Fetch::Done(vec!["new".into()]));
    assert_eq!(
        app.fetch_selection[&id],
        HashSet::from(["text".into(), "new".into()])
    );
    assert_eq!(app.model_filter[&id], "ne");
}

#[test]
fn title_model_results_must_match_the_pending_request() {
    let (_dir, mut app) = fixture();
    let id = app.providers[0].id;
    app.title_fetch.insert(id, Fetch::Loading(2));
    let reply = |request_id, result| CoreJob::Models {
        provider_id: id,
        purpose: ModelsPurpose::Title,
        request_id,
        result,
    };
    app.tx.send(reply(1, Err("stale".into()))).unwrap();
    app.poll_jobs();
    assert_eq!(app.title_fetch[&id], Fetch::Loading(2));
    app.tx.send(reply(2, Ok(vec!["title".into()]))).unwrap();
    app.poll_jobs();
    assert_eq!(app.title_fetch[&id], Fetch::Done(vec!["title".into()]));
    app.title_fetch.remove(&id);
    app.tx.send(reply(2, Ok(vec!["obsolete".into()]))).unwrap();
    app.poll_jobs();
    assert!(!app.title_fetch.contains_key(&id));
}

#[test]
fn background_results_notify_and_ignore_deleted_targets() {
    struct Signal(std::sync::mpsc::Sender<()>);
    impl Notifier for Signal {
        fn notify(&self) {
            self.0.send(()).unwrap();
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = Db::open(&dir.path().join("jobs.db")).unwrap();
    let (tx, rx) = channel();
    let mut app = AppCore::new(db, None, Arc::new(Signal(tx)));
    app.spawn(|| CoreJob::FontList(vec!["字体".into()]));
    rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    app.poll_jobs();
    assert_eq!(app.font_families.as_ref().unwrap().as_slice(), ["字体"]);
    app.new_topic();
    let topic = app.current_topic.unwrap();
    app.generating.insert(topic);
    app.delete_topic(topic);
    app.new_topic();
    app.new_conversation();
    let conversation = app.current_conversation.unwrap();
    let message_id = app.db.add_chat_pending(conversation).unwrap();
    app.chatting.insert(conversation);
    app.pending_replies.insert(conversation, message_id);
    app.streaming.insert(message_id, String::new());
    app.delete_conversation(conversation);
    app.new_conversation();
    app.tx
        .send(CoreJob::ChatDelta {
            message_id,
            delta: "过期".into(),
        })
        .unwrap();
    app.tx
        .send(CoreJob::ChatDone {
            conversation_id: conversation,
            message_id,
            outcome: ChatOutcome::default(),
        })
        .unwrap();
    app.tx
        .send(CoreJob::Generation {
            topic_id: topic,
            assistant_id: 123,
            outcome: GenerationOutcome {
                images: vec![api::SavedImage {
                    path: "expired.png".into(),
                    format: "png".into(),
                    width: None,
                    height: None,
                    source_field: "url".into(),
                    origin: None,
                }],
                ..Default::default()
            },
            assistant_text: None,
        })
        .unwrap();
    app.poll_jobs();
    assert!(app.messages.is_empty() && app.chat_messages.is_empty());
    assert!(app.streaming.is_empty() && !app.is_generating() && !app.is_chatting());
    assert!(app.banner.is_none());
}

#[test]
fn test_parse_size_str() {
    assert_eq!(parse_size_str("1024x1024"), Some((1024, 1024)));
    assert_eq!(parse_size_str("128x128"), Some((128, 128)));
    assert_eq!(parse_size_str(" 512 x 768 "), Some((512, 768)));
    assert_eq!(parse_size_str("invalid"), None);
    assert_eq!(parse_size_str("0x1024"), None);
    assert_eq!(parse_size_str("-100x200"), None);
}

#[test]
fn chat_model_filter() {
    assert!(is_chat_model("gpt-4o"));
    assert!(is_chat_model("claude-sonnet-4-5"));
    assert!(!is_chat_model("gpt-image-1"));
    assert!(!is_chat_model("Sora-Video-2"));
    assert!(!is_chat_model("IMAGEN-4"));
    assert!(!is_chat_model("veo-3-VIDEO"));
}

#[test]
fn talk_models_exclude_image_video_but_image_page_keeps_them() {
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = Db::open(&dir.path().join("t.db")).unwrap();
    let pid = db
        .add_provider(
            "网关",
            "http://127.0.0.1:9",
            "fixture",
            ProviderKind::OpenAI,
        )
        .unwrap();
    let models = ["gpt-image-1", "Sora-Video-2", "gpt-4o"].map(String::from);
    db.set_provider_models(pid, &models).unwrap();
    let mut app = AppCore::new(db, None, Arc::new(NoopNotifier));

    let talk: Vec<String> = app.talk_models().into_iter().map(|(_, _, m)| m).collect();
    assert_eq!(talk, ["gpt-4o"]);
    let image: Vec<String> = app
        .available_models()
        .into_iter()
        .map(|(_, _, m)| m)
        .collect();
    assert_eq!(image, models);

    app.talk_model = Some((pid, "gpt-image-1".into()));
    app.ensure_talk_model();
    assert_eq!(app.talk_model, Some((pid, "gpt-4o".into())));
}

// gpui-migration-and-groups AC-008 / AC-009。独立写入三级关系，测试 Core 的既有移动入口。
#[test]
fn moving_entries_expands_the_whole_destination_path_in_both_trees() {
    let (dir, mut app) = fixture();
    let assistant = app.talk_assistant.unwrap();
    app.new_topic();
    app.new_conversation();
    let topic = app.current_topic.unwrap();
    let conversation = app.current_conversation.unwrap();
    *topic_text(&mut app) = "生图草稿".into();
    *conversation_text(&mut app) = "聊天草稿".into();
    let mut image = Vec::new();
    let mut chat = Vec::new();
    for n in ["甲", "乙", "丙"] {
        image.push(app.db.create_topic_group(n).unwrap());
        chat.push(app.db.create_conversation_group(assistant, n).unwrap());
    }
    let peer = rusqlite::Connection::open(dir.path().join("core.db")).unwrap();
    for (table, ids) in [("topic_groups", &image), ("conversation_groups", &chat)] {
        for (i, id) in ids.iter().enumerate() {
            let parent = i.checked_sub(1).map(|n| ids[n]);
            peer.execute(
                &format!("UPDATE {table} SET parent_id=?1,collapsed=1 WHERE id=?2"),
                (parent, id),
            )
            .unwrap();
        }
    }
    app.reload_topic_groups();
    app.reload_conversation_groups();
    app.move_topic_to_group(topic, image[2]);
    app.move_conversation_to_group(conversation, chat[2]);
    assert!(app.topic_groups.iter().all(|g| !g.collapsed));
    assert!(app.conversation_groups.iter().all(|g| !g.collapsed));
    assert_eq!(app.current_topic, Some(topic));
    assert_eq!(app.current_conversation, Some(conversation));
    assert_eq!(topic_text(&mut app), "生图草稿");
    assert_eq!(conversation_text(&mut app), "聊天草稿");
    assert_eq!(app.db.get_topic(topic).unwrap().unwrap().group_id, image[2]);
    assert_eq!(
        app.db
            .get_conversation(conversation)
            .unwrap()
            .unwrap()
            .group_id,
        chat[2]
    );
    for table in ["topic_groups", "conversation_groups"] {
        assert_eq!(
            peer.query_row(
                &format!("SELECT count(*) FROM {table} WHERE collapsed=1"),
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
}

// gpui-migration-and-groups AC-008/009, BN-002/007/008.
#[test]
fn tree_visibility_destinations_and_subtree_moves_preserve_focus_and_drafts() {
    let (dir, mut app) = fixture();
    app.create_topic_group("甲");
    app.create_topic_group("乙");
    app.toggle_topic_group_collapsed(2);
    app.create_topic_group_under("同名", Some(2));
    app.create_topic_group_under("同名", Some(4));
    app.create_topic_group_under("末", Some(2));
    app.new_topic_in_group(Some(5));
    let active = app.current_topic;
    *topic_text(&mut app) = "保留".into();
    let revision = app.topic_drafts.revision;
    let rows = |app: &AppCore, mode| {
        app.topic_group_rows(mode)
            .iter()
            .map(|g| (g.id, g.depth, g.has_children))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rows(&app, GroupList::Sidebar),
        [
            (1, 0, false),
            (2, 0, true),
            (4, 1, true),
            (5, 2, false),
            (6, 1, false),
            (3, 0, false)
        ]
    );
    app.toggle_topic_group_collapsed(4);
    app.toggle_topic_group_collapsed(2);
    assert_eq!(
        rows(&app, GroupList::Sidebar),
        [(1, 0, false), (2, 0, true), (3, 0, false)]
    );
    assert_eq!(rows(&app, GroupList::Targets(None)).len(), 6);
    assert_eq!(
        rows(&app, GroupList::Targets(Some(4))),
        [(1, 0, false), (2, 0, true), (6, 1, false), (3, 0, false)]
    );
    app.toggle_topic_group_collapsed(2);
    assert!(!rows(&app, GroupList::Sidebar).iter().any(|g| g.0 == 5));
    app.toggle_topic_group_collapsed(3);
    app.move_topic_group(4, Some(3));
    assert_eq!(
        rows(&app, GroupList::Sidebar),
        [
            (1, 0, false),
            (2, 0, true),
            (6, 1, false),
            (3, 0, true),
            (4, 1, true)
        ]
    );
    app.delete_topic_group(3);
    assert_eq!(app.banner.as_deref(), Some("请先移走所有子分组"));
    assert_eq!(app.current_topic, active);
    assert_eq!(app.topic_drafts.revision, revision);
    assert_eq!(topic_text(&mut app), "保留");
    let (db, _) = Db::open(&dir.path().join("core.db")).unwrap();
    let reopened = AppCore::new(db, None, Arc::new(NoopNotifier));
    assert_eq!(
        rows(&app, GroupList::Sidebar),
        rows(&reopened, GroupList::Sidebar)
    );
    app.new_topic_in_group(Some(5));
    assert_eq!(app.current_topic, active);
    assert!(rows(&app, GroupList::Sidebar).iter().any(|g| g.0 == 5));
}

#[test]
fn conversation_trees_do_not_cross_assistants_and_expand_only_ancestors() {
    let (_dir, mut app) = fixture();
    let first = app.talk_assistant;
    app.create_conversation_group("甲");
    app.create_conversation_group_under("乙", Some(2));
    app.create_conversation_group_under("丙", Some(3));
    app.toggle_conversation_group_collapsed(3);
    app.toggle_conversation_group_collapsed(2);
    assert_eq!(app.conversation_group_rows(GroupList::Sidebar).len(), 2);
    app.new_conversation_in_group(Some(4));
    let selected = app.current_conversation;
    *conversation_text(&mut app) = "保留对话".into();
    let revision = app.conversation_drafts.revision;
    assert_eq!(
        app.conversation_group_rows(GroupList::Sidebar)
            .iter()
            .map(|g| g.depth)
            .collect::<Vec<_>>(),
        [0, 0, 1, 2]
    );
    app.toggle_conversation_group_collapsed(1);
    app.move_conversation_group(3, Some(1));
    assert_eq!(app.current_conversation, selected);
    assert_eq!(app.conversation_drafts.revision, revision);
    assert_eq!(conversation_text(&mut app), "保留对话");
    let before = app.conversation_groups.clone();
    assert!(!before[0].collapsed);
    app.add_assistant();
    app.select_assistant(app.settings_assistant);
    assert_eq!(
        app.conversation_group_rows(GroupList::Targets(None)).len(),
        1
    );
    app.move_conversation_group(3, None);
    assert!(app.banner.take().is_some());
    app.create_conversation_group_under("非法", Some(3));
    assert!(app.banner.take().is_some());
    assert_eq!(app.conversation_groups.len(), 1);
    app.select_assistant(first);
    assert_eq!(app.conversation_groups, before);
    assert_eq!(conversation_text(&mut app), "保留对话");
    assert_eq!(
        app.conversation_group_rows(GroupList::Targets(Some(3)))
            .iter()
            .map(|g| g.id)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    app.delete_conversation_group(3);
    assert_eq!(app.banner.as_deref(), Some("请先移走所有子分组"));
}

#[test]
fn group_traversal_is_iterative_even_for_deep_trees() {
    let (_dir, mut app) = fixture();
    app.topic_groups = (1..=10_000)
        .map(|id| TopicGroup {
            id,
            name: "深层".into(),
            is_default: id == 1,
            sort: id,
            collapsed: id == 15,
            parent_id: (id > 1).then_some(id - 1),
        })
        .collect();
    assert_eq!(app.topic_group_rows(GroupList::Sidebar).len(), 15);
    assert_eq!(
        app.topic_group_rows(GroupList::Targets(None))
            .last()
            .unwrap()
            .depth,
        9999
    );
    assert_eq!(app.topic_group_rows(GroupList::Targets(Some(90))).len(), 89);
}

// multimodal-chat-and-image-edit M1: Chat core control tests
#[test]
fn stop_chat_aborts_and_persists_accumulated_text_and_thinking() {
    let (_dir, mut app) = fixture();
    app.new_conversation();
    let conv_id = app.current_conversation.unwrap();
    let msg_id = app.db.add_chat_pending(conv_id).unwrap();
    app.chatting.insert(conv_id);
    app.pending_replies.insert(conv_id, msg_id);
    app.streaming.insert(msg_id, "partial content".into());
    app.streaming_thinking
        .insert(msg_id, "partial thoughts".into());
    let cancel = Arc::new(AtomicBool::new(false));
    app.chat_cancels.insert(conv_id, cancel.clone());

    app.stop_chat(conv_id);

    assert!(cancel.load(Ordering::Relaxed));
    assert!(!app.is_chatting());
    assert!(!app.streaming.contains_key(&msg_id));
    assert!(!app.streaming_thinking.contains_key(&msg_id));

    let msgs = app.db.list_chat_messages(conv_id).unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].status, Status::Interrupted);
    assert_eq!(msgs[0].content, "partial content");
    assert_eq!(msgs[0].thinking, "partial thoughts");

    // Late delta or done from worker thread should be ignored
    app.poll_jobs();
}

#[test]
fn regenerate_and_edit_resend_and_delete_message() {
    let (_dir, mut app) = fixture();
    let pid = app.providers[0].id;
    app.providers[0].base_url = "http://127.0.0.1:1".into();
    app.providers[0].api_key = "test-key".into();
    app.db.update_provider(&app.providers[0]).unwrap();
    app.new_conversation();
    let conv_id = app.current_conversation.unwrap();
    let _ = pid;

    // Send first turn
    *conversation_text(&mut app) = "q1".into();
    app.send_chat();
    // Simulate background finish
    let pending_id = *app.pending_replies.get(&conv_id).unwrap();
    app.finish_chat(
        conv_id,
        pending_id,
        ChatOutcome {
            http_status: Some(200),
            text: "a1".into(),
            thinking: "t1".into(),
            ..Default::default()
        },
    );

    let msgs = app.db.list_chat_messages(conv_id).unwrap();
    assert_eq!(msgs.len(), 2);
    let u1_id = msgs[0].id;
    let a1_id = msgs[1].id;
    assert_eq!(msgs[1].content, "a1");

    // Regenerate a1
    app.regenerate_chat(a1_id);
    assert!(app.is_chatting());
    let pending_a1_re = *app.pending_replies.get(&conv_id).unwrap();
    app.finish_chat(
        conv_id,
        pending_a1_re,
        ChatOutcome {
            http_status: Some(200),
            text: "a1_new".into(),
            thinking: "t1_new".into(),
            ..Default::default()
        },
    );
    let msgs = app.db.list_chat_messages(conv_id).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1].content, "a1_new");

    // Edit and resend u1
    app.edit_and_resend_chat(u1_id, "edited q1".into());
    assert!(app.is_chatting());
    let pending_a1_edited = *app.pending_replies.get(&conv_id).unwrap();
    app.finish_chat(
        conv_id,
        pending_a1_edited,
        ChatOutcome {
            http_status: Some(200),
            text: "edited a1".into(),
            ..Default::default()
        },
    );
    let msgs = app.db.list_chat_messages(conv_id).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].content, "edited q1");
    assert_eq!(msgs[1].content, "edited a1");

    // Delete single message
    app.delete_chat_message(msgs[1].id);
    let msgs_after_del = app.db.list_chat_messages(conv_id).unwrap();
    assert_eq!(msgs_after_del.len(), 1);
    assert_eq!(msgs_after_del[0].id, u1_id);
}

#[test]
fn chat_attachment_drafts_isolate_validate_and_send() {
    let (_dir, mut app) = fixture();
    let pid = app.providers[0].id;
    let mut p = app.providers[0].clone();
    p.base_url = "http://127.0.0.1:1".into();
    p.api_key = "k".into();
    app.db.update_provider(&p).unwrap();
    app.reload_providers();
    app.talk_model = Some((pid, "chat".into()));

    app.new_conversation();
    let c1 = app.current_conversation.unwrap();
    assert!(app.talk_send_blocker().is_some());

    // Reject empty and binary payloads
    assert!(!app.add_chat_attachment_bytes("empty.txt", b""));
    assert!(app.banner.as_deref().unwrap_or("").contains("空"));
    assert!(!app.add_chat_attachment_bytes("bin.dat", &[0, 1, 2, 0xff]));

    // Valid text attachment unblocks send even with empty text
    assert!(app.add_chat_attachment_bytes("spec.txt", b"hello attachment"));
    assert!(app.talk_send_blocker().is_none());

    // Isolation across conversations (create distinct second conversation)
    let aid = app.talk_assistant.unwrap();
    let c2 = app.db.create_conversation(aid).unwrap().id;
    app.reload_conversations();
    app.select_conversation(Some(c2));
    assert_ne!(c1, c2);
    assert!(app.chat_attachments_draft.get(Some(c2)).is_empty());
    assert!(app.talk_send_blocker().is_some());

    // Enforce max 10 attachments
    for i in 0..10 {
        assert!(app.add_chat_attachment_bytes(&format!("f{i}.txt"), b"ok"));
    }
    assert!(!app.add_chat_attachment_bytes("f10.txt", b"overflow"));
    assert!(app.banner.as_deref().unwrap_or("").contains("最多"));
    app.remove_chat_attachment(0);
    assert_eq!(app.chat_attachments_draft.get(Some(c2)).len(), 9);

    // Deleting c2 clears its attachment draft and preserves c1's
    app.delete_conversation(c2);
    assert_eq!(app.current_conversation, Some(c1));
    assert_eq!(app.chat_attachments_draft.get(Some(c1)).len(), 1);

    // Send attachment-only message on c1 and verify DB persistence + title fallback
    app.send_chat();
    assert!(app.chat_attachments_draft.get(Some(c1)).is_empty());
    let pending = *app.pending_replies.get(&c1).unwrap();
    app.finish_chat(
        c1,
        pending,
        ChatOutcome {
            http_status: Some(200),
            text: "收到".into(),
            ..Default::default()
        },
    );
    let msgs = app.db.list_chat_messages(c1).unwrap();
    assert_eq!(msgs[0].content, "");
    assert_eq!(msgs[0].attachments.len(), 1);
    assert_eq!(msgs[0].attachments[0].filename, "spec.txt");
    assert_eq!(
        app.db.get_conversation(c1).unwrap().unwrap().title,
        "spec.txt"
    );
}

#[test]
fn m3_image_mode_switching_model_filtering_and_persistence() {
    let (_dir, mut app) = fixture();
    let claude = app
        .db
        .add_provider(
            "Claude",
            "https://api.anthropic.com",
            "k",
            ProviderKind::Anthropic,
        )
        .unwrap();
    app.db
        .set_provider_models(claude, &["claude-3-opus".into()])
        .unwrap();
    app.reload_providers();

    // In Generate or Edit mode, available_models only includes OpenAI-compatible providers
    app.set_image_mode(ImageMode::Generate);
    let gen_models = app.available_models();
    assert!(!gen_models.iter().any(|(p, _, _)| *p == claude));

    app.set_image_mode(ImageMode::Edit);
    let edit_models = app.available_models();
    assert!(!edit_models.iter().any(|(p, _, _)| *p == claude));

    // In Chat mode, available_models includes all enabled providers (OpenAI, OpenAIChat, Anthropic)
    app.set_image_mode(ImageMode::Chat);
    let chat_models = app.available_models();
    assert!(chat_models.iter().any(|(p, _, _)| *p == claude));

    // Persistence on topic
    app.new_topic();
    let tid = app.current_topic.unwrap();
    app.set_image_mode(ImageMode::Edit);
    app.set_image_count(3);
    let topic_reloaded = app.db.get_topic(tid).unwrap().unwrap();
    assert_eq!(topic_reloaded.last_mode, ImageMode::Edit);
    assert_eq!(topic_reloaded.last_count, 3);
}

#[test]
fn m3_topic_references_draft_isolation_and_edit_blocker() {
    let (dir, mut app) = fixture();
    app.new_topic();
    let t1 = app.current_topic.unwrap();

    // Edit mode with no references should block send
    app.set_image_mode(ImageMode::Edit);
    *topic_text(&mut app) = "edit prompt".into();
    assert_eq!(app.send_blocker(), Some("请先添加至少一张参考图"));

    // Add a non-image file -> should reject
    let txt_file = dir.path().join("test.txt");
    std::fs::write(&txt_file, b"hello text").unwrap();
    assert!(!app.add_topic_reference_file(&txt_file));
    assert!(app.banner.as_deref().unwrap_or("").contains("图片"));
    assert!(app.topic_references_draft.references(Some(t1)).is_empty());

    // Add valid image file
    let png_bytes = storage::decode_base64(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
    )
    .unwrap();
    let png_file = dir.path().join("valid.png");
    std::fs::write(&png_file, &png_bytes).unwrap();
    assert!(app.add_topic_reference_file(&png_file));
    assert_eq!(app.topic_references_draft.references(Some(t1)).len(), 1);
    assert_eq!(app.send_blocker(), None);

    // Set invalid mask (not PNG, e.g. text file or gif)
    let bad_mask = dir.path().join("mask.txt");
    std::fs::write(&bad_mask, b"not a png").unwrap();
    assert!(!app.set_topic_mask_file(&bad_mask));
    assert!(app.topic_references_draft.mask(Some(t1)).is_none());

    // Set valid mask
    assert!(app.set_topic_mask_file(&png_file));
    assert!(app.topic_references_draft.mask(Some(t1)).is_some());

    // Switch topic: references are isolated
    let t2 = app.db.create_topic().unwrap().id;
    app.reload_topics();
    app.select_topic(Some(t2));
    assert!(app.topic_references_draft.references(Some(t2)).is_empty());
    assert!(app.topic_references_draft.mask(Some(t2)).is_none());

    // Select t1 back
    app.select_topic(Some(t1));
    assert_eq!(app.topic_references_draft.references(Some(t1)).len(), 1);
    assert!(app.topic_references_draft.mask(Some(t1)).is_some());

    // Remove reference
    app.remove_topic_reference(0);
    assert!(app.topic_references_draft.references(Some(t1)).is_empty());
    assert_eq!(app.send_blocker(), Some("请先添加至少一张参考图"));
}

#[test]
fn m4_search_jump_theme_and_markdown_export() {
    use crate::db::{NewAttachment, SearchKind, ThemePreference};
    use crate::storage::AttachmentKind;
    use crate::title::TitleSource;

    let (dir, mut app) = fixture();
    assert_eq!(app.settings.ui_theme, ThemePreference::Light);
    app.set_theme(ThemePreference::Dark);
    assert_eq!(
        app.db.load_settings().unwrap().ui_theme,
        ThemePreference::Dark
    );

    // Seed topic & second-assistant conversation
    let pid = app.providers[0].id;
    let topic = app.db.create_topic().unwrap();
    app.db
        .set_topic_title(topic.id, "星空海报", TitleSource::Manual, None)
        .unwrap();

    let a2 = app.db.add_assistant("代码专家", "你是专家").unwrap();
    app.reload_assistants();
    let conv = app.db.create_conversation(a2).unwrap();
    app.db
        .set_conversation_title(conv.id, "并发排查", TitleSource::Manual, None)
        .unwrap();
    app.db
        .add_chat_user_with_attachments(
            conv.id,
            "为什么会死锁？",
            pid,
            "chat",
            r#"{"secret":"should-not-export"}"#,
            &[NewAttachment {
                kind: AttachmentKind::Text,
                filename: "lock.rs".into(),
                mime_type: "text/plain".into(),
                local_path: "/tmp/lock.rs".into(),
                size_bytes: 128,
                width: None,
                height: None,
            }],
        )
        .unwrap();
    let reply_id = app.db.add_chat_pending(conv.id).unwrap();
    app.db
        .finish_chat_ex(
            reply_id,
            Status::Success,
            "因为锁顺序不一致",
            Some(200),
            None,
            "先检查 A 锁再检查 B 锁",
            None,
            Some(10),
            Some(20),
        )
        .unwrap();

    // Jump to conversation hit across assistant
    let hits = app.search("死锁");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, SearchKind::Conversation);
    app.jump_to_search_hit(&hits[0]);
    assert_eq!(app.page, Page::Talk);
    assert_eq!(app.talk_assistant, Some(a2));
    assert_eq!(app.current_conversation, Some(conv.id));

    // Export Markdown and verify structure & zero request_json / API key leak
    let md_path = dir.path().join("exported.md");
    let before = chrono::Local::now().timestamp();
    app.export_current_conversation(&md_path).unwrap();
    let md = std::fs::read_to_string(&md_path).unwrap();
    let exported = md
        .lines()
        .find_map(|s| s.strip_prefix("- 导出时间："))
        .expect("缺少实际导出时间");
    let stamp = chrono::DateTime::parse_from_rfc3339(exported)
        .unwrap()
        .timestamp();
    assert!((before..=chrono::Local::now().timestamp()).contains(&stamp));
    let saved = app.conversations.iter().find(|c| c.id == conv.id).unwrap();
    assert!(md.contains(&format!("更新时间：{}", saved.updated_at)));
    assert!(md.contains("# 并发排查"));
    assert!(md.contains("代码专家"));
    assert!(md.contains("lock.rs"));
    assert!(md.contains("<details>"));
    assert!(md.contains("先检查 A 锁再检查 B 锁"));
    assert!(md.contains("因为锁顺序不一致"));
    assert!(!md.contains("should-not-export"));

    // Jump to topic hit
    let topic_hits = app.search("星空");
    assert_eq!(topic_hits.len(), 1);
    app.jump_to_search_hit(&topic_hits[0]);
    assert_eq!(app.page, Page::Chat);
    assert_eq!(app.current_topic, Some(topic.id));
}

#[test]
fn m3_generate_and_edit_auto_carry_previous_image_context() {
    use crate::db::{AssistantResult, ImageMode, ImageRecord, SentRequest};

    let (dir, mut app) = fixture();
    let pid = app.providers[0].id;
    let topic = app.db.create_topic().unwrap();
    app.reload_topics();
    app.select_topic(Some(topic.id));

    // Create a real saved image from Turn 1
    let img1 = dir.path().join("turn1.png");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 200, 120, 255]))
        .save(&img1)
        .unwrap();
    let u1 = app
        .db
        .add_user_message(
            topic.id,
            "门户系统全貌",
            &SentRequest {
                provider_id: pid,
                model_id: "gpt-image-2.6".into(),
                size: "1024x1024".into(),
                request_json: "{}".into(),
            },
        )
        .unwrap();
    let a1 = app.db.add_pending_assistant(topic.id, u1).unwrap();
    app.db
        .finish_assistant(
            a1,
            &AssistantResult {
                status: Status::Success,
                http_status: Some(200),
                response_body: Some("{}".into()),
                error: None,
                failures: Vec::new(),
                images: vec![ImageRecord {
                    local_path: img1.display().to_string(),
                    format: "PNG".into(),
                    width: Some(4),
                    height: Some(4),
                    source_field: "b64_json".into(),
                    origin: None,
                }],
            },
        )
        .unwrap();
    app.reload_messages();

    // Edit mode without manual reference should be unblocked because Turn 1 has a valid image
    app.set_image_mode(ImageMode::Edit);
    *topic_text(&mut app) = "去掉左侧菜单".into();
    assert_eq!(app.send_blocker(), None);

    // Generate mode with image_carry_context=true auto-carries Turn 1 image into Edit mode
    app.set_image_mode(ImageMode::Generate);
    assert!(app.image_carry_context);
    app.send();
    let msgs = app.db.list_messages(topic.id).unwrap();
    let u2 = &msgs[2];
    assert_eq!(u2.mode, ImageMode::Edit);
    assert_eq!(u2.references.len(), 1);
    assert_eq!(u2.references[0].local_path, img1.display().to_string());

    // Turning off image_carry_context keeps Generate mode with no references
    app.generating.clear();
    app.image_carry_context = false;
    *topic_text(&mut app) = "全新画一张".into();
    app.send();
    let msgs2 = app.db.list_messages(topic.id).unwrap();
    let u3 = msgs2
        .iter()
        .rev()
        .find(|m| m.role == crate::db::Role::User)
        .unwrap();
    assert_eq!(u3.mode, ImageMode::Generate);
    assert!(u3.references.is_empty());
}

#[test]
fn m5_cross_provider_image_history_requires_consent_before_write() {
    use crate::db::{AssistantResult, ImageMode, SentRequest};

    let (_dir, mut app) = fixture();
    let first = app.providers[0].id;
    let second = app
        .db
        .add_provider("第二供应商", "", "", ProviderKind::OpenAI)
        .unwrap();
    app.db
        .set_provider_models(second, &["chat-2".into()])
        .unwrap();
    app.reload_providers();
    app.new_topic();
    let topic = app.current_topic.unwrap();
    let user = app
        .db
        .add_user_message(
            topic,
            "首轮视觉需求",
            &SentRequest {
                provider_id: first,
                model_id: "chat-1".into(),
                size: "1024x1024".into(),
                request_json: "{}".into(),
            },
        )
        .unwrap();
    let assistant = app.db.add_pending_assistant(topic, user).unwrap();
    app.db
        .finish_assistant_ex(
            assistant,
            &AssistantResult {
                status: Status::Success,
                http_status: Some(200),
                response_body: Some("{}".into()),
                error: None,
                failures: vec![],
                images: vec![],
            },
            Some("首轮回复"),
        )
        .unwrap();
    app.reload_messages();
    app.set_image_mode(ImageMode::Chat);
    app.set_image_model((second, "chat-2".into()));
    *topic_text(&mut app) = "第二轮需求".into();
    let before = app.db.list_messages(topic).unwrap();

    app.send();
    assert!(app.image_send_prompt.is_some());
    assert_eq!(app.db.list_messages(topic).unwrap(), before);

    app.cancel_image_send();
    assert!(app.image_send_prompt.is_none());
    assert_eq!(app.db.list_messages(topic).unwrap(), before);

    app.send();
    app.confirm_image_send();
    assert!(app.image_send_prompt.is_none());
    assert_eq!(app.db.list_messages(topic).unwrap().len(), before.len() + 2);
}

// multimodal-chat-and-image-edit AC-008 / BN-006
#[test]
fn m5_chat_retry_invalid_provider_keeps_answer_and_draft() {
    let (_dir, mut app) = fixture();
    app.new_conversation();
    let cid = app.current_conversation.unwrap();
    let uid = app
        .db
        .add_chat_user(
            cid,
            "库存 60 件，每天发 12 件，能用几天？",
            app.providers[0].id,
            "text",
            "{}",
        )
        .unwrap();
    let aid = app.db.add_chat_pending(cid).unwrap();
    app.db
        .finish_chat(aid, Status::Success, "60 ÷ 12 = 5 天。", Some(200), None)
        .unwrap();
    app.reload_chat_messages();
    let original = app.chat_messages.clone();
    *conversation_text(&mut app) = "还需保留两天安全库存。".into();
    app.edit_and_resend_chat(uid, "若每天发 15 件呢？".into());
    assert_eq!(app.db.list_chat_messages(cid).unwrap(), original);
    assert_eq!(conversation_text(&mut app), "还需保留两天安全库存。");
    assert!(app.banner.is_some() && !app.is_chatting());
}

#[test]
fn m5_image_retry_preflight_preserves_prompt_and_result() {
    let (_dir, mut app) = fixture();
    app.new_topic();
    let tid = app.current_topic.unwrap();
    let uid = app
        .db
        .add_user_message(
            tid,
            "仓储手册封面，蓝色物流箱",
            &crate::db::SentRequest {
                provider_id: app.providers[0].id,
                model_id: "text".into(),
                size: "1024x1024".into(),
                request_json: "{}".into(),
            },
        )
        .unwrap();
    let id = app.db.add_pending_assistant(tid, uid).unwrap();
    app.db
        .finish_assistant_ex(
            id,
            &crate::db::AssistantResult {
                status: Status::Success,
                http_status: Some(200),
                response_body: None,
                error: None,
                failures: vec![],
                images: vec![],
            },
            Some("封面设计：蓝色物流箱，白色背景。"),
        )
        .unwrap();
    app.reload_messages();
    let original = app.messages.clone();
    app.edit_and_retry_image(uid, "改成橙色物流箱".into());
    assert_eq!(app.db.list_messages(tid).unwrap(), original);
    assert!(!app.is_generating() && app.banner.is_some());
}

#[test]
fn m5_pair_fork_skips_orphan_even_after_reopen_and_fork() {
    let (dir, mut app) = fixture();
    app.new_conversation();
    let cid = app.current_conversation.unwrap();
    let mut ids = vec![];
    for (q, a) in [
        ("12件每天，7天要备多少？", "84件。"),
        ("改成5天？", "60件。"),
    ] {
        ids.push(app.db.add_chat_user(cid, q, 1, "text", "{}").unwrap());
        let id = app.db.add_chat_pending(cid).unwrap();
        app.db
            .finish_chat(id, Status::Success, a, Some(200), None)
            .unwrap();
        ids.push(id);
    }
    app.db.delete_chat_message(ids[1]).unwrap();
    app.db.delete_chat_message(ids[2]).unwrap();
    let fork = app.db.fork_conversation_up_to(cid, ids[3]).unwrap();
    let (db, _) = Db::open(&dir.path().join("core.db")).unwrap();
    for id in [cid, fork.id] {
        let saved = db.list_chat_messages(id).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(
            api::build_multimodal_history(&saved, "重新计算安全库存", &[], None).len(),
            1
        );
    }
}

#[test]
fn m5_topic_state_reselect_uses_saved_selection_and_reverts_write_failure() {
    let (dir, mut app) = fixture();
    app.new_topic();
    let id = app.current_topic.unwrap();
    app.set_image_mode(ImageMode::Edit);
    app.set_image_count(3);
    app.select_topic(Some(id));
    assert_eq!((app.image_mode, app.image_count), (ImageMode::Edit, 3));
    let peer = rusqlite::Connection::open(dir.path().join("core.db")).unwrap();
    peer.execute_batch("CREATE TRIGGER reject_options BEFORE UPDATE ON topics BEGIN SELECT RAISE(ABORT,'blocked'); END;").unwrap();
    app.set_image_count(2);
    assert_eq!(app.image_count, 3);
    assert!(app.banner.as_deref().unwrap().contains("blocked"));
    app.select_topic(Some(id));
    assert_eq!(app.image_count, 3);
}

#[test]
fn m5_topic_state_each_topic_restores_carry_without_inheriting_previous() {
    let (dir, mut app) = fixture();
    app.new_topic();
    let id = app.current_topic.unwrap();
    let peer = rusqlite::Connection::open(dir.path().join("core.db")).unwrap();
    peer.execute(
        "INSERT INTO preferences(key,value) VALUES (?1,'0')",
        [format!("image_carry_context:{id}")],
    )
    .unwrap();
    let other = app.db.create_topic().unwrap().id;
    app.reload_topics();
    app.select_topic(Some(id));
    assert!(!app.image_carry_context);
    app.select_topic(Some(other));
    assert!(app.image_carry_context);
    app.select_topic(Some(id));
    assert!(!app.image_carry_context);
}

#[test]
fn m5_attachment_total_checked_before_import_and_copy() {
    let (dir, mut app) = fixture();
    let path = dir.path().join("inventory.csv");
    let text = b"stock,days\n60,5\n";
    std::fs::write(&path, text).unwrap();
    let active = app.current_conversation;
    let limit = storage::MAX_TOTAL_ATTACHMENT_BYTES as u64;
    assert!(app.add_chat_attachment_bytes("stock.csv", text));
    app.chat_attachments_draft.get_mut(active)[0].size_bytes = limit - text.len() as u64 + 1;
    // 拒绝的附件不可触及落盘目录。
    let copies = app.db.attachments_dir();
    std::fs::rename(&copies, dir.path().join("existing")).unwrap();
    assert!(!app.add_chat_attachment_file(&path));
    assert!(app.banner.as_deref().unwrap().contains("40 MB"));
    assert!(!copies.exists());
    assert_eq!(app.chat_attachments_draft.get(active).len(), 1);
    app.chat_attachments_draft.get_mut(active)[0].size_bytes -= 1;
    assert!(app.add_chat_attachment_file(&path));
    assert_eq!(app.chat_attachments_draft.total_bytes(active), limit);
    assert!(!app.add_chat_attachment_bytes("extra.txt", b"x"));
    assert_eq!(std::fs::read_dir(&copies).unwrap().count(), 1);
    assert_eq!(std::fs::read(&path).unwrap(), text);
}
