mod card;
mod delete;
mod editor;
mod grid;
mod heading;
mod layout;
mod membership;
mod variants;

use crate::{
    app::run_in_background,
    components::{DesktopIcon, TagInput, confirm_discard, confirm_empty_homepage},
    thumbnails::Thumbnails,
};
use card::PhotoCard;
use core_victorhqc_com::{
    aws::{S3, image_size::ImageVariant},
    db::get_pool,
    models::{
        collection::Collection,
        exif_meta::{ExifMeta, from_exif::PhotographyDetailsError},
        photo::Photo,
        tag::Tag,
    },
    photo::{
        catalog::{CatalogVariant, inspect_variants},
        exiftool::{self, read_metadata},
        is_supported_source, prepare_photo,
        upload::{Error as UploadError, PhotoUpload, UploadOutcome, UploadTarget, upload_photo},
    },
    sqlx::{Connection, SqliteConnection},
};
use editor::PhotoEditor;
use gpui_kit::{
    App, AppContext, Context, Entity, ExternalPaths, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, PathPromptOptions, Render, SharedString, StatefulInteractiveElement, Styled,
    Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, Sizable,
        alert::Alert,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputEvent, InputState},
        label::Label,
        spinner::Spinner,
        v_flex,
    },
    div,
    prelude::FluentBuilder,
    px,
};
use grid::PhotoGrid;
use layout::Layout;
use membership::Membership;
use rust_i18n::t;
use std::{path::PathBuf, rc::Rc, sync::Arc};

enum Page {
    Loading,
    List,
    Detail(Result<PhotoDetail, SharedString>),
    Draft(Draft),
    Error(SharedString),
}

struct PhotoDetail {
    photo: Photo,
    collections: Vec<Collection>,
    membership: Membership,
    variants: Vec<CatalogVariant>,
    zero_focal_length: bool,
    mode: DetailMode,
}

enum DetailMode {
    ReadOnly,
    Editing(PhotoEditor),
    Deleting,
    DeleteFailed,
}

impl PhotoDetail {
    async fn load(conn: &mut SqliteConnection, id: &str) -> gpui_kit::Result<Self> {
        let photo = Photo::find_by_id(conn, id).await?;
        let tags = Tag::find_by_photo_ids(conn, &vec![photo.id.clone()])
            .await?
            .into_iter()
            .map(|(_, tag)| tag.name)
            .collect();
        let collections = Collection::list(conn).await?;
        let membership = Membership::new(tags, &collections);
        let variants = inspect_variants(conn, &photo).await?;
        let zero_focal_length = ExifMeta::has_zero_focal_length(conn, id).await?;

        Ok(Self {
            photo,
            collections,
            membership,
            variants,
            zero_focal_length,
            mode: DetailMode::ReadOnly,
        })
    }

    fn editor(&self) -> Option<&PhotoEditor> {
        match &self.mode {
            DetailMode::Editing(editor) => Some(editor),
            _ => None,
        }
    }

    fn sm_digest(&self) -> Option<&[u8]> {
        self.variants
            .iter()
            .find(|entry| entry.variant == ImageVariant::SM_JPEG)?
            .sha256
            .as_deref()
    }
}

struct Draft {
    target: DraftTarget,
    recipe: Entity<InputState>,
    stage: Stage,
    error: Option<DraftError>,
}

enum DraftError {
    Message(SharedString),
    Source(SharedString),
}

impl Draft {
    fn busy(&self) -> bool {
        matches!(self.stage, Stage::Preparing | Stage::Uploading)
    }

    fn begin_transfer(
        &mut self,
        allow_empty_homepage: bool,
        cx: &App,
    ) -> Result<Option<Transfer>, &'static str> {
        if !matches!(self.stage, Stage::Ready(_)) {
            return Ok(None);
        }

        let target = self.target.upload_target(allow_empty_homepage, cx)?;
        let bucket = std::env::var("AWS_BUCKET_NAME")
            .ok()
            .filter(|bucket| !bucket.trim().is_empty())
            .ok_or("upload_bucket_required")?;
        let recipe_name = self.recipe.read(cx).value().trim().to_owned();
        let recipe_name = (!recipe_name.is_empty()).then_some(recipe_name);

        let Stage::Ready(source) = std::mem::replace(&mut self.stage, Stage::Uploading) else {
            unreachable!()
        };
        self.error = None;
        Ok(Some(Transfer {
            source,
            bucket,
            target,
            recipe_name,
        }))
    }
}

enum DraftTarget {
    New {
        title: Entity<InputState>,
        tags: Entity<TagInput>,
    },
    Replace(Photo),
}

impl DraftTarget {
    fn upload_target(
        &self,
        allow_empty_homepage: bool,
        cx: &App,
    ) -> Result<UploadTarget, &'static str> {
        match self {
            Self::New { title, tags } => {
                let title = title.read(cx).value().trim().to_owned();

                if title.is_empty() {
                    return Err("upload_title_required");
                }

                Ok(UploadTarget::New {
                    title,
                    tags: tags.read(cx).selected().to_vec(),
                })
            }
            Self::Replace(photo) => Ok(UploadTarget::Replace {
                id: photo.id.clone(),
                allow_empty_homepage,
            }),
        }
    }

    fn heading(&self) -> &'static str {
        match self {
            Self::New { .. } => "new_photo",
            Self::Replace(_) => "replace_photo",
        }
    }
}

enum Stage {
    ChooseSource,
    Preparing,
    Ready(PhotoUpload),
    Uploading,
}

fn prepare_upload(path: PathBuf) -> gpui_kit::Result<PhotoUpload> {
    let exif = read_metadata(&path)?;
    let prepared = prepare_photo(&path)?;

    Ok(PhotoUpload {
        path,
        exif,
        prepared,
    })
}

struct Transfer {
    source: PhotoUpload,
    bucket: String,
    target: UploadTarget,
    recipe_name: Option<String>,
}

impl Transfer {
    async fn run(self, db_url: String) -> gpui_kit::Result<UploadOutcome> {
        let pool = get_pool(&db_url).await?;
        let storage = S3::new(&self.bucket).await;

        Ok(upload_photo(&pool, &storage, self.source, self.target, || {
            self.recipe_name
        })
        .await?)
    }
}

pub(crate) struct PhotosView {
    db_url: String,
    locale: &'static str,
    photos: Arc<Vec<PhotoCard>>,
    search: Option<Entity<InputState>>,
    layout: Layout,
    grid: PhotoGrid,
    thumbnails: Rc<Thumbnails>,
    page: Page,
}

impl PhotosView {
    pub(crate) fn is_list(&self) -> bool {
        matches!(self.page, Page::List)
    }

    pub(crate) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.text("search_photos");

        let field = self.search.get_or_insert_with(|| {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder(label));

            cx.subscribe(&field, |view, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    view.reset_grid(cx);
                    cx.notify();
                }
            })
            .detach();

            field
        });

        field.update(cx, |field, cx| field.focus(window, cx));

        cx.notify();
    }

    pub(crate) fn close_search(&mut self, cx: &mut Context<Self>) {
        if let Some(field) = self.search.take() {
            if !field.read(cx).value().is_empty() {
                self.reset_grid(cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn back_button(photos: &Entity<Self>, cx: &App) -> Option<Button> {
        let view = photos.read(cx);
        let disabled = match &view.page {
            Page::Detail(_) => view.saving(),
            Page::Draft(draft) if matches!(draft.target, DraftTarget::New { .. }) => draft.busy(),
            _ => return None,
        };
        let back = view.text("back_to_photos");
        let photos = photos.clone();
        Some(
            Button::new("back-to-photos")
                .ghost()
                .small()
                .icon(DesktopIcon::ArrowLeft)
                .accessibility_label(back.clone())
                .tooltip(back)
                .disabled(disabled)
                .on_click(move |_, window, cx| {
                    photos.update(cx, |view, cx| {
                        if view.has_unsaved_changes(cx) {
                            confirm_discard(
                                view.locale,
                                &view.text("discard_photo_changes"),
                                window,
                                cx,
                                |view, _, cx| view.back_to_list(cx),
                            );
                        } else {
                            view.back_to_list(cx);
                        }
                    })
                }),
        )
    }

    pub(crate) fn detail_heading(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let Page::Detail(Ok(detail)) = &self.page else {
            return None;
        };

        Some(
            v_flex()
                .gap_1()
                .min_w_0()
                .child(heading::photo_heading(
                    &detail.photo,
                    self.text("copy_photo_id"),
                ))
                .child(
                    Label::new(detail.photo.filename.clone())
                        .id("photo-filename")
                        .truncate()
                        .text_color(cx.theme().muted_foreground),
                ),
        )
    }

    fn back_to_list(&mut self, cx: &mut Context<Self>) {
        self.page = Page::List;
        cx.notify();
    }

    pub(crate) fn new(
        db_url: String,
        locale: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let url = db_url.clone();
        let list = run_in_background(cx, list_photos(url));

        cx.spawn_in(window, async move |view, cx| {
            let result = list.await;
            let _ = view.update_in(cx, |view, _, cx| {
                view.page = match result {
                    Ok(photos) => {
                        view.set_photos(photos, cx);
                        Page::List
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        Page::Error(view.text("open_failed"))
                    }
                };
                cx.notify();
            });
        })
        .detach();

        Self {
            db_url,
            locale,
            photos: Arc::default(),
            search: None,
            layout: Layout::restore(cx),
            grid: PhotoGrid::new(),
            thumbnails: Rc::new(Thumbnails::configured(locale)),
            page: Page::Loading,
        }
    }

    fn set_photos(&mut self, photos: Vec<PhotoCard>, cx: &App) {
        self.photos = photos.into();
        self.reset_grid(cx);
    }

    fn reset_grid(&mut self, cx: &App) {
        let query = self.search_query(cx);
        self.grid.reset(
            self.layout,
            &self.photos,
            query.trim(),
            self.text("uncategorized"),
        );
    }

    fn refresh_grid(&mut self, cx: &App) {
        self.grid.refresh(
            self.layout,
            &self.photos,
            self.search_query(cx).trim(),
            self.text("uncategorized"),
        );
    }

    fn search_query(&self, cx: &App) -> SharedString {
        self.search
            .as_ref()
            .map(|field| field.read(cx).value())
            .unwrap_or_default()
    }

    pub(crate) fn refresh_memberships(
        &mut self,
        collections: &[Collection],
        cx: &mut Context<Self>,
    ) {
        for card in Arc::make_mut(&mut self.photos) {
            card.membership.refresh(collections);
        }

        if let Page::Detail(Ok(detail)) = &mut self.page {
            detail.collections = collections.to_vec();
            detail.membership.refresh(collections);
        }

        self.reset_grid(cx);
        cx.notify();
    }

    fn text(&self, key: &str) -> SharedString {
        t!(key, locale = self.locale).into_owned().into()
    }

    fn inspect(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Loading;
        let url = self.db_url.clone();
        let inspect = run_in_background(cx, async move {
            let mut conn = SqliteConnection::connect(&url).await?;
            PhotoDetail::load(&mut conn, &id).await
        });

        cx.spawn_in(window, async move |view, cx| {
            let result = inspect.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.page = Page::Detail(match result {
                    Ok(detail) => {
                        if let Some(index) = view.invalidate_changed_card(&detail, window, cx) {
                            let card = &mut Arc::make_mut(&mut view.photos)[index];
                            card.photo = detail.photo.clone();
                            card.membership = detail.membership.clone();
                            card.sm_digest = detail.sm_digest().map(<[u8]>::to_vec);
                            view.refresh_grid(cx);
                        }
                        Ok(detail)
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        Err(view.text("inspect_failed"))
                    }
                });

                cx.notify();
            });
        })
        .detach();

        cx.notify();
    }

    pub(crate) fn new_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = cx.new(|cx| InputState::new(window, cx));
        title.update(cx, |field, cx| field.focus(window, cx));
        let tags = Self::tag_input(self.db_url.clone(), Vec::new(), window, cx);
        self.start_draft(DraftTarget::New { title, tags }, window, cx);
    }

    fn start_draft(&mut self, target: DraftTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Draft(Draft {
            target,
            recipe: cx.new(|cx| InputState::new(window, cx)),
            stage: Stage::ChooseSource,
            error: None,
        });
        cx.notify();
    }

    fn tag_input(
        db_url: String,
        selected: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TagInput> {
        let names = run_in_background(cx, active_tags(db_url));

        cx.new(|cx: &mut Context<TagInput>| {
            cx.spawn(async move |input, cx| match names.await {
                Ok(tags) => {
                    let _ = input.update(cx, |input, cx| input.set_active_tags(tags, cx));
                }
                Err(error) => eprintln!("{error:#}"),
            })
            .detach();
            TagInput::new(selected, window, cx)
        })
    }

    fn choose_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });

        self.prepare_source(
            async move {
                match choice.await {
                    Ok(result) => Ok(result?.and_then(|paths| paths.into_iter().next())),
                    Err(_) => Ok(None),
                }
            },
            window,
            cx,
        );
    }

    fn drop_source(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let [path] = paths.paths() else {
            return self.show_draft_error("drop_one_jpeg", cx);
        };
        if !is_supported_source(path) {
            return self.show_draft_error("drop_one_jpeg", cx);
        }

        self.prepare_source(std::future::ready(Ok(Some(path.clone()))), window, cx);
    }

    fn prepare_source(
        &mut self,
        choice: impl Future<Output = gpui_kit::Result<Option<PathBuf>>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Page::Draft(draft) = &mut self.page else {
            return;
        };
        if !matches!(draft.stage, Stage::ChooseSource) {
            return;
        }
        draft.stage = Stage::Preparing;
        draft.error = None;
        cx.spawn_in(window, async move |view, cx| {
            let prepared = match choice.await {
                Ok(Some(path)) => cx
                    .background_spawn(async move { prepare_upload(path) })
                    .await
                    .map(Some),
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };

            let _ = view.update_in(cx, |view, _, cx| {
                let (stage, error) = match prepared {
                    Ok(Some(source)) => (Stage::Ready(source), None),
                    Ok(None) => (Stage::ChooseSource, None),
                    Err(error) => {
                        eprintln!("{error}");
                        let message = view.source_error(error.downcast_ref::<exiftool::Error>());
                        (Stage::ChooseSource, Some(DraftError::Source(message)))
                    }
                };
                if let Page::Draft(draft) = &mut view.page {
                    draft.stage = stage;
                    draft.error = error;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn source_error(&self, error: Option<&exiftool::Error>) -> SharedString {
        let Some(exiftool::Error::Photography { source }) = error else {
            return self.text("prepare_failed");
        };
        let field = self.text(match source {
            PhotographyDetailsError::Aperture => "exif_aperture",
            PhotographyDetailsError::ShutterSpeed => "exif_shutter_speed",
            PhotographyDetailsError::FocalLength => "exif_focal_length",
            PhotographyDetailsError::Iso => "exif_iso",
            PhotographyDetailsError::CameraMaker => "exif_camera_maker",
            PhotographyDetailsError::CameraName => "exif_camera_model",
            PhotographyDetailsError::LensMaker => "exif_lens_maker",
        });
        t!("invalid_exif_field", locale = self.locale, field = field)
            .into_owned()
            .into()
    }

    fn transfer(
        &mut self,
        allow_empty_homepage: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Page::Draft(draft) = &mut self.page else {
            return;
        };
        let transfer = match draft.begin_transfer(allow_empty_homepage, cx) {
            Ok(Some(transfer)) => transfer,
            Ok(None) => return,
            Err(key) => return self.show_draft_error(key, cx),
        };

        let upload = run_in_background(cx, transfer.run(self.db_url.clone()));

        cx.spawn_in(window, async move |view, cx| {
            let result = upload.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.finish_transfer(result, window, cx);
            });
        })
        .detach();

        cx.notify();
    }

    fn finish_transfer(
        &mut self,
        result: gpui_kit::Result<UploadOutcome>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(UploadOutcome::Uploaded(id)) => self.open_uploaded_photo(id, window, cx),
            Ok(UploadOutcome::NeedsHomepageConfirmation(source)) => {
                confirm_empty_homepage(
                    self.locale,
                    window,
                    cx,
                    move |view, confirmed, window, cx| {
                        if let Page::Draft(draft) = &mut view.page {
                            draft.stage = Stage::Ready(source);
                            if confirmed {
                                view.transfer(true, window, cx);
                            }
                        }
                    },
                );
            }
            Err(error) => {
                if let Page::Draft(draft) = &mut self.page {
                    draft.stage = Stage::ChooseSource;
                }
                let key = if matches!(
                    error.downcast_ref::<UploadError>(),
                    Some(UploadError::RecipeName)
                ) {
                    "upload_recipe_required"
                } else {
                    eprintln!("{error:#}");
                    "upload_failed"
                };
                self.show_draft_error(key, cx);
            }
        }
    }

    fn show_draft_error(&mut self, key: &str, cx: &mut Context<Self>) {
        let error = self.text(key);

        if let Page::Draft(draft) = &mut self.page {
            draft.error = Some(DraftError::Message(error));
            cx.notify();
        }
    }

    fn cancel_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Draft(draft) = &self.page else {
            return;
        };
        if draft.busy() {
            return;
        }
        match &draft.target {
            DraftTarget::Replace(photo) => self.inspect(photo.id.clone(), window, cx),
            DraftTarget::New { .. } => self.back_to_list(cx),
        }
    }

    fn invalidate_changed_card(
        &self,
        detail: &PhotoDetail,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        let (index, old) = self
            .photos
            .iter()
            .enumerate()
            .find(|(_, card)| card.photo.id == detail.photo.id)?;

        if old.sm_digest.as_deref() != detail.sm_digest() {
            self.thumbnails
                .invalidate(&old.photo, old.sm_digest.as_deref(), window, cx);
        } else if old.membership == detail.membership
            && old.photo.title == detail.photo.title
            && old.photo.description == detail.photo.description
        {
            return None;
        }

        Some(index)
    }

    fn open_uploaded_photo(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Loading;
        let refresh = run_in_background(cx, load_uploaded_photo(self.db_url.clone(), id));

        cx.spawn_in(window, async move |view, cx| {
            let result = refresh.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.page = Page::Detail(match result {
                    Ok((photos, detail)) => {
                        view.invalidate_changed_card(&detail, window, cx);
                        view.set_photos(photos, cx);
                        Ok(detail)
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        Err(view.text("upload_refresh_failed"))
                    }
                });
                cx.notify();
            });
        })
        .detach();

        cx.notify();
    }

    fn render_draft(&self, draft: &Draft, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex()
            .id("draft-fields-and-preview")
            .overflow_y_scroll()
            .mx_neg_1()
            .px_1()
            .pb_1()
            .min_h_0()
            .gap_4()
            .child(Label::new(self.text(draft.target.heading())).text_xl())
            .when_some(draft.error.as_ref(), |this, error| match error {
                DraftError::Message(message) => this.child(
                    Label::new(message.clone())
                        .id("photo-error")
                        .text_color(cx.theme().danger),
                ),
                DraftError::Source(message) => this.child(
                    div().id("photo-parse-error").test_support().child(
                        Alert::error("invalid-photo-source", message.clone())
                            .icon(DesktopIcon::Bug)
                            .title(self.text("prepare_failed_title")),
                    ),
                ),
            })
            .child(self.render_draft_fields(draft, cx))
            .children(self.render_draft_source(&draft.stage, cx));

        v_flex()
            .w_full()
            .max_w(px(640.))
            .min_h_0()
            .gap_4()
            .child(body)
            .child(self.render_draft_actions(draft, cx))
    }

    fn field(
        &self,
        id: &'static str,
        name: &str,
        state: &Entity<InputState>,
        disabled: bool,
    ) -> impl IntoElement + use<> {
        let label = self.text(name);

        v_flex()
            .gap_1()
            .child(Label::new(label.clone()).text_sm())
            .child(
                Input::new(state)
                    .id(id)
                    .aria_label(label)
                    .disabled(disabled),
            )
    }

    fn render_draft_fields(&self, draft: &Draft, cx: &App) -> impl IntoElement + use<> {
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .map(|this| match &draft.target {
                DraftTarget::New { title, tags } => this
                    .child(self.field("photo-upload-title", "title", title, draft.busy()))
                    .child(TagInput::field(tags, self.locale, draft.busy(), cx)),
                DraftTarget::Replace(photo) => {
                    this.child(heading::photo_heading(photo, self.text("copy_photo_id")))
                }
            })
            .child(self.field(
                "photo-upload-recipe",
                "upload_recipe_name",
                &draft.recipe,
                draft.busy(),
            ))
    }

    fn render_draft_source(&self, stage: &Stage, cx: &App) -> Option<impl IntoElement> {
        let this = v_flex().min_w_0().gap_2();
        Some(match stage {
            Stage::ChooseSource => return None,
            Stage::Preparing => this.child(
                h_flex()
                    .gap_2()
                    .child(Spinner::new().small().icon(DesktopIcon::LoaderPinwheel))
                    .child(Label::new(self.text("preparing_photo"))),
            ),
            Stage::Ready(source) => this
                .child(Label::new(
                    source
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                ))
                .when(source.exif.details.focal_length.value == 0.0, |section| {
                    section.child(self.focal_length_warning("zero_focal_length_upload_help"))
                })
                .child(Label::new(self.text("preview_heading")).id("preview-heading"))
                .child(variants::table(
                    "prepared-variants",
                    self.locale,
                    source
                        .prepared
                        .variants
                        .iter()
                        .map(|output| (&output.variant, Some(output.into()))),
                    cx,
                )),
            Stage::Uploading => this.child(Label::new(self.text("uploading_photo"))),
        })
    }

    fn render_draft_actions(&self, draft: &Draft, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_shrink_0()
            .justify_end()
            .border_t_1()
            .border_color(cx.theme().border)
            .pt_3()
            .gap_2()
            .when(matches!(draft.stage, Stage::ChooseSource), |actions| {
                actions.child(
                    h_flex()
                        .id("drop-photo-source")
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .justify_center()
                        .rounded_md()
                        .border_1()
                        .border_dashed()
                        .border_color(cx.theme().border)
                        .px_2()
                        .py_1()
                        .child(
                            Label::new(self.text("drop_jpeg_here"))
                                .text_sm()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .drag_over::<ExternalPaths>(|style, _, _, cx| {
                            style.border_color(cx.theme().primary).bg(cx.theme().accent)
                        })
                        .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                            view.drop_source(paths, window, cx)
                        })),
                )
            })
            .child(
                Button::new("cancel-upload")
                    .secondary()
                    .label(self.text("cancel"))
                    .disabled(draft.busy())
                    .on_click(cx.listener(|view, _, window, cx| view.cancel_draft(window, cx))),
            )
            .when(matches!(draft.stage, Stage::ChooseSource), |actions| {
                actions.child(
                    Button::new("choose-photo-source")
                        .primary()
                        .label(self.text("choose_photo_source"))
                        .on_click(
                            cx.listener(|view, _, window, cx| view.choose_source(window, cx)),
                        ),
                )
            })
            .when(matches!(draft.stage, Stage::Ready(_)), |this| {
                this.child(
                    Button::new("transfer-photo")
                        .primary()
                        .label(self.text("transfer_photo"))
                        .on_click(
                            cx.listener(|view, _, window, cx| view.transfer(false, window, cx)),
                        ),
                )
            })
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let photos = self.photos.clone();
        let warning = self.text("not_in_collection");
        let thumbnails = self.thumbnails.clone();
        let view = cx.weak_entity();

        v_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                h_flex().child(
                    Button::new("new-photo")
                        .primary()
                        .icon(DesktopIcon::Plus)
                        .label(self.text("new_photo"))
                        .on_click(cx.listener(|view, _, window, cx| view.new_photo(window, cx))),
                ),
            )
            .map(|content| {
                if photos.is_empty() {
                    return content.child(Label::new(self.text("no_photos")));
                }
                if self.grid.is_empty() {
                    return content.child(Label::new(self.text("no_photo_matches")));
                }

                content.child(
                    self.grid
                        .render(photos, self.locale, cx, move |card, window, cx| {
                            let selected = card.photo.id.clone();
                            let view = view.clone();
                            let preview = thumbnails.preview(
                                &card.photo,
                                card.sm_digest.as_deref(),
                                ObjectFit::Cover,
                                window,
                                cx,
                            );
                            card.render(preview, &warning, cx, move |_, window, cx| {
                                let _ = view.update(cx, |view, cx| {
                                    view.inspect(selected.clone(), window, cx);
                                });
                            })
                        }),
                )
            })
    }

    fn render_detail(
        &self,
        detail: &Result<PhotoDetail, SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let page = v_flex().gap_3();
        let detail = match detail {
            Ok(detail) => detail,
            Err(error) => return page.child(self.render_error(error, cx)),
        };
        let replacement = detail.photo.clone();
        let preview = self.thumbnails.preview(
            &detail.photo,
            detail.sm_digest(),
            ObjectFit::Contain,
            window,
            cx,
        );
        let editor = detail.editor();
        let preview_membership = editor.map(|editor| {
            Membership::new(
                editor.tags.read(cx).selected().to_vec(),
                &detail.collections,
            )
        });
        let membership = preview_membership.as_ref().unwrap_or(&detail.membership);

        page.child(if let Some(editor) = editor {
            self.edit_actions(editor, cx)
        } else if matches!(detail.mode, DetailMode::Deleting) {
            Spinner::new().into_any_element()
        } else {
            h_flex()
                .gap_2()
                .child(
                    Button::new("edit-photo")
                        .secondary()
                        .icon(DesktopIcon::Pencil)
                        .label(self.text("edit"))
                        .on_click(cx.listener(|view, _, window, cx| view.edit_photo(window, cx))),
                )
                .child(
                    Button::new("replace-photo")
                        .primary()
                        .icon(DesktopIcon::ImageUp)
                        .label(self.text("replace_photo"))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.start_draft(DraftTarget::Replace(replacement.clone()), window, cx);
                        })),
                )
                .child(self.photo_actions(cx))
                .into_any_element()
        })
        .when(matches!(detail.mode, DetailMode::DeleteFailed), |page| {
            page.child(self.render_error(&self.text("archive_photo_failed"), cx))
        })
        .child(
            preview
                .frame
                .id("detail-preview")
                .relative()
                .h(px(if editor.is_some() { 180. } else { 240. }))
                .children(preview.reload),
        )
        .map(|page| match editor {
            Some(editor) => page.child(self.edit_fields(editor, cx)),
            None => page
                .when_some(detail.photo.description.clone(), |page, text| {
                    page.child(Label::new(text).id("photo-description").whitespace_normal())
                })
                .children(detail.membership.tag_row(cx)),
        })
        .map(|page| {
            if membership.uncategorized() {
                page.child(membership::warning(self.text("not_in_collection"), cx))
            } else {
                page.child(membership.collection_row(self.text("collections"), cx))
            }
        })
        .when(detail.zero_focal_length, |page| {
            page.child(self.focal_length_warning("zero_focal_length_help"))
        })
        .child(self.render_measurements(detail, cx))
    }

    fn focal_length_warning(&self, help: &str) -> impl IntoElement + use<> {
        div().id("focal-length-warning").test_support().child(
            Alert::warning("zero-focal-length", self.text(help))
                .title(self.text("zero_focal_length_title")),
        )
    }

    fn render_measurements(&self, detail: &PhotoDetail, cx: &App) -> impl IntoElement {
        v_flex()
            .gap_3()
            .when(
                detail.variants.iter().any(|v| v.measurements.is_none()),
                |section| {
                    section.child(
                        div().id("measurements-warning").test_support().child(
                            Alert::warning(
                                "missing-measurements",
                                self.text("missing_measurements_help"),
                            )
                            .title(self.text("missing_measurements_title")),
                        ),
                    )
                },
            )
            .child(variants::table(
                "catalog-variants",
                self.locale,
                detail
                    .variants
                    .iter()
                    .map(|entry| (&entry.variant, entry.measurements)),
                cx,
            ))
    }

    fn render_error(&self, error: &SharedString, cx: &App) -> impl IntoElement {
        Label::new(error.clone())
            .id("photo-error")
            .text_color(cx.theme().danger)
    }
}

async fn active_tags(url: String) -> gpui_kit::Result<Vec<String>> {
    let mut conn = SqliteConnection::connect(&url).await?;
    Ok(Tag::list_active_names(&mut conn).await?)
}

async fn list_photos(url: String) -> gpui_kit::Result<Vec<PhotoCard>> {
    let mut conn = SqliteConnection::connect(&url).await?;
    PhotoCard::load(&mut conn).await
}

async fn load_uploaded_photo(
    url: String,
    id: String,
) -> gpui_kit::Result<(Vec<PhotoCard>, PhotoDetail)> {
    let mut conn = SqliteConnection::connect(&url).await?;
    let photos = PhotoCard::load(&mut conn).await?;
    let detail = PhotoDetail::load(&mut conn, &id).await?;
    Ok((photos, detail))
}

impl Render for PhotosView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("photos-content")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(!matches!(self.page, Page::List | Page::Draft(_)), |this| {
                this.overflow_y_scroll()
            })
            .gap_3()
            .map(|content| match &self.page {
                Page::Loading => content.child(Label::new(self.text("loading"))),
                Page::Error(error) => content.child(self.render_error(error, cx)),
                Page::Draft(draft) => content.child(self.render_draft(draft, cx)),
                Page::List => content.child(self.render_list(cx)),
                Page::Detail(detail) => content.child(self.render_detail(detail, window, cx)),
            })
    }
}
