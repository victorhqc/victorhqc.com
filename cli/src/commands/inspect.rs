use crate::photo::output::write_variant;
use core_victorhqc_com::{photo::catalog::inspect_photo, sqlx::SqliteConnection};
use std::{error::Error, io};

pub async fn run(conn: &mut SqliteConnection, id: &str) -> Result<(), Box<dyn Error>> {
    let variants = inspect_photo(conn, id).await?;
    let mut stdout = io::stdout().lock();
    for entry in variants {
        write_variant(&mut stdout, &entry.variant, entry.measurements)?;
    }
    Ok(())
}
