use core_victorhqc_com::{
    aws::image_size::{ImageSize, ImageType, ImageVariant},
    photo::catalog::VariantMeasurements,
};
use gpui_kit::{
    App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled,
    base::{TestSupportExt, TestTextExt},
    component::{ActiveTheme, h_flex, label::Label, tooltip::Tooltip, v_flex},
    div,
};
use rust_i18n::t;

fn file_size(bytes: i64) -> String {
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["kB", "MB", "GB", "TB", "PB", "EB"] {
        if (value * 10.).round() < 10_000. {
            break;
        }
        value /= 1000.;
        unit = next;
    }
    format!("{} {unit}", (value * 10.).round() / 10.)
}

pub(super) fn table<'a>(
    id: &'static str,
    locale: &'static str,
    variants: impl Iterator<Item = (&'a ImageVariant, Option<VariantMeasurements>)>,
    cx: &App,
) -> impl IntoElement {
    let row = || h_flex().w_full().gap_2().px_3().text_sm();
    let header = |key| {
        Label::new(t!(key, locale = locale).into_owned())
            .text_xs()
            .text_color(cx.theme().muted_foreground)
    };
    v_flex()
        .id(id)
        .w_full()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .overflow_hidden()
        .child(
            row()
                .bg(cx.theme().muted)
                .py_1()
                .child(header("variant_column").flex_1())
                .child(header("dimensions_column").flex_1())
                .child(header("file_size_column").flex_1().text_right()),
        )
        .children(variants.map(|(variant, measurements)| {
            let size = match variant.size {
                ImageSize::Sm => "SM",
                ImageSize::Md => "MD",
                ImageSize::Hd => "HD",
                ImageSize::HdPlus => "HD+",
            };
            let kind = match variant.kind {
                ImageType::Jpeg => "JPEG",
                ImageType::Webp => "WebP",
            };
            let row = row()
                .id(format!("variant-{}-{}", variant.size, variant.kind))
                .py_0p5()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    Label::new(format!("{size} {kind}"))
                        .id("variant-name")
                        .flex_1(),
                );
            match measurements {
                Some(m) => {
                    let exact: SharedString =
                        t!("encoded_bytes", locale = locale, bytes = m.byte_count)
                            .into_owned()
                            .into();
                    row.child(
                        Label::new(format!("{} × {} px", m.width, m.height))
                            .id("variant-dimensions")
                            .flex_1(),
                    )
                    .child(
                        h_flex().flex_1().justify_end().child(
                            div()
                                .id("size-hover")
                                .test_support()
                                .aria_description(exact.clone())
                                .child(Label::new(file_size(m.byte_count)).id("variant-size"))
                                .tooltip(move |window, cx| {
                                    let exact = exact.clone();
                                    Tooltip::element(move |_, _| {
                                        exact.clone().test_text(exact.clone())
                                    })
                                    .build(window, cx)
                                }),
                        ),
                    )
                }
                None => row
                    .child(
                        Label::new(t!("variant_not_recorded", locale = locale).into_owned())
                            .id("variant-missing")
                            .flex_1()
                            .italic()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(div().flex_1()),
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::file_size;

    #[test]
    fn display_file_sizes_in_decimal_units() {
        for (bytes, label) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1 kB"),
            (949696, "949.7 kB"),
            (999999, "1 MB"),
            (1250000, "1.3 MB"),
            (2000000000, "2 GB"),
        ] {
            assert_eq!(file_size(bytes), label);
        }
    }
}
