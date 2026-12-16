// gpui-migration-and-groups AC-002 / BN-002
use super::*;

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
