use crate::app::run_in_background;
use core_victorhqc_com::{
    aws::{
        S3,
        image_size::{ImageSize, ImageType, ImageVariant},
    },
    db::get_pool,
    models::photo::Photo,
    photo::{
        PreparedPhoto,
        catalog::{CatalogVariant, VariantMeasurements, inspect_photo},
        exiftool::read_metadata,
        prepare_photo,
        upload::{
            Error as UploadError, PhotoUpload, UploadTarget, parse_upload_tags, upload_photo,
        },
    },
    sqlx::{Connection, SqliteConnection},
};
use fuji::exif::ExifData;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    component::{
        ActiveTheme, Disableable,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputState},
        label::Label,
        v_flex,
    },
    div,
    prelude::FluentBuilder,
};
use rust_i18n::t;
use std::path::PathBuf;

enum Page {
    Loading,
    List,
    Detail {
        photo: Photo,
        variants: Vec<CatalogVariant>,
        uploaded: bool,
    },
    Draft(Draft),
    Error(SharedString),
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
    photos: Vec<Photo>,
    page: Page,
}

impl PhotosView {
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
                        view.photos = photos;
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
            photos: Vec::new(),
            page: Page::Loading,
        }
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
                view.page = match result {
                    Ok(variants) => Page::Detail {
                        photo,
                        variants,
                        uploaded: false,
                    },
                    Err(error) => {
                        eprintln!("{error}");
                        Page::Error(view.text("inspect_failed"))
                    }
                };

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
        let Page::Draft(draft) = &mut self.page else {
            return;
        };
        if !matches!(draft.stage, Stage::ChooseSource) {
            return;
        }
        draft.stage = Stage::Preparing;
        draft.error = None;
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });

        cx.spawn_in(window, async move |view, cx| {
            let prepared = match choice.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => cx
                        .background_spawn(async move { PreparedSource::new(path) })
                        .await
                        .map(Some),
                    None => Ok(None),
                },
                Ok(Err(error)) => Err(error),
                Ok(Ok(None)) | Err(_) => Ok(None),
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
            let _ = view.update_in(cx, |view, _, cx| {
                view.page = match result {
                    Ok((photos, photo, variants)) => {
                        view.photos = photos;
                        Page::Detail {
                            photo,
                            variants,
                            uploaded: true,
                        }
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        Page::Error(view.text("upload_refresh_failed"))
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn variants<'a>(
        &self,
        id: &'static str,
        variants: impl Iterator<Item = (&'a ImageVariant, Option<VariantMeasurements>)>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .flex_col()
            .gap_1()
            .children(variants.map(|(variant, measurements)| {
                let size = match variant.size {
                    ImageSize::Sm => "SM",
                    ImageSize::Md => "MD",
                    ImageSize::Hd => "HD",
                    ImageSize::HdPlus => "HD+",
                };
                let kind = match variant.kind {
                    ImageType::Jpeg => "JPEG",
                    ImageType::Webp => "WebP",
                };
                let data = match measurements {
                    Some(m) => t!(
                        "variant_measurements",
                        locale = self.locale,
                        width = m.width,
                        height = m.height,
                        bytes = m.byte_count,
                    )
                    .into_owned(),
                    None => self.text("variant_not_recorded").to_string(),
                };
                Label::new(format!("{size} {kind}: {data}"))
                    .id(format!("variant-{}-{}", variant.size, variant.kind))
            }))
    }

    fn render_draft(&self, draft: &Draft, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(Label::new(self.text(draft.target.heading())).text_xl())
            .when_some(draft.error.clone(), |this, error| {
                this.child(
                    Label::new(error)
                        .id("photo-error")
                        .text_color(cx.theme().danger),
                )
            })
            .child(
                h_flex()
                    .gap_4()
                    .items_start()
                    .child(self.render_draft_fields(draft))
                    .child(self.render_draft_source(&draft.stage, cx)),
            )
            .child(self.render_draft_actions(draft, cx))
    }

    fn render_draft_fields(&self, draft: &Draft) -> impl IntoElement {
        let field = |id: &'static str, name, state: &Entity<InputState>| {
            let label = self.text(name);
            v_flex().gap_1().child(Label::new(label.clone())).child(
                Input::new(state)
                    .id(id)
                    .aria_label(label)
                    .disabled(draft.busy()),
            )
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .map(|this| match &draft.target {
                DraftTarget::New { title, tags } => this
                    .child(field("photo-upload-title", "title", title))
                    .child(field("photo-upload-tags", "upload_tags", tags)),
                DraftTarget::Replace(photo) => this
                    .child(Label::new(photo.title.clone()))
                    .child(Label::new(photo.id.clone()).text_sm()),
            })
            .child(field(
                "photo-upload-recipe",
                "upload_recipe_name",
                &draft.recipe,
            ))
    }

    fn render_draft_source(&self, stage: &Stage, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().flex_1().min_w_0().gap_2().map(|this| match stage {
            Stage::ChooseSource => this.child(
                h_flex().child(
                    Button::new("choose-photo-source")
                        .primary()
                        .label(self.text("choose_photo_source"))
                        .on_click(
                            cx.listener(|view, _, window, cx| view.choose_source(window, cx)),
                        ),
                ),
            ),
            Stage::Preparing => this.child(Label::new(self.text("preparing_photo"))),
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
                .child(
                    self.variants(
                        "prepared-variants",
                        source
                            .photo
                            .variants
                            .iter()
                            .map(|output| (&output.variant, Some(output.into()))),
                    ),
                ),
            Stage::Uploading => this.child(Label::new(self.text("uploading_photo"))),
        })
    }

    fn render_draft_actions(&self, draft: &Draft, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .child(
                Button::new("cancel-upload")
                    .secondary()
                    .label(self.text("cancel"))
                    .disabled(draft.busy())
                    .on_click(cx.listener(|view, _, window, cx| view.cancel_draft(window, cx))),
            )
            .when(matches!(draft.stage, Stage::Ready(_)), |this| {
                this.child(
                    Button::new("transfer-photo")
                        .primary()
                        .label(self.text("transfer_photo"))
                        .on_click(cx.listener(|view, _, window, cx| view.transfer(window, cx))),
                )
            })
    }
}

async fn list_photos(url: String) -> gpui_kit::Result<Vec<Photo>> {
    let mut conn = SqliteConnection::connect(&url).await?;
    Ok(Photo::find_all(&mut conn, None).await?)
}

async fn inspect_variants(url: String, id: String) -> gpui_kit::Result<Vec<CatalogVariant>> {
    let mut conn = SqliteConnection::connect(&url).await?;
    Ok(inspect_photo(&mut conn, &id).await?)
}

async fn load_uploaded_photo(
    url: String,
    id: String,
) -> gpui_kit::Result<(Vec<Photo>, Photo, Vec<CatalogVariant>)> {
    let mut conn = SqliteConnection::connect(&url).await?;
    let photos = Photo::find_all(&mut conn, None).await?;
    let photo = Photo::find_by_id(&mut conn, &id).await?;
    let variants = inspect_photo(&mut conn, &id).await?;
    Ok((photos, photo, variants))
}

impl Render for PhotosView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("photos-content")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .gap_3()
            .map(|content| match &self.page {
                Page::Loading => content.child(Label::new(self.text("loading"))),
                Page::Error(error) => content.child(
                    Label::new(error.clone())
                        .id("photo-error")
                        .text_color(cx.theme().danger),
                ),
                Page::Draft(draft) => content.child(self.render_draft(draft, cx)),
                Page::List => content
                    .child(
                        h_flex().child(
                            Button::new("new-photo")
                                .primary()
                                .label(self.text("new_photo"))
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.start_draft(None, window, cx)
                                })),
                        ),
                    )
                    .when(self.photos.is_empty(), |this| {
                        this.child(Label::new(self.text("no_photos")))
                    })
                    .children(self.photos.iter().rev().map(|photo| {
                        let photo = photo.clone();
                        Button::new(format!("photo-{}", photo.id))
                            .secondary()
                            .label(format!("{} — {}", photo.title, photo.filename))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.inspect(photo.clone(), window, cx);
                            }))
                    })),
                Page::Detail {
                    photo,
                    variants,
                    uploaded,
                } => {
                    let replacement = photo.clone();
                    content
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("back-to-photos")
                                        .secondary()
                                        .label(self.text("back_to_photos"))
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.page = Page::List;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("replace-photo")
                                        .primary()
                                        .label(self.text("replace_photo"))
                                        .on_click(cx.listener(move |view, _, window, cx| {
                                            view.start_draft(Some(replacement.clone()), window, cx)
                                        })),
                                ),
                        )
                        .when(*uploaded, |this| {
                            this.child(
                                Label::new(self.text("upload_complete")).id("upload-complete"),
                            )
                        })
                        .child(
                            v_flex()
                                .gap_1()
                                .child(Label::new(photo.title.clone()).id("photo-title").text_xl())
                                .child(Label::new(photo.filename.clone()))
                                .child(Label::new(photo.id.clone()).id("photo-id").text_sm()),
                        )
                        .child(Label::new(self.text("storage_status")).id("storage-status"))
                        .child(
                            self.variants(
                                "catalog-variants",
                                variants
                                    .iter()
                                    .map(|entry| (&entry.variant, entry.measurements)),
                            ),
                        )
                }
            })
    }
}
