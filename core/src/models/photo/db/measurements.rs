use super::{Error, Photo, SqlxSnafu};
use crate::aws::image_size::ImageVariant;
use snafu::ResultExt;
use sqlx::SqliteConnection;

#[derive(Clone, Copy, Debug, Eq, PartialEq, sqlx::FromRow)]
pub struct VariantMeasurements {
    pub width: u32,
    pub height: u32,
    pub byte_count: i64,
}

#[derive(sqlx::FromRow)]
pub(crate) struct StoredVariant {
    pub size: String,
    pub format: String,
    #[sqlx(flatten)]
    pub measurements: VariantMeasurements,
}

impl Photo {
    pub(crate) async fn find_variant_measurements(
        &self,
        conn: &mut SqliteConnection,
    ) -> Result<Vec<StoredVariant>, Error> {
        sqlx::query_as::<_, StoredVariant>(
            "SELECT size, format, width, height, byte_count
             FROM photo_variant_measurements WHERE photo_id = ?",
        )
        .bind(&self.id)
        .fetch_all(conn)
        .await
        .context(SqlxSnafu)
    }

    pub(crate) async fn save_variant_measurements(
        &self,
        conn: &mut SqliteConnection,
        variant: &ImageVariant,
        measurement: VariantMeasurements,
    ) -> Result<(), Error> {
        sqlx::query(
            "INSERT INTO photo_variant_measurements (photo_id, size, format, width, height, byte_count)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (photo_id, size, format) DO UPDATE SET
               width = excluded.width, height = excluded.height, byte_count = excluded.byte_count",
        )
        .bind(&self.id)
        .bind(variant.size.as_ref())
        .bind(variant.kind.as_ref())
        .bind(measurement.width)
        .bind(measurement.height)
        .bind(measurement.byte_count)
        .execute(conn)
        .await
        .context(SqlxSnafu)?;
        Ok(())
    }
}
