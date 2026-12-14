mod icons;
mod tag;
mod tag_input;

pub(crate) use icons::DesktopIcon;
pub(crate) use tag::compact_tag;
pub(crate) use tag_input::TagInput;

use gpui_kit::{Context, PromptButton, PromptLevel, Window};
use rust_i18n::t;

pub(crate) fn fuzzy_match(value: &str, query: &str) -> bool {
    let mut chars = value.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .flat_map(char::to_lowercase)
        .all(|needle| chars.any(|ch| ch == needle))
}

pub(crate) fn confirm_discard<V: 'static>(
    locale: &str,
    message: &str,
    window: &mut Window,
    cx: &mut Context<V>,
    discard: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    confirm_destructive(
        locale,
        message,
        None,
        ["stay", "discard"],
        window,
        cx,
        discard,
    );
}

pub(crate) fn confirm_destructive<V: 'static>(
    locale: &str,
    message: &str,
    detail: Option<&str>,
    [cancel, confirm]: [&str; 2],
    window: &mut Window,
    cx: &mut Context<V>,
    on_confirm: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    let answer = window.prompt(
        PromptLevel::Warning,
        message,
        detail,
        &[
            PromptButton::cancel(t!(cancel, locale = locale).into_owned()),
            PromptButton::ok(t!(confirm, locale = locale).into_owned()),
        ],
        cx,
    );
    cx.spawn_in(window, async move |view, cx| {
        if matches!(answer.await, Ok(1)) {
            let _ = view.update_in(cx, on_confirm);
        }
    })
    .detach();
}

pub(crate) fn confirm_empty_homepage<V: 'static>(
    locale: &str,
    window: &mut Window,
    cx: &mut Context<V>,
    on_answer: impl FnOnce(&mut V, bool, &mut Window, &mut Context<V>) + 'static,
) {
    let answer = window.prompt(
        PromptLevel::Warning,
        &t!("empty_homepage", locale = locale),
        None,
        &[
            PromptButton::ok(t!("continue", locale = locale).into_owned()),
            PromptButton::cancel(t!("cancel", locale = locale).into_owned()),
        ],
        cx,
    );

    cx.spawn_in(window, async move |view, cx| {
        let confirmed = matches!(answer.await, Ok(0));
        let _ = view.update_in(cx, |view, window, cx| {
            on_answer(view, confirmed, window, cx);
            cx.notify();
        });
    })
    .detach();
}
