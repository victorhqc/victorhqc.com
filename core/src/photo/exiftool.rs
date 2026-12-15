use super::is_supported_source;
use crate::models::exif_meta::{
    PhotographyDetails,
    from_exif::{PhotographyDetailsError, TryFromExifData},
};
use fuji::exif::{
    ExifData,
    json::{Error as JsonError, JsonValue},
};
use log::debug;
use snafu::prelude::*;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(target_os = "windows")]
use winapi::um::winbase::CREATE_NO_WINDOW;

pub struct PhotoMetadata {
    pub details: Box<PhotographyDetails>,
    pub(crate) tags: Vec<ExifData>,
}

pub fn read_metadata(img_path: &Path) -> Result<PhotoMetadata, Error> {
    if !is_supported_source(img_path) {
        return Err(Error::Path {
            path: img_path.to_str().unwrap_or("NONE").to_string(),
        });
    }

    let path = exiftool_path()?;
    debug!("Exiftool Dir {:?}", path);
    let mut cmd = spawn_exiftool(&path);

    #[cfg(not(target_os = "windows"))]
    let cmd = cmd.arg(path);

    let output = cmd
        .arg("-a")
        .arg("-m")
        .arg("-j")
        .arg("--")
        .arg(img_path)
        .output()
        .context(ExiftoolSnafu)?;

    if output.status.success() {
        let records: Vec<serde_json::Value> =
            serde_json::from_slice(&output.stdout).context(DecodeSnafu)?;
        let value = JsonValue(records.into_iter().next().context(NoRecordSnafu)?);
        let tags: Vec<ExifData> = value.try_into().context(JsonSnafu)?;
        let details = PhotographyDetails::try_from_exif(&tags).context(PhotographySnafu)?;
        Ok(PhotoMetadata {
            details: Box::new(details),
            tags,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);

        Err(Error::Stderr {
            stderr: stderr.to_string(),
        })
    }
}

fn exiftool_path() -> Result<PathBuf, Error> {
    let root = std::env::current_dir().context(CurrentDirSnafu)?;
    #[cfg(target_os = "windows")]
    let path = root.join("deps").join("exiftool").join("exiftool(-k).exe");

    #[cfg(not(target_os = "windows"))]
    let path = root.join("deps").join("exiftool").join("exiftool");

    Ok(path)
}

#[cfg(not(target_os = "windows"))]
pub fn spawn_exiftool(_: &Path) -> Command {
    Command::new("perl")
}

#[cfg(target_os = "windows")]
fn spawn_exiftool(exiftool_path: &Path) -> Command {
    let mut cmd = Command::new(exiftool_path);
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Failed to get current dir: {:?}", source))]
    CurrentDir { source: std::io::Error },

    #[snafu(display("Invalid File: {:?}", path))]
    Path { path: String },

    #[snafu(display("Failed to run exiftool: {:?}", source))]
    Exiftool { source: std::io::Error },

    #[snafu(display("Something went wrong while running exiftool: {}", stderr))]
    Stderr { stderr: String },

    #[snafu(display("ExifTool returned invalid JSON: {source}"))]
    Decode { source: serde_json::Error },

    #[snafu(display("ExifTool returned no record for the source"))]
    NoRecord,

    #[snafu(display("Failed to parse EXIF metadata: {:?}", source))]
    Json { source: JsonError },

    #[snafu(display("Could not find the photography details from EXIF: {source}"))]
    Photography { source: PhotographyDetailsError },
}
