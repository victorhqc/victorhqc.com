use core_victorhqc_com::{
    db::migrate,
    models::{
        collection::{Collection, Error as CollectionError},
        tag::db::Error as TagError,
    },
};
use sqlx::{SqliteConnection, SqlitePool, migrate::Migrate, sqlite::SqlitePoolOptions};

const PRE_COLLECTIONS_VERSION: i64 = 20260319000000;
const LEGACY_COLLECTIONS: [(&str, &str); 9] = [
    ("Portfolio", "portfolio"),
    ("Street", "street"),
    ("Postcards", "postcards"),
    ("Film", "film"),
    ("Mexico", "mexico"),
    ("Berlin", "berlin"),
    ("Japan", "japan"),
    ("Bikes", "bikes"),
    ("Close-Ups", "close-ups"),
];

async fn disposable_catalog() -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap()
}

async fn catalog_at(version: i64) -> SqlitePool {
    let pool = disposable_catalog().await;
    let mut conn = pool.acquire().await.unwrap();
    conn.ensure_migrations_table().await.unwrap();
    for migration in sqlx::migrate!().iter().filter(|migration| {
        migration.version <= version && !migration.migration_type.is_down_migration()
    }) {
        conn.apply(migration).await.unwrap();
    }
    drop(conn);
    pool
}

async fn insert_tag(conn: &mut SqliteConnection, id: &str, name: &str, deleted: bool) {
    sqlx::query(
        "INSERT INTO tags (id, name, created_at, updated_at, deleted) VALUES (?, ?, 0, 0, ?)",
    )
    .bind(id)
    .bind(name)
    .bind(deleted)
    .execute(conn)
    .await
    .unwrap();
}

async fn insert_tagged_photo(
    conn: &mut SqliteConnection,
    id: &str,
    tag_id: &str,
    created_at: i64,
    deleted: bool,
) {
    sqlx::query(
        "INSERT INTO photos (id, title, filename, filetype, created_at, updated_at, deleted)
         VALUES (?, ?, ?, 'JPEG', ?, 0, ?)",
    )
    .bind(id)
    .bind(id)
    .bind(format!("{id}.jpg"))
    .bind(created_at)
    .bind(deleted)
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query("INSERT INTO photo_tags (id, tag_id, photo_id) VALUES (?, ?, ?)")
        .bind(id)
        .bind(tag_id)
        .bind(id)
        .execute(conn)
        .await
        .unwrap();
}

async fn legacy_photo_ids(conn: &mut SqliteConnection, tag: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT p.id FROM photos p
         JOIN photo_tags pt ON pt.photo_id = p.id JOIN tags t ON t.id = pt.tag_id
         WHERE NOT p.deleted AND NOT t.deleted AND t.name = ?
         ORDER BY p.created_at LIMIT 50",
    )
    .bind(tag)
    .fetch_all(conn)
    .await
    .unwrap()
}

async fn collection_by_slug(conn: &mut SqliteConnection, slug: &str) -> Collection {
    Collection::list(conn)
        .await
        .unwrap()
        .into_iter()
        .find(|collection| collection.slug == slug)
        .unwrap()
}

#[sqlx::test]
async fn upgrade_an_existing_catalog() {
    let pool = catalog_at(20261212000000).await;
    let mut conn = pool.acquire().await.unwrap();
    insert_tag(&mut conn, "tag", "street", false).await;
    insert_tagged_photo(&mut conn, "old", "tag", 1000, false).await;
    sqlx::raw_sql(
        "UPDATE photos SET blurhash = 'hash';
         INSERT INTO exif_metas (id, photo_id, rating, iso, aperture, shutter_speed, focal_length,
             exposure_compensation, camera_maker, lens_maker, crop_factor, camera_name,
             date_taken, city, lens_name)
         VALUES ('exif', 'old', 1, 800, 2.8, '1/100', 35, -0.3, 'Leica', 'Leica', 1, 'M11',
             '2025-06-15', 'Berlin', 'Summicron 35mm');
         CREATE TEMP TABLE exif_before AS SELECT * FROM exif_metas;
         INSERT INTO photo_variant_measurements (photo_id, size, format, width, height, byte_count, sha256)
         VALUES ('old', 'Sm', 'Jpeg', 12, 8, 500, zeroblob(32));",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    drop(conn);

    migrate(&pool).await.unwrap();

    let exif_changed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT * FROM exif_before EXCEPT SELECT * FROM exif_metas)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!exif_changed, "migration changed or removed recorded EXIF");

    let description: Option<String> = sqlx::query_scalar(
        "SELECT p.description FROM photos p
         JOIN photo_tags pt ON pt.photo_id = p.id
         JOIN tags t ON t.id = pt.tag_id
         JOIN photo_variant_measurements v ON v.photo_id = p.id
         WHERE p.id = 'old' AND p.title = 'old' AND p.filename = 'old.jpg' AND p.blurhash = 'hash'
           AND t.name = 'street'
           AND v.size = 'Sm' AND v.format = 'Jpeg' AND v.width = 12 AND v.height = 8
           AND v.byte_count = 500 AND v.sha256 = zeroblob(32)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(description, None);
}

#[sqlx::test]
async fn a_populated_catalog_retains_its_collections() {
    let pool = catalog_at(PRE_COLLECTIONS_VERSION).await;
    let mut conn = pool.acquire().await.unwrap();
    let mut before_migration = Vec::new();
    for (_, slug) in LEGACY_COLLECTIONS {
        let tag_id = format!("tag-{slug}");
        let earlier = format!("{slug}-earlier");
        let later = format!("{slug}-later");
        insert_tag(&mut conn, &tag_id, slug, false).await;
        insert_tagged_photo(&mut conn, &later, &tag_id, 2000, false).await;
        insert_tagged_photo(&mut conn, &earlier, &tag_id, 1000, false).await;
        insert_tagged_photo(&mut conn, &format!("{slug}-hidden"), &tag_id, 0, true).await;
        let ids = legacy_photo_ids(&mut conn, slug).await;
        assert_eq!(ids, [earlier, later]);
        before_migration.push(ids);
    }
    drop(conn);

    migrate(&pool).await.unwrap();

    let mut conn = pool.acquire().await.unwrap();
    let collections = Collection::list(&mut conn).await.unwrap();
    assert_eq!(collections.len(), LEGACY_COLLECTIONS.len());
    for (position, (collection, (legacy_title, legacy_slug))) in
        collections.into_iter().zip(LEGACY_COLLECTIONS).enumerate()
    {
        assert_eq!(collection.title, legacy_title);
        assert_eq!(collection.slug, legacy_slug);
        assert_eq!(collection.navigation_position, position as i64);
        assert_eq!(collection.source_tag, legacy_slug);
        let members: Vec<_> = collection
            .members(&mut conn, Some(50))
            .await
            .unwrap()
            .into_iter()
            .map(|photo| photo.id)
            .collect();
        assert_eq!(members, before_migration[position]);
    }
}

#[sqlx::test]
async fn the_landing_collection_does_not_follow_navigation_order() {
    let pool = disposable_catalog().await;
    migrate(&pool).await.unwrap();

    sqlx::raw_sql(
        "UPDATE collections SET navigation_position = 9 WHERE slug = 'portfolio';
         UPDATE collections SET navigation_position = 0 WHERE slug = 'street';
         UPDATE collections SET navigation_position = 1 WHERE slug = 'portfolio';",
    )
    .execute(&pool)
    .await
    .unwrap();

    let mut conn = pool.acquire().await.unwrap();
    let collections = Collection::list(&mut conn).await.unwrap();
    assert_eq!(collections[0].slug, "street");
    let landing: Vec<_> = collections
        .iter()
        .filter(|collection| collection.is_landing)
        .map(|collection| collection.slug.as_str())
        .collect();
    assert_eq!(landing, ["portfolio"]);
}

#[sqlx::test]
async fn a_title_is_not_a_url_or_a_tag() {
    let pool = disposable_catalog().await;
    migrate(&pool).await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    insert_tag(&mut conn, "street-tag", "street", false).await;
    insert_tagged_photo(&mut conn, "street-photo", "street-tag", 1000, false).await;
    let before = collection_by_slug(&mut conn, "street").await;
    let before_members = before.members(&mut conn, None).await.unwrap();
    assert_eq!(before_members[0].id, "street-photo");

    sqlx::query("UPDATE collections SET title = 'Night Walks' WHERE slug = 'street'")
        .execute(&mut *conn)
        .await
        .unwrap();

    let after = collection_by_slug(&mut conn, "street").await;
    assert_eq!(after.title, "Night Walks");
    assert_eq!(after.slug, before.slug);
    assert_eq!(after.source_tag, before.source_tag);
    assert_eq!(
        after.members(&mut conn, None).await.unwrap(),
        before_members
    );
}

async fn assert_seeded_collections_without_members(conn: &mut SqliteConnection) {
    let collections = Collection::list(conn).await.unwrap();
    assert_eq!(collections.len(), LEGACY_COLLECTIONS.len());
    for (position, (collection, (_, slug))) in
        collections.iter().zip(LEGACY_COLLECTIONS).enumerate()
    {
        assert_eq!(collection.slug, slug);
        assert_eq!(collection.navigation_position, position as i64);
        let members = collection.members(conn, None).await.unwrap();
        assert!(members.is_empty(), "{} has photos", collection.slug);
    }
}

#[sqlx::test]
async fn missing_and_soft_deleted_tags_do_not_block_migration_on_a_fresh_catalog() {
    let pool = disposable_catalog().await;
    migrate(&pool).await.unwrap();

    let tag_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tags")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tag_count, 0);
    let mut conn = pool.acquire().await.unwrap();
    assert_seeded_collections_without_members(&mut conn).await;
}

#[sqlx::test]
async fn missing_and_soft_deleted_tags_do_not_block_migration_on_an_existing_catalog() {
    let pool = catalog_at(PRE_COLLECTIONS_VERSION).await;
    let mut conn = pool.acquire().await.unwrap();
    insert_tag(&mut conn, "deleted-tag", "portfolio", true).await;
    insert_tagged_photo(&mut conn, "linked-photo", "deleted-tag", 1000, false).await;
    drop(conn);

    migrate(&pool).await.unwrap();

    let mut conn = pool.acquire().await.unwrap();
    let tags = sqlx::query_as::<_, (String, String, bool)>("SELECT id, name, deleted FROM tags")
        .fetch_all(&mut *conn)
        .await
        .unwrap();
    assert_eq!(tags, [("deleted-tag".into(), "portfolio".into(), true)]);
    assert_seeded_collections_without_members(&mut conn).await;
}

#[sqlx::test]
async fn membership_follows_the_source_name_after_a_tag_rename() {
    let pool = disposable_catalog().await;
    migrate(&pool).await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    insert_tag(&mut conn, "original-tag", "street", false).await;
    insert_tagged_photo(&mut conn, "original-photo", "original-tag", 1000, false).await;
    let collection = collection_by_slug(&mut conn, "street").await;
    let before = collection.members(&mut conn, None).await.unwrap();
    assert_eq!(before[0].id, "original-photo");

    sqlx::query("UPDATE tags SET name = 'renamed-street' WHERE id = 'original-tag'")
        .execute(&mut *conn)
        .await
        .unwrap();

    let collection = collection_by_slug(&mut conn, "street").await;
    assert!(
        collection
            .members(&mut conn, None)
            .await
            .unwrap()
            .is_empty()
    );

    insert_tag(&mut conn, "replacement-tag", "street", false).await;
    insert_tagged_photo(
        &mut conn,
        "replacement-photo",
        "replacement-tag",
        2000,
        false,
    )
    .await;

    let members = collection.members(&mut conn, None).await.unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].id, "replacement-photo");
}

#[sqlx::test]
async fn a_failed_membership_query_is_not_an_empty_collection() {
    let pool = disposable_catalog().await;
    migrate(&pool).await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    let collection = collection_by_slug(&mut conn, "street").await;

    sqlx::query("ALTER TABLE tags RENAME TO inaccessible_tags")
        .execute(&mut *conn)
        .await
        .unwrap();

    let error = collection.members(&mut conn, None).await.unwrap_err();
    assert!(
        matches!(
            error,
            CollectionError::SourceTag {
                source: TagError::Sqlx {
                    source: sqlx::Error::Database(_)
                }
            }
        ),
        "{error:?}"
    );
}
