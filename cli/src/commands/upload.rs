use crate::{
    photo::{
        output::print_prepared,
        prepare::{finish_build, start_build},
    },
    utils::capture,
};
use core_victorhqc_com::{
    aws::S3,
    models::collection,
    photo::{
        exiftool::read_metadata,
        upload::{PhotoUpload, UploadOutcome, UploadTarget, parse_upload_tags, upload_photo},
    },
    sqlx::SqlitePool,
};
use std::{error::Error, path::Path};

pub enum Request<'a> {
    New {
        metadata: Option<(String, String)>,
        recipe_name: Option<String>,
    },
    Replace {
        id: &'a str,
        allow_empty_homepage: bool,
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
    let exif = read_metadata(source)?;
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
            let tags = parse_upload_tags(&tags);
            (UploadTarget::New { title, tags }, interactive, recipe_name)
        }
        Request::Replace {
            id,
            allow_empty_homepage,
            non_interactive,
            recipe_name,
        } => (
            UploadTarget::Replace {
                id: id.to_owned(),
                allow_empty_homepage,
            },
            !non_interactive,
            recipe_name,
        ),
    };

    let prepared = finish_build(build).await?;
    print_prepared(&prepared)?;

    let outcome = upload_photo(
        pool,
        s3,
        PhotoUpload {
            path: source.to_owned(),
            exif,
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
    let UploadOutcome::Uploaded(id) = outcome else {
        return Err(collection::Error::HomepageConfirmation.into());
    };
    println!("Photo ID: {id}");

    Ok(())
}
