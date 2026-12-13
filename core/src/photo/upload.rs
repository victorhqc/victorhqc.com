use super::{PreparedPhoto, PreparedVariant, catalog::VariantMeasurements};
use crate::{
    aws::{
        S3,
        image_size::{ImageSize, ImageType, ImageVariant},
        photo::Error as StorageError,
    },
    models::{
        collection::{self, HomepageCoverage},
        exif_meta::{
            CameraMaker, ExifMeta, PhotographyDetails,
            db::Error as ExifError,
            from_exif::{PhotographyDetailsError, TryFromExifData},
        },
        fujifilm::{FujifilmRecipe, db::Error as RecipeError},
        photo::{Error as PhotoError, Photo, db::Error as PhotoDbError},
    },
};
use fuji::{
    exif::{ExifData, FromExifData},
    recipe::FujifilmRecipeDetails,
};
use futures::future::join_all;
use itertools::Itertools;
use sha2::{Digest, Sha256};
use snafu::prelude::*;
use sqlx::{SqliteConnection, SqlitePool};
use std::path::PathBuf;

pub struct PhotoUpload {
    pub path: PathBuf,
    pub exif: Vec<ExifData>,
    pub prepared: PreparedPhoto,
}

pub enum UploadTarget {
    New {
        title: String,
        tags: Vec<String>,
    },
    Replace {
        id: String,
        allow_empty_homepage: bool,
    },
}

#[must_use]
pub enum UploadOutcome {
    Uploaded(String),
    NeedsHomepageConfirmation(PhotoUpload),
}

pub fn parse_upload_tags(tags: &str) -> Vec<String> {
    tags.split(',')
        .map(|tag| tag.trim().to_lowercase())
        .filter(|tag| !tag.is_empty())
        .unique()
        .collect()
}

pub async fn upload_photo(
    pool: &SqlitePool,
    storage: &S3,
    upload: PhotoUpload,
    target: UploadTarget,
    recipe_name: impl FnOnce() -> Option<String>,
) -> Result<UploadOutcome, Error> {
    let source = upload.path.as_path();
    let orientation = upload.prepared.orientation;
    let mut tx = pool.begin().await.context(TransactionSnafu)?;

    let (mut photo, new_tags) = match target {
        UploadTarget::New { title, tags } => {
            ensure!(
                Photo::find_by_filename(&mut tx, source)
                    .await
                    .context(CatalogSnafu)?
                    .is_none(),
                PhotoExistsSnafu { path: source },
            );
            let photo = Photo::new(title, source, orientation).context(PhotoInputSnafu)?;
            (photo, Some(tags))
        }
        UploadTarget::Replace {
            id,
            allow_empty_homepage,
        } => {
            let mut photo = Photo::find_by_id(&mut tx, &id)
                .await
                .context(CatalogSnafu)?;
            if !allow_empty_homepage
                && HomepageCoverage::read(&mut tx)
                    .await
                    .context(HomepageSnafu)?
                    .loses_last_landscape(&id, Some(orientation))
            {
                return Ok(UploadOutcome::NeedsHomepageConfirmation(upload));
            }
            photo
                .update_file(source, &orientation)
                .context(PhotoInputSnafu)?;
            (photo, None)
        }
    };
    let exif = upload.exif.as_slice();
    photo.set_blurhash(upload.prepared.blurhash);

    let details = PhotographyDetails::try_from_exif(exif).context(PhotographySnafu)?;
    let recipe = find_or_save_recipe(&mut tx, exif, details.camera_maker, recipe_name).await?;
    let exif = ExifMeta::new(details, &photo, &recipe);
    if let Some(tags) = new_tags {
        photo.save(&mut tx).await.context(CatalogSnafu)?;
        photo
            .save_tags(&mut tx, &tags)
            .await
            .context(CatalogSnafu)?;
        exif.save(&mut tx).await.context(ExifSnafu)?;
    } else {
        photo
            .save_replacement(&mut tx)
            .await
            .context(CatalogSnafu)?;
        exif.replace(&mut tx).await.context(ExifSnafu)?;
    }

    transfer_and_record(&mut tx, storage, &photo, upload.prepared.variants).await?;
    tx.commit().await.context(TransactionSnafu)?;
    Ok(UploadOutcome::Uploaded(photo.id))
}

async fn find_or_save_recipe(
    conn: &mut SqliteConnection,
    data: &[ExifData],
    maker: CameraMaker,
    recipe_name: impl FnOnce() -> Option<String>,
) -> Result<Option<FujifilmRecipe>, Error> {
    if maker != CameraMaker::Fujifilm {
        return Ok(None);
    }
    let Some(details) = FujifilmRecipeDetails::from_exif(data) else {
        return Ok(None);
    };
    if let Some(recipe) = FujifilmRecipe::find_by_details(conn, &details)
        .await
        .context(RecipeSnafu)?
    {
        return Ok(Some(recipe));
    }
    let name = recipe_name().context(RecipeNameSnafu)?;
    let recipe = FujifilmRecipe::new(name, fuji::recipe::FujifilmRecipe::new(details));
    recipe.save(conn).await.context(RecipeSnafu)?;
    Ok(Some(recipe))
}

async fn transfer_and_record(
    conn: &mut SqliteConnection,
    storage: &S3,
    photo: &Photo,
    variants: Vec<PreparedVariant>,
) -> Result<(), Error> {
    let measurements: Vec<_> = variants
        .iter()
        .map(|output| {
            let variant = &output.variant;
            let sha256 = (*variant == ImageVariant::SM_JPEG)
                .then(|| Sha256::digest(output.bytes()).to_vec());
            (variant.clone(), VariantMeasurements::from(output), sha256)
        })
        .collect();

    let groups: Vec<Vec<_>> = variants
        .into_iter()
        .chunk_by(|output| output.variant.size.clone())
        .into_iter()
        .map(|(_, group)| group.collect())
        .collect();
    let mut outcome = Ok(());
    for group in groups {
        let results = join_all(group.into_iter().map(|output| async move {
            let (ImageVariant { size, kind }, bytes) = output.into_parts();
            storage
                .upload_to_aws_s3((photo, &size, &kind), bytes)
                .await
                .context(TransferSnafu { size, kind })
        }))
        .await;
        for result in results {
            outcome = outcome.and(result.map(|_| ()));
        }
    }
    outcome?;

    for (variant, measurement, sha256) in measurements {
        photo
            .save_variant_measurements(conn, &variant, measurement, sha256)
            .await
            .context(RecordSnafu)?;
    }
    Ok(())
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("{source}"))]
    Homepage { source: collection::Error },
    #[snafu(display("Failed to manage photo catalog transaction: {source}"))]
    Transaction { source: sqlx::Error },
    #[snafu(display("Photo with path {} already exists", path.display()))]
    PhotoExists { path: PathBuf },
    #[snafu(display("Invalid photo input: {source}"))]
    PhotoInput { source: PhotoError },
    #[snafu(display("Failed to save or find photo in the catalog: {source}"))]
    Catalog { source: PhotoDbError },
    #[snafu(display("Could not find the photography details from EXIF: {source}"))]
    Photography { source: PhotographyDetailsError },
    #[snafu(display("Failed to save the EXIF data: {source}"))]
    Exif { source: ExifError },
    #[snafu(display("Failed to find or save the Fujifilm recipe: {source}"))]
    Recipe { source: RecipeError },
    #[snafu(display("A recipe name is required for the new Fujifilm recipe"))]
    RecipeName,
    #[snafu(display("Failed to upload {kind} photo of type {size}: {source}"))]
    Transfer {
        kind: ImageType,
        size: ImageSize,
        source: StorageError,
    },
    #[snafu(display("Failed to record variant measurements: {source}"))]
    Record { source: PhotoDbError },
}
