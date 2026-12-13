#![cfg(target_os = "macos")]

#[path = "support/appearance.rs"]
mod appearance;

use core_victorhqc_com::{
    db::migrate,
    models::collection::Collection,
    sqlx::{self, Connection, SqliteConnection, SqlitePool, sqlite::SqliteConnectOptions},
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Pixels, Role, TestAppContext, Window,
    base::Root,
    px, size,
    test::{TestAppContextExt, TestQueryExt, TestWindowExt},
};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tempfile::TempDir;

const WORKFLOW_CATALOG: &str = "DESKTOP_TEST_WORKFLOW_CATALOG";
const WORKFLOW_GUARD: &str = "DESKTOP_TEST_WORKFLOW_GUARD";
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

    fn seed(&self, sql: &str) {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let pool = SqlitePool::connect(&self.db_url).await.unwrap();
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
            pool.close().await;
        });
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
        assert!(output.stderr.is_empty(), "{output:?}");
        output.stdout
    }

    fn list(&self) -> Value {
        serde_json::from_slice(&self.cli(&["collection", "list"])).unwrap()
    }

    fn snapshot(&self) -> Value {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut connection = SqliteConnection::connect(&self.db_url).await.unwrap();
            serde_json::to_value(Collection::list(&mut connection).await.unwrap()).unwrap()
        })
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
    cx.update(desktop::init);
    let handle = cx
        .open_window(size(px(820.), px(620.)), |window, cx| {
            let view = desktop::catalog_view(db_url, locale, window, cx);
            Root::new(view, window, cx)
        })
        .into();
    cx.wait_for(handle, Duration::from_secs(10), |window, _| {
        window.try_find("collection-street").is_some()
    })
    .await;
    handle
}

#[gpui_kit::test]
async fn open_the_catalog(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed("UPDATE collections SET source_tag = 'portraits' WHERE title = 'Portfolio';");
    let handle = catalog.open("en", cx).await;

    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("create-collection").is_none());
        assert!(window.try_find("position").is_none());
        let heading = window.find("heading");
        assert!(heading.visible());
        assert_eq!(heading.value(), Some("Photo Collections"));
        for label in window.find_all_by_role(Role::Label) {
            assert_ne!(label.value(), Some("Collections"), "redundant list heading");
            assert!(!label.value().is_some_and(|text| {
                text.contains("publish") || text.starts_with("0 inserts first")
            }));
        }
        let portfolio = assert_source_tag_pill(window, "row-portfolio", "portraits");
        let street = assert_source_tag_pill(window, "row-street", "street");
        assert!(portfolio.top() < street.top());
        let add = window.within("collections").find("add-collection");
        assert_eq!(add.label(), Some("Add collection"));
        assert!(add.bounds().top() > street.bottom());
    })
    .unwrap();
}

fn assert_source_tag_pill(
    window: &mut Window,
    row: &'static str,
    expected: &str,
) -> Bounds<Pixels> {
    let tag = window.within("collections").within(row).find("catalog-tag");
    assert!(tag.visible(), "{row}: source tag is not visible");
    assert_eq!(tag.value(), Some(expected), "{row}: wrong source tag");
    tag.bounds()
}

#[gpui_kit::test]
async fn recognize_an_uncategorized_photo_after_creating_a_matching_collection(
    cx: &mut TestAppContext,
) {
    let catalog = Catalog::new();
    catalog.seed(
        "INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
         VALUES ('trip', 'Trip', 'trip.jpg', 'JPEG', 0, 0);
         INSERT INTO photo_tags (id, tag_id, photo_id) VALUES ('attached', 'tag-travel', 'trip')",
    );
    let handle = catalog.open("en", cx).await;
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(handle, |_, window, cx| window.click(id, cx))
            .unwrap();
    };
    let wait =
        |id: &'static str| move |window: &mut Window, _: &mut App| window.try_find(id).is_some();
    click(cx, "0-1");
    cx.wait_for(handle, Duration::from_secs(10), wait("photo-trip"))
        .await;
    click(cx, "photo-trip");
    cx.wait_for(handle, Duration::from_secs(10), wait("photo-title"))
        .await;
    cx.update_window(handle, |_, window, _| {
        assert!(window.find("collection-warning").visible());
    })
    .unwrap();
    click(cx, "0-0");
    click(cx, "add-collection");
    fill_collection_draft(handle, cx).await;
    click(cx, "create-collection");
    cx.wait_for(
        handle,
        Duration::from_secs(10),
        wait("collection-travel-photos"),
    )
    .await;
    click(cx, "0-1");
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("collection-warning").is_none());
        assert_eq!(
            window.find("photo-collection").value(),
            Some("Travel Photos")
        );
        window.click("back-to-photos", cx);
        assert!(window.find("photo-trip").visible());
        assert!(window.try_find("collection-warning").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn change_appearance_during_a_draft_collection(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let before = catalog.snapshot();
    let handle = catalog.open("en", cx).await;
    cx.update_window(handle, |_, window, cx| window.click("add-collection", cx))
        .unwrap();
    fill_collection_draft(handle, cx).await;
    let focus = cx
        .update_window(handle, |_, window, cx| {
            window.click("slug", cx);
            window.focused(cx).unwrap()
        })
        .unwrap();

    appearance::check_both_appearances(handle, cx, |window, _| {
        assert!(focus.is_focused(window));
        assert_eq!(window.find("title").value(), Some("Travel Photos"));
        assert_eq!(window.find("slug").value(), Some("travel-photos"));
        assert_eq!(window.find("source-tag").value(), Some("travel"));
    });
    assert_eq!(catalog.snapshot(), before);
}

#[gpui_kit::test]
async fn cancel_collection_creation_with_the_button(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let before = catalog.snapshot();
    let handle = catalog.open("en", cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.click("add-collection", cx);
        window.click("create-collection", cx);
        assert!(window.find("catalog-error").visible());
    })
    .unwrap();
    fill_collection_draft(handle, cx).await;

    cx.update_window(handle, |_, window, cx| {
        let cancel = window
            .try_find("cancel-collection")
            .expect("Cancel button must appear beside Create collection");
        let create = window.find("create-collection");
        assert_eq!(cancel.label(), Some("Cancel"));
        assert_eq!(cancel.bounds().center().y, create.bounds().center().y);
        assert!(cancel.bounds().right() <= create.bounds().left());
        window.click("cancel-collection", cx);
        assert_canceled_and_reopen(window, cx);
    })
    .unwrap();
    assert_eq!(catalog.snapshot(), before);
}

#[gpui_kit::test]
async fn cancel_collection_creation_with_escape(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let before = catalog.snapshot();
    let handle = catalog.open("en", cx).await;
    cx.update_window(handle, |_, window, cx| window.click("add-collection", cx))
        .unwrap();

    for focused_control in ["source-tag", "title", "slug"] {
        fill_collection_draft(handle, cx).await;
        cx.update_window(handle, |_, window, cx| {
            if focused_control == "source-tag" {
                window.within("source-tag").click("input", cx);
                assert_eq!(window.find("source-tag").expanded(), Some(true));
                window.input("tra", cx);
                window.press("escape", cx);
                let picker = window.find("source-tag");
                assert_eq!(picker.expanded(), Some(false));
                assert_eq!(picker.value(), Some("travel"));
                assert_eq!(window.find("title").value(), Some("Travel Photos"));
            } else {
                window.click(focused_control, cx);
            }

            window.press("escape", cx);
            assert_canceled_and_reopen(window, cx);
        })
        .unwrap();
        assert_eq!(catalog.snapshot(), before);
    }
}

#[gpui_kit::test]
async fn cancel_collection_creation_with_escape_immediately_after_add(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = catalog.open("en", cx).await;

    cx.update_window(handle, |_, window, cx| {
        window.click("add-collection", cx);
        assert!(window.find("create-collection").visible());
        window.press("escape", cx);
        assert_canceled_and_reopen(window, cx);
    })
    .unwrap();
}

async fn fill_collection_draft(handle: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(handle, |_, window, cx| {
        for (id, value) in [("title", "Travel Photos"), ("slug", "travel-photos")] {
            window.click(id, cx);
            window.input(value, cx);
            assert_eq!(window.find(id).value(), Some(value));
        }
        window.within("source-tag").click("input", cx);
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.wait_for(handle, Duration::from_secs(2), |window, _| {
        window.find("source-tag").value() == Some("travel")
    })
    .await;
}

fn assert_canceled_and_reopen(window: &mut Window, cx: &mut App) {
    assert!(
        window.try_find("create-collection").is_none(),
        "cancel must close the form"
    );
    assert!(window.try_find("catalog-error").is_none());
    assert!(window.try_find("collection-travel-photos").is_none());
    assert!(window.find("add-collection").visible());
    window.click("add-collection", cx);
    for id in ["title", "slug"] {
        assert_eq!(window.find(id).value().unwrap_or_default(), "", "{id}");
    }
    let picker = window.find("source-tag");
    assert_eq!(picker.value(), Some("Choose an active tag"));
    assert_eq!(picker.expanded(), Some(false));
}

#[gpui_kit::test]
async fn find_an_active_source_tag(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed(
        "INSERT INTO tags (id, name, created_at, updated_at, deleted) VALUES
            ('tag-postcards', 'postcards', 0, 0, FALSE), ('tag-pastel', 'pastel', 0, 0, TRUE);",
    );
    let handle = catalog.open("en", cx).await;

    cx.update_window(handle, |_, window, cx| {
        window.click("add-collection", cx);
        let list = window.within("collections");
        assert!(
            list.find("title").bounds().top() > list.find("collection-street").bounds().bottom()
        );
        window.within("source-tag").click("input", cx);
        assert_eq!(window.find("source-tag").expanded(), Some(true));
        window.input("pst", cx);
    })
    .unwrap();
    cx.wait_for(handle, Duration::from_secs(2), |window, _| {
        window.try_find("tag-option-travel").is_none()
            && (window
                .try_find("tag-option-postcards")
                .is_some_and(|item| item.visible())
                || window
                    .try_find("no-tag-matches")
                    .is_some_and(|item| item.visible()))
    })
    .await;
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window
                .try_find("tag-option-postcards")
                .is_some_and(|item| item.visible())
        );
        assert!(window.try_find("tag-option-pastel").is_none());
        window.click("tag-option-postcards", cx);
    })
    .unwrap();
    cx.wait_for(handle, Duration::from_secs(2), |window, _| {
        window.find("source-tag").value() == Some("postcards")
    })
    .await;
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("position").is_none());
        assert!(window.try_find("field-position").is_none());
        window.within("source-tag").click("input", cx);
        window.input("pastel", cx);
    })
    .unwrap();
    cx.wait_for(handle, Duration::from_secs(2), |window, _| {
        window
            .try_find("no-tag-matches")
            .is_some_and(|item| item.visible())
    })
    .await;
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

fn guarded_catalog_url() -> Option<String> {
    let db_url = env::var(WORKFLOW_CATALOG).ok()?;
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
        env::var(WORKFLOW_GUARD).as_deref(),
        Ok("active"),
        "publication guard must be active before opening the app"
    );
    Some(db_url)
}

fn run_guarded(catalog: &Catalog, scenario: &str) -> String {
    let guard = compile_publication_guard(catalog.dir.path());
    let output = catalog
        .local_command(env::current_exe().unwrap())
        .env("DYLD_INSERT_LIBRARIES", guard)
        .env(WORKFLOW_CATALOG, &catalog.db_url)
        .args(["--ignored", "--exact", scenario])
        .output()
        .expect("launch the isolated desktop workflow");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "desktop workflow exited with {}\n{}{stderr}",
        output.status,
        String::from_utf8_lossy(&output.stdout)
    );
    stderr.into_owned()
}

#[gpui_kit::test]
#[ignore = "requires the CLI binary; see README"]
async fn create_a_collection_without_publishing_it(cx: &mut TestAppContext) {
    if let Some(db_url) = guarded_catalog_url() {
        create_collection_in_app(db_url, cx).await;
        return;
    }

    let catalog = Catalog::new();
    let stderr = run_guarded(&catalog, "create_a_collection_without_publishing_it");
    let listed = catalog.list();
    assert_eq!(
        listed.as_array().unwrap().last(),
        Some(&json!({
            "title": "Travel Photos", "slug": "travel-photos", "source_tag": "travel",
            "navigation_position": 2, "is_landing": false
        }))
    );
    assert!(
        !stderr.contains(PUBLICATION_ATTEMPT),
        "both clients listed the collection, but creating it attempted publication:\n{stderr}"
    );
}

async fn create_collection_in_app(db_url: String, cx: &mut TestAppContext) {
    let handle = open_catalog(db_url, "en", cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.click("add-collection", cx);
        for (id, text) in [("title", "Travel Photos"), ("slug", "travel-photos")] {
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
        assert!(window.try_find("create-collection").is_none());
        let travel = window.find("collection-travel-photos");
        assert!(window.find("collection-street").bounds().top() < travel.bounds().top());
        assert!(travel.bounds().bottom() < window.find("add-collection").bounds().top());
        assert_eq!(window.find("heading").value(), Some("Photo Collections"));
        assert_eq!(travel.value(), Some("2. Travel Photos"));
        assert_eq!(
            window
                .within("row-travel-photos")
                .find("catalog-tag")
                .value(),
            Some("travel")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
#[ignore = "requires the CLI binary; see README"]
async fn drag_a_collection_into_place(cx: &mut TestAppContext) {
    if let Some(db_url) = guarded_catalog_url() {
        let handle = open_catalog(db_url.clone(), "en", cx).await;
        let landing_tag = cx
            .update_window(handle, |_, window, cx| {
                let tags = window.find_all("catalog-tag");
                let landing_tag = tags[0].value().unwrap().to_owned();
                assert_tag_order(window, &[&landing_tag, "street", "travel"]);
                window.drag(tags[2].bounds().center(), tags[0].bounds().center(), cx);
                landing_tag
            })
            .unwrap();

        cx.wait_for(handle, Duration::from_secs(2), |window, _| {
            window.find("collection-travel").value() == Some("0. Travel")
        })
        .await;
        cx.update_window(handle, |_, window, _| {
            assert_tag_order(window, &["travel", &landing_tag, "street"]);
            window.remove_window();
        })
        .unwrap();

        let reopened = open_catalog(db_url, "en", cx).await;
        cx.update_window(reopened, |_, window, _| {
            assert_tag_order(window, &["travel", &landing_tag, "street"]);
        })
        .unwrap();
        return;
    }

    let catalog = Catalog::new();
    catalog.seed(
        "INSERT INTO collections (slug, title, source_tag, navigation_position)
         VALUES ('travel', 'Travel', 'travel', 2);",
    );
    let stderr = run_guarded(&catalog, "drag_a_collection_into_place");
    let listed = catalog.list();
    let order: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["title"].as_str().unwrap(),
                row["navigation_position"].as_i64().unwrap(),
                row["is_landing"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        order,
        [
            ("Travel", 0, false),
            ("Portfolio", 1, true),
            ("Street", 2, false)
        ]
    );
    assert!(
        !stderr.contains(PUBLICATION_ATTEMPT),
        "both clients listed the new order, but moving the collection attempted publication:\n{stderr}"
    );
}

fn choose_landing(handle: AnyWindowHandle, cx: &mut TestAppContext, label: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.right_click("collection-street", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let mut menu = window.within("popup-menu");
        assert_eq!(menu.find(0usize).label(), Some(label));
        menu.click(0usize, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
#[ignore = "requires the CLI binary; see DEVELOPMENT.md"]
async fn transfer_the_landing_designation(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed(
        "UPDATE collections SET source_tag = 'travel' WHERE is_landing;
         INSERT INTO tags (id, name, created_at, updated_at) VALUES ('city', 'street', 0, 0);
         INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
         VALUES ('cityscape', 'City', 'city.jpg', 'JPEG', 0, 0);
         INSERT INTO photo_tags (id, tag_id, photo_id)
         VALUES ('one', 'city', 'cityscape'), ('two', 'tag-travel', 'cityscape');",
    );
    let mut expected = catalog.list();
    let handle = catalog.open("en", cx).await;
    choose_landing(handle, cx, "Set as landing collection");
    cx.wait_for(handle, Duration::from_secs(5), |window, _| {
        window.within("row-street").try_find("landing").is_some()
    })
    .await;
    cx.update_window(handle, |_, window, _| {
        assert_eq!(window.find("landing").value(), Some("Landing collection"));
        assert_tag_order(window, &["travel", "street"]);
        window.remove_window();
    })
    .unwrap();
    expected[0]["is_landing"] = json!(false);
    expected[1]["is_landing"] = json!(true);
    assert_eq!(catalog.list(), expected);

    let original = expected[0]["slug"].as_str().unwrap();
    let output = catalog.cli(&["collection", "set-landing", "--slug", original]);
    assert!(
        output.is_empty(),
        "set-landing wrote to stdout: {}",
        String::from_utf8_lossy(&output)
    );
    let reopened = catalog.open("en", cx).await;
    cx.update_window(reopened, |_, window, _| {
        assert!(
            window
                .within(format!("row-{original}"))
                .find("landing")
                .visible()
        );
        assert_eq!(window.find_all("landing").len(), 1);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn require_acknowledgment_before_losing_homepage_coverage(cx: &mut TestAppContext) {
    assert_landing_confirmation(cx, Catalog::new).await;
}

#[gpui_kit::test]
async fn require_acknowledgment_before_losing_homepage_coverage_for_a_portrait_only_collection(
    cx: &mut TestAppContext,
) {
    assert_landing_confirmation(cx, || {
        let catalog = Catalog::new();
        catalog.seed(
            "UPDATE collections SET source_tag = 'travel' WHERE is_landing;
             INSERT INTO tags (id, name, created_at, updated_at) VALUES ('city', 'street', 0, 0);
             INSERT INTO photos (id, title, filename, filetype, created_at, updated_at, orientation)
             VALUES ('view', 'View', 'view.jpg', 'JPEG', 0, 0, 'landscape'),
                    ('face', 'Face', 'face.jpg', 'JPEG', 0, 0, 'portrait');
             INSERT INTO photo_tags (id, tag_id, photo_id)
             VALUES ('one', 'tag-travel', 'view'), ('two', 'city', 'face');",
        );
        catalog
    })
    .await;
}

async fn assert_landing_confirmation(cx: &mut TestAppContext, new_catalog: fn() -> Catalog) {
    for (locale, action, warning, cancel, confirm, indicator) in [
        (
            "en",
            "Set as landing collection",
            "The homepage will have no landscape photos.",
            "Cancel",
            "Continue",
            "Landing collection",
        ),
        (
            "es-MX",
            "Establecer como colección inicial",
            "La página de inicio se quedará sin fotos horizontales.",
            "Cancelar",
            "Continuar",
            "Colección inicial",
        ),
    ] {
        let catalog = new_catalog();
        let before = catalog.snapshot();
        let handle = catalog.open(locale, cx).await;
        let prompts = cx.clone();
        for answer in [cancel, confirm] {
            choose_landing(handle, cx, action);
            cx.wait_for(handle, Duration::from_secs(5), |window, _| {
                assert!(
                    window.within("row-street").try_find("landing").is_none(),
                    "landing changed without confirmation"
                );
                assert!(
                    window.try_find("catalog-error").is_none(),
                    "expected confirmation, not a save error"
                );
                prompts.has_pending_prompt()
            })
            .await;
            assert_eq!(cx.pending_prompt().unwrap().0, warning);
            assert_eq!(catalog.snapshot(), before);
            cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
            if answer == cancel {
                assert_eq!(catalog.snapshot(), before);
            }
        }
        cx.wait_for(handle, Duration::from_secs(5), |window, _| {
            window
                .within("row-street")
                .try_find("landing")
                .is_some_and(|label| label.value() == Some(indicator))
        })
        .await;
        let mut expected = before;
        expected[0]["is_landing"] = json!(false);
        expected[1]["is_landing"] = json!(true);
        assert_eq!(catalog.snapshot(), expected);
    }
}

fn assert_tag_order(window: &Window, expected: &[&str]) {
    let tags = window.find_all("catalog-tag");
    let actual: Vec<_> = tags.iter().map(|tag| tag.value().unwrap()).collect();
    assert_eq!(actual, expected);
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
        window.remove_window();
    })
    .unwrap();

    let output = catalog.cli(&[
        "collection",
        "reorder",
        "--slug",
        "travel-photos",
        "--position",
        "2",
    ]);
    assert!(output.is_empty(), "reorder wrote to stdout: {output:?}");
    let listed = catalog.list();
    assert_eq!(listed[2]["slug"], "travel-photos");
    assert_eq!(listed[0]["is_landing"], true);

    let reopened = catalog.open("en", cx).await;
    cx.update_window(reopened, |_, window, _| {
        let travel = window.find("collection-travel-photos");
        let street = window.find("collection-street");
        assert_eq!(travel.value(), Some("2. Travel Photos"));
        assert_eq!(street.value(), Some("1. Street"));
        assert!(street.bounds().top() < travel.bounds().top());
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
        assert_eq!(
            window.find("add-collection").label(),
            Some("Agregar colección")
        );
        window.click("add-collection", cx);
        assert_eq!(window.find("cancel-collection").label(), Some("Cancelar"));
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
