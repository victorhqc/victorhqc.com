use crate::graphql::{context::get_conn, models::Collection as GqlCollection};
use async_graphql::{Context, Object, Result};
use core_victorhqc_com::models::collection::Collection;

#[derive(Default)]
pub struct CollectionQuery;

#[Object]
impl CollectionQuery {
    async fn retired_collection_slugs(&self, ctx: &Context<'_>) -> Result<Vec<String>> {
        let mut conn = get_conn(ctx).await?;

        Ok(Collection::retired_slugs(&mut conn).await?)
    }

    async fn collections(&self, ctx: &Context<'_>) -> Result<Vec<GqlCollection>> {
        let mut conn = get_conn(ctx).await?;
        let collections = Collection::list(&mut conn).await?;

        Ok(collections.into_iter().map(GqlCollection).collect())
    }
}
