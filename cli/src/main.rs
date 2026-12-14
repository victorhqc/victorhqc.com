#[macro_use]
extern crate log;

mod commands;
mod photo;
mod utils;

use clap::{Parser, Subcommand};
use core_victorhqc_com::{
    aws::S3,
    db::get_pool,
    models::collection,
    photo::{delete::delete_photo, edit::edit_photo},
    sqlx::SqlitePool,
};
use std::{error::Error, path::Path, process::ExitCode};

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            if snafu::ChainCompat::new(error.as_ref()).any(|cause| {
                matches!(
                    cause.downcast_ref(),
                    Some(collection::Error::HomepageConfirmation)
                )
            }) {
                eprintln!("Confirm with --allow-empty-homepage.");
            }
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let args = Cli::parse();
    match dotenvy::from_path(".env") {
        Ok(()) => {}
        Err(error) if error.not_found() => {}
        Err(error) => return Err(error.into()),
    }
    pretty_env_logger::init();

    debug!("CLI: {:?}", args);

    match args.command {
        Commands::Collection { command } => {
            let pool = local_catalog_pool().await?;
            let mut conn = pool.acquire().await?;
            commands::collection::run(&mut conn, command).await?;
        }
        Commands::Inspect { id } => {
            let pool = local_catalog_pool().await?;
            let mut conn = pool.acquire().await?;
            commands::inspect::run(&mut conn, &id).await?;
        }
        Commands::Delete {
            id,
            confirm,
            allow_empty_homepage,
        } => {
            if !confirm {
                return Err(format!("Confirm deletion of photo '{id}' with --confirm.").into());
            }

            let pool = local_catalog_pool().await?;
            let mut conn = pool.acquire().await?;

            delete_photo(&mut conn, &id, allow_empty_homepage).await?;
        }
        Commands::Edit {
            id,
            title,
            description,
            tags,
            allow_empty_homepage,
        } => {
            let pool = local_catalog_pool().await?;
            let mut conn = pool.acquire().await?;

            edit_photo(
                &mut conn,
                &id,
                title.as_deref(),
                description.as_deref(),
                tags.as_deref(),
                allow_empty_homepage,
            )
            .await?;
        }
        Commands::Create {
            source,
            title,
            tags,
            recipe_name,
        } => {
            let (pool, s3) = upload_resources().await?;
            let src = Path::new(&source);

            commands::upload::run(
                &pool,
                src,
                &s3,
                commands::upload::Request::New {
                    metadata: title.zip(tags),
                    recipe_name,
                },
            )
            .await?;
        }
        Commands::ReUpload {
            id,
            source,
            allow_empty_homepage,
            non_interactive,
            recipe_name,
        } => {
            let (pool, s3) = upload_resources().await?;
            let src = Path::new(&source);

            commands::upload::run(
                &pool,
                src,
                &s3,
                commands::upload::Request::Replace {
                    id: &id,
                    allow_empty_homepage,
                    non_interactive,
                    recipe_name,
                },
            )
            .await?;
        }
        #[cfg(debug_assertions)]
        Commands::DebugCompression { source } => {
            let src = Path::new(&source);

            commands::debug_compression::debug_compression(src)
                .await
                .unwrap();
        }
    }

    Ok(())
}

async fn local_catalog_pool() -> Result<SqlitePool, Box<dyn Error>> {
    let db_url = std::env::var("DATABASE_URL").map_err(|error| format!("DATABASE_URL: {error}"))?;

    Ok(get_pool(&db_url).await?)
}

async fn upload_resources() -> Result<(SqlitePool, S3), Box<dyn Error>> {
    let bucket_name =
        std::env::var("AWS_BUCKET_NAME").map_err(|error| format!("AWS_BUCKET_NAME: {error}"))?;
    let pool = local_catalog_pool().await?;

    Ok((pool, S3::new(&bucket_name).await))
}

#[derive(Debug, Parser)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Manage collections in the local photo catalog.
    Collection {
        #[command(subcommand)]
        command: commands::collection::Command,
    },
    /// Inspect expected photo variants from the local catalog.
    Inspect {
        #[arg(short, long)]
        id: String,
    },
    /// Soft-delete a local photo. After publication its pages redirect to /photography.
    Delete {
        #[arg(short, long)]
        id: String,
        /// Confirm deletion. Stored image files are retained.
        #[arg(long)]
        confirm: bool,
        /// Confirm removing the last homepage landscape.
        #[arg(long)]
        allow_empty_homepage: bool,
    },
    /// Edit photo metadata in the local catalog without uploading.
    #[command(group(clap::ArgGroup::new("fields")
        .args(["title", "description", "tags"])
        .multiple(true)
        .required(true)))]
    Edit {
        #[arg(short, long)]
        id: String,
        #[arg(long)]
        title: Option<String>,
        /// Use an empty string to clear the description.
        #[arg(long)]
        description: Option<String>,
        /// Replace all tags with a comma-separated list. Use an empty string for no tags.
        #[arg(long)]
        tags: Option<String>,
        /// Confirm removing the last homepage landscape.
        #[arg(long)]
        allow_empty_homepage: bool,
    },
    #[command(arg_required_else_help = true)]
    Create {
        #[arg(short, long)]
        source: String,
        /// Photo title. Pass with --tags to create without prompts.
        #[arg(long, requires = "tags")]
        title: Option<String>,
        /// Comma-separated tags. Use an empty string for no tags.
        #[arg(long, requires = "title")]
        tags: Option<String>,
        /// Name to use if EXIF contains an unrecognized Fujifilm recipe.
        #[arg(long, requires = "title")]
        recipe_name: Option<String>,
    },
    #[command(arg_required_else_help = true)]
    ReUpload {
        #[arg(short, long)]
        id: String,

        #[arg(short, long)]
        source: String,
        /// Do not prompt for a new Fujifilm recipe name.
        #[arg(long)]
        non_interactive: bool,
        /// Confirm replacing the last homepage landscape with a portrait.
        #[arg(long)]
        allow_empty_homepage: bool,
        /// Name to use if EXIF contains an unrecognized Fujifilm recipe.
        #[arg(long, requires = "non_interactive")]
        recipe_name: Option<String>,
    },
    #[cfg(debug_assertions)]
    DebugCompression {
        #[arg(short, long)]
        source: String,
    },
}

#[cfg(test)]
mod tests {
    use super::{Cli, Commands};
    use clap::Parser;

    fn parse_existing(args: &[&str]) -> Commands {
        Cli::try_parse_from(std::iter::once("cli-victorhqc-com").chain(args.iter().copied()))
            .unwrap_or_else(|error| panic!("Could not parse {args:?}: {error}"))
            .command
    }

    #[test]
    fn edit_without_uploading_requires_a_field_but_not_specifically_a_title() {
        let error =
            Cli::try_parse_from(["cli-victorhqc-com", "edit", "--id", "photo-1"]).unwrap_err();
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
        let message = error.to_string();
        for field in ["--title", "--description", "--tags"] {
            assert!(message.contains(field), "{message}");
        }
    }

    #[test]
    fn existing_cli_invocations_remain_compatible_for_create() {
        for flag in ["--source", "-s"] {
            let command = parse_existing(&["create", flag, "photos/new photo.jpg"]);
            let Commands::Create { source, .. } = command else {
                panic!("Unexpected command: {command:?}");
            };
            assert_eq!(source, "photos/new photo.jpg");
        }
    }

    #[test]
    fn existing_cli_invocations_remain_compatible_for_re_upload() {
        for (id_flag, source_flag) in [("--id", "--source"), ("-i", "-s")] {
            let command = parse_existing(&[
                "re-upload",
                id_flag,
                "existing-photo-id",
                source_flag,
                "photos/replacement.jpg",
            ]);
            let Commands::ReUpload { id, source, .. } = command else {
                panic!("Unexpected command: {command:?}");
            };
            assert_eq!(id, "existing-photo-id");
            assert_eq!(source, "photos/replacement.jpg");
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn existing_cli_invocations_remain_compatible_for_debug_compression() {
        for flag in ["--source", "-s"] {
            let command = parse_existing(&["debug-compression", flag, "photos/sample.jpg"]);
            let Commands::DebugCompression { source } = command else {
                panic!("Unexpected command: {command:?}");
            };
            assert_eq!(source, "photos/sample.jpg");
        }
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn existing_cli_invocations_remain_compatible_without_debug_compression() {
        let error = Cli::try_parse_from([
            "cli-victorhqc-com",
            "debug-compression",
            "--source",
            "photos/sample.jpg",
        ])
        .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
    }
}
