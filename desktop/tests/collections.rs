#![cfg(target_os = "macos")]

use core_victorhqc_com::{
    db::migrate,
    sqlx::{self, SqlitePool, sqlite::SqliteConnectOptions},
};
use gpui_kit::{
    AnyWindowHandle, AppContext, TestAppContext,
    base::Root,
    px, size,
    test::{TestAppContextExt, TestWindowExt},
};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tempfile::TempDir;

const CREATE_WORKFLOW_CATALOG: &str = "DESKTOP_TEST_CREATE_WORKFLOW_CATALOG";
const CREATE_WORKFLOW_GUARD: &str = "DESKTOP_TEST_CREATE_WORKFLOW_GUARD";
const PUBLICATION_ATTEMPT: &str = "desktop publication attempt: ";

struct Catalog {
    dir: TempDir,
    db_url: String,
}

impl Catalog {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("catalog.db");
        let db_url = format!("sqlite:{}", path.display());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let pool = SqlitePool::connect_with(
                SqliteConnectOptions::new()
                    .filename(path)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
            migrate(&pool).await.unwrap();
            sqlx::raw_sql(
                "DELETE FROM collections;
                 INSERT INTO collections (slug, title, source_tag, navigation_position, is_landing)
                 VALUES ('portfolio', 'Portfolio', 'portfolio', 0, TRUE),
                        ('street', 'Street', 'street', 1, FALSE);
                 INSERT INTO tags (id, name, created_at, updated_at, deleted) VALUES
                     ('tag-travel', 'travel', 0, 0, FALSE), ('tag-retired', 'retired', 0, 0, TRUE);",
            )
            .execute(&pool)
            .await
            .unwrap();
            pool.close().await;
        });
        Self { dir, db_url }
    }

    fn local_command(&self, binary: impl AsRef<Path>) -> Command {
        let home = self.dir.path().canonicalize().unwrap();
        let mut command = Command::new(binary.as_ref());
        command
            .env_clear()
            .current_dir(&home)
            .env("HOME", &home)
            .stdin(Stdio::null());
        command
    }

    fn cli(&self, args: &[&str]) -> Vec<u8> {
        let binary = env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("cli-victorhqc-com");
        let output = self
            .local_command(&binary)
            .env("DATABASE_URL", &self.db_url)
            .args(args)
            .output()
            .unwrap_or_else(|error| panic!("Build {} first: {error}", binary.display()));
        assert!(output.status.success(), "{output:?}");
        output.stdout
    }

    async fn open(&self, locale: &'static str, cx: &mut TestAppContext) -> AnyWindowHandle {
        open_catalog(self.db_url.clone(), locale, cx).await
    }
}

async fn open_catalog(
    db_url: String,
    locale: &'static str,
    cx: &mut TestAppContext,
) -> AnyWindowHandle {
    cx.update(gpui_kit::init);
    let handle = cx
        .open_window(size(px(820.), px(620.)), |window, cx| {
            let view = desktop::catalog_view(db_url, locale, window, cx);
            Root::new(view, window, cx)
        })
        .into();
    cx.wait_for(handle, Duration::from_secs(10), |window, _| {
        window.try_find("create-collection").is_some()
    })
    .await;
    handle
}

fn compile_publication_guard(dir: &Path) -> PathBuf {
    let guard = dir.canonicalize().unwrap().join("no-publication.dylib");
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    let output = Command::new("/usr/bin/cc")
        .args(["-arch", arch, "-dynamiclib", "-o"])
        .arg(&guard)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/no-publication.c"
        ))
        .output()
        .expect("run macOS C compiler for the publication guard");
    assert!(
        output.status.success(),
        "compile publication guard: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    guard
}

#[gpui_kit::test]
#[ignore = "requires the CLI binary; see README"]
async fn create_a_collection_without_publishing_it(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var(CREATE_WORKFLOW_CATALOG) {
        assert!(
            !env::vars_os().any(|(key, _)| key.to_string_lossy().starts_with("AWS_")),
            "desktop workflow inherited AWS environment variables"
        );
        let home = env::current_dir().unwrap();
        assert_eq!(env::var_os("HOME").as_deref(), Some(home.as_os_str()));
        for path in [".env", ".aws/credentials", ".aws/config"] {
            assert!(
                !home.join(path).try_exists().unwrap(),
                "unexpected credential source: {path}"
            );
        }
        assert_eq!(
            env::var(CREATE_WORKFLOW_GUARD).as_deref(),
            Ok("active"),
            "publication guard must be active before opening the app"
        );
        create_collection_in_app(db_url, cx).await;
        return;
    }

    let catalog = Catalog::new();
    let guard = compile_publication_guard(catalog.dir.path());
    let output = catalog
        .local_command(env::current_exe().unwrap())
        .env("DYLD_INSERT_LIBRARIES", guard)
        .env(CREATE_WORKFLOW_CATALOG, &catalog.db_url)
        .args([
            "--ignored",
            "--exact",
            "create_a_collection_without_publishing_it",
        ])
        .output()
        .expect("launch the isolated desktop workflow");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "desktop workflow exited with {}\n{}{stderr}",
        output.status,
        String::from_utf8_lossy(&output.stdout)
    );

    let listed: Value = serde_json::from_slice(&catalog.cli(&["collection", "list"])).unwrap();
    assert_eq!(
        listed[1],
        json!({
            "title": "Travel Photos", "slug": "travel-photos", "source_tag": "travel",
            "navigation_position": 1, "is_landing": false
        })
    );
    assert!(
        !stderr.contains(PUBLICATION_ATTEMPT),
        "both clients listed the collection, but creating it attempted publication:\n{stderr}"
    );
}

async fn create_collection_in_app(db_url: String, cx: &mut TestAppContext) {
    let handle = open_catalog(db_url, "en", cx).await;
    cx.update_window(handle, |_, window, cx| {
        for (id, text) in [
            ("title", "Travel Photos"),
            ("slug", "travel-photos"),
            ("position", "1"),
        ] {
            window.click(id, cx);
            window.input(text, cx);
        }
        window.within("source-tag").click("input", cx);
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.wait_for(handle, Duration::from_secs(10), |window, _| {
        window.find("source-tag").value() == Some("travel")
    })
    .await;
    cx.update_window(handle, |_, window, cx| {
        window.click("create-collection", cx);
    })
    .unwrap();
    cx.wait_for(handle, Duration::from_secs(10), |window, _| {
        window.try_find("collection-travel-photos").is_some()
    })
    .await;

    cx.update_window(handle, |_, window, _| {
        assert_eq!(window.find("heading").value(), Some("Photo Collections"));
        assert_eq!(
            window.find("collection-travel-photos").value(),
            Some("1. Travel Photos")
        );
        assert_eq!(
            window
                .within("row-travel-photos")
                .find("collection-details")
                .value(),
            Some("/travel-photos · Tag: travel")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
#[ignore = "requires the CLI binary; see README"]
async fn both_clients_read_the_same_catalog(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.cli(&[
        "collection",
        "create",
        "--title",
        "Travel Photos",
        "--slug",
        "travel-photos",
        "--source-tag",
        "travel",
        "--position",
        "1",
    ]);

    let handle = catalog.open("en", cx).await;
    cx.update_window(handle, |_, window, _| {
        let travel = window.find("collection-travel-photos");
        assert_eq!(travel.value(), Some("1. Travel Photos"));
        let portfolio = window.find("collection-portfolio");
        let street = window.find("collection-street");
        assert_eq!(portfolio.value(), Some("0. Portfolio"));
        assert_eq!(street.value(), Some("2. Street"));
        assert!(portfolio.bounds().top() < travel.bounds().top());
        assert!(travel.bounds().top() < street.bounds().top());
        assert!(travel.visible());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn desktop_labels_follow_the_selected_locale_without_translating_catalog_data(
    cx: &mut TestAppContext,
) {
    let catalog = Catalog::new();
    let handle = catalog.open("es-MX", cx).await;

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(window.find("heading").value(), Some("Colecciones de fotos"));
        assert_eq!(window.find("title").label(), Some("Título"));
        assert_eq!(
            window.find("source-tag").label(),
            Some("Etiqueta de origen")
        );
        assert_eq!(
            window.find("collection-portfolio").value(),
            Some("0. Portfolio")
        );
        window.click("create-collection", cx);
        assert_eq!(
            window.find("catalog-error").value(),
            Some("Escribe un título y un slug para la URL.")
        );
    })
    .unwrap();
}
