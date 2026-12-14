use super::{DetailMode, Page, PhotosView};
use crate::{
    app::run_in_background,
    components::{DesktopIcon, confirm_destructive, confirm_empty_homepage},
};
use core_victorhqc_com::{
    models::collection::Error as CollectionError,
    photo::delete::{Error, delete_photo},
    sqlx::{Connection, SqliteConnection},
};
use gpui_kit::{
    Context, IntoElement, Window,
    component::{
        IconName,
        button::{Button, ButtonVariants},
        menu::{DropdownMenu, PopupMenuItem},
    },
};
use rust_i18n::t;
use std::sync::Arc;

impl PhotosView {
    pub(super) fn photo_actions(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let label = self.text("photo_actions");
        let archive = self.text("archive");
        let view = cx.weak_entity();
        Button::new("photo-actions")
            .ghost()
            .icon(IconName::Ellipsis)
            .accessibility_label(label.clone())
            .tooltip(label)
            .dropdown_menu(move |menu, _, _| {
                let view = view.clone();
                menu.item(
                    PopupMenuItem::new(archive.clone())
                        .icon(DesktopIcon::Archive)
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |view, cx| view.confirm_deletion(window, cx));
                        }),
                )
            })
    }

    fn confirm_deletion(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Detail(Ok(detail)) = &self.page else {
            return;
        };
        let id = detail.photo.id.clone();
        confirm_destructive(
            self.locale,
            &t!(
                "archive_photo",
                locale = self.locale,
                title = &detail.photo.title
            ),
            Some(&self.text("archive_photo_links")),
            ["cancel", "archive"],
            window,
            cx,
            move |view, window, cx| view.submit_deletion(id, false, window, cx),
        );
    }

    fn submit_deletion(
        &mut self,
        id: String,
        allow_empty_homepage: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Page::Detail(Ok(detail)) = &mut self.page else {
            return;
        };
        if detail.photo.id != id || detail.editor().is_some() {
            return;
        }
        detail.mode = DetailMode::Deleting;
        cx.notify();
        let url = self.db_url.clone();
        let photo_id = id.clone();
        let delete = run_in_background(cx, async move {
            let mut conn = SqliteConnection::connect(&url)
                .await
                .map_err(|source| Error::Delete { source })?;
            delete_photo(&mut conn, &photo_id, allow_empty_homepage).await
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = delete.await;
            let _ = view.update_in(cx, |view, window, cx| match result {
                Ok(()) => {
                    Arc::make_mut(&mut view.photos).retain(|card| card.photo.id != id);
                    view.refresh_grid(cx);
                    view.back_to_list(cx);
                }
                Err(Error::Homepage {
                    source: CollectionError::HomepageConfirmation,
                }) => {
                    confirm_empty_homepage(
                        view.locale,
                        window,
                        cx,
                        move |view, confirmed, window, cx| {
                            if confirmed {
                                view.submit_deletion(id, true, window, cx);
                            } else if let Page::Detail(Ok(detail)) = &mut view.page {
                                detail.mode = DetailMode::ReadOnly;
                            }
                        },
                    );
                }
                Err(error) => {
                    eprintln!("{error}");
                    if let Page::Detail(Ok(detail)) = &mut view.page {
                        detail.mode = DetailMode::DeleteFailed;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}
