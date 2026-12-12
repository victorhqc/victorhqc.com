use gpui_kit::{
    AnyWindowHandle, App, AppContext, Decorations, TestAppContext, Window,
    component::{ActiveTheme, Theme, ThemeMode},
    test::TestWindowExt,
};

// GPUI's test window has a fixed appearance, so start with a mismatched component theme.
pub fn set_opposite_theme(window: &mut Window, cx: &mut App) {
    let opposite = match ThemeMode::from(window.appearance()) {
        ThemeMode::Light => ThemeMode::Dark,
        ThemeMode::Dark => ThemeMode::Light,
    };
    Theme::change(opposite, Some(window), cx);
}

pub fn check_both_appearances(
    handle: AnyWindowHandle,
    cx: &mut TestAppContext,
    check: impl Fn(&mut Window, &App),
) {
    cx.update_window(handle, |_, window, cx| {
        set_opposite_theme(window, cx);
        window.render_frame(cx);
        check(window, cx);
    })
    .unwrap();
    // GPUI dispatches decoration changes through the platform appearance callback.
    cx.simulate_window_decorations_change(handle, Decorations::default());
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(cx.theme().mode, ThemeMode::from(window.appearance()));
        window.render_frame(cx);
        check(window, cx);
    })
    .unwrap();
}
