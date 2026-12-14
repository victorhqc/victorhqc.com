use crate::components::{compact_tag, fuzzy_match};
use core_victorhqc_com::models::collection::Collection;
use gpui_kit::{
    App, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    component::{ActiveTheme, Icon, IconName, Sizable, h_flex, label::Label},
    div,
    prelude::FluentBuilder,
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Membership {
    pub(super) tags: Vec<String>,
    pub(super) collections: Vec<CollectionInfo>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CollectionInfo {
    position: i64,
    pub(super) slug: String,
    pub(super) title: String,
}

impl Membership {
    pub(super) fn new(mut tags: Vec<String>, collections: &[Collection]) -> Self {
        tags.sort_unstable();
        tags.dedup();

        let collections = Self::matching_collections(&tags, collections);
        Self { tags, collections }
    }

    pub(super) fn refresh(&mut self, collections: &[Collection]) {
        self.collections = Self::matching_collections(&self.tags, collections);
    }

    fn matching_collections(tags: &[String], collections: &[Collection]) -> Vec<CollectionInfo> {
        collections
            .iter()
            .filter(|collection| tags.contains(&collection.source_tag))
            .map(|collection| CollectionInfo {
                position: collection.navigation_position,
                slug: collection.slug.clone(),
                title: collection.title.clone(),
            })
            .collect()
    }

    pub(super) fn uncategorized(&self) -> bool {
        self.collections.is_empty()
    }

    pub(super) fn matches(&self, query: &str) -> bool {
        self.tags.iter().any(|tag| fuzzy_match(tag, query))
            || self
                .collections
                .iter()
                .any(|collection| fuzzy_match(&collection.title, query))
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
            .children(
                self.collections
                    .iter()
                    .enumerate()
                    .map(|(index, collection)| {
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
                            .child(
                                Label::new(collection.title.clone())
                                    .id("photo-collection")
                                    .min_w_0(),
                            )
                    }),
            )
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
