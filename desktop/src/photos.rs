mod card;
mod heading;
mod variants;

use crate::{
    app::run_in_background,
    components::DesktopIcon,
    thumbnails::{ThumbnailState, Thumbnails},
};
use card::PhotoCard;
use core_victorhqc_com::{
    aws::S3,
    db::get_pool,
    models::photo::Photo,
    photo::{
        PreparedPhoto,
        catalog::{CatalogVariant, inspect_photo},
        exiftool::read_metadata,
        is_supported_source, prepare_photo,
        upload::{
            Error as UploadError, PhotoUpload, UploadTarget, parse_upload_tags, upload_photo,
        },
    },
    sqlx::{Connection, SqliteConnection},
};
use fuji::exif::ExifData;
use gpui_kit::{
    App, AppContext, Context, Entity, ExternalPaths, InteractiveElement, IntoElement,
    ListAlignment, ListState, ParentElement, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement, Styled, Window,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, Sizable,
        alert::Alert,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputState},
        label::Label,
        spinner::Spinner,
        v_flex,
    },
    div, list,
    prelude::FluentBuilder,
    px,
};
use rust_i18n::t;
use std::{path::PathBuf, sync::Arc};

const CARDS_PER_ROW: usize = 2;

enum Page {
    Loading,
    List,
    Detail(Result<PhotoDetail, SharedString>),
    Draft(Draft),
    Error(SharedString),
}

struct PhotoDetail {
    photo: Photo,
    variants: Vec<CatalogVariant>,
}

struct Draft {
    target: DraftTarget,
    recipe: Entity<InputState>,
    stage: Stage,
    error: Option<SharedString>,
}

impl Draft {
    fn busy(&self) -> bool {
        matches!(self.stage, Stage::Preparing | Stage::Uploading)
    }

    fn begin_transfer(&mut self, cx: &App) -> Result<Option<Transfer>, &'static str> {
        if !matches!(self.stage, Stage::Ready(_)) {
            return Ok(None);
        }

        let target = self.target.upload_target(cx)?;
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
        tags: Entity<InputState>,
    },
    Replace(Photo),
}

impl DraftTarget {
    fn upload_target(&self, cx: &App) -> Result<UploadTarget, &'static str> {
        match self {
            Self::New { title, tags } => {
                let title = title.read(cx).value().trim().to_owned();
                if title.is_empty() {
                    return Err("upload_title_required");
                }
                Ok(UploadTarget::New {
                    title,
                    tags: parse_upload_tags(&tags.read(cx).value()),
                })
            }
            Self::Replace(photo) => Ok(UploadTarget::Replace {
                id: photo.id.clone(),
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
    Ready(PreparedSource),
    Uploading,
}

struct PreparedSource {
    path: PathBuf,
    exif: Vec<ExifData>,
    photo: PreparedPhoto,
}

impl PreparedSource {
    fn new(path: PathBuf) -> gpui_kit::Result<Self> {
        let exif = read_metadata(&path)?;
        let photo = prepare_photo(&path)?;
        Ok(Self { path, exif, photo })
    }
}

struct Transfer {
    source: PreparedSource,
    bucket: String,
    target: UploadTarget,
    recipe_name: Option<String>,
}

impl Transfer {
    async fn run(self, db_url: String) -> gpui_kit::Result<String> {
        let pool = get_pool(&db_url).await?;
        let storage = S3::new(&self.bucket).await;
        Ok(upload_photo(
            &pool,
            &storage,
            PhotoUpload {
                source: &self.source.path,
                exif: &self.source.exif,
                prepared: self.source.photo,
            },
            self.target,
            || self.recipe_name,
        )
        .await?)
    }
}

pub(crate) struct PhotosView {
    db_url: String,
    locale: &'static str,
    photos: Arc<[PhotoCard]>,
    list_state: ListState,
    thumbnails: Option<Thumbnails>,
    page: Page,
}

impl PhotosView {
    pub(crate) fn is_detail(&self) -> bool {
        matches!(self.page, Page::Detail(_))
    }

    pub(crate) fn back_to_list(&mut self, cx: &mut Context<Self>) {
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
                        view.set_photos(photos);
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
            list_state: ListState::new(0, ListAlignment::Top, px(128.)),
            thumbnails: Thumbnails::configured(),
            page: Page::Loading,
        }
    }

    fn set_photos(&mut self, photos: Vec<PhotoCard>) {
        self.list_state.reset(photos.len().div_ceil(CARDS_PER_ROW));
        self.photos = photos.into();
    }

    fn text(&self, key: &str) -> SharedString {
        t!(key, locale = self.locale).into_owned().into()
    }

    fn inspect(&mut self, photo: Photo, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Loading;
        let url = self.db_url.clone();
        let id = photo.id.clone();
        let inspect = run_in_background(cx, inspect_variants(url, id));

        cx.spawn_in(window, async move |view, cx| {
            let result = inspect.await;
            let _ = view.update_in(cx, |view, _, cx| {
                view.page = Page::Detail(match result {
                    Ok(variants) => Ok(PhotoDetail { photo, variants }),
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

    fn start_draft(
        &mut self,
        replacement: Option<Photo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match replacement {
            Some(photo) => DraftTarget::Replace(photo),
            None => DraftTarget::New {
                title: cx.new(|cx| InputState::new(window, cx)),
                tags: cx.new(|cx| InputState::new(window, cx)),
            },
        };
        self.page = Page::Draft(Draft {
            target,
            recipe: cx.new(|cx| InputState::new(window, cx)),
            stage: Stage::ChooseSource,
            error: None,
        });
        cx.notify();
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
                    .background_spawn(async move { PreparedSource::new(path) })
                    .await
                    .map(Some),
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };

            let _ = view.update_in(cx, |view, _, cx| {
                let error_label = view.text("prepare_failed");
                if let Page::Draft(draft) = &mut view.page {
                    draft.stage = match prepared {
                        Ok(Some(source)) => Stage::Ready(source),
                        Ok(None) => Stage::ChooseSource,
                        Err(error) => {
                            eprintln!("{error}");
                            draft.error = Some(error_label);
                            Stage::ChooseSource
                        }
                    };
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn transfer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Draft(draft) = &mut self.page else {
            return;
        };
        let transfer = match draft.begin_transfer(cx) {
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
        result: gpui_kit::Result<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(id) => self.open_uploaded_photo(id, window, cx),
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
            draft.error = Some(error);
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
            DraftTarget::Replace(photo) => self.inspect(photo.clone(), window, cx),
            DraftTarget::New { .. } => {
                self.page = Page::List;
                cx.notify();
            }
        }
    }

    fn open_uploaded_photo(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Loading;
        let refresh = run_in_background(cx, load_uploaded_photo(self.db_url.clone(), id));
        cx.spawn_in(window, async move |view, cx| {
            let result = refresh.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.page = Page::Detail(match result {
                    Ok((photos, photo, variants)) => {
                        if let Some(thumbnails) = &view.thumbnails
                            && view.photos.iter().any(|card| card.photo.id == photo.id)
                        {
                            thumbnails.invalidate(&photo, window, cx);
                        }
                        view.set_photos(photos);
                        Ok(PhotoDetail { photo, variants })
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
            .min_h_0()
            .gap_4()
            .child(Label::new(self.text(draft.target.heading())).text_xl())
            .when_some(draft.error.clone(), |this, error| {
                this.child(
                    Label::new(error)
                        .id("photo-error")
                        .text_color(cx.theme().danger),
                )
            })
            .child(self.render_draft_fields(draft))
            .children(self.render_draft_source(&draft.stage, cx));
        v_flex()
            .w_full()
            .max_w(px(640.))
            .min_h_0()
            .gap_4()
            .child(body)
            .child(self.render_draft_actions(draft, cx))
    }

    fn render_draft_fields(&self, draft: &Draft) -> impl IntoElement {
        let field = |id: &'static str, name, state: &Entity<InputState>| {
            let label = self.text(name);
            v_flex()
                .gap_1()
                .child(Label::new(label.clone()).text_sm())
                .child(
                    Input::new(state)
                        .id(id)
                        .aria_label(label)
                        .disabled(draft.busy()),
                )
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .map(|this| match &draft.target {
                DraftTarget::New { title, tags } => this
                    .child(field("photo-upload-title", "title", title))
                    .child(field("photo-upload-tags", "upload_tags", tags)),
                DraftTarget::Replace(photo) => this.child(heading::photo_heading(photo)),
            })
            .child(field(
                "photo-upload-recipe",
                "upload_recipe_name",
                &draft.recipe,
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
                .child(Label::new(self.text("preview_heading")).id("preview-heading"))
                .child(variants::table(
                    "prepared-variants",
                    self.locale,
                    source
                        .photo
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
                        .on_click(cx.listener(|view, _, window, cx| view.transfer(window, cx))),
                )
            })
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let photos = self.photos.clone();
        let thumbnails = self.thumbnails.clone();
        let unavailable = self.text("thumbnail_unavailable");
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
                        .on_click(
                            cx.listener(|view, _, window, cx| view.start_draft(None, window, cx)),
                        ),
                ),
            )
            .map(|content| {
                if photos.is_empty() {
                    return content.child(Label::new(self.text("no_photos")));
                }
                content.child(
                    list(self.list_state.clone(), move |index, window, cx| {
                        let start = index * CARDS_PER_ROW;
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_start()
                            .gap_3()
                            .pb_3()
                            .children(photos[start..].iter().take(CARDS_PER_ROW).map(|card| {
                                let selected = card.photo.clone();
                                let view = view.clone();
                                let image = thumbnails
                                    .as_ref()
                                    .map_or(ThumbnailState::Unavailable, |storage| {
                                        storage.image(&card.photo, window, cx)
                                    });
                                card.button(image, unavailable.clone(), cx).on_click(
                                    move |_, window, cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            view.inspect(selected.clone(), window, cx);
                                        });
                                    },
                                )
                            }))
                            .into_any_element()
                    })
                    .flex_1()
                    .min_h_0(),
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
        let preview = self
            .thumbnails
            .as_ref()
            .map_or(ThumbnailState::Unavailable, |storage| {
                storage.image(&detail.photo, window, cx)
            });
        let height = if matches!(preview, ThumbnailState::Unavailable) {
            px(36.)
        } else {
            px(240.)
        };
        page.child(
            h_flex().child(
                Button::new("replace-photo")
                    .primary()
                    .label(self.text("replace_photo"))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.start_draft(Some(replacement.clone()), window, cx);
                    })),
            ),
        )
        .child(
            preview
                .frame(
                    gpui_kit::ObjectFit::Contain,
                    self.text("thumbnail_unavailable"),
                    cx,
                )
                .id("detail-preview")
                .h(height),
        )
        .child(self.render_measurements(detail, cx))
    }

    fn render_measurements(&self, detail: &PhotoDetail, cx: &App) -> impl IntoElement {
        let photo = &detail.photo;
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(heading::photo_heading(photo))
                    .child(Label::new(photo.filename.clone()).italic()),
            )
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

async fn list_photos(url: String) -> gpui_kit::Result<Vec<PhotoCard>> {
    let mut conn = SqliteConnection::connect(&url).await?;
    PhotoCard::load(&mut conn).await
}

async fn inspect_variants(url: String, id: String) -> gpui_kit::Result<Vec<CatalogVariant>> {
    let mut conn = SqliteConnection::connect(&url).await?;
    Ok(inspect_photo(&mut conn, &id).await?)
}

async fn load_uploaded_photo(
    url: String,
    id: String,
) -> gpui_kit::Result<(Vec<PhotoCard>, Photo, Vec<CatalogVariant>)> {
    let mut conn = SqliteConnection::connect(&url).await?;
    let photos = PhotoCard::load(&mut conn).await?;
    let photo = Photo::find_by_id(&mut conn, &id).await?;
    let variants = inspect_photo(&mut conn, &id).await?;
    Ok((photos, photo, variants))
}

impl Render for PhotosView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("photos-content")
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
