use core_victorhqc_com::photo::{Error as PrepareError, PreparedPhoto, prepare_photo};
use indicatif::ProgressBar;
use snafu::prelude::*;
use std::{path::Path, time::Duration};
use tokio::task::{JoinError, JoinHandle, spawn_blocking};

pub fn start_build(path: &Path) -> JoinHandle<Result<PreparedPhoto, PrepareError>> {
    let path = path.to_owned();
    spawn_blocking(move || prepare_photo(&path))
}

pub async fn finish_build(
    build: JoinHandle<Result<PreparedPhoto, PrepareError>>,
) -> Result<PreparedPhoto, Error> {
    let progress = ProgressBar::new_spinner();
    progress.set_message("Preparing image variants...");
    progress.enable_steady_tick(Duration::from_millis(50));

    let result = build.await;
    progress.finish_and_clear();

    result.context(JoinSnafu)?.context(PrepareSnafu)
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Failed to join image preparation: {source}"))]
    Join { source: JoinError },

    #[snafu(display("Failed to prepare photo: {source}"))]
    Prepare { source: PrepareError },
}
