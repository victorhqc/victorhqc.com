use crate::components::DesktopIcon;
use core_victorhqc_com::models::photo::Photo;
use gpui_kit::{
    ClipboardItem, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled,
    base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        label::Label,
        tooltip::Tooltip,
    },
    div,
};

pub(super) fn photo_heading(photo: &Photo, copy_label: SharedString) -> impl IntoElement {
    let id = SharedString::from(photo.id.clone());
    let full_id = id.clone();
    h_flex()
        .gap_2()
        .min_w_0()
        .items_baseline()
        .child(
            Label::new(photo.title.clone())
                .id("photo-title")
                .min_w_0()
                .truncate()
                .font_semibold()
                .text_xl(),
        )
        .child(
            div()
                .id("photo-id-hover")
                .flex_shrink_0()
                .child(
                    Button::new("copy-photo-id")
                        .ghost()
                        .small()
                        .icon(DesktopIcon::Copy)
                        .h_auto()
                        .px_1()
                        .accessibility_label(copy_label)
                        .child(
                            Label::new(id.chars().take(8).collect::<String>())
                                .id("photo-id")
                                .text_xs(),
                        )
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(full_id.to_string()));
                        }),
                )
                .tooltip(move |window, cx| {
                    let id = id.clone();
                    Tooltip::element(move |_, _| Label::new(id.clone()).id("full-photo-id"))
                        .build(window, cx)
                }),
        )
}
