use core_victorhqc_com::photo::{Error as PrepareError, prepare_photo};
use snafu::prelude::*;
use std::{io, path::Path};

pub async fn debug_compression(src: &Path) -> Result<(), Error> {
    let prepared = prepare_photo(src).context(PrepareSnafu)?;
    let debug_dir = Path::new("__debug_compression__");
    std::fs::create_dir_all(debug_dir).context(WriteSnafu)?;

    for output in prepared.variants {
        let target = debug_dir
            .join(output.variant.size.to_string())
            .with_extension(output.variant.kind.to_string().to_ascii_lowercase());
        std::fs::write(target, output.bytes()).context(WriteSnafu)?;
    }

    Ok(())
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Failed to prepare photo: {source}"))]
    Prepare { source: PrepareError },

    #[snafu(display("Failed to write debug output: {source}"))]
    Write { source: io::Error },
}
