use crate::{
    exiftool,
    photo::{
        output::print_prepared,
        prepare::{finish_build, start_build},
    },
    utils::capture,
};
use core_victorhqc_com::{
    aws::S3,
    photo::upload::{PhotoUpload, UploadTarget, upload_photo},
    sqlx::SqlitePool,
};
use itertools::Itertools;
use std::{error::Error, path::Path};

pub enum Request<'a> {
    New {
        metadata: Option<(String, String)>,
        recipe_name: Option<String>,
    },
    Replace {
        id: &'a str,
        non_interactive: bool,
        recipe_name: Option<String>,
    },
}

pub async fn run(
    pool: &SqlitePool,
    source: &Path,
    s3: &S3,
    request: Request<'_>,
) -> Result<(), Box<dyn Error>> {
    let exif = exiftool::spawn::read_metadata(source)?;
    let build = start_build(source);

    let (target, interactive, recipe_name) = match request {
        Request::New {
            metadata,
            recipe_name,
        } => {
            let interactive = metadata.is_none();
            let (title, tags) = metadata.unwrap_or_else(|| {
                (
                    capture("📷  Please, type the title for the Photograph: "),
                    capture("🏷️  Please, type the tags for this photograph: "),
                )
            });
            let tags = tags
                .split(',')
                .map(|tag| tag.trim().to_lowercase())
                .filter(|tag| !tag.is_empty())
                .unique()
                .collect();
            (UploadTarget::New { title, tags }, interactive, recipe_name)
        }
        Request::Replace {
            id,
            non_interactive,
            recipe_name,
        } => (UploadTarget::Replace { id }, !non_interactive, recipe_name),
    };

    let prepared = finish_build(build).await?;
    print_prepared(&prepared)?;

    let id = upload_photo(
        pool,
        s3,
        PhotoUpload {
            source,
            exif: &exif,
            prepared,
        },
        target,
        || {
            recipe_name.or_else(|| {
                interactive.then(|| capture("🎞️  Please, specify the name of the recipe used: "))
            })
        },
    )
    .await?;
    println!("Photo ID: {id}");

    Ok(())
}
