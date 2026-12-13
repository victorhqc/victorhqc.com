#[cfg(unix)]
mod support;

use core_victorhqc_com::{
    db::migrate,
    sqlx::{self, SqlitePool, sqlite::SqliteConnectOptions},
};
use std::{
    io::ErrorKind,
    net::Ipv4Addr,
    process::{Output, Stdio},
    time::Duration,
};
use tempfile::TempDir;
use tokio::{net::TcpListener, process::Command, time::timeout};

struct Catalog {
    dir: TempDir,
    db_url: String,
    pool: SqlitePool,
}

impl Catalog {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.db");
        let db_url = format!("sqlite:{}", path.display());

        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true),
        )
        .await
        .unwrap();

        migrate(&pool).await.unwrap();

        Self { dir, db_url, pool }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cli-victorhqc-com"));

        command
            .current_dir(self.dir.path())
            .env_clear()
            .env("HOME", self.dir.path())
            .env("DATABASE_URL", &self.db_url)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .args(args);
        command
    }

    async fn seed_photo(&self) {
        sqlx::query(
            "INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
             VALUES ('photo-1', 'An older photo', 'old.jpg', 'JPEG', 0, 0)",
        )
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

fn configure_test_storage(command: &mut Command, s3: &TcpListener) {
    let endpoint = format!("http://{}", s3.local_addr().unwrap());
    command
        .env("AWS_ENDPOINT_URL", &endpoint)
        .env("AWS_ENDPOINT_URL_S3", &endpoint)
        .env("AWS_BUCKET_NAME", "photo-upload-test")
        .env("AWS_REGION", "us-east-1")
        .env("AWS_ACCESS_KEY_ID", "test-access-key")
        .env("AWS_SECRET_ACCESS_KEY", "test-secret-key")
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .env("AWS_MAX_ATTEMPTS", "1");
}

#[tokio::test]
async fn inspect_an_older_entry_without_network_access() {
    let catalog = Catalog::new().await;
    catalog.seed_photo().await;
    let s3 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let mut command = catalog.command(&["inspect", "--id", "photo-1"]);
    configure_test_storage(&mut command, &s3);
    let output = timeout(Duration::from_secs(10), command.output())
        .await
        .expect("inspect did not exit")
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "HdPlus Jpeg: not recorded",
            "HdPlus Webp: not recorded",
            "Hd Jpeg: not recorded",
            "Hd Webp: not recorded",
            "Md Jpeg: not recorded",
            "Md Webp: not recorded",
            "Sm Jpeg: not recorded",
            "Sm Webp: not recorded",
        ],
    );
    assert_eq!(
        s3.into_std().unwrap().accept().unwrap_err().kind(),
        ErrorKind::WouldBlock,
        "inspection contacted S3",
    );
}

#[cfg(unix)]
mod transfers {
    use super::*;
    use image::{Rgb, RgbImage};
    use serde_json::{Value, json};
    use std::fs::{self, File};
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpStream,
    };

    const REJECTED_SUFFIX: &str = "_Sm";

    struct Request {
        method: String,
        key: String,
        body: Vec<u8>,
        rejected: bool,
    }

    struct Transfer {
        output: Output,
        requests: Vec<Request>,
        before_transfer: String,
    }

    impl Catalog {
        fn source(&self, filename: &str, width: u32, height: u32) {
            self.source_with_camera(
                filename,
                width,
                height,
                json!({"Model":"M11","Make":"LEICA"}),
            );
        }

        fn source_with_camera(&self, filename: &str, width: u32, height: u32, mut metadata: Value) {
            let properties = metadata.as_object_mut().unwrap();
            properties.extend(
                json!({
                    "Aperture": 2.8,
                    "ShutterSpeed": "1/2000",
                    "ISO": 800,
                    "FocalLength": "23.0 mm",
                    "FocalLength35efl": "23.0 mm (35 mm equivalent: 35.0 mm)",
                })
                .as_object()
                .unwrap()
                .clone(),
            );

            let dir = self.dir.path();
            let exiftool = dir.join("deps/exiftool");
            fs::create_dir_all(&exiftool).unwrap();
            fs::write(
                exiftool.join("exiftool"),
                format!("print <<'JSON';\n[{metadata}]\nJSON\n"),
            )
            .unwrap();
            RgbImage::from_pixel(width, height, Rgb([40, 80, 120]))
                .save(dir.join(filename))
                .unwrap();
        }

        async fn transfer(
            &self,
            args: &[&str],
            stdin: Option<&str>,
            reject: Option<&str>,
        ) -> Transfer {
            let s3 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let mut command = self.command(args);
            configure_test_storage(&mut command, &s3);
            command.env("PATH", "/usr/bin:/bin");
            if let Some(input) = stdin {
                let path = self.dir.path().join("stdin");
                fs::write(&path, input).unwrap();
                command.stdin(File::open(path).unwrap());
            }
            let stdout = self.dir.path().join("stdout");
            command
                .stdout(File::create(&stdout).unwrap())
                .stderr(Stdio::piped());

            timeout(Duration::from_secs(60), async {
                let output = command.spawn().unwrap().wait_with_output();
                tokio::pin!(output);
                let mut requests = Vec::new();
                let mut before_transfer = String::new();
                let mut output = loop {
                    tokio::select! {
                        connection = s3.accept() => {
                            if requests.is_empty() {
                                before_transfer = fs::read_to_string(&stdout).unwrap();
                            }
                            requests.push(serve(connection.unwrap().0, reject).await);
                        }
                        result = &mut output => break result.unwrap(),
                    }
                };
                output.stdout = fs::read(stdout).unwrap();
                Transfer {
                    output,
                    requests,
                    before_transfer,
                }
            })
            .await
            .expect("transfer command did not exit")
        }
    }

    async fn serve(stream: TcpStream, reject: Option<&str>) -> Request {
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        let mut request = line.split_whitespace();
        let method = request.next().unwrap().to_owned();
        let key = request
            .next()
            .unwrap()
            .split('?')
            .next()
            .unwrap()
            .strip_prefix("/photo-upload-test/")
            .unwrap()
            .to_owned();
        let mut length = 0;
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (header, value) = line.split_once(':').unwrap();
            if header.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        stream.read_exact(&mut body).await.unwrap();
        let rejected = method == "PUT" && reject.is_some_and(|suffix| key.ends_with(suffix));
        let (status, response) = if rejected {
            (
                "403 Forbidden",
                "<Error><Code>AccessDenied</Code><Message>fixture rejected a variant</Message></Error>",
            )
        } else {
            ("200 OK", "")
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        Request {
            method,
            key,
            body,
            rejected,
        }
    }

    fn assert_transfer_failure(output: &Output, requests: &[Request]) {
        let keys: Vec<_> = requests.iter().map(|r| (&r.method, &r.key)).collect();
        assert!(
            requests.iter().any(|r| r.rejected),
            "no variant rejected in {keys:?}: {output:?}"
        );
        assert!(requests.iter().any(|r| r.method == "PUT"
            && !r.key.ends_with(REJECTED_SUFFIX)
            && !r.body.is_empty()
            && !r.rejected));
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("Failed to upload Jpeg photo of type Sm"),
            "{output:?}",
        );
    }

    #[tokio::test]
    async fn a_failed_transfer_does_not_publish_new_measurements_to_sqlite_for_create() {
        let catalog = Catalog::new().await;
        catalog.source("source.jpg", 12, 8);
        let transfer = catalog
            .transfer(
                &["create", "--source", "source.jpg"],
                Some("A new photo\ntravel\n"),
                Some(REJECTED_SUFFIX),
            )
            .await;

        assert_transfer_failure(&transfer.output, &transfer.requests);
        for table in ["photos", "photo_variant_measurements", "exif_metas", "tags"] {
            let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&catalog.pool)
                .await
                .unwrap();
            assert_eq!(count, 0, "{table} contains a failed upload");
        }
    }

    async fn inspect(catalog: &Catalog, id: &str) -> String {
        let output = timeout(
            Duration::from_secs(10),
            catalog.command(&["inspect", "--id", id]).output(),
        )
        .await
        .expect("inspect did not exit")
        .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn transferred_measurements(transfer: &Transfer, id: &str) -> String {
        assert!(transfer.output.status.success(), "{:?}", transfer.output);
        assert_eq!(transfer.requests.len(), 8);
        let mut measurements = String::new();
        for size in ["HdPlus", "Hd", "Md", "Sm"] {
            for (format, infix) in [("Jpeg", ""), ("Webp", "_Webp")] {
                let key = format!("{id}{infix}_{size}");
                let request = transfer
                    .requests
                    .iter()
                    .find(|request| request.method == "PUT" && request.key == key)
                    .unwrap_or_else(|| panic!("missing PUT for {key}"));
                let image = image::load_from_memory(&request.body).unwrap();
                measurements.push_str(&format!(
                    "{size} {format}: {}x{}, {} bytes\n",
                    image.width(),
                    image.height(),
                    request.body.len(),
                ));
            }
        }
        assert_eq!(transfer.before_transfer, measurements);
        measurements
    }

    async fn upload_fixture(catalog: &Catalog) -> (String, Transfer) {
        catalog.source("source.jpg", 12, 8);
        let transfer = catalog
            .transfer(
                &[
                    "create",
                    "--source",
                    "source.jpg",
                    "--title",
                    "New photo",
                    "--tags",
                    "Travel",
                ],
                None,
                None,
            )
            .await;
        assert!(transfer.output.status.success(), "{:?}", transfer.output);
        let id = sqlx::query_scalar("SELECT id FROM photos")
            .fetch_one(&catalog.pool)
            .await
            .unwrap();
        (id, transfer)
    }

    #[tokio::test]
    async fn distinguish_editorial_changes_from_replacements_records_the_uploaded_sm_jpeg() {
        use sha2::{Digest, Sha256};

        let catalog = Catalog::new().await;
        let (id, original) = upload_fixture(&catalog).await;
        let digest = async || {
            sqlx::query_scalar::<_, Vec<u8>>(
                "SELECT sha256 FROM photo_variant_measurements
                 WHERE photo_id = ? AND size = 'Sm' AND format = 'Jpeg'",
            )
            .bind(&id)
            .fetch_one(&catalog.pool)
            .await
            .unwrap()
        };
        let uploaded = |transfer: &Transfer| {
            let sm = transfer
                .requests
                .iter()
                .find(|r| r.key == format!("{id}_Sm"))
                .unwrap();
            Sha256::digest(&sm.body).to_vec()
        };
        let before = uploaded(&original);
        assert_eq!(digest().await, before);
        catalog.source("source.jpg", 8, 12);
        let args = ["re-upload", "--id", &id, "--source", "source.jpg"];
        let failed = catalog.transfer(&args, None, Some(REJECTED_SUFFIX)).await;
        assert_transfer_failure(&failed.output, &failed.requests);
        assert_eq!(digest().await, before);
        let replacement = catalog.transfer(&args, None, None).await;
        assert!(
            replacement.output.status.success(),
            "{:?}",
            replacement.output
        );
        assert_ne!(uploaded(&replacement), before);
        assert_eq!(digest().await, uploaded(&replacement));
    }

    #[tokio::test]
    async fn upload_a_new_photo_without_prompts() {
        let catalog = Catalog::new().await;
        let (id, transfer) = upload_fixture(&catalog).await;
        let (title, tag): (String, String) = sqlx::query_as(
            "SELECT photos.title, tags.name FROM photos
             JOIN photo_tags ON photo_tags.photo_id = photos.id
             JOIN tags ON photo_tags.tag_id = tags.id
             WHERE photos.id = ?",
        )
        .bind(&id)
        .fetch_one(&catalog.pool)
        .await
        .unwrap();
        assert_eq!(title, "New photo");
        assert_eq!(tag, "travel");
        assert_eq!(
            inspect(&catalog, &id).await,
            transferred_measurements(&transfer, &id),
        );
    }

    #[tokio::test]
    async fn a_failed_transfer_does_not_publish_new_measurements_to_sqlite_for_re_upload() {
        let catalog = Catalog::new().await;
        let (id, original) = upload_fixture(&catalog).await;
        let before = transferred_measurements(&original, &id);
        assert_eq!(inspect(&catalog, &id).await, before);

        catalog.source("replacement.jpg", 8, 12);
        let transfer = catalog
            .transfer(
                &["re-upload", "--id", &id, "--source", "replacement.jpg"],
                None,
                Some(REJECTED_SUFFIX),
            )
            .await;

        assert_transfer_failure(&transfer.output, &transfer.requests);
        assert!(
            transfer
                .requests
                .iter()
                .all(|request| request.method == "PUT")
        );
        assert_eq!(inspect(&catalog, &id).await, before);
        let filename: String = sqlx::query_scalar("SELECT filename FROM photos")
            .fetch_one(&catalog.pool)
            .await
            .unwrap();
        assert_eq!(filename, "source.jpg");
    }

    #[tokio::test]
    async fn check_replacement_before_transfer() {
        let catalog = Catalog::new().await;
        let (id, original) = upload_fixture(&catalog).await;
        sqlx::query("UPDATE collections SET source_tag = 'travel' WHERE is_landing")
            .execute(&catalog.pool)
            .await
            .unwrap();
        catalog.source("portrait.jpg", 8, 12);
        let mut args = vec![
            "re-upload",
            "--id",
            &id,
            "--source",
            "portrait.jpg",
            "--non-interactive",
        ];
        let denied = catalog.transfer(&args, None, None).await;
        assert!(
            denied.requests.is_empty(),
            "transferred {} variants",
            denied.requests.len()
        );
        support::assert_homepage_refusal(&denied.output);
        assert_eq!(
            inspect(&catalog, &id).await,
            transferred_measurements(&original, &id)
        );
        let photo = async || {
            sqlx::query_as::<_, (String, String)>(
                "SELECT filename, orientation FROM photos WHERE id = ?",
            )
            .bind(&id)
            .fetch_one(&catalog.pool)
            .await
            .unwrap()
        };
        assert_eq!(photo().await, ("source.jpg".into(), "landscape".into()));
        args.push("--allow-empty-homepage");
        let confirmed = catalog.transfer(&args, None, None).await;
        let measurements = transferred_measurements(&confirmed, &id);
        assert_eq!(
            String::from_utf8_lossy(&denied.output.stdout),
            measurements,
            "expected only the prepared variant measurements, not an interactive prompt"
        );
        assert_eq!(inspect(&catalog, &id).await, measurements);
        assert_eq!(photo().await, ("portrait.jpg".into(), "portrait".into()));
    }

    #[tokio::test]
    async fn check_replacement_before_transfer_when_another_landing_landscape_remains() {
        let catalog = Catalog::new().await;
        catalog.seed_photo().await;
        sqlx::raw_sql(
            "INSERT INTO tags (id, name, created_at, updated_at)
             SELECT 'landing', source_tag, 0, 0 FROM collections WHERE is_landing;
             INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
             VALUES ('second', 'Second', 'second.jpg', 'JPEG', 0, 0);
             INSERT INTO photo_tags (id, tag_id, photo_id)
             VALUES ('a', 'landing', 'photo-1'), ('b', 'landing', 'second');",
        )
        .execute(&catalog.pool)
        .await
        .unwrap();
        catalog.source("portrait.jpg", 8, 12);
        let transfer = catalog
            .transfer(
                &[
                    "re-upload",
                    "--id",
                    "photo-1",
                    "--source",
                    "portrait.jpg",
                    "--non-interactive",
                ],
                None,
                None,
            )
            .await;
        let measurements = transferred_measurements(&transfer, "photo-1");
        assert!(
            transfer.output.stderr.is_empty(),
            "unexpected warning: {}",
            String::from_utf8_lossy(&transfer.output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&transfer.output.stdout),
            format!("{measurements}Photo ID: photo-1\n")
        );
        assert_eq!(inspect(&catalog, "photo-1").await, measurements);
    }

    #[tokio::test]
    async fn re_upload_updates_the_existing_photo() {
        let catalog = Catalog::new().await;
        let (id, original) = upload_fixture(&catalog).await;
        let before = transferred_measurements(&original, &id);
        assert_eq!(inspect(&catalog, &id).await, before);

        catalog.source_with_camera(
            "replacement.jpg",
            8,
            12,
            json!({"Model":"X-T5", "Make":"FUJIFILM", "FilmMode":"Provia"}),
        );
        let replacement = catalog
            .transfer(
                &[
                    "re-upload",
                    "--id",
                    &id,
                    "--source",
                    "replacement.jpg",
                    "--non-interactive",
                    "--recipe-name",
                    "A new recipe",
                ],
                None,
                None,
            )
            .await;
        let expected = transferred_measurements(&replacement, &id);
        assert_ne!(expected, before);
        assert_eq!(inspect(&catalog, &id).await, expected);
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT photos.id, photos.filename, fuji_recipes.name FROM photos
             JOIN exif_metas ON photos.id = exif_metas.photo_id
             JOIN fuji_recipes ON exif_metas.fuji_recipe_id = fuji_recipes.id",
        )
        .fetch_all(&catalog.pool)
        .await
        .unwrap();
        assert_eq!(
            rows,
            [(id, "replacement.jpg".into(), "A new recipe".into())]
        );
    }
}
