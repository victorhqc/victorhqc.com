#[path = "../../tests/support/capture.rs"]
mod capture;

use gpui_apple::AppleTextSystem;
use gpui_kit::{
    AppContext, HeadlessAtlas, Window, WindowAppearance,
    base::Root,
    component::{Theme, ThemeColor, ThemeMode},
    px, size,
    test::TestWindowExt,
};
use std::{cell::Cell, rc::Rc, sync::Arc};

#[test]
fn open_in_the_current_appearance_paints_text_and_controls_on_the_first_frame() {
    check_first_frame(WindowAppearance::Light);
    check_first_frame(WindowAppearance::Dark);
}

fn check_first_frame(appearance: WindowAppearance) {
    let (colors, stale_mode) = match ThemeMode::from(appearance) {
        ThemeMode::Light => (ThemeColor::light(), ThemeMode::Dark),
        ThemeMode::Dark => (ThemeColor::dark(), ThemeMode::Light),
    };
    let capture = capture::Capture::default();
    let mut app = capture.app(
        Arc::new(AppleTextSystem::new()),
        Arc::new(HeadlessAtlas::default()),
    );
    app.update(crate::init);
    let checked = Rc::new(Cell::new(false));
    app.open_window(size(px(820.), px(620.)), |window, cx| {
        Theme::change(stale_mode, Some(window), cx);
        let url = "sqlite::memory:".into();
        let view = super::build_catalog(url, "en", window, cx, move |_| appearance);
        let checked = checked.clone();
        // GPUI queues an appearance notification after this builder and can repaint before open_window returns.
        window.defer(cx, move |window, _| {
            assert_palette(window, &capture, &colors, appearance);
            checked.set(true);
        });
        cx.new(|cx| Root::new(view, window, cx))
    })
    .unwrap();
    assert!(checked.get(), "missed first frame in {appearance:?}");
}

fn assert_palette(
    window: &Window,
    capture: &capture::Capture,
    colors: &ThemeColor,
    appearance: WindowAppearance,
) {
    let sprites = capture.sprites(window);
    let quads = window.painted_quads();
    let bounds = |id: &'static str| window.find(id).bounds().scale(window.scale_factor());
    let title_bar = bounds("title-bar");
    assert!(
        quads.iter().any(|quad| {
            quad.bounds == title_bar && quad.border_color == colors.title_bar_border
        })
    );
    for (id, expected) in [
        ("toggle-sidebar", colors.sidebar),
        ("heading", colors.background),
        ("0-0", colors.sidebar_accent),
        ("0-1", colors.sidebar),
    ] {
        let center = bounds(id).center();
        assert!(
            quads.iter().any(|quad| {
                quad.bounds.contains(&center) && quad.background.as_solid() == Some(expected)
            }),
            "wrong background for {id} in {appearance:?}"
        );
    }
    for (id, expected) in [
        ("window-title", colors.foreground),
        ("heading", colors.foreground),
        ("toggle-sidebar", colors.secondary_foreground),
        ("0-0", colors.sidebar_accent_foreground),
        ("0-1", colors.sidebar_foreground),
    ] {
        let bounds = bounds(id);
        let visible = sprites.monochrome.iter().filter(|sprite| {
            let center = sprite.bounds.center();
            bounds.contains(&center) && sprite.content_mask.bounds.contains(&center)
        });
        let painted: Vec<_> = visible.map(|sprite| sprite.color).collect();
        assert!(
            !painted.is_empty(),
            "no foreground for {id} in {appearance:?}"
        );
        assert!(
            painted.iter().all(|color| *color == expected),
            "{id} in {appearance:?}: expected {expected:?}, got {painted:?}"
        );
    }
}
