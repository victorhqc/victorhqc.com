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
    /// Retire a collection permanently without deleting photos or tags.
    Delete {
        #[arg(long)]
        slug: String,
        /// Confirm permanent reservation of the slug.
        #[arg(long)]
        confirm: bool,
    },
    /// Edit a collection without changing its URL.
    Edit {
        #[arg(long)]
        slug: String,
        #[arg(long, required_unless_present = "source_tag")]
        title: Option<String>,
        #[arg(long)]
        source_tag: Option<String>,
        /// Confirm that the homepage can be left without landscape photos.
        #[arg(long)]
        allow_empty_homepage: bool,
    },
    /// List collections in navigation order as JSON.
    List,
    /// Choose the homepage collection without changing navigation order.
    SetLanding {
        #[arg(long)]
        slug: String,
        /// Confirm that the homepage can be left without landscape photos.
        #[arg(long)]
        allow_empty_homepage: bool,
    },
    /// Move an existing collection to a new navigation position.
    Reorder {
        #[arg(long)]
        slug: String,
        /// Zero-based final position (0 first, current collection count minus 1 last).
        #[arg(long, allow_negative_numbers = true)]
        position: i64,
    },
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
        Command::Delete { slug, confirm } => {
            if !confirm {
                return Err(
                    format!("Confirm deletion of collection '{slug}' with --confirm.").into(),
                );
            }
            Collection::retire(conn, &slug).await?;
        }
        Command::Edit {
            slug,
            title,
            source_tag,
            allow_empty_homepage,
        } => {
            Collection::edit(
                conn,
                &slug,
                title.as_deref(),
                source_tag.as_deref(),
                allow_empty_homepage,
            )
            .await?
        }
        Command::List => println!("{}", serde_json::to_string(&Collection::list(conn).await?)?),
        Command::SetLanding {
            slug,
            allow_empty_homepage,
        } => Collection::set_landing(conn, &slug, allow_empty_homepage).await?,
        Command::Reorder { slug, position } => Collection::reorder(conn, &slug, position).await?,
    }
    Ok(())
}
