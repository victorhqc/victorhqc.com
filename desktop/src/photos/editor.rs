use super::{DetailMode, Page, PhotoDetail, PhotosView};
use crate::{
    app::run_in_background,
    components::{DesktopIcon, TagInput, confirm_empty_homepage},
};
use core_victorhqc_com::{
    models::collection::Error as CollectionError,
    photo::edit::{Error as EditError, edit_photo},
    sqlx::{Connection, SqliteConnection},
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        h_flex,
        input::{InputState, Textarea, TextareaState},
        label::Label,
        v_flex,
    },
};

pub(super) struct PhotoEditor {
    title: Entity<InputState>,
    description: Entity<TextareaState>,
    pub(super) tags: Entity<TagInput>,
    saving: bool,
    error: Option<SharedString>,
}

struct Changes {
    title: Option<String>,
    description: Option<String>,
    tags: Option<String>,
}

impl Changes {
    async fn save(&self, url: &str, id: &str, confirmed: bool) -> Result<(), EditError> {
        let mut conn = SqliteConnection::connect(url)
            .await
            .map_err(|source| EditError::Edit { source })?;
        edit_photo(
            &mut conn,
            id,
            self.title.as_deref(),
            self.description.as_deref(),
            self.tags.as_deref(),
            confirmed,
        )
        .await
    }
}

impl PhotoDetail {
    fn changes(&self, cx: &App) -> Option<Changes> {
        let editor = self.editor()?;
        let title = editor.title.read(cx).value();
        let title = (title.as_ref() != self.photo.title).then(|| title.to_string());
        let description = editor.description.read(cx).value();
        let original = self.photo.description.as_deref().unwrap_or_default();
        let description = (description.as_ref() != original).then(|| description.to_string());
        let mut tags = editor.tags.read(cx).selected().to_vec();
        tags.sort_unstable();
        let tags = (tags != self.membership.tags).then(|| tags.join(","));
        (title.is_some() || description.is_some() || tags.is_some()).then_some(Changes {
            title,
            description,
            tags,
        })
    }
}

impl PhotosView {
    pub(super) fn edit_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Detail(Ok(detail)) = &mut self.page else {
            return;
        };

        let title =
            cx.new(|cx| InputState::new(window, cx).default_value(detail.photo.title.clone()));
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 4)
                .default_value(detail.photo.description.clone().unwrap_or_default())
        });

        let tags = Self::tag_input(
            self.db_url.clone(),
            detail.membership.tags.clone(),
            window,
            cx,
        );
        title.update(cx, |field, cx| field.focus(window, cx));

        detail.mode = DetailMode::Editing(PhotoEditor {
            title,
            description,
            tags,
            saving: false,
            error: None,
        });
        cx.notify();
    }

    pub(crate) fn editing(&self) -> bool {
        matches!(&self.page, Page::Detail(Ok(detail)) if detail.editor().is_some())
    }

    pub(crate) fn saving(&self) -> bool {
        matches!(&self.page, Page::Detail(Ok(detail)) if matches!(detail.mode,
            DetailMode::Deleting | DetailMode::Editing(PhotoEditor { saving: true, .. })
        ))
    }

    pub(crate) fn has_unsaved_changes(&self, cx: &App) -> bool {
        let Page::Detail(Ok(detail)) = &self.page else {
            return false;
        };
        detail.changes(cx).is_some()
    }

    pub(crate) fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        if let Page::Detail(Ok(detail)) = &mut self.page
            && detail.editor().is_some_and(|editor| !editor.saving)
        {
            detail.mode = DetailMode::ReadOnly;
            cx.notify();
        }
    }

    fn resume_edit(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        if let Page::Detail(Ok(detail)) = &mut self.page
            && let DetailMode::Editing(editor) = &mut detail.mode
        {
            editor.saving = false;
            editor.error = error;

            cx.notify();
        }
    }

    pub(crate) fn save_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving() {
            return;
        }

        let Page::Detail(Ok(detail)) = &self.page else {
            return;
        };

        let Some(changes) = detail.changes(cx) else {
            return self.cancel_edit(cx);
        };

        self.submit_photo(changes, false, window, cx);
    }

    fn submit_photo(
        &mut self,
        changes: Changes,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Page::Detail(Ok(detail)) = &mut self.page else {
            return;
        };

        let DetailMode::Editing(editor) = &mut detail.mode else {
            return;
        };

        let id = detail.photo.id.clone();
        editor.saving = true;
        editor.error = None;

        cx.notify();

        let url = self.db_url.clone();
        let save = run_in_background(cx, async move {
            let result = changes.save(&url, &id, confirmed).await;
            (id, changes, result)
        });

        cx.spawn_in(window, async move |view, cx| {
            let (id, changes, result) = save.await;
            let _ = view.update_in(cx, |view, window, cx| match result {
                Ok(()) => view.inspect(id, window, cx),
                Err(EditError::Homepage {
                    source: CollectionError::HomepageConfirmation,
                }) => {
                    confirm_empty_homepage(
                        view.locale,
                        window,
                        cx,
                        move |view, confirmed, window, cx| {
                            if confirmed {
                                view.submit_photo(changes, true, window, cx);
                            } else {
                                view.resume_edit(None, cx);
                            }
                        },
                    );
                }
                Err(EditError::InvalidTitle) => {
                    view.resume_edit(Some(view.text("required_title")), cx)
                }
                Err(error) => {
                    eprintln!("{error:#}");
                    view.resume_edit(Some(view.text("photo_save_failed")), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn edit_actions(&self, editor: &PhotoEditor, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .gap_2()
            .child(
                Button::new("save-photo")
                    .primary()
                    .icon(DesktopIcon::Save)
                    .label(self.text(if editor.saving { "saving" } else { "save" }))
                    .disabled(editor.saving)
                    .on_click(cx.listener(|view, _, window, cx| view.save_photo(window, cx))),
            )
            .child(
                Button::new("cancel-photo-edit")
                    .secondary()
                    .disabled(editor.saving)
                    .label(self.text("cancel"))
                    .on_click(cx.listener(|view, _, _, cx| view.cancel_edit(cx))),
            )
            .children(
                editor
                    .error
                    .as_ref()
                    .map(|error| self.render_error(error, cx)),
            )
            .into_any_element()
    }

    pub(super) fn edit_fields(&self, editor: &PhotoEditor, cx: &App) -> impl IntoElement + use<> {
        let description = self.text("photo_description");
        v_flex()
            .gap_2()
            .child(self.field("photo-edit-title", "title", &editor.title, editor.saving))
            .child(
                v_flex()
                    .id("photo-edit-description")
                    .gap_1()
                    .child(Label::new(description.clone()).text_sm())
                    .child(
                        Textarea::new(&editor.description)
                            .aria_label(description)
                            .disabled(editor.saving),
                    ),
            )
            .child(TagInput::field(
                &editor.tags,
                self.locale,
                editor.saving,
                cx,
            ))
    }
}
