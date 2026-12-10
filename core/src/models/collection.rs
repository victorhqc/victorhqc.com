use super::{
    photo::{self, Photo},
    tag::{self, Tag},
};
use snafu::prelude::*;
use sqlx::{FromRow, SqliteConnection};

#[derive(Debug, FromRow)]
pub struct Collection {
    pub slug: String,
    pub title: String,
    pub navigation_position: i64,
    pub source_tag: String,
    pub is_landing: bool,
}

impl Collection {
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

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Failed to list collections: {source}"))]
    List { source: sqlx::Error },
    #[snafu(display("Failed to look up collection source tag: {source}"))]
    SourceTag { source: tag::db::Error },
    #[snafu(display("Failed to read collection photos: {source}"))]
    Members { source: photo::db::Error },
}
