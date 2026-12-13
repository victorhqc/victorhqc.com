use super::upload::parse_upload_tags;
use crate::models::{
    collection::{self, HomepageCoverage},
    photo::{Photo, db},
};
use snafu::prelude::*;
use sqlx::{Connection, SqliteConnection};

pub async fn edit_photo(
    conn: &mut SqliteConnection,
    id: &str,
    title: Option<&str>,
    description: Option<&str>,
    tags: Option<&str>,
    allow_empty_homepage: bool,
) -> Result<(), Error> {
    let title = title.map(str::trim);
    ensure!(
        title.is_some() || description.is_some() || tags.is_some(),
        NoFieldsSnafu
    );
    ensure!(title != Some(""), InvalidTitleSnafu);
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .context(EditSnafu)?;
    let updated = sqlx::query(
        "UPDATE photos SET title = COALESCE(?1, title),
         description = CASE WHEN ?2 IS NULL THEN description ELSE NULLIF(?2, '') END,
         updated_at = unixepoch()
         WHERE id = ?3 AND NOT deleted",
    )
    .bind(title)
    .bind(description.map(str::trim))
    .bind(id)
    .execute(&mut *tx)
    .await
    .context(EditSnafu)?;
    ensure!(updated.rows_affected() == 1, NotFoundSnafu { id });
    if let Some(tags) = tags {
        let before = HomepageCoverage::read(&mut tx)
            .await
            .context(HomepageSnafu)?;
        let photo = Photo::find_by_id(&mut tx, id).await.context(PhotoSnafu)?;
        sqlx::query("DELETE FROM photo_tags WHERE photo_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .context(EditSnafu)?;
        photo
            .save_tags(&mut tx, &parse_upload_tags(tags))
            .await
            .context(PhotoSnafu)?;
        before
            .check_change(&mut tx, allow_empty_homepage)
            .await
            .context(HomepageSnafu)?;
    }
    tx.commit().await.context(EditSnafu)
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Select a title, description or tags to edit."))]
    NoFields,
    #[snafu(display("Enter a title."))]
    InvalidTitle,
    #[snafu(display("Failed to edit photo: {source}"))]
    Edit { source: sqlx::Error },
    #[snafu(display("{source}"))]
    Photo { source: db::Error },
    #[snafu(display("{source}"))]
    Homepage { source: collection::Error },
    #[snafu(display("No active photo with ID '{id}'"))]
    NotFound { id: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    #[sqlx::test]
    async fn reject_unsafe_or_failed_edits_atomically_without_a_field_or_with_a_blank_title() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::db::migrate(&pool).await.unwrap();
        let mut conn = pool.acquire().await.unwrap();
        sqlx::query(
            "INSERT INTO photos (id, title, filename, filetype)
             VALUES ('a', 'Original', 'a.jpg', 'JPEG')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        for (title, description) in [(None, None), (Some("  "), Some("New"))] {
            assert!(
                edit_photo(&mut conn, "a", title, description, None, false)
                    .await
                    .is_err()
            );
        }
        let values: (String, Option<String>) =
            sqlx::query_as("SELECT title, description FROM photos")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert_eq!(values, ("Original".into(), None));
    }
}
