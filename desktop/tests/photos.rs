#![cfg(target_os = "macos")]

#[path = "support/appearance.rs"]
mod appearance;
#[path = "support/scene.rs"]
mod scene;

use core_victorhqc_com::{
    aws::image_size::{ImageSize, ImageType},
    db::migrate,
    models::{collection::Collection, photo::Orientation},
    photo::prepare_photo,
    sqlx::{self, Connection, SqliteConnection, SqlitePool, sqlite::SqliteConnectOptions},
};
use desktop_victorhqc_com::{DEFAULT_WINDOW_SIZE, catalog_view, enable_preferences, init};
use gpui_apple::AppleTextSystem;
use gpui_kit::{
    AnyWindowHandle, AppContext, AtlasTile, ClipboardItem, HeadlessAppContext, Pixels, Role,
    ScrollDelta, TestAppContext, Window,
    base::{Root, test_support::texts},
    component::{ActiveTheme, IconName, IconNamed, Theme, ThemeMode},
    point, px, size,
    test::{TestAppContextExt, TestQueryExt, TestWindowExt},
};
use image::{Rgb, RgbImage};
use scene::SceneRecorder;
use std::{
    env, fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    ops::RangeBounds,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime},
};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(240);
const TEST_BUCKET: &str = "desktop-photo-test";
const VARIANTS: [(&str, &str); 8] = [
    ("HdPlus-Jpeg", "HD+ JPEG"),
    ("HdPlus-Webp", "HD+ WebP"),
    ("Hd-Jpeg", "HD JPEG"),
    ("Hd-Webp", "HD WebP"),
    ("Md-Jpeg", "MD JPEG"),
    ("Md-Webp", "MD WebP"),
    ("Sm-Jpeg", "SM JPEG"),
    ("Sm-Webp", "SM WebP"),
];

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

            pool.close().await;
        });

        Self { dir, db_url }
    }

    fn seed_legacy_photo(&self) {
        self.seed(
            "INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
             VALUES ('photo-1', 'An older photo', 'old.jpg', 'JPEG', 0, 0)",
        );
    }

    fn seed_photo_with_fallback(&self) {
        self.seed_legacy_photo();
        self.seed("UPDATE photos SET blurhash = '000010' WHERE id = 'photo-1'");
    }

    fn assert_no_variant_measurements(&self) {
        let count: i64 = tokio::runtime::Runtime::new().unwrap().block_on(async {
            let pool = SqlitePool::connect(&self.db_url).await.unwrap();
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM photo_variant_measurements WHERE photo_id = 'photo-1'",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        });
        assert_eq!(count, 0, "preview caching backfilled legacy measurements");
    }

    fn record_sm(db_url: &str, fixture: &str) {
        use sha2::{Digest, Sha256};

        let bytes = thumbnail_fixture(fixture).unwrap();
        let digest = Sha256::digest(&bytes);
        Self::execute(
            db_url,
            &format!(
                "INSERT OR REPLACE INTO photo_variant_measurements
             (photo_id, size, format, width, height, byte_count, sha256)
             VALUES ('photo-1', 'Sm', 'Jpeg', 12, 8, {}, X'{digest:x}')",
                bytes.len()
            ),
        );
    }

    fn seed(&self, statements: &str) {
        Self::execute(&self.db_url, statements);
    }

    fn observe_data_version(&self) -> impl FnMut() -> i64 {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        // SQLite data versions are only comparable on the same connection.
        let mut observer = runtime
            .block_on(SqliteConnection::connect(&self.db_url))
            .unwrap();
        move || {
            runtime
                .block_on(sqlx::query_scalar("PRAGMA data_version").fetch_one(&mut observer))
                .unwrap()
        }
    }

    fn execute(db_url: &str, statements: &str) {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let pool = SqlitePool::connect(db_url).await.unwrap();
            sqlx::raw_sql(statements).execute(&pool).await.unwrap();
            pool.close().await;
        });
    }

    fn seed_tagged_and_untagged_photos(&self) {
        self.seed(
            "INSERT INTO photos (id, title, filename, filetype, created_at, updated_at) VALUES
                 ('tagged', 'Tagged photo', 'tagged.jpg', 'JPEG', 1, 1),
                 ('untagged', 'Untagged photo', 'untagged.jpg', 'JPEG', 2, 2);
             INSERT INTO tags (id, name, created_at, updated_at, deleted) VALUES
                 ('film', 'film', 0, 0, FALSE), ('travel', 'travel', 0, 0, FALSE),
                 ('hidden', 'hidden', 0, 0, TRUE), ('detached', 'detached', 0, 0, FALSE);
             INSERT INTO photo_tags (id, tag_id, photo_id) VALUES
                 ('attached-film', 'film', 'tagged'),
                 ('attached-travel', 'travel', 'tagged'),
                 ('attached-hidden', 'hidden', 'tagged');",
        );
    }

    fn seed_photo_grid(&self) {
        self.seed(
            "WITH RECURSIVE series(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM series WHERE n < 13)
             INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
                 SELECT n, 'Photo ' || n, n || '.jpg', 'JPEG', n, n FROM series;
             INSERT INTO tags (id, name, created_at, updated_at, deleted) VALUES
                 ('a', 'Canadian Rockies in winter', 0, 0, FALSE),
                 ('b', 'Black and white photography', 0, 0, FALSE);
             INSERT INTO photo_tags (id, tag_id, photo_id) VALUES
                 ('10a', 'a', '10'), ('10b', 'b', '10'), ('4a', 'a', '4'), ('4b', 'b', '4');",
        );
    }

    fn run_isolated(&self, test: &str, step: &str, endpoint: Option<&str>) {
        self.run_isolated_with_storage(test, step, endpoint.map(|url| (url, TEST_BUCKET)));
    }

    fn run_isolated_with_storage(&self, test: &str, step: &str, storage: Option<(&str, &str)>) {
        let home = self.dir.path().canonicalize().unwrap();
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .env_clear()
            .current_dir(&home)
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .env("DESKTOP_TEST_PHOTO_CATALOG", &self.db_url)
            .env("AWS_EC2_METADATA_DISABLED", "true")
            .env("AWS_MAX_ATTEMPTS", "1")
            .env("DESKTOP_TEST_PHOTO_STEP", step);
        if let Some((endpoint, bucket)) = storage {
            command
                .env("AWS_ENDPOINT_URL", endpoint)
                .env("AWS_ENDPOINT_URL_S3", endpoint)
                .env("AWS_BUCKET_NAME", bucket)
                .env("AWS_REGION", "us-east-1")
                .env("AWS_ACCESS_KEY_ID", "fixture")
                .env("AWS_SECRET_ACCESS_KEY", "fixture");
        }
        let output = command
            .args(["--exact", test, "--include-ignored", "--nocapture"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{test} failed in the isolated app:\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn only_photo(&self) -> (String, String, String) {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(only_photo(&self.db_url))
    }
}

async fn only_photo(db_url: &str) -> (String, String, String) {
    let pool = SqlitePool::connect(db_url).await.unwrap();
    let rows = sqlx::query_as("SELECT id, title, filename FROM photos")
        .fetch_all(&pool)
        .await
        .unwrap();
    let [photo] = rows.try_into().expect("expected exactly one catalog photo");
    photo
}

#[gpui_kit::test]
async fn suggest_an_existing_tag(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed(
        "INSERT INTO tags (id, name, created_at, updated_at, deleted) VALUES
         ('film', 'film', 0, 0, FALSE), ('flowers', 'flowers', 0, 0, FALSE),
         ('fallen', 'fallen', 0, 0, TRUE), ('travel', 'travel', 0, 0, FALSE)",
    );
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.click("new-photo", cx);
        window.click("photo-upload-tags", cx);
        window.input("FL", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("tag-option-film")
                .is_some_and(|item| item.visible())
        );
        assert!(window.try_find("tag-option-fallen").is_none());
        assert!(window.try_find("tag-option-travel").is_none());
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_draft_tags(window, &["film"]);
        assert!(window.find("remove-tag-film").visible());
        assert_eq!(window.find("photo-upload-tags").value(), Some(""));
        window.input("fl", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("tag-option-film").is_none());
        window.click("tag-option-flowers", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_draft_tags(window, &["film", "flowers"]);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn create_a_tag_without_submitting_the_form(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = open_photos(&catalog.db_url, cx).await;
    let mut version = catalog.observe_data_version();
    let before = version();
    cx.update_window(handle, |_, window, cx| {
        window.click("new-photo", cx);
        window.click("photo-upload-tags", cx);
        window.input(" Film ", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("photo-upload-tags").value(), Some(""));
        assert_eq!(window.find("catalog-tag").value(), Some("film"));
        assert!(window.try_find("photo-error").is_none());
        window.click("cancel-upload", cx);
        window.click("new-photo", cx);
        assert!(window.try_find("catalog-tag").is_none());
    })
    .unwrap();
    assert_eq!(version(), before);
}

#[gpui_kit::test]
async fn paste_and_remove_multiple_tags(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.click("new-photo", cx);
        window.click("photo-upload-tags", cx);
        window.input("film", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(
            " Film, mexico, , MEXICO, street ".into(),
        ));
        window.press("cmd-v", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_draft_tags(window, &["film", "mexico", "street"]);
        assert_eq!(
            window.find("remove-tag-street").label(),
            Some("Remove street")
        );
        window.click("remove-tag-street", cx);
        assert_draft_tags(window, &["film", "mexico"]);
        window.press("backspace", cx);
        assert_draft_tags(window, &["film"]);
        window.click("remove-tag-film", cx);
        assert_draft_tags(window, &[]);
        window.input("again", cx);
        assert_eq!(window.find("photo-upload-tags").value(), Some("again"));
    })
    .unwrap();
}

fn assert_draft_tags(window: &Window, expected: &[&str]) {
    let tags = window.find_all("catalog-tag");
    assert_eq!(
        tags.iter()
            .map(|tag| tag.value().unwrap())
            .collect::<Vec<_>>(),
        expected
    );
}

#[gpui_kit::test]
async fn selected_tags_stay_below_the_input_without_shifting_the_form(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = open_photos(&catalog.db_url, cx).await;
    click(handle, cx, "new-photo");
    cx.update_window(handle, |_, window, cx| {
        window.click("photo-upload-tags", cx);
        let positions = |window: &Window| {
            ["photo-upload-tags", "photo-upload-recipe", "cancel-upload"]
                .map(|id| window.find(id).bounds().top())
        };
        let empty = positions(window);
        for tag in ["japan", "portfolio"] {
            window.input(tag, cx);
            window.press("enter", cx);
            assert_eq!(positions(window), empty);
            let input = window.find("photo-upload-tags").bounds();
            let remove = window.find(format!("remove-tag-{tag}")).bounds();
            assert!(remove.top() >= input.bottom() + px(8.));
            assert!(remove.bottom() < window.find("photo-upload-recipe").bounds().top());
        }
        window.click("remove-tag-japan", cx);
        window.click("remove-tag-portfolio", cx);
        assert_eq!(positions(window), empty);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn paste_and_remove_multiple_tags_in_a_narrow_window(cx: &mut TestAppContext) {
    const LONG: &str = "blackandwhitephotographyinthecanadianrockiesinwinteronmediumformatfilm";
    let catalog = Catalog::new();
    catalog
        .seed("INSERT INTO tags (id, name, created_at, updated_at) VALUES ('film', 'film', 0, 0)");
    let handle = open_photos_in(&catalog.db_url, "es-MX", cx).await;
    cx.simulate_window_resize(handle, size(px(620.), px(620.)));
    click(handle, cx, "new-photo");
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        cx.update_window(handle, |_, window, cx| {
            Theme::change(mode, Some(window), cx);
            window.render_frame(cx);
            window.click("photo-upload-tags", cx);
            window.input("flm", cx);
        })
        .unwrap();
        cx.wait_for(handle, Duration::from_secs(2), |window, _| {
            window
                .try_find("tag-option-film")
                .is_some_and(|item| item.visible())
        })
        .await;
        cx.update_window(handle, |_, window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(format!("mexico,{LONG}")));
            window.press("cmd-v", cx);
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let input = window.find("photo-upload-tags");
            assert_eq!(input.label(), Some("Etiquetas"));
            assert_eq!(window.find("remove-tag-film").label(), Some("Quitar film"));
            assert_draft_tags(window, &["film", "mexico", LONG]);
            let tags = window.find_all("catalog-tag");
            let long = tags[2].bounds();
            assert!(long.top() > tags[0].bounds().bottom());
            assert!(tags[0].bounds().top() >= input.bounds().bottom() + px(8.));
            assert!(long.bottom() < window.find("photo-upload-recipe").bounds().top());
            let remove = window.find(format!("remove-tag-{LONG}")).bounds();
            assert!(remove.left() >= long.right() && remove.right() <= input.bounds().right());
            window.press("backspace", cx);
            window.click("remove-tag-mexico", cx);
            window.click("remove-tag-film", cx);
            assert_draft_tags(window, &[]);
        })
        .unwrap();
    }
}

#[gpui_kit::test]
async fn change_appearance_during_a_draft_upload(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    let before = catalog.only_photo();
    let handle = open_photos(&catalog.db_url, cx).await;
    click(handle, cx, "new-photo");
    let fields = [
        ("photo-upload-title", "A new photo"),
        ("photo-upload-tags", "film, travel"),
        ("photo-upload-recipe", "Classic"),
    ];
    let focus = cx
        .update_window(handle, |_, window, cx| {
            for (id, value) in fields {
                window.click(id, cx);
                window.input(value, cx);
            }
            window.focused(cx).unwrap()
        })
        .unwrap();

    appearance::check_both_appearances(handle, cx, |window, _| {
        assert!(focus.is_focused(window));
        assert_eq!(
            window.find("photo-upload-title").value(),
            Some("A new photo")
        );
        assert_draft_tags(window, &["film", "travel"]);
        assert_eq!(window.find("photo-upload-tags").value(), Some(""));
        assert_eq!(window.find("photo-upload-recipe").value(), Some("Classic"));
    });
    assert_eq!(catalog.only_photo(), before);
}

#[gpui_kit::test]
async fn photo_draft_fields_show_the_full_focus_ring(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = open_photos(&catalog.db_url, cx).await;
    click(handle, cx, "new-photo");
    for width in [1032., 620.] {
        cx.simulate_window_resize(handle, size(px(width), px(620.)));
        cx.update_window(handle, |_, window, cx| {
            for id in [
                "photo-upload-title",
                "photo-upload-tags",
                "photo-upload-recipe",
            ] {
                window.click(id, cx);
                let ring = window
                    .find(id)
                    .bounds()
                    .extend(gpui_kit::Edges::all(px(3.)))
                    .scale(window.scale_factor());
                let visible = window
                    .painted_quads()
                    .iter()
                    .filter(|quad| quad.bounds == ring)
                    .map(|quad| ring.intersect(&quad.content_mask.bounds))
                    .reduce(|a, b| a.union(&b))
                    .expect("focused field should paint a ring outside its border");
                assert_eq!(visible, ring, "{id}");
            }
        })
        .unwrap();
    }
}

#[gpui_kit::test]
async fn new_photo_fields_and_actions_share_one_column(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = open_photos(&catalog.db_url, cx).await;
    click(handle, cx, "new-photo");
    for (width, height) in [(820., 620.), (620., 440.)] {
        cx.simulate_window_resize(handle, size(px(width), px(height)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let title = window.find("photo-upload-title").bounds();
            let tags = window.find("photo-upload-tags").bounds();
            let recipe = window.find("photo-upload-recipe").bounds();
            let cancel = window.find("cancel-upload").bounds();
            let choose = window.find("choose-photo-source").bounds();
            assert!(title.bottom() < tags.top() && tags.bottom() < recipe.top());
            assert_eq!(title.left(), recipe.left());
            assert_eq!(tags.right(), recipe.right());
            assert!(choose.top() > recipe.bottom());
            assert_eq!(choose.right(), recipe.right());
            assert_eq!(cancel.top(), choose.top());
            assert!(cancel.right() < choose.left());
            assert!(choose.bottom() <= px(height));
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn open_in_the_current_appearance(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    cx.update(init);
    cx.open_window(size(px(820.), px(620.)), |window, cx| {
        appearance::set_opposite_theme(window, cx);
        let view = catalog_view(catalog.db_url, "en", window, cx);
        assert_eq!(cx.theme().mode, ThemeMode::from(window.appearance()));
        Root::new(view, window, cx)
    });
}

#[gpui_kit::test]
async fn navigate_between_collections_and_photos(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = open_catalog(&catalog.db_url, "en", cx).await;
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(window.find("heading").value(), Some("Photo Collections"));
        assert!(window.try_find("collection-street").is_some());
        assert_destinations(window, cx, "Collections");
        click_destination(window, "Photos", cx);
    })
    .unwrap();
    wait_for(handle, cx, "new-photo").await;
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(window.find("heading").value(), Some("Photos"));
        assert_destinations(window, cx, "Photos");
        assert!(window.try_find("collection-street").is_none());
        click_destination(window, "Collections", cx);
        assert_eq!(window.find("heading").value(), Some("Photo Collections"));
        assert!(window.try_find("collection-street").is_some());
        assert_destinations(window, cx, "Collections");
        assert!(window.try_find("new-photo").is_none());
    })
    .unwrap();
}

fn assert_destinations(window: &mut Window, cx: &gpui_kit::App, active: &str) {
    let scale = window.scale_factor();
    let quads = window.painted_quads();
    for name in ["Collections", "Photos"] {
        let item = window.within("destinations").find(destination_id(name));
        assert!(item.visible());
        let bounds = item.bounds().scale(scale);
        assert_eq!(
            quads.iter().any(|quad| {
                quad.bounds == bounds
                    && quad.background.as_solid() == Some(cx.theme().sidebar_accent)
            }),
            name == active,
            "{name} should only have the accent background when selected",
        );
    }
}

fn click_destination(window: &mut Window, name: &str, cx: &mut gpui_kit::App) {
    window
        .within("destinations")
        .click(destination_id(name), cx);
}

fn destination_id(name: &str) -> &'static str {
    match name {
        "Collections" => "0-0",
        "Photos" => "0-1",
        _ => panic!("unknown destination {name}"),
    }
}

#[gpui_kit::test]
async fn switch_appearance_while_browsing(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    let handle = open_photos(&catalog.db_url, cx).await;
    open_photo(handle, cx, "photo-1").await;
    click(handle, cx, "toggle-sidebar");

    appearance::check_both_appearances(handle, cx, |window, cx| {
        assert_sidebar_toggle(window, "Open sidebar");
        assert_eq!(window.find("photo-id").value(), Some("photo-1"));
        let button = window
            .find("replace-photo")
            .bounds()
            .scale(window.scale_factor());
        assert!(window.painted_quads().iter().any(|quad| {
            quad.bounds == button && quad.background.as_solid() == Some(cx.theme().primary)
        }));
    });
}

#[gpui_kit::test]
async fn toggle_the_sidebar_without_leaving_the_current_view(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    let handle = open_photos(&catalog.db_url, cx).await;
    open_photo(handle, cx, "photo-1").await;
    cx.update_window(handle, |_, window, cx| {
        assert_sidebar_toggle(window, "Close sidebar");
        let toggle = window.within("title-bar").find("toggle-sidebar").bounds();
        let back = window.within("title-bar").find("back-to-photos").bounds();
        let title = window.within("title-bar").find("window-title").bounds();
        assert!(toggle.right() <= back.left() && back.right() < title.left());
        assert_eq!(title.left(), window.find("photo-title").bounds().left());
        window.press("cmd-b", cx);
        assert_sidebar_toggle(window, "Open sidebar");
        assert!(window.try_find("0-1").is_none());
        assert!(window.find("window-title").bounds().left() < title.left());
        assert_eq!(window.find("photo-id").value(), Some("photo-1"));
        window.press("cmd-b", cx);
        assert_sidebar_toggle(window, "Close sidebar");
        assert_eq!(window.find("photo-id").value(), Some("photo-1"));
        window.click("toggle-sidebar", cx);
        assert_sidebar_toggle(window, "Open sidebar");
        assert_eq!(window.find("photo-id").value(), Some("photo-1"));
        window.click("toggle-sidebar", cx);
        assert_sidebar_toggle(window, "Close sidebar");
        assert_eq!(window.find("photo-id").value(), Some("photo-1"));
        window.click("replace-photo", cx);
        window.click("photo-upload-recipe", cx);
        window.input("Keep this draft", cx);
        window.press("cmd-b", cx);
        assert_sidebar_toggle(window, "Open sidebar");
        assert_eq!(
            window.find("photo-upload-recipe").value(),
            Some("Keep this draft")
        );
        window.click("toggle-sidebar", cx);
        assert_sidebar_toggle(window, "Close sidebar");
        assert_eq!(
            window.find("photo-upload-recipe").value(),
            Some("Keep this draft")
        );
        assert_eq!(window.find("heading").value(), Some("Photos"));
        window.click("cancel-upload", cx);
    })
    .unwrap();
    wait_for(handle, cx, "photo-title").await;
    cx.update_window(handle, |_, window, cx| {
        window.press("cmd-b", cx);
        assert_sidebar_toggle(window, "Open sidebar");
    })
    .unwrap();
}

fn assert_sidebar_toggle(window: &Window, label: &str) {
    let toggle = window
        .try_find("toggle-sidebar")
        .expect("the sidebar needs a visible toggle");
    assert!(toggle.visible());
    assert_eq!(toggle.label(), Some(label));
}

const SIDEBAR_CLOSE_SVG: &str = "panel-left-close.svg";
const SIDEBAR_OPEN_SVG: &str = "panel-left-open.svg";
const BACK_SVG: &str = "arrow-left.svg";

#[test]
fn toggle_the_sidebar_without_leaving_the_current_view_renders_the_supplied_icons() {
    let catalog = Catalog::new();
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app();
    let [close, open] = recorder.reference_icons(
        &mut cx,
        [
            (
                SIDEBAR_CLOSE_SVG,
                include_bytes!("../assets/icons/panel-left-close.svg"),
            ),
            (
                SIDEBAR_OPEN_SVG,
                include_bytes!("../assets/icons/panel-left-open.svg"),
            ),
        ],
    );
    assert_ne!(close, open, "the supplied SVGs must paint distinct tiles");

    let catalog_window = cx
        .open_window(size(px(820.), px(620.)), |window, cx| {
            let view = catalog_view(catalog.db_url.clone(), "en", window, cx);
            cx.new(|cx| Root::new(view, window, cx))
        })
        .unwrap();
    cx.update_window(catalog_window.into(), |_, window, cx| {
        window.render_frame(cx);
        let check = |window: &mut Window, label, file, expected| {
            assert_sidebar_toggle(window, label);
            let bounds = window.within("title-bar").find("toggle-sidebar").bounds();
            assert_eq!(
                recorder.painted_tile(window, bounds),
                expected,
                "title-bar toggle labeled {label:?} must paint {file}"
            );
        };

        check(window, "Close sidebar", SIDEBAR_CLOSE_SVG, close);
        window.press("cmd-b", cx);
        check(window, "Open sidebar", SIDEBAR_OPEN_SVG, open);
        window.press("cmd-b", cx);
        check(window, "Close sidebar", SIDEBAR_CLOSE_SVG, close);
        window.click("toggle-sidebar", cx);
        check(window, "Open sidebar", SIDEBAR_OPEN_SVG, open);
        window.click("toggle-sidebar", cx);
        check(window, "Close sidebar", SIDEBAR_CLOSE_SVG, close);
    })
    .unwrap();
}

#[test]
fn delete_only_from_the_appropriate_menu_collection_icons_and_divider() {
    let catalog = Catalog::new();
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app();
    let [pencil, house, trash] = recorder.reference_icons(
        &mut cx,
        [
            ("pencil.svg", include_bytes!("../assets/icons/pencil.svg")),
            ("house.svg", include_bytes!("../assets/icons/house.svg")),
            ("trash.svg", include_bytes!("../assets/icons/trash.svg")),
        ],
    );
    let handle = open_recorded_catalog(&catalog.db_url, &mut cx);
    cx.update_window(handle, |_, window, cx| {
        window.right_click("collection-street", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for (index, label, expected) in [
            (0usize, "Set as landing collection", house),
            (2, "Edit", pencil),
            (4, "Delete", trash),
        ] {
            let item = window.within("popup-menu").find(index);
            assert_eq!(item.label(), Some(label));
            assert_eq!(
                recorder.painted_svg_path(window, item.bounds()),
                recorder.svg_path(expected),
                "{label}"
            );
        }
        for index in [1usize, 3] {
            let divider = window.within("popup-menu").find(index);
            assert_eq!(divider.label(), None);
            assert!(divider.visible());
        }
    })
    .unwrap();
}

fn open_recorded_catalog(db_url: &str, cx: &mut HeadlessAppContext) -> AnyWindowHandle {
    if env::var_os("AWS_BUCKET_NAME").is_some() {
        cx.allow_parking();
    }
    let handle = cx
        .open_window(size(px(820.), px(620.)), |window, cx| {
            let view = catalog_view(db_url.to_owned(), "en", window, cx);
            cx.new(|cx| Root::new(view, window, cx))
        })
        .unwrap()
        .into();
    wait_for_recorded(cx, handle, "the collection list", |window| {
        window.try_find("add-collection").is_some()
    });
    handle
}

fn open_recorded_photos(db_url: &str, cx: &mut HeadlessAppContext) -> AnyWindowHandle {
    let handle = open_recorded_catalog(db_url, cx);
    cx.update_window(handle, |_, window, cx| {
        click_destination(window, "Photos", cx);
    })
    .unwrap();
    wait_for_recorded(cx, handle, "the photo list", |window| {
        window.try_find("new-photo").is_some()
    });
    handle
}

fn wait_for_recorded(
    cx: &mut HeadlessAppContext,
    handle: AnyWindowHandle,
    description: &str,
    mut ready: impl FnMut(&mut Window) -> bool,
) {
    let interval = Duration::from_millis(10);
    let timer = cx.background_executor().clone();
    cx.foreground_executor().clone().block_test(async {
        for _ in 0..(Duration::from_secs(10).as_millis() / interval.as_millis()) {
            let ready = cx
                .update_window(handle, |_, window, cx| {
                    window.render_frame(cx);
                    ready(window)
                })
                .unwrap();
            if ready {
                return;
            }
            timer.timer(interval).await;
        }
        panic!("timed out waiting for {description}");
    });
}

fn catalog_with_shared_film_tag() -> Catalog {
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed("UPDATE collections SET source_tag = 'film' WHERE slug = 'street'");
    catalog
}

fn check_compact_film_tag(
    recorder: &SceneRecorder,
    container: &'static str,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        Theme::change(mode, Some(window), cx);
        window.render_frame(cx);
        let row = window.within(container);
        let tags = row.find_all("catalog-tag");
        let film = tags.iter().find(|tag| tag.value() == Some("film")).unwrap();
        assert!(film.visible());
        let scale = window.scale_factor();
        let frame = film
            .bounds()
            .extend(gpui_kit::Edges {
                left: px(7.),
                right: px(7.),
                top: px(3.),
                bottom: px(3.),
            })
            .scale(scale);
        let quads = window.painted_quads();
        let border = quads
            .iter()
            .find(|quad| quad.bounds == frame && quad.border_widths.top == px(1.).scale(scale))
            .expect("expected a compact border around film");
        assert_eq!(
            border.corner_radii,
            gpui_kit::Corners::all(px(4.).scale(scale))
        );
        assert_eq!(border.border_color, cx.theme().foreground.opacity(0.15));
        let ratio = recorder.minimum_text_contrast(window, film.bounds());
        assert!(
            ratio >= 4.5,
            "film contrast {ratio}:1 in {container} ({mode:?})"
        );
    }
}

#[test]
fn recognize_the_same_tag_across_views() {
    let catalog = catalog_with_shared_film_tag();
    let recorder = SceneRecorder::default();
    let mut app = recorder.app_with_text_system(AppleTextSystem::new());
    let handle = open_recorded_photos(&catalog.db_url, &mut app);

    app.update_window(handle, |_, window, cx| {
        check_compact_film_tag(&recorder, "photo-tagged", window, cx);
        click_destination(window, "Collections", cx);
        check_compact_film_tag(&recorder, "row-street", window, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn fit_tags_in_a_narrow_card(cx: &mut TestAppContext) {
    const LONG: &str = "winterphotographyinthecanadianrockiesonblackandwhitefilm";
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed(&format!(
        "INSERT INTO tags (id, name, created_at, updated_at, deleted)
         VALUES ('long', '{LONG}', 0, 0, FALSE);
         INSERT INTO photo_tags (id, tag_id, photo_id) VALUES ('attached-long', 'long', 'tagged');"
    ));
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.simulate_window_resize(handle, size(px(620.), px(800.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let untagged = window.find("photo-untagged");
        assert!(untagged.visible());
        assert_photo_tags(window, "untagged", &[]);
        assert_photo_tags(window, "tagged", &["film", "travel", LONG]);
        let card = window.find("photo-tagged").bounds();
        assert!(card.top() > untagged.bounds().bottom());
        let row = window.within("photo-tagged");
        let filename = row.find("photo-filename").bounds();
        assert!(row.find("photo-card-title").bounds().bottom() <= filename.top());
        let tags = row.find_all("catalog-tag");
        for tag in &tags {
            let bounds = tag.bounds();
            assert!(
                bounds.left() > card.left() && bounds.right() < card.right(),
                "{bounds:?} must fit within {card:?}"
            );
            assert!(bounds.top() > filename.bottom() && bounds.bottom() < card.bottom());
        }
        let long = tags[2].bounds();
        assert!(long.top() > tags[1].bounds().bottom());
        assert!(long.size.height > tags[0].bounds().size.height);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn keep_the_containing_control_usable(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    let handle = open_photos(&catalog.db_url, cx).await;
    let opened_photo_id = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, _| {
            window.find("photo-id").value().unwrap().to_owned()
        })
        .unwrap()
    };

    open_photo(handle, cx, "tagged").await;
    let card_photo_id = opened_photo_id(cx);
    assert_eq!(card_photo_id, "tagged");
    click(handle, cx, "back-to-photos");

    cx.update_window(handle, |_, window, cx| {
        let card = window.find("photo-tagged").bounds();
        let tags = window.within("photo-tagged").find_all("catalog-tag");
        window.click_at("photo-tagged", tags[0].bounds().center() - card.origin, cx);
    })
    .unwrap();
    wait_for(handle, cx, "photo-id").await;
    assert_eq!(opened_photo_id(cx), card_photo_id);
}

#[gpui_kit::test]
async fn default_window_fits_three_photo_columns_with_symmetric_margins(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_photo_grid();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.update_window(handle, |_, window, _| {
        assert_sidebar_toggle(window, "Close sidebar");
        let pane = window.find("photos-content").bounds();
        let first = window.find("photo-13").bounds();
        let third = window.find("photo-11").bounds();
        let fourth = window.find("photo-10").bounds();
        assert_eq!(first.top(), third.top());
        assert!(fourth.top() > first.bottom());
        assert_eq!(first.left(), pane.left());
        assert_eq!(third.right(), pane.right());
        assert_eq!(window.viewport_size().width - third.right(), px(20.));
    })
    .unwrap();
}

#[gpui_kit::test]
async fn fit_more_photos_into_a_wider_window(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed_legacy_photo();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.simulate_window_resize(handle, size(px(820.), px(620.)));
    let (width, boundary) = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let first = window.find("photo-untagged").bounds();
            let second = window.find("photo-tagged").bounds();
            let third = window.find("photo-photo-1").bounds();
            assert_eq!(first.top(), second.top());
            assert!(first.right() < second.left());
            assert_eq!(first.size.width, second.size.width);
            assert_eq!(first.left(), third.left());
            assert!(third.top() > first.bottom());
            let gap = second.left() - first.right();
            let chrome = px(820.) - window.find("photos-content").bounds().size.width;
            (first.size.width, chrome + first.size.width * 3. + gap * 2.)
        })
        .unwrap();

    for (window_width, columns) in [
        (boundary - px(1.), 2),
        (boundary, 3),
        (boundary + px(1.), 3),
        (boundary - px(1.), 2),
        (px(620.), 1),
    ] {
        cx.simulate_window_resize(handle, size(window_width, px(900.)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let pane = window.find("photos-content").bounds();
            let cards = ["photo-untagged", "photo-tagged", "photo-photo-1"]
                .map(|id| window.find(id).bounds());
            for (index, card) in cards.iter().enumerate() {
                assert_eq!(card.size.width, width);
                assert!(card.right() <= pane.right());
                assert_eq!(card.top() == cards[0].top(), index < columns, "{pane:?}");
            }
        })
        .unwrap();
    }
}

#[gpui_kit::test]
async fn reflow_when_the_sidebar_changes(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_photo_grid();
    let handle = open_photos(&catalog.db_url, cx).await;
    let check = |window: &Window, columns: usize| {
        assert_eq!(window.find("heading").value(), Some("Photos"));
        let first = window.find("photo-13").bounds();
        let last = window.find(format!("photo-{}", 14 - columns)).bounds();
        let next = window.find(format!("photo-{}", 13 - columns)).bounds();
        assert_eq!(last.top(), first.top());
        assert!(last.right() <= window.find("photos-content").bounds().right());
        assert!(next.top() > first.bottom());
        assert_eq!(next.left(), first.left());
    };
    for collapsed in [false, true] {
        for (width, height, columns) in [(620., 440., 1), (1500., 900., 4), (620., 440., 1)] {
            cx.simulate_window_resize(handle, size(px(width), px(height)));
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                check(window, columns + usize::from(collapsed));
            })
            .unwrap();
        }
        click(handle, cx, "toggle-sidebar");
    }
    cx.update_window(handle, |_, window, cx| {
        check(window, 1);
        window.press("cmd-b", cx);
        check(window, 2);
        window.press("cmd-b", cx);
        check(window, 1);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn keep_every_photo_reachable_after_reflow(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_photo_grid();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.simulate_window_resize(handle, size(px(820.), px(620.)));
    let scroll = |window: &mut Window, cx: &mut gpui_kit::App, dy| {
        window.scroll("photos-content", ScrollDelta::Pixels(point(px(0.), dy)), cx);
    };
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("photo-1").is_none());
        for _ in 0..3 {
            scroll(window, cx, px(-200.));
        }
        assert!(window.find("photo-9").visible());
    })
    .unwrap();

    cx.simulate_window_resize(handle, size(px(1100.), px(620.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !window
                .try_find("photo-13")
                .is_some_and(|card| card.visible()),
            "reflow jumped back to the start of the catalog"
        );
        assert!(window.find("photo-9").visible());
        scroll(window, cx, px(1000.));

        let mut titles = Vec::new();
        for first in [13, 10, 7, 4] {
            let row =
                [first, first - 1, first - 2].map(|id| window.find(format!("photo-{id}")).bounds());
            let next = window.find(format!("photo-{}", first - 3)).bounds();
            titles.extend(photo_titles_in_row(window, row[0].top()..next.top()));
            assert!(row.windows(2).all(|pair| pair[0].right() < pair[1].left()));
            assert!(
                row.iter()
                    .all(|card| card.top() == row[0].top() && card.bottom() < next.top())
            );
            assert_eq!(next.left(), row[0].left());
            if first == 10 {
                let tags = window.within("photo-10").find_all("catalog-tag");
                assert!(tags[0].bounds().bottom() < tags[1].bounds().top());
            }
            scroll(window, cx, row[0].top() - next.top());
        }
        let last = window.find("photo-1");
        assert!(last.visible());
        titles.extend(photo_titles_in_row(window, last.bounds().top()..));
        let expected = (1..=13)
            .rev()
            .map(|id| format!("Photo {id}"))
            .collect::<Vec<_>>();
        assert_eq!(titles, expected);
    })
    .unwrap();
    open_photo(handle, cx, "1").await;
    cx.update_window(handle, |_, window, _| {
        assert_eq!(window.find("photo-id").value(), Some("1"));
    })
    .unwrap();
}

fn photo_titles_in_row(window: &Window, row: impl RangeBounds<Pixels>) -> Vec<String> {
    let title = "photo-card-title".into();
    texts(window)
        .into_iter()
        .filter(|text| text.path().contains(&title) && row.contains(&text.bounds().top()))
        .map(|text| text.text().to_owned())
        .collect()
}

#[gpui_kit::test]
async fn handle_small_result_sets_empty_catalog(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = open_photos(&catalog.db_url, cx).await;
    resize_small_catalog(handle, cx, |window| {
        let pane = window.find("photos-content").bounds();
        let button = window.find("new-photo");
        let message = texts(window)
            .into_iter()
            .find(|text| text.text() == "No photos in this catalog.")
            .expect("empty catalog message");
        assert!(button.visible());
        assert!(message.visible());
        for bounds in [button.bounds(), message.bounds()] {
            assert!(
                bounds.left() >= pane.left() && bounds.right() <= pane.right(),
                "{bounds:?} outside {pane:?}"
            );
        }
    });
}

#[gpui_kit::test]
async fn handle_small_result_sets_partial_row(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    let handle = open_photos(&catalog.db_url, cx).await;
    resize_small_catalog(handle, cx, |window| {
        let pane = window.find("photos-content").bounds();
        let card = window.find("photo-photo-1");
        assert!(card.visible());
        assert_eq!(card.bounds().left(), pane.left());
        assert!(card.bounds().right() <= pane.right());
    });
    open_photo(handle, cx, "photo-1").await;
}

fn resize_small_catalog(handle: AnyWindowHandle, cx: &mut TestAppContext, check: impl Fn(&Window)) {
    for width in [620., 1440., 620.] {
        cx.simulate_window_resize(handle, size(px(width), px(440.)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            check(window);
        })
        .unwrap();
    }
}

fn catalog_with_photo_sections() -> Catalog {
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed_legacy_photo();
    catalog.seed(
        "UPDATE collections SET source_tag = 'travel' WHERE slug = 'street';
         INSERT INTO photo_tags (id, tag_id, photo_id) VALUES ('older', 'travel', 'photo-1');
         INSERT INTO photos (id, title, filename, filetype, created_at, updated_at, deleted)
         VALUES ('gone', 'Deleted', 'gone.jpg', 'JPEG', 3, 3, TRUE);",
    );
    catalog
}

#[gpui_kit::test]
async fn find_a_photo_by_any_supported_field_offline(cx: &mut TestAppContext) {
    const TEST: &str = "find_a_photo_by_any_supported_field_offline";
    let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") else {
        let catalog = catalog_with_photo_sections();
        catalog.seed(
            "UPDATE photos SET title = 'Harbor lights', filename = 'DSC_492.jpg',
                 description = 'At midnight' WHERE id = 'tagged';
             UPDATE collections SET title = 'Analog' WHERE slug = 'film';",
        );
        catalog.run_isolated(TEST, "offline", None);
        return;
    };
    assert!(env::var_os("AWS_BUCKET_NAME").is_none());
    let handle = open_photos(&db_url, cx).await;
    cx.update_window(handle, |_, window, cx| window.press("cmd-f", cx))
        .unwrap();
    for (query, title) in [
        ("HBLT", "Harbor lights"),
        ("d492", "Harbor lights"),
        ("photo-1", "An older photo"),
        ("mdnght", "Harbor lights"),
        ("flm", "Harbor lights"),
        ("anlg", "Harbor lights"),
        ("old", "An older photo"),
    ] {
        cx.update_window(handle, |_, window, cx| {
            window.press("cmd-a", cx);
            window.input(query, cx);
            assert_eq!(window.find("photo-search").value(), Some(query));
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let results = window.find_all("photo-card-title");
            assert_eq!(results.len(), 1, "query: {query}");
            assert_eq!(results[0].value(), Some(title), "query: {query}");
        })
        .unwrap();
    }
    cx.update_window(handle, |_, window, cx| {
        window.press("cmd-a", cx);
        window.press("backspace", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find_all("photo-card-title").len(), 3);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn find_a_photo_by_any_supported_field_offline_no_results(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos_in(&catalog.db_url, "es-MX", cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.click("toggle-photo-search", cx);
        window.input("zzz", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        for layout in ["all-photos", "by-collection"] {
            window.click(layout, cx);
            assert!(window.find_all("photo-card-title").is_empty());
            assert!(window.find_all("section-title").is_empty());
            assert!(
                texts(window)
                    .iter()
                    .any(|text| text.text() == "No se encontraron fotos.")
            );
        }
        window.click("toggle-photo-search", cx);
        assert_eq!(
            window.within("group-street").find("section-count").value(),
            Some("2")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
async fn delete_only_from_the_appropriate_menu_photo_keyboard_access(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    let handle = open_photos(&catalog.db_url, cx).await;
    open_photo(handle, cx, "photo-1").await;
    cx.update_window(handle, |_, window, cx| {
        for _ in 0..12 {
            window.press("tab", cx);
            if window.find("photo-actions").focused() == Some(true) {
                break;
            }
        }
        assert_eq!(window.find("photo-actions").focused(), Some(true));
        window.press("enter", cx);
        assert!(window.try_find("popup-menu").is_some());
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
}

#[gpui_kit::test]
async fn protect_the_homepage_when_deleting_the_last_landscape(cx: &mut TestAppContext) {
    let catalog = catalog_with_landing_landscape();
    let handle = open_photos(&catalog.db_url, cx).await;
    open_photo(handle, cx, "photo-1").await;
    let prompts = cx.clone();
    for answer in ["Cancel", "Continue"] {
        choose_archive_photo(handle, cx, "Archive");
        cx.simulate_prompt_answer("Archive");
        cx.wait_for(handle, Duration::from_secs(5), |window, _| {
            assert!(
                window.try_find("photo-error").is_none(),
                "expected homepage warning"
            );
            prompts.has_pending_prompt()
        })
        .await;
        assert_eq!(
            cx.pending_prompt().unwrap().0,
            "The homepage will have no landscape photos."
        );
        assert_eq!(
            public_collection_titles(&catalog.db_url, "photo-1"),
            ["Portfolio"]
        );
        cx.simulate_prompt_answer(answer);
        cx.run_until_parked();
        if answer == "Cancel" {
            wait_for(handle, cx, "photo-actions").await;
            cx.update_window(handle, |_, window, _| {
                assert_eq!(window.find("photo-id").value(), Some("photo-1"));
                assert_ne!(window.find("back-to-photos").disabled(), Some(true));
            })
            .unwrap();
            assert_eq!(
                public_collection_titles(&catalog.db_url, "photo-1"),
                ["Portfolio"]
            );
        }
    }
    wait_for(handle, cx, "new-photo").await;
    assert!(public_collection_titles(&catalog.db_url, "photo-1").is_empty());
    assert_eq!(catalog.only_photo().1, "An older photo");
}

#[gpui_kit::test]
async fn cancel_or_recover_from_failure_when_deleting_a_photo(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    catalog.seed(
        "CREATE TRIGGER block_deletion BEFORE UPDATE OF deleted ON photos
         BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
    );
    let mut version = catalog.observe_data_version();
    let before = version();
    let handle = open_photos_in(&catalog.db_url, "es-MX", cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.click("by-collection", cx);
        window.press("cmd-f", cx);
        window.input("trvl", cx);
    })
    .unwrap();
    open_photo(handle, cx, "photo-1").await;
    for answer in ["Cancelar", "Archivar"] {
        choose_archive_photo(handle, cx, "Archivar");
        let (message, detail) = cx.pending_prompt().expect("photo confirmation");
        assert_eq!(message, "¿Archivar la foto «An older photo»?");
        assert_eq!(
            detail,
            "La foto dejará de aparecer en el catálogo y en todas las colecciones. \
             Al publicar, los enlaces anteriores a la foto abrirán Fotografía."
        );
        cx.simulate_prompt_answer(answer);
        cx.run_until_parked();
        if answer == "Archivar" {
            cx.wait_for(handle, Duration::from_secs(5), |window, _| {
                window.try_find("photo-actions").is_some()
            })
            .await;
        }
        cx.update_window(handle, |_, window, _| {
            assert_eq!(window.find("photo-id").value(), Some("photo-1"));
            let error = window.try_find("photo-error");
            if answer == "Archivar" {
                assert_eq!(
                    error.as_ref().and_then(|e| e.value()),
                    Some("No se pudo archivar la foto. Inténtalo de nuevo.")
                );
            } else {
                assert!(error.is_none());
            }
        })
        .unwrap();
        assert_eq!(version(), before);
    }
    catalog.seed("DROP TRIGGER block_deletion");
    choose_archive_photo(handle, cx, "Archivar");
    cx.simulate_prompt_answer("Archivar");
    cx.run_until_parked();
    wait_for(handle, cx, "photo-search").await;
    cx.update_window(handle, |_, window, _| {
        assert_eq!(window.find("photo-search").value(), Some("trvl"));
        assert!(window.try_find("photo-photo-1").is_none());
        assert!(window.find("toggle-group-street").visible());
    })
    .unwrap();
}

fn choose_archive_photo(handle: AnyWindowHandle, cx: &mut TestAppContext, label: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.click("photo-actions", cx);
        let mut menu = window.within("popup-menu");
        assert_eq!(menu.find(0usize).label(), Some(label));
        menu.click(0usize, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn delete_a_photo_from_details_updates_every_filtered_group(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.simulate_window_resize(handle, size(px(1032.), px(1300.)));
    cx.update_window(handle, |_, window, cx| {
        window.click("by-collection", cx);
        window.press("cmd-f", cx);
        window.input("trvl", cx);
        assert_eq!(window.find_all("photo-tagged").len(), 2);
        window.within("group-film-row-0").click("photo-tagged", cx);
    })
    .unwrap();
    wait_for(handle, cx, "photo-actions").await;
    cx.update_window(handle, |_, window, cx| {
        window.click("photo-actions", cx);
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    let (message, detail) = cx.pending_prompt().expect("photo confirmation");
    assert_eq!(message, "Archive the photo “Tagged photo”?");
    assert_eq!(
        detail,
        "Archiving removes the photo from the catalog and all collections. \
         After publication, old photo links will open Photography."
    );
    cx.simulate_prompt_answer("Archive");
    cx.wait_for(handle, Duration::from_secs(5), |window, _| {
        window.try_find("photo-search").is_some()
    })
    .await;
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(window.find("photo-search").value(), Some("trvl"));
        assert_eq!(
            window.within("group-street").find("section-count").value(),
            Some("1")
        );
        assert!(window.try_find("toggle-group-film").is_none());
        assert!(window.try_find("photo-tagged").is_none());
        assert!(window.find("photo-photo-1").visible());
        assert!(window.try_find("photo-untagged").is_none());
        window.press("escape", cx);
        window.click("all-photos", cx);
        assert_eq!(window.find_all("photo-card-title").len(), 2);
        assert!(window.try_find("photo-tagged").is_none());
    })
    .unwrap();
    assert!(public_collection_titles(&catalog.db_url, "tagged").is_empty());
    let reopened = open_photos(&catalog.db_url, cx).await;
    cx.update_window(reopened, |_, window, _| {
        assert!(window.try_find("photo-tagged").is_none());
        assert!(window.find("photo-untagged").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn filter_without_changing_the_layout(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.simulate_window_resize(handle, size(px(1032.), px(1300.)));
    cx.update_window(handle, |_, window, cx| {
        window.click("by-collection", cx);
        window.press("cmd-f", cx);
        window.input("flm", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find_all("section-title").len(), 2);
        for section in ["group-street", "group-film"] {
            assert_eq!(
                window.within(section).find("section-count").value(),
                Some("1")
            );
            assert!(
                window
                    .within(format!("{section}-row-0"))
                    .find("photo-tagged")
                    .visible()
            );
        }
        assert!(window.try_find("toggle-uncategorized").is_none());
        assert_eq!(
            window
                .find_all("photo-card-title")
                .iter()
                .map(|title| title.value().unwrap())
                .collect::<Vec<_>>(),
            ["Tagged photo", "Tagged photo"]
        );
        window.click("all-photos", cx);
        assert_eq!(window.find("photo-search").value(), Some("flm"));
        assert_eq!(window.find_all("photo-card-title").len(), 1);
        assert!(window.find("photo-tagged").visible());
        window.press("escape", cx);
        assert_eq!(window.find_all("photo-card-title").len(), 3);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn return_to_results(cx: &mut TestAppContext) {
    check_return_to_results(cx, DetailAction::View).await;
}

#[gpui_kit::test]
async fn save_and_refresh_the_catalog_preserves_scroll_in_filtered_groups(cx: &mut TestAppContext) {
    check_return_to_results(cx, DetailAction::SaveEdit).await;
}

#[gpui_kit::test]
async fn cancel_or_recover_from_failure_preserves_browsing_context_after_canceling_archive(
    cx: &mut TestAppContext,
) {
    check_return_to_results(cx, DetailAction::CancelArchive).await;
}

enum DetailAction {
    View,
    SaveEdit,
    CancelArchive,
}

async fn check_return_to_results(cx: &mut TestAppContext, action: DetailAction) {
    let catalog = Catalog::new();
    catalog.seed_photo_grid();
    catalog.seed("UPDATE photos SET title = 'Other' WHERE id = '8'");
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.simulate_window_resize(handle, size(px(820.), px(620.)));
    cx.update_window(handle, |_, window, cx| {
        window.click("by-collection", cx);
        window.press("cmd-f", cx);
        window.input("pht", cx);
    })
    .unwrap();
    let top = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            for _ in 0..3 {
                window.scroll(
                    "photos-content",
                    ScrollDelta::Pixels(point(px(0.), px(-200.))),
                    cx,
                );
            }
            let card = window.find("photo-9");
            assert!(card.visible());
            card.bounds().top()
        })
        .unwrap();
    open_photo(handle, cx, "9").await;
    match action {
        DetailAction::View => {}
        DetailAction::SaveEdit => {
            cx.update_window(handle, |_, window, cx| {
                window.click("edit-photo", cx);
                window.press("cmd-a", cx);
                window.input("Photo nine", cx);
                window.press("cmd-s", cx);
            })
            .unwrap();
            wait_for_saved_photo(handle, cx).await;
        }
        DetailAction::CancelArchive => {
            let mut version = catalog.observe_data_version();
            let before = version();
            choose_archive_photo(handle, cx, "Archive");
            assert_eq!(
                cx.pending_prompt().unwrap().0,
                "Archive the photo “Photo 9”?"
            );
            cx.simulate_prompt_answer("Cancel");
            cx.run_until_parked();
            assert_eq!(version(), before);
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("photo-id").value(), Some("9"));
                assert!(window.find("photo-actions").visible());
            })
            .unwrap();
        }
    }
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("photo-search").is_none());
        window.press("cmd-f", cx);
        assert!(window.try_find("photo-search").is_none());
        window.click("back-to-photos", cx);
        assert_eq!(window.find("photo-search").value(), Some("pht"));
        assert_eq!(window.find("by-collection").checked(), Some(true));
        assert_eq!(
            window.try_find("photo-9").map(|card| card.bounds().top()),
            Some(top),
            "Back should restore the selected card's scroll position"
        );
        if matches!(action, DetailAction::SaveEdit) {
            assert_eq!(
                window.within("photo-9").find("photo-card-title").value(),
                Some("Photo nine")
            );
        }
        assert!(window.try_find("photo-8").is_none());
        assert!(window.find("photo-7").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn open_refocus_and_close_search_with_the_icon(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos_in(&catalog.db_url, "es-MX", cx).await;
    cx.simulate_window_resize(handle, size(px(620.), px(440.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for layout in ["all-photos", "by-collection"] {
            window.click(layout, cx);
            let button = window.within("title-bar").find("toggle-photo-search");
            assert_eq!(button.label(), Some("Buscar fotos"));
            window.click("toggle-photo-search", cx);
            let field = window.within("title-bar").find("photo-search");
            assert_eq!(field.focused(), Some(true));
            assert_eq!(field.placeholder(), Some("Buscar fotos"));
            assert!(field.bounds().size.width >= px(144.));
            assert!(field.bounds().left() >= window.find("window-title").bounds().right());
            assert!(window.find("by-collection").bounds().right() <= px(620.));
            window.input("old", cx);
            assert_eq!(
                window.find("toggle-photo-search").label(),
                Some("Cerrar búsqueda")
            );
            window.click("toggle-photo-search", cx);
            assert!(window.try_find("photo-search").is_none());
        }
    })
    .unwrap();
}

#[gpui_kit::test]
async fn back_from_a_new_photo_returns_to_the_filtered_list(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.press("cmd-f", cx);
        window.input("old", cx);
        window.click("new-photo", cx);
        window.input("Discard this draft", cx);
        let back = window
            .within("title-bar")
            .try_find("back-to-photos")
            .expect("New photo should offer Back to photos");
        assert_eq!(back.label(), Some("Back to photos"));
        window.click("choose-photo-source", cx);
        assert_eq!(window.find("back-to-photos").disabled(), Some(true));
    })
    .unwrap();
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click("back-to-photos", cx);
        assert!(window.try_find("back-to-photos").is_none());
        assert_eq!(window.find("photo-search").value(), Some("old"));
        window.click("new-photo", cx);
        assert_eq!(window.find("photo-upload-title").value(), Some(""));
    })
    .unwrap();
}

#[gpui_kit::test]
async fn cmd_n_opens_a_new_photo_only_from_the_photos_list(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = open_catalog(&catalog.db_url, "en", cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.press("cmd-n", cx);
        assert!(window.try_find("photo-upload-title").is_none());
        click_destination(window, "Photos", cx);
    })
    .unwrap();
    wait_for(handle, cx, "new-photo").await;
    cx.update_window(handle, |_, window, cx| {
        for search in [false, true] {
            if search {
                window.press("cmd-f", cx);
                window.input("film", cx);
            }
            window.press("cmd-n", cx);
            assert!(window.try_find("photo-upload-title").is_some());
            window.input("Draft", cx);
            window.press("cmd-n", cx);
            assert_eq!(window.find("photo-upload-title").value(), Some("Draft"));
            window.click("cancel-upload", cx);
            assert!(window.find("new-photo").visible());
        }
    })
    .unwrap();
}

#[gpui_kit::test]
async fn open_refocus_and_close_search_with_the_keyboard(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("photo-search").is_none());
        assert_eq!(
            window.find("toggle-photo-search").label(),
            Some("Search photos")
        );
        window.press("cmd-f", cx);
        assert_eq!(window.find("photo-search").focused(), Some(true));
        assert_eq!(window.find("photo-search").bounds().size.width, px(288.));
        window.input("old", cx);
        window.press("cmd-f", cx);
        assert_eq!(window.find("photo-search").value(), Some("old"));
        window.click("by-collection", cx);
        window.press("tab", cx);
        assert_eq!(window.find("photo-search").focused(), Some(false));
        window.press("cmd-f", cx);
        let field = window.find("photo-search");
        assert_eq!(field.focused(), Some(true));
        assert_eq!(field.value(), Some("old"));
        window.press("escape", cx);
        assert!(window.try_find("photo-search").is_none());
        window.press("cmd-f", cx);
        assert_eq!(window.find("photo-search").value().unwrap_or_default(), "");
        window.click("new-photo", cx);
        window.click("photo-upload-title", cx);
        window.press("cmd-f", cx);
        assert!(window.try_find("photo-search").is_none());
        window.input("Draft", cx);
        assert_eq!(window.find("photo-upload-title").value(), Some("Draft"));
    })
    .unwrap();
}

#[test]
fn browse_all_photos() {
    let catalog = catalog_with_photo_sections();
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app();
    let [all, grouped, search] = recorder.reference_icons(
        &mut cx,
        [
            ("rows-3.svg", include_bytes!("../assets/icons/rows-3.svg")),
            (
                "layout-grid.svg",
                include_bytes!("../assets/icons/layout-grid.svg"),
            ),
            ("search.svg", include_bytes!("../assets/icons/search.svg")),
        ],
    );
    let handle = open_recorded_photos(&catalog.db_url, &mut cx);
    cx.update_window(handle, |_, window, cx| {
        for _ in 0..2 {
            for (id, expected) in [
                ("all-photos", all),
                ("by-collection", grouped),
                ("toggle-photo-search", search),
            ] {
                let control = window.within("title-bar").find(id);
                assert_eq!(recorder.painted_tile(window, control.bounds()), expected);
            }
            window.click("toggle-sidebar", cx);
        }
        window.click("by-collection", cx);
        window.within("title-bar").click("all-photos", cx);
        assert_eq!(window.find("all-photos").label(), Some("All photos"));
        assert_eq!(window.find("all-photos").checked(), Some(true));
        assert!(window.find_all("section-title").is_empty());
        assert_eq!(
            window
                .find_all("photo-card-title")
                .iter()
                .map(|title| title.value().unwrap())
                .collect::<Vec<_>>(),
            ["Untagged photo", "Tagged photo", "An older photo"]
        );
    })
    .unwrap();
}

fn assert_read_only_heading(window: &mut Window, id: &'static str) {
    let heading = window.within(id);
    assert_eq!(heading.find("section-title").role(), Some(Role::Label));
    let controls = heading
        .elements()
        .into_iter()
        .filter(|element| element.role() != Some(Role::Label))
        .map(|element| (element.role(), element.expanded().is_some()))
        .collect::<Vec<_>>();
    assert_eq!(
        controls,
        [(Some(Role::Button), true)],
        "{id} should only offer the section toggle"
    );
}

#[gpui_kit::test]
async fn browse_by_collection(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.simulate_window_resize(handle, size(px(1032.), px(1300.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let control = window
            .within("title-bar")
            .try_find("by-collection")
            .expect("missing By collection control");
        assert_eq!(control.label(), Some("By collection"));
        window.click("by-collection", cx);
        let labels = |id: &'static str| {
            window
                .find_all(id)
                .iter()
                .map(|label| label.value().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(labels("section-title"), ["Street", "Film", "Uncategorized"]);
        assert_eq!(labels("section-count"), ["2", "1", "1"]);
        assert_eq!(
            labels("photo-card-title"),
            [
                "Tagged photo",
                "An older photo",
                "Tagged photo",
                "Untagged photo"
            ]
        );
        for id in ["group-street", "group-film", "uncategorized"] {
            assert_read_only_heading(window, id);
            window.within(id).click("section-title", cx);
            assert_read_only_heading(window, id);
        }
        assert_eq!(window.find_all("collection-warning").len(), 1);
        assert_eq!(
            window
                .within("photo-untagged")
                .find("collection-warning")
                .value(),
            Some("Not in any collection")
        );
    })
    .unwrap();
    for section in ["group-street-row-0", "group-film-row-0"] {
        cx.update_window(handle, |_, window, cx| {
            window.within(section).click("photo-tagged", cx);
        })
        .unwrap();
        wait_for(handle, cx, "photo-title").await;
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(window.find("photo-id").value(), Some("tagged"));
            window.click("back-to-photos", cx);
        })
        .unwrap();
    }
}

fn assert_other_sections_unchanged(window: &mut Window) {
    for (section, photo) in [
        ("group-film", "photo-tagged"),
        ("uncategorized", "photo-untagged"),
    ] {
        assert_eq!(
            window.within(section).find("section-count").value(),
            Some("1"),
            "{section} should still have one member"
        );
        assert!(
            window
                .within(format!("{section}-row-0"))
                .find(photo)
                .visible(),
            "{photo} should remain visible in {section}"
        );
    }
}

fn assert_no_delete_on_right_click(
    handle: AnyWindowHandle,
    cx: &mut TestAppContext,
    scope: &'static str,
    target: &'static str,
) {
    cx.update_window(handle, |_, window, cx| {
        window.within(scope).right_click(target, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for action in ["Archive", "Delete"] {
            assert!(
                window.try_find_by_label(action).is_none(),
                "{scope} offers {action}"
            );
        }
        assert!(window.try_find("photo-actions").is_none());
    })
    .unwrap();
    assert!(!cx.has_pending_prompt(), "{scope} opened a confirmation");
}

#[gpui_kit::test]
async fn delete_only_from_the_appropriate_menu_excludes_the_photo_grid(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.simulate_window_resize(handle, size(px(1032.), px(1300.)));
    assert_no_delete_on_right_click(handle, cx, "all-row-0", "photo-tagged");
    click(handle, cx, "by-collection");
    assert_no_delete_on_right_click(handle, cx, "group-street-row-0", "photo-tagged");
    for section in ["group-street", "group-film", "uncategorized"] {
        assert_no_delete_on_right_click(handle, cx, section, "section-title");
    }
}

#[gpui_kit::test]
async fn only_the_collection_list_exposes_the_editor(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos(&catalog.db_url, cx).await;
    click(handle, cx, "by-collection");
    cx.update_window(handle, |_, window, cx| {
        window
            .within("group-street")
            .right_click("section-title", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find_by_label("Edit").is_none());
        assert!(window.try_find("save-collection").is_none());
        assert_read_only_heading(window, "group-street");
    })
    .unwrap();
}

#[gpui_kit::test]
async fn collapse_a_section_without_editing_it(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let mut data_version = catalog.observe_data_version();
    let before = data_version();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.simulate_window_resize(handle, size(px(1032.), px(1550.)));
    click(handle, cx, "by-collection");
    cx.update_window(handle, |_, window, cx| {
        assert_other_sections_unchanged(window);
        let toggle = window
            .try_find("toggle-group-street")
            .expect("missing section toggle");
        assert_eq!(toggle.expanded(), Some(true));
        assert_eq!(toggle.label(), Some("Collapse Street"));
        window.click("toggle-group-street", cx);
        assert_eq!(window.find("toggle-group-street").expanded(), Some(false));
        assert_eq!(
            window.find("toggle-group-street").label(),
            Some("Expand Street")
        );
        assert_other_sections_unchanged(window);
        assert!(window.try_find("photo-photo-1").is_none());
        assert_eq!(window.find_all("photo-tagged").len(), 1);
    })
    .unwrap();
    cx.simulate_window_resize(handle, size(px(620.), px(1550.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("photo-photo-1").is_none());
        assert_other_sections_unchanged(window);
        window.click("toggle-group-street", cx);
        for same_row in [false, true, false] {
            let shared = window.find_all("photo-tagged");
            assert_eq!(shared.len(), 2);
            let older = window.find("photo-photo-1").bounds();
            assert_eq!(shared[0].bounds().top() == older.top(), same_row);
            assert!(older.bottom() < shared[1].bounds().top());
            assert_eq!(window.find_all("section-count")[0].value(), Some("2"));
            assert_other_sections_unchanged(window);
            window.press("cmd-b", cx);
        }
    })
    .unwrap();
    assert_eq!(
        data_version(),
        before,
        "browsing must not modify the catalog"
    );
}

#[gpui_kit::test]
async fn restore_the_selected_mode(cx: &mut TestAppContext) {
    const TEST: &str = "restore_the_selected_mode";
    let Ok(url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") else {
        let catalog = catalog_with_photo_sections();
        for step in ["select grouped", "restore grouped", "restore all"] {
            catalog.run_isolated(TEST, step, None);
        }
        return;
    };
    cx.update(enable_preferences);
    let handle = open_photos_in(&url, "es-MX", cx).await;
    let check = |window: &Window, grouped| {
        assert_eq!(window.find("all-photos").label(), Some("Todas las fotos"));
        assert_eq!(window.find("by-collection").label(), Some("Por colección"));
        assert_eq!(window.find("by-collection").checked(), Some(grouped));
        assert_eq!(window.find("all-photos").checked(), Some(!grouped));
        assert_eq!(!window.find_all("section-title").is_empty(), grouped);
    };
    match env::var("DESKTOP_TEST_PHOTO_STEP").unwrap().as_str() {
        "select grouped" => {
            click(handle, cx, "by-collection");
            click(handle, cx, "photo-photo-1");
            wait_for(handle, cx, "photo-title").await;
            cx.update_window(handle, |_, window, cx| {
                assert!(window.try_find("by-collection").is_none());
                window.click("back-to-photos", cx);
                check(window, true);
            })
            .unwrap();
        }
        "restore grouped" => {
            cx.update_window(handle, |_, window, cx| {
                check(window, true);
                window.click("all-photos", cx);
                check(window, false);
            })
            .unwrap();
        }
        "restore all" => cx
            .update_window(handle, |_, window, _| check(window, false))
            .unwrap(),
        step => panic!("unexpected test step: {step}"),
    }
}

fn catalog_with_uncategorized_photos() -> Catalog {
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed("UPDATE collections SET source_tag = 'hidden' WHERE slug = 'film'");
    catalog
}

#[gpui_kit::test]
async fn recognize_an_uncategorized_photo_with_or_without_tags(cx: &mut TestAppContext) {
    let catalog = catalog_with_uncategorized_photos();
    for (locale, warning) in [
        ("en", "Not in any collection"),
        ("es-MX", "No está en ninguna colección"),
    ] {
        let handle = open_photos_in(&catalog.db_url, locale, cx).await;
        for id in ["tagged", "untagged"] {
            appearance::check_both_appearances(handle, cx, |window, _| {
                let card = format!("photo-{id}");
                let row = window.within(card.clone());
                let message = row
                    .try_find("collection-warning")
                    .expect("missing card warning");
                assert_eq!(message.value(), Some(warning));
                assert!(message.visible());
                assert!(window.find(card).label().unwrap().contains(warning));
            });
            open_photo(handle, cx, id).await;
            appearance::check_both_appearances(handle, cx, |window, _| {
                let message = window.find("collection-warning");
                assert_eq!(message.value(), Some(warning));
                assert!(message.visible());
                assert!(window.try_find("photo-collection").is_none());
            });
            click(handle, cx, "back-to-photos");
        }
    }
}

#[test]
fn recognize_an_uncategorized_photo_by_its_warning_icon() {
    let catalog = catalog_with_uncategorized_photos();
    let recorder = SceneRecorder::default();
    let mut app = recorder.app_with_text_system(AppleTextSystem::new());
    let handle = open_recorded_photos(&catalog.db_url, &mut app);
    let check = |app: &mut HeadlessAppContext, container: &'static str| {
        app.update_window(handle, |_, window, cx| {
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                Theme::change(mode, Some(window), cx);
                window.render_frame(cx);
                check_warning_appearance(&recorder, window, container);
            }
        })
        .unwrap();
    };
    for card in ["photo-tagged", "photo-untagged"] {
        check(&mut app, card);
        click(handle, &mut app, card);
        wait_for_recorded(&mut app, handle, "photo title", |window| {
            window.try_find("photo-title").is_some()
        });
        check(&mut app, "photos-content");
        click(handle, &mut app, "back-to-photos");
    }
}

fn check_warning_appearance(
    recorder: &SceneRecorder,
    window: &mut Window,
    container: &'static str,
) {
    let message = window.within(container).find("collection-warning");
    assert_eq!(message.value(), Some("Not in any collection"));
    let warning = message.bounds();
    assert!(recorder.minimum_text_contrast(window, warning) >= 4.5);
    let icon = gpui_kit::Bounds::new(
        warning.origin - point(px(24.), px(0.)),
        size(px(24.), warning.size.height),
    );
    assert_eq!(
        recorder.painted_svg_path(window, icon),
        IconName::TriangleAlert.path(),
        "warning icon in {container}"
    );
}

#[gpui_kit::test]
async fn recognize_an_uncategorized_photo_when_a_source_tag_returns(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed("UPDATE tags SET deleted = TRUE WHERE name = 'film'");
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .within("photo-tagged")
                .find("collection-warning")
                .visible()
        );
    })
    .unwrap();
    catalog.seed("UPDATE tags SET deleted = FALSE WHERE name = 'film'");
    open_photo(handle, cx, "tagged").await;
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("collection-warning").is_none());
        assert_eq!(window.find("photo-collection").value(), Some("Film"));
    })
    .unwrap();
    click(handle, cx, "back-to-photos");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .within("photo-tagged")
                .try_find("collection-warning")
                .is_none()
        );
        assert_photo_tags(window, "tagged", &["film", "travel"]);
    })
    .unwrap();
}

#[test]
fn delete_only_from_the_appropriate_menu_photo_detail_overflow() {
    let catalog = catalog_with_photo_sections();
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app();
    let [archive] = recorder.reference_icons(
        &mut cx,
        [("archive.svg", include_bytes!("../assets/icons/archive.svg"))],
    );
    let handle = open_recorded_photos(&catalog.db_url, &mut cx);
    click(handle, &mut cx, "photo-photo-1");
    wait_for_recorded(&mut cx, handle, "photo detail", |window| {
        window.try_find("edit-photo").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find_by_label("Archive").is_none());
        assert!(window.try_find("photo-actions").is_some());
        assert_eq!(window.find("photo-actions").label(), Some("More actions"));
        window.click("photo-actions", cx);
        let item = window.within("popup-menu").find(0usize);
        assert_eq!(item.label(), Some("Archive"));
        assert!(window.try_find_by_label("Delete").is_none());
        assert_eq!(
            recorder.painted_svg_path(window, item.bounds()),
            recorder.svg_path(archive)
        );
        window.press("escape", cx);
        window.click("edit-photo", cx);
        window.input("Unsaved title", cx);
        assert!(window.try_find("photo-actions").is_none());
    })
    .unwrap();
}

#[test]
fn enter_the_editor_from_detail_only_renders_photo_action_icons() {
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app();
    let [pencil, image_up, save, copy] = recorder.reference_icons(
        &mut cx,
        [
            ("pencil.svg", include_bytes!("../assets/icons/pencil.svg")),
            (
                "image-up.svg",
                include_bytes!("../assets/icons/image-up.svg"),
            ),
            ("save.svg", include_bytes!("../assets/icons/save.svg")),
            ("copy.svg", include_bytes!("../assets/icons/copy.svg")),
        ],
    );
    let handle = open_recorded_photos(&catalog.db_url, &mut cx);
    click(handle, &mut cx, "photo-photo-1");
    wait_for_recorded(&mut cx, handle, "photo detail", |window| {
        window.try_find("edit-photo").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        let check = |window: &Window, id: &'static str, expected| {
            assert_eq!(
                recorder.painted_svg_path(window, window.find(id).bounds()),
                recorder.svg_path(expected),
                "{id}"
            );
        };
        check(window, "edit-photo", pencil);
        check(window, "replace-photo", image_up);
        check(window, "copy-photo-id", copy);
        window.click("edit-photo", cx);
        check(window, "save-photo", save);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn enter_the_editor_from_detail_only(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    catalog.seed("UPDATE photos SET description = 'At dusk' WHERE id = 'tagged'");
    let handle = open_photos_in(&catalog.db_url, "es-MX", cx).await;
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("edit-photo").is_none());
    })
    .unwrap();
    open_photo(handle, cx, "tagged").await;
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            texts(window)
                .iter()
                .filter(|t| t.text() == "At dusk")
                .count(),
            1
        );
        assert_eq!(window.find("edit-photo").label(), Some("Editar"));
        assert!(window.find("replace-photo").visible());
        window.click("edit-photo", cx);
        assert_eq!(
            window.find("photo-edit-title").value(),
            Some("Tagged photo")
        );
        assert_eq!(
            window
                .within("photo-edit-description")
                .find("input-state")
                .value(),
            Some("At dusk")
        );
        assert_eq!(
            window
                .within("photo-edit-description")
                .find("input-state")
                .label(),
            Some("Descripción (opcional)")
        );
        assert_draft_tags(window, &["film", "travel"]);
        assert!(window.find("remove-tag-film").visible());
        assert!(window.try_find("replace-photo").is_none());
        assert!(window.try_find("photo-description").is_none());
        assert!(window.try_find("photo-upload-recipe").is_none());
        assert_eq!(window.find("photo-id").value(), Some("tagged"));
        assert_eq!(window.find("photo-filename").value(), Some("tagged.jpg"));
        assert_eq!(window.find_all("input-state").len(), 3);
        assert!(!window.within("detail-preview").elements().is_empty());
        assert_eq!(window.find("save-photo").label(), Some("Guardar"));
        assert_eq!(window.find("cancel-photo-edit").label(), Some("Cancelar"));
    })
    .unwrap();
}

#[gpui_kit::test]
async fn enter_the_editor_from_detail_only_preserves_multiline_descriptions(
    cx: &mut TestAppContext,
) {
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    catalog.seed("UPDATE photos SET description = 'Harbor\nAt dusk'");
    let handle = open_photos(&catalog.db_url, cx).await;
    open_photo(handle, cx, "photo-1").await;
    cx.update_window(handle, |_, window, cx| {
        window.click("edit-photo", cx);
        assert_eq!(
            window
                .within("photo-edit-description")
                .find("input-state")
                .value(),
            Some("Harbor\nAt dusk")
        );
        window.click("back-to-photos", cx);
    })
    .unwrap();
    assert!(!cx.has_pending_prompt());
}

#[gpui_kit::test]
async fn preview_membership_before_saving(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos(&catalog.db_url, cx).await;
    open_photo(handle, cx, "tagged").await;
    let mut version = catalog.observe_data_version();
    let before = version();
    cx.update_window(handle, |_, window, cx| {
        window.click("edit-photo", cx);
        assert_eq!(window.find_all("photo-collection").len(), 2);
        window.click("remove-tag-film", cx);
        assert_eq!(window.find_all("photo-collection").len(), 1);
        assert_eq!(window.find("photo-collection").value(), Some("Street"));
        window.click("remove-tag-travel", cx);
        assert!(window.try_find("photo-collection").is_none());
        assert_eq!(
            window.find("collection-warning").value(),
            Some("Not in any collection")
        );
        window.input("Mexico", cx);
        window.press("enter", cx);
        assert_eq!(window.find("photo-collection").value(), Some("Mexico"));
        assert!(window.try_find("collection-warning").is_none());
    })
    .unwrap();
    assert_eq!(version(), before);
}

#[gpui_kit::test]
async fn save_and_refresh_the_catalog(cx: &mut TestAppContext) {
    let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") else {
        let catalog = catalog_with_photo_sections();
        catalog.seed("UPDATE photos SET description = 'At dusk' WHERE id = 'tagged'");
        catalog.run_isolated("save_and_refresh_the_catalog", "offline", None);
        let stored: (String, Option<String>, i64) =
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let mut conn = SqliteConnection::connect(&catalog.db_url).await.unwrap();
                sqlx::query_as(
                    "SELECT title, description,
                            (SELECT COUNT(*) FROM photo_tags WHERE photo_id = photos.id)
                     FROM photos WHERE id = 'tagged'",
                )
                .fetch_one(&mut conn)
                .await
                .unwrap()
            });
        assert_eq!(stored, ("Harbor".into(), None, 0));
        return;
    };
    let handle = open_photos(&db_url, cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.click("by-collection", cx);
        window.press("cmd-f", cx);
        window.input("dusk", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window
            .within("group-street-row-0")
            .click("photo-tagged", cx);
    })
    .unwrap();
    wait_for(handle, cx, "edit-photo").await;
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(window.find("edit-photo").label(), Some("Edit"));
        window.click("edit-photo", cx);
        assert!(
            window
                .within("detail-preview")
                .find("thumbnail-unavailable")
                .visible()
        );
        assert_eq!(window.find("save-photo").label(), Some("Save"));
        assert_eq!(window.find("cancel-photo-edit").label(), Some("Cancel"));
        assert_eq!(
            window
                .within("photo-edit-description")
                .find("input-state")
                .label(),
            Some("Description (optional)")
        );
        window.press("cmd-a", cx);
        window.input("Harbor", cx);
        window.click("remove-tag-film", cx);
        window.click("remove-tag-travel", cx);
        window.click("save-photo", cx);
    })
    .unwrap();
    wait_for_saved_photo(handle, cx).await;
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(window.find("photo-title").value(), Some("Harbor"));
        assert_eq!(window.find("photo-description").value(), Some("At dusk"));
        assert!(window.find("collection-warning").visible());
        window.click("back-to-photos", cx);
        assert_eq!(window.find("photo-search").value(), Some("dusk"));
        assert_eq!(window.find("by-collection").checked(), Some(true));
        assert_eq!(window.find_all("section-title").len(), 1);
        assert_eq!(window.find("section-title").value(), Some("Uncategorized"));
        assert_eq!(window.find("section-count").value(), Some("1"));
        assert_eq!(window.find("photo-card-title").value(), Some("Harbor"));
        assert_photo_tags(window, "tagged", &[]);
        assert!(window.find("collection-warning").visible());
    })
    .unwrap();
    assert!(public_collection_titles(&db_url, "tagged").is_empty());
    open_photo(handle, cx, "tagged").await;
    cx.update_window(handle, |_, window, cx| {
        window.click("edit-photo", cx);
        window
            .within("photo-edit-description")
            .click("input-state", cx);
        window.press("cmd-a", cx);
        window.press("backspace", cx);
        window.press("cmd-s", cx);
    })
    .unwrap();
    wait_for_saved_photo(handle, cx).await;
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("photo-description").is_none());
        window.click("back-to-photos", cx);
        assert_eq!(window.find("photo-search").value(), Some("dusk"));
        assert!(window.try_find("photo-tagged").is_none());
        assert!(
            texts(window)
                .iter()
                .any(|t| t.text() == "No matching photos.")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
async fn save_and_refresh_the_catalog_updates_card_tags(cx: &mut TestAppContext) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos(&catalog.db_url, cx).await;
    cx.update_window(handle, |_, window, _| {
        assert_photo_tags(window, "tagged", &["film", "travel"]);
    })
    .unwrap();
    open_photo(handle, cx, "tagged").await;
    cx.update_window(handle, |_, window, cx| {
        window.click("edit-photo", cx);
        window.click("remove-tag-film", cx);
        window.input("night", cx);
        window.press("enter", cx);
        window.click("save-photo", cx);
    })
    .unwrap();
    wait_for_saved_photo(handle, cx).await;
    cx.update_window(handle, |_, window, cx| {
        window.click("back-to-photos", cx);
        assert_photo_tags(window, "tagged", &["night", "travel"]);
    })
    .unwrap();
}

async fn wait_for_saved_photo(handle: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.wait_for(handle, Duration::from_secs(5), |window, _| {
        assert!(window.try_find("photo-error").is_none());
        window.try_find("edit-photo").is_some()
    })
    .await;
}

#[gpui_kit::test]
async fn preserve_work_on_cancellation_or_error_at_homepage_warning(cx: &mut TestAppContext) {
    const TEST: &str = "preserve_work_on_cancellation_or_error_at_homepage_warning";
    const REVISED_TITLE: &str = "Harbor at dusk";
    let cases = [
        (
            "en",
            "The homepage will have no landscape photos.",
            "Cancel",
            "Continue",
        ),
        (
            "es-MX",
            "La página de inicio se quedará sin fotos horizontales.",
            "Cancelar",
            "Continuar",
        ),
    ];
    let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") else {
        for (locale, ..) in cases {
            let catalog = catalog_with_landing_landscape();
            Catalog::record_sm(&catalog.db_url, "tagged_Sm");
            let requests =
                run_with_storage(&catalog, TEST, locale, |_| thumbnail_fixture("tagged_Sm"));
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].method, "GET");
            assert_eq!(requests[0].key, "photo-1_Sm");
            assert!(public_collection_titles(&catalog.db_url, "photo-1").is_empty());
            assert_eq!(catalog.only_photo().1, REVISED_TITLE);
        }
        return;
    };
    let step = env::var("DESKTOP_TEST_PHOTO_STEP").unwrap();
    let (locale, warning, cancel, confirm) = cases
        .into_iter()
        .find(|(locale, ..)| *locale == step)
        .expect("expected a homepage warning locale");
    let handle = open_photos_in(&db_url, locale, cx).await;
    wait_for_photo_image(handle, cx, "photo-1", "thumbnail").await;
    open_photo(handle, cx, "photo-1").await;
    cx.update_window(handle, |_, window, cx| {
        window.click("edit-photo", cx);
        window.press("cmd-a", cx);
        window.input("Harbor", cx);
        window.click("photo-upload-tags", cx);
        window.press("backspace", cx);
        assert_draft_tags(window, &[]);
    })
    .unwrap();
    let prompts = cx.clone();
    for answer in [cancel, confirm] {
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(window.find("photo-edit-title").value(), Some("Harbor"));
            assert!(window.find("collection-warning").visible());
            if answer == confirm {
                window.click("photo-edit-title", cx);
                window.press("cmd-a", cx);
                window.input(REVISED_TITLE, cx);
                assert_eq!(window.find("photo-edit-title").value(), Some(REVISED_TITLE));
            }
            window.click("save-photo", cx);
        })
        .unwrap();
        cx.wait_for(handle, Duration::from_secs(5), |window, _| {
            assert!(
                window.try_find("photo-error").is_none(),
                "expected homepage confirmation"
            );
            prompts.has_pending_prompt()
        })
        .await;
        assert_eq!(cx.pending_prompt().expect("homepage warning").0, warning);
        let photo = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(only_photo(&db_url));
        assert_eq!(photo.1, "An older photo");
        assert_eq!(public_collection_titles(&db_url, "photo-1"), ["Portfolio"]);
        cx.simulate_prompt_answer(answer);
        cx.run_until_parked();
    }
    wait_for_saved_photo(handle, cx).await;
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(window.find("photo-title").value(), Some(REVISED_TITLE));
        assert!(window.within("detail-preview").find("thumbnail").visible());
        window.click("back-to-photos", cx);
        assert!(window.within("photo-photo-1").find("thumbnail").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn preserve_work_on_cancellation_or_error_retry_then_cancel(cx: &mut TestAppContext) {
    check_photo_retry(
        cx,
        "en",
        "Enter a title.",
        "Could not save the photo. Try again.",
    )
    .await;
}

#[gpui_kit::test]
async fn preserve_work_on_cancellation_or_error_retry_then_cancel_in_spanish(
    cx: &mut TestAppContext,
) {
    check_photo_retry(
        cx,
        "es-MX",
        "Escribe un título.",
        "No se pudo guardar la foto. Inténtalo de nuevo.",
    )
    .await;
}

async fn check_photo_retry(
    cx: &mut TestAppContext,
    locale: &'static str,
    invalid_title: &str,
    failure: &str,
) {
    let catalog = catalog_with_photo_sections();
    catalog.seed(
        "CREATE TRIGGER reject_tags BEFORE INSERT ON photo_tags
         BEGIN SELECT RAISE(ABORT, 'write failed'); END;",
    );
    let handle = open_photos_in(&catalog.db_url, locale, cx).await;
    open_photo(handle, cx, "tagged").await;
    let mut version = catalog.observe_data_version();
    let before = version();
    cx.update_window(handle, |_, window, cx| {
        window.click("edit-photo", cx);
        window.press("cmd-a", cx);
        window.input("  ", cx);
        window
            .within("photo-edit-description")
            .click("input-state", cx);
        window.input("Al atardecer", cx);
        window.click("remove-tag-film", cx);
    })
    .unwrap();
    for (title, message) in [("  ", invalid_title), ("Puerto", failure)] {
        click(handle, cx, "save-photo");
        cx.wait_for(handle, Duration::from_secs(5), |window, _| {
            window.try_find("photo-error").is_some()
        })
        .await;
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(window.find("photo-error").value(), Some(message));
            assert_eq!(window.find("photo-edit-title").value(), Some(title));
            assert_eq!(
                window
                    .within("photo-edit-description")
                    .find("input-state")
                    .value(),
                Some("Al atardecer")
            );
            assert_draft_tags(window, &["travel"]);
            window.click("photo-edit-title", cx);
            window.press("cmd-a", cx);
            window.input("Puerto", cx);
        })
        .unwrap();
        assert_eq!(version(), before);
    }
    catalog.seed("DROP TRIGGER reject_tags");
    click(handle, cx, "save-photo");
    wait_for_saved_photo(handle, cx).await;
    assert_eq!(
        public_collection_titles(&catalog.db_url, "tagged"),
        ["Street"]
    );
    let saved = version();
    cx.update_window(handle, |_, window, cx| {
        window.click("edit-photo", cx);
        window.input("!", cx);
        window.click("remove-tag-travel", cx);
        window.click("cancel-photo-edit", cx);
        assert!(window.try_find("save-photo").is_none());
        assert_eq!(window.find("photo-title").value(), Some("Puerto"));
        assert_eq!(
            window.find("photo-description").value(),
            Some("Al atardecer")
        );
        assert_draft_tags(window, &["travel"]);
    })
    .unwrap();
    assert_eq!(version(), saved);
}

#[gpui_kit::test]
async fn preserve_work_on_cancellation_or_error_back_and_sidebar(cx: &mut TestAppContext) {
    check_photo_discard(
        cx,
        "en",
        "Discard unsaved photo changes?",
        ["Stay", "Discard"],
    )
    .await;
}

#[gpui_kit::test]
async fn preserve_work_on_cancellation_or_error_back_and_sidebar_in_spanish(
    cx: &mut TestAppContext,
) {
    check_photo_discard(
        cx,
        "es-MX",
        "¿Descartar los cambios sin guardar de la foto?",
        ["Quedarme", "Descartar"],
    )
    .await;
}

async fn check_photo_discard(
    cx: &mut TestAppContext,
    locale: &'static str,
    warning: &str,
    answers: [&str; 2],
) {
    let catalog = catalog_with_photo_sections();
    let handle = open_photos_in(&catalog.db_url, locale, cx).await;
    let mut version = catalog.observe_data_version();
    let before = version();
    open_photo(handle, cx, "tagged").await;
    for action in [destination_id("Collections"), "back-to-photos"] {
        cx.update_window(handle, |_, window, cx| {
            window.click("edit-photo", cx);
            window.click("remove-tag-film", cx);
            window.click("toggle-sidebar", cx);
            window.click("toggle-sidebar", cx);
        })
        .unwrap();
        assert!(!cx.has_pending_prompt());
        for answer in answers {
            cx.update_window(handle, |_, window, cx| {
                assert_draft_tags(window, &["travel"]);
                window.click(action, cx);
            })
            .unwrap();
            assert_eq!(cx.pending_prompt().expect("discard warning").0, warning);
            cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
        }
        cx.update_window(handle, |_, window, cx| {
            if action == "back-to-photos" {
                assert!(window.find("photo-tagged").visible());
            } else {
                assert!(window.find("add-collection").visible());
                click_destination(window, "Photos", cx);
                assert_draft_tags(window, &["film", "travel"]);
            }
            assert!(window.try_find("save-photo").is_none());
        })
        .unwrap();
    }
    open_photo(handle, cx, "tagged").await;
    click(handle, cx, "edit-photo");
    click(handle, cx, "back-to-photos");
    assert!(!cx.has_pending_prompt());
    assert_eq!(version(), before);
}

#[test]
fn inspect_memberships_without_editing_shows_compact_tags_on_detail() {
    let catalog = catalog_with_shared_film_tag();
    let recorder = SceneRecorder::default();
    let mut app = recorder.app_with_text_system(AppleTextSystem::new());
    let handle = open_recorded_photos(&catalog.db_url, &mut app);
    click(handle, &mut app, "photo-tagged");
    wait_for_recorded(&mut app, handle, "photo title", |window| {
        window.try_find("photo-title").is_some()
    });
    app.update_window(handle, |_, window, cx| {
        check_compact_film_tag(&recorder, "photos-content", window, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn inspect_memberships_without_editing_separates_multiword_titles(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed(
        "UPDATE collections SET source_tag = 'travel' WHERE is_landing OR slug = 'mexico';
         UPDATE collections SET title = 'Mexico 2026', source_tag = 'travel' WHERE slug = 'bikes'",
    );
    let handle = open_photos(&catalog.db_url, cx).await;
    open_photo(handle, cx, "tagged").await;
    appearance::check_both_appearances(handle, cx, |window, _| {
        let titles = window.find_all("photo-collection");
        assert_eq!(
            titles
                .iter()
                .map(|title| title.value().unwrap())
                .collect::<Vec<_>>(),
            ["Portfolio", "Film", "Mexico", "Mexico 2026"]
        );
        let separators = window.find_all("collection-separator");
        assert_eq!(separators.len(), titles.len() - 1);
        for (pair, separator) in titles.windows(2).zip(separators) {
            assert_eq!(separator.value(), Some("·"));
            assert!(separator.visible());
            assert!(pair[0].bounds().right() <= separator.bounds().left());
            assert!(separator.bounds().right() <= pair[1].bounds().left());
        }
    });
}

fn public_collection_titles(db_url: &str, photo_id: &str) -> Vec<String> {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let pool = SqlitePool::connect(db_url).await.unwrap();
        let mut conn = pool.acquire().await.unwrap();
        let mut titles = Vec::new();
        for collection in Collection::list(&mut conn).await.unwrap() {
            let members = collection.members(&mut conn, None).await.unwrap();
            if members.iter().any(|photo| photo.id == photo_id) {
                titles.push(collection.title);
            }
        }
        titles
    })
}

#[test]
fn inspect_memberships_without_editing() {
    const TEST: &str = "inspect_memberships_without_editing";
    let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") else {
        let catalog = Catalog::new();
        catalog.seed_tagged_and_untagged_photos();
        catalog.seed(
            "UPDATE collections SET source_tag = 'travel' WHERE slug = 'street';
             UPDATE collections SET source_tag = 'hidden' WHERE slug = 'japan';
             UPDATE collections SET source_tag = 'film' WHERE slug = 'bikes';
             INSERT INTO photo_variant_measurements (photo_id, size, format, width, height, byte_count)
             VALUES ('tagged', 'Sm', 'Jpeg', 12, 8, 949696)",
        );
        run_with_storage(&catalog, TEST, "available", thumbnail_fixture);
        catalog.run_isolated(TEST, "offline", None);
        return;
    };
    let public_titles = public_collection_titles(&db_url, "tagged");
    assert_eq!(public_titles, ["Street", "Film", "Bikes"]);
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app_with_text_system(AppleTextSystem::new());
    let handle = open_recorded_photos(&db_url, &mut cx);
    cx.update_window(handle, |_, window, _| {
        for action in ["edit-photo", "replace-photo", "delete-photo"] {
            assert!(window.try_find(action).is_none());
        }
    })
    .unwrap();
    let preview = match env::var("DESKTOP_TEST_PHOTO_STEP").unwrap().as_str() {
        "available" => "thumbnail",
        "offline" => "thumbnail-unavailable",
        step => panic!("unexpected test step: {step}"),
    };
    click(handle, &mut cx, "photo-tagged");
    wait_for_recorded(&mut cx, handle, preview, |window| {
        window.try_find("photo-title").is_some()
            && window
                .within("detail-preview")
                .try_find(preview)
                .is_some_and(|image| image.visible())
    });
    cx.update_window(handle, |_, window, _| {
        let values = |id: &'static str| {
            window
                .find_all(id)
                .iter()
                .map(|label| {
                    assert!(label.visible());
                    label.value().unwrap().to_owned()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(values("photo-collection"), public_titles);
        assert_eq!(values("catalog-tag"), ["film", "travel"]);
        assert!(window.try_find("collection-warning").is_none());
        assert!(window.find("replace-photo").visible());
        if preview == "thumbnail" {
            assert_sm_pixels(&recorder, window, "detail-preview", "tagged_Sm");
        }
        assert_eq!(
            window
                .within("variant-Sm-Jpeg")
                .find("variant-dimensions")
                .value(),
            Some("12 × 8 px")
        );
    })
    .unwrap();
}

const PHOTO_UUID: &str = "88e8c3d4-218e-4379-8790-d5f2b9edea53";

fn catalog_with_long_photo_identity() -> Catalog {
    let catalog = Catalog::new();
    catalog.seed(&format!(
        "INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
         VALUES ('{PHOTO_UUID}', '{}', '{}.jpg', 'JPEG', 0, 0)",
        "A long walk through the mountains at sunset ".repeat(4),
        "panorama".repeat(16),
    ));
    catalog
}

#[test]
fn identify_and_copy_the_selected_photo_shows_one_heading() {
    let catalog = catalog_with_long_photo_identity();
    let (_, long_title, long_filename) = catalog.only_photo();
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app_with_text_system(AppleTextSystem::new());
    let handle = open_recorded_photos(&catalog.db_url, &mut cx);
    cx.update_window(handle, |_, window, cx| {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            Theme::change(mode, Some(window), cx);
            window.render_frame(cx);
            check_warning_appearance(&recorder, window, "photos-content");
        }
        window.click(format!("photo-{PHOTO_UUID}"), cx);
    })
    .unwrap();
    wait_for_recorded(&mut cx, handle, "photo title", |window| {
        window.try_find("photo-title").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            Theme::change(mode, Some(window), cx);
            window.render_frame(cx);
            check_warning_appearance(&recorder, window, "photos-content");
            assert!(window.try_find("heading").is_none());
            assert_eq!(window.find_all("photo-title").len(), 1);
            let title = window.find("photo-title");
            assert_eq!(title.value(), Some(long_title.as_str()));
            let id = window.find("photo-id");
            assert_eq!(id.value(), Some("88e8c3d4"));
            assert!(id.visible());
            assert!(title.bounds().right() <= id.bounds().left());
            assert!(id.bounds().right() <= window.find("photos-content").bounds().right());
            let filename = window.find("photo-filename");
            assert_eq!(filename.value(), Some(long_filename.as_str()));
            assert!(filename.bounds().right() <= window.find("photos-content").bounds().right());
            assert!(title.bounds().bottom() <= filename.bounds().top());
            assert!(filename.bounds().bottom() <= window.find("replace-photo").bounds().top());
        }
    })
    .unwrap();
}

#[gpui_kit::test]
async fn identify_and_copy_the_selected_photo_copies_the_full_uuid(cx: &mut TestAppContext) {
    let catalog = catalog_with_long_photo_identity();
    let handle = open_photos(&catalog.db_url, cx).await;
    open_photo(handle, cx, PHOTO_UUID).await;
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        cx.update_window(handle, |_, window, cx| {
            Theme::change(mode, Some(window), cx);
            window.render_frame(cx);
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("before".into()));
            window.click("photo-id", cx);
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some(PHOTO_UUID)
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
async fn identify_and_copy_the_selected_photo_hover_reveals_the_full_uuid(cx: &mut TestAppContext) {
    let catalog = catalog_with_long_photo_identity();
    let handle = open_photos(&catalog.db_url, cx).await;
    open_photo(handle, cx, PHOTO_UUID).await;
    for replacement in [false, true] {
        if replacement {
            click(handle, cx, "replace-photo");
        }
        cx.update_window(handle, |_, window, cx| {
            let title = window.find("photo-title").bounds();
            let id = window.find("photo-id").bounds();
            assert!(id.left() >= title.right() && id.center().y <= title.bottom());
            assert_eq!(window.find("photo-id").value(), Some("88e8c3d4"));
            assert!(window.try_find("full-photo-id").is_none());
            window.hover("photo-id", cx);
        })
        .unwrap();
        cx.wait_for(handle, Duration::from_secs(2), |window, _| {
            window
                .try_find("full-photo-id")
                .is_some_and(|label| label.value() == Some(PHOTO_UUID))
        })
        .await;
    }
}

#[gpui_kit::test]
async fn reveal_the_full_photo_filename_on_hover(cx: &mut TestAppContext) {
    let filename = "20251216-1704-10318_Querétaro_Natural_Arc_under_the_trees_M6_50mm.JPG";
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    catalog.seed(&format!("UPDATE photos SET filename = '{filename}'"));
    let handle = open_photos(&catalog.db_url, cx).await;
    let tooltip_visible = |window: &Window, cx: &gpui_kit::App| {
        let card = window
            .find("photo-photo-1")
            .bounds()
            .scale(window.scale_factor());
        window.painted_quads().iter().any(|quad| {
            quad.background == cx.theme().tokens.popover.into()
                && quad.bounds.size.width > card.size.width
                && quad.bounds.size.height < card.size.height
        })
    };
    cx.update_window(handle, |_, window, cx| {
        let card = window.find("photo-photo-1");
        let label = window.within("photo-photo-1").find("photo-filename");
        assert_eq!(label.value(), Some(filename));
        assert!(label.bounds().right() < card.bounds().right());
        assert!(!tooltip_visible(window, cx));
        window.within("photo-photo-1").hover("photo-card-title", cx);
    })
    .unwrap();
    cx.executor().timer(Duration::from_secs(2)).await;
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !tooltip_visible(window, cx),
            "hovering the title shows the filename"
        );
        window.within("photo-photo-1").hover("photo-filename", cx);
    })
    .unwrap();
    cx.wait_for(handle, Duration::from_secs(2), |window, cx| {
        tooltip_visible(window, cx)
    })
    .await;
    cx.update_window(handle, |_, window, cx| {
        window.within("photo-photo-1").click("photo-filename", cx);
    })
    .unwrap();
    wait_for(handle, cx, "photo-id").await;
}

#[test]
fn recognize_uploaded_photos_and_their_tags() {
    const TEST: &str = "recognize_uploaded_photos_and_their_tags";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let recorder = SceneRecorder::default();
        let mut cx = recorder.app();
        let handle = open_recorded_photos(&db_url, &mut cx);
        cx.update_window(handle, |_, window, _| {
            assert_photo_tags(window, "tagged", &["film", "travel"]);
            assert_photo_tags(window, "untagged", &[]);
        })
        .unwrap();
        return assert_both_sm_previews(&recorder, &mut cx, handle);
    }

    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    let mut requests = run_with_storage(&catalog, TEST, "available", thumbnail_fixture);
    requests.sort_by(|a, b| a.key.cmp(&b.key));
    assert_eq!(
        requests
            .iter()
            .map(|r| (r.method.as_str(), r.key.as_str()))
            .collect::<Vec<_>>(),
        [("GET", "tagged_Sm"), ("GET", "untagged_Sm")]
    );
}

const PHOTO_PREVIEWS: [(&str, &str); 2] = [
    ("photo-tagged", "tagged_Sm"),
    ("photo-untagged", "untagged_Sm"),
];

fn assert_both_sm_previews(
    recorder: &SceneRecorder,
    cx: &mut HeadlessAppContext,
    handle: AnyWindowHandle,
) {
    wait_for_recorded(cx, handle, "both rendered thumbnails", |window| {
        assert!(
            window.try_find("reload-tagged").is_none()
                && window.try_find("reload-untagged").is_none(),
            "SM unavailable"
        );
        PHOTO_PREVIEWS.iter().all(|(card, _)| {
            window
                .within(*card)
                .try_find("thumbnail")
                .is_some_and(|image| image.visible())
        })
    });
    cx.update_window(handle, |_, window, _| {
        for (card, object_key) in PHOTO_PREVIEWS {
            assert_sm_pixels(recorder, window, card, object_key);
        }
    })
    .unwrap();
}

fn assert_photo_tags(window: &mut Window, id: &str, expected: &[&str]) {
    let row = window.within(format!("photo-{id}"));
    let tags = row.find_all("catalog-tag");
    assert_eq!(
        tags.iter()
            .map(|tag| {
                assert!(tag.visible());
                tag.value().unwrap()
            })
            .collect::<Vec<_>>(),
        expected,
        "attached tags for {id}",
    );
}

fn thumbnail_fixture(key: &str) -> Option<Vec<u8>> {
    let color = match key {
        "tagged_Sm" => [40, 80, 120],
        "untagged_Sm" => [200, 80, 40],
        _ => return None,
    };
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode_image(&RgbImage::from_pixel(12, 8, Rgb(color)))
        .unwrap();
    Some(jpeg)
}

fn assert_sm_pixels(
    recorder: &SceneRecorder,
    window: &mut Window,
    parent: &'static str,
    object_key: &str,
) {
    let scope = window.within(parent);
    assert!(scope.try_find("local-preview").is_none());
    let image = scope.find("thumbnail");
    assert!(image.visible());
    let jpeg = thumbnail_fixture(object_key).unwrap();
    let decoded = image::load_from_memory(&jpeg).unwrap().into_rgba8();
    assert_eq!(
        recorder.painted_image_source_color(window, image.bounds()),
        *decoded.get_pixel(decoded.width() / 2, decoded.height() / 2),
        "{parent} must paint the pixels from {object_key}"
    );
}

#[test]
#[ignore = "requires the CLI binary; see DEVELOPMENT.md"]
fn reuse_the_cached_sm_preview_after_a_description_only_edit() {
    use sha2::{Digest, Sha256};

    const TEST: &str = "reuse_the_cached_sm_preview_after_a_description_only_edit";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    Catalog::record_sm(&catalog.db_url, "tagged_Sm");
    let requests = with_storage(
        |_| thumbnail_fixture("tagged_Sm"),
        |endpoint| {
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
            run_cli(
                catalog.dir.path(),
                &catalog.db_url,
                &["edit", "--id", "photo-1", "--description", "At dusk"],
            );
            let digest: Vec<u8> = tokio::runtime::Runtime::new().unwrap().block_on(async {
                let mut conn = SqliteConnection::connect(&catalog.db_url).await.unwrap();
                sqlx::query_scalar(
                    "SELECT sha256 FROM photo_variant_measurements v JOIN photos p ON p.id = v.photo_id
                     WHERE p.description = 'At dusk' AND v.size = 'Sm' AND v.format = 'Jpeg'",
                )
                .fetch_one(&mut conn)
                .await
                .unwrap()
            });
            assert_eq!(
                digest,
                Sha256::digest(thumbnail_fixture("tagged_Sm").unwrap()).to_vec()
            );
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
        },
    );
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].key, "photo-1_Sm");
}

#[test]
fn reopen_an_already_viewed_photo_offline() {
    const TEST: &str = "reopen_an_already_viewed_photo_offline";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    Catalog::record_sm(&catalog.db_url, "tagged_Sm");
    let target = download_preview_then_stop_storage(&catalog, TEST);
    catalog.run_isolated(TEST, "tagged_Sm", Some(&target));
}

fn download_preview_then_stop_storage(catalog: &Catalog, test: &str) -> String {
    let mut target = String::new();
    let requests = with_storage(
        |_| thumbnail_fixture("tagged_Sm"),
        |endpoint| {
            target = endpoint.to_owned();
            catalog.run_isolated(test, "tagged_Sm", Some(endpoint));
        },
    );
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].key, "photo-1_Sm");
    target
}

#[test]
fn reopen_an_already_viewed_photo_offline_isolates_storage_targets() {
    const TEST: &str = "reopen_an_already_viewed_photo_offline_isolates_storage_targets";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    with_storage(
        |_| thumbnail_fixture("tagged_Sm"),
        |endpoint| {
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
            let other = run_with_storage(&catalog, TEST, "untagged_Sm", |_| {
                thumbnail_fixture("untagged_Sm")
            });
            assert_eq!(other.len(), 1);
        },
    );
}

#[test]
fn reopen_an_already_viewed_photo_offline_isolates_buckets_on_one_endpoint() {
    const TEST: &str = "reopen_an_already_viewed_photo_offline_isolates_buckets_on_one_endpoint";
    const BUCKETS: [(&str, &str); 2] = [
        (TEST_BUCKET, "tagged_Sm"),
        ("desktop-photo-other", "untagged_Sm"),
    ];
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    let check_buckets = |endpoint: &str| {
        for (bucket, fixture) in BUCKETS {
            catalog.run_isolated_with_storage(TEST, fixture, Some((endpoint, bucket)));
        }
    };
    let mut target = String::new();
    let requests = with_bucket_storage(
        |bucket, _| {
            let (_, fixture) = BUCKETS.into_iter().find(|(name, _)| *name == bucket)?;
            thumbnail_fixture(fixture)
        },
        |endpoint| {
            target = endpoint.to_owned();
            check_buckets(endpoint);
        },
    );
    assert_eq!(requests.len(), BUCKETS.len());
    for (request, (bucket, _)) in requests.iter().zip(BUCKETS) {
        assert_eq!(request.method, "GET");
        assert_eq!(request.bucket, bucket);
        assert_eq!(request.key, "photo-1_Sm");
    }
    check_buckets(&target);
}

#[test]
fn reuse_previews_for_older_photos_without_a_digest_offline_without_backfill() {
    const TEST: &str = "reuse_previews_for_older_photos_without_a_digest_offline_without_backfill";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    let target = download_preview_then_stop_storage(&catalog, TEST);
    catalog.assert_no_variant_measurements();
    catalog.run_isolated(TEST, "tagged_Sm", Some(&target));
    catalog.assert_no_variant_measurements();
}

#[test]
fn reuse_previews_for_older_photos_without_a_digest() {
    const TEST: &str = "reuse_previews_for_older_photos_without_a_digest";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    let mut responses = ["tagged_Sm", "untagged_Sm"].into_iter();
    let requests = with_storage(
        move |_| thumbnail_fixture(responses.next()?),
        |endpoint| {
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
            Catalog::record_sm(&catalog.db_url, "untagged_Sm");
            catalog.run_isolated(TEST, "untagged_Sm", Some(endpoint));
        },
    );
    assert_eq!(requests.len(), 2);
}

const PREVIEW_CACHE: &str = "Library/Caches/com.victorhqc.desktop/previews-v1";
const PREVIEW_CACHE_LIMIT: u64 = 128 * 1024 * 1024;

fn only_cached_preview(catalog: &Catalog) -> PathBuf {
    let entries: Vec<_> = fs::read_dir(catalog.dir.path().join(PREVIEW_CACHE))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(entries.len(), 1);
    entries.into_iter().next().unwrap()
}

#[test]
fn reject_a_readable_jpeg_with_the_wrong_content_in_cache() {
    const TEST: &str = "reject_a_readable_jpeg_with_the_wrong_content_in_cache";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    Catalog::record_sm(&catalog.db_url, "tagged_Sm");
    let requests = with_storage(
        |_| thumbnail_fixture("tagged_Sm"),
        |endpoint| {
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
            let path = only_cached_preview(&catalog);
            fs::write(&path, thumbnail_fixture("untagged_Sm").unwrap()).unwrap();
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
            assert_eq!(
                fs::read(path).unwrap(),
                thumbnail_fixture("tagged_Sm").unwrap()
            );
        },
    );
    assert_eq!(requests.len(), 2);
}

#[test]
fn reject_a_readable_jpeg_with_the_wrong_content_on_download() {
    const TEST: &str = "reject_a_readable_jpeg_with_the_wrong_content_on_download";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_photo_with_fallback();
    Catalog::record_sm(&catalog.db_url, "tagged_Sm");
    fs::create_dir_all(catalog.dir.path().join(PREVIEW_CACHE)).unwrap();
    let mut responses = ["untagged_Sm", "tagged_Sm"].into_iter();
    let requests = run_with_storage(&catalog, TEST, "retry-empty", move |_| {
        thumbnail_fixture(responses.next()?)
    });
    assert_eq!(requests.len(), 2);
    assert_eq!(
        fs::read(only_cached_preview(&catalog)).unwrap(),
        thumbnail_fixture("tagged_Sm").unwrap()
    );
}

#[test]
fn bound_the_cache_evicted_photos_use_the_normal_preview_flow() {
    const TEST: &str = "bound_the_cache_evicted_photos_use_the_normal_preview_flow";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let step = env::var("DESKTOP_TEST_PHOTO_STEP").unwrap();
        let recorder = SceneRecorder::default();
        let mut cx = recorder.app();
        let handle = open_recorded_photos(&db_url, &mut cx);
        if let Some((card, _)) = PHOTO_PREVIEWS.into_iter().find(|(_, key)| *key == step) {
            wait_for_recorded(&mut cx, handle, "evicted SM request", |_| {
                Path::new("preview-requested").exists()
            });
            cx.update_window(handle, |_, window, _| {
                assert_local_preview(&recorder, window, card);
            })
            .unwrap();
            fs::write("release-previews", []).unwrap();
        }
        return assert_both_sm_previews(&recorder, &mut cx, handle);
    }

    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed("UPDATE photos SET blurhash = '000010'");
    let home = catalog.dir.path().to_owned();
    let tagged = thumbnail_fixture("tagged_Sm").unwrap();
    let untagged = thumbnail_fixture("untagged_Sm").unwrap();
    let budget = tagged.len().max(untagged.len());
    let ballast = reserve_preview_cache_space(&catalog, budget);
    let mut target = String::new();
    let mut evicted = "";
    let mut count = 0;
    let requests = with_storage(
        move |key| {
            count += 1;
            if count == 3 {
                hold_preview_until_released(&home);
            }
            thumbnail_fixture(key)
        },
        |endpoint| {
            target = endpoint.to_owned();
            catalog.run_isolated(TEST, "warm", Some(endpoint));
            fs::remove_file(&ballast).unwrap();
            let retained = fs::read(only_cached_preview(&catalog)).unwrap();
            assert!(retained.len() <= budget);
            evicted = if retained == tagged {
                "untagged_Sm"
            } else {
                assert_eq!(retained, untagged);
                "tagged_Sm"
            };
            catalog.run_isolated(TEST, evicted, Some(endpoint));
        },
    );
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|r| r.method == "GET"));
    assert_eq!(requests[2].key, evicted);
    catalog.run_isolated(TEST, "offline", Some(&target));
}

fn reserve_preview_cache_space(catalog: &Catalog, remaining: usize) -> PathBuf {
    let cache = catalog.dir.path().join(PREVIEW_CACHE);
    fs::create_dir_all(&cache).unwrap();
    let path = cache.join(format!("{:064x}.jpg", 0));
    let file = fs::File::create(&path).unwrap();
    file.set_len(PREVIEW_CACHE_LIMIT - remaining as u64)
        .unwrap();
    // Keep the sparse reservation newer than either download so LRU evicts a real preview.
    file.set_modified(SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    path
}

#[test]
fn recover_from_unavailable_or_invalid_cache_data() {
    const TEST: &str = "recover_from_unavailable_or_invalid_cache_data";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_photo_with_fallback();
    let mut count = 0;
    let requests = with_storage(
        move |_| {
            count += 1;
            match count {
                2 | 6 => None,
                4 => Some(b"invalid jpeg".to_vec()),
                _ => thumbnail_fixture("tagged_Sm"),
            }
        },
        |endpoint| {
            let run = |step| catalog.run_isolated(TEST, step, Some(endpoint));
            run("tagged_Sm");
            let path = only_cached_preview(&catalog);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(PREVIEW_CACHE_LIMIT + 1)
                .unwrap();
            run("retry-oversized");
            fs::write(&path, b"corrupt").unwrap();
            run("retry-corrupt");
            run("tagged_Sm");
            fs::remove_file(&path).unwrap();
            run("retry-empty");
            run("tagged_Sm");
        },
    );
    assert_eq!(requests.len(), 7);
}

#[test]
fn recover_from_unavailable_or_invalid_cache_data_when_unwritable() {
    const TEST: &str = "recover_from_unavailable_or_invalid_cache_data_when_unwritable";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        return check_cached_photo(&db_url);
    }
    let catalog = Catalog::new();
    catalog.seed_photo_with_fallback();
    let dir = catalog.dir.path().join(PREVIEW_CACHE);
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    fs::write(&dir, b"not a directory").unwrap();
    let mut responses = [None, Some("tagged_Sm"), Some("tagged_Sm")].into_iter();
    let requests = with_storage(
        move |_| responses.next().flatten().and_then(thumbnail_fixture),
        |endpoint| {
            catalog.run_isolated(TEST, "retry-unwritable", Some(endpoint));
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
        },
    );
    assert_eq!(requests.len(), 3);
    assert_eq!(fs::read(dir).unwrap(), b"not a directory");
}

#[test]
fn distinguish_editorial_changes_from_replacements() {
    const TEST: &str = "distinguish_editorial_changes_from_replacements";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        if env::var("DESKTOP_TEST_PHOTO_STEP").unwrap() != "replace" {
            return check_cached_photo(&db_url);
        }
        let recorder = SceneRecorder::default();
        let mut cx = recorder.app();
        let handle = open_recorded_photos(&db_url, &mut cx);
        wait_for_recorded(&mut cx, handle, "original SM", |window| {
            window.try_find("thumbnail").is_some()
        });
        Catalog::record_sm(&db_url, "untagged_Sm");
        click(handle, &mut cx, "photo-photo-1");
        wait_for_recorded(&mut cx, handle, "replacement SM", |window| {
            window.try_find("photo-title").is_some() && window.try_find("thumbnail").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert_sm_pixels(&recorder, window, "detail-preview", "untagged_Sm");
        })
        .unwrap();
        click(handle, &mut cx, "back-to-photos");
        cx.update_window(handle, |_, window, _| {
            assert_sm_pixels(&recorder, window, "photo-photo-1", "untagged_Sm");
        })
        .unwrap();
        return;
    }
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    Catalog::record_sm(&catalog.db_url, "tagged_Sm");
    let mut responses = ["tagged_Sm", "untagged_Sm"].into_iter();
    let requests = with_storage(
        move |_| thumbnail_fixture(responses.next()?),
        |endpoint| {
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
            catalog.seed(
                "UPDATE photos SET title = 'Edited', updated_at = 12;
            INSERT INTO tags (id, name, created_at, updated_at) VALUES ('film', 'film', 0, 0);
            INSERT INTO photo_tags (id, tag_id, photo_id) VALUES ('attached', 'film', 'photo-1')",
            );
            catalog.run_isolated(TEST, "tagged_Sm", Some(endpoint));
            catalog.run_isolated(TEST, "replace", Some(endpoint));
            catalog.run_isolated(TEST, "untagged_Sm", Some(endpoint));
        },
    );
    assert_eq!(requests.len(), 2);
}

#[test]
fn distinguish_editorial_changes_from_replacements_reuses_identical_sm_jpeg() {
    let catalog = Catalog::new();
    let home = catalog.dir.path();
    fixture_exiftool(home);
    let source = source_jpeg(home, "new.jpg", (12, 8));
    fs::copy(source, home.join("replacement.jpg")).unwrap();

    let requests = with_storage(
        |_| None,
        |endpoint| {
            catalog.run_isolated(PARITY_TEST, "new", Some(endpoint));
            let (id, title, _) = catalog.only_photo();
            catalog.run_isolated(PARITY_TEST, "replace", Some(endpoint));
            assert_eq!(catalog.only_photo(), (id, title, "replacement.jpg".into()));
            catalog.run_isolated(PARITY_TEST, "cached", Some(endpoint));
        },
    );
    let sm_key = format!("{}_Sm", catalog.only_photo().0);
    let uploads: Vec<_> = requests
        .iter()
        .filter(|r| r.method == "PUT" && r.key == sm_key)
        .map(|r| r.body.as_slice())
        .collect();
    assert_eq!(uploads.len(), 2);
    assert!(
        uploads[0] == uploads[1],
        "SM JPEG bytes changed on replacement"
    );
    let downloads: Vec<_> = requests
        .iter()
        .filter(|r| r.method == "GET")
        .map(|r| r.key.as_str())
        .collect();
    assert_eq!(
        downloads,
        [sm_key],
        "identical replacement triggered a download"
    );
}

fn assert_rejected_download_not_cached(cache_state: &str) {
    if cache_state == "unwritable" {
        assert_eq!(fs::read(PREVIEW_CACHE).unwrap(), b"not a directory");
        return;
    }
    for entry in fs::read_dir(PREVIEW_CACHE).unwrap() {
        let entry = entry.unwrap();
        match cache_state {
            "empty" => panic!("cached the rejected download before Reload"),
            "oversized" => assert_eq!(entry.metadata().unwrap().len(), PREVIEW_CACHE_LIMIT + 1),
            "corrupt" => assert_eq!(fs::read(entry.path()).unwrap(), b"corrupt"),
            _ => panic!("unexpected cache state: {cache_state}"),
        }
    }
}

fn check_cached_photo(db_url: &str) {
    let step = env::var("DESKTOP_TEST_PHOTO_STEP").unwrap();
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app();
    let handle = open_recorded_photos(db_url, &mut cx);
    let expected = if let Some(cache_state) = step.strip_prefix("retry-") {
        wait_for_recorded(&mut cx, handle, "Reload after rejected preview", |window| {
            assert!(
                window.try_find("thumbnail").is_none(),
                "displayed invalid SM"
            );
            window.try_find("reload-photo-1").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert_local_preview(&recorder, window, "photo-photo-1");
        })
        .unwrap();
        assert_rejected_download_not_cached(cache_state);
        click(handle, &mut cx, "reload-photo-1");
        "tagged_Sm"
    } else {
        &step
    };
    wait_for_recorded(&mut cx, handle, "cached SM on card", |window| {
        assert!(
            window.try_find("reload-photo-1").is_none(),
            "SM unavailable"
        );
        window.try_find("thumbnail").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_sm_pixels(&recorder, window, "photo-photo-1", expected);
    })
    .unwrap();
    click(handle, &mut cx, "photo-photo-1");
    wait_for_recorded(&mut cx, handle, "photo detail", |window| {
        window.try_find("photo-title").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_sm_pixels(&recorder, window, "detail-preview", expected);
    })
    .unwrap();
}

fn run_with_slow_preview(test: &str) {
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed("UPDATE photos SET blurhash = '000010' WHERE id = 'tagged'");
    let requests = run_with_storage(&catalog, test, "slow", |key| {
        if key == "tagged_Sm" {
            thread::sleep(Duration::from_millis(5500));
        }
        thumbnail_fixture(key)
    });
    assert_sm_requests(requests);
}

fn assert_sm_requests(requests: Vec<StorageRequest>) {
    let mut keys: Vec<_> = requests.into_iter().map(|r| r.key).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["tagged_Sm", "untagged_Sm"]);
}

fn assert_local_preview(recorder: &SceneRecorder, window: &mut Window, parent: &'static str) {
    let bounds = window.within(parent).find("local-preview").bounds();
    assert_eq!(
        recorder.painted_image_source_color(window, bounds),
        image::Rgba([1, 1, 83, 255])
    );
}

#[test]
fn wait_for_a_slow_preview_in_the_grid() {
    let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") else {
        return run_with_slow_preview("wait_for_a_slow_preview_in_the_grid");
    };
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app();
    let handle = open_recorded_photos(&db_url, &mut cx);
    cx.update_window(handle, |_, window, _| {
        assert_local_preview(&recorder, window, "photo-tagged")
    })
    .unwrap();
    wait_for_recorded(&mut cx, handle, "slow SM on the card", |window| {
        assert!(
            window.try_find("reload-tagged").is_none(),
            "gave up on the slow SM"
        );
        window
            .within("photo-tagged")
            .try_find("thumbnail")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_sm_pixels(&recorder, window, "photo-tagged", "tagged_Sm")
    })
    .unwrap();
}

#[test]
fn wait_for_a_slow_preview() {
    let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") else {
        return run_with_slow_preview("wait_for_a_slow_preview");
    };
    let recorder = SceneRecorder::default();
    let mut cx = recorder.app();
    let handle = open_recorded_photos(&db_url, &mut cx);
    cx.update_window(handle, |_, window, _| {
        assert_local_preview(&recorder, window, "photo-tagged")
    })
    .unwrap();
    click(handle, &mut cx, "photo-tagged");
    wait_for_recorded(&mut cx, handle, "local measurements", |window| {
        window.try_find("photo-title").is_some()
            && window
                .within("variant-Sm-Jpeg")
                .try_find("variant-missing")
                .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_local_preview(&recorder, window, "detail-preview")
    })
    .unwrap();
    wait_for_recorded(&mut cx, handle, "slow SM image", |window| {
        window.try_find("thumbnail").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_sm_pixels(&recorder, window, "detail-preview", "tagged_Sm")
    })
    .unwrap();
}

#[gpui_kit::test]
async fn handle_missing_preview_data(cx: &mut TestAppContext) {
    const TEST: &str = "handle_missing_preview_data";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let handle = open_photos(&db_url, cx).await;
        cx.update_window(handle, |_, window, _| {
            for card in ["photo-tagged", "photo-untagged"] {
                let row = window.within(card);
                assert!(row.try_find("local-preview").is_none());
                assert!(
                    row.try_find("preview-placeholder")
                        .is_some_and(|p| p.visible())
                );
            }
        })
        .unwrap();
        fs::write("release-previews", []).unwrap();
        for photo in ["tagged", "untagged"] {
            wait_for_photo_image(handle, cx, photo, "thumbnail").await;
        }
        return;
    }

    run_with_pending_previews(TEST, "grid");
}

fn run_with_pending_previews(test: &str, step: &'static str) {
    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed("UPDATE photos SET blurhash = 'invalid' WHERE id = 'tagged'");
    let home = catalog.dir.path().to_owned();
    let requests = run_with_storage(&catalog, test, step, move |key| {
        if step != "grid" && key.strip_suffix("_Sm") != Some(step) {
            return thumbnail_fixture(key);
        }
        hold_preview_until_released(&home);
        thumbnail_fixture(key)
    });
    assert_sm_requests(requests);
}

fn hold_preview_until_released(home: &Path) {
    fs::write(home.join("preview-requested"), []).unwrap();
    let release = home.join("release-previews");
    for _ in 0..500 {
        if release.exists() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("preview request was never released");
}

#[test]
fn handle_missing_preview_data_in_detail() {
    const TEST: &str = "handle_missing_preview_data_in_detail";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let photo = env::var("DESKTOP_TEST_PHOTO_STEP").unwrap();
        let recorder = SceneRecorder::default();
        let mut cx = recorder.app();
        let handle = open_recorded_photos(&db_url, &mut cx);
        cx.update_window(handle, |_, window, cx| {
            window.click(format!("photo-{photo}"), cx);
        })
        .unwrap();
        wait_for_recorded(&mut cx, handle, "photo detail with SM pending", |window| {
            window.try_find("photo-title").is_some() && Path::new("preview-requested").exists()
        });
        cx.update_window(handle, |_, window, _| {
            let preview = window.within("detail-preview");
            assert!(preview.try_find("local-preview").is_none());
            assert!(preview.try_find("thumbnail").is_none());
            assert!(
                preview
                    .try_find("preview-placeholder")
                    .is_some_and(|p| p.visible()),
                "expected a visible placeholder for {photo} while SM is pending"
            );
        })
        .unwrap();
        fs::write("release-previews", []).unwrap();
        wait_for_recorded(&mut cx, handle, "SM image in detail", |window| {
            window
                .within("detail-preview")
                .try_find("thumbnail")
                .is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("preview-placeholder").is_none());
            assert_sm_pixels(&recorder, window, "detail-preview", &format!("{photo}_Sm"));
        })
        .unwrap();
        return;
    }

    for photo in ["tagged", "untagged"] {
        run_with_pending_previews(TEST, photo);
    }
}

#[test]
fn retry_one_failed_image_renders_the_supplied_icon() {
    const TEST: &str = "retry_one_failed_image_renders_the_supplied_icon";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let recorder = SceneRecorder::default();
        let mut cx = recorder.app();
        let [rotate] = recorder.reference_icons(
            &mut cx,
            [("rotate-cw", include_bytes!("../assets/icons/rotate-cw.svg"))],
        );
        let handle = open_recorded_photos(&db_url, &mut cx);
        let check = |window: &Window| {
            let button = window.find("reload-photo-1");
            assert_eq!(recorder.painted_tile(window, button.bounds()), rotate);
            assert_eq!(button.label(), Some("Reload An older photo"));
        };
        wait_for_recorded(&mut cx, handle, "card Reload", |window| {
            window.try_find("reload-photo-1").is_some()
        });
        cx.update_window(handle, |_, window, _| check(window))
            .unwrap();
        click(handle, &mut cx, "photo-photo-1");
        wait_for_recorded(&mut cx, handle, "photo detail", |window| {
            window.try_find("photo-title").is_some()
        });
        cx.update_window(handle, |_, window, _| check(window))
            .unwrap();
        return;
    }

    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    run_with_storage(&catalog, TEST, "missing", |_| None);
}

#[gpui_kit::test]
async fn retry_one_failed_image(cx: &mut TestAppContext) {
    const TEST: &str = "retry_one_failed_image";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let keyboard = env::var("DESKTOP_TEST_PHOTO_STEP").unwrap() == "keyboard";
        let (locale, label) = if keyboard {
            ("es-MX", "Recargar")
        } else {
            ("en", "Reload")
        };
        let handle = open_photos_in(&db_url, locale, cx).await;
        let reload =
            |window: &mut Window, cx: &mut gpui_kit::App, id: &'static str, title: &str| {
                let button = window.find(id);
                assert!(button.visible());
                assert_eq!(button.label().unwrap(), format!("{label} {title}"));
                if keyboard {
                    for _ in 0..16 {
                        window.press("tab", cx);
                        if window.find(id).focused() == Some(true) {
                            window.press("enter", cx);
                            return;
                        }
                    }
                    panic!("Tab did not reach {id}");
                }
                window.click(id, cx);
            };
        wait_for_photo_image(handle, cx, "untagged", "thumbnail-unavailable").await;
        cx.wait_for(handle, Duration::from_secs(2), |window, _| {
            window.try_find("reload-tagged").is_some()
        })
        .await;
        cx.update_window(handle, |_, window, cx| {
            assert_photo_tags(window, "tagged", &["film", "travel"]);
            assert!(
                window
                    .within("photo-tagged")
                    .find("local-preview")
                    .visible()
            );
            reload(window, cx, "reload-tagged", "Tagged photo");
            assert!(window.try_find("back-to-photos").is_none());
            assert!(
                window
                    .within("photo-tagged")
                    .find("local-preview")
                    .visible()
            );
        })
        .unwrap();
        wait_for_photo_image(handle, cx, "tagged", "thumbnail").await;
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("reload-tagged").is_none());
            assert!(window.try_find("local-preview").is_none());
            assert!(window.find("reload-untagged").visible());
        })
        .unwrap();
        open_photo(handle, cx, "untagged").await;
        cx.update_window(handle, |_, window, cx| {
            assert!(
                window
                    .within("detail-preview")
                    .find("thumbnail-unavailable")
                    .visible()
            );
            assert_eq!(window.find("photo-title").value(), Some("Untagged photo"));
            reload(window, cx, "reload-untagged", "Untagged photo");
        })
        .unwrap();
        wait_for(handle, cx, "thumbnail").await;
        cx.update_window(handle, |_, window, _| {
            assert!(window.within("detail-preview").find("thumbnail").visible());
            assert!(window.try_find("reload-untagged").is_none());
        })
        .unwrap();
        return;
    }

    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed("UPDATE photos SET blurhash = '000010' WHERE id = 'tagged'");
    for step in ["mouse", "keyboard"] {
        let mut seen = std::collections::HashSet::new();
        let requests = run_with_storage(&catalog, TEST, step, move |key| {
            if seen.insert(key.to_owned()) {
                return (key == "untagged_Sm").then(|| b"not a JPEG".to_vec());
            }
            thumbnail_fixture(key)
        });
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[2].key, "tagged_Sm");
        assert_eq!(requests[3].key, "untagged_Sm");
    }
}

#[gpui_kit::test]
#[ignore = "waits for the real preview download deadline"]
async fn retry_one_failed_image_after_timeout(cx: &mut TestAppContext) {
    const TEST: &str = "retry_one_failed_image_after_timeout";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let handle = open_photos(&db_url, cx).await;
        open_photo(handle, cx, "photo-1").await;
        let started = std::time::Instant::now();
        cx.wait_for(handle, Duration::from_secs(40), |window, _| {
            assert!(
                started.elapsed() < Duration::from_secs(40),
                "download never timed out"
            );
            window.try_find("reload-photo-1").is_some()
        })
        .await;
        assert!(
            started.elapsed() > Duration::from_secs(5),
            "gave up on a slow response"
        );
        cx.update_window(handle, |_, window, cx| {
            assert!(
                window
                    .within("detail-preview")
                    .find("local-preview")
                    .visible()
            );
            assert_eq!(window.find("photo-title").value(), Some("An older photo"));
            window.click("reload-photo-1", cx);
        })
        .unwrap();
        wait_for(handle, cx, "thumbnail").await;
        return;
    }

    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    catalog.seed("UPDATE photos SET blurhash = '000010'");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (_stalled, _) = listener.accept().unwrap();
        let (retry, _) = listener.accept().unwrap();
        serve_storage_request(retry, |_, _| thumbnail_fixture("tagged_Sm"))
    });
    catalog.run_isolated(TEST, "timeout", Some(&endpoint));
    let request = server.join().unwrap();
    assert_eq!(request.bucket, TEST_BUCKET);
    assert_eq!(request.key, "photo-1_Sm");
}

#[gpui_kit::test]
async fn avoid_unnecessary_downloads(cx: &mut TestAppContext) {
    const TEST: &str = "avoid_unnecessary_downloads";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let handle = open_photos(&db_url, cx).await;
        wait_for_photo_image(handle, cx, "100", "thumbnail").await;
        open_photo(handle, cx, "100").await;
        cx.update_window(handle, |_, window, cx| {
            assert!(window.within("detail-preview").find("thumbnail").visible());
            window.click("back-to-photos", cx);
            assert!(window.within("photo-100").find("thumbnail").visible());
            assert!(window.try_find("photo-82").is_none());
            fs::write("scrolling", []).unwrap();
            for _ in 0..10 {
                window.scroll(
                    "photos-content",
                    ScrollDelta::Pixels(point(px(0.), px(-200.))),
                    cx,
                );
                if window
                    .try_find("photo-82")
                    .is_some_and(|card| card.visible())
                {
                    break;
                }
            }
        })
        .unwrap();
        wait_for_photo_image(handle, cx, "82", "thumbnail").await;
        return;
    }

    let catalog = Catalog::new();
    catalog.seed(
        "WITH RECURSIVE series(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM series WHERE n < 100)
         INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
             SELECT n, 'Photo ' || n, n || '.jpg', 'JPEG', n, n FROM series",
    );
    let scrolling = catalog.dir.path().join("scrolling");
    let requests = run_with_storage(&catalog, TEST, "grid", move |key| {
        let id: usize = key.strip_suffix("_Sm").unwrap().parse().unwrap();
        assert!(
            id > 70 && (id > 85 || scrolling.exists()),
            "early request for {key}"
        );
        thumbnail_fixture("tagged_Sm")
    });
    for key in ["100_Sm", "82_Sm"] {
        assert_eq!(requests.iter().filter(|r| r.key == key).count(), 1);
    }
}

#[gpui_kit::test]
async fn inspect_without_an_image_and_browse_when_a_thumbnail_is_unavailable(
    cx: &mut TestAppContext,
) {
    const TEST: &str = "inspect_without_an_image_and_browse_when_a_thumbnail_is_unavailable";
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let step = env::var("DESKTOP_TEST_PHOTO_STEP").unwrap();
        let handle = open_photos(&db_url, cx).await;
        if step == "available" {
            wait_for_photo_image(handle, cx, "tagged", "thumbnail").await;
            open_photo(handle, cx, "tagged").await;
            cx.update_window(handle, |_, window, _| {
                assert!(window.within("detail-preview").find("thumbnail").visible());
            })
            .unwrap();
            return;
        }
        wait_for_photo_image(handle, cx, "tagged", "thumbnail-unavailable").await;
        cx.update_window(handle, |_, window, _| {
            let row = window.within("photo-tagged");
            assert_eq!(row.find("photo-card-title").value(), Some("Tagged photo"));
            assert!(row.try_find("thumbnail").is_none());
            assert_photo_tags(window, "tagged", &["film", "travel"]);
        })
        .unwrap();
        open_photo(handle, cx, "tagged").await;
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window
                    .within("detail-preview")
                    .find("thumbnail-unavailable")
                    .value(),
                Some("No image")
            );
            assert_eq!(window.find("photo-title").value(), Some("Tagged photo"));
            assert_eq!(window.find("photo-filename").value(), Some("tagged.jpg"));
            assert_eq!(window.find("photo-id").value(), Some("tagged"));
            assert_eq!(window.find("photo-collection").value(), Some("Film"));
            assert!(window.find("back-to-photos").visible());
            let row = window.within("variant-Sm-Jpeg");
            assert_eq!(row.find("variant-dimensions").value(), Some("12 × 8 px"));
            assert_eq!(row.find("variant-size").value(), Some("949.7 kB"));
            assert!(window.try_find("measurements-warning").is_some());
        })
        .unwrap();
        click(handle, cx, "back-to-photos");
        wait_for(handle, cx, "photo-tagged").await;
        return;
    }

    let catalog = Catalog::new();
    catalog.seed_tagged_and_untagged_photos();
    catalog.seed(
        "INSERT INTO photo_variant_measurements (photo_id, size, format, width, height, byte_count)
         VALUES ('tagged', 'Sm', 'Jpeg', 12, 8, 949696)",
    );
    run_with_storage(&catalog, TEST, "available", thumbnail_fixture);
    catalog.run_isolated(TEST, "offline", None);
    let requests = run_with_storage(&catalog, TEST, "missing", |_| None);
    assert!(requests.iter().any(|request| request.key == "tagged_Sm"));
    run_with_storage(&catalog, TEST, "corrupt", |_| Some(b"not a JPEG".to_vec()));
}

async fn wait_for_photo_image(
    handle: AnyWindowHandle,
    cx: &mut TestAppContext,
    photo: &str,
    element: &'static str,
) {
    let row = format!("photo-{photo}");
    cx.wait_for(handle, Duration::from_secs(8), |window, _| {
        window
            .within(row.clone())
            .try_find(element)
            .is_some_and(|image| image.visible())
    })
    .await;
}

#[test]
fn return_from_an_opened_photo() {
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();

    let recorder = SceneRecorder::default();
    let mut cx = recorder.app();
    let [arrow] = recorder.reference_icons(
        &mut cx,
        [(BACK_SVG, include_bytes!("../assets/icons/arrow-left.svg"))],
    );
    let handle = open_recorded_photos(&catalog.db_url, &mut cx);
    click(handle, &mut cx, "toggle-sidebar");
    click(handle, &mut cx, "photo-photo-1");
    wait_for_recorded(&mut cx, handle, "the opened photo", |window| {
        window.try_find("photo-title").is_some()
    });
    assert_back_to_photos(handle, &mut cx, &recorder, arrow);

    catalog.seed("DROP TABLE photo_variant_measurements");
    click(handle, &mut cx, "photo-photo-1");
    wait_for_recorded(&mut cx, handle, "the catalog-read error", |window| {
        window.try_find("photo-error").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("photo-error").value(),
            Some("Could not read the photo from the local catalog.")
        );
    })
    .unwrap();
    assert_back_to_photos(handle, &mut cx, &recorder, arrow);
}

fn assert_back_to_photos(
    handle: AnyWindowHandle,
    cx: &mut HeadlessAppContext,
    recorder: &SceneRecorder,
    arrow: AtlasTile,
) {
    cx.update_window(handle, |_, window, cx| {
        for sidebar_toggle in ["Open sidebar", "Close sidebar"] {
            assert_sidebar_toggle(window, sidebar_toggle);
            let back = window
                .within("title-bar")
                .try_find("back-to-photos")
                .expect("an opened photo must always offer Back to photos");
            assert!(back.visible());
            assert_eq!(back.label(), Some("Back to photos"));
            assert_eq!(
                recorder.painted_tile(window, back.bounds()),
                arrow,
                "title-bar Back must paint {BACK_SVG} with sidebar toggle {sidebar_toggle:?}"
            );
            window.click("toggle-sidebar", cx);
        }
        assert_sidebar_toggle(window, "Open sidebar");
        window.click("back-to-photos", cx);
        assert!(window.try_find("back-to-photos").is_none());
        assert_sidebar_toggle(window, "Open sidebar");
        assert!(window.find("photo-photo-1").visible());
        assert!(window.try_find("photo-error").is_none());
        assert!(window.try_find("collection-street").is_none());
        assert_eq!(window.find("heading").value(), Some("Photos"));
    })
    .unwrap();
}

async fn open_photos(db_url: &str, cx: &mut TestAppContext) -> AnyWindowHandle {
    open_photos_in(db_url, "en", cx).await
}

async fn open_photos_in(
    db_url: &str,
    locale: &'static str,
    cx: &mut TestAppContext,
) -> AnyWindowHandle {
    if env::var_os("AWS_BUCKET_NAME").is_some() {
        cx.executor().allow_parking();
    }
    let handle = open_catalog(db_url, locale, cx).await;
    cx.update_window(handle, |_, window, cx| {
        click_destination(window, "Photos", cx)
    })
    .unwrap();
    wait_for(handle, cx, "new-photo").await;
    handle
}

async fn open_catalog(
    db_url: &str,
    locale: &'static str,
    cx: &mut TestAppContext,
) -> AnyWindowHandle {
    cx.update(init);
    let handle = cx
        .open_window(DEFAULT_WINDOW_SIZE, |window, cx| {
            let view = catalog_view(db_url.to_owned(), locale, window, cx);
            Root::new(view, window, cx)
        })
        .into();
    wait_for(handle, cx, "add-collection").await;
    handle
}

fn click(handle: AnyWindowHandle, cx: &mut impl AppContext, id: &'static str) {
    cx.update_window(handle, |_, window, cx| window.click(id, cx))
        .unwrap();
}

async fn wait_for(handle: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
    cx.wait_for(handle, WAIT, |window, _| {
        assert!(
            window.try_find("photo-error").is_none(),
            "{:?}",
            window
                .try_find("photo-error")
                .and_then(|error| error.value().map(str::to_owned))
        );
        window.try_find(id).is_some()
    })
    .await;
}

async fn open_photo(handle: AnyWindowHandle, cx: &mut TestAppContext, id: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("photo-{id}"), cx)
    })
    .unwrap();
    wait_for(handle, cx, "photo-title").await;
}

fn variant_labels(window: &mut Window, table: &'static str) -> Vec<String> {
    VARIANTS
        .iter()
        .map(|(id, _)| {
            let mut section = window.within(table);
            let row = section.within(format!("variant-{id}"));
            let name = row.find("variant-name");
            let data = if let Some(missing) = row.try_find("variant-missing") {
                missing.value().unwrap().to_owned()
            } else {
                format!(
                    "{} · {}",
                    row.find("variant-dimensions").value().unwrap(),
                    row.find("size-hover").description().unwrap()
                )
            };
            format!("{}: {data}", name.value().unwrap())
        })
        .collect()
}

#[gpui_kit::test]
async fn browse_the_catalog_offline(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let handle = open_photos(&db_url, cx).await;
        wait_for_photo_image(handle, cx, "photo-1", "thumbnail-unavailable").await;
        open_photo(handle, cx, "photo-1").await;

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("photo-title").value(), Some("An older photo"));
            assert_eq!(
                variant_labels(window, "catalog-variants"),
                VARIANTS.map(|(_, name)| format!("{name}: not recorded"))
            );
            assert_offline_detail_does_not_claim_verification(window);
            assert!(window.try_find("measurements-warning").is_some());
            assert!(window.try_find("focal-length-warning").is_none());
        })
        .unwrap();
        return;
    }

    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    catalog.run_isolated("browse_the_catalog_offline", "legacy", None);
    let requests = run_with_storage(&catalog, "browse_the_catalog_offline", "missing", |_| None);
    assert_eq!(
        requests.len(),
        1,
        "list and detail should share the same preview request"
    );
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].key, "photo-1_Sm");
}

fn assert_offline_detail_does_not_claim_verification(window: &Window) {
    let detail = "photos-content".into();
    let painted = texts(window);
    let detail_text = painted
        .iter()
        .filter(|text| text.visible() && !text.is_alternative() && text.path().contains(&detail))
        .map(|text| text.text());
    assert!(
        detail_text.clone().any(|text| text == "not recorded"),
        "the missing measurements must be visible in the offline detail"
    );
    for text in detail_text {
        let mut previous = "";
        for word in text
            .split(|ch: char| !ch.is_ascii_alphabetic())
            .filter(|word| !word.is_empty())
        {
            assert!(
                !word.eq_ignore_ascii_case("verified") || previous.eq_ignore_ascii_case("not"),
                "offline detail must not claim S3 verification: {text:?}"
            );
            previous = word;
        }
    }
}

fn source_jpeg(dir: &Path, name: &str, dimensions: (u32, u32)) -> PathBuf {
    let path = dir.join(name);
    RgbImage::from_pixel(dimensions.0, dimensions.1, Rgb([40, 80, 120]))
        .save(&path)
        .unwrap();
    path
}

fn fixture_exiftool(dir: &Path) {
    fixture_exiftool_with_focal_length(dir, "23.0 mm", "23.0 mm (35 mm equivalent: 35.0 mm)");
}

fn fixture_exiftool_with_focal_length(dir: &Path, actual: &str, equivalent: &str) {
    let exiftool = dir.join("deps/exiftool");
    fs::create_dir_all(&exiftool).unwrap();
    fs::write(
        exiftool.join("exiftool"),
        format!(r#"print <<'JSON';
[{{"Model":"M11","Make":"LEICA","Aperture":2.8,"ShutterSpeed":"1/2000","ISO":800,"FocalLength":"{actual}","FocalLength35efl":"{equivalent}"}}]
JSON
"#),
    )
    .unwrap();
}

async fn choose_source(handle: AnyWindowHandle, cx: &mut TestAppContext, path: PathBuf) {
    click(handle, cx, "choose-photo-source");
    assert!(cx.did_prompt_for_paths(), "the source picker did not open");
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.files && !options.directories && !options.multiple);
        Some(vec![path])
    });
    wait_for(handle, cx, "preview-heading").await;
}

fn drop_sources(handle: AnyWindowHandle, cx: &mut TestAppContext, paths: Vec<PathBuf>) {
    use gpui_kit::{ExternalPaths, FileDropEvent, InputEvent};
    cx.update_window(handle, |_, window, cx| {
        window.hover("heading", cx);
        let position = window.find("drop-photo-source").bounds().center();
        for event in [
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths(paths.into()),
            },
            FileDropEvent::Submit { position },
        ] {
            window.dispatch_event(event.to_platform_input(), cx);
            window.render_frame(cx);
        }
    })
    .unwrap();
}

#[gpui_kit::test]
async fn reject_invalid_photo_drops_without_losing_the_draft(cx: &mut TestAppContext) {
    let catalog = Catalog::new();
    let handle = open_photos(&catalog.db_url, cx).await;
    click(handle, cx, "new-photo");
    cx.update_window(handle, |_, window, cx| {
        window.click("photo-upload-title", cx);
        window.input("Street", cx);
    })
    .unwrap();
    for paths in [
        vec!["one.jpg".into(), "two.jpg".into()],
        vec!["notes.txt".into()],
        vec![catalog.dir.path().into()],
    ] {
        drop_sources(handle, cx, paths);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("photo-error").value(),
                Some("Drop one JPEG file at a time.")
            );
            assert_eq!(window.find("photo-upload-title").value(), Some("Street"));
            assert!(window.find("choose-photo-source").visible());
            assert!(window.try_find("transfer-photo").is_none());
        })
        .unwrap();
    }
}

#[gpui_kit::test]
async fn inspect_the_outputs_before_transfer(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let source = env::current_dir().unwrap().join("preview.jpg");
        let fixture = prepare_photo(&source).unwrap();
        let expected: Vec<_> = fixture
            .variants
            .iter()
            .zip(VARIANTS)
            .map(|(output, (_, name))| {
                let image = image::load_from_memory(output.bytes()).unwrap();
                format!(
                    "{name}: {} × {} px · {} bytes",
                    image.width(),
                    image.height(),
                    output.bytes().len(),
                )
            })
            .collect();

        let handle = open_photos(&db_url, cx).await;
        for (replace, jpeg_size) in [(false, ImageSize::HdPlus), (true, ImageSize::Hd)] {
            if replace {
                open_photo(handle, cx, "photo-1").await;
            }
            click(
                handle,
                cx,
                if replace {
                    "replace-photo"
                } else {
                    "new-photo"
                },
            );
            cx.update_window(handle, |_, window, _| {
                assert!(window.try_find("transfer-photo").is_none());
            })
            .unwrap();
            choose_source(handle, cx, source.clone()).await;
            cx.update_window(handle, |_, window, _| {
                assert_eq!(variant_labels(window, "prepared-variants"), expected);
                assert!(window.find("transfer-photo").visible());
            })
            .unwrap();
            let output = fixture
                .variants
                .iter()
                .find(|output| {
                    output.variant.size == jpeg_size && output.variant.kind == ImageType::Jpeg
                })
                .expect("fixture must produce the JPEG variant");
            assert_prepared_size_tooltip(
                handle,
                cx,
                &format!("variant-{jpeg_size}-Jpeg"),
                output.bytes().len(),
            )
            .await;
            click(handle, cx, "cancel-upload");
            if !replace {
                wait_for(handle, cx, "new-photo").await;
            }
        }
        return;
    }

    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    fixture_exiftool(catalog.dir.path());
    source_jpeg(catalog.dir.path(), "preview.jpg", (12, 8));
    let requests = run_with_storage(
        &catalog,
        "inspect_the_outputs_before_transfer",
        "preview",
        |_| None,
    );
    assert!(requests.iter().all(|request| request.method == "GET"));
    assert_eq!(
        catalog.only_photo(),
        ("photo-1".into(), "An older photo".into(), "old.jpg".into())
    );
}

async fn assert_prepared_size_tooltip(
    handle: AnyWindowHandle,
    cx: &mut TestAppContext,
    variant_row: &str,
    byte_count: usize,
) {
    let painted_tooltip_text = |window: &Window| {
        let tooltip = "tooltip-popup".into();
        texts(window)
            .into_iter()
            .filter(|text| {
                text.visible() && !text.is_alternative() && text.path().contains(&tooltip)
            })
            .map(|text| text.text().to_owned())
            .collect::<Vec<_>>()
    };
    let expected = format!("{byte_count} bytes");
    cx.update_window(handle, |_, window, cx| {
        assert!(painted_tooltip_text(window).is_empty());
        let mut table = window.within("prepared-variants");
        let mut row = table.within(variant_row.to_owned());
        let file_size = row.find("variant-size");
        assert!(
            file_size.visible() && file_size.value().is_some_and(|size| size.ends_with(" kB")),
            "{variant_row} must show its rounded size before hovering"
        );
        row.hover("variant-size", cx);
    })
    .unwrap();

    cx.executor().timer(Duration::from_secs(2)).await;
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            painted_tooltip_text(window),
            [expected],
            "hovering the rounded size for {variant_row} must show the exact encoded byte count"
        );
    })
    .unwrap();
}

fn catalog_with_landing_landscape() -> Catalog {
    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    catalog.seed(
        "INSERT INTO tags (id, name, created_at, updated_at)
         SELECT 'tag', source_tag, 0, 0 FROM collections WHERE is_landing;
         INSERT INTO photo_tags (id, tag_id, photo_id) VALUES ('link', 'tag', 'photo-1');",
    );
    fixture_exiftool(catalog.dir.path());
    source_jpeg(catalog.dir.path(), "portrait.jpg", (8, 12));
    catalog
}

async fn start_portrait_replacement(db_url: &str, cx: &mut TestAppContext) -> AnyWindowHandle {
    let handle = open_photos(db_url, cx).await;
    open_photo(handle, cx, "photo-1").await;
    click(handle, cx, "replace-photo");
    choose_source(handle, cx, env::current_dir().unwrap().join("portrait.jpg")).await;
    click(handle, cx, "transfer-photo");
    handle
}

#[gpui_kit::test]
async fn check_replacement_before_transfer(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let answer = env::var("DESKTOP_TEST_PHOTO_STEP").unwrap();
        let handle = start_portrait_replacement(&db_url, cx).await;
        let prompts = cx.clone();
        cx.wait_for(handle, Duration::from_secs(10), |window, _| {
            assert!(
                window.try_find("photo-error").is_none(),
                "expected a homepage warning"
            );
            prompts.has_pending_prompt()
        })
        .await;
        assert_eq!(
            cx.pending_prompt().unwrap().0,
            "The homepage will have no landscape photos."
        );
        cx.simulate_prompt_answer(&answer);
        wait_for(
            handle,
            cx,
            if answer == "Cancel" {
                "transfer-photo"
            } else {
                "replace-photo"
            },
        )
        .await;
        return;
    }

    let catalog = catalog_with_landing_landscape();
    let test = "check_replacement_before_transfer";
    let canceled = run_with_storage(&catalog, test, "Cancel", |_| None);
    assert!(canceled.iter().all(|request| request.method == "GET"));
    assert_eq!(catalog.only_photo().2, "old.jpg");
    let confirmed = run_with_storage(&catalog, test, "Continue", |_| None);
    assert_eq!(
        confirmed.iter().filter(|r| r.method == "PUT").count(),
        VARIANTS.len()
    );
    assert_eq!(catalog.only_photo().2, "portrait.jpg");
}

#[gpui_kit::test]
async fn check_replacement_before_transfer_when_another_landing_landscape_remains(
    cx: &mut TestAppContext,
) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let handle = start_portrait_replacement(&db_url, cx).await;
        let prompts = cx.clone();
        cx.wait_for(handle, WAIT, |window, _| {
            assert!(
                !prompts.has_pending_prompt(),
                "unexpected confirmation while another landing landscape remains"
            );
            assert!(window.try_find("photo-error").is_none());
            window.try_find("replace-photo").is_some()
        })
        .await;
        return;
    }

    let catalog = catalog_with_landing_landscape();
    catalog.seed(
        "INSERT INTO photos (id, title, filename, filetype, created_at, updated_at, orientation)
         VALUES ('photo-2', 'Second', 'second.jpg', 'JPEG', 0, 0, 'landscape');
         INSERT INTO photo_tags (id, tag_id, photo_id) VALUES ('second', 'tag', 'photo-2');",
    );
    let requests = run_with_storage(
        &catalog,
        "check_replacement_before_transfer_when_another_landing_landscape_remains",
        "replace",
        |_| None,
    );
    assert_eq!(
        requests.iter().filter(|r| r.method == "PUT").count(),
        VARIANTS.len()
    );
    let mut members = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut conn = SqliteConnection::connect(&catalog.db_url).await.unwrap();
        let landing = Collection::list(&mut conn)
            .await
            .unwrap()
            .into_iter()
            .find(|collection| collection.is_landing)
            .unwrap();
        landing.members(&mut conn, None).await.unwrap()
    });
    members.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(
        members
            .iter()
            .map(|p| (p.id.as_str(), p.filename.as_str(), p.orientation))
            .collect::<Vec<_>>(),
        [
            ("photo-1", "portrait.jpg", Orientation::Portrait),
            ("photo-2", "second.jpg", Orientation::Landscape),
        ]
    );
}

#[gpui_kit::test]
async fn show_parse_errors_before_upload_and_keep_the_draft_for_retry(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let home = env::current_dir().unwrap();
        let handle = open_photos(&db_url, cx).await;
        click(handle, cx, "new-photo");
        cx.update_window(handle, |_, window, cx| {
            window.click("photo-upload-title", cx);
            window.input("Blossoms", cx);
        })
        .unwrap();

        for file in ["bad-exif.jpg", "corrupt.jpg"] {
            drop_sources(handle, cx, vec![home.join(file)]);
            cx.wait_for(handle, WAIT, |window, _| {
                window.try_find("photo-parse-error").is_some()
                    || window.try_find("photo-error").is_some()
                    || window.try_find("transfer-photo").is_some()
            })
            .await;
            cx.update_window(handle, |_, window, _| {
                assert!(window.find("photo-parse-error").visible());
                assert!(window.try_find("focal-length-warning").is_none());
                assert!(window.try_find("transfer-photo").is_none());
                assert!(window.find("choose-photo-source").visible());
                assert_eq!(window.find("photo-upload-title").value(), Some("Blossoms"));
            })
            .unwrap();
            fixture_exiftool(&home);
        }

        choose_source(handle, cx, home.join("corrected.jpg")).await;
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("photo-parse-error").is_none());
            assert!(window.find("transfer-photo").visible());
            assert_eq!(window.find("photo-upload-title").value(), Some("Blossoms"));
        })
        .unwrap();
        return;
    }

    let catalog = Catalog::new();
    let home = catalog.dir.path();
    fixture_exiftool_with_focal_length(home, "invalid", "35.0 mm");
    source_jpeg(home, "bad-exif.jpg", (12, 8));
    fs::write(home.join("corrupt.jpg"), b"invalid JPEG").unwrap();
    source_jpeg(home, "corrected.jpg", (12, 8));
    let requests = run_with_storage(
        &catalog,
        "show_parse_errors_before_upload_and_keep_the_draft_for_retry",
        "new",
        |_| None,
    );
    assert!(requests.is_empty());
}

#[gpui_kit::test]
async fn warn_about_zero_focal_length_until_replaced(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let home = env::current_dir().unwrap();
        let handle = open_photos(&db_url, cx).await;
        for (action, file, warn) in [
            ("new-photo", "new.jpg", true),
            ("replace-photo", "corrected.jpg", false),
        ] {
            if warn {
                fixture_exiftool_with_focal_length(&home, "0.0 mm", "0.0 mm");
            } else {
                fixture_exiftool(&home);
            }
            click(handle, cx, action);
            choose_source(handle, cx, home.join(file)).await;
            cx.update_window(handle, |_, window, cx| {
                if warn {
                    assert!(window.find("focal-length-warning").visible());
                    window.click("photo-upload-title", cx);
                    window.input("Blossoms", cx);
                } else {
                    assert!(window.try_find("focal-length-warning").is_none());
                }
                assert_ne!(window.find("transfer-photo").disabled(), Some(true));
                window.click("transfer-photo", cx);
            })
            .unwrap();
            wait_for(handle, cx, "replace-photo").await;
            cx.update_window(handle, |_, window, _| {
                assert_eq!(window.try_find("focal-length-warning").is_some(), warn);
                assert!(window.try_find("measurements-warning").is_none());
            })
            .unwrap();
        }
        return;
    }

    let catalog = Catalog::new();
    let home = catalog.dir.path();
    source_jpeg(home, "new.jpg", (12, 8));
    source_jpeg(home, "corrected.jpg", (12, 8));
    run_with_storage(
        &catalog,
        "warn_about_zero_focal_length_until_replaced",
        "new",
        |_| None,
    );
}

#[gpui_kit::test]
async fn upload_the_selected_set(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let home = env::current_dir().unwrap();
        let handle = open_photos(&db_url, cx).await;
        click(handle, cx, "new-photo");
        choose_source(handle, cx, home.join("new.jpg")).await;
        cx.update_window(handle, |_, window, cx| {
            window.click("photo-upload-title", cx);
            window.input("Mexico City", cx);
            window.click("photo-upload-tags", cx);
            window.input("flm", cx);
        })
        .unwrap();
        wait_for(handle, cx, "tag-option-film").await;
        click(handle, cx, "tag-option-film");
        cx.update_window(handle, |_, window, cx| {
            window.click("photo-upload-tags", cx);
            window.input("Mexico", cx);
            window.press("enter", cx);
            window.input("street", cx);
            window.press("enter", cx);
            window.click("remove-tag-street", cx);
            assert_draft_tags(window, &["film", "mexico"]);
            assert_ne!(window.find("transfer-photo").disabled(), Some(true));
            window.click("transfer-photo", cx);
        })
        .unwrap();
        wait_for(handle, cx, "replace-photo").await;
        let (id, _, _) = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(only_photo(&db_url));
        let read_tags = || {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let mut conn = SqliteConnection::connect(&db_url).await.unwrap();
                sqlx::query_scalar::<_, String>(
                    "SELECT t.name FROM tags t JOIN photo_tags pt ON pt.tag_id = t.id
                     WHERE pt.photo_id = ? ORDER BY t.name",
                )
                .bind(&id)
                .fetch_all(&mut conn)
                .await
                .unwrap()
            })
        };
        assert_eq!(read_tags(), ["film", "mexico"]);
        click(handle, cx, "replace-photo");
        choose_source(handle, cx, home.join("replacement.jpg")).await;
        click(handle, cx, "transfer-photo");
        wait_for(handle, cx, "replace-photo").await;
        assert_eq!(read_tags(), ["film", "mexico"]);
        return;
    }

    let catalog = Catalog::new();
    catalog
        .seed("INSERT INTO tags (id, name, created_at, updated_at) VALUES ('film', 'film', 0, 0)");
    let home = catalog.dir.path();
    fixture_exiftool(home);
    source_jpeg(home, "new.jpg", (12, 8));
    source_jpeg(home, "replacement.jpg", (16, 9));
    let requests = run_with_storage(&catalog, "upload_the_selected_set", "new", |_| None);
    assert_eq!(
        requests.iter().filter(|r| r.method == "PUT").count(),
        2 * VARIANTS.len()
    );
    assert_eq!(catalog.only_photo().2, "replacement.jpg");
}

const PARITY_TEST: &str = "measurements_remain_available_after_upload";

#[gpui_kit::test]
#[ignore = "requires the CLI binary; see README"]
async fn measurements_remain_available_after_upload(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let step = env::var("DESKTOP_TEST_PHOTO_STEP").unwrap();
        let home = env::current_dir().unwrap();
        let handle = open_photos(&db_url, cx).await;
        match step.as_str() {
            "new" => {
                click(handle, cx, "new-photo");
                drop_sources(handle, cx, vec![home.join("new.jpg")]);
                wait_for(handle, cx, "preview-heading").await;
                cx.update_window(handle, |_, window, cx| {
                    assert_ne!(
                        window.find("transfer-photo").disabled(),
                        Some(true),
                        "a prepared upload must support explicit transfer"
                    );
                    window.click("photo-upload-title", cx);
                    window.input("New photo title", cx);
                    window.click("photo-upload-tags", cx);
                    window.input("travel,film", cx);
                })
                .unwrap();
                click(handle, cx, "transfer-photo");
                wait_for(handle, cx, "replace-photo").await;
            }
            "replace" => {
                let (id, _, _) = tokio::runtime::Runtime::new()
                    .unwrap()
                    .block_on(only_photo(&db_url));
                wait_for_photo_image(handle, cx, &id, "thumbnail").await;
                open_photo(handle, cx, &id).await;
                click(handle, cx, "replace-photo");
                drop_sources(handle, cx, vec![home.join("replacement.jpg")]);
                wait_for(handle, cx, "preview-heading").await;
                click(handle, cx, "transfer-photo");
                wait_for(handle, cx, "replace-photo").await;
            }
            "cached" => {
                let (id, _, _) = tokio::runtime::Runtime::new()
                    .unwrap()
                    .block_on(only_photo(&db_url));
                wait_for_photo_image(handle, cx, &id, "thumbnail").await;
                open_photo(handle, cx, &id).await;
            }
            "offline" => {
                assert!(env::var_os("AWS_BUCKET_NAME").is_none());
                let (id, _, _) = tokio::runtime::Runtime::new()
                    .unwrap()
                    .block_on(only_photo(&db_url));
                let cli = cli_inspect(&home, &db_url, &id);
                open_photo(handle, cx, &id).await;
                cx.update_window(handle, |_, window, _| {
                    let visible = variant_labels(window, "catalog-variants");
                    let cli_lines = cli
                        .lines()
                        .zip(VARIANTS)
                        .map(|(line, (_, name))| {
                            let (_, measurement) = line.split_once(": ").unwrap();
                            let (dimensions, bytes) = measurement.split_once(", ").unwrap();
                            let (width, height) = dimensions.split_once('x').unwrap();
                            format!("{name}: {width} × {height} px · {bytes}")
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(cli.lines().count(), VARIANTS.len());
                    assert!(window.try_find("measurements-warning").is_none());
                    assert_eq!(visible, cli_lines);
                    assert_eq!(window.find("photo-id").value(), Some(&id[..8]));
                })
                .unwrap();
            }
            _ => panic!("unexpected test step: {step}"),
        }
        if step != "offline" {
            cx.wait_for(handle, Duration::from_secs(8), |window, _| {
                window
                    .within("detail-preview")
                    .try_find("thumbnail")
                    .is_some()
            })
            .await;
        }
        return;
    }

    let catalog = Catalog::new();
    let home = catalog.dir.path();
    fixture_exiftool(home);
    source_jpeg(home, "new.jpg", (12, 8));
    source_jpeg(home, "replacement.jpg", (8, 12));

    let new = transfer(&catalog, "new", None);
    let (id, title, filename) = catalog.only_photo();
    assert_eq!(
        (title.as_str(), filename.as_str()),
        ("New photo title", "new.jpg")
    );
    let original = cli_inspect(home, &catalog.db_url, &id);
    assert_eq!(original, transferred_measurements(&new, &id));
    catalog.run_isolated(PARITY_TEST, "offline", None);

    let original_sm = new
        .iter()
        .find(|(key, _)| key == &format!("{id}_Sm"))
        .unwrap();
    let replacement = transfer(&catalog, "replace", Some(original_sm.1.clone()));
    assert_eq!(
        catalog.only_photo(),
        (id.clone(), title, "replacement.jpg".into())
    );
    let replaced = cli_inspect(home, &catalog.db_url, &id);
    assert_eq!(replaced, transferred_measurements(&replacement, &id));
    assert_ne!(replaced, original);
    catalog.run_isolated(PARITY_TEST, "offline", None);
}

fn cli_inspect(home: &Path, db_url: &str, id: &str) -> String {
    run_cli(home, db_url, &["inspect", "--id", id])
}

fn run_cli(home: &Path, db_url: &str, args: &[&str]) -> String {
    let binary = env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("cli-victorhqc-com");
    let output = Command::new(&binary)
        .env_clear()
        .current_dir(home)
        .env("HOME", home)
        .env("DATABASE_URL", db_url)
        .stdin(Stdio::null())
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("Build {} first: {error}", binary.display()));
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn transfer(catalog: &Catalog, step: &str, original: Option<Vec<u8>>) -> Vec<(String, Vec<u8>)> {
    let expected_gets = if original.is_some() { 2 } else { 1 };
    let requests = with_storage(
        move |_| original.clone(),
        |endpoint| {
            catalog.run_isolated(PARITY_TEST, step, Some(endpoint));
            catalog.run_isolated(PARITY_TEST, "cached", Some(endpoint));
        },
    );
    assert_eq!(
        requests.iter().filter(|r| r.method == "GET").count(),
        expected_gets
    );
    let received: Vec<_> = requests
        .into_iter()
        .filter(|request| request.method == "PUT")
        .map(|request| (request.key, request.body))
        .collect();
    assert_eq!(received.len(), VARIANTS.len());
    received
}

fn run_with_storage(
    catalog: &Catalog,
    test: &str,
    step: &str,
    get: impl FnMut(&str) -> Option<Vec<u8>> + Send + 'static,
) -> Vec<StorageRequest> {
    with_storage(get, |endpoint| {
        catalog.run_isolated(test, step, Some(endpoint))
    })
}

fn with_storage(
    mut get: impl FnMut(&str) -> Option<Vec<u8>> + Send + 'static,
    run: impl FnOnce(&str),
) -> Vec<StorageRequest> {
    let requests = with_bucket_storage(move |_, key| get(key), run);
    assert!(requests.iter().all(|r| r.bucket == TEST_BUCKET));
    requests
}

fn with_bucket_storage(
    mut get: impl FnMut(&str, &str) -> Option<Vec<u8>> + Send + 'static,
    run: impl FnOnce(&str),
) -> Vec<StorageRequest> {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = format!("http://{}", socket.local_addr().unwrap());
    socket.set_nonblocking(true).unwrap();
    let (done, wait) = mpsc::channel::<()>();
    let storage = thread::spawn(move || {
        let mut received: Vec<StorageRequest> = Vec::new();
        loop {
            match socket.accept() {
                Ok((stream, _)) => {
                    let request = serve_storage_request(stream, |bucket, key| {
                        received
                            .iter()
                            .rev()
                            .find(|r| r.method == "PUT" && r.bucket == bucket && r.key == key)
                            .map(|r| r.body.clone())
                            .or_else(|| get(bucket, key))
                    });
                    received.push(request);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if wait.recv_timeout(Duration::from_millis(5))
                        != Err(mpsc::RecvTimeoutError::Timeout)
                    {
                        return received;
                    }
                }
                Err(error) => panic!("{error}"),
            }
        }
    });
    run(&endpoint);
    drop(done);
    storage.join().unwrap()
}

struct StorageRequest {
    method: String,
    bucket: String,
    key: String,
    body: Vec<u8>,
}

fn serve_storage_request(
    stream: TcpStream,
    get: impl FnOnce(&str, &str) -> Option<Vec<u8>>,
) -> StorageRequest {
    // macOS inherits nonblocking mode from the listener.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).unwrap();
    let mut request = line.split_whitespace();
    let method = request.next().unwrap().to_owned();
    let (bucket, key) = request
        .next()
        .unwrap()
        .split('?')
        .next()
        .unwrap()
        .strip_prefix('/')
        .unwrap()
        .split_once('/')
        .unwrap();
    let bucket = bucket.to_owned();
    let key = key.to_owned();
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(stream.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (header, value) = line.split_once(':').unwrap();
        if header.eq_ignore_ascii_case("content-length") {
            length = Some(value.trim().parse().unwrap());
        }
    }
    let mut body = vec![
        0;
        if method == "PUT" {
            length.expect("PUT contains no content-length")
        } else {
            assert_eq!(method, "GET");
            0
        }
    ];
    stream.read_exact(&mut body).unwrap();
    let response = if method == "GET" {
        get(&bucket, &key)
    } else {
        Some(Vec::new())
    };
    let status = if response.is_some() {
        "200 OK"
    } else {
        "404 Not Found"
    };
    let response = response.unwrap_or_default();
    let socket = stream.get_mut();
    write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.len(),
    )
    .unwrap();
    socket.write_all(&response).unwrap();
    StorageRequest {
        method,
        bucket,
        key,
        body,
    }
}

fn transferred_measurements(received: &[(String, Vec<u8>)], id: &str) -> String {
    use std::fmt::Write as _;
    let mut measurements = String::new();
    for (variant, _) in VARIANTS {
        let (size, kind) = variant.split_once('-').unwrap();
        let key = if kind == "Webp" {
            format!("{id}_Webp_{size}")
        } else {
            format!("{id}_{size}")
        };
        let (_, body) = received
            .iter()
            .find(|(received_key, _)| received_key == &key)
            .unwrap_or_else(|| panic!("missing PUT for {key}"));
        let image = image::load_from_memory(body).unwrap();
        writeln!(
            &mut measurements,
            "{size} {kind}: {}x{}, {} bytes",
            image.width(),
            image.height(),
            body.len()
        )
        .unwrap();
    }
    measurements
}
