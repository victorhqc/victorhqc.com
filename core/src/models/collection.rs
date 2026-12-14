use super::{
    photo::{self, Orientation, Photo},
    tag::{self, Tag},
};
use serde::Serialize;
use snafu::prelude::*;
use sqlx::{Connection, FromRow, SqliteConnection};

#[derive(Clone, Debug, FromRow, PartialEq, Serialize)]
pub struct Collection {
    pub slug: String,
    pub title: String,
    pub navigation_position: i64,
    pub source_tag: String,
    pub is_landing: bool,
}

pub struct HomepageCoverage {
    slug: String,
    empty: bool,
    landscapes: std::collections::HashSet<String>,
}

impl HomepageCoverage {
    pub async fn read(conn: &mut SqliteConnection) -> Result<Self, Error> {
        let landing = sqlx::query_as::<_, Collection>(
            "SELECT slug, title, navigation_position, source_tag, is_landing
             FROM collections WHERE is_landing",
        )
        .fetch_one(&mut *conn)
        .await
        .context(LandingSnafu)?;

        let members = landing.members(conn, None).await?;

        Ok(Self {
            slug: landing.slug,
            empty: members.is_empty(),
            landscapes: members
                .into_iter()
                .filter(|p| p.orientation == Orientation::Landscape)
                .map(|p| p.id)
                .collect(),
        })
    }

    pub fn requires_confirmation(&self, proposed: &Self) -> bool {
        (self.slug != proposed.slug && proposed.empty)
            || (!self.landscapes.is_empty() && proposed.landscapes.is_empty())
    }

    pub(crate) async fn check_change(
        &self,
        conn: &mut SqliteConnection,
        allow_empty_homepage: bool,
    ) -> Result<(), Error> {
        let proposed = Self::read(conn).await?;
        ensure!(
            allow_empty_homepage || !self.requires_confirmation(&proposed),
            HomepageConfirmationSnafu
        );

        Ok(())
    }

    pub fn loses_last_landscape(&self, id: &str, proposed_membership: Option<Orientation>) -> bool {
        proposed_membership != Some(Orientation::Landscape)
            && self.landscapes.len() == 1
            && self.landscapes.contains(id)
    }
}

impl Collection {
    /// Insert at a zero-based position. The connection must not have an active transaction.
    pub async fn create(
        conn: &mut SqliteConnection,
        title: &str,
        slug: &str,
        source_tag: &str,
        navigation_position: i64,
    ) -> Result<(), Error> {
        Self::insert(conn, title, slug, source_tag, Some(navigation_position)).await
    }

    pub async fn append(
        conn: &mut SqliteConnection,
        title: &str,
        slug: &str,
        source_tag: &str,
    ) -> Result<(), Error> {
        Self::insert(conn, title, slug, source_tag, None).await
    }

    async fn insert(
        conn: &mut SqliteConnection,
        title: &str,
        slug: &str,
        source_tag: &str,
        navigation_position: Option<i64>,
    ) -> Result<(), Error> {
        let mut tx = conn
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(CreateSnafu)?;
        let tag = active_source(&mut tx, source_tag).await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM collections")
            .fetch_one(&mut *tx)
            .await
            .context(CreateSnafu)?;

        let navigation_position = navigation_position.unwrap_or(count);
        ensure!(
            (0..=count).contains(&navigation_position),
            InvalidPositionSnafu {
                position: navigation_position,
                count,
            }
        );

        move_vacancy(&mut tx, count, navigation_position)
            .await
            .context(CreateSnafu)?;

        let inserted = sqlx::query(
            "INSERT INTO collections (slug, title, source_tag, navigation_position)
             SELECT ?1, ?2, ?3, ?4
             WHERE NOT EXISTS (SELECT 1 FROM retired_collections WHERE slug = ?1)
             ON CONFLICT(slug) DO NOTHING",
        )
        .bind(slug)
        .bind(title)
        .bind(tag.name)
        .bind(navigation_position)
        .execute(&mut *tx)
        .await
        .context(CreateSnafu)?;
        ensure!(inserted.rows_affected() != 0, SlugInUseSnafu { slug });

        tx.commit().await.context(CreateSnafu)
    }

    pub async fn retire(conn: &mut SqliteConnection, slug: &str) -> Result<(), Error> {
        let mut tx = conn
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(RetireSnafu)?;
        let (landing, current, count): (bool, i64, i64) = sqlx::query_as(
            "SELECT is_landing, navigation_position, (SELECT COUNT(*) FROM collections)
             FROM collections WHERE slug = ?",
        )
        .bind(slug)
        .fetch_optional(&mut *tx)
        .await
        .context(RetireSnafu)?
        .context(SlugNotFoundSnafu { slug })?;
        ensure!(!landing, RetireLandingSnafu);

        sqlx::query("DELETE FROM collections WHERE slug = ? RETURNING slug")
            .bind(slug)
            .fetch_one(&mut *tx)
            .await
            .context(RetireSnafu)?;

        move_vacancy(&mut tx, current, count - 1)
            .await
            .context(RetireSnafu)?;

        sqlx::query("INSERT INTO retired_collections (slug) VALUES (?) RETURNING slug")
            .bind(slug)
            .fetch_one(&mut *tx)
            .await
            .context(RetireSnafu)?;

        tx.commit().await.context(RetireSnafu)
    }

    pub async fn edit(
        conn: &mut SqliteConnection,
        slug: &str,
        title: Option<&str>,
        source_tag: Option<&str>,
        allow_empty_homepage: bool,
    ) -> Result<(), Error> {
        let title = title.map(str::trim);
        ensure!(
            title != Some("") && (title.is_some() || source_tag.is_some()),
            InvalidTitleSnafu
        );

        let mut tx = conn
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(EditSnafu)?;
        let mut before = None;

        if let Some(name) = source_tag {
            active_source(&mut tx, name).await?;

            let landing: bool =
                sqlx::query_scalar("SELECT is_landing FROM collections WHERE slug = ?")
                    .bind(slug)
                    .fetch_optional(&mut *tx)
                    .await
                    .context(EditSnafu)?
                    .context(SlugNotFoundSnafu { slug })?;

            if landing {
                before = Some(HomepageCoverage::read(&mut tx).await?);
            }
        }

        let updated = sqlx::query(
            "UPDATE collections SET title = COALESCE(?, title),
             source_tag = COALESCE(?, source_tag) WHERE slug = ?",
        )
        .bind(title)
        .bind(source_tag)
        .bind(slug)
        .execute(&mut *tx)
        .await
        .context(EditSnafu)?;

        ensure!(updated.rows_affected() == 1, SlugNotFoundSnafu { slug });

        if let Some(before) = before {
            before.check_change(&mut tx, allow_empty_homepage).await?;
        }

        tx.commit().await.context(EditSnafu)
    }

    pub async fn reorder(
        conn: &mut SqliteConnection,
        slug: &str,
        position: i64,
    ) -> Result<(), Error> {
        let mut tx = conn
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(ReorderSnafu)?;

        let (current, count): (i64, i64) = sqlx::query_as(
            "SELECT navigation_position, (SELECT COUNT(*) FROM collections)
             FROM collections WHERE slug = ?",
        )
        .bind(slug)
        .fetch_optional(&mut *tx)
        .await
        .context(ReorderSnafu)?
        .context(SlugNotFoundSnafu { slug })?;

        ensure!(
            (0..count).contains(&position),
            InvalidReorderPositionSnafu {
                position,
                last: count - 1
            }
        );

        if current != position {
            set_position(&mut tx, current, count)
                .await
                .context(ReorderSnafu)?;
            move_vacancy(&mut tx, current, position)
                .await
                .context(ReorderSnafu)?;
            set_position(&mut tx, count, position)
                .await
                .context(ReorderSnafu)?;
        }

        tx.commit().await.context(ReorderSnafu)
    }

    pub async fn set_landing(
        conn: &mut SqliteConnection,
        slug: &str,
        allow_empty_homepage: bool,
    ) -> Result<(), Error> {
        let mut tx = conn
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(LandingSnafu)?;
        let before = HomepageCoverage::read(&mut tx).await?;

        if before.slug == slug {
            return Ok(());
        }

        sqlx::query("UPDATE collections SET is_landing = FALSE WHERE is_landing")
            .execute(&mut *tx)
            .await
            .context(LandingSnafu)?;

        let assigned = sqlx::query("UPDATE collections SET is_landing = TRUE WHERE slug = ?")
            .bind(slug)
            .execute(&mut *tx)
            .await
            .context(LandingSnafu)?;

        ensure!(assigned.rows_affected() == 1, SlugNotFoundSnafu { slug });

        before.check_change(&mut tx, allow_empty_homepage).await?;

        tx.commit().await.context(LandingSnafu)
    }

    pub async fn retired_slugs(conn: &mut SqliteConnection) -> Result<Vec<String>, Error> {
        sqlx::query_scalar("SELECT slug FROM retired_collections")
            .fetch_all(conn)
            .await
            .context(ListSnafu)
    }

    pub async fn list(conn: &mut SqliteConnection) -> Result<Vec<Self>, Error> {
        sqlx::query_as(
            "SELECT slug, title, navigation_position, source_tag, is_landing
             FROM collections
             ORDER BY navigation_position",
        )
        .fetch_all(conn)
        .await
        .context(ListSnafu)
    }

    pub async fn members(
        &self,
        conn: &mut SqliteConnection,
        max_results: Option<i32>,
    ) -> Result<Vec<Photo>, Error> {
        let tag = match Tag::find_by_name(conn, &self.source_tag).await {
            Ok(tag) => tag,
            Err(tag::db::Error::TagsNotFound { .. }) => return Ok(Vec::new()),
            Err(source) => return Err(Error::SourceTag { source }),
        };

        let members = Photo::find_by_tag_ids(conn, &vec![tag.id], max_results, None)
            .await
            .context(MembersSnafu)?;

        Ok(members.into_iter().map(|(_, photo)| photo).collect())
    }
}

async fn active_source(conn: &mut SqliteConnection, name: &str) -> Result<Tag, Error> {
    Tag::find_by_name(conn, name)
        .await
        .map_err(|source| match source {
            tag::db::Error::TagsNotFound { name } => Error::InactiveSourceTag { name },
            source => Error::SourceTag { source },
        })
}

// SQLite checks position uniqueness after each row update.
async fn move_vacancy(conn: &mut SqliteConnection, from: i64, to: i64) -> Result<(), sqlx::Error> {
    if from < to {
        for next in from + 1..=to {
            set_position(conn, next, next - 1).await?;
        }
    } else {
        for next in (to..from).rev() {
            set_position(conn, next, next + 1).await?;
        }
    }

    Ok(())
}

async fn set_position(conn: &mut SqliteConnection, from: i64, to: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE collections SET navigation_position = ? WHERE navigation_position = ? RETURNING slug",
    )
    .bind(to)
    .bind(from)
    .fetch_one(conn)
    .await?;

    Ok(())
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Failed to create collection: {source}"))]
    Create { source: sqlx::Error },
    #[snafu(display("Failed to retire collection: {source}"))]
    Retire { source: sqlx::Error },
    #[snafu(display("Choose another landing collection before deleting this one."))]
    RetireLanding,
    #[snafu(display("Failed to edit collection: {source}"))]
    Edit { source: sqlx::Error },
    #[snafu(display("Enter a title."))]
    InvalidTitle,
    #[snafu(display("No active source tag named '{name}'"))]
    InactiveSourceTag { name: String },
    #[snafu(display("Slug '{slug}' is already in use"))]
    SlugInUse { slug: String },
    #[snafu(display("Navigation position {position} is out of range (expected 0..={count})"))]
    InvalidPosition { position: i64, count: i64 },
    #[snafu(display("Failed to reorder collections: {source}"))]
    Reorder { source: sqlx::Error },
    #[snafu(display("Failed to change landing collection: {source}"))]
    Landing { source: sqlx::Error },
    #[snafu(display("The homepage would have no landscape photos."))]
    HomepageConfirmation,
    #[snafu(display("No collection with slug '{slug}'"))]
    SlugNotFound { slug: String },
    #[snafu(display("Navigation position {position} is out of range (expected 0..={last})"))]
    InvalidReorderPosition { position: i64, last: i64 },
    #[snafu(display("Failed to list collections: {source}"))]
    List { source: sqlx::Error },
    #[snafu(display("Failed to look up collection source tag: {source}"))]
    SourceTag { source: tag::db::Error },
    #[snafu(display("Failed to read collection photos: {source}"))]
    Members { source: photo::db::Error },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate;
    use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};

    async fn catalog() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        migrate(&pool).await.unwrap();
        let mut conn = pool.acquire().await.unwrap();
        Tag::new("travel".into()).save(&mut conn).await.unwrap();
        drop(conn);
        pool
    }

    #[sqlx::test]
    async fn retire_a_non_landing_collection_rolls_back_incomplete_writes() {
        for trigger in [
            "CREATE TRIGGER skip_last_position BEFORE UPDATE OF navigation_position ON collections
             WHEN OLD.navigation_position = (SELECT MAX(navigation_position) FROM collections)
             BEGIN SELECT RAISE(IGNORE); END",
            "CREATE TRIGGER skip_reservation BEFORE INSERT ON retired_collections
             BEGIN SELECT RAISE(IGNORE); END",
        ] {
            let pool = catalog().await;
            let mut conn = pool.acquire().await.unwrap();
            let before = Collection::list(&mut conn).await.unwrap();
            sqlx::query(trigger).execute(&mut *conn).await.unwrap();

            Collection::retire(&mut conn, "street").await.unwrap_err();
            assert_eq!(Collection::list(&mut conn).await.unwrap(), before);
            assert!(
                Collection::retired_slugs(&mut conn)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[sqlx::test]
    async fn require_acknowledgment_before_losing_homepage_coverage_for_proposed_membership() {
        let pool = catalog().await;
        let mut conn = pool.acquire().await.unwrap();
        sqlx::raw_sql(
            "UPDATE collections SET source_tag = 'travel' WHERE is_landing;
             INSERT INTO photos (id, title, filename, filetype, created_at, updated_at, deleted)
             VALUES ('last', 'Last', 'last.jpg', 'JPEG', 0, 0, FALSE),
                    ('removed', 'Removed', 'removed.jpg', 'JPEG', 0, 0, TRUE);
             INSERT INTO photo_tags (id, tag_id, photo_id)
             SELECT photos.id, tags.id, photos.id FROM photos CROSS JOIN tags WHERE tags.name = 'travel';",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let coverage = HomepageCoverage::read(&mut conn).await.unwrap();
        assert!(coverage.loses_last_landscape("last", None));
        assert!(!coverage.loses_last_landscape("other", None));
        assert!(!coverage.loses_last_landscape("last", Some(Orientation::Landscape)));
    }

    #[sqlx::test]
    async fn creating_at_an_occupied_position_inserts_rather_than_replaces_at_the_front() {
        let pool = catalog().await;
        let mut conn = pool.acquire().await.unwrap();
        let before = Collection::list(&mut conn).await.unwrap();

        Collection::create(&mut conn, "Travel", "travel-photos", "travel", 0)
            .await
            .unwrap();

        let after = Collection::list(&mut conn).await.unwrap();
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(after[0].slug, "travel-photos");
        assert_eq!(after[0].navigation_position, 0);
        assert!(!after[0].is_landing);
        for (old, shifted) in before.iter().zip(&after[1..]) {
            assert_eq!(shifted.slug, old.slug);
            assert_eq!(shifted.navigation_position, old.navigation_position + 1);
            assert_eq!(shifted.is_landing, old.is_landing);
        }
    }

    #[sqlx::test]
    async fn creating_at_an_occupied_position_inserts_rather_than_replaces_atomically() {
        let pool = catalog().await;
        let mut conn = pool.acquire().await.unwrap();
        let before = Collection::list(&mut conn).await.unwrap();
        sqlx::query(
            "CREATE TRIGGER reject_insert_after_shift BEFORE INSERT ON collections
             WHEN EXISTS (
                 SELECT 1 FROM collections
                 WHERE navigation_position = (SELECT COUNT(*) FROM collections)
             )
             BEGIN SELECT RAISE(ABORT, 'test insert failed after shift'); END",
        )
        .execute(&mut *conn)
        .await
        .unwrap();

        let error = Collection::create(&mut conn, "Travel", "travel-photos", "travel", 1)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("test insert failed after shift"),
            "{error}"
        );

        let after = Collection::list(&mut conn).await.unwrap();
        assert_eq!(after.len(), before.len());
        for (old, current) in before.iter().zip(&after) {
            assert_eq!(current.slug, old.slug);
            assert_eq!(current.navigation_position, old.navigation_position);
            assert_eq!(current.is_landing, old.is_landing);
        }
    }
}
