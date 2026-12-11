use crate::AppState;
use core_victorhqc_com::aws::image_size::{ImageType, ImageVariant};
use core_victorhqc_com::models::{photo::Photo, tag::Tag};
use log::{debug, info, warn};
use rocket::futures::future::join_all;
use rocket::tokio;
use std::collections::HashSet;

pub fn prepare_images(state: AppState, tags: Vec<String>) -> tokio::task::JoinHandle<AppState> {
    info!("Preparing images...");
    tokio::spawn(async move {
        let mut conn = state.db_pool.acquire().await.unwrap();
        let tags: Vec<&str> = tags.iter().map(|t| t.as_str()).collect();

        let tags = Tag::find_by_names(&mut conn, &tags).await.unwrap();
        let tag_names = tags
            .iter()
            .map(|t| t.name.clone())
            .collect::<Vec<String>>()
            .join(", ");
        info!("Bootstrapping photos from tags: {}", tag_names);
        let tag_ids = tags.into_iter().map(|t| t.id).collect::<Vec<_>>();

        if tag_ids.is_empty() {
            return state;
        }

        let photos: Vec<(String, Photo)> = Photo::find_by_tag_ids(&mut conn, &tag_ids, None, None)
            .await
            .unwrap();
        let photos: Vec<Photo> = photos.into_iter().map(|(_, p)| p).collect();

        info!("Bootstrapping {} images", photos.len());

        // Removes repeated photos.
        let photos_set: HashSet<Photo> = HashSet::from_iter(photos);

        cache_display_variants(&state, &photos_set).await;
        state
    })
}

async fn cache_display_variants(state: &AppState, photos: &HashSet<Photo>) {
    let downloads = photos.iter().flat_map(|photo| {
        ImageVariant::expected()
            .filter(|variant| variant.kind == ImageType::Webp)
            .map(move |variant| cache_variant(state, photo, variant))
    });
    join_all(downloads).await;
}

async fn cache_variant(state: &AppState, photo: &Photo, ImageVariant { size, kind }: ImageVariant) {
    let response = match state
        .img_cache
        .s3
        .download_from_aws_s3((photo, &size, &kind))
        .await
    {
        Ok(response) => response,
        Err(error) => {
            warn!("Failed to download photo {} ({size}): {error}", photo.id);
            return;
        }
    };

    let data = match response.body.collect().await {
        Ok(data) => data,
        Err(error) => {
            warn!("Failed to stream photo {} ({size}): {error}", photo.id);
            return;
        }
    };

    state
        .img_cache
        .save(&photo.id, &kind, &size, data.into_bytes().to_vec())
        .await;
    debug!("Cached photo {} in {size}", photo.id);
}
