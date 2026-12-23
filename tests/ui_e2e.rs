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
