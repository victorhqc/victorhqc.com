use gpui_kit::{
    App, AppContext, Bounds, KeyBinding, Menu, MenuItem, SharedString, Task, TitlebarOptions,
    WindowBounds, WindowOptions, component as gpui_component, px, size,
};
use rust_i18n::t;
use std::{cell::Cell, future::Future, process::ExitCode, rc::Rc, sync::OnceLock};
use tokio::runtime::{Builder, Runtime};

gpui_kit::actions!(desktop, [Quit]);

pub fn run() -> ExitCode {
    let locale = sys_locale::get_locales()
        .find_map(|locale| match locale.split(['-', '_']).next()? {
            "es" => Some("es-MX"),
            "en" => Some("en"),
            _ => None,
        })
        .unwrap_or("en");
    rust_i18n::set_locale(locale);
    rust_i18n::extend!(gpui_component);

    let db_url = match catalog_url() {
        Ok(url) => url,
        Err(key) => {
            eprintln!("{}", t!(key));
            return ExitCode::FAILURE;
        }
    };

    let exit_code = Rc::new(Cell::new(ExitCode::SUCCESS));
    let window_exit_code = exit_code.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            crate::init(cx);
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
            let title: SharedString = t!("app_title").into_owned().into();
            cx.set_menus([
                Menu::new(title.clone()).items([MenuItem::action(t!("quit").into_owned(), Quit)])
            ]);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(title),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(820.), px(620.)),
                    cx,
                ))),
                window_min_size: Some(size(px(620.), px(440.))),
                ..Default::default()
            };
            match gpui_kit::open_window(options, cx, move |window, cx| {
                crate::catalog_view(db_url, locale, window, cx)
            }) {
                Ok(_) => cx.activate(false),
                Err(error) => {
                    eprintln!("{} {error}", t!("window_failed"));
                    window_exit_code.set(ExitCode::FAILURE);
                    cx.quit();
                }
            }
        });
    exit_code.get()
}

fn catalog_url() -> Result<String, &'static str> {
    if std::env::var_os("DATABASE_URL").is_none() {
        match dotenvy::from_path(".env") {
            Ok(()) => {}
            Err(error) if error.not_found() => {}
            Err(_) => return Err("catalog_config_failed"),
        }
    }
    std::env::var("DATABASE_URL").map_err(|_| "catalog_url_missing")
}

pub(crate) fn run_in_background<T: Send + 'static>(
    cx: &App,
    operation: impl Future<Output = T> + Send + 'static,
) -> Task<T> {
    cx.background_spawn(async move {
        static RUNTIME: OnceLock<Runtime> = OnceLock::new();
        RUNTIME
            .get_or_init(|| Builder::new_current_thread().enable_all().build().unwrap())
            .block_on(operation)
    })
}
