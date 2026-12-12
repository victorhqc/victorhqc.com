use gpui_kit::{
    App, ParentElement, Styled,
    component::{ActiveTheme, label::Label, tag::Tag},
    px, rems,
};

pub(crate) fn compact_tag(name: &str, cx: &App) -> Tag {
    Tag::secondary()
        .outline()
        .border_color(cx.theme().foreground.opacity(0.15))
        .rounded(px(4.))
        .px_1p5()
        .py_0p5()
        .whitespace_normal()
        .child(
            Label::new(name.to_owned())
                .id("catalog-tag")
                .min_w_0()
                .line_height(rems(1.)),
        )
}
