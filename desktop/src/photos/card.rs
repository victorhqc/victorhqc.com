use super::membership::{self, Membership};
use crate::{components::fuzzy_match, thumbnails::Preview};
use core_victorhqc_com::{
    models::{collection::Collection, photo::Photo, tag::Tag},
    sqlx::SqliteConnection,
};
use gpui_kit::{
    App, ClickEvent, Div, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, Window,
    base::StyledExt,
    component::{ActiveTheme, button::Button, label::Label, tooltip::Tooltip, v_flex},
    div, px,
};
use std::collections::HashMap;

#[derive(Clone)]
pub(super) struct PhotoCard {
    pub(super) photo: Photo,
    pub(super) sm_digest: Option<Vec<u8>>,
    pub(super) membership: Membership,
}

impl PhotoCard {
    pub(super) const WIDTH: Pixels = px(272.);

    pub(super) fn matches(&self, query: &str) -> bool {
        let photo = &self.photo;
        query.is_empty()
            || fuzzy_match(&photo.title, query)
            || fuzzy_match(&photo.filename, query)
            || fuzzy_match(&photo.id, query)
            || photo
                .description
                .as_ref()
                .is_some_and(|text| fuzzy_match(text, query))
            || self.membership.matches(query)
    }

    pub(super) async fn load(conn: &mut SqliteConnection) -> gpui_kit::Result<Vec<Self>> {
        let photos = Photo::find_all(conn, None).await?;
        let collections = Collection::list(conn).await?;
        let mut digests = Photo::sm_jpeg_digests(conn).await?;
        let mut tags_by_photo: HashMap<String, Vec<String>> = HashMap::new();
        for photos in photos.chunks(500) {
            let ids = photos.iter().map(|photo| photo.id.clone()).collect();
            for (id, tag) in Tag::find_by_photo_ids(conn, &ids).await? {
                tags_by_photo.entry(id).or_default().push(tag.name);
            }
        }
        Ok(photos
            .into_iter()
            .rev()
            .map(|photo| {
                let tags = tags_by_photo.remove(&photo.id).unwrap_or_default();
                Self {
                    sm_digest: digests.remove(&photo.id),
                    photo,
                    membership: Membership::new(tags, &collections),
                }
            })
            .collect())
    }

    pub(super) fn render(
        &self,
        preview: Preview,
        warning: &SharedString,
        cx: &App,
        open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        let warning = self.membership.uncategorized().then_some(warning);
        let label = match warning {
            Some(message) => format!("{}, {message}", self.photo.title),
            None => self.photo.title.clone(),
        };
        let button = Button::new(format!("photo-{}", self.photo.id))
            .outline()
            .w_full()
            .h_auto()
            .rounded_lg()
            .p_2()
            .accessibility_label(label)
            .on_click(open)
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .child(preview.frame.h(px(144.)))
                    .child(self.render_metadata(cx))
                    .children(warning.map(|message| membership::warning(message.clone(), cx))),
            );
        div()
            .relative()
            .w(Self::WIDTH)
            .max_w_full()
            .flex_shrink_0()
            .child(button)
            .children(preview.reload)
    }

    fn render_metadata(&self, cx: &App) -> impl IntoElement {
        let filename = SharedString::from(self.photo.filename.clone());
        v_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .gap_1()
            .child(
                Label::new(self.photo.title.clone())
                    .id("photo-card-title")
                    .w_full()
                    .truncate()
                    .font_semibold(),
            )
            .child(
                div()
                    .id("filename-hover")
                    .max_w_full()
                    .child(
                        Label::new(filename.clone())
                            .id("photo-filename")
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .tooltip(move |window, cx| Tooltip::new(filename.clone()).build(window, cx)),
            )
            .children(self.membership.tag_row(cx))
    }
}
