//! gpui-migration-and-groups：驱动真实 Root 与控件，独立 SQLite 连接复核落盘结果。
//! 只使用临时目录、回环 HTTP 和 GPUI 测试平台；不轮询 Core 或直接注入后台结果。
mod common;

use common::{MockServer, Reply, tiny_png};
use gpui::{
    Bounds, Entity, EntityInputHandler, Pixels, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, prelude::*, px, size,
};
use gpui_component::{ActiveTheme, Root, ThemeMode};
use imageclient::{
    core::{AppCore, Fetch, TalkTab},
    db::{Db, ProviderKind, Role, Status},
    gpui_ui::{GroupScope, ImagerView, MoveTarget, composer::ComposerScope, theme},
};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const TOKEN: &str = "local-mock-only";
const MARKDOWN: &str =
    "# 标题\n\n回复 **正文**\n\n|列|说明|\n|---|---|\n|值|内容|\n\n~~~rust\nfn main() {}\n~~~";

fn provider(db: &Db, server: &MockServer, kind: ProviderKind, models: &[&str]) -> i64 {
    let id = db
        .add_provider(kind.label(), &server.base, TOKEN, kind)
        .unwrap();
    db.set_provider_models(
        id,
        &models.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
    )
    .unwrap();
    id
}

fn gateway() -> MockServer {
    let png = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, tiny_png());
    MockServer::start(vec![
        (
            "/images/generations",
            Reply::json(200, &json!({"data":[{"b64_json":png}]}).to_string()),
        ),
        (
            "/responses",
            Reply::sse(&[
                (
                    "response.output_text.delta",
                    r##"{"type":"response.output_text.delta","delta":"# 标题\n\n"}"##,
                ),
                (
                    "response.output_text.delta",
                    r##"{"type":"response.output_text.delta","delta":"回复 **正文**\n\n|列|说明|\n|---|---|\n|值|内容|\n\n~~~rust\nfn main() {}\n~~~"}"##,
                ),
                (
                    "response.completed",
                    r##"{"type":"response.completed","response":{}}"##,
                ),
            ]),
        ),
    ])
}

struct Ui {
    view: Entity<ImagerView>,
    cx: VisualTestContext,
    dir: TempDir,
}

impl Ui {
    fn new(cx: &mut TestAppContext, seed: impl FnOnce(&Db)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (db, backup) = Db::open(&dir.path().join("test.db")).unwrap();
        let mut settings = db.load_settings().unwrap();
        settings.image_dir = dir.path().join("images").display().to_string();
        db.save_settings(&settings).unwrap();
        seed(&db);
        // Core 使用独立线程处理阻塞 I/O，允许这些线程唤醒真实 GPUI 通知通道。
        cx.update(|cx| cx.background_executor().allow_parking());
        cx.update(gpui_component::init);
        let mut view = None;
        let handle = cx.open_window(size(px(1280.), px(820.)), |w, cx| {
            let app = cx.new(|cx| ImagerView::new(db, backup, w, cx));
            view = Some(app.clone());
            Root::new(app, w, cx)
        });
        let mut ui = Self {
            view: view.unwrap(),
            cx: VisualTestContext::from_window(handle.into(), cx),
            dir,
        };
        ui.draw();
        ui
    }

    fn with_gateway(cx: &mut TestAppContext, server: &MockServer) -> Self {
        Self::new(cx, |db| {
            provider(
                db,
                server,
                ProviderKind::OpenAI,
                &["gpt-IMAGE-1", "Sora-Video-2", "text"],
            );
        })
    }

    fn reopen(&self) -> Db {
        let (db, backup) = Db::open(&self.dir.path().join("test.db")).unwrap();
        assert!(backup.is_none());
        db
    }

    fn draw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|w, cx| w.draw(cx).clear(cx));
        self.cx.run_until_parked();
    }

    fn wait_for(&mut self, what: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        loop {
            self.draw();
            if ready(self) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "等待超时：{what}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn read<T>(&self, f: impl FnOnce(&AppCore) -> T) -> T {
        self.view.read_with(&self.cx, |v, _| f(&v.core))
    }

    fn bounds(&mut self, selector: &'static str) -> Bounds<Pixels> {
        let b = self
            .cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("未绘制 {selector}"));
        let viewport = self.cx.update(|w, _| w.viewport_size());
        assert!(
            b.size.width > px(0.)
                && b.size.height > px(0.)
                && b.left() >= px(0.)
                && b.top() >= px(0.)
                && b.right() <= viewport.width
                && b.bottom() <= viewport.height,
            "{selector} 越界：{b:?} / {viewport:?}"
        );
        b
    }

    // Compare the actual quad painted in the target bounds, not the palette alone.
    fn assert_fill(&mut self, selector: &'static str, expected: gpui::Hsla) {
        let bounds = self.bounds(selector);
        self.cx.update(|w, _| {
            let target = bounds.scale(w.scale_factor());
            let fill = w
                .painted_quads()
                .iter()
                .rev()
                .find(|q| q.bounds == target)
                .and_then(|q| q.background.as_solid());
            assert_eq!(fill, Some(expected), "{selector} {bounds:?}");
        });
    }

    fn icons(&mut self, actions: &[(&'static str, &str)]) {
        self.cx.simulate_accessibility_activation();
        self.draw();
        let json = self.cx.update(|w, _| w.debug_a11y_tree_json().unwrap());
        let tree: Value = serde_json::from_str(&json).unwrap();
        for &(selector, label) in actions {
            let bounds = self.bounds(selector);
            assert_eq!(bounds.size, size(px(28.), px(28.)), "{selector}");
            assert!(
                tree["nodes"].as_object().unwrap().values().any(|n| {
                    let a = &n["aria"];
                    a["role"] == "Button" && a["label"] == label && a["description"] == label
                }),
                "缺少图标的可访问名称或提示：{label}"
            );
        }
    }

    fn click(&mut self, selector: &'static str) {
        let position = self.bounds(selector).center();
        self.cx.simulate_click(position, Default::default());
        self.draw();
    }

    fn right_click(&mut self, selector: &'static str) {
        let at = self.bounds(selector).center();
        self.cx.simulate_mouse_move(at, None, Default::default());
        self.cx
            .simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
        self.cx
            .simulate_mouse_up(at, gpui::MouseButton::Right, Default::default());
        self.draw();
    }

    fn key(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.draw();
    }

    fn chat(&mut self) {
        self.click("nav-chat");
        self.click("chat-assistant-1");
        assert_eq!(self.read(|c| c.talk_tab), TalkTab::Conversations);
    }

    fn paste(&mut self, scope: ComposerScope, text: &str) {
        self.cx.update(|w, cx| {
            let editor = self.view.read(cx).composer(scope).read(cx).input.clone();
            editor.update(cx, |i, cx| {
                i.focus(w, cx);
                i.replace_text_in_range(None, text, w, cx);
            });
        });
        self.draw();
    }

    fn draft(&self, scope: ComposerScope) -> String {
        self.view.read_with(&self.cx, |v, cx| {
            v.composer(scope)
                .read(cx)
                .input
                .read(cx)
                .value()
                .to_string()
        })
    }

    fn edit(&mut self, field: &str, text: &str) {
        self.cx.update(|w, cx| {
            let inputs = &self.view.read(cx).settings_state.inputs;
            inputs[field].clone().update(cx, |i, cx| {
                i.focus(w, cx);
                i.replace_text_in_range(Some(0..i.value().encode_utf16().count()), text, w, cx);
            });
        });
        self.draw();
    }

    fn wait_sent(&mut self, scope: ComposerScope, count: usize) {
        self.wait_for("接收并持久化回复", |ui| {
            ui.read(|c| match scope {
                ComposerScope::Image => c.messages.len() == count && !c.is_generating(),
                ComposerScope::Chat => c.chat_messages.len() == count && !c.is_chatting(),
            })
        });
        self.read(|c| {
            let status = match scope {
                ComposerScope::Image => c.messages[count - 1].status,
                ComposerScope::Chat => c.chat_messages[count - 1].status,
            };
            assert_eq!(status, Status::Success);
        });
        assert_eq!(self.draft(scope), "");
    }
}

// AC-001 / BN-001：输入区与按钮的实际布局、滚动和发送必须同时成立。
#[gpui::test]
fn long_input_can_send_on_both_pages_at_minimum_size(cx: &mut TestAppContext) {
    let server = gateway();
    let mut ui = Ui::with_gateway(cx, &server);
    ui.click("nav-settings");
    ui.click("settings-preferences");
    ui.click("font-slider");
    ui.key("end");
    assert_eq!(ui.reopen().load_settings().unwrap().ui_font_size, 18);
    let text = "中文长文本 mixed text\n".repeat(100);
    for (scope, card, action) in [
        (ComposerScope::Image, "image-composer", "image-send"),
        (ComposerScope::Chat, "chat-composer", "chat-send"),
    ] {
        if scope == ComposerScope::Image {
            ui.click("nav-image")
        } else {
            ui.chat()
        }
        ui.cx.simulate_resize(size(px(900.), px(600.)));
        ui.draw();
        let initial = ui.bounds(card).size.height;
        ui.paste(scope, &text);
        for (w, h, max) in [(1280., 820., 220.), (900., 600., 168.)] {
            ui.cx.simulate_resize(size(px(w), px(h)));
            ui.draw();
            let outer = ui.bounds(card);
            let send = ui.bounds(action);
            assert!(outer.size.height > initial && outer.size.height <= px(max));
            assert!(send.left() >= outer.left() && send.top() >= outer.top());
            assert!(send.right() <= outer.right() && send.bottom() <= outer.bottom());
            ui.view.read_with(&ui.cx, |v, cx| {
                assert_eq!(cx.theme().font_size, px(18.));
                let input = v.composer(scope).read(cx).input.read(cx);
                let b = input.input_bounds();
                assert!(b.top() >= outer.top() && b.bottom() <= outer.bottom());
                assert!(b.left() >= outer.left() && b.right() <= outer.right());
                assert!(
                    outer.right() - b.right() <= px(12.) && b.left() - outer.left() <= px(12.),
                    "编辑区没有占满输入舱：{b:?} / {outer:?}"
                );
                assert!(b.bottom() <= send.top(), "编辑区与悬浮按钮重叠");
                assert!((outer.right() - send.right() - px(14.)).abs() <= px(2.));
                assert!((outer.bottom() - send.bottom() - px(8.)).abs() <= px(2.));
                assert!((px(28.)..=px(30.)).contains(&send.size.height));
                assert!(input.scroll_offset().y < px(0.));
                assert!(input.visible_row_range().unwrap().len() < 100);
                // cursor_layout 使用内容坐标，绘制光标时才应用竖直滚动偏移。
                let (mut caret, _) = input.cursor_layout().expect("长文本末行光标");
                caret.origin.y += input.scroll_offset().y;
                assert!(
                    caret.top() >= b.top() - px(2.)
                        && caret.bottom() <= b.bottom() + px(2.)
                        && caret.bottom() <= send.top(),
                    "末行光标不可见或被发送按钮遮挡：{caret:?} / {b:?} / {send:?}"
                );
                assert!(input.content_height_f64() > f64::from(max));
            });
        }
        ui.click(action);
        ui.wait_sent(scope, 2);
        assert_eq!(ui.bounds(card).size.height, initial);
        let request: Value = serde_json::from_str(&server.recorded().last().unwrap().body).unwrap();
        let prompt = if scope == ComposerScope::Image {
            &request["prompt"]
        } else {
            &request["input"][0]["content"][0]["text"]
        };
        assert_eq!(prompt, text.trim());
    }
    assert_eq!(server.recorded().len(), 2);
}

// multimodal-chat-and-image-edit §8.4 / BN-005：附件条不能占用末行或操作区。
#[gpui::test]
fn m5_desktop_small_composer_with_long_draft_and_files(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, |db| {
        let mut settings = db.load_settings().unwrap();
        settings.ui_font_size = 18;
        db.save_settings(&settings).unwrap();
    });
    ui.cx.simulate_resize(size(px(900.), px(600.)));
    let text = "根据库存、交期及安全库存逐项核对采购箱数。\n".repeat(15);
    for (scope, bar, remove, send) in [
        (
            ComposerScope::Chat,
            "chat-draft-attachments",
            "chat-remove-attachment-0",
            "chat-send",
        ),
        (
            ComposerScope::Image,
            "image-draft-references",
            "image-remove-ref-0",
            "image-send",
        ),
    ] {
        match scope {
            ComposerScope::Chat => ui.chat(),
            ComposerScope::Image => ui.click("nav-image"),
        }
        ui.view.update(&mut ui.cx, |v, cx| {
            match scope {
                ComposerScope::Chat => {
                    assert!(v.core.add_chat_attachment_bytes("stock.csv", b"stock\n60"));
                }
                ComposerScope::Image => {
                    v.core.set_image_mode(imageclient::db::ImageMode::Edit);
                    assert!(v.core.add_topic_reference_bytes("box.png", &tiny_png()));
                }
            }
            cx.notify();
        });
        ui.draw();
        ui.paste(scope, &text);
        let chips = ui.bounds(bar);
        let action = ui.bounds(send);
        ui.view.read_with(&ui.cx, |v, cx| {
            let input = v.composer(scope).read(cx).input.read(cx);
            let bounds = input.input_bounds();
            let (mut caret, _) = input.cursor_layout().unwrap();
            caret.origin.y += input.scroll_offset().y;
            assert!(input.scroll_offset().y < px(0.));
            assert!(
                bounds.top() >= chips.bottom(),
                "{scope:?}: {bounds:?} / {caret:?} 与附件条 {chips:?} 重叠，按钮 {action:?}"
            );
            assert!(
                bounds.bottom() <= action.top() && caret.bottom() <= action.top(),
                "{scope:?}: {bounds:?} / {caret:?} 与操作区 {action:?} 重叠"
            );
            assert!(caret.top() >= bounds.top() - px(2.));
            assert!(caret.bottom() <= bounds.bottom() + px(2.));
        });
        ui.click(remove);
        assert!(ui.cx.debug_bounds(bar).is_none());
        assert_eq!(ui.draft(scope), text);
        ui.bounds(send);
    }
}

// AC-002 / BN-002：通过侧栏切换、删除，再以“新建”创建不同 ID。
#[gpui::test]
fn sidebar_switch_delete_and_new_reset_only_the_deleted_draft(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, |db| {
        let aid = db.list_assistants().unwrap()[0].id;
        for _ in 0..2 {
            db.create_topic().unwrap();
            db.create_conversation(aid).unwrap();
        }
    });
    let long = "discard me\n".repeat(90);
    for (scope, card) in [
        (ComposerScope::Image, "image-composer"),
        (ComposerScope::Chat, "chat-composer"),
    ] {
        if scope == ComposerScope::Chat {
            ui.chat()
        }
        ui.click("select-entry-1");
        let initial = ui.bounds(card).size.height;
        ui.paste(scope, &long);
        assert!(ui.bounds(card).size.height > initial);
        ui.click("select-entry-2");
        assert_eq!(ui.draft(scope), "");
        ui.paste(scope, "B");
        ui.click("select-entry-1");
        assert_eq!(ui.draft(scope), long);
        ui.click("entry-menu-1");
        ui.key("up enter");
        ui.click("confirm-delete");
        assert_eq!(ui.draft(scope), "B");
        ui.read(|c| match scope {
            ComposerScope::Image => assert_eq!(c.topic_drafts.get(Some(1)), ""),
            ComposerScope::Chat => assert_eq!(c.conversation_drafts.get(Some(1)), ""),
        });
        ui.click("entry-menu-2");
        ui.key("up enter");
        ui.click("confirm-delete");
        ui.click("new-entry");
        assert_eq!(ui.draft(scope), "");
        assert_eq!(ui.bounds(card).size.height, initial);
        ui.view.read_with(&ui.cx, |v, cx| {
            let id = match scope {
                ComposerScope::Image => v.core.current_topic,
                ComposerScope::Chat => v.core.current_conversation,
            };
            assert!(id.unwrap() > 2);
            assert_eq!(
                v.composer(scope).read(cx).input.read(cx).scroll_offset(),
                point(px(0.), px(0.))
            );
        });
    }
}

// 右键作用于指针所在行，不应切换会话、折叠分组或更改未提交的草稿。
#[gpui::test]
fn grouped_row_context_menus_preserve_selection_and_draft(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, |db| {
        let aid = db.list_assistants().unwrap()[0].id;
        for _ in 0..2 {
            db.create_topic().unwrap();
            db.create_conversation(aid).unwrap();
        }
    });
    for scope in [ComposerScope::Image, ComposerScope::Chat] {
        if scope == ComposerScope::Chat {
            ui.chat();
        }
        ui.click("select-entry-2");
        ui.paste(scope, "第二条的草稿");
        ui.click("new-group");
        ui.cx.simulate_input("   ");
        ui.draw();
        ui.click("modal-save");
        assert!(ui.view.read_with(&ui.cx, |v, _| v.create_group.is_some()));
        ui.cx.simulate_input("备选");
        ui.draw();
        ui.click("modal-save");
        ui.right_click("toggle-group-2");
        ui.key("up enter");
        ui.read(|core| {
            let expected = match scope {
                ComposerScope::Image => GroupScope::Image,
                ComposerScope::Chat => GroupScope::Chat,
            };
            assert_eq!(core.confirm, Some(expected.delete_confirm(2)));
        });
        ui.click("modal-cancel");
        ui.right_click("select-entry-1");
        ui.key("up up enter");
        ui.view.read_with(&ui.cx, |v, _| {
            let (target, active) = match scope {
                ComposerScope::Image => (MoveTarget::Topic(1), v.core.current_topic),
                ComposerScope::Chat => (MoveTarget::Conversation(1), v.core.current_conversation),
            };
            assert_eq!(v.move_group.as_ref().unwrap().target, target);
            assert_eq!(active, Some(2));
            let groups = v.groups(target.scope());
            assert_eq!(groups.len(), 2);
            assert!(!groups[1].collapsed);
        });
        ui.click("modal-cancel");
        assert_eq!(ui.draft(scope), "第二条的草稿");
    }
}

// AC-003..005 / BN-003..004：真实分组菜单与移动弹窗，重开库核对持久化。
// v2 升级逐列比对及事务回滚由 tests/repo.rs 的固定旧库夹具覆盖。
#[gpui::test]
fn group_actions_rehome_generated_images_and_replies_without_data_loss(cx: &mut TestAppContext) {
    let server = gateway();
    let mut ui = Ui::with_gateway(cx, &server);
    for scope in [GroupScope::Image, GroupScope::Chat] {
        let (editor, send, target) = match scope {
            GroupScope::Image => (ComposerScope::Image, "image-send", MoveTarget::Topic(1)),
            GroupScope::Chat => {
                ui.chat();
                (
                    ComposerScope::Chat,
                    "chat-send",
                    MoveTarget::Conversation(1),
                )
            }
        };
        ui.click("new-entry");
        ui.paste(editor, "保留原始消息");
        ui.click(send);
        ui.wait_sent(editor, 2);
        let group_id = |db: &Db| match target {
            MoveTarget::Topic(id) => db.get_topic(id).unwrap().unwrap().group_id,
            MoveTarget::Conversation(id) => db.get_conversation(id).unwrap().unwrap().group_id,
            MoveTarget::TopicGroup(_) | MoveTarget::ConversationGroup(_) => {
                panic!("预期移动话题或对话，实际为 {target:?}")
            }
        };
        let db = ui.reopen();
        let home = group_id(&db);
        match scope {
            GroupScope::Image => {
                assert_eq!(home, db.default_topic_group_id().unwrap());
                assert!(db.delete_topic_group(home).is_err());
            }
            GroupScope::Chat => {
                assert_eq!(home, db.default_conversation_group_id(1).unwrap());
                assert!(db.delete_conversation_group(home).is_err());
            }
        }
        ui.view.update(&mut ui.cx, |v, cx| {
            v.open_confirm(scope.delete_confirm(home), cx);
            assert!(v.core.confirm.is_none());
        });
        ui.paste(editor, "保留草稿");
        ui.click("new-group");
        ui.cx.simulate_input("初稿");
        ui.key("enter");
        ui.click("group-menu-2");
        ui.key("down down enter");
        let name = ui.view.read_with(&ui.cx, |v, _| {
            v.rename_input.as_ref().unwrap().input.clone()
        });
        ui.cx.update(|w, cx| {
            name.update(cx, |i, cx| {
                assert_eq!(i.value(), "初稿");
                i.replace_text_in_range(Some(0..2), "归档", w, cx);
            })
        });
        ui.key("enter");
        ui.click("toggle-group-2");
        let persisted = ui.reopen();
        let (id, name, collapsed) = match scope {
            GroupScope::Image => {
                let g = persisted.list_topic_groups().unwrap().remove(1);
                (g.id, g.name, g.collapsed)
            }
            GroupScope::Chat => {
                let g = persisted.list_conversation_groups(1).unwrap().remove(1);
                (g.id, g.name, g.collapsed)
            }
        };
        assert_eq!(name, "归档");
        assert!(collapsed);
        for dest in [id, home, id] {
            ui.click("entry-menu-1");
            ui.key("up up enter");
            ui.click("move-destination");
            assert_eq!(group_id(&ui.reopen()), dest);
            ui.view.read_with(&ui.cx, |v, _| {
                let row = &v.sidebar_entries(scope)[0];
                assert!(row.selected && row.target == target);
                assert_eq!(row.group_id, dest);
                assert!(!v.groups(scope)[1].collapsed);
            });
            assert_eq!(ui.draft(editor), "保留草稿");
        }
        let before = db.list_messages(1).unwrap();
        let chats = db.list_chat_messages(1).unwrap();
        ui.click("group-menu-2");
        ui.key("up enter");
        assert_eq!(group_id(&db), id, "仍需确认");
        ui.click("confirm-delete");
        let db = ui.reopen();
        assert_eq!(group_id(&db), home);
        assert_eq!(ui.draft(editor), "保留草稿");
        assert_eq!(db.list_messages(1).unwrap(), before);
        assert_eq!(db.list_chat_messages(1).unwrap(), chats);
        assert_eq!(
            std::fs::read(&before[1].images[0].local_path).unwrap(),
            tiny_png()
        );
        ui.view.read_with(&ui.cx, |v, _| {
            let groups = v.groups(scope);
            assert_eq!(groups.len(), 1);
            assert!(groups[0].is_default && groups[0].id == home);
        });
    }
}

// AC-006：生成请求、独立下载、原始结果、缩略图及预览完整链路。
#[gpui::test]
fn generate_download_preview_zoom_reset_and_close(cx: &mut TestAppContext) {
    let files = MockServer::start(vec![("/sample.png", Reply::bytes("image/png", tiny_png()))]);
    let body = json!({"data":[{"url":format!("{}/sample.png",files.base)}]});
    let server = MockServer::start(vec![(
        "/images/generations",
        Reply::json(200, &body.to_string()),
    )]);
    let mut ui = Ui::with_gateway(cx, &server);
    ui.click("2048x2048");
    ui.paste(ComposerScope::Image, "一只猫");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 2);
    ui.wait_for("解码缩略图", |u| {
        u.cx.debug_bounds("image-thumbnail").is_some()
    });
    let r = &server.recorded()[0];
    assert_eq!(
        (r.method.as_str(), r.path.as_str()),
        ("POST", "/images/generations")
    );
    assert!(r.authorization.as_deref() == Some("Bearer local-mock-only"));
    assert!(r.headers.contains_key("content-type"));
    assert!(files.recorded()[0].authorization.is_none());
    let sent: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(sent["model"], "gpt-IMAGE-1");
    assert_eq!(sent["size"], "2048x2048");
    let messages = ui.reopen().list_messages(1).unwrap();
    assert!(!messages[0].request_json.as_deref().unwrap().contains(TOKEN));
    let path = Path::new(&messages[1].images[0].local_path);
    assert!(path.starts_with(ui.dir.path()));
    assert_eq!(std::fs::read(path).unwrap(), tiny_png());
    ui.icons(&[
        ("copy-prompt", "复制提示词"),
        ("retry-prompt", "重试"),
        ("image-open", "打开图片"),
        ("copy-image", "复制图片"),
        ("image-folder", "打开所在目录"),
        ("image-raw-toggle", "原始结果"),
    ]);
    let line = ui.bounds("image-open").top();
    for key in ["copy-image", "image-folder", "image-raw-toggle"] {
        assert_eq!(ui.bounds(key).top(), line);
    }
    assert!(ui.cx.debug_bounds("copy-response").is_none());
    ui.click("copy-prompt");
    assert_eq!(
        ui.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("一只猫")
    );
    ui.click("copy-image");
    ui.wait_for("复制缩略图对应原图", |u| {
        matches!(
            u.cx.read_from_clipboard().unwrap().entries[0],
            gpui::ClipboardEntry::Image(_)
        )
    });
    ui.click("image-raw-toggle");
    ui.bounds("image-raw");
    ui.assert_fill("image-raw-toggle", theme::color(theme::ACCENT_BG));
    ui.icons(&[("copy-response", "复制返回内容")]);
    ui.click("copy-response");
    assert_eq!(
        ui.cx.read_from_clipboard().unwrap().text().as_deref(),
        messages[1].response_body.as_deref()
    );
    ui.click("image-raw-toggle");
    assert!(ui.cx.debug_bounds("image-raw").is_none());
    ui.click("image-open");
    ui.icons(&[
        ("close-viewer", "关闭"),
        ("viewer-reset", "复原"),
        ("viewer-copy", "复制图片"),
    ]);
    ui.click("viewer-copy");
    ui.wait_for("预览复制原图", |u| {
        matches!(
            u.cx.read_from_clipboard().unwrap().entries[0],
            gpui::ClipboardEntry::Image(_)
        )
    });
    let shown = ui.bounds("viewer-image");
    assert_eq!(shown.size, size(px(2.), px(3.)));
    let center = ui.bounds("viewer-frame").center();
    ui.cx.simulate_event(ScrollEvent {
        position: center,
        delta: ScrollDelta::Pixels(point(px(0.), px(200.))),
        ..Default::default()
    });
    ui.draw();
    assert!(
        ui.view
            .read_with(&ui.cx, |v, _| v.viewer.as_ref().unwrap().scale > 1.)
    );
    ui.click("viewer-reset");
    assert_eq!(ui.bounds("viewer-image"), shown);
    assert_eq!(
        ui.view
            .read_with(&ui.cx, |v, _| v.viewer.as_ref().unwrap().scale),
        1.
    );
    ui.key("escape");
    assert!(ui.cx.debug_bounds("viewer-panel").is_none());
    ui.click("image-thumbnail");
    ui.click("close-viewer");
    assert!(ui.cx.debug_bounds("viewer-panel").is_none());
    ui.click("image-thumbnail");
    ui.bounds("viewer-panel");
    ui.cx
        .simulate_click(point(px(12.), px(12.)), Default::default());
    ui.draw();
    assert!(ui.view.read_with(&ui.cx, |v, _| v.viewer.is_none()));
}

// AC-006 / BN-004 / BN-006：两次真实 SSE，严格校验第二次请求的多轮历史。
#[gpui::test]
fn responses_history_and_markdown_follow_live_preferences(cx: &mut TestAppContext) {
    let server = gateway();
    let mut ui = Ui::new(cx, |db| {
        provider(
            db,
            &server,
            ProviderKind::OpenAI,
            &["IMAGE", "vIDeo-2", "text"],
        );
        let mut a = db.list_assistants().unwrap().remove(0);
        a.system_prompt = "用中文".into();
        db.update_assistant(&a).unwrap();
    });
    let image_initial = ui.bounds("image-composer").size.height;
    ui.chat();
    let chat_initial = ui.bounds("chat-composer").size.height;
    assert_eq!(
        ui.read(|c| c
            .talk_models()
            .into_iter()
            .map(|(_, _, m)| m)
            .collect::<Vec<_>>()),
        ["text"]
    );
    ui.paste(ComposerScope::Chat, "第一问");
    ui.key("enter");
    ui.wait_sent(ComposerScope::Chat, 2);
    for selector in ["md-h1", "md-paragraph", "md-table", "md-code"] {
        ui.bounds(selector);
    }
    ui.icons(&[
        ("chat-copy-message", "复制消息"),
        ("chat-copy-reply", "复制回复"),
        ("md-copy-code", "复制代码"),
    ]);
    for (selector, expected) in [
        ("chat-copy-message", "第一问"),
        ("chat-copy-reply", MARKDOWN),
    ] {
        ui.click(selector);
        assert_eq!(
            ui.cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(expected)
        );
    }
    ui.click("md-copy-code");
    assert_eq!(
        ui.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("fn main() {}")
    );
    let paragraph = ui.bounds("md-paragraph").size.height;
    ui.click("nav-settings");
    ui.click("settings-preferences");
    ui.click("font-slider");
    ui.key("end");
    ui.wait_for("枚举中文字体", |u| {
        u.read(|c| c.font_families.is_some())
    });
    let family = ui.read(|c| {
        c.font_families
            .as_ref()
            .unwrap()
            .iter()
            .max_by_key(|s| s.len())
            .unwrap()
            .clone()
    });
    ui.click("font-picker");
    ui.edit("font-filter", &family);
    ui.click("font-option");
    let saved = ui.reopen().load_settings().unwrap();
    assert_eq!(saved.ui_font.as_ref(), Some(&family));
    assert_eq!(saved.ui_font_size, 18);
    let resolved = ui.cx.update(|_, cx| {
        assert_eq!(cx.theme().mode, ThemeMode::Light);
        assert_eq!(cx.theme().background, theme::color(0xffffff));
        if cx.text_system().all_font_names().contains(&family) {
            assert_eq!(cx.theme().font_family.as_ref(), family.as_str());
        }
        cx.theme().font_family.clone()
    });
    ui.click("nav-image");
    assert!(ui.bounds("image-composer").size.height > image_initial);
    ui.click("nav-chat");
    assert!(ui.bounds("chat-composer").size.height > chat_initial);
    assert_eq!(
        ui.cx.update(|_, cx| cx.theme().font_family.clone()),
        resolved
    );
    let enlarged = ui.bounds("md-paragraph").size.height;
    assert!(enlarged > paragraph && (enlarged - px(18. * 1.6)).abs() <= px(2.));
    ui.paste(ComposerScope::Chat, "第二问");
    ui.click("chat-send");
    ui.wait_sent(ComposerScope::Chat, 4);
    let db = ui.reopen();
    let chat = db.list_chat_messages(1).unwrap();
    assert_eq!(chat.len(), 4);
    assert_eq!(db.get_conversation(1).unwrap().unwrap().title, "第一问");
    for pair in chat.as_chunks::<2>().0 {
        assert_eq!((pair[0].role, pair[1].role), (Role::User, Role::Assistant));
        assert_eq!(pair[1].content, MARKDOWN);
        assert!(pair.iter().all(|m| {
            m.status == Status::Success
                && !m
                    .request_json
                    .as_deref()
                    .unwrap_or_default()
                    .contains(TOKEN)
        }));
    }
    let requests = server.recorded();
    assert_eq!(requests.len(), 2);
    let second: Value = serde_json::from_str(&requests[1].body).unwrap();
    assert_eq!(second["stream"], true);
    assert_eq!(second["instructions"], "用中文");
    assert_eq!(second["model"], "text");
    assert_eq!(
        second["input"],
        json!([
            {"role":"user","content":[{"type":"input_text","text":"第一问"}]},
            {"role":"assistant","content":[{"type":"output_text","text":MARKDOWN}]},
            {"role":"user","content":[{"type":"input_text","text":"第二问"}]}
        ])
    );
}

#[gpui::test]
fn anthropic_stream_and_separate_title_provider(cx: &mut TestAppContext) {
    let chat = MockServer::start(vec![(
        "/messages",
        Reply::sse(&[
            (
                "content_block_delta",
                r##"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"# 回复\n\n- 条目"}}"##,
            ),
            ("message_stop", r##"{"type":"message_stop"}"##),
        ]),
    )]);
    let titles = MockServer::start(vec![(
        "/responses",
        Reply::json(200, r#"{"output_text":"问候对话"}"#),
    )]);
    let mut ui = Ui::new(cx, |db| {
        provider(
            db,
            &chat,
            ProviderKind::Anthropic,
            &["claude", "image", "ViDeO"],
        );
        let title = provider(db, &titles, ProviderKind::OpenAI, &["title-model"]);
        let mut s = db.load_settings().unwrap();
        s.title_provider_id = Some(title);
        s.title_model_id = "title-model".into();
        db.save_settings(&s).unwrap();
    });
    assert_eq!(
        ui.read(|c| c
            .available_models()
            .into_iter()
            .map(|(_, _, m)| m)
            .collect::<Vec<_>>()),
        ["title-model"]
    );
    ui.chat();
    ui.paste(ComposerScope::Chat, "你好呀");
    ui.click("chat-send");
    ui.wait_sent(ComposerScope::Chat, 2);
    ui.bounds("md-h1");
    ui.bounds("md-list");
    ui.wait_for("自动标题", |u| {
        u.read(|c| c.conversations[0].title == "问候对话")
    });
    assert_eq!(
        ui.reopen().get_conversation(1).unwrap().unwrap().title,
        "问候对话"
    );
    assert!(chat.recorded()[0].headers["x-api-key"] == TOKEN);
    let req = titles.recorded();
    assert_eq!(req.len(), 1);
    assert!(req[0].body.contains("title-model") && req[0].body.contains("你好呀"));
}

// gpui-migration-and-groups AC-010 / BN-009：短标签两侧留白仍可切换页签。
#[gpui::test]
fn settings_navigation_keeps_full_row_targets_and_names(cx: &mut TestAppContext) {
    use imageclient::core::SettingsTab;

    let mut ui = Ui::new(cx, |_| {});
    ui.click("nav-settings");
    ui.cx.simulate_accessibility_activation();
    ui.draw();
    let tree: Value =
        serde_json::from_str(&ui.cx.update(|w, _| w.debug_a11y_tree_json().unwrap())).unwrap();
    for (id, name, tab) in [
        ("settings-assistants", "助手", SettingsTab::Assistants),
        ("settings-providers", "供应商", SettingsTab::Providers),
        ("settings-title", "话题标题", SettingsTab::Title),
        ("settings-preferences", "偏好设置", SettingsTab::Preferences),
    ] {
        assert!(
            tree["nodes"].as_object().unwrap().values().any(|node| {
                let a = &node["aria"];
                a["role"] == "Button" && a["label"] == name
            }),
            "{name}"
        );
        let row = ui.bounds(id);
        assert!(row.size.width >= px(126.));
        let edge = if matches!(tab, SettingsTab::Assistants | SettingsTab::Title) {
            row.left() + px(4.)
        } else {
            row.right() - px(4.)
        };
        ui.cx
            .simulate_click(point(edge, row.center().y), Default::default());
        ui.draw();
        assert_eq!(ui.read(|c| c.settings_tab), tab);
        assert_eq!(ui.bounds(id), row);
    }
}

// AC-006 / BN-004：保存匹配结果，取消第二次修改；助手独立分组与保护。
#[gpui::test]
fn settings_provider_model_filter_assistant(cx: &mut TestAppContext) {
    let server = MockServer::start(vec![(
        "/models",
        Reply::json(
            200,
            r#"{"data":[{"id":"gpt-4o"},{"id":"gpt-4o-mini"},{"id":"gpt-image-1"},{"id":"Sora-Video-2"},{"id":"o3"}]}"#,
        ),
    )]);
    let mut ui = Ui::new(cx, |_| {});
    ui.click("nav-settings");
    ui.click("settings-providers");
    ui.assert_fill("add-provider", theme::color(theme::ACCENT));
    ui.click("add-provider");
    ui.assert_fill("submit-provider", theme::color(theme::ACCENT));
    ui.edit("new-name", "  ");
    ui.click("submit-provider");
    assert!(ui.reopen().list_providers().unwrap().is_empty());
    ui.edit("new-name", "Test Gateway");
    ui.edit("new-url", &server.base);
    ui.edit("new-key", TOKEN);
    ui.click("submit-provider");
    let p = ui.reopen().list_providers().unwrap().remove(0);
    assert_eq!(p.kind, ProviderKind::OpenAI);
    assert_eq!(p.base_url, server.base);
    assert!(p.api_key == TOKEN);
    let id = p.id;
    ui.click("choose-models");
    ui.wait_for("模型列表", |u| {
        u.cx.debug_bounds("model-first").is_some()
    });
    ui.cx.simulate_input(" GPT 4O ");
    ui.draw();
    ui.click("select-matching");
    ui.read(|c| assert_eq!(c.fetch_selection[&id].len(), 2));
    ui.click("clear-matching");
    assert!(ui.read(|c| c.fetch_selection[&id].is_empty()));
    ui.click("select-matching");
    ui.assert_fill("save-models", theme::color(theme::ACCENT));
    ui.click("save-models");
    let selected = ui.reopen().provider_models(id).unwrap();
    assert_eq!(selected, ["gpt-4o", "gpt-4o-mini"]);
    ui.click("choose-models");
    ui.wait_for("重新拉取模型", |u| {
        u.cx.debug_bounds("model-first").is_some()
    });
    ui.click("select-matching");
    ui.click("cancel-settings");
    assert_eq!(ui.reopen().provider_models(id).unwrap(), selected);
    assert_eq!(server.recorded().len(), 2);
    ui.icons(&[("show-key", "显示密钥"), ("remove-model-0", "移除模型")]);
    ui.click("show-key");
    assert!(ui.read(|c| c.show_key));
    ui.icons(&[("show-key", "隐藏密钥")]);
    ui.click("provider-enabled");
    assert!(!ui.reopen().list_providers().unwrap()[0].enabled);
    ui.click("provider-enabled");
    assert!(ui.reopen().list_providers().unwrap()[0].enabled);
    ui.click("remove-model-0");
    assert_eq!(ui.reopen().provider_models(id).unwrap(), ["gpt-4o-mini"]);
    ui.click("delete-provider");
    ui.click("modal-cancel");
    assert_eq!(ui.reopen().list_providers().unwrap().len(), 1);
    ui.click("delete-provider");
    ui.click("confirm-delete");
    assert!(ui.reopen().list_providers().unwrap().is_empty());
    ui.click("settings-assistants");
    assert!(!ui.read(|c| c.show_key));
    assert_eq!(ui.read(|c| c.settings_assistant), Some(1));
    ui.assert_fill("add-assistant", theme::color(theme::ACCENT));
    ui.click("default-assistant");
    assert!(ui.cx.debug_bounds("delete-assistant").is_none());
    assert!(ui.reopen().delete_assistant(1).is_err());
    ui.click("add-assistant");
    ui.edit("assistant-name", "Translator");
    let assistant = ui.reopen().list_assistants().unwrap().pop().unwrap();
    assert_eq!(assistant.name, "Translator");
    let groups = ui.reopen().list_conversation_groups(assistant.id).unwrap();
    assert_eq!(groups.len(), 1);
    assert!(groups[0].is_default);
    ui.assert_fill("delete-assistant", theme::color(theme::ERROR));
    ui.click("delete-assistant");
    ui.assert_fill("confirm-delete", theme::color(theme::ERROR));
    ui.click("confirm-delete");
    assert_eq!(ui.reopen().list_assistants().unwrap().len(), 1);
}

#[gpui::test]
fn model_refresh_keeps_search_and_bulk_selection_in_sync(cx: &mut TestAppContext) {
    let server = MockServer::start(vec![(
        "/models",
        Reply::json(200, r#"{"data":[{"id":"mini"},{"id":"other"}]}"#),
    )]);
    let mut ui = Ui::new(cx, |db| {
        provider(db, &server, ProviderKind::OpenAI, &[]);
    });
    ui.click("nav-settings");
    ui.click("settings-providers");
    ui.click("choose-models");
    ui.wait_for("模型列表", |u| {
        u.cx.debug_bounds("model-first").is_some()
    });
    ui.cx.simulate_input("mini");
    ui.draw();
    let id = ui.view.update(&mut ui.cx, |v, cx| {
        let id = v.core.models_dialog.unwrap();
        v.core
            .fetch_models(id, imageclient::core::ModelsPurpose::Provider);
        cx.notify();
        id
    });
    ui.wait_for("刷新模型列表", |u| {
        u.read(|c| matches!(c.provider_fetch[&id], Fetch::Done(_)))
    });
    ui.view.read_with(&ui.cx, |v, cx| {
        let search = v.settings_state.model_search.as_ref().unwrap().read(cx);
        assert_eq!(search.value(), "mini");
        assert_eq!(
            v.core.model_filter.get(&id).map(String::as_str),
            Some("mini")
        );
    });
    ui.click("select-matching");
    ui.read(|c| {
        assert_eq!(c.fetch_selection[&id].len(), 1);
        assert!(c.fetch_selection[&id].contains("mini"));
    });
}

#[gpui::test]
fn model_failure_can_be_retried_and_cancelled(cx: &mut TestAppContext) {
    let server = MockServer::start(vec![(
        "/models",
        Reply::json(500, r#"{"error":"fixture"}"#),
    )]);
    let mut ui = Ui::new(cx, |db| {
        provider(db, &server, ProviderKind::OpenAI, &["saved"]);
    });
    ui.click("nav-settings");
    ui.click("settings-providers");
    ui.click("choose-models");
    for (n, action) in [(1, "retry-models"), (2, "cancel-settings")] {
        ui.wait_for("模型拉取失败", |u| {
            u.cx.debug_bounds("retry-models").is_some()
        });
        ui.read(|c| assert!(matches!(&c.provider_fetch[&1],Fetch::Failed(err) if err.contains("500") && !err.contains(TOKEN))));
        assert_eq!(server.recorded().len(), n);
        ui.click(action);
    }
    assert_eq!(ui.reopen().provider_models(1).unwrap(), ["saved"]);
}

#[gpui::test]
fn missing_font_falls_back_without_overwriting_preferences(cx: &mut TestAppContext) {
    let family = "imager-missing-font-test";
    let mut ui = Ui::new(cx, |db| {
        let mut settings = db.load_settings().unwrap();
        settings.ui_font = Some(family.to_owned());
        db.save_settings(&settings).unwrap();
    });
    assert!(ui.read(|c| {
        c.banner
            .as_deref()
            .is_some_and(|s| s.contains("字体不可用"))
    }));
    assert!(ui.cx.update(|_, cx| cx.theme().font_family != family));
    ui.click("nav-settings");
    ui.click("settings-preferences");
    ui.click("font-increase");
    assert_eq!(
        ui.reopen().load_settings().unwrap().ui_font.as_deref(),
        Some(family)
    );
}

// AC-006：无效路径不能再启动事件循环或改动父文件。
#[test]
fn startup_failure_reports_database_path_and_exits() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("not-a-folder");
    std::fs::write(&file, b"keep").unwrap();
    let path = file.join("db");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_imageclient"))
        .env("IMAGECLIENT_DB", &path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("无法打开数据库") && stderr.contains(&*path.to_string_lossy()));
    assert_eq!(std::fs::read(file).unwrap(), b"keep");
}

// gpui-migration-and-groups AC-006：首帧、悬停与字体更新之后仍使用产品色。
#[gpui::test]
fn primary_controls_paint_the_product_palette(cx: &mut TestAppContext) {
    let server = gateway();
    let mut ui = Ui::with_gateway(cx, &server);
    for (scope, send) in [
        (ComposerScope::Image, "image-send"),
        (ComposerScope::Chat, "chat-send"),
    ] {
        if scope == ComposerScope::Chat {
            ui.click("nav-settings");
            ui.click("settings-preferences");
            ui.click("font-increase");
            ui.chat();
        }
        ui.assert_fill(send, theme::color(theme::ACCENT).opacity(0.15));
        ui.paste(scope, "仅检查按钮");
        ui.assert_fill(send, theme::color(theme::ACCENT));
        let p = ui.bounds(send).center();
        ui.cx.simulate_mouse_move(p, None, Default::default());
        ui.draw();
        ui.assert_fill(send, theme::color(theme::ACCENT_HOVER));
    }
    assert!(server.recorded().is_empty());
}

#[gpui::test]
fn toolbars_and_dialogs_fit_at_large_type(cx: &mut TestAppContext) {
    let server = MockServer::start(vec![(
        "/models",
        Reply::json(200, r#"{"data":[{"id":"text"}]}"#),
    )]);
    let mut ui = Ui::with_gateway(cx, &server);
    ui.cx.simulate_resize(size(px(900.), px(600.)));
    ui.click("nav-settings");
    ui.click("settings-preferences");
    ui.click("font-slider");
    ui.key("end");
    ui.click("nav-image");
    let bar = ui.bounds("image-options");
    assert!((px(48.)..=px(52.)).contains(&bar.size.height));
    let model = ui.bounds("image-model");
    for key in [
        "1024x1024",
        "2048x2048",
        "4096x4096",
        "custom-width",
        "custom-height",
    ] {
        let b = ui.bounds(key);
        assert!(
            (b.center().y - model.center().y).abs() <= px(2.),
            "{key} {b:?} / {model:?}"
        );
        assert!(b.left() >= model.right());
        if key.starts_with("custom") {
            assert_eq!(b.size.height, model.size.height);
        }
    }
    ui.icons(&[("new-entry", "新建话题"), ("new-group", "新建分组")]);
    ui.click("new-group");
    ui.cx.simulate_input("设计");
    ui.draw();
    ui.assert_fill("modal-save", theme::color(theme::ACCENT));
    ui.key("escape");
    ui.chat();
    assert_eq!(ui.bounds("chat-options").size.height, bar.size.height);
    ui.icons(&[("new-entry", "新建对话"), ("new-group", "新建分组")]);
    ui.click("nav-settings");
    ui.click("settings-title");
    ui.click("title-provider");
    ui.key("up enter");
    ui.wait_for("拉取标题模型", |u| {
        u.read(|c| matches!(c.title_fetch.get(&1), Some(Fetch::Done(_))))
    });
    ui.click("title-model");
    ui.key("down enter");
    assert!(
        !ui.reopen()
            .load_settings()
            .unwrap()
            .title_model_id
            .is_empty()
    );
    ui.click("settings-providers");
    ui.click("add-provider");
    ui.bounds("submit-provider");
    ui.click("cancel-settings");
    ui.click("choose-models");
    ui.wait_for("最小窗口模型列表", |u| {
        u.cx.debug_bounds("model-first").is_some()
    });
    ui.bounds("save-models");
    assert!(ui.bounds("settings-dialog").size.height < px(330.));
    ui.key("escape");
    ui.click("settings-assistants");
    ui.bounds("add-assistant");
}

#[gpui::test]
fn tree_v4_collapse(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, |db| {
        let p = db.create_topic_group_under("父分组", None).unwrap();
        assert_eq!(p, 2);
        let c = db.create_topic_group_under("子分组", Some(p)).unwrap();
        assert_eq!(c, 3);
        let g = db.create_topic_group_under("孙分组", Some(c)).unwrap();
        assert_eq!(g, 4);

        let cp = db
            .create_conversation_group_under(1, "聊天父分组", None)
            .unwrap();
        assert_eq!(cp, 2);
        let cc = db
            .create_conversation_group_under(1, "聊天子分组", Some(cp))
            .unwrap();
        assert_eq!(cc, 3);
        let cg = db
            .create_conversation_group_under(1, "聊天孙分组", Some(cc))
            .unwrap();
        assert_eq!(cg, 4);
    });

    assert!(
        ui.cx.debug_bounds("toggle-group-2").is_some(),
        "toggle-group-2 should be visible"
    );
    assert!(
        ui.cx.debug_bounds("toggle-group-3").is_some(),
        "toggle-group-3 should be visible"
    );
    assert!(
        ui.cx.debug_bounds("toggle-group-4").is_some(),
        "toggle-group-4 should be visible"
    );

    ui.click("toggle-group-2");
    assert!(
        ui.cx.debug_bounds("toggle-group-3").is_none(),
        "child should be hidden after collapse"
    );
    assert!(
        ui.cx.debug_bounds("toggle-group-4").is_none(),
        "grandchild should be hidden after collapse"
    );

    ui.click("toggle-group-2");
    assert!(
        ui.cx.debug_bounds("toggle-group-3").is_some(),
        "child should be restored"
    );
    assert!(
        ui.cx.debug_bounds("toggle-group-4").is_some(),
        "grandchild should be restored"
    );

    ui.chat();
    assert!(
        ui.cx.debug_bounds("toggle-group-2").is_some(),
        "chat toggle-group-2 should be visible"
    );
    assert!(
        ui.cx.debug_bounds("toggle-group-3").is_some(),
        "chat toggle-group-3 should be visible"
    );
    assert!(
        ui.cx.debug_bounds("toggle-group-4").is_some(),
        "chat toggle-group-4 should be visible"
    );

    ui.click("toggle-group-2");
    assert!(
        ui.cx.debug_bounds("toggle-group-3").is_none(),
        "chat child should be hidden after collapse"
    );
    assert!(
        ui.cx.debug_bounds("toggle-group-4").is_none(),
        "chat grandchild should be hidden after collapse"
    );

    ui.click("toggle-group-2");
    assert!(
        ui.cx.debug_bounds("toggle-group-3").is_some(),
        "chat child should be restored"
    );
    assert!(
        ui.cx.debug_bounds("toggle-group-4").is_some(),
        "chat grandchild should be restored"
    );
}

// gpui-migration-and-groups AC-008/009、BN-007/008：从独立连接读取父子关系和成员，
// 不以当前帧可见的行推断折叠分支是否已保存。
fn tree_rows(db: &Db, scope: GroupScope) -> Vec<(i64, Option<i64>, String, bool)> {
    match scope {
        GroupScope::Image => db
            .list_topic_groups()
            .unwrap()
            .into_iter()
            .map(|g| (g.id, g.parent_id, g.name, g.collapsed))
            .collect(),
        GroupScope::Chat => db
            .list_conversation_groups(1)
            .unwrap()
            .into_iter()
            .map(|g| (g.id, g.parent_id, g.name, g.collapsed))
            .collect(),
    }
}

fn entry_group(db: &Db, scope: GroupScope, id: i64) -> i64 {
    match scope {
        GroupScope::Image => db.get_topic(id).unwrap().unwrap().group_id,
        GroupScope::Chat => db.get_conversation(id).unwrap().unwrap().group_id,
    }
}

fn tree_fixture(cx: &mut TestAppContext) -> Ui {
    let mut ui = Ui::new(cx, |db| {
        let parent = db.create_topic_group("项目").unwrap();
        db.create_topic_in_group(Some(parent)).unwrap();
        let parent = db.create_conversation_group(1, "项目").unwrap();
        db.create_conversation_in_group(1, Some(parent)).unwrap();
    });
    ui.cx.simulate_resize(size(px(900.), px(600.)));
    ui.draw();
    ui
}

#[gpui::test]
fn tree_v4_create_subgroups_and_block_parent_deletion(cx: &mut TestAppContext) {
    let mut ui = tree_fixture(cx);
    for scope in [GroupScope::Image, GroupScope::Chat] {
        if scope == GroupScope::Chat {
            ui.chat();
        }
        ui.click("toggle-group-2");
        ui.right_click("toggle-group-2");
        ui.key("down down down enter");
        ui.cx.simulate_input("   ");
        ui.key("enter");
        assert_eq!(tree_rows(&ui.reopen(), scope).len(), 2);
        ui.cx.simulate_input("  子组  ");
        ui.draw();
        ui.click("modal-save");
        ui.click("group-menu-3");
        ui.key("down down down enter");
        ui.cx.simulate_input("孙组");
        ui.key("enter");
        assert!(ui.bounds("toggle-group-3").left() > ui.bounds("toggle-group-2").left());
        assert!(ui.bounds("toggle-group-4").left() > ui.bounds("toggle-group-3").left());
        let rows = tree_rows(&ui.reopen(), scope);
        assert_eq!(
            &rows[1..],
            &[
                (2, None, "项目".into(), false),
                (3, Some(2), "子组".into(), false),
                (4, Some(3), "孙组".into(), false),
            ]
        );

        ui.click("toggle-group-2");
        let before = tree_rows(&ui.reopen(), scope);
        ui.click("group-menu-2");
        ui.key("up enter");
        assert!(ui.cx.debug_bounds("confirm-delete").is_none());
        ui.read(|c| {
            assert!(c.confirm.is_none());
            assert_eq!(c.banner.as_deref(), Some("请先移走所有子分组"));
        });
        assert_eq!(tree_rows(&ui.reopen(), scope), before);
        assert_eq!(entry_group(&ui.reopen(), scope, 1), 2);
    }
}

#[gpui::test]
fn tree_v4_move_branch_and_entry_then_delete_leaf(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, |db| {
        let p = db.create_topic_group("项目").unwrap();
        let c = db.create_topic_group_under("设计", Some(p)).unwrap();
        db.create_topic_group_under("素材", Some(c)).unwrap();
        db.create_topic_in_group(Some(p)).unwrap();
        db.create_topic().unwrap();
        let p = db.create_conversation_group(1, "项目").unwrap();
        let c = db
            .create_conversation_group_under(1, "设计", Some(p))
            .unwrap();
        db.create_conversation_group_under(1, "素材", Some(c))
            .unwrap();
        db.create_conversation_in_group(1, Some(p)).unwrap();
        db.create_conversation(1).unwrap();
        let other = db.add_assistant("其他助手", "").unwrap();
        db.create_conversation_group(other, "另一棵树").unwrap();
    });
    for (scope, editor) in [
        (GroupScope::Image, ComposerScope::Image),
        (GroupScope::Chat, ComposerScope::Chat),
    ] {
        if scope == GroupScope::Chat {
            ui.chat();
        }
        ui.click("select-entry-2");
        ui.paste(editor, "移动前的草稿");
        ui.click("toggle-group-3");
        ui.click("toggle-group-2");
        ui.click("entry-menu-2");
        ui.key("up up enter");
        assert!(ui.cx.debug_bounds("move-destination-root").is_none());
        assert!(ui.bounds("move-to-4").left() > ui.bounds("move-to-3").left());
        ui.click("move-to-4");
        ui.bounds("select-entry-2");
        assert_eq!(entry_group(&ui.reopen(), scope, 2), 4);
        assert!(tree_rows(&ui.reopen(), scope).iter().all(|r| !r.3));

        ui.right_click("toggle-group-3");
        ui.key("up up enter");
        ui.bounds("move-to-1");
        ui.bounds("move-to-2");
        for excluded in ["move-to-3", "move-to-4", "move-to-5", "move-to-6"] {
            assert!(
                ui.cx.debug_bounds(excluded).is_none(),
                "非法目标 {excluded}"
            );
        }
        ui.click("move-destination-root");
        let rows = tree_rows(&ui.reopen(), scope);
        assert_eq!(rows[2].1, None);
        assert_eq!(rows[3].1, Some(3));
        assert_eq!(
            ui.bounds("toggle-group-3").left(),
            ui.bounds("toggle-group-2").left()
        );

        // 从顶层移入已折叠的 default；取消不写入，提交才展开接收路径。
        ui.click("toggle-group-1");
        let before = tree_rows(&ui.reopen(), scope);
        ui.click("group-menu-3");
        ui.key("up up enter");
        ui.click("modal-cancel");
        assert_eq!(tree_rows(&ui.reopen(), scope), before);
        ui.click("group-menu-3");
        ui.key("up up enter");
        ui.click("move-to-1");
        let rows = tree_rows(&ui.reopen(), scope);
        assert!(!rows[0].3);
        assert_eq!(rows[2].1, Some(1));
        assert_eq!(rows[3].1, Some(3));
        ui.bounds("select-entry-2");
        ui.click("group-menu-2");
        ui.key("up enter");
        assert_eq!(entry_group(&ui.reopen(), scope, 1), 2);
        ui.click("confirm-delete");
        let db = ui.reopen();
        assert_eq!(entry_group(&db, scope, 1), 1);
        assert_eq!(entry_group(&db, scope, 2), 4);
        assert!(ui.cx.debug_bounds("toggle-group-2").is_none());
        assert_eq!(ui.draft(editor), "移动前的草稿");
        assert_eq!(
            ui.read(|c| match scope {
                GroupScope::Image => c.current_topic,
                GroupScope::Chat => c.current_conversation,
            }),
            Some(2)
        );
    }
}

#[gpui::test]
fn tree_v4_recheck_children_when_confirming_delete(cx: &mut TestAppContext) {
    let mut ui = tree_fixture(cx);
    for scope in [GroupScope::Image, GroupScope::Chat] {
        if scope == GroupScope::Chat {
            ui.chat();
        }
        ui.right_click("toggle-group-2");
        ui.key("up enter");
        ui.bounds("confirm-delete");
        let peer = ui.reopen();
        match scope {
            GroupScope::Image => peer.create_topic_group_under("并发新建", Some(2)).unwrap(),
            GroupScope::Chat => peer
                .create_conversation_group_under(1, "并发新建", Some(2))
                .unwrap(),
        };
        let before = tree_rows(&peer, scope);
        ui.click("confirm-delete");
        ui.bounds("toggle-group-3");
        ui.read(|c| {
            assert!(c.confirm.is_none());
            assert_eq!(c.banner.as_deref(), Some("请先移走所有子分组"));
        });
        assert_eq!(tree_rows(&peer, scope), before);
        assert_eq!(entry_group(&peer, scope, 1), 2);
    }
}

#[gpui::test]
fn tree_v4_deep_destination_stays_clickable_in_small_window(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, |db| {
        db.create_topic().unwrap();
        let mut parent = None;
        for n in 1..=32 {
            parent = Some(
                db.create_topic_group_under(&format!("第{n}层-{}", "长名称".repeat(20)), parent)
                    .unwrap(),
            );
        }
        db.set_topic_group_collapsed(2, true).unwrap();
    });
    ui.cx.simulate_resize(size(px(900.), px(600.)));
    ui.draw();
    ui.click("entry-menu-1");
    ui.key("up up enter");
    let first = ui.bounds("move-to-2");
    ui.cx.simulate_event(ScrollEvent {
        position: first.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-3000.))),
        ..Default::default()
    });
    ui.draw();
    let last = ui.bounds("move-to-33");
    assert!(last.left() > first.left() && last.right() <= first.right() + px(2.));
    ui.click("move-to-33");
    assert_eq!(entry_group(&ui.reopen(), GroupScope::Image, 1), 33);
}

// multimodal-chat-and-image-edit AC-001 / AC-003 / BN-002：
// OpenAI Chat Completions 协议配置、助手参数、Thinking 折叠、Token 用量与原始请求。
#[gpui::test]
fn m1_openai_chat_completions_params_thinking_usage_and_raw(cx: &mut TestAppContext) {
    let server = MockServer::start(vec![
        (
            "/models",
            Reply::json(200, r#"{"data":[{"id":"deepseek-r1"}]}"#),
        ),
        (
            "/chat/completions",
            Reply::sse(&[
                (
                    "message",
                    r#"{"choices":[{"delta":{"reasoning_content":"先分析一步"}}]}"#,
                ),
                (
                    "message",
                    r#"{"choices":[{"delta":{"content":"最终回答"}}]}"#,
                ),
                (
                    "message",
                    r#"{"choices":[],"usage":{"prompt_tokens":15,"completion_tokens":28}}"#,
                ),
                ("message", "[DONE]"),
            ]),
        ),
    ]);
    let mut ui = Ui::new(cx, |_| {});
    ui.click("nav-settings");
    ui.click("settings-providers");
    ui.click("add-provider");
    ui.edit("new-name", "Compat Gateway");
    ui.click("new-openai-chat");
    ui.edit("new-url", &server.base);
    ui.edit("new-key", TOKEN);
    ui.click("submit-provider");
    let p = ui.reopen().list_providers().unwrap().remove(0);
    assert_eq!(p.kind, ProviderKind::OpenAIChat);
    ui.click("choose-models");
    ui.wait_for("拉取模型", |u| {
        u.cx.debug_bounds("model-first").is_some()
    });
    ui.click("select-matching");
    ui.click("save-models");

    ui.click("settings-assistants");
    ui.edit("assistant-temperature", "0.7");
    ui.edit("assistant-max-tokens", "512");
    ui.edit("assistant-history-limit", "5");
    ui.click("reasoning-high");
    let saved = ui.reopen().list_assistants().unwrap().remove(0);
    assert_eq!(saved.temperature, Some(0.7));
    assert_eq!(saved.max_tokens, Some(512));
    assert_eq!(saved.history_limit, Some(5));
    assert_eq!(saved.reasoning_effort.as_deref(), Some("high"));

    ui.chat();
    ui.paste(ComposerScope::Chat, "解释递归");
    ui.click("chat-send");
    ui.wait_sent(ComposerScope::Chat, 2);

    let reqs = server.recorded();
    let chat_req = reqs
        .iter()
        .find(|r| r.path == "/chat/completions")
        .expect("应请求 /chat/completions");
    let body: Value = serde_json::from_str(&chat_req.body).unwrap();
    assert_eq!(body["model"], "deepseek-r1");
    assert_eq!(body["temperature"], 0.7);
    assert_eq!(body["max_tokens"], 512);
    assert_eq!(body["reasoning_effort"], "high");

    // Thinking 默认折叠，点击展开
    ui.bounds("chat-thinking-toggle");
    assert!(ui.cx.debug_bounds("chat-thinking-body").is_none());
    ui.click("chat-thinking-toggle");
    ui.bounds("chat-thinking-body");

    // Token 用量与原始请求查看（不含 API Key）
    ui.bounds("chat-usage");
    assert!(ui.cx.debug_bounds("chat-raw-request").is_none());
    ui.click("chat-raw-toggle");
    ui.bounds("chat-raw-request");
    let msgs = ui.reopen().list_chat_messages(1).unwrap();
    assert_eq!(msgs[1].thinking, "先分析一步");
    assert_eq!(msgs[1].content, "最终回答");
    assert_eq!(msgs[1].input_tokens, Some(15));
    assert_eq!(msgs[1].output_tokens, Some(28));
    assert!(
        !msgs[0]
            .request_json
            .as_deref()
            .unwrap_or_default()
            .contains(TOKEN)
    );
}

// multimodal-chat-and-image-edit AC-002 / BN-004：
// 真实流式停止（含迟到 chunk 丢弃）、重新生成、编辑用户消息截断重发、删除单条消息。
#[gpui::test]
fn m1_chat_stop_regenerate_edit_resend_and_delete(cx: &mut TestAppContext) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    let server = MockServer::start(vec![(
        "/chat/completions",
        Reply::sse(&[
            (
                "message",
                r#"{"choices":[{"delta":{"content":"新回复内容"}}]}"#,
            ),
            ("message", "[DONE]"),
        ]),
    )]);
    let slow_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let slow_base = format!("http://{}", slow_listener.local_addr().unwrap());
    let (release_tx, release_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = slow_listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let chunk1 = concat!(
                "HTTP/1.1 200 OK\r\n",
                "Content-Type: text/event-stream\r\n",
                "Connection: close\r\n\r\n",
                "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"半截思考\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"半截正文\"}}]}\n\n",
            );
            let _ = stream.write_all(chunk1.as_bytes());
            let _ = stream.flush();
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            let late =
                "data: {\"choices\":[{\"delta\":{\"content\":\"迟到文本\"}}]}\n\ndata: [DONE]\n\n";
            let _ = stream.write_all(late.as_bytes());
            let _ = stream.flush();
        }
    });

    let mut ui = Ui::new(cx, |db| {
        provider(db, &server, ProviderKind::OpenAIChat, &["chat-m"]);
        let slow_id = db
            .add_provider("Slow", &slow_base, TOKEN, ProviderKind::OpenAIChat)
            .unwrap();
        db.set_provider_models(slow_id, &["slow-m".into()]).unwrap();
    });
    ui.chat();
    ui.paste(ComposerScope::Chat, "第一轮问题");
    ui.click("chat-send");
    ui.wait_sent(ComposerScope::Chat, 2);

    // 切到慢流式模型，发第二轮，收到部分正文与思考后点击停止按钮
    ui.view.update(&mut ui.cx, |v, cx| {
        let slow_id = v.core.providers[1].id;
        v.core.talk_model = Some((slow_id, "slow-m".into()));
        cx.notify();
    });
    ui.draw();
    ui.paste(ComposerScope::Chat, "第二轮");
    ui.click("chat-send");
    ui.wait_for("收到半截流式内容", |u| {
        u.read(|c| {
            c.streaming.values().any(|s| s.contains("半截正文"))
                && c.streaming_thinking
                    .values()
                    .any(|s| s.contains("半截思考"))
        })
    });
    assert!(ui.cx.debug_bounds("chat-send").is_none());
    ui.click("chat-stop");
    let _ = release_tx.send(());
    std::thread::sleep(Duration::from_millis(50));
    ui.draw();
    assert!(ui.cx.debug_bounds("chat-send").is_some());
    let after_stop = ui.reopen().list_chat_messages(1).unwrap();
    assert_eq!(after_stop.len(), 4);
    assert_eq!(after_stop[3].status, Status::Interrupted);
    assert_eq!(after_stop[3].content, "半截正文");
    assert_eq!(after_stop[3].thinking, "半截思考");

    // 切回快速模型，编辑第一条用户消息并重发（应截断后面全部消息并重发）
    ui.view.update(&mut ui.cx, |v, cx| {
        let fast_id = v.core.providers[0].id;
        v.core.talk_model = Some((fast_id, "chat-m".into()));
        cx.notify();
    });
    ui.draw();
    ui.click("chat-edit-1");
    ui.cx.update(|w, cx| {
        let editor = ui
            .view
            .read(cx)
            .chat_state
            .editing_message
            .as_ref()
            .unwrap()
            .editor
            .clone();
        editor.update(cx, |i, cx| {
            i.focus(w, cx);
            i.replace_text_in_range(
                Some(0..i.value().encode_utf16().count()),
                "修改后的首问",
                w,
                cx,
            );
        });
    });
    ui.draw();
    ui.click("chat-edit-save");
    ui.click("retry-replace");
    ui.wait_sent(ComposerScope::Chat, 2);
    let after_edit = ui.reopen().list_chat_messages(1).unwrap();
    assert_eq!(after_edit.len(), 2);
    assert_eq!(after_edit[0].content, "修改后的首问");
    assert!(
        after_edit[0]
            .request_json
            .as_deref()
            .unwrap_or_default()
            .contains("修改后的首问")
    );
    assert_eq!(after_edit[1].content, "新回复内容");

    // 重新生成该条助手回复
    let before_reqs = server.recorded().len();
    ui.click("chat-regenerate");
    ui.wait_sent(ComposerScope::Chat, 2);
    assert_eq!(server.recorded().len(), before_reqs + 1);

    // 删除单条消息
    ui.click("chat-delete-message");
    assert_eq!(ui.reopen().list_chat_messages(1).unwrap().len(), 1);
}

// multimodal-chat-and-image-edit AC-004 / BN-002 / BN-003 / BN-005：
// 聊天图片/PDF/文本附件草稿隔离、非法文件拦截、剪贴板贴图、多协议发送脱敏、缩略图预览与 Markdown 内联图。
#[gpui::test]
fn m2_chat_attachments_draft_send_preview_and_inline_markdown_image(cx: &mut TestAppContext) {
    let png = tiny_png();
    let png_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png);
    let reply_md =
        format!("看这张内联图：\n\n![内联示例](data:image/png;base64,{png_b64})\n\n说明完成");
    let reply_event = json!({"choices":[{"delta":{"content": reply_md}}]}).to_string();
    let server = MockServer::start(vec![(
        "/chat/completions",
        Reply::sse(&[("message", &reply_event), ("message", "[DONE]")]),
    )]);
    let mut ui = Ui::new(cx, |db| {
        provider(db, &server, ProviderKind::OpenAIChat, &["vision-m"]);
        let aid = db.list_assistants().unwrap()[0].id;
        db.create_conversation(aid).unwrap();
        db.create_conversation(aid).unwrap();
    });
    ui.cx.simulate_resize(size(px(900.), px(600.)));
    ui.chat();
    ui.click("select-entry-1");

    // 写入临时文件：合法 PDF、合法文本、非法二进制
    let tmp = tempfile::tempdir().unwrap();
    let pdf_path = tmp.path().join("report.pdf");
    let txt_path = tmp.path().join("code.rs");
    let bad_path = tmp.path().join("bad.bin");
    std::fs::write(&pdf_path, b"%PDF-1.4\nbody").unwrap();
    std::fs::write(&txt_path, b"fn hello() {}").unwrap();
    std::fs::write(&bad_path, [0u8, 1, 2, 0xff]).unwrap();

    // 拦截非法二进制文件（BN-003）
    ui.view.update(&mut ui.cx, |v, cx| {
        assert!(!v.core.add_chat_attachment_file(&bad_path));
        assert!(v.core.banner.is_some());
        assert!(v.core.add_chat_attachment_file(&pdf_path));
        assert!(v.core.add_chat_attachment_file(&txt_path));
        cx.notify();
    });
    ui.draw();
    ui.bounds("chat-attach-btn");
    ui.bounds("chat-draft-attachments");
    // 移除首个附件（PDF），再通过剪贴板粘贴一张 PNG 图片
    ui.click("chat-remove-attachment-0");
    assert_eq!(ui.read(|c| c.chat_attachments_draft.get(Some(1)).len()), 1);
    let gpui_img = gpui::Image::from_bytes(gpui::ImageFormat::Png, png.clone());
    ui.cx
        .write_to_clipboard(gpui::ClipboardItem::new_image(&gpui_img));
    ui.view.update(&mut ui.cx, |v, cx| {
        assert!(v.paste_clipboard_image_for_chat(cx));
    });
    ui.draw();
    assert_eq!(ui.read(|c| c.chat_attachments_draft.get(Some(1)).len()), 2);

    // 切换对话验证附件草稿隔离，再切回
    ui.click("select-entry-2");
    assert!(ui.cx.debug_bounds("chat-draft-attachments").is_none());
    ui.click("select-entry-1");
    ui.bounds("chat-draft-attachments");

    // 900×600 下输入舱与发送/附件按钮均不越界（BN-005）
    let card = ui.bounds("chat-composer");
    let send = ui.bounds("chat-send");
    let attach = ui.bounds("chat-attach-btn");
    assert!(send.bottom() <= card.bottom() && attach.bottom() <= card.bottom());

    // 空文本但有附件时允许发送
    ui.click("chat-send");
    ui.wait_sent(ComposerScope::Chat, 2);
    assert!(ui.cx.debug_bounds("chat-draft-attachments").is_none());

    // 校验上游 wire 请求携带图片 base64 与文本内容，而数据库 request_json 脱敏不含原 base64 与 API Key
    let req_body: Value = serde_json::from_str(&server.recorded()[0].body).unwrap();
    let req_str = req_body.to_string();
    assert!(req_str.contains(&png_b64));
    assert!(req_str.contains("fn hello() {}"));
    let db = ui.reopen();
    let msgs = db.list_chat_messages(1).unwrap();
    assert_eq!(msgs[0].attachments.len(), 2);
    let stored_req = msgs[0].request_json.as_deref().unwrap_or_default();
    assert!(!stored_req.contains(&png_b64));
    assert!(!stored_req.contains(TOKEN));

    // 用户气泡附件图片缩略图与文件卡片均渲染，点击缩略图打开 viewer 并 Esc 关闭
    ui.bounds("chat-attachment-file");
    ui.click("chat-attachment-image");
    ui.bounds("viewer-panel");
    ui.key("escape");
    assert!(ui.cx.debug_bounds("viewer-panel").is_none());

    // 助手回复中的 Markdown 内联 data URI 图片渲染并支持点击预览
    ui.click("md-image");
    ui.bounds("viewer-panel");
    ui.key("escape");
    assert!(ui.cx.debug_bounds("viewer-panel").is_none());
}

// multimodal-chat-and-image-edit AC-005 / BN-002 / BN-005：
// 生图宽高比预设、张数 n、一键用作参考图 -> /images/edits multipart、Chat 多轮连续改图与说明文本。
#[gpui::test]
fn m3_image_modes_count_aspect_ratio_edit_and_chat_multiturn(cx: &mut TestAppContext) {
    use imageclient::db::ImageMode;

    let png_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, tiny_png());
    let mut png2_buf = Vec::new();
    image::RgbaImage::from_pixel(3, 2, image::Rgba([200, 40, 20, 255]))
        .write_to(
            &mut std::io::Cursor::new(&mut png2_buf),
            image::ImageFormat::Png,
        )
        .unwrap();
    let png2_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png2_buf);
    let gen_body = json!({"data": [{"b64_json": png_b64}, {"b64_json": png2_b64}]}).to_string();
    let edit_body = json!({"data": [{"b64_json": png_b64}]}).to_string();
    let chat_img_reply = json!({
        "choices": [{
            "message": {
                "content": format!("已将背景调整为夜景：\n\n![夜景](data:image/png;base64,{png_b64})")
            }
        }]
    })
    .to_string();

    let server = MockServer::start(vec![
        ("/images/generations", Reply::json(200, &gen_body)),
        ("/images/edits", Reply::json(200, &edit_body)),
        ("/chat/completions", Reply::json(200, &chat_img_reply)),
    ]);

    let mut ui = Ui::new(cx, |db| {
        provider(db, &server, ProviderKind::OpenAIChat, &["gpt-image-1"]);
    });

    // 1. 标准生图：选择 16:9 宽高比与张数 2
    ui.click("ratio-16-9");
    ui.click("image-count-2");
    ui.paste(ComposerScope::Image, "海边日落");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 2);
    ui.wait_for("缩略图加载", |u| {
        u.cx.debug_bounds("image-use-as-ref").is_some()
    });

    let req0: Value = serde_json::from_str(&server.recorded()[0].body).unwrap();
    assert_eq!(server.recorded()[0].path, "/images/generations");
    assert_eq!(req0["size"], "1792x1024");
    assert_eq!(req0["n"], 2);
    assert_eq!(ui.reopen().list_messages(1).unwrap()[1].images.len(), 2);

    // 2. 一键“用作参考图”自动切到编辑模式，校验 /images/edits multipart 请求
    ui.click("image-use-as-ref");
    assert_eq!(ui.read(|c| c.image_mode), ImageMode::Edit);
    ui.bounds("image-draft-references");
    ui.bounds("image-ref-btn");
    ui.bounds("image-mask-btn");
    ui.paste(ComposerScope::Image, "加上一艘帆船");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 4);
    assert!(ui.cx.debug_bounds("image-draft-references").is_none());
    let req1 = &server.recorded()[1];
    assert_eq!(req1.path, "/images/edits");
    assert!(req1.body.contains("加上一艘帆船"));
    ui.bounds("image-msg-ref");

    // 3. 切到 Chat 多轮生图模式，发送连续改图指令，校验携带历史图并渲染 assistant_text
    ui.click("image-mode-chat");
    assert_eq!(ui.read(|c| c.image_mode), ImageMode::Chat);
    ui.paste(ComposerScope::Image, "把背景改成夜景");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 6);
    let req2 = &server.recorded()[2];
    assert_eq!(req2.path, "/chat/completions");
    let body2: Value = serde_json::from_str(&req2.body).unwrap();
    assert!(body2.to_string().contains(&png_b64));
    assert!(body2.to_string().contains("把背景改成夜景"));

    ui.bounds("image-assistant-text");
    let persisted = ui.reopen().list_messages(1).unwrap();
    assert_eq!(persisted[4].mode, ImageMode::Chat);
    assert!(
        !persisted[4]
            .request_json
            .as_deref()
            .unwrap_or_default()
            .contains(&png_b64)
    );
    assert!(
        !persisted[4]
            .request_json
            .as_deref()
            .unwrap_or_default()
            .contains(TOKEN)
    );
    assert_eq!(
        persisted[5].assistant_text.as_deref(),
        Some("已将背景调整为夜景：")
    );
    assert_eq!(persisted[5].images.len(), 1);
}

// multimodal-chat-and-image-edit AC-006 / BN-002 / BN-005：
// 全局搜索（Cmd+K / 按钮、跨助手跳转）、Markdown 导出、浅色/深色/跟随系统主题切换与快捷键。
#[gpui::test]
fn m4_search_export_theme_and_shortcuts(cx: &mut TestAppContext) {
    use imageclient::core::Page;
    use imageclient::db::{SentRequest, ThemePreference};
    use imageclient::title::TitleSource;

    let mut ui = Ui::new(cx, |db| {
        let pid = db
            .add_provider("P", "https://example.invalid", TOKEN, ProviderKind::OpenAI)
            .unwrap();
        let t = db.create_topic().unwrap();
        db.set_topic_title(t.id, "极光海报", TitleSource::Manual, None)
            .unwrap();
        db.add_user_message(
            t.id,
            "绘制 100% 极光山脉",
            &SentRequest {
                provider_id: pid,
                model_id: "img".into(),
                size: "1024x1024".into(),
                request_json: "{}".into(),
            },
        )
        .unwrap();

        let a2 = db.add_assistant("架构师", "关注并发安全").unwrap();
        let c = db.create_conversation(a2).unwrap();
        db.set_conversation_title(c.id, "锁优化笔记", TitleSource::Manual, None)
            .unwrap();
        db.add_chat_user(c.id, "解释读写锁饥饿", pid, "chat", r#"{"secret":"nope"}"#)
            .unwrap();
        let reply = db.add_chat_pending(c.id).unwrap();
        db.finish_chat_ex(
            reply,
            Status::Success,
            "使用公平队列避免饥饿",
            Some(200),
            None,
            "分析写者优先级",
            None,
            Some(12),
            Some(34),
        )
        .unwrap();
    });

    // 1. 主题切换：浅色 -> 深色 -> 跟随系统，并验证持久化与实时 ThemeMode
    ui.click("nav-settings");
    ui.click("settings-preferences");
    ui.click("theme-dark");
    assert_eq!(
        ui.reopen().load_settings().unwrap().ui_theme,
        ThemePreference::Dark
    );
    ui.cx.update(|_, cx| {
        assert_eq!(cx.theme().mode, ThemeMode::Dark);
        assert_eq!(cx.theme().background, theme::color(theme::DARK_CHAT_BG));
    });
    ui.click("theme-system");
    assert_eq!(
        ui.reopen().load_settings().unwrap().ui_theme,
        ThemePreference::System
    );
    ui.click("theme-light");
    assert_eq!(
        ui.reopen().load_settings().unwrap().ui_theme,
        ThemePreference::Light
    );
    ui.cx.update(|_, cx| {
        assert_eq!(cx.theme().mode, ThemeMode::Light);
        assert_eq!(cx.theme().background, theme::color(theme::CHAT_BG));
    });

    // 2. 全局搜索：点击搜索入口 -> 搜索跨助手聊天内容 -> 点击结果跳转并校验导出按钮
    ui.click("nav-search");
    ui.bounds("search-modal");
    ui.bounds("search-empty");
    ui.cx.simulate_input("读写锁饥饿");
    ui.draw();
    ui.click("search-hit-0");
    assert!(ui.cx.debug_bounds("search-modal").is_none());
    assert_eq!(ui.read(|c| c.page), Page::Talk);
    assert_eq!(ui.read(|c| c.talk_assistant), Some(2));
    assert_eq!(ui.read(|c| c.current_conversation), Some(1));
    ui.bounds("chat-export-md");

    // 校验导出 Markdown 内容含思考块且不含敏感字段
    let export_path = ui.dir.path().join("chat_export.md");
    ui.view.read_with(&ui.cx, |v, _| {
        v.core.export_current_conversation(&export_path).unwrap();
    });
    let md = std::fs::read_to_string(&export_path).unwrap();
    assert!(md.contains("# 锁优化笔记"));
    assert!(md.contains("- 导出时间："));
    assert!(md.contains("架构师"));
    assert!(md.contains("<details>"));
    assert!(md.contains("分析写者优先级"));
    assert!(md.contains("使用公平队列避免饥饿"));
    assert!(!md.contains(TOKEN) && !md.contains("nope"));

    // 3. 快捷键：Cmd+K 打开搜索并跳转生图话题，Esc 关闭，Cmd+1/2/3 与 Cmd+N
    ui.key("cmd-k");
    ui.bounds("search-modal");
    ui.cx.simulate_input("100%");
    ui.draw();
    ui.click("search-hit-0");
    assert_eq!(ui.read(|c| c.page), Page::Chat);
    assert_eq!(ui.read(|c| c.current_topic), Some(1));

    ui.key("cmd-k");
    ui.bounds("search-modal");
    ui.key("escape");
    assert!(ui.cx.debug_bounds("search-modal").is_none());

    ui.key("cmd-3");
    assert_eq!(ui.read(|c| c.page), Page::Settings);
    ui.key("cmd-2");
    assert_eq!(ui.read(|c| c.page), Page::Talk);
    ui.key("cmd-1");
    assert_eq!(ui.read(|c| c.page), Page::Chat);
    ui.key("cmd-n");
    assert!(ui.read(|c| c.topics.len()) >= 2);
}

// 回归验证：同一生图话题续聊自动携带上一张图、Chat 改图无重复 User 轮次、生图页剪贴板贴参考图。
#[gpui::test]
fn m3_followup_carry_context_no_dup_chat_turn_and_clipboard_paste(cx: &mut TestAppContext) {
    use imageclient::db::ImageMode;

    let png_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, tiny_png());
    let gen_body = json!({"data": [{"b64_json": png_b64}]}).to_string();
    let edit_body = json!({"data": [{"b64_json": png_b64}]}).to_string();
    let chat_img_reply = json!({
        "choices": [{
            "message": {
                "content": format!("优化完成\n\n![img](data:image/png;base64,{png_b64})")
            }
        }]
    })
    .to_string();
    let server = MockServer::start(vec![
        ("/images/generations", Reply::json(200, &gen_body)),
        ("/images/edits", Reply::json(200, &edit_body)),
        ("/chat/completions", Reply::json(200, &chat_img_reply)),
    ]);

    let mut ui = Ui::new(cx, |db| {
        provider(db, &server, ProviderKind::OpenAIChat, &["gpt-image-2.6"]);
    });

    // Turn 1：标准生图
    ui.paste(ComposerScope::Image, "门户系统全貌");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 2);
    assert_eq!(server.recorded()[0].path, "/images/generations");

    // Turn 2：仍在生图模式下续聊 -> 自动携带 Turn 1 图片走 /images/edits（不再丢失上下文）
    ui.bounds("image-carry-context");
    ui.paste(ComposerScope::Image, "首页能优化下吗 只要干净的工作台");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 4);
    assert_eq!(server.recorded()[1].path, "/images/edits");
    assert!(server.recorded()[1].body.contains("首页能优化下吗"));

    // Turn 3：关闭“续聊携带上图”开关后 -> 走 /images/generations 全新生成
    ui.click("image-carry-context");
    ui.paste(ComposerScope::Image, "全新主题图标");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 6);
    assert_eq!(server.recorded()[2].path, "/images/generations");

    // Turn 4：切到 Chat 多轮改图模式 -> 严格 user/assistant 交替（绝不重复最后一条 user）且携带最新生成图
    ui.click("image-mode-chat");
    assert!(!ui.read(|c| c.image_carry_context));
    ui.click("image-carry-context");
    assert!(ui.read(|c| c.image_carry_context));
    ui.paste(ComposerScope::Image, "改为深色风格");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 8);
    let chat_req: Value = serde_json::from_str(&server.recorded()[3].body).unwrap();
    let msgs = chat_req["messages"].as_array().unwrap();
    let roles: Vec<&str> = msgs.iter().map(|m| m["role"].as_str().unwrap()).collect();
    for pair in roles.windows(2) {
        assert_ne!(pair[0], pair[1], "Chat 多轮改图出现连续重复角色：{roles:?}");
    }
    assert_eq!(*roles.last().unwrap(), "user");
    assert!(msgs.last().unwrap().to_string().contains(&png_b64));
    assert!(msgs.last().unwrap().to_string().contains("改为深色风格"));

    // 校验删除单条生图消息按钮
    let before_count = ui.reopen().list_messages(1).unwrap().len();
    let last_id = ui.reopen().list_messages(1).unwrap().last().unwrap().id;
    let del_selector: &'static str = Box::leak(format!("image-delete-{last_id}").into_boxed_str());
    ui.click(del_selector);
    assert_eq!(
        ui.reopen().list_messages(1).unwrap().len(),
        before_count - 1
    );

    // 生图页剪贴板贴参考图 -> 自动切入编辑模式并显示参考图条
    ui.click("image-mode-generate");
    let gpui_img = gpui::Image::from_bytes(gpui::ImageFormat::Png, tiny_png());
    ui.cx
        .write_to_clipboard(gpui::ClipboardItem::new_image(&gpui_img));
    ui.view.update(&mut ui.cx, |v, cx| {
        assert!(v.paste_clipboard_image_for_topic(cx));
    });
    ui.draw();
    assert_eq!(ui.read(|c| c.image_mode), ImageMode::Edit);
    ui.bounds("image-draft-references");

    // 真实慢速生图接口验证红色方块停止按钮 image-stop
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let slow_base = format!("http://{}", listener.local_addr().unwrap());
    let (done_tx, done_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = done_rx.recv_timeout(Duration::from_secs(5));
            let body = r#"{"data":[]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    ui.view.update(&mut ui.cx, |v, cx| {
        let slow_pid = v
            .core
            .db
            .add_provider("SlowImg", &slow_base, TOKEN, ProviderKind::OpenAI)
            .unwrap();
        v.core
            .db
            .set_provider_models(slow_pid, &["slow-img".into()])
            .unwrap();
        v.core.reload_providers();
        v.core.chat_model = Some((slow_pid, "slow-img".into()));
        v.core.set_image_mode(ImageMode::Generate);
        v.core.image_carry_context = false;
        cx.notify();
    });
    ui.draw();
    ui.paste(ComposerScope::Image, "慢速生成测试");
    ui.click("image-send");
    ui.wait_for("显示红色方块停止按钮", |u| {
        u.cx.debug_bounds("image-stop").is_some()
    });
    assert!(ui.cx.debug_bounds("image-send").is_none());
    ui.assert_fill("image-stop", theme::color(theme::ERROR));
    ui.click("image-stop");
    let _ = done_tx.send(());
    assert!(ui.cx.debug_bounds("image-send").is_some());
    assert_eq!(
        ui.reopen().list_messages(1).unwrap().last().unwrap().status,
        Status::Interrupted
    );
}

// 回归验证：重试历史生图消息时，覆盖截断其后的全部消息（不追加），且自动携带该消息之前的原图与前序长提示词上下文。
#[gpui::test]
fn m3_retry_replaces_subsequent_messages_and_carries_prior_prompt_and_image(
    cx: &mut TestAppContext,
) {
    use imageclient::db::{AssistantResult, ImageMode, ImageRecord, SentRequest};

    let png_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, tiny_png());
    let edit_body = json!({"data": [{"b64_json": png_b64}]}).to_string();
    let server = MockServer::start(vec![("/images/edits", Reply::json(200, &edit_body))]);

    let mut ui = Ui::new(cx, |db| {
        let pid = provider(db, &server, ProviderKind::OpenAI, &["gpt-image-2.6"]);
        let topic = db.create_topic().unwrap();
        let img1 = std::path::PathBuf::from(db.load_settings().unwrap().image_dir).join("t1.png");
        std::fs::create_dir_all(img1.parent().unwrap()).unwrap();
        std::fs::write(&img1, tiny_png()).unwrap();
        // Turn 1: 原始长提示词 + 绿色原图
        let u1 = db
            .add_user_message(
                topic.id,
                "采用 Ant Design 6 浅色风格，品牌绿 #00c06d，品牌名「统一服务治理平台」",
                &SentRequest {
                    provider_id: pid,
                    model_id: "gpt-image-2.6".into(),
                    size: "1024x1024".into(),
                    request_json: "{}".into(),
                },
            )
            .unwrap();
        let a1 = db.add_pending_assistant(topic.id, u1).unwrap();
        db.finish_assistant(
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
                    width: Some(2),
                    height: Some(3),
                    source_field: "b64_json".into(),
                    origin: None,
                }],
            },
        )
        .unwrap();
        // Turn 2: 旧版无参考图的 Generate 续聊 + 跑偏结果
        let u2 = db
            .add_user_message(
                topic.id,
                "首页能优化下吗 只要干净的工作台",
                &SentRequest {
                    provider_id: pid,
                    model_id: "gpt-image-2.6".into(),
                    size: "1024x1024".into(),
                    request_json: "{}".into(),
                },
            )
            .unwrap();
        let a2 = db.add_pending_assistant(topic.id, u2).unwrap();
        db.finish_assistant(
            a2,
            &AssistantResult {
                status: Status::Success,
                http_status: Some(200),
                response_body: Some("{}".into()),
                error: None,
                failures: Vec::new(),
                images: vec![],
            },
        )
        .unwrap();
        // Turn 3: 后续冗余消息（重试 Turn 2 时必须被截断覆盖）
        let u3 = db
            .add_user_message(
                topic.id,
                "还是不对",
                &SentRequest {
                    provider_id: pid,
                    model_id: "gpt-image-2.6".into(),
                    size: "1024x1024".into(),
                    request_json: "{}".into(),
                },
            )
            .unwrap();
        let a3 = db.add_pending_assistant(topic.id, u3).unwrap();
        db.finish_assistant(
            a3,
            &AssistantResult {
                status: Status::Success,
                http_status: Some(200),
                response_body: Some("{}".into()),
                error: None,
                failures: Vec::new(),
                images: vec![],
            },
        )
        .unwrap();
    });

    assert_eq!(ui.reopen().list_messages(1).unwrap().len(), 6);
    // 重试 Turn 2（user_message_id = 3）
    ui.view.update(&mut ui.cx, |v, cx| {
        v.core.retry(3);
        cx.notify();
    });
    ui.draw();
    ui.click("retry-replace");
    ui.wait_sent(ComposerScope::Image, 4);

    // 1. 后续 Turn 3 已被覆盖截断（仅剩 Turn 1 + Turn 2 共 4 条，而非追加变成 7 条）
    let msgs = ui.reopen().list_messages(1).unwrap();
    assert_eq!(msgs.len(), 4);
    assert_eq!(msgs[2].id, 3);
    assert_eq!(msgs[2].mode, ImageMode::Edit);
    assert_eq!(msgs[2].references.len(), 1);
    assert!(msgs[2].references[0].filename == "t1.png");
    assert_eq!(msgs[3].parent_id, Some(3));
    assert_eq!(msgs[3].images.len(), 1);

    // 2. 实际发往 /images/edits 的 multipart 请求同时包含 Turn 1 原始长提示词上下文与 Turn 2 修改要求
    let req = &server.recorded()[0];
    assert_eq!(req.path, "/images/edits");
    assert!(req.body.contains("统一服务治理平台"));
    assert!(req.body.contains("#00c06d"));
    assert!(req.body.contains("首页能优化下吗 只要干净的工作台"));
}

// 回归验证：生图与聊天双页 Fork 新会话、生图用户消息编辑并重试、聊天用户消息覆盖截断重试、Cmd+, 与 Cmd+N 默认聊天快捷键。
#[gpui::test]
fn m5_fork_image_edit_retry_chat_retry_and_shortcuts(cx: &mut TestAppContext) {
    use imageclient::core::Page;

    let png_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, tiny_png());
    let gen_body = json!({"data": [{"b64_json": png_b64}]}).to_string();
    let edit_body = json!({"data": [{"b64_json": png_b64}]}).to_string();
    let server = MockServer::start(vec![
        ("/images/generations", Reply::json(200, &gen_body)),
        ("/images/edits", Reply::json(200, &edit_body)),
        (
            "/chat/completions",
            Reply::sse(&[
                (
                    "message",
                    r#"{"choices":[{"delta":{"content":"聊天回复"}}]}"#,
                ),
                ("message", "[DONE]"),
            ]),
        ),
    ]);

    let mut ui = Ui::new(cx, |db| {
        provider(
            db,
            &server,
            ProviderKind::OpenAIChat,
            &["gpt-image-2.6", "chat-m"],
        );
    });

    // 1. 生图：生成两轮
    ui.paste(ComposerScope::Image, "绿色门户主视觉");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 2);
    ui.paste(ComposerScope::Image, "去掉左侧菜单");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 4);
    ui.wait_for("等待生图缩略图与操作栏", |u| {
        u.cx.debug_bounds("image-fork-2").is_some()
    });

    // 位置 ①：对第 1 轮助手消息（id=2）点击 Fork -> 创建仅含第 1 轮的新话题并切过去
    ui.click("image-fork-2");
    let forked_topic_id = ui.read(|c| c.current_topic).unwrap();
    assert_ne!(forked_topic_id, 1);
    let db = ui.reopen();
    assert!(
        db.get_topic(forked_topic_id)
            .unwrap()
            .unwrap()
            .title
            .ends_with("· 分支")
    );
    assert_eq!(db.list_messages(forked_topic_id).unwrap().len(), 2);
    assert_eq!(db.list_messages(1).unwrap().len(), 4);

    // 切回原话题，位置 ②：点击第 2 轮用户消息（id=3）编辑并重试 -> 更新正文并携带第 1 轮上下文发 /images/edits
    ui.click("select-entry-1");
    ui.click("image-edit-3");
    ui.cx.update(|w, cx| {
        let (_, editor) = ui
            .view
            .read(cx)
            .image_state
            .editing_message
            .clone()
            .unwrap();
        editor.update(cx, |i, cx| {
            i.focus(w, cx);
            i.replace_text_in_range(
                Some(0..i.value().encode_utf16().count()),
                "改为极简纯白工作台",
                w,
                cx,
            );
        });
    });
    ui.draw();
    ui.click("image-edit-save");
    ui.wait_sent(ComposerScope::Image, 4);
    let after_edit = ui.reopen().list_messages(1).unwrap();
    assert_eq!(after_edit.len(), 4);
    assert_eq!(after_edit[2].content, "改为极简纯白工作台");
    let last_edit_req = server.recorded().last().unwrap().body.clone();
    assert!(last_edit_req.contains("绿色门户主视觉"));
    assert!(last_edit_req.contains("改为极简纯白工作台"));

    // 2. 聊天：发两轮 -> 对第 1 轮助手回复（id=2）Fork -> 切回原对话点击第 1 轮用户消息重试（覆盖截断）
    ui.chat();
    ui.paste(ComposerScope::Chat, "第一轮聊");
    ui.click("chat-send");
    ui.wait_sent(ComposerScope::Chat, 2);
    ui.paste(ComposerScope::Chat, "第二轮聊");
    ui.click("chat-send");
    ui.wait_sent(ComposerScope::Chat, 4);

    ui.click("chat-fork-2");
    let forked_conv_id = ui.read(|c| c.current_conversation).unwrap();
    assert_ne!(forked_conv_id, 1);
    let db = ui.reopen();
    assert!(
        db.get_conversation(forked_conv_id)
            .unwrap()
            .unwrap()
            .title
            .ends_with("· 分支")
    );
    assert_eq!(db.list_chat_messages(forked_conv_id).unwrap().len(), 2);
    assert_eq!(db.list_chat_messages(1).unwrap().len(), 4);

    ui.click("select-entry-1");
    ui.click("chat-retry-1");
    ui.click("retry-replace");
    ui.wait_sent(ComposerScope::Chat, 2);
    assert_eq!(ui.reopen().list_chat_messages(1).unwrap().len(), 2);

    // 3. 快捷键与偏好设置：Cmd+, 打开设置；测试 Cmd+Q 偏好默认最小化到菜单栏及切换持久化；
    // 在设置页按 Cmd+N 默认切回聊天并新建对话；Cmd+W 关闭当前对话/话题（保留历史不删除）
    use imageclient::db::CmdQBehavior;
    assert_eq!(
        ui.reopen().load_settings().unwrap().cmd_q_behavior,
        CmdQBehavior::HideToTray
    );
    ui.key("cmd-,");
    assert_eq!(ui.read(|c| c.page), Page::Settings);
    ui.click("settings-preferences");
    ui.click("cmd-q-quit");
    assert_eq!(
        ui.reopen().load_settings().unwrap().cmd_q_behavior,
        CmdQBehavior::Quit
    );
    ui.click("cmd-q-hide");
    assert_eq!(
        ui.reopen().load_settings().unwrap().cmd_q_behavior,
        CmdQBehavior::HideToTray
    );

    let convs_before = ui.read(|c| c.conversations.len());
    ui.key("cmd-n");
    assert_eq!(ui.read(|c| c.page), Page::Talk);
    assert_eq!(ui.read(|c| c.conversations.len()), convs_before + 1);
    assert!(ui.read(|c| c.current_conversation).is_some());
    ui.key("cmd-w");
    assert!(ui.read(|c| c.current_conversation).is_none());
    assert_eq!(ui.read(|c| c.conversations.len()), convs_before + 1);

    ui.key("cmd-1");
    assert_eq!(ui.read(|c| c.page), Page::Chat);
    assert!(ui.read(|c| c.current_topic).is_some());
    let topics_count = ui.read(|c| c.topics.len());
    ui.key("cmd-w");
    assert!(ui.read(|c| c.current_topic).is_none());
    assert_eq!(ui.read(|c| c.topics.len()), topics_count);
}

// multimodal-chat-and-image-edit AC-008 / BN-006
#[gpui::test]
fn m5_chat_retry_cancel_and_http_failure_preserve_followup(cx: &mut TestAppContext) {
    let server = MockServer::start(vec![(
        "/responses",
        Reply::json(503, r#"{"error":"库存分析服务维护中"}"#),
    )]);
    let mut ui = Ui::new(cx, |db| {
        let pid = provider(db, &server, ProviderKind::OpenAI, &["text"]);
        let cid = db.create_conversation(1).unwrap().id;
        for (q, a) in [
            ("现有60件，每天发12件，够用几天？", "够用5天。"),
            ("到货要7天，缺多少？", "需84件，缺24件。"),
        ] {
            db.add_chat_user(cid, q, pid, "text", "{}").unwrap();
            let id = db.add_chat_pending(cid).unwrap();
            db.finish_chat(id, Status::Success, a, Some(200), None)
                .unwrap();
        }
    });
    ui.chat();
    let original = ui.reopen().list_chat_messages(1).unwrap();
    ui.click("chat-retry-1");
    ui.click("modal-cancel");
    assert!(server.recorded().is_empty());
    assert_eq!(ui.reopen().list_chat_messages(1).unwrap(), original);
    ui.click("chat-retry-1");
    ui.click("retry-replace");
    ui.wait_for("503 后恢复原记录", |ui| {
        ui.read(|c| !c.is_chatting() && c.banner.as_deref().is_some_and(|s| s.contains("503")))
    });
    assert_eq!(ui.reopen().list_chat_messages(1).unwrap(), original);
    let requests = server.recorded();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].body.contains("到货"));
}

#[gpui::test]
fn m5_image_retry_http_error_preserves_original(cx: &mut TestAppContext) {
    let server = MockServer::start(vec![(
        "/images/generations",
        Reply::json(503, r#"{"error":"Image queue full"}"#),
    )]);
    let mut ui = Ui::new(cx, |db| {
        let pid = provider(db, &server, ProviderKind::OpenAI, &["image-test"]);
        let t = db.create_topic().unwrap();
        let uid = db
            .add_user_message(
                t.id,
                "蓝色物流箱图标",
                &imageclient::db::SentRequest {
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
            &imageclient::db::AssistantResult {
                status: Status::Success,
                http_status: Some(200),
                response_body: None,
                error: None,
                failures: vec![],
                images: vec![],
            },
            Some("蓝色等距物流箱图标，浅色背景。"),
        )
        .unwrap();
    });
    let before = ui.reopen().list_messages(1).unwrap();
    ui.click("retry-prompt");
    ui.wait_for("图片服务返回错误", |ui| {
        !server.recorded().is_empty() && ui.read(|c| !c.is_generating())
    });
    assert_eq!(ui.reopen().list_messages(1).unwrap(), before);
    assert!(ui.read(|c| c.banner.as_deref().is_some_and(|s| s.contains("503"))));
}

#[gpui::test]
fn m5_pair_fork_orphan_never_offers_wrong_request(cx: &mut TestAppContext) {
    let srv = MockServer::start(vec![]);
    let mut ui = Ui::new(cx, |db| {
        let p = provider(db, &srv, ProviderKind::OpenAI, &["inventory"]);
        let cid = db.create_conversation(1).unwrap().id;
        for (q, a) in [
            ("备货七天，每天12件，需要多少？", "需84件。"),
            ("加两天安全库存呢？", "需108件。"),
        ] {
            db.add_chat_user(cid, q, p, "inventory", "{}").unwrap();
            let id = db.add_chat_pending(cid).unwrap();
            db.finish_chat(id, Status::Success, a, Some(200), None)
                .unwrap();
        }
        db.delete_chat_message(2).unwrap();
        db.delete_chat_message(3).unwrap();
    });
    ui.chat();
    assert!(ui.cx.debug_bounds("chat-raw-toggle").is_none());
    ui.click("chat-fork-4");
    assert!(ui.cx.debug_bounds("chat-raw-toggle").is_none());
    assert!(srv.recorded().is_empty());
}

#[gpui::test]
fn m5_topic_state_size_change_preserves_edit_count(cx: &mut TestAppContext) {
    use imageclient::db::ImageMode;
    let srv = MockServer::start(vec![]);
    let mut ui = Ui::new(cx, |db| {
        provider(db, &srv, ProviderKind::OpenAI, &["sign"]);
        db.create_topic().unwrap();
    });
    ui.click("image-mode-edit");
    ui.click("image-count-3");
    ui.click("2048x2048");
    let id = ui.read(|c| c.current_topic.unwrap());
    let topic = ui.reopen().get_topic(id).unwrap().unwrap();
    assert_eq!((topic.last_mode, topic.last_count), (ImageMode::Edit, 3));
    assert_eq!(topic.last_size.as_deref(), Some("2048x2048"));
    ui.view.update(&mut ui.cx, |v, cx| {
        v.core.select_topic(Some(id));
        assert_eq!(
            (v.core.image_mode, v.core.image_count),
            (ImageMode::Edit, 3)
        );
        cx.notify();
    });
    assert!(srv.recorded().is_empty());
}

#[gpui::test]
fn m5_retry_count_uses_original_request_without_changing_toolbar(cx: &mut TestAppContext) {
    use imageclient::db::SentRequest;
    let png = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, tiny_png());
    let body = json!({"data":[{"b64_json":png}]}).to_string();
    let server = MockServer::start(vec![("/images/generations", Reply::json(200, &body))]);
    let mut ui = Ui::new(cx, |db| {
        let pid = provider(db, &server, ProviderKind::OpenAI, &["labels"]);
        let t = db.create_topic().unwrap();
        db.add_user_message(
            t.id,
            "蓝色仓储标志",
            &SentRequest {
                provider_id: pid,
                model_id: "labels".into(),
                size: "1024x1024".into(),
                request_json: json!({"n":1}).to_string(),
            },
        )
        .unwrap();
    });
    ui.click("image-count-3");
    ui.click("retry-prompt");
    ui.wait_sent(ComposerScope::Image, 2);
    assert_eq!(server.recorded().len(), 1);
    let wire: Value = serde_json::from_str(&server.recorded()[0].body).unwrap();
    assert_eq!(wire["n"], 1);
    let db = ui.reopen();
    let saved = db.list_messages(1).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(saved[0].request_json.as_ref().unwrap()).unwrap()["n"],
        1
    );
    assert_eq!(db.get_topic(1).unwrap().unwrap().last_count, 3);
    assert_eq!(ui.read(|c| c.image_count), 3);
}

#[gpui::test]
fn m5_carry_off_blocks_empty_edit_and_sends_no_chat_history(cx: &mut TestAppContext) {
    let png = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, tiny_png());
    let body = json!({"data":[{"b64_json":png}]}).to_string();
    let answer =
        json!({"choices":[{"message":{"content":"建议使用绿色雪花和白色底板。"}}]}).to_string();
    let server = MockServer::start(vec![
        ("/images/generations", Reply::json(200, &body)),
        ("/chat/completions", Reply::json(200, &answer)),
    ]);
    let mut ui = Ui::new(cx, |db| {
        provider(db, &server, ProviderKind::OpenAIChat, &["labels"]);
    });
    ui.paste(ComposerScope::Image, "常温区：蓝色物流箱");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 2);
    ui.bounds("image-auto-prev-hint");
    ui.click("image-carry-context");
    ui.click("image-mode-edit");
    ui.paste(ComposerScope::Image, "冷藏区应该用什么图形和底色？");
    assert!(ui.read(|c| c.send_blocker()).is_some());
    assert!(ui.cx.debug_bounds("image-auto-prev-hint").is_none());
    ui.bounds("image-carry-context");
    ui.click("image-mode-chat");
    ui.bounds("image-carry-context");
    ui.click("image-send");
    ui.wait_sent(ComposerScope::Image, 4);
    assert_eq!(server.recorded().len(), 2);
    let wire: Value = serde_json::from_str(&server.recorded()[1].body).unwrap();
    assert_eq!(wire["messages"].as_array().unwrap().len(), 1);
    assert!(!wire.to_string().contains(&png));
    assert!(!wire.to_string().contains("常温区"));
    let saved = ui.reopen().list_messages(1).unwrap();
    assert!(saved[2].references.is_empty());
    ui.click("image-carry-context");
    ui.bounds("image-auto-prev-hint");
    ui.bounds("image-effective-mode");
}

#[gpui::test]
fn m5_desktop_search_explanation_opens_topic(cx: &mut TestAppContext) {
    use imageclient::db::{AssistantResult, SentRequest};
    let mut ui = Ui::new(cx, |db| {
        let tid = db.create_topic().unwrap().id;
        let pid = db
            .add_provider("仓储设计", "", "", ProviderKind::OpenAI)
            .unwrap();
        let uid = db
            .add_user_message(
                tid,
                "包装箱配色",
                &SentRequest {
                    provider_id: pid,
                    model_id: "img".into(),
                    size: "1024x1024".into(),
                    request_json: "{}".into(),
                },
            )
            .unwrap();
        let reply = db.add_pending_assistant(tid, uid).unwrap();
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
            Some("橙色批次签用来标记待检品"),
        )
        .unwrap();
        db.create_topic().unwrap();
    });
    ui.key("cmd-2");
    ui.key("cmd-k");
    ui.cx.simulate_input("橙色批次签");
    ui.draw();
    ui.click("search-hit-0");
    assert_eq!(ui.read(|c| c.current_topic), Some(1));
    assert_eq!(ui.read(|c| c.page), imageclient::core::Page::Chat);
    assert!(ui.cx.debug_bounds("search-modal").is_none());
}

// multimodal-chat-and-image-edit AC-015 / BN-005
#[gpui::test]
fn m5_desktop_modal_shortcuts_keep_the_top_layer(cx: &mut TestAppContext) {
    use imageclient::core::Page;
    let mut ui = Ui::new(cx, |db| {
        db.create_topic().unwrap();
    });
    ui.key("cmd-k");
    ui.bounds("search-modal");
    for keys in ["cmd-,", "cmd-2", "cmd-n"] {
        ui.key(keys);
        assert_eq!(ui.read(|c| c.page), Page::Chat);
        ui.bounds("search-modal");
    }
    ui.key("cmd-k");
    assert!(ui.cx.debug_bounds("search-modal").is_none());
    ui.click("new-group");
    ui.cx.simulate_input("包装方案");
    ui.key("cmd-k");
    assert!(ui.view.read_with(&ui.cx, |v, _| v.create_group.is_some()));
    assert!(ui.cx.debug_bounds("search-modal").is_none());
    ui.key("cmd-w");
    assert!(!ui.view.read_with(&ui.cx, |v, _| v.has_modal()));
    assert_eq!(ui.read(|c| c.current_topic), Some(1));
    assert_eq!(ui.read(|c| c.topics.len()), 1);

    let path = ui.dir.path().join("包装预览.png");
    std::fs::write(&path, tiny_png()).unwrap();
    ui.view.update(&mut ui.cx, |v, cx| {
        v.open_viewer(path.display().to_string(), cx)
    });
    ui.draw();
    ui.key("cmd-,");
    ui.bounds("viewer-panel");
    ui.key("cmd-w");
    assert!(ui.cx.debug_bounds("viewer-panel").is_none());
    assert_eq!(ui.read(|c| c.current_topic), Some(1));

    ui.key("cmd-,");
    ui.click("add-provider");
    let n = ui.read(|c| c.conversations.len());
    for keys in ["cmd-n", "cmd-k", "cmd-1"] {
        ui.key(keys);
        assert_eq!(ui.read(|c| c.page), Page::Settings);
        assert!(ui.read(|c| c.new_provider.is_some()));
        assert!(ui.cx.debug_bounds("search-modal").is_none());
    }
    ui.key("cmd-w");
    assert!(ui.read(|c| c.new_provider.is_none()));
    assert_eq!(ui.read(|c| c.conversations.len()), n);
}

// multimodal-chat-and-image-edit AC-014 / BN-005
#[gpui::test]
fn m5_desktop_dark_cards_and_raw_request(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, |db| {
        let pid = db
            .add_provider(
                "库存分析",
                "https://example.invalid",
                "",
                ProviderKind::OpenAI,
            )
            .unwrap();
        let c = db.create_conversation(1).unwrap();
        db.add_chat_user(
            c.id,
            "现有 60 件，目标 84 件，需要补多少？",
            pid,
            "chat",
            r#"{"model":"chat"}"#,
        )
        .unwrap();
        let reply = db.add_chat_pending(c.id).unwrap();
        db.finish_chat_ex(
            reply,
            Status::Success,
            "建议补货 **24 件**。",
            Some(200),
            None,
            "目标库存减去现有库存。",
            None,
            None,
            None,
        )
        .unwrap();
    });
    // 有边框的卡片最后一层是透明填充，检查同尺寸的实际底色。
    let assert_card = |ui: &mut Ui, name, expected| {
        let bounds = ui.bounds(name);
        ui.cx.update(|w, _| {
            assert!(
                w.painted_quads()
                    .iter()
                    .any(|q| q.bounds == bounds.scale(w.scale_factor())
                        && q.background.as_solid() == Some(theme::color(expected))),
                "{name}"
            );
        });
    };
    for (name, panel, code) in [
        ("theme-dark", theme::DARK_CHAT_BG, theme::DARK_CODE_BG),
        ("theme-light", theme::CHAT_BG, theme::CODE_BG),
    ] {
        ui.key("cmd-,");
        ui.click("settings-preferences");
        ui.click(name);
        ui.key("cmd-2");
        ui.click("assistants");
        assert_card(&mut ui, "chat-assistant-1", panel);
        ui.click("chat-assistant-1");
        ui.click("select-entry-1");
        if ui.cx.debug_bounds("chat-raw-request").is_none() {
            ui.click("chat-raw-toggle");
        }
        assert_card(&mut ui, "chat-raw-request", code);
    }
}

// multimodal-chat-and-image-edit AC-013 / BN-003, BN-009
#[gpui::test]
fn m5_attachment_edit_isolated_cancel_and_empty_guard(cx: &mut TestAppContext) {
    use imageclient::db::NewAttachment;
    let mut ui = Ui::new(cx, |db| {
        let pid = db
            .add_provider(
                "库存分析",
                "https://example.invalid",
                "",
                ProviderKind::OpenAI,
            )
            .unwrap();
        let cid = db.create_conversation(1).unwrap().id;
        let saved = imageclient::storage::save_attachment_bytes(
            &db.attachments_dir(),
            "inventory.csv",
            b"stock,days\n60,5",
        )
        .unwrap();
        db.add_chat_user_with_attachments(
            cid,
            "",
            pid,
            "chat",
            "{}",
            &[NewAttachment {
                kind: saved.kind,
                filename: saved.filename,
                mime_type: saved.mime_type,
                local_path: saved.local_path.display().to_string(),
                size_bytes: saved.size_bytes,
                width: None,
                height: None,
            }],
        )
        .unwrap();
    });
    ui.chat();
    ui.paste(ComposerScope::Chat, "下周到货时间有变化吗？");
    ui.view.update(&mut ui.cx, |v, cx| {
        assert!(
            v.core
                .add_chat_attachment_bytes("next.txt", "下周三到货".as_bytes())
        );
        cx.notify();
    });
    ui.draw();
    let original = ui.reopen().list_chat_messages(1).unwrap();
    ui.click("chat-edit-1");
    ui.bounds("chat-edit-add");
    ui.click("chat-edit-remove-0");
    ui.click("chat-edit-save");
    ui.bounds("chat-edit-cancel");
    ui.bounds("banner-message");
    ui.click("chat-edit-cancel");
    assert_eq!(ui.reopen().list_chat_messages(1).unwrap(), original);
    assert!(Path::new(&original[0].attachments[0].local_path).exists());
    ui.click("chat-edit-1");
    ui.bounds("chat-edit-remove-0");
    ui.bounds("chat-remove-attachment-0");
    assert_eq!(ui.draft(ComposerScope::Chat), "下周到货时间有变化吗？");
    assert_eq!(
        ui.read(|c| c.chat_attachments_draft.get(Some(1))[0].filename.clone()),
        "next.txt"
    );
}

// multimodal-chat-and-image-edit §8.3 / AC-013：真实磁盘缓存，无需访问网络。
#[gpui::test]
fn m5_inline_disk_hit_preview_and_conversation_isolation(cx: &mut TestAppContext) {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let url = "https://course.invalid/stock.png";
    let mut ui = Ui::new(cx, |db| {
        let mut hash = DefaultHasher::new();
        url.hash(&mut hash);
        let dir = db.attachments_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("md_inline_{:016x}.png", hash.finish())),
            tiny_png(),
        )
        .unwrap();
        for text in [
            format!("![库存清单]({url})"),
            "![不可访问](http://127.0.0.1:1/stock.png)".to_owned(),
        ] {
            let cid = db.create_conversation(1).unwrap().id;
            let mid = db.add_chat_pending(cid).unwrap();
            db.finish_chat(mid, Status::Success, &text, None, None)
                .unwrap();
        }
    });
    ui.chat();
    ui.click("select-entry-1");
    ui.wait_for("缓存图应离线可见", |u| {
        u.cx.debug_bounds("md-image").is_some()
    });
    ui.click("md-image");
    ui.bounds("viewer-panel");
    ui.key("escape");
    ui.click("select-entry-2");
    ui.wait_for("失败时可打开原链接", |u| {
        u.cx.debug_bounds("md-image-link").is_some()
    });
    assert!(ui.cx.debug_bounds("md-image").is_none());
    ui.click("md-image-link");
    assert_eq!(
        ui.cx.opened_url().as_deref(),
        Some("http://127.0.0.1:1/stock.png")
    );
    ui.click("select-entry-1");
    ui.wait_for("重进会话应复用缓存", |u| {
        u.cx.debug_bounds("md-image").is_some()
    });
    assert!(ui.cx.debug_bounds("md-image-link").is_none());
    assert_eq!(ui.reopen().attachments_dir().read_dir().unwrap().count(), 1);
}
