use crate::components::compact_tag;
use core_victorhqc_com::models::collection::Collection;
use gpui_kit::{
    App, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    component::{ActiveTheme, Icon, IconName, Sizable, h_flex, label::Label},
    div,
    prelude::FluentBuilder,
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Membership {
    tags: Vec<String>,
    titles: Vec<String>,
}

impl Membership {
    pub(super) fn new(mut tags: Vec<String>, collections: &[Collection]) -> Self {
        tags.sort_unstable();
        tags.dedup();

        let titles = Self::matching_titles(&tags, collections);

        Self { tags, titles }
    }

    pub(super) fn refresh(&mut self, collections: &[Collection]) {
        self.titles = Self::matching_titles(&self.tags, collections);
    }

    fn matching_titles(tags: &[String], collections: &[Collection]) -> Vec<String> {
        collections
            .iter()
            .filter(|collection| tags.contains(&collection.source_tag))
            .map(|collection| collection.title.clone())
            .collect()
    }

    pub(super) fn uncategorized(&self) -> bool {
        self.titles.is_empty()
    }

    pub(super) fn tag_row(&self, cx: &App) -> Option<impl IntoElement> {
        (!self.tags.is_empty()).then(|| {
            h_flex().w_full().flex_wrap().gap_1().children(
                self.tags
                    .iter()
                    .enumerate()
                    .map(|(index, tag)| div().id(index).max_w_full().child(compact_tag(tag, cx))),
            )
        })
    }

    pub(super) fn collection_row(&self, label: SharedString, cx: &App) -> impl IntoElement {
        h_flex()
            .flex_wrap()
            .gap_2()
            .child(Label::new(label).text_color(cx.theme().muted_foreground))
            .children(self.titles.iter().enumerate().map(|(index, title)| {
                h_flex()
                    .id(index)
                    .max_w_full()
                    .gap_2()
                    .when(index > 0, |item| {
                        item.child(
                            Label::new("·")
                                .id("collection-separator")
                                .text_color(cx.theme().muted_foreground),
                        )
                    })
                    .child(Label::new(title.clone()).id("photo-collection").min_w_0())
            }))
    }
}

pub(super) fn warning(message: SharedString, cx: &App) -> impl IntoElement {
    h_flex()
        .max_w_full()
        .gap_1()
        .child(
            Icon::new(IconName::TriangleAlert)
                .small()
                .text_color(cx.theme().warning),
        )
        .child(
            Label::new(message)
                .id("collection-warning")
                .text_sm()
                .whitespace_normal(),
        )
}
