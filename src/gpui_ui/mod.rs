//! GPUI application shell. Page modules own controls; AppCore owns business state.
pub mod chat_page;
pub mod composer;
pub mod image_page;
pub mod markdown;
pub mod modals;
pub mod settings_page;
pub mod sidebar_groups;
#[cfg(test)]
mod tests;
pub mod theme;
pub mod viewer;

use crate::core::{AppCore, Page};
pub use crate::core::{Confirm, RenameTarget, TitleFor};
use crate::db::{CmdQBehavior, Db, ThemePreference};
use async_channel::{Receiver, Sender};
use composer::{Composer, ComposerScope};
use gpui::{
    App, Bounds, ClipboardItem, Entity, FocusHandle, KeyDownEvent, Window, WindowAppearance,
    WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use gpui_component::{ActiveTheme, Icon, IconName};
pub use modals::{CreateGroupModal, MoveGroupModal, RenameModal, SearchModal, ToastState};
pub use sidebar_groups::{GroupScope, MoveTarget};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use theme::*;

/// Capacity one coalesces notifications; the Core queue retains every result.
#[derive(Clone)]
pub struct GpuiNotifier {
    sender: Sender<()>,
}
impl GpuiNotifier {
    pub fn channel() -> (Self, Receiver<()>) {
        let (sender, receiver) = async_channel::bounded(1);
        (Self { sender }, receiver)
    }
}
impl crate::core::Notifier for GpuiNotifier {
    fn notify(&self) {
        let _ = self.sender.try_send(());
    }
}

pub struct ImagerView {
    pub core: AppCore,
    pub image_composer: Entity<Composer>,
    pub chat_composer: Entity<Composer>,
    pub create_group: Option<CreateGroupModal>,
    pub move_group: Option<MoveGroupModal>,
    pub rename_input: Option<RenameModal>,
    pub search_modal: Option<SearchModal>,
    pub viewer: Option<viewer::ViewerState>,
    pub image_state: image_page::ImagePageState,
    pub chat_state: chat_page::ChatPageState,
    pub settings_state: settings_page::SettingsPageState,
    pub toast: Option<ToastState>,
    pub(super) root_focus: FocusHandle,
    pub(super) modal_focus: FocusHandle,
    pub(super) previous_focus: Option<FocusHandle>,
    launch_path: fn(&Path) -> std::io::Result<()>,
    toast_generation: u64,
    applied_theme: (Option<String>, u8, ThemePreference, WindowAppearance),
    #[cfg(target_os = "macos")]
    tray: Option<crate::tray::Tray>,
}

impl ImagerView {
    /// Construct with an already opened database; test windows do not install native tray handlers.
    pub fn new(
        db: Db,
        backup: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (notifier, receiver) = GpuiNotifier::channel();
        let mut core = AppCore::new(db, backup, Arc::new(notifier));
        let resolved = Self::resolve_ui_font(core.settings.ui_font.as_deref(), cx);
        if core.settings.ui_font.is_some() && resolved.is_none() {
            core.report("已保存的界面字体不可用，已使用系统默认字体");
        }
        let mode = theme::resolve_theme_mode(core.settings.ui_theme, window.appearance());
        theme::apply_theme_with_mode(cx, resolved.as_deref(), core.settings.ui_font_size, mode);
        let image_composer = Composer::create(ComposerScope::Image, &core, window, cx);
        let chat_composer = Composer::create(ComposerScope::Chat, &core, window, cx);
        let applied_theme = (
            core.settings.ui_font.clone(),
            core.settings.ui_font_size,
            core.settings.ui_theme,
            window.appearance(),
        );
        cx.spawn_in(window, async move |view, cx| {
            while receiver.recv().await.is_ok() {
                let result = cx.update(|window, cx| {
                    view.update(cx, |view, cx| {
                        view.core.poll_jobs();
                        view.sync_composers(window, cx);
                        cx.notify();
                    })
                });
                if !matches!(result, Ok(Ok(()))) {
                    break;
                }
            }
        })
        .detach();
        Self {
            core,
            image_composer,
            chat_composer,
            create_group: None,
            move_group: None,
            rename_input: None,
            search_modal: None,
            viewer: None,
            image_state: Default::default(),
            chat_state: Default::default(),
            settings_state: Default::default(),
            toast: None,
            launch_path: launch_directory,
            toast_generation: 0,
            root_focus: cx.focus_handle(),
            modal_focus: cx.focus_handle(),
            previous_focus: None,
            applied_theme,
            #[cfg(target_os = "macos")]
            tray: None,
        }
    }

    pub fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        self.core.page = page;
        cx.notify();
    }

    fn resolve_ui_font(saved: Option<&str>, cx: &App) -> Option<String> {
        crate::fonts::installed_family(saved?, &cx.text_system().all_font_names())
    }

    pub fn sync_theme(&self, cx: &mut App) {
        let font = Self::resolve_ui_font(self.core.settings.ui_font.as_deref(), cx);
        let mode = theme::resolve_theme_mode(self.core.settings.ui_theme, self.applied_theme.3);
        theme::apply_theme_with_mode(cx, font.as_deref(), self.core.settings.ui_font_size, mode);
    }

    pub fn sync_theme_with_window(&self, window: &Window, cx: &mut App) {
        let font = Self::resolve_ui_font(self.core.settings.ui_font.as_deref(), cx);
        let mode = theme::resolve_theme_mode(self.core.settings.ui_theme, window.appearance());
        theme::apply_theme_with_mode(cx, font.as_deref(), self.core.settings.ui_font_size, mode);
    }

    pub fn show_toast(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.toast_generation = self.toast_generation.wrapping_add(1);
        let generation = self.toast_generation;
        self.toast = Some(ToastState { text: text.into() });
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = view.update(cx, |view, cx| {
                if view.toast_generation == generation {
                    view.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn copy_text(&mut self, text: String, toast: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast(toast, cx);
    }

    pub fn copy_image_file(&mut self, path: String, cx: &mut Context<Self>) {
        let load = cx
            .background_executor()
            .spawn(async move { clipboard_image(Path::new(&path)) });
        cx.spawn(async move |view, cx| {
            let image = load.await;
            let _ = view.update(cx, |view, cx| match image {
                Ok(image) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&image));
                    view.show_toast("图片已复制", cx);
                }
                Err(err) => {
                    view.core.report(err);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_path(&mut self, path: &Path) {
        if let Err(error) = (self.launch_path)(path) {
            self.core
                .report(format!("无法打开 {}：{error}", path.display()));
        }
    }

    pub fn open_viewer(&mut self, path: String, cx: &mut Context<Self>) {
        self.set_viewer(Some(path), None, cx);
    }

    pub fn close_viewer(&mut self, cx: &mut Context<Self>) {
        self.set_viewer(None, None, cx);
    }

    fn set_viewer(
        &mut self,
        path: Option<String>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if let Some(image) = self.viewer.take().and_then(|viewer| viewer.image)
            && !self.image_state.contains_image(&image)
            && !self.chat_state.contains_image(&image)
        {
            cx.drop_image(image, window);
        }
        self.viewer = path.map(viewer::ViewerState::new);
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    fn install_tray(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::unbounded();
        match crate::tray::install_with_handler(move |event| {
            let _ = tx.try_send(event);
        }) {
            Ok(tray) => self.tray = Some(tray),
            Err(err) => self.core.report(format!("菜单栏图标不可用：{err}")),
        }
        cx.spawn_in(window, async move |_, cx| {
            while let Ok(event) = rx.recv().await {
                if cx
                    .update(|window, cx| match event {
                        crate::tray::TrayEvent::Show => {
                            restore_main_window(window, cx);
                        }
                        crate::tray::TrayEvent::Quit => cx.quit(),
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            view.update(cx, |view, cx| {
                if view.tray.is_some()
                    && !crate::tray::quit_requested()
                    && try_hide_to_tray(window, || crate::tray::set_dock_visible(false))
                {
                    false
                } else {
                    cx.quit();
                    true
                }
            })
            .unwrap_or(true)
        });
    }
}

#[cfg(target_os = "macos")]
fn restore_main_window(window: &mut Window, cx: &mut App) {
    crate::tray::set_dock_visible(true);
    cx.activate(true);
    window.activate_window();
}

#[cfg(target_os = "macos")]
fn try_hide_to_tray(window: &Window, hide_dock: impl FnOnce()) -> bool {
    if !crate::tray::hide_window(window) {
        return false;
    }
    hide_dock();
    true
}

impl Render for ImagerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current_theme = (
            self.core.settings.ui_font.clone(),
            self.core.settings.ui_font_size,
            self.core.settings.ui_theme,
            window.appearance(),
        );
        if self.applied_theme != current_theme {
            self.applied_theme = current_theme;
            self.sync_theme_with_window(window, cx);
        }
        self.sync_composers(window, cx);
        let nav = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(64.))
            .h_full()
            .p(px(6.))
            .gap(px(6.))
            .bg(surface(PANEL_BG, cx))
            .border_r_1()
            .border_color(surface(BORDER, cx))
            .children(
                [
                    (Page::Chat, IconName::Palette, "生图", "nav-image"),
                    (Page::Talk, IconName::Bot, "聊天", "nav-chat"),
                    (Page::Settings, IconName::Settings, "设置", "nav-settings"),
                ]
                .into_iter()
                .map(|(page, icon, label, id)| {
                    let active = self.core.page == page;
                    div()
                        .id(id)
                        .debug_selector(|| id.into())
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .h(px(62.))
                        .w_full()
                        .rounded(px(10.))
                        .gap(px(4.))
                        .cursor_pointer()
                        .role(gpui::Role::Button)
                        .aria_label(label)
                        .tab_stop(true)
                        .focusable()
                        .text_color(if active {
                            color(ACCENT)
                        } else {
                            surface(MUTED, cx)
                        })
                        .text_size(px(12.))
                        .when(active, |d| d.bg(surface(ACCENT_BG, cx)))
                        .hover(|d| d.bg(surface(ACCENT_BG, cx)))
                        .on_click(cx.listener(move |view, _, _, cx| view.navigate(page, cx)))
                        .on_key_down(cx.listener(move |view, e: &gpui::KeyDownEvent, _, cx| {
                            if e.keystroke.key == "enter" || e.keystroke.key == "space" {
                                view.navigate(page, cx);
                            }
                        }))
                        .child(Icon::new(icon).size(px(22.)))
                        .child(label)
                }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("nav-search")
                    .debug_selector(|| "nav-search".into())
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .h(px(52.))
                    .w_full()
                    .rounded(px(10.))
                    .gap(px(2.))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label("全局搜索")
                    .text_color(surface(MUTED, cx))
                    .text_size(px(11.))
                    .hover(|d| d.bg(surface(ACCENT_BG, cx)))
                    .on_click(cx.listener(|view, _, window, cx| view.open_search(window, cx)))
                    .child(Icon::new(IconName::Search).size(px(18.)))
                    .child("搜索"),
            );
        let banner = self.core.banner.clone().map(|text| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(16.))
                .py(px(10.))
                .bg(surface(WARN_BG, cx))
                .text_color(color(WARN))
                .child(
                    div()
                        .id("banner-message")
                        .debug_selector(|| "banner-message".into())
                        .flex_1()
                        .min_w_0()
                        .max_h(px(80.))
                        .overflow_y_scroll()
                        .child(text),
                )
                .child(
                    icon_button("dismiss-banner", IconName::Close, "关闭提示", cx).on_click(
                        cx.listener(|view, _, _, cx| {
                            view.core.banner = None;
                            cx.notify();
                        }),
                    ),
                )
        });
        let page = match self.core.page {
            Page::Chat => image_page::render(self, window, cx),
            Page::Talk => chat_page::render(self, window, cx),
            Page::Settings => settings_page::render(self, window, cx),
        };
        let modals = modals::render(self, window, cx);
        let settings_modals = settings_page::render_modals(self, window, cx);
        let viewer = viewer::render(self, window, cx);
        let toast = modals::render_toast(self);
        if window.focused(cx).is_none() && !self.has_modal() && self.viewer.is_none() {
            self.root_focus.focus(window, cx);
        }
        div()
            .id("imager")
            .track_focus(&self.root_focus)
            .relative()
            .size_full()
            .flex()
            .overflow_hidden()
            .bg(surface(CHAT_BG, cx))
            .font_family(cx.theme().font_family.clone())
            .text_size(cx.theme().font_size)
            .text_color(surface(TEXT, cx))
            .capture_key_down(cx.listener(|view, e: &KeyDownEvent, window, cx| {
                let cmd = e.keystroke.modifiers.platform || e.keystroke.modifiers.control;
                if cmd && e.keystroke.key == "q" {
                    match view.core.settings.cmd_q_behavior {
                        CmdQBehavior::Quit => cx.quit(),
                        CmdQBehavior::HideToTray => {
                            #[cfg(target_os = "macos")]
                            {
                                if view.tray.is_some()
                                    && try_hide_to_tray(window, || {
                                        crate::tray::set_dock_visible(false)
                                    })
                                {
                                    // 已隐藏至菜单栏
                                } else if view.tray.is_none() {
                                    cx.quit();
                                }
                            }
                            #[cfg(not(target_os = "macos"))]
                            {
                                cx.quit();
                            }
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                let key = e.keystroke.key.as_str();
                let settings_dialog =
                    view.core.new_provider.is_some() || view.core.models_dialog.is_some();
                // 与浮层绘制顺序一致：只关闭最上层，输入框仍可接收编辑快捷键。
                if view.viewer.is_some() || settings_dialog || view.has_modal() {
                    if key == "escape" || (cmd && key == "w") {
                        if view.viewer.is_some() {
                            viewer::close(view, window, cx);
                        } else if settings_dialog {
                            settings_page::close_dialog(view, window, cx);
                        } else {
                            view.cancel_modal(window, cx);
                        }
                        cx.stop_propagation();
                    } else if cmd && matches!(key, "1" | "2" | "3" | "n" | "k" | ",") {
                        if key == "k"
                            && view.search_modal.is_some()
                            && !settings_dialog
                            && view.viewer.is_none()
                        {
                            view.cancel_modal(window, cx);
                        }
                        cx.stop_propagation();
                    }
                    return;
                }
                if !cmd {
                    return;
                }
                match key {
                    "w" => {
                        match view.core.page {
                            Page::Chat if view.core.current_topic.is_some() => {
                                view.core.select_topic(None);
                                view.sync_composers(window, cx);
                                cx.notify();
                            }
                            Page::Talk if view.core.current_conversation.is_some() => {
                                view.core.select_conversation(None);
                                view.sync_composers(window, cx);
                                cx.notify();
                            }
                            _ => {}
                        }
                        cx.stop_propagation();
                    }
                    "," => {
                        view.navigate(Page::Settings, cx);
                        cx.stop_propagation();
                    }
                    "k" => {
                        view.open_search(window, cx);
                        cx.stop_propagation();
                    }
                    "1" => {
                        view.navigate(Page::Chat, cx);
                        cx.stop_propagation();
                    }
                    "2" => {
                        view.navigate(Page::Talk, cx);
                        cx.stop_propagation();
                    }
                    "3" => {
                        view.navigate(Page::Settings, cx);
                        cx.stop_propagation();
                    }
                    "n" => {
                        match view.core.page {
                            Page::Chat => {
                                view.core.new_topic();
                                view.sync_composers(window, cx);
                                cx.notify();
                            }
                            Page::Talk => {
                                if view.core.talk_assistant.is_none()
                                    && let Some(first) = view.core.assistants.first().map(|a| a.id)
                                {
                                    view.core.select_assistant(Some(first));
                                }
                                if view.core.talk_assistant.is_some() {
                                    view.core.talk_tab = crate::core::TalkTab::Conversations;
                                    view.core.new_conversation();
                                }
                                view.sync_composers(window, cx);
                                cx.notify();
                            }
                            Page::Settings => {
                                view.core.page = Page::Talk;
                                if view.core.talk_assistant.is_none()
                                    && let Some(first) = view.core.assistants.first().map(|a| a.id)
                                {
                                    view.core.select_assistant(Some(first));
                                }
                                if view.core.talk_assistant.is_some() {
                                    view.core.talk_tab = crate::core::TalkTab::Conversations;
                                    view.core.new_conversation();
                                }
                                view.sync_composers(window, cx);
                                cx.notify();
                            }
                        }
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .child(nav)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .children(banner)
                    .child(page),
            )
            .children(modals)
            .children(settings_modals)
            .children(viewer)
            .children(toast)
    }
}

fn launch_directory(path: &Path) -> std::io::Result<()> {
    let command = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(command)
        .arg(path)
        .spawn()
        .map(|_| ())
}

// Only embed the few Lucide symbols missing from the component's default set.
gpui_kit_assets::icon_assets!(
    ExtraIcons,
    [Code, FolderPlus, SquarePen, RotateCcw, GitFork]
);
struct ImagerAssets;
impl gpui::AssetSource for ImagerAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => gpui_kit_assets::Assets.load(path),
        }
    }
    fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        let mut paths = gpui_kit_assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        Ok(paths)
    }
}

fn clipboard_image(path: &Path) -> Result<gpui::Image, String> {
    // Decode RGBA and encode PNG off the UI thread; clipboard bytes are always a supported format.
    let decoded = image::open(path)
        .map_err(|e| format!("无法读取图片：{e}"))?
        .to_rgba8();
    let mut png = Cursor::new(Vec::new());
    decoded
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| format!("无法复制图片：{e}"))?;
    Ok(gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        png.into_inner(),
    ))
}

/// Open storage before starting the native event loop so a startup error cannot leave a hidden app.
pub fn run_app(db_path: PathBuf) -> Result<(), String> {
    let (db, backup) =
        Db::open(&db_path).map_err(|err| format!("无法打开数据库 {}：{err}", db_path.display()))?;
    let application = gpui_platform::application().with_assets(ImagerAssets);
    #[cfg(target_os = "macos")]
    application.on_reopen(|cx| {
        if let Some(handle) = cx.windows().into_iter().next() {
            let _ = handle.update(cx, |_, window, cx| restore_main_window(window, cx));
        } else {
            cx.activate(true);
        }
    });
    application.run(move |cx| {
        gpui_component::init(cx);
        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(900.), px(600.))),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("Imager".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            window.set_window_title("Imager");
            let view = cx.new(|cx| ImagerView::new(db, backup, window, cx));
            #[cfg(target_os = "macos")]
            view.update(cx, |view, cx| view.install_tray(window, cx));
            cx.new(|cx| gpui_component::Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}
