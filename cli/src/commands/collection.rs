use clap::Subcommand;
use core_victorhqc_com::{models::collection::Collection, sqlx::SqliteConnection};

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a collection from an existing tag.
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        slug: String,
        #[arg(long)]
        source_tag: String,
        /// Zero-based insertion position (0 first, current collection count last).
        #[arg(long, allow_negative_numbers = true)]
        position: i64,
    },
    /// List collections in navigation order as JSON.
    List,
}

pub async fn run(
    conn: &mut SqliteConnection,
    command: Command,
) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        Command::Create {
            title,
            slug,
            source_tag,
            position,
        } => Collection::create(conn, &title, &slug, &source_tag, position).await?,
        Command::List => println!("{}", serde_json::to_string(&Collection::list(conn).await?)?),
    }
    Ok(())
}
