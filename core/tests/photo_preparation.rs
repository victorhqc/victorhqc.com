use core_victorhqc_com::{
    aws::image_size::{ImageSize, ImageType},
    photo::prepare_photo,
};
use image::{ImageFormat, Rgb, RgbImage};

#[test]
fn prepare_every_expected_variant_offline() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.jpg");
    RgbImage::from_pixel(12, 8, Rgb([40, 80, 120]))
        .save(&source)
        .unwrap();

    let prepared = prepare_photo(&source).unwrap();

    assert_eq!(prepared.variants.len(), 8);
    for size in [
        ImageSize::Sm,
        ImageSize::Md,
        ImageSize::Hd,
        ImageSize::HdPlus,
    ] {
        for (kind, format) in [
            (ImageType::Jpeg, ImageFormat::Jpeg),
            (ImageType::Webp, ImageFormat::WebP),
        ] {
            let output = prepared
                .variants
                .iter()
                .find(|output| output.variant.size == size && output.variant.kind == kind)
                .unwrap_or_else(|| panic!("Missing {size} {kind}"));
            assert_eq!(image::guess_format(output.bytes()).unwrap(), format);
        }
    }
}
