#![cfg(target_os = "macos")]

use core_victorhqc_com::{
    db::migrate,
    photo::prepare_photo,
    sqlx::{self, SqlitePool, sqlite::SqliteConnectOptions},
};
use gpui_kit::{
    AnyWindowHandle, AppContext, TestAppContext, Window,
    base::Root,
    px, size,
    test::{TestAppContextExt, TestWindowExt},
};
use image::{Rgb, RgbImage};
use std::{
    env, fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(240);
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
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let pool = SqlitePool::connect(&self.db_url).await.unwrap();

            sqlx::query(
                "INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
                 VALUES ('photo-1', 'An older photo', 'old.jpg', 'JPEG', 0, 0)",
            )
            .execute(&pool)
            .await
            .unwrap();

            pool.close().await;
        });
    }

    fn run_isolated(&self, test: &str, step: &str, endpoint: Option<&str>) {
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
        if let Some(endpoint) = endpoint {
            command
                .env("AWS_ENDPOINT_URL", endpoint)
                .env("AWS_ENDPOINT_URL_S3", endpoint)
                .env("AWS_BUCKET_NAME", "desktop-photo-test")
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

    fn assert_no_storage_access(&self, test: &str, step: &str) {
        let storage = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        storage.set_nonblocking(true).unwrap();
        self.run_isolated(
            test,
            step,
            Some(&format!("http://{}", storage.local_addr().unwrap())),
        );
        assert_eq!(
            storage.accept().unwrap_err().kind(),
            ErrorKind::WouldBlock,
            "{test} contacted storage"
        );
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

async fn open_photos(db_url: &str, cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(desktop::init);
    let handle = cx
        .open_window(size(px(820.), px(620.)), |window, cx| {
            let view = desktop::catalog_view(db_url.to_owned(), "en", window, cx);
            Root::new(view, window, cx)
        })
        .into();
    wait_for(handle, cx, "add-collection").await;
    click(handle, cx, "show-photos");
    wait_for(handle, cx, "new-photo").await;
    handle
}

fn click(handle: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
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
    wait_for(handle, cx, "storage-status").await;
}

fn variant_labels(window: &mut Window, table: &'static str) -> Vec<String> {
    VARIANTS
        .iter()
        .map(|(id, _)| {
            let row = window.within(table).find(format!("variant-{id}"));
            assert!(row.visible(), "{id} is not visible in {table}");
            row.value().unwrap().to_owned()
        })
        .collect()
}

#[gpui_kit::test]
async fn browse_the_catalog_offline(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let handle = open_photos(&db_url, cx).await;
        open_photo(handle, cx, "photo-1").await;

        cx.update_window(handle, |_, window, _| {
            assert_eq!(window.find("photo-title").value(), Some("An older photo"));
            assert_eq!(
                variant_labels(window, "catalog-variants"),
                VARIANTS.map(|(_, name)| format!("{name}: not recorded"))
            );
            assert_eq!(
                window.find("storage-status").value(),
                Some("Expected variants from the local catalog. S3 objects were not checked.")
            );
        })
        .unwrap();
        return;
    }

    let catalog = Catalog::new();
    catalog.seed_legacy_photo();
    catalog.assert_no_storage_access("browse_the_catalog_offline", "legacy");
}

fn source_jpeg(dir: &Path, name: &str, dimensions: (u32, u32)) -> PathBuf {
    let path = dir.join(name);
    RgbImage::from_pixel(dimensions.0, dimensions.1, Rgb([40, 80, 120]))
        .save(&path)
        .unwrap();
    path
}

fn fixture_exiftool(dir: &Path) {
    let exiftool = dir.join("deps/exiftool");
    fs::create_dir_all(&exiftool).unwrap();
    fs::write(
        exiftool.join("exiftool"),
        r#"print <<'JSON';
[{"Model":"M11","Make":"LEICA","Aperture":2.8,"ShutterSpeed":"1/2000","ISO":800,"FocalLength":"23.0 mm","FocalLength35efl":"23.0 mm (35 mm equivalent: 35.0 mm)"}]
JSON
"#,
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

#[gpui_kit::test]
async fn inspect_the_outputs_before_transfer(cx: &mut TestAppContext) {
    if let Ok(db_url) = env::var("DESKTOP_TEST_PHOTO_CATALOG") {
        let source = env::current_dir().unwrap().join("preview.jpg");
        let expected: Vec<_> = prepare_photo(&source)
            .unwrap()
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
        for replace in [false, true] {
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
    catalog.assert_no_storage_access("inspect_the_outputs_before_transfer", "preview");
    assert_eq!(
        catalog.only_photo(),
        ("photo-1".into(), "An older photo".into(), "old.jpg".into())
    );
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
                choose_source(handle, cx, home.join("new.jpg")).await;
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
                wait_for(handle, cx, "upload-complete").await;
            }
            "replace" => {
                let (id, _, _) = tokio::runtime::Runtime::new()
                    .unwrap()
                    .block_on(only_photo(&db_url));
                open_photo(handle, cx, &id).await;
                click(handle, cx, "replace-photo");
                choose_source(handle, cx, home.join("replacement.jpg")).await;
                click(handle, cx, "transfer-photo");
                wait_for(handle, cx, "upload-complete").await;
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
                    assert_eq!(visible, cli_lines);
                    assert_eq!(window.find("photo-id").value(), Some(id.as_str()));
                })
                .unwrap();
            }
            _ => panic!("unexpected test step: {step}"),
        }
        return;
    }

    let catalog = Catalog::new();
    let home = catalog.dir.path();
    fixture_exiftool(home);
    source_jpeg(home, "new.jpg", (12, 8));
    source_jpeg(home, "replacement.jpg", (8, 12));

    let new = transfer(&catalog, "new");
    let (id, title, filename) = catalog.only_photo();
    assert_eq!(
        (title.as_str(), filename.as_str()),
        ("New photo title", "new.jpg")
    );
    let original = cli_inspect(home, &catalog.db_url, &id);
    assert_eq!(original, transferred_measurements(&new, &id));
    catalog.run_isolated(PARITY_TEST, "offline", None);

    let replacement = transfer(&catalog, "replace");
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
        .args(["inspect", "--id", id])
        .output()
        .unwrap_or_else(|error| panic!("Build {} first: {error}", binary.display()));
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn transfer(catalog: &Catalog, step: &str) -> Vec<(String, Vec<u8>)> {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = format!("http://{}", socket.local_addr().unwrap());
    socket.set_nonblocking(true).unwrap();
    let storage = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut received = Vec::new();
        while received.len() < VARIANTS.len() {
            match socket.accept() {
                Ok((stream, _)) => received.push(serve_put(stream)),
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "timed out waiting for PUTs");
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        }
        received
    });
    catalog.run_isolated(PARITY_TEST, step, Some(&endpoint));
    storage.join().unwrap()
}

fn serve_put(stream: TcpStream) -> (String, Vec<u8>) {
    // macOS inherits nonblocking mode from the listener.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).unwrap();
    let mut request = line.split_whitespace();
    assert_eq!(request.next(), Some("PUT"));
    let key = request
        .next()
        .unwrap()
        .split('?')
        .next()
        .unwrap()
        .strip_prefix("/desktop-photo-test/")
        .unwrap()
        .to_owned();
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
    let mut body = vec![0; length.expect("PUT contains no content-length")];
    stream.read_exact(&mut body).unwrap();
    stream
        .get_mut()
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .unwrap();
    (key, body)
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
