use core_victorhqc_com::{
    aws::{
        S3,
        image_size::{ImageSize, ImageType, ImageVariant},
        photo::Error as AWSError,
    },
    models::photo::Photo,
    photo::PreparedVariant,
};
use futures::future::join_all;
use itertools::Itertools;
use log::error;
use snafu::prelude::*;

pub async fn upload(photo: &Photo, s3: &S3, variants: Vec<PreparedVariant>) -> Result<(), Error> {
    let mut outcome = Ok(());
    for (_, variants) in &variants
        .into_iter()
        .chunk_by(|output| output.variant.size.clone())
    {
        let results = join_all(variants.map(|output| async move {
            let (ImageVariant { size, kind }, bytes) = output.into_parts();
            s3.upload_to_aws_s3((photo, &size, &kind), bytes)
                .await
                .context(UploadSnafu { size, kind })
        }))
        .await;
        for result in results {
            outcome = outcome.and(result.map(|_| ()));
        }
    }
    outcome
}

pub async fn remove(photo: &Photo, s3: &S3) -> Result<(), Error> {
    for (_, variants) in &ImageVariant::expected().chunk_by(|variant| variant.size.clone()) {
        let results = join_all(variants.map(|ImageVariant { size, kind }| async move {
            s3.remove_from_aws_s3((photo, &size, &kind))
                .await
                .context(RemoveSnafu { size, kind })
        }))
        .await;
        for result in results {
            if let Err(err) = result {
                error!("{err}");
            }
        }
    }
    Ok(())
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Failed to upload {} photo of type {}: {}", kind, size, source))]
    Upload {
        size: ImageSize,
        kind: ImageType,
        source: AWSError,
    },

    #[snafu(display("Failed to remove {} photo of type {}: {}", kind, size, source))]
    Remove {
        size: ImageSize,
        kind: ImageType,
        source: AWSError,
    },
}
