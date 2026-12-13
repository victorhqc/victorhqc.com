pub mod db;
mod str;

use serde::{Deserialize, Serialize};
use snafu::prelude::*;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::str::FromStr;
use str::filetype::Error as FiletypeError;
use strum_macros::{Display as EnumDisplay, EnumString};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize)]
pub struct Photo {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub filename: String,
    pub filetype: FileType,
    pub orientation: Orientation,
    pub blurhash: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub deleted: bool,
}

impl Photo {
    pub fn new(title: String, path: &Path, orientation: Orientation) -> Result<Photo, Error> {
        let id = Uuid::new_v4().to_string();

        debug!("PATH {:?}", path);

        let ext = path.extension().context(ExtensionSnafu)?;
        let filetype = FileType::from_str(ext.to_str().unwrap()).context(FiletypeSnafu)?;
        let filename = path.file_name().context(FilenameSnafu)?.to_str().unwrap();

        let now = OffsetDateTime::now_utc().unix_timestamp();
        let created_at = OffsetDateTime::from_unix_timestamp(now).unwrap();
        let updated_at = OffsetDateTime::from_unix_timestamp(now).unwrap();

        Ok(Photo {
            id,
            title: title.to_string(),
            description: None,
            filetype,
            filename: filename.to_string(),
            orientation,
            blurhash: None,
            created_at,
            updated_at,
            deleted: false,
        })
    }

    pub fn set_blurhash(&mut self, hash: String) {
        self.blurhash = Some(hash);
    }

    pub fn update_file(&mut self, path: &Path, orientation: &Orientation) -> Result<(), Error> {
        let ext = path.extension().context(ExtensionSnafu)?;
        let filetype = FileType::from_str(ext.to_str().unwrap()).context(FiletypeSnafu)?;
        let filename = path.file_name().context(FilenameSnafu)?.to_str().unwrap();

        self.orientation = *orientation;
        self.filename = filename.to_string();
        self.filetype = filetype;

        Ok(())
    }
}

impl PartialEq for Photo {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Photo {}

impl Hash for Photo {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, EnumDisplay, sqlx::Type, Eq, PartialEq)]
pub enum FileType {
    #[strum(serialize = "JPEG")]
    Jpeg,
}

#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, EnumString, EnumDisplay, sqlx::Type, Eq, PartialEq,
)]
pub enum Orientation {
    #[strum(serialize = "landscape")]
    Landscape,
    #[strum(serialize = "portrait")]
    Portrait,
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Failed read extension"))]
    Extension,

    #[snafu(display("Failed to read filename"))]
    Filename,

    #[snafu(display("Invalid FileType: {:?}", source))]
    Filetype { source: FiletypeError },
}
