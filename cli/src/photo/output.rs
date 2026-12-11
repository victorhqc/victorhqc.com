use core_victorhqc_com::{
    aws::image_size::ImageVariant,
    photo::{PreparedPhoto, catalog::VariantMeasurements},
};
use std::io::{self, Write};

pub fn print_prepared(prepared: &PreparedPhoto) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    for output in &prepared.variants {
        write_variant(&mut stdout, &output.variant, Some(output.into()))?;
    }
    stdout.flush()
}

pub fn write_variant(
    output: &mut impl Write,
    variant: &ImageVariant,
    measurements: Option<VariantMeasurements>,
) -> io::Result<()> {
    let ImageVariant { size, kind } = variant;
    match measurements {
        Some(VariantMeasurements {
            width,
            height,
            byte_count,
        }) => {
            writeln!(
                output,
                "{size} {kind}: {width}x{height}, {byte_count} bytes"
            )
        }
        None => writeln!(output, "{size} {kind}: not recorded"),
    }
}
