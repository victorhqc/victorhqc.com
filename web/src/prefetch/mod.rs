use crate::{gql::get_collections, requests};
use snafu::prelude::*;

pub type Collection = get_collections::GetCollectionsCollections;
pub type Photo = get_collections::GetCollectionsCollectionsPhotos;

#[derive(Debug, Clone)]
pub struct PrefetchedCollections {
    collections: Vec<Collection>,
    landing_index: usize,
}

impl PrefetchedCollections {
    fn new(collections: Vec<Collection>) -> Result<Self, Error> {
        let landing_index = collections
            .iter()
            .position(|collection| collection.is_landing)
            .context(NoLandingCollectionSnafu)?;
        Ok(Self {
            collections,
            landing_index,
        })
    }

    pub fn all(&self) -> &[Collection] {
        &self.collections
    }

    pub fn landing(&self) -> &Collection {
        &self.collections[self.landing_index]
    }

    pub fn by_slug(&self, slug: &str) -> Option<&Collection> {
        self.collections
            .iter()
            .find(|collection| collection.slug == slug)
    }
}

pub async fn fetch_collections() -> Result<PrefetchedCollections, Error> {
    let collections = requests::collections::get_collections()
        .await
        .context(FetchSnafu)?;
    PrefetchedCollections::new(collections)
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Failed to fetch collections: {source}"))]
    Fetch {
        source: requests::collections::Error,
    },
    #[snafu(display("The catalog has no landing collection"))]
    NoLandingCollection,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collection(slug: &str, is_landing: bool) -> Collection {
        Collection {
            slug: slug.into(),
            title: slug.into(),
            is_landing,
            photos: Vec::new(),
        }
    }

    #[test]
    fn existing_public_navigation_survives_migration_landing_is_designated_not_positional() {
        let prefetched = PrefetchedCollections::new(vec![
            collection("first", false),
            collection("featured", true),
        ])
        .unwrap();

        assert_eq!(prefetched.landing().slug, "featured");
        assert_eq!(prefetched.all()[0].slug, "first");
    }
}
