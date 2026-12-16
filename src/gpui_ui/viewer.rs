//! 内置预览。scale 相对于等比适配后的尺寸，offset 使用窗口逻辑像素。
use super::{ImagerView, image_page, theme::*};
use gpui::{
    AnyElement, CursorStyle, FocusHandle, MouseButton, Pixels, Point, RenderImage, Size, Task,
    Window, div, img, prelude::*, px, size,
};
use gpui_component::{Disableable, FocusTrapElement, IconName};
use std::path::Path;
use std::sync::Arc;

const MAX_FRACTION: f32 = 0.8;

pub struct ViewerState {
    pub path: String,
    pub image: Option<Arc<RenderImage>>,
    pub error: Option<String>,
    pub loading: bool,
    pub scale: f32,
    pub offset: Point<Pixels>,
    pub drag_origin: Option<Point<Pixels>>,
    pub drag_offset: Point<Pixels>,
    focus: Option<FocusHandle>,
    previous_focus: Option<FocusHandle>,
    load_task: Option<Task<()>>,
}

impl ViewerState {
    pub fn new(path: String) -> Self {
        Self {
            path,
            image: None,
            error: None,
            loading: false,
            scale: 1.,
            offset: Point::default(),
            drag_origin: None,
            drag_offset: Point::default(),
            focus: None,
            previous_focus: None,
            load_task: None,
        }
    }

    fn load(&mut self, cache: &image_page::ImagePageState, cx: &mut Context<ImagerView>) {
        if self.image.is_some() || self.error.is_some() || self.loading {
            return;
        }
        if let Some(original) = cache.original(&self.path) {
            self.image = Some(original);
            return;
        }
        self.loading = true;
        let path = self.path.clone();
        let decode = cx
            .background_executor()
            .spawn(async move { image_page::decode_image(&path, false) });
        // 任务随浮层一起销毁，关闭后晚到的解码不能写入下一张预览。
        self.load_task = Some(cx.spawn(async move |view, cx| {
            let result = decode.await;
            let _ = view.update(cx, |v, cx| {
                let Some(state) = &mut v.viewer else { return };
                state.loading = false;
                match result {
                    Ok((image, _)) => state.image = Some(image),
                    Err(error) => state.error = Some(error),
                }
                cx.notify();
            });
        }));
    }

    fn reset(&mut self) {
        self.scale = 1.;
        self.offset = Point::default();
        self.drag_offset = Point::default();
        self.drag_origin = None;
    }

    fn zoom(&mut self, delta: f32) {
        // 限制单帧触控板惯性；相反方向的等幅滚动可还原比例。
        let steps = delta.clamp(-200., 200.) / 200.;
        self.scale = (self.scale * 1.2_f32.powf(steps)).clamp(0.1, 16.);
    }
}

fn close(view: &mut ImagerView, window: &mut Window, cx: &mut Context<ImagerView>) {
    let Some(state) = view.viewer.as_mut() else {
        return;
    };
    if let Some(focus) = state.previous_focus.take() {
        focus.focus(window, cx);
    } else {
        window.blur(cx);
    }
    view.set_viewer(None, Some(window), cx);
}

fn toolbar(state: &ViewerState, cx: &mut Context<ImagerView>) -> impl IntoElement {
    let path = state.path.clone();
    let name = Path::new(&path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    div()
        .flex_none()
        .h(px(TOOLBAR_HEIGHT))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            icon_button("close-viewer", IconName::Close, "关闭", cx)
                .debug_selector(|| "close-viewer".into())
                .on_click(cx.listener(|v, _, window, cx| close(v, window, cx))),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(name),
        )
        .when_some(state.image.as_ref(), |d, original| {
            let dims = original.size(0);
            d.child(
                div()
                    .flex_none()
                    .text_color(color(MUTED))
                    .text_size(px(12.))
                    .child(format!("{}×{}", dims.width.0, dims.height.0)),
            )
        })
        .child(div().flex_1().min_w_0())
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(color(MUTED))
                .child("滚轮缩放 · 拖动平移 · 双击复原"),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .w(px(46.))
                .text_right()
                .child(format!("{:.0}%", state.scale * 100.)),
        )
        .child(
            icon_button(
                "viewer-reset",
                gpui_kit_assets::IconName::RotateCcw,
                "复原",
                cx,
            )
            .debug_selector(|| "viewer-reset".into())
            .disabled(state.image.is_none())
            .on_click(cx.listener(|v, _, _, cx| {
                if let Some(state) = &mut v.viewer {
                    state.reset();
                    cx.notify();
                }
            })),
        )
        .child(
            icon_button("viewer-copy", IconName::Copy, "复制图片", cx)
                .debug_selector(|| "viewer-copy".into())
                .disabled(state.image.is_none())
                .on_click(cx.listener(move |v, _, _, cx| v.copy_image_file(path.clone(), cx))),
        )
}

fn frame(
    state: &ViewerState,
    bounds: Size<Pixels>,
    cx: &mut Context<ImagerView>,
) -> impl IntoElement {
    let frame = div()
        .id("viewer-frame")
        .debug_selector(|| "viewer-frame".into())
        .relative()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(color(PANEL_BG))
        .overflow_hidden();
    let Some(image) = &state.image else {
        return if let Some(error) = &state.error {
            frame.child(
                div()
                    .p(px(16.))
                    .text_color(color(ERROR))
                    .child(error.clone()),
            )
        } else {
            frame.child(image_page::loading("正在加载原图…"))
        };
    };
    let source = image.size(0).to_pixels(1.);
    let fit = (bounds.width / source.width)
        .min(bounds.height / source.height)
        .min(1.);
    let shown = source.map(|side| side * fit * state.scale);
    let origin = bounds.center() - shown.center() + state.offset;
    frame
        .cursor(if state.drag_origin.is_some() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        })
        .on_scroll(cx.listener(|v, e: &gpui::ScrollEvent, _, cx| {
            if let Some(state) = &mut v.viewer {
                let delta = e.delta.pixel_delta(px(48.));
                state.zoom(f32::from(delta.y + delta.x));
                cx.notify();
            }
            cx.stop_propagation();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v, e: &gpui::MouseDownEvent, _, cx| {
                if let Some(state) = &mut v.viewer {
                    if e.click_count == 2 {
                        state.reset();
                    } else {
                        state.drag_origin = Some(e.position);
                        state.drag_offset = state.offset;
                    }
                    cx.notify();
                }
                cx.stop_propagation();
            }),
        )
        .child(
            img(image.clone())
                .debug_selector(|| "viewer-image".into())
                .absolute()
                .left(origin.x)
                .top(origin.y)
                .w(shown.width)
                .h(shown.height),
        )
}

pub fn render(
    view: &mut ImagerView,
    window: &mut Window,
    cx: &mut Context<ImagerView>,
) -> Option<AnyElement> {
    let state = view.viewer.as_mut()?;
    state.load(&view.image_state, cx);
    if state.focus.is_none() {
        state.previous_focus = window.focused(cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        state.focus = Some(focus);
    }
    let panel = window.viewport_size().map(|side| side * MAX_FRACTION);
    let area = size(panel.width, (panel.height - px(TOOLBAR_HEIGHT)).max(px(0.)));
    let dialog = div()
        .id("viewer-panel")
        .debug_selector(|| "viewer-panel".into())
        .role(gpui::Role::Dialog)
        .aria_label("图片预览")
        .flex()
        .flex_col()
        .w(panel.width)
        .h(panel.height)
        .rounded(px(CARD_RADIUS))
        .shadow_lg()
        .bg(color(CHAT_BG))
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, window, cx| {
            if e.keystroke.key == "escape" {
                close(v, window, cx);
                cx.stop_propagation();
            }
        }))
        .child(toolbar(state, cx))
        .child(frame(state, area, cx))
        .focus_trap("viewer-panel", state.focus.as_ref()?);
    Some(
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0f172a80))
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, window, cx| {
                    close(v, window, cx);
                    cx.stop_propagation();
                }),
            )
            // 在整个遮罩上跟踪已开始的拖动，越过图片边缘后松手也能结束。
            .on_mouse_move(cx.listener(|v, e: &gpui::MouseMoveEvent, _, cx| {
                if let Some(state) = &mut v.viewer
                    && let Some(origin) = state.drag_origin
                {
                    if e.pressed_button == Some(MouseButton::Left) {
                        state.offset = state.drag_offset + (e.position - origin);
                    } else {
                        state.drag_origin = None;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    if let Some(state) = &mut v.viewer
                        && state.drag_origin.take().is_some()
                    {
                        cx.notify();
                    }
                }),
            )
            .child(dialog)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpui_ui::image_page::test_ui::*;
    use gpui::{
        Focusable, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollDelta,
        ScrollEvent, TestAppContext, point, size,
    };

    #[test]
    fn viewer_starts_at_rest() {
        let state = ViewerState::new("local.png".into());
        assert_eq!(state.scale, 1.);
        assert_eq!(state.offset, Point::default());
        assert!(state.drag_origin.is_none());
        assert!(state.image.is_none() && state.error.is_none());
    }

    #[gpui::test]
    fn viewer_loads_fits_zooms_pans_resets_and_restores_focus(cx: &mut TestAppContext) {
        let (dir, view, mut cx) = fixture(cx);
        let path = dir.path().join("wide.png");
        image::RgbaImage::from_pixel(1500, 500, image::Rgba([25, 88, 190, 255]))
            .save(&path)
            .unwrap();
        let input = view.read_with(&cx, |v, cx| v.image_composer.read(cx).input.clone());
        cx.update(|window, cx| {
            input.focus_handle(cx).focus(window, cx);
            view.update(cx, |v, cx| v.open_viewer(path.display().to_string(), cx));
        });
        settle(&mut cx);
        let panel = cx.debug_bounds("viewer-panel").unwrap();
        assert!(panel.size.width <= px(720.) && panel.size.height <= px(480.));
        assert_eq!(panel.center(), point(px(450.), px(300.)));
        let frame = cx.debug_bounds("viewer-frame").unwrap();
        let image = cx.debug_bounds("viewer-image").unwrap();
        assert!(frame.contains(&image.center()));
        assert!((image.size.width - image.size.height * 3.).abs() <= px(2.));
        assert!(image.size.width <= frame.size.width && image.size.height <= frame.size.height);
        assert!(!cx.update(|w, cx| input.focus_handle(cx).is_focused(w)));
        let start = frame.center();
        for (delta, expected) in [(1000., 16.), (-1000., 0.1)] {
            for _ in 0..32 {
                cx.simulate_event(ScrollEvent {
                    position: start,
                    delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
                    ..Default::default()
                });
            }
            settle(&mut cx);
            assert_eq!(
                view.read_with(&cx, |v, _| v.viewer.as_ref().unwrap().scale),
                expected
            );
        }
        let end = start + point(px(45.), px(-18.));
        let down = |click_count| MouseDownEvent {
            position: start,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        };
        cx.simulate_event(down(1));
        cx.simulate_event(MouseMoveEvent {
            position: end,
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        });
        cx.simulate_event(MouseUpEvent {
            position: end,
            button: MouseButton::Left,
            ..Default::default()
        });
        settle(&mut cx);
        view.read_with(&cx, |v, _| {
            let s = v.viewer.as_ref().unwrap();
            assert_eq!(s.offset, end - start);
            assert!(s.drag_origin.is_none());
        });
        cx.simulate_event(down(2));
        cx.simulate_event(MouseUpEvent {
            position: start,
            button: MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        settle(&mut cx);
        view.read_with(&cx, |v, _| {
            let s = v.viewer.as_ref().unwrap();
            assert_eq!(s.scale, 1.);
            assert_eq!(s.offset, Point::default());
        });
        click(&mut cx, "viewer-copy");
        let clip = cx.read_from_clipboard().unwrap();
        let gpui::ClipboardEntry::Image(original) = &clip.entries[0] else {
            panic!("expected image")
        };
        assert_eq!(
            image::load_from_memory(&original.bytes).unwrap().width(),
            1500
        );
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert!(view.read_with(&cx, |v, _| v.viewer.is_none()));
        assert!(cx.update(|w, cx| input.focus_handle(cx).is_focused(w)));
    }

    #[gpui::test]
    fn independent_original_leaves_the_atlas_on_replace_and_close(cx: &mut TestAppContext) {
        let (dir, view, mut cx) = fixture(cx);
        let path = dir.path().join("original.png");
        image::RgbaImage::new(1100, 16).save(&path).unwrap();
        let open = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, cx| v.open_viewer(path.display().to_string(), cx));
            settle(cx);
            let image =
                view.read_with(cx, |v, _| v.viewer.as_ref().unwrap().image.clone().unwrap());
            assert!(cx.update(|w, _| w.has_image_atlas_entry(&image)));
            image
        };
        let first = open(&mut cx);
        let second = open(&mut cx);
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(!cx.update(|w, _| w.has_image_atlas_entry(&first)));
        click(&mut cx, "close-viewer");
        assert!(!cx.update(|w, _| w.has_image_atlas_entry(&second)));
    }

    #[gpui::test]
    fn small_images_do_not_upscale_and_missing_files_can_close(cx: &mut TestAppContext) {
        let (dir, view, mut cx) = fixture(cx);
        let path = dir.path().join("tiny.png");
        image::RgbaImage::new(24, 16).save(&path).unwrap();
        view.update(&mut cx, |v, cx| {
            v.open_viewer(path.display().to_string(), cx)
        });
        settle(&mut cx);
        assert_eq!(
            cx.debug_bounds("viewer-image").unwrap().size,
            size(px(24.), px(16.))
        );
        click(&mut cx, "close-viewer");
        assert!(view.read_with(&cx, |v, _| v.viewer.is_none()));
        view.update(&mut cx, |v, cx| {
            v.open_viewer(dir.path().join("missing.png").display().to_string(), cx)
        });
        settle(&mut cx);
        view.read_with(&cx, |v, _| {
            let state = v.viewer.as_ref().unwrap();
            assert!(state.error.is_some() && !state.loading && state.image.is_none());
        });
        cx.simulate_click(point(px(8.), px(8.)), Default::default());
        settle(&mut cx);
        assert!(view.read_with(&cx, |v, _| v.viewer.is_none()));
    }
}
