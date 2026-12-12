#![cfg(target_os = "macos")]

mod app;
mod collections;
mod components;
mod photos;
mod thumbnails;

pub use app::{DEFAULT_WINDOW_SIZE, run};
pub use collections::catalog_view;

rust_i18n::i18n!("locales", fallback = "en");

pub fn init(cx: &mut gpui_kit::App) {
    gpui_kit::init(cx);
    collections::bind_keys(cx);
}
