//! gpui-migration-and-groups AC-006: exercise the platform selected by the app,
//! not a separately constructed font backend that could mask a missing feature.

#[cfg(target_os = "macos")]
use gpui::{Font, FontRun, Pixels, PlatformTextSystem, RenderGlyphParams, font, px};

#[cfg(target_os = "macos")]
fn assert_visible(system: &dyn PlatformTextSystem, face: Font, size: Pixels, text: &str) {
    let run = FontRun {
        len: text.len(),
        font_id: system.font_id(&face).expect("resolve native font directly"),
    };
    let line = system.layout_line(text, size, &[run]);
    assert!(line.width > px(0.), "{face:?}: {text}");
    // NoopTextSystem also returns plausible metrics and glyph IDs, but no pixels.
    // Rasterize the shaped run's actual font, including CoreText's CJK fallback.
    for (index, ch) in text.char_indices() {
        let (run, glyph) = line
            .runs
            .iter()
            .find_map(|run| {
                run.glyphs
                    .iter()
                    .find(|g| g.index == index)
                    .map(|g| (run, g))
            })
            .unwrap_or_else(|| panic!("no glyph for {ch} in {face:?}"));
        assert_ne!(glyph.id.0, 0, "missing glyph for {ch} in {face:?}");
        let params = RenderGlyphParams {
            font_id: run.font_id,
            glyph_id: glyph.id,
            font_size: size,
            subpixel_variant: Default::default(),
            scale_factor: 1.,
            is_emoji: glyph.is_emoji,
            subpixel_rendering: false,
            dilation: 0,
        };
        let bounds = system.glyph_raster_bounds(&params).unwrap();
        let (_, pixels) = system.rasterize_glyph(&params, bounds).unwrap();
        assert!(
            pixels.iter().any(|&p| p != 0),
            "blank {ch} in {face:?} at {size:?}"
        );
    }
}

// MacPlatform must be constructed on the main thread, not a libtest worker.
#[cfg(target_os = "macos")]
fn main() {
    use gpui::{AppContext, TestAppContext, TestDispatcher};
    use gpui_component::{ActiveTheme, Root};
    use imageclient::{
        db::Db,
        fonts::chinese_families,
        gpui_ui::{ImagerView, theme},
    };

    let platform = gpui_platform::current_platform(false);
    let system = platform.text_system();
    let mut app =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, system.clone());
    app.update(gpui_component::init);
    app.update(|cx| {
        theme::apply_theme(cx, None, imageclient::db::DEFAULT_UI_FONT_SIZE);
        let theme = cx.theme();
        let body = font(theme.font_family.clone());
        let mono = font(theme.mono_font_family.clone());
        assert_visible(&*system, body.clone(), theme.font_size, "生图Ab9，!");
        assert_visible(&*system, body.bold(), theme.font_size, "粗体B");
        assert_visible(&*system, mono, theme.font_size, "x=42;");
    });

    // The picker can expose localized aliases not listed by CoreText.
    let families = app.text_system().all_font_names();
    let chinese = chinese_families();
    let mut fonts = fontique::Collection::default();
    let (alias, installed) = chinese
        .iter()
        .find_map(|name| {
            let family = fonts.family_by_name(name)?;
            let canonical = family.name();
            (!families.contains(name) && families.iter().any(|f| f == canonical))
                .then(|| (name.as_str(), canonical.to_owned()))
        })
        .expect("a Chinese font with a localized alias");
    let dir = tempfile::tempdir().unwrap();
    for (saved, expected) in [
        (installed.as_str(), Some(installed.as_str())),
        (alias, Some(installed.as_str())),
        ("Imager Missing Font xyz", None),
    ] {
        let (db, _) = Db::open(&dir.path().join("fonts.db")).unwrap();
        let mut settings = db.load_settings().unwrap();
        settings.ui_font = Some(saved.into());
        db.save_settings(&settings).unwrap();
        app.add_window(|window, cx| {
            let view = cx.new(|cx| ImagerView::new(db, None, window, cx));
            let core = &view.read(cx).core;
            assert_eq!(core.db.load_settings().unwrap().ui_font, settings.ui_font);
            if let Some(expected) = expected {
                assert_eq!(core.banner, None, "{saved}");
                assert_eq!(cx.theme().font_family, expected);
                view.update(cx, |v, cx| {
                    v.core.set_ui_font(None);
                    v.sync_theme(cx);
                    assert_eq!(cx.theme().font_family, theme::SYSTEM_FONT);
                    v.core.set_ui_font(Some(saved.to_owned()));
                    for size in 12..=18 {
                        v.core.set_font_size(size);
                        v.sync_theme(cx);
                        let theme = cx.theme();
                        assert_eq!(theme.font_family, expected);
                        assert_eq!(theme.font_size, px(f32::from(size)));
                        let body = font(theme.font_family.clone());
                        assert_visible(&*system, body, theme.font_size, "中文A1。");
                    }
                });
            } else {
                assert!(
                    core.banner
                        .as_deref()
                        .unwrap()
                        .contains("已保存的界面字体不可用")
                );
                assert_eq!(cx.theme().font_family, theme::SYSTEM_FONT);
            }
            Root::new(view, window, cx)
        });
    }
    app.quit();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
