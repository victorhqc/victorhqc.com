use super::{Error, Photo, SqlxSnafu};
use crate::aws::image_size::ImageVariant;
use snafu::ResultExt;
use sqlx::SqliteConnection;
use std::collections::HashMap;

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
    pub sha256: Option<Vec<u8>>,
    #[sqlx(flatten)]
    pub measurements: VariantMeasurements,
}

impl Photo {
    pub async fn sm_jpeg_digests(
        conn: &mut SqliteConnection,
    ) -> Result<HashMap<String, Vec<u8>>, Error> {
        let rows = sqlx::query_as(
            "SELECT photo_id, sha256 FROM photo_variant_measurements
             WHERE size = ? AND format = ? AND sha256 IS NOT NULL",
        )
        .bind(ImageVariant::SM_JPEG.size.as_ref())
        .bind(ImageVariant::SM_JPEG.kind.as_ref())
        .fetch_all(conn)
        .await
        .context(SqlxSnafu)?;

        Ok(rows.into_iter().collect())
    }

    pub(crate) async fn find_variant_measurements(
        &self,
        conn: &mut SqliteConnection,
    ) -> Result<Vec<StoredVariant>, Error> {
        sqlx::query_as::<_, StoredVariant>(
            "SELECT size, format, width, height, byte_count, sha256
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
        sha256: Option<Vec<u8>>,
    ) -> Result<(), Error> {
        sqlx::query(
            "INSERT INTO photo_variant_measurements (photo_id, size, format, width, height, byte_count, sha256)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (photo_id, size, format) DO UPDATE SET
               width = excluded.width, height = excluded.height, byte_count = excluded.byte_count,
               sha256 = excluded.sha256",
        )
        .bind(&self.id)
        .bind(variant.size.as_ref())
        .bind(variant.kind.as_ref())
        .bind(measurement.width)
        .bind(measurement.height)
        .bind(measurement.byte_count)
        .bind(sha256)
        .execute(conn)
        .await
        .context(SqlxSnafu)?;

        Ok(())
    }
}
