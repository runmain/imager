//! Phase 2 acceptance tests; fixtures never contact an upstream API.
use super::*;
use crate::core::Page;
use gpui::{EntityInputHandler, TestAppContext, VisualTestContext, point};
use gpui::{px, size};

fn fixture(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<ImagerView>, VisualTestContext) {
    // Core 使用独立线程处理阻塞 I/O，允许这些线程唤醒真实 GPUI 通知通道。
    cx.update(|cx| cx.background_executor().allow_parking());
    cx.update(gpui_component::init);
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = Db::open(&dir.path().join("phase2.db")).unwrap();
    let mut view = None;
    let handle = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        let app = cx.new(|cx| ImagerView::new(db, None, window, cx));
        view = Some(app.clone());
        gpui_component::Root::new(app, window, cx)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    settle(&mut visual);
    (dir, view.unwrap(), visual)
}

fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
}

fn edit(
    view: &Entity<ImagerView>,
    scope: composer::ComposerScope,
    text: &str,
    cx: &mut VisualTestContext,
) {
    let input = view.read_with(cx, |v, cx| v.composer(scope).read(cx).input.clone());
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.replace_text_in_range(None, text, window, cx);
        })
    });
    settle(cx);
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn unavailable_window_handle_keeps_the_dock_visible(cx: &mut TestAppContext) {
    let (_dir, _view, mut cx) = fixture(cx);
    let mut dock_hidden = false;
    let hidden = cx.update(|window, _| try_hide_to_tray(window, || dock_hidden = true));
    assert!(!dock_hidden);
    assert!(!hidden);
}

#[gpui::test]
fn gpui_navigation_and_long_composers_stay_inside_the_viewport(cx: &mut TestAppContext) {
    // gpui-migration-and-groups AC-001 / AC-006 / BN-001
    let (_dir, view, mut cx) = fixture(cx);
    for (page, scope, card, send) in [
        (
            Page::Chat,
            composer::ComposerScope::Image,
            "image-composer",
            "image-send",
        ),
        (
            Page::Talk,
            composer::ComposerScope::Chat,
            "chat-composer",
            "chat-send",
        ),
    ] {
        let nav = match page {
            Page::Chat => "nav-image",
            Page::Talk => "nav-chat",
            _ => unreachable!(),
        };
        let bounds = cx.debug_bounds(nav).expect("navigation must be painted");
        cx.simulate_click(bounds.center(), Default::default());
        assert_eq!(view.read_with(&cx, |v, _| v.core.page), page);
        settle(&mut cx);
        edit(&view, scope, &"中文 long line\n".repeat(80), &mut cx);
        for height in [600., 820., 1400.] {
            cx.simulate_resize(size(px(900.), px(height)));
            settle(&mut cx);
            let outer = cx.debug_bounds(card).expect("composer must be painted");
            let button = cx.debug_bounds(send).expect("send button must be painted");
            assert!(outer.size.height <= px(composer::composer_max_height(height) + 0.1));
            assert!(outer.top() >= px(0.) && outer.bottom() <= px(height));
            assert!(button.left() >= outer.left() && button.right() <= outer.right());
            assert!(button.top() >= outer.top() && button.bottom() <= outer.bottom());
            view.read_with(&cx, |v, cx| {
                let input = v.composer(scope).read(cx).input.read(cx);
                assert!(input.content_height_f64() > f64::from(f32::from(outer.size.height)));
                assert!(
                    input.visible_row_range().unwrap().len() < 80,
                    "textarea must scroll internally"
                );
            });
        }
    }
    let settings = cx.debug_bounds("nav-settings").unwrap();
    cx.simulate_click(settings.center(), Default::default());
    settle(&mut cx);
    assert_eq!(view.read_with(&cx, |v, _| v.core.page), Page::Settings);
}

#[gpui::test]
fn gpui_deleted_drafts_do_not_return_after_new_topic_or_conversation(cx: &mut TestAppContext) {
    // gpui-migration-and-groups AC-002 / BN-002
    let (_dir, view, mut cx) = fixture(cx);
    for scope in [
        composer::ComposerScope::Image,
        composer::ComposerScope::Chat,
    ] {
        cx.update(|_, cx| {
            view.update(cx, |v, cx| {
                match scope {
                    composer::ComposerScope::Image => {
                        v.core.new_topic();
                        v.core.page = Page::Chat;
                    }
                    composer::ComposerScope::Chat => {
                        v.core.new_conversation();
                        v.core.page = Page::Talk;
                    }
                }

                cx.notify();
            })
        });
        settle(&mut cx);
        edit(&view, scope, &"deleted draft\n".repeat(80), &mut cx);
        cx.update(|_, cx| {
            view.update(cx, |v, cx| {
                match scope {
                    composer::ComposerScope::Image => {
                        let old = v.core.current_topic.unwrap();
                        assert!(!v.core.topic_drafts.get(Some(old)).is_empty());
                        v.core.delete_topic(old);
                        v.core.new_topic();
                        assert_eq!(v.core.topic_drafts.get(Some(old)), "");
                    }
                    composer::ComposerScope::Chat => {
                        let old = v.core.current_conversation.unwrap();
                        assert!(!v.core.conversation_drafts.get(Some(old)).is_empty());
                        v.core.delete_conversation(old);
                        v.core.new_conversation();
                        assert_eq!(v.core.conversation_drafts.get(Some(old)), "");
                    }
                }
                cx.notify();
            })
        });
        settle(&mut cx);
        view.read_with(&cx, |v, cx| {
            let composer = v.composer(scope).read(cx);
            assert_eq!(composer.input.read(cx).value(), "");
            assert_eq!(
                composer.input.read(cx).scroll_offset(),
                point(px(0.), px(0.))
            );
            let revision = match scope {
                composer::ComposerScope::Image => v.core.topic_drafts.revision,
                composer::ComposerScope::Chat => v.core.conversation_drafts.revision,
            };
            assert_eq!(composer.last_synced_revision, revision);
        });
    }
}

#[gpui::test]
fn gpui_group_modal_chain_persists_and_rehomes_members(cx: &mut TestAppContext) {
    // gpui-migration-and-groups AC-004 / AC-005 / BN-003
    let (_dir, view, mut cx) = fixture(cx);
    for scope in [GroupScope::Image, GroupScope::Chat] {
        view.update(&mut cx, |v, cx| {
            v.core.page = match scope {
                GroupScope::Image => Page::Chat,
                GroupScope::Chat => {
                    v.core.talk_tab = crate::core::TalkTab::Conversations;
                    Page::Talk
                }
            };
            cx.notify();
        });
        settle(&mut cx);
        let button = cx.debug_bounds("new-group").expect("group creation action");
        cx.simulate_click(button.center(), Default::default());
        settle(&mut cx);
        view.read_with(&cx, |v, _| assert!(v.create_group.is_some()));
        cx.simulate_keystrokes("enter");
        settle(&mut cx);
        view.read_with(&cx, |v, _| {
            assert!(v.create_group.is_some(), "empty group must not be saved")
        });
        cx.simulate_input("images");
        cx.simulate_keystrokes("enter");
        settle(&mut cx);
        let id = view.read_with(&cx, |v, _| {
            assert!(v.create_group.is_none());
            let groups = v.groups(scope);
            assert_eq!(groups.len(), 2);
            assert!(groups[0].is_default);
            assert_eq!(groups[1].name, "images");
            groups[1].id
        });
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.open_rename(scope.rename_target(id), "images".into(), window, cx);
            })
        });
        settle(&mut cx);
        let rename = view.read_with(&cx, |v, _| v.rename_input.as_ref().unwrap().input.clone());
        cx.update(|window, cx| {
            rename.update(cx, |i, cx| {
                i.replace_text_in_range(Some(0..6), "新画集", window, cx)
            })
        });
        cx.simulate_keystrokes("enter");
        settle(&mut cx);
        let target = cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                assert_eq!(v.groups(scope)[1].name, "新画集");
                let default = v.groups(scope)[0].id;
                v.new_in_group(scope, Some(default), window, cx);
                v.toggle_group(scope, id, cx);
                assert!(v.groups(scope)[1].collapsed);
                let target = match scope {
                    GroupScope::Image => {
                        assert!(v.core.db.list_topic_groups().unwrap()[1].collapsed);
                        MoveTarget::Topic(v.core.current_topic.unwrap())
                    }
                    GroupScope::Chat => {
                        assert!(
                            v.core
                                .db
                                .list_conversation_groups(v.core.talk_assistant.unwrap())
                                .unwrap()[1]
                                .collapsed
                        );
                        MoveTarget::Conversation(v.core.current_conversation.unwrap())
                    }
                };
                v.open_move_group(target, default, cx);
                target
            })
        });
        settle(&mut cx);
        let destination = cx.debug_bounds("move-destination").unwrap();
        cx.simulate_click(destination.center(), Default::default());
        settle(&mut cx);
        view.update(&mut cx, |v, cx| {
            assert!(v.move_group.is_none());
            assert!(!v.groups(scope)[1].collapsed);
            assert_eq!(membership(v, target), id);
            v.open_confirm(scope.delete_confirm(id), cx);
        });
        settle(&mut cx);
        let delete = cx.debug_bounds("confirm-delete").unwrap();
        cx.simulate_click(delete.center(), Default::default());
        settle(&mut cx);
        view.read_with(&cx, |v, _| {
            let groups = v.groups(scope);
            assert_eq!(groups.len(), 1);
            assert!(groups[0].is_default);
            assert_eq!(membership(v, target), groups[0].id);
        });
    }
}

fn membership(v: &ImagerView, target: MoveTarget) -> i64 {
    match target {
        MoveTarget::Topic(t) => v.core.db.get_topic(t).unwrap().unwrap().group_id,
        MoveTarget::Conversation(c) => v.core.db.get_conversation(c).unwrap().unwrap().group_id,
        MoveTarget::TopicGroup(_) | MoveTarget::ConversationGroup(_) => {
            panic!("预期话题或对话，实际为 {target:?}")
        }
    }
}

// gpui-migration-and-groups BN-007/008：直接调用弹窗入口也必须守住菜单的约束。
#[gpui::test]
fn tree_v4_protect_default_and_reject_stale_targets(cx: &mut TestAppContext) {
    let (_dir, view, mut cx) = fixture(cx);
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            let owner = v.core.talk_assistant.unwrap();
            let other = v.core.db.add_assistant("第二助手", "").unwrap();
            let parent = v.core.db.create_conversation_group(owner, "父").unwrap();
            let child = v
                .core
                .db
                .create_conversation_group_under(owner, "子", Some(parent))
                .unwrap();
            v.core.reload_conversation_groups();
            let before = v.core.conversation_groups.clone();
            let home = v.core.db.default_conversation_group_id(owner).unwrap();
            for target in [
                MoveTarget::TopicGroup(v.core.db.default_topic_group_id().unwrap()),
                MoveTarget::ConversationGroup(home),
            ] {
                v.open_move_group(target, home, cx);
                assert!(!v.has_modal(), "默认组不应进入移动弹窗：{target:?}");
            }
            v.open_confirm(Confirm::DeleteConversationGroup(parent), cx);
            assert!(!v.has_modal());
            assert_eq!(v.core.banner.as_deref(), Some("请先移走所有子分组"));
            v.open_move_group(MoveTarget::ConversationGroup(parent), parent, cx);
            for invalid in [
                parent,
                child,
                v.core.db.default_conversation_group_id(other).unwrap(),
            ] {
                v.submit_move_group(invalid, cx);
                assert!(v.move_group.is_some());
                assert_eq!(v.core.db.list_conversation_groups(owner).unwrap(), before);
            }
            v.open_move_group(MoveTarget::ConversationGroup(child), child, cx);
            v.core.select_assistant(Some(other));
            v.submit_move_group_to(None, cx);
            assert_eq!(v.core.db.list_conversation_groups(owner).unwrap(), before);
            assert_eq!(v.core.db.list_conversation_groups(other).unwrap().len(), 1);
            v.cancel_modal(window, cx);
        })
    });
}

#[gpui::test]
fn enter_respects_modifiers_ime_blockers_and_submits_once(cx: &mut TestAppContext) {
    let (_dir, view, mut cx) = fixture(cx);
    let scope = composer::ComposerScope::Chat;
    view.update(&mut cx, |v, cx| {
        v.core.page = Page::Talk;
        cx.notify()
    });
    settle(&mut cx);
    edit(&view, scope, "hi", &mut cx);
    cx.simulate_keystrokes("enter");
    assert!(view.read_with(&cx, |v, _| v.core.current_conversation.is_none()));
    view.update(&mut cx, |v, cx| {
        let provider = v
            .core
            .db
            .add_provider("offline", "", "", crate::db::ProviderKind::OpenAI)
            .unwrap();
        v.core
            .db
            .set_provider_models(provider, &["text".into()])
            .unwrap();
        v.core.reload_providers();
        v.core.ensure_talk_model();
        cx.notify();
    });
    cx.simulate_keystrokes("shift-enter cmd-enter");
    let input = view.read_with(&cx, |v, cx| v.chat_composer.read(cx).input.clone());
    assert_eq!(input.read_with(&cx, |i, _| i.value()), "hi\n");
    cx.update(|w, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "ni", Some(2..2), w, cx)
        })
    });
    cx.simulate_keystrokes("enter");
    assert!(view.read_with(&cx, |v, _| v.core.current_conversation.is_none()));
    cx.update(|w, cx| input.update(cx, |i, cx| i.replace_text_in_range(None, "你", w, cx)));
    cx.simulate_keystrokes("enter");
    settle(&mut cx);
    view.read_with(&cx, |v, cx| {
        let id = v.core.current_conversation.unwrap();
        let messages = v.core.db.list_chat_messages(id).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content, "hi\n你");
        assert_eq!(v.chat_composer.read(cx).input.read(cx).value(), "");
    });
}

#[gpui::test]
fn long_drafts_can_be_sent_by_click_and_return_to_initial_height(cx: &mut TestAppContext) {
    let (_dir, view, mut cx) = fixture(cx);
    view.update(&mut cx, |v, cx| {
        let provider = v
            .core
            .db
            .add_provider("offline", "", "", crate::db::ProviderKind::OpenAI)
            .unwrap();
        v.core.set_models(provider, vec!["text".to_owned()]);
        v.core.reload_providers();
        v.core.ensure_chat_model();
        v.core.set_font_size(18);
        cx.notify();
    });
    for (scope, page, card, send) in [
        (
            ComposerScope::Image,
            Page::Chat,
            "image-composer",
            "image-send",
        ),
        (
            ComposerScope::Chat,
            Page::Talk,
            "chat-composer",
            "chat-send",
        ),
    ] {
        view.update(&mut cx, |v, cx| v.navigate(page, cx));
        settle(&mut cx);
        let original = cx.debug_bounds(card).unwrap();
        let text = "长文本 test\n".repeat(80);
        edit(&view, scope, &text, &mut cx);
        let outer = cx.debug_bounds(card).unwrap();
        assert!(
            outer.size.height > original.size.height,
            "{original:?} -> {outer:?}"
        );
        let button = cx.debug_bounds(send).unwrap();
        assert!(button.size.width > px(0.) && button.size.height > px(0.));
        assert!(button.right() <= px(900.) && button.bottom() <= px(600.));
        view.read_with(&cx, |v, cx| {
            let input = v.composer(scope).read(cx).input.read(cx);
            let bounds = input.input_bounds();
            assert!(bounds.left() >= outer.left() && bounds.right() <= outer.right());
            assert!(outer.right() - bounds.right() <= px(12.));
            assert!(bounds.bottom() <= button.top());
            assert!(bounds.top() >= outer.top() && bounds.bottom() <= outer.bottom());
            assert!(
                input.scroll_offset().y < px(0.),
                "caret follows the pasted text"
            );
        });
        cx.simulate_click(button.center(), Default::default());
        settle(&mut cx);
        view.read_with(&cx, |v, cx| {
            let saved = match scope {
                ComposerScope::Image => v
                    .core
                    .db
                    .list_messages(v.core.current_topic.unwrap())
                    .unwrap()[0]
                    .content
                    .clone(),
                ComposerScope::Chat => v
                    .core
                    .db
                    .list_chat_messages(v.core.current_conversation.unwrap())
                    .unwrap()[0]
                    .content
                    .clone(),
            };
            assert_eq!(saved, text.trim());
            assert_eq!(v.composer(scope).read(cx).input.read(cx).value(), "");
        });
        assert_eq!(
            cx.debug_bounds(card).unwrap().size.height,
            original.size.height
        );
    }
}

#[gpui::test]
fn cancel_and_default_group_protection(cx: &mut TestAppContext) {
    let (_dir, view, mut cx) = fixture(cx);
    let new_group = cx.debug_bounds("new-group").unwrap();
    cx.simulate_click(new_group.center(), Default::default());
    settle(&mut cx);
    cx.simulate_input("discard");
    cx.simulate_keystrokes("escape");
    settle(&mut cx);
    view.update(&mut cx, |v, cx| {
        assert!(!v.has_modal());
        assert_eq!(v.core.db.list_topic_groups().unwrap().len(), 1);
        for protected in [
            Confirm::DeleteTopicGroup(v.core.topic_groups[0].id),
            Confirm::DeleteConversationGroup(v.core.conversation_groups[0].id),
            Confirm::DeleteAssistant(v.core.assistants[0].id),
        ] {
            v.open_confirm(protected, cx);
            assert!(
                v.core.confirm.is_none(),
                "unexpected deletion: {protected:?}"
            );
        }
    });
}

#[gpui::test]
fn clipboard_and_replacement_toast(cx: &mut TestAppContext) {
    let (dir, view, mut cx) = fixture(cx);
    view.update(&mut cx, |v, cx| v.copy_text("正文".into(), "已复制", cx));
    settle(&mut cx);
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("正文")
    );
    cx.executor().advance_clock(Duration::from_secs(1));
    let path = dir.path().join("rgba.png");
    let rgba = image::RgbaImage::from_pixel(2, 2, image::Rgba([12, 34, 56, 99]));
    rgba.save(&path).unwrap();
    view.update(&mut cx, |v, cx| {
        v.copy_image_file(path.to_string_lossy().into_owned(), cx)
    });
    settle(&mut cx);
    let item = cx.read_from_clipboard().unwrap();
    let gpui::ClipboardEntry::Image(image) = &item.entries[0] else {
        panic!("not an image")
    };
    assert_eq!(image.format, gpui::ImageFormat::Png);
    assert_eq!(
        image::load_from_memory(&image.bytes).unwrap().to_rgba8(),
        rgba
    );
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut cx);
    view.read_with(&cx, |v, _| {
        assert_eq!(v.toast.as_ref().unwrap().text, "图片已复制")
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(&mut cx);
    view.read_with(&cx, |v, _| assert!(v.toast.is_none()));
}
