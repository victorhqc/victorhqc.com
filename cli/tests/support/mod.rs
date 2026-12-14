use core_victorhqc_com::sqlx;
use std::process::Output;

pub async fn seed_recorded_metadata(conn: &mut sqlx::SqliteConnection) {
    sqlx::raw_sql(
        "UPDATE photos SET blurhash = 'hash' WHERE id = 'photo-1';
         INSERT INTO exif_metas (id, photo_id, rating, iso, aperture, shutter_speed, focal_length,
             exposure_compensation, camera_maker, lens_maker, crop_factor, camera_name,
             date_taken, city, lens_name)
         VALUES ('original', 'photo-1', 1, 800, 2.8, '1/100', 35, -0.3, 'Leica', 'Leica', 1, 'M11',
             '2025-06-15', 'Berlin', 'Summicron 35mm');
         CREATE TEMP TABLE exif_before AS SELECT * FROM exif_metas;
         INSERT INTO photo_variant_measurements (photo_id, size, format, width, height, byte_count)
         VALUES ('photo-1', 'Sm', 'Jpeg', 12, 8, 500);",
    )
    .execute(conn)
    .await
    .unwrap();
}

pub async fn assert_recorded_metadata_preserved(conn: &mut sqlx::SqliteConnection) {
    let exif_changed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT * FROM exif_before EXCEPT SELECT * FROM exif_metas)",
    )
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert!(!exif_changed, "recorded EXIF changed or was removed");

    let retained: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM photo_variant_measurements
         WHERE photo_id = 'photo-1' AND size = 'Sm'
         AND format = 'Jpeg' AND width = 12 AND height = 8 AND byte_count = 500)",
    )
    .fetch_one(conn)
    .await
    .unwrap();
    assert!(retained, "variant measurements changed or were removed");
}

pub fn assert_homepage_refusal(output: &Output) {
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: The homepage would have no landscape photos.\nConfirm with --allow-empty-homepage.\n",
        "expected only the error and flag guidance, not an interactive prompt"
    );
}
