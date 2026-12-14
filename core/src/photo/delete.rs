use crate::models::collection::{self, HomepageCoverage};
use snafu::prelude::*;
use sqlx::{Connection, SqliteConnection};

pub async fn delete_photo(
    conn: &mut SqliteConnection,
    id: &str,
    allow_empty_homepage: bool,
) -> Result<(), Error> {
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .context(DeleteSnafu)?;
    let coverage = HomepageCoverage::read(&mut tx)
        .await
        .context(HomepageSnafu)?;

    if !allow_empty_homepage && coverage.loses_last_landscape(id, None) {
        return Err(collection::Error::HomepageConfirmation).context(HomepageSnafu);
    }

    let result = sqlx::query(
        "UPDATE photos SET deleted = TRUE, updated_at = unixepoch() WHERE id = ? AND NOT deleted",
    )
    .bind(id)
    .execute(&mut *tx)
    .await
    .context(DeleteSnafu)?;
    ensure!(result.rows_affected() == 1, NotFoundSnafu { id });

    tx.commit().await.context(DeleteSnafu)
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Failed to delete photo: {source}"))]
    Delete { source: sqlx::Error },
    #[snafu(display("{source}"))]
    Homepage { source: collection::Error },
    #[snafu(display("No active photo with ID '{id}'"))]
    NotFound { id: String },
}
