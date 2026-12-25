//! macOS 菜单栏图标：关闭窗口时隐藏到菜单栏并隐藏 Dock 图标，单击图标重新显示窗口与 Dock 图标；菜单提供“显示 Imager”“退出”。

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

static QUIT: AtomicBool = AtomicBool::new(false);

/// 持有菜单栏图标；丢弃即移除图标。
pub struct Tray {
    _icon: TrayIcon,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Show,
    Quit,
}

/// GUI 无关回调；接收方将事件转发到自己的 UI 线程。
pub fn install_with_handler(
    handler: impl Fn(TrayEvent) + Send + Sync + 'static,
) -> Result<Tray, String> {
    QUIT.store(false, Ordering::SeqCst);
    let handler = Arc::new(handler);
    let png = image::load_from_memory(include_bytes!("../assets/tray.png"))
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let (w, h) = png.dimensions();
    let icon = tray_icon::Icon::from_rgba(png.into_raw(), w, h).map_err(|e| e.to_string())?;

    let show = MenuItem::new("显示 Imager", true, None);
    let quit = MenuItem::new("退出", true, None);
    let menu = Menu::new();
    menu.append(&show).map_err(|e| e.to_string())?;
    menu.append(&quit).map_err(|e| e.to_string())?;

    let tray = TrayIconBuilder::new()
        // Menu-bar extras must be template images: AppKit then applies the correct
        // light/dark menu-bar tint instead of drawing a black bitmap into the bar.
        .with_icon_templated(icon)
        .with_tooltip("Imager")
        .with_menu(Box::new(menu))
        .with_autosave_name("com.liuliu.imager.status-item")
        // 左键单击显示窗口，右键弹出菜单
        .with_menu_on_left_click(false)
        .with_menu_on_right_click(true)
        .build()
        .map_err(|e| e.to_string())?;

    let click_handler = handler.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            click_handler(TrayEvent::Show);
        }
    }));
    let (show_id, quit_id) = (show.id().clone(), quit.id().clone());
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if event.id == quit_id {
            QUIT.store(true, Ordering::SeqCst);
            handler(TrayEvent::Quit);
        } else if event.id == show_id {
            handler(TrayEvent::Show);
        }
    }));
    Ok(Tray { _icon: tray })
}

/// 来自菜单“退出”的真正退出请求。
pub fn quit_requested() -> bool {
    QUIT.load(Ordering::SeqCst)
}

/// 切换 Dock 图标：隐藏窗口时设为 `Accessory`（只留菜单栏图标），显示窗口时恢复 `Regular`。
pub fn set_dock_visible(visible: bool) {
    use objc2_app_kit::NSApplicationActivationPolicy as Policy;
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(if visible {
            Policy::Regular
        } else {
            Policy::Accessory
        });
    }
}

/// 后台点击关闭按钮时应用可能没有 key/main window，只隐藏回调指向的窗口。
pub fn hide_window(target: &impl HasWindowHandle) -> bool {
    let Ok(handle) = target.window_handle() else {
        return false;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return false;
    };
    let Some(_mtm) = objc2::MainThreadMarker::new() else {
        return false;
    };
    // SAFETY: AppKit 句柄在借用期内提供有效的 NSView，且此处已确认在主线程。
    let view = unsafe { appkit.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    let Some(window) = view.window() else {
        return false;
    };
    window.orderOut(None);
    !window.isVisible()
}
