use crate::graphql::{context::get_conn, models::Photo};
use async_graphql::{Context, Object, Result};
use core_victorhqc_com::models::collection::Collection as CatalogCollection;

pub struct Collection(pub CatalogCollection);

#[Object]
impl Collection {
    async fn slug(&self) -> &str {
        &self.0.slug
    }

    async fn title(&self) -> &str {
        &self.0.title
    }

    async fn navigation_position(&self) -> i64 {
        self.0.navigation_position
    }

    async fn source_tag(&self) -> &str {
        &self.0.source_tag
    }

    async fn is_landing(&self) -> bool {
        self.0.is_landing
    }

    async fn photos(&self, ctx: &Context<'_>, max_results: Option<i32>) -> Result<Vec<Photo>> {
        let mut conn = get_conn(ctx).await?;
        let photos = self.0.members(&mut conn, max_results).await?;

        Ok(photos.into_iter().map(Photo::from).collect())
    }
}
