use crate::aws::image_size::{ImageSize, ImageType, ImageVariant};
use crate::models::photo::Orientation;
use image::{
    DynamicImage, ImageError, ImageFormat, ImageReader, codecs::jpeg::JpegEncoder,
    imageops::FilterType::Lanczos3,
};
use snafu::prelude::*;
use std::{
    io::Cursor,
    path::{Path, PathBuf},
};
use strum::IntoEnumIterator;

pub mod catalog;
pub mod delete;
pub mod edit;
pub mod exiftool;
pub mod upload;

pub struct PreparedPhoto {
    pub variants: Vec<PreparedVariant>,
    pub blurhash: String,
    pub orientation: Orientation,
}

pub struct PreparedVariant {
    pub variant: ImageVariant,
    bytes: Vec<u8>,
    dimensions: (u32, u32),
}

impl PreparedVariant {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn dimensions(&self) -> (u32, u32) {
        self.dimensions
    }

    pub fn byte_count(&self) -> usize {
        self.bytes.len()
    }

    pub fn into_parts(self) -> (ImageVariant, Vec<u8>) {
        (self.variant, self.bytes)
    }

    fn encode(variant: ImageVariant, image: &DynamicImage, quality: u8) -> Result<Self, Error> {
        let (bytes, format) = match variant.kind {
            ImageType::Jpeg => (encode_jpeg(image, quality)?, ImageFormat::Jpeg),
            ImageType::Webp => (encode_webp(image, quality)?, ImageFormat::WebP),
        };
        let dimensions = ImageReader::with_format(Cursor::new(&bytes), format)
            .into_dimensions()
            .context(MeasureSnafu)?;

        Ok(Self {
            variant,
            bytes,
            dimensions,
        })
    }
}

pub fn is_supported_source(path: &Path) -> bool {
    !path.is_dir()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg")
            })
}

pub fn prepare_photo(path: &Path) -> Result<PreparedPhoto, Error> {
    ensure!(is_supported_source(path), ExtensionSnafu { path });
    let image = image::open(path).context(OpenSnafu)?;
    let orientation = if image.width() > image.height() {
        Orientation::Landscape
    } else {
        Orientation::Portrait
    };
    let thumbnail = image.thumbnail(100, 100).into_rgba8();
    let blurhash = blurhash::encode(
        4,
        3,
        thumbnail.width(),
        thumbnail.height(),
        thumbnail.as_raw(),
    )
    .context(BlurHashSnafu)?;
    let variants = prepare_variants(&image)?;

    Ok(PreparedPhoto {
        variants,
        blurhash,
        orientation,
    })
}

fn prepare_variants(image: &DynamicImage) -> Result<Vec<PreparedVariant>, Error> {
    let mut variants = Vec::new();

    for size in ImageSize::iter() {
        let (short_side, quality) = match size {
            ImageSize::HdPlus => (1440, 85),
            ImageSize::Hd => (1080, 75),
            ImageSize::Md => (720, 75),
            ImageSize::Sm => (480, 70),
        };

        let resized = resize(image, short_side);

        for variant in ImageVariant::for_size(size) {
            variants.push(PreparedVariant::encode(variant, &resized, quality)?);
        }
    }

    Ok(variants)
}

fn resize(image: &DynamicImage, short_side: u32) -> DynamicImage {
    let (width, height) = (image.width(), image.height());
    let scale = short_side as f32 / width.min(height) as f32;

    image.resize_exact(
        (width as f32 * scale).round() as u32,
        (height as f32 * scale).round() as u32,
        Lanczos3,
    )
}

fn encode_jpeg(image: &DynamicImage, quality: u8) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();

    image
        .write_with_encoder(JpegEncoder::new_with_quality(&mut bytes, quality))
        .context(JpegSnafu)?;

    Ok(bytes)
}

fn encode_webp(image: &DynamicImage, quality: u8) -> Result<Vec<u8>, Error> {
    let encoder = webp::Encoder::from_image(image).map_err(|error| Error::Webp {
        error: error.to_string(),
    })?;

    encoder
        .encode_simple(false, f32::from(quality))
        .map(|bytes| bytes.to_vec())
        .map_err(|error| Error::Webp {
            error: format!("{error:?}"),
        })
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Invalid file, wrong extension: {}", path.display()))]
    Extension { path: PathBuf },

    #[snafu(display("Unable to open file: {source}"))]
    Open { source: ImageError },

    #[snafu(display("Failed to compute BlurHash: {source}"))]
    BlurHash { source: blurhash::Error },

    #[snafu(display("Failed to encode JPEG: {source}"))]
    Jpeg { source: ImageError },

    #[snafu(display("Failed to encode WebP: {error}"))]
    Webp { error: String },

    #[snafu(display("Failed to read dimensions of encoded image: {source}"))]
    Measure { source: ImageError },
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    #[test]
    fn report_exact_measurements() {
        let landscape = DynamicImage::ImageRgb8(RgbImage::from_pixel(12, 9, Rgb([40, 80, 120])));
        let portrait = landscape.rotate90();
        for fixture in [landscape, portrait] {
            for output in prepare_variants(&fixture).unwrap() {
                let decoded = image::load_from_memory(output.bytes()).unwrap();
                let short_side = match output.variant.size {
                    ImageSize::Sm => 480,
                    ImageSize::Md => 720,
                    ImageSize::Hd => 1080,
                    ImageSize::HdPlus => 1440,
                };
                let long_side = short_side * 4 / 3;
                let expected = if fixture.width() > fixture.height() {
                    (long_side, short_side)
                } else {
                    (short_side, long_side)
                };

                assert_eq!((decoded.width(), decoded.height()), expected);
                assert_eq!(
                    (output.dimensions(), output.byte_count()),
                    ((decoded.width(), decoded.height()), output.bytes().len()),
                    "{:?}",
                    output.variant
                );
            }
        }
    }

    #[test]
    fn it_should_be_truthy_for_jpg() {
        assert!(is_supported_source(Path::new("/example/path/my_image.jpg")));
        assert!(is_supported_source(Path::new("/example/path/my_image.JPG")));
    }

    #[test]
    fn it_should_be_truthy_for_jpeg() {
        assert!(is_supported_source(Path::new(
            "/example/path/my_image.jpeg"
        )));
        assert!(is_supported_source(Path::new(
            "/example/path/my_image.JPEG"
        )));
    }
}
