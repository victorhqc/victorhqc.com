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

struct Preferences(std::path::PathBuf);

impl gpui_kit::Global for Preferences {}

pub fn enable_preferences(cx: &mut gpui_kit::App) {
    if let Some(home) = std::env::home_dir() {
        cx.set_global(Preferences(
            home.join("Library/Application Support/com.victorhqc.desktop"),
        ));
    }
}
