use crate::{gql::get_collections, requests};
use snafu::prelude::*;
use std::collections::HashSet;

pub type Collection = get_collections::GetCollectionsCollections;
pub type Photo = get_collections::GetCollectionsCollectionsPhotos;

#[derive(Debug, PartialEq)]
pub enum PhotoFallback<'a> {
    Collection(&'a str),
    Uncategorized,
    Deleted,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct PrefetchedCollections {
    collections: Vec<Collection>,
    landing_index: usize,
    retired_slugs: HashSet<String>,
    active_ids: HashSet<String>,
    deleted_ids: HashSet<String>,
}

impl PrefetchedCollections {
    fn new(data: get_collections::ResponseData) -> Result<Self, Error> {
        let collections = data.collections;
        let landing_index = collections
            .iter()
            .position(|collection| collection.is_landing)
            .context(NoLandingCollectionSnafu)?;

        Ok(Self {
            collections,
            landing_index,
            retired_slugs: data.retired_collection_slugs.into_iter().collect(),
            deleted_ids: data.deleted_photo_ids.into_iter().collect(),
            active_ids: data
                .active_photos
                .into_iter()
                .map(|photo| photo.id)
                .collect(),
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

    pub fn is_retired(&self, slug: &str) -> bool {
        self.retired_slugs.contains(slug)
    }

    pub fn fallback_for(&self, id: &str) -> PhotoFallback<'_> {
        if self.deleted_ids.contains(id) {
            return PhotoFallback::Deleted;
        }
        if !self.active_ids.contains(id) {
            return PhotoFallback::Unknown;
        }

        let others = self.collections.iter().filter(|c| !c.is_landing);
        std::iter::once(self.landing())
            .chain(others)
            .find(|collection| collection.photos.iter().any(|photo| photo.id == id))
            .map_or(PhotoFallback::Uncategorized, |collection| {
                PhotoFallback::Collection(&collection.slug)
            })
    }
}

pub async fn fetch_collections() -> Result<PrefetchedCollections, Error> {
    let data = requests::collections::get_collections()
        .await
        .context(FetchSnafu)?;
    PrefetchedCollections::new(data)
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
    fn lose_and_regain_membership_distinguishes_uncategorized_from_unknown() {
        let prefetched = PrefetchedCollections::new(get_collections::ResponseData {
            collections: vec![collection("featured", true)],
            retired_collection_slugs: vec![],
            deleted_photo_ids: vec![],
            active_photos: vec![get_collections::GetCollectionsActivePhotos {
                id: "active".into(),
            }],
        })
        .unwrap();

        assert_eq!(
            prefetched.fallback_for("active"),
            PhotoFallback::Uncategorized
        );
        assert_eq!(prefetched.fallback_for("unknown"), PhotoFallback::Unknown);
    }

    #[test]
    fn existing_public_navigation_survives_migration_landing_is_designated_not_positional() {
        let prefetched = PrefetchedCollections::new(get_collections::ResponseData {
            collections: vec![collection("first", false), collection("featured", true)],
            retired_collection_slugs: vec![],
            deleted_photo_ids: vec![],
            active_photos: vec![],
        })
        .unwrap();

        assert_eq!(prefetched.landing().slug, "featured");
        assert_eq!(prefetched.all()[0].slug, "first");
    }
}
