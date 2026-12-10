#[macro_use]
extern crate log;

mod commands;
mod exiftool;
mod photo;
mod utils;

use clap::{Parser, Subcommand};
use core_victorhqc_com::{aws::S3, db::get_pool, sqlx::SqlitePool};
use std::{error::Error, path::Path, process::ExitCode};

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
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
        Commands::Create { source } => {
            let (pool, s3) = upload_resources().await?;
            let src = Path::new(&source);

            commands::create::create(&pool, src, &s3)
                .await
                .map_err(|e| {
                    error!("Failed to create Image: {}", e);

                    e
                })
                .unwrap();
        }
        Commands::ReUpload { id, source } => {
            let (pool, s3) = upload_resources().await?;
            let src = Path::new(&source);

            commands::re_upload::re_upload(&pool, id, src, &s3)
                .await
                .map_err(|e| {
                    error!("Failed to re-upload Image: {}", e);

                    e
                })
                .unwrap();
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
    #[command(arg_required_else_help = true)]
    Create {
        #[arg(short, long)]
        source: String,
    },
    #[command(arg_required_else_help = true)]
    ReUpload {
        #[arg(short, long)]
        id: String,

        #[arg(short, long)]
        source: String,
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
    fn existing_cli_invocations_remain_compatible_for_create() {
        for flag in ["--source", "-s"] {
            let command = parse_existing(&["create", flag, "photos/new photo.jpg"]);
            let Commands::Create { source } = command else {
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
            let Commands::ReUpload { id, source } = command else {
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
