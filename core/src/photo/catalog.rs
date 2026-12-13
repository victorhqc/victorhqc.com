use super::PreparedVariant;
use crate::{
    aws::image_size::ImageVariant,
    models::photo::{Photo, db},
};
use sqlx::SqliteConnection;

pub use db::VariantMeasurements;

impl From<&PreparedVariant> for VariantMeasurements {
    fn from(output: &PreparedVariant) -> Self {
        let (width, height) = output.dimensions();
        Self {
            width,
            height,
            byte_count: output.byte_count() as i64,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct CatalogVariant {
    pub variant: ImageVariant,
    pub measurements: Option<VariantMeasurements>,
    pub sha256: Option<Vec<u8>>,
}

pub async fn inspect_photo(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Vec<CatalogVariant>, db::Error> {
    let photo = Photo::find_by_id(conn, id).await?;
    inspect_variants(conn, &photo).await
}

pub async fn inspect_variants(
    conn: &mut SqliteConnection,
    photo: &Photo,
) -> Result<Vec<CatalogVariant>, db::Error> {
    let rows = photo.find_variant_measurements(conn).await?;

    Ok(ImageVariant::expected()
        .map(|variant| {
            let measurements = rows.iter().find(|row| {
                row.size == variant.size.as_ref() && row.format == variant.kind.as_ref()
            });
            CatalogVariant {
                variant,
                measurements: measurements.map(|row| row.measurements),
                sha256: measurements.and_then(|row| row.sha256.clone()),
            }
        })
        .collect())
}
