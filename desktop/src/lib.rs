#![cfg(target_os = "macos")]

mod app;
mod collections;

pub use app::run;
pub use collections::catalog_view;

rust_i18n::i18n!("locales", fallback = "en");
