mod support;

use core_victorhqc_com::{
    db::migrate,
    models::collection::{Collection, Error as CollectionError},
    sqlx::{self, SqlitePool, sqlite::SqliteConnectOptions},
};
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    net::Ipv4Addr,
    process::{Command, Output, Stdio},
    time::Duration,
};
use tempfile::TempDir;
use tokio::{net::TcpListener, time::timeout};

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
        sqlx::raw_sql(
            "DELETE FROM collections;
             INSERT INTO collections (slug, title, source_tag, navigation_position, is_landing)
             VALUES ('portfolio', 'Portfolio', 'portfolio', 0, TRUE);
             INSERT INTO tags (id, name, created_at, updated_at, deleted) VALUES
                 ('tag-travel', 'travel', 0, 0, FALSE), ('tag-retired', 'retired', 0, 0, TRUE);
             INSERT INTO photos (id, title, filename, filetype, created_at, updated_at)
             VALUES ('photo-1', 'A photo', 'photo.jpg', 'JPEG', 0, 0);
             INSERT INTO photo_tags (id, tag_id, photo_id) VALUES ('link-1', 'tag-travel', 'photo-1');",
        )
        .execute(&pool)
        .await
        .unwrap();
        Self { dir, db_url, pool }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cli-victorhqc-com"));
        command
            .current_dir(self.dir.path())
            .env_clear()
            .env("DATABASE_URL", &self.db_url)
            .stdin(Stdio::null())
            .args(args);
        command
    }

    fn create_command(&self, title: &str, slug: &str, tag: &str, position: &str) -> Command {
        self.command(&[
            "collection",
            "create",
            "--title",
            title,
            "--slug",
            slug,
            "--source-tag",
            tag,
            "--position",
            position,
        ])
    }

    fn create(&self, title: &str, slug: &str, tag: &str, position: &str) -> Output {
        self.create_command(title, slug, tag, position)
            .output()
            .unwrap()
    }

    fn set_landing(&self, slug: &str) -> Command {
        self.command(&["collection", "set-landing", "--slug", slug])
    }

    fn delete(&self, slug: &str) -> Command {
        self.command(&["collection", "delete", "--slug", slug])
    }

    fn list(&self) -> Value {
        let output = self.command(&["collection", "list"]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    async fn retired_slugs(&self) -> Vec<String> {
        let mut conn = self.pool.acquire().await.unwrap();
        Collection::retired_slugs(&mut conn).await.unwrap()
    }

    async fn tags(&self) -> Vec<(String, String, bool)> {
        sqlx::query_as("SELECT id, name, deleted FROM tags ORDER BY id")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    async fn photo_tags(&self) -> Vec<(String, String, String)> {
        sqlx::query_as("SELECT id, tag_id, photo_id FROM photo_tags ORDER BY id")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn retire_a_non_landing_collection() {
    let catalog = Catalog::new().await;
    let mut conn = catalog.pool.acquire().await.unwrap();
    support::seed_recorded_metadata(&mut conn).await;
    sqlx::raw_sql(
        "INSERT INTO collections (slug, title, source_tag, navigation_position)
         VALUES ('trips', 'Trips', 'travel', 1), ('film', 'Film', 'film', 2),
                ('street', 'Street', 'street', 3);
         INSERT INTO tags (id, name, created_at, updated_at) VALUES ('film', 'film', 0, 0);
         INSERT INTO photos (id, title, filename, filetype, created_at, updated_at, orientation, description)
         VALUES ('shared', 'Shared', 'shared.jpg', 'JPEG', 10, 20, 'portrait', 'In Berlin');
         INSERT INTO photo_tags (id, tag_id, photo_id)
         VALUES ('link-2', 'tag-travel', 'shared'), ('link-3', 'film', 'shared');
         UPDATE photos SET description = 'At dusk' WHERE id = 'photo-1';
         CREATE TEMP TABLE photos_before AS SELECT * FROM photos;",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    let tags = catalog.tags().await;
    let links = catalog.photo_tags().await;
    let mut expected = catalog.list();
    expected.as_array_mut().unwrap().remove(1);
    expected[1]["navigation_position"] = json!(1);
    expected[2]["navigation_position"] = json!(2);

    let mut delete = catalog.delete("trips");
    delete.arg("--confirm");
    assert_no_s3_contact("delete", delete).await;
    assert_eq!(catalog.list(), expected);
    assert_eq!(catalog.tags().await, tags);
    assert_eq!(catalog.photo_tags().await, links);
    let photos_changed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT * FROM photos_before EXCEPT SELECT * FROM photos)",
    )
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert!(
        !photos_changed,
        "retirement changed or removed photo metadata"
    );
    support::assert_recorded_metadata_preserved(&mut conn).await;
    let photos: Vec<String> =
        sqlx::query_scalar("SELECT id FROM photos WHERE NOT deleted ORDER BY id")
            .fetch_all(&catalog.pool)
            .await
            .unwrap();
    assert_eq!(photos, ["photo-1", "shared"]);

    let mut members = Vec::new();
    for collection in Collection::list(&mut conn).await.unwrap() {
        for photo in collection.members(&mut conn, None).await.unwrap() {
            members.push((collection.slug.clone(), photo.id));
        }
    }
    assert_eq!(members, [("film".into(), "shared".into())]);

    Collection::reorder(&mut conn, "street", 0).await.unwrap();
    assert_eq!(catalog.list()[0]["slug"], "street");
    let created = catalog.create("Travel", "travel", "travel", "1");
    assert!(created.status.success(), "{created:?}");
    assert_eq!(catalog.list()[1]["slug"], "travel");
}

#[tokio::test]
async fn reserve_retired_slugs() {
    let catalog = Catalog::new().await;
    let before = catalog.list();
    let created = catalog.create("Travel", "trips", "travel", "0");
    assert!(created.status.success(), "{created:?}");
    let deleted = catalog.delete("trips").arg("--confirm").output().unwrap();
    assert!(deleted.status.success(), "{deleted:?}");
    catalog.pool.close().await;

    let reused = catalog.create("Other", "trips", "travel", "0");
    assert!(!reused.status.success(), "{reused:?}");
    assert!(String::from_utf8_lossy(&reused.stderr).contains("already in use"));
    assert_eq!(catalog.list(), before);

    let pool = SqlitePool::connect(&catalog.db_url).await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    let error = Collection::append(&mut conn, "Other", "trips", "travel")
        .await
        .unwrap_err();
    assert!(matches!(error, CollectionError::SlugInUse { .. }));
    assert_eq!(catalog.list(), before);
    Collection::append(&mut conn, "Other", "new-trips", "travel")
        .await
        .unwrap();
    assert_eq!(catalog.list()[1]["slug"], "new-trips");
}

#[tokio::test]
async fn protect_the_landing_collection_and_unconfirmed_changes() {
    let catalog = Catalog::new().await;
    let created = catalog.create("Travel", "trips", "travel", "1");
    assert!(created.status.success(), "{created:?}");
    let before = catalog.list();
    let landing = before[0]["slug"].as_str().unwrap();

    let unconfirmed = catalog.delete("trips").output().unwrap();
    assert!(!unconfirmed.status.success());
    assert!(unconfirmed.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&unconfirmed.stderr),
        "Error: Confirm deletion of collection 'trips' with --confirm.\n"
    );
    assert_eq!(catalog.list(), before);
    assert!(
        catalog.retired_slugs().await.is_empty(),
        "unconfirmed deletion reserved a slug"
    );

    let mut delete = catalog.delete(landing);
    delete.arg("--confirm");
    let refused = delete.output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("landing collection"));
    assert_eq!(catalog.list(), before);
    assert!(
        catalog.retired_slugs().await.is_empty(),
        "landing refusal reserved a slug"
    );

    let transferred = catalog.set_landing("trips").output().unwrap();
    assert!(transferred.status.success(), "{transferred:?}");
    let confirmed = delete.output().unwrap();
    assert!(confirmed.status.success(), "{confirmed:?}");
    let remaining = catalog.list();
    assert_eq!(remaining.as_array().unwrap().len(), 1);
    assert_eq!(remaining[0]["slug"], "trips");
    assert_eq!(remaining[0]["is_landing"], true);
    assert_eq!(catalog.retired_slugs().await, [landing]);
}

#[tokio::test]
async fn rename_without_changing_membership() {
    let catalog = Catalog::new().await;
    assert!(
        catalog
            .create("Travel", "trips", "travel", "1")
            .status
            .success()
    );
    let mut expected = catalog.list();
    let edit = catalog.command(&[
        "collection",
        "edit",
        "--slug",
        "trips",
        "--title",
        "Journeys",
    ]);
    assert_no_s3_contact("edit", edit).await;
    expected[1]["title"] = json!("Journeys");
    assert_eq!(catalog.list(), expected);
    let mut conn = catalog.pool.acquire().await.unwrap();
    let rows = Collection::list(&mut conn).await.unwrap();
    let photos = rows[1].members(&mut conn, None).await.unwrap();
    assert_eq!(
        photos
            .iter()
            .map(|photo| photo.id.as_str())
            .collect::<Vec<_>>(),
        ["photo-1"]
    );
}

#[tokio::test]
async fn apply_the_same_rules_from_the_cli_reject_invalid_edits_atomically() {
    let catalog = Catalog::new().await;
    let collections = catalog.list();
    let tags = catalog.tags().await;
    let photo_tags = catalog.photo_tags().await;
    let slug = collections[0]["slug"].as_str().unwrap();
    for (args, message) in [
        (&["--title", "  "][..], "Enter a title"),
        (
            &["--title", "New", "--source-tag", "missing"],
            "No active source tag",
        ),
        (
            &["--title", "New", "--source-tag", "retired"],
            "No active source tag",
        ),
        (
            &["--title", "New", "--new-slug", "other"],
            "unexpected argument",
        ),
        (&[], "--title"),
    ] {
        let output = catalog
            .command(&["collection", "edit", "--slug", slug])
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{args:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
        assert_eq!(catalog.list(), collections, "{args:?}");
        assert_eq!(catalog.tags().await, tags, "{args:?}");
        assert_eq!(catalog.photo_tags().await, photo_tags, "{args:?}");
    }
}

#[tokio::test]
async fn apply_the_same_rules_from_the_cli_before_losing_homepage_coverage() {
    let catalog = Catalog::new().await;
    sqlx::raw_sql(
        "UPDATE collections SET source_tag = 'travel';
         INSERT INTO tags (id, name, created_at, updated_at) VALUES ('empty', 'empty', 0, 0);",
    )
    .execute(&catalog.pool)
    .await
    .unwrap();
    let mut expected = catalog.list();
    let slug = expected[0]["slug"].as_str().unwrap();
    let mut edit = catalog.command(&[
        "collection",
        "edit",
        "--slug",
        slug,
        "--source-tag",
        "empty",
    ]);
    let refused = edit.output().unwrap();
    support::assert_homepage_refusal(&refused);
    assert!(refused.stdout.is_empty());
    assert_eq!(catalog.list(), expected);
    let confirmed = edit.arg("--allow-empty-homepage").output().unwrap();
    assert!(confirmed.status.success(), "{confirmed:?}");
    expected[0]["source_tag"] = json!("empty");
    assert_eq!(catalog.list(), expected);
    let links: Vec<(String, String)> = sqlx::query_as("SELECT tag_id, photo_id FROM photo_tags")
        .fetch_all(&catalog.pool)
        .await
        .unwrap();
    assert_eq!(links, [("tag-travel".into(), "photo-1".into())]);
}

#[tokio::test]
async fn transfer_the_landing_designation_without_reordering() {
    let catalog = Catalog::new().await;
    assert!(
        catalog
            .create("Travel", "trips", "travel", "1")
            .status
            .success()
    );
    let mut expected = catalog.list();

    assert_no_s3_contact("set-landing", catalog.set_landing("trips")).await;
    expected[0]["is_landing"] = json!(false);
    expected[1]["is_landing"] = json!(true);
    assert_eq!(catalog.list(), expected);
}

#[tokio::test]
async fn require_acknowledgment_before_losing_homepage_coverage() {
    let catalog = Catalog::new().await;
    sqlx::raw_sql(
        "UPDATE collections SET source_tag = 'travel';
         INSERT INTO collections (slug, title, source_tag, navigation_position)
         VALUES ('empty', 'Empty', 'retired', 1), ('people', 'People', 'people', 2);
         INSERT INTO tags (id, name, created_at, updated_at, deleted)
         VALUES ('faces', 'people', 0, 0, FALSE);
         INSERT INTO photos (id, title, filename, filetype, created_at, updated_at, orientation)
         VALUES ('face', 'Face', 'face.jpg', 'JPEG', 0, 0, 'portrait');
         INSERT INTO photo_tags (id, tag_id, photo_id)
         VALUES ('link-2', 'faces', 'face'), ('link-3', 'tag-retired', 'photo-1');",
    )
    .execute(&catalog.pool)
    .await
    .unwrap();

    let before = catalog.list();
    for slug in ["empty", "people"] {
        let output = catalog.set_landing(slug).output().unwrap();
        support::assert_homepage_refusal(&output);
        assert!(output.stdout.is_empty(), "unexpected prompt: {output:?}");
        assert_eq!(catalog.list(), before);
    }
    for (index, slug) in [(2, "people"), (1, "empty")] {
        let confirmed = catalog
            .set_landing(slug)
            .arg("--allow-empty-homepage")
            .output()
            .unwrap();
        assert!(confirmed.status.success(), "{confirmed:?}");
        assert_eq!(catalog.list()[index]["is_landing"], true);
    }
}

#[tokio::test]
async fn keep_exactly_one_landing_collection_on_failure() {
    let catalog = Catalog::new().await;
    assert!(
        catalog
            .create("Travel", "trips", "travel", "1")
            .status
            .success()
    );
    let before = catalog.list();
    sqlx::query(
        "CREATE TRIGGER interrupt_change BEFORE UPDATE OF is_landing ON collections
         WHEN NEW.is_landing AND NOT EXISTS (SELECT 1 FROM collections WHERE is_landing)
         BEGIN SELECT RAISE(ABORT, 'interrupted transfer'); END",
    )
    .execute(&catalog.pool)
    .await
    .unwrap();

    for (slug, message) in [
        ("trips", "interrupted transfer"),
        ("missing", "No collection"),
    ] {
        let output = catalog.set_landing(slug).output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
        assert_eq!(catalog.list(), before);
    }
}

#[tokio::test]
async fn a_second_invocation_sees_a_new_collection_at_the_last_position_without_credentials() {
    let catalog = Catalog::new().await;
    let output = catalog.create("Travel Photos", "travel-photos", "travel", "1");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");

    let collections = catalog.list();
    assert_eq!(
        collections,
        json!([
            {
                "title": "Portfolio", "slug": "portfolio", "source_tag": "portfolio",
                "navigation_position": 0, "is_landing": true
            },
            {
                "title": "Travel Photos", "slug": "travel-photos", "source_tag": "travel",
                "navigation_position": 1, "is_landing": false
            }
        ])
    );
    catalog.pool.close().await;
}

#[tokio::test]
async fn a_second_invocation_sees_a_new_collection_without_an_s3_connection() {
    let catalog = Catalog::new().await;
    assert_no_s3_contact(
        "create",
        catalog.create_command("Travel Photos", "travel-photos", "travel", "1"),
    )
    .await;
    let output = assert_no_s3_contact("list", catalog.command(&["collection", "list"])).await;
    let collections: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(collections[1]["slug"], "travel-photos");
    catalog.pool.close().await;
}

async fn assert_no_s3_contact(action: &str, command: Command) -> Output {
    let s3 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let endpoint = format!("http://{}", s3.local_addr().unwrap());
    let mut command = tokio::process::Command::from(command);
    command
        .env("AWS_ENDPOINT_URL", &endpoint)
        .env("AWS_ENDPOINT_URL_S3", &endpoint)
        .env("AWS_BUCKET_NAME", "collection-test-bucket")
        .env("AWS_REGION", "us-east-1")
        .env("AWS_ACCESS_KEY_ID", "test-access-key")
        .env("AWS_SECRET_ACCESS_KEY", "test-secret-key")
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .env("AWS_MAX_ATTEMPTS", "1")
        .kill_on_drop(true);

    let (output, contacted_s3) = timeout(Duration::from_secs(10), async {
        let output = command.output();
        tokio::pin!(output);
        let mut contacted_s3 = false;
        let output = loop {
            tokio::select! {
                connection = s3.accept() => {
                    drop(connection.unwrap());
                    contacted_s3 = true;
                }
                result = &mut output => break result.unwrap(),
            }
        };
        // A connection can enter the accept queue before the child exit wins the select.
        let contacted_s3 = match s3.into_std().unwrap().accept() {
            Ok(_) => true,
            Err(error) if error.kind() == ErrorKind::WouldBlock => contacted_s3,
            Err(error) => panic!("Failed to inspect the S3 listener: {error}"),
        };
        (output, contacted_s3)
    })
    .await
    .unwrap_or_else(|_| panic!("collection {action} did not exit"));

    assert!(
        !contacted_s3,
        "collection {action} connected to S3: {output:?}"
    );
    assert!(output.status.success(), "{output:?}");
    output
}

#[tokio::test]
async fn creating_at_an_occupied_position_inserts_rather_than_replaces_in_the_middle() {
    let catalog = Catalog::new().await;
    sqlx::query(
        "INSERT INTO collections (slug, title, source_tag, navigation_position)
         VALUES ('street', 'Street', 'street', 1), ('film', 'Film', 'film', 2)",
    )
    .execute(&catalog.pool)
    .await
    .unwrap();

    let output = catalog.create("Travel", "travel", "travel", "1");
    assert!(output.status.success(), "{output:?}");
    let listed = catalog.list();
    let navigation: Vec<_> = listed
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
        navigation,
        [
            ("Portfolio", 0, true),
            ("Travel", 1, false),
            ("Street", 2, false),
            ("Film", 3, false),
        ],
    );
    catalog.pool.close().await;
}

async fn assert_create_rejected(slug: &str, tag: &str, position: &str, message: &str) {
    let catalog = Catalog::new().await;
    let before = catalog.list();

    let output = catalog.create("Travel", slug, tag, position);
    assert!(
        !output.status.success(),
        "create accepted ({slug}, {tag}, {position}): {output:?}"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(message),
        "{output:?}"
    );
    assert_eq!(catalog.list(), before);
    assert_eq!(
        catalog.photo_tags().await,
        [("link-1".into(), "tag-travel".into(), "photo-1".into())]
    );
    catalog.pool.close().await;
}

#[tokio::test]
async fn invalid_input_leaves_the_catalog_unchanged_for_an_unknown_source_tag() {
    assert_create_rejected(
        "travel",
        "missing",
        "0",
        "No active source tag named 'missing'",
    )
    .await;
}

#[tokio::test]
async fn invalid_input_leaves_the_catalog_unchanged_for_a_soft_deleted_source_tag() {
    assert_create_rejected(
        "travel",
        "retired",
        "0",
        "No active source tag named 'retired'",
    )
    .await;
}

#[tokio::test]
async fn invalid_input_leaves_the_catalog_unchanged_for_an_already_used_slug() {
    assert_create_rejected(
        "portfolio",
        "travel",
        "0",
        "Slug 'portfolio' is already in use",
    )
    .await;
}

#[tokio::test]
async fn invalid_input_leaves_the_catalog_unchanged_for_a_position_below_zero() {
    assert_create_rejected(
        "travel",
        "travel",
        "-1",
        "Navigation position -1 is out of range (expected 0..=1)",
    )
    .await;
}

#[tokio::test]
async fn invalid_input_leaves_the_catalog_unchanged_for_a_position_above_the_collection_count() {
    assert_create_rejected(
        "travel",
        "travel",
        "2",
        "Navigation position 2 is out of range (expected 0..=1)",
    )
    .await;
}
