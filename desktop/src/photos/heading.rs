use core_victorhqc_com::models::photo::Photo;
use gpui_kit::{
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled,
    component::{h_flex, label::Label, tooltip::Tooltip},
    div,
};

pub(super) fn photo_heading(photo: &Photo) -> impl IntoElement {
    let id = SharedString::from(photo.id.clone());
    h_flex()
        .gap_2()
        .min_w_0()
        .items_baseline()
        .child(
            Label::new(photo.title.clone())
                .id("photo-title")
                .min_w_0()
                .truncate()
                .text_xl(),
        )
        .child(
            div()
                .id("photo-id-hover")
                .flex_shrink_0()
                .child(
                    Label::new(id.chars().take(8).collect::<String>())
                        .id("photo-id")
                        .text_xs(),
                )
                .tooltip(move |window, cx| {
                    let id = id.clone();
                    Tooltip::element(move |_, _| Label::new(id.clone()).id("full-photo-id"))
                        .build(window, cx)
                }),
        )
}
