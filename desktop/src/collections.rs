use core_victorhqc_com::{
    models::{
        collection::{Collection, Error as CollectionError},
        tag::Tag,
    },
    sqlx::{Connection, SqliteConnection},
};
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Task, Window,
    base::StyledExt,
    component::{
        ActiveTheme, Disableable,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputState},
        label::Label,
        select::{SearchableVec, Select, SelectState},
        v_flex,
    },
    div,
    prelude::FluentBuilder,
    px,
};
use rust_i18n::t;
use std::{future::Future, sync::OnceLock};
use tokio::runtime::{Builder, Runtime};

pub fn catalog_view(
    db_url: String,
    locale: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<impl Render + use<>> {
    cx.new(|cx| {
        let url = db_url.clone();
        let load = query(cx, async move { open_catalog(&url).await });
        cx.spawn_in(
            window,
            async move |view: gpui_kit::WeakEntity<CatalogView>, cx| {
                let result = load.await;
                let _ = view.update_in(cx, |view, window, cx| {
                    match result {
                        Ok((collections, tags)) => {
                            view.collections = collections;
                            view.form = Some(CreateForm::new(tags, window, cx));
                        }
                        Err(error) => {
                            eprintln!("{error}");
                            view.error = Some(view.text("open_failed"));
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
        CatalogView {
            db_url,
            locale,
            form: None,
            collections: Vec::new(),
            saving: false,
            error: None,
        }
    })
}

async fn open_catalog(db_url: &str) -> gpui_kit::Result<(Vec<Collection>, Vec<String>)> {
    let mut conn = SqliteConnection::connect(db_url).await?;
    let collections = Collection::list(&mut conn).await?;
    let tags = Tag::list_active_names(&mut conn).await?;
    Ok((collections, tags))
}

fn query<T: Send + 'static>(
    cx: &App,
    operation: impl Future<Output = T> + Send + 'static,
) -> Task<T> {
    cx.background_spawn(async move {
        static RUNTIME: OnceLock<Runtime> = OnceLock::new();
        RUNTIME
            .get_or_init(|| Builder::new_current_thread().enable_all().build().unwrap())
            .block_on(operation)
    })
}

struct CreateForm {
    title: Entity<InputState>,
    slug: Entity<InputState>,
    position: Entity<InputState>,
    tag: Entity<SelectState<SearchableVec<String>>>,
    has_tags: bool,
}

impl CreateForm {
    fn new(tags: Vec<String>, window: &mut Window, cx: &mut App) -> Self {
        Self {
            title: cx.new(|cx| InputState::new(window, cx)),
            slug: cx.new(|cx| InputState::new(window, cx)),
            position: cx.new(|cx| InputState::new(window, cx)),
            has_tags: !tags.is_empty(),
            tag: cx.new(|cx| {
                SelectState::new(SearchableVec::new(tags), None, window, cx).searchable(true)
            }),
        }
    }
}

struct CatalogView {
    db_url: String,
    locale: &'static str,
    form: Option<CreateForm>,
    collections: Vec<Collection>,
    saving: bool,
    error: Option<SharedString>,
}

impl CatalogView {
    fn text(&self, key: &str) -> SharedString {
        t!(key, locale = self.locale).into_owned().into()
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref().filter(|_| !self.saving) else {
            return;
        };
        let title = form.title.read(cx).value().trim().to_owned();
        let slug = form.slug.read(cx).value().trim().to_owned();
        let tag = form.tag.read(cx).selected_value().cloned();
        let position = form.position.read(cx).value().trim().parse::<i64>();
        let (tag, position) = match (title.is_empty() || slug.is_empty(), tag, position) {
            (false, Some(tag), Ok(position)) => (tag, position),
            (true, _, _) => return self.show_error("required_fields", cx),
            (_, None, _) => return self.show_error("required_tag", cx),
            (_, _, Err(_)) => return self.show_error("required_position", cx),
        };
        self.error = None;
        self.saving = true;
        cx.notify();

        let db_url = self.db_url.clone();
        let save = query(cx, async move {
            let mut conn = SqliteConnection::connect(&db_url)
                .await
                .map_err(|source| CollectionError::Create { source })?;
            Collection::create(&mut conn, &title, &slug, &tag, position).await?;
            Collection::list(&mut conn).await
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = save.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.saving = false;
                let saved = matches!(&result, Ok(_) | Err(CollectionError::List { .. }));
                match result {
                    Ok(collections) => view.collections = collections,
                    Err(error) => view.error = Some(view.save_error(error)),
                }
                if saved && let Some(form) = &view.form {
                    for field in [&form.title, &form.slug, &form.position] {
                        field.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_error(&mut self, key: &str, cx: &mut Context<Self>) {
        self.error = Some(self.text(key));
        cx.notify();
    }

    fn save_error(&self, error: CollectionError) -> SharedString {
        match error {
            CollectionError::InactiveSourceTag { .. } => self.text("inactive_tag"),
            CollectionError::SlugInUse { .. } => self.text("slug_in_use"),
            CollectionError::InvalidPosition { count, .. } => {
                t!("position_out_of_range", locale = self.locale, count = count)
                    .into_owned()
                    .into()
            }
            CollectionError::List { .. } => {
                eprintln!("{error}");
                self.text("list_failed")
            }
            _ => {
                eprintln!("{error}");
                self.text("save_failed")
            }
        }
    }

    fn render_form(&self, form: &CreateForm, cx: &mut Context<Self>) -> impl IntoElement {
        let field = |key: &'static str, input: &Entity<InputState>| {
            let label = self.text(key);
            v_flex()
                .gap_1()
                .child(Label::new(label.clone()).id(format!("field-{key}")))
                .child(
                    Input::new(input)
                        .id(key)
                        .aria_label(label)
                        .disabled(self.saving),
                )
        };
        let no_matches = self.text("no_tag_matches");
        let position_help = t!(
            "position_help",
            locale = self.locale,
            count = self.collections.len(),
        );
        v_flex()
            .gap_3()
            .child(Label::new(self.text("create_collection")).font_semibold())
            .child(field("title", &form.title))
            .child(field("slug", &form.slug))
            .child(
                v_flex()
                    .gap_1()
                    .child(Label::new(self.text("source_tag")))
                    .child(
                        Select::new(&form.tag)
                            .id("source-tag")
                            .accessibility_label(self.text("source_tag"))
                            .placeholder(self.text("choose_tag"))
                            .search_placeholder(self.text("search_tags"))
                            .empty(move |_, _| Label::new(no_matches.clone()).p_2())
                            .disabled(self.saving || !form.has_tags),
                    ),
            )
            .child(field("position", &form.position))
            .child(Label::new(position_help.into_owned()).text_sm())
            .when(!form.has_tags, |this| {
                this.child(Label::new(self.text("no_active_tags")))
            })
            .child(
                Button::new("create-collection")
                    .primary()
                    .label(self.text(if self.saving {
                        "saving"
                    } else {
                        "create_collection"
                    }))
                    .disabled(self.saving || !form.has_tags)
                    .on_click(cx.listener(|view, _, window, cx| view.create(window, cx))),
            )
    }

    fn collection_row(&self, collection: &Collection, cx: &App) -> impl IntoElement {
        let title = t!(
            "collection_title",
            locale = self.locale,
            position = collection.navigation_position,
            title = &collection.title,
        );
        let details = t!(
            "collection_details",
            locale = self.locale,
            slug = &collection.slug,
            tag = &collection.source_tag,
        );
        div()
            .id(format!("row-{}", collection.slug))
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Label::new(title.into_owned())
                    .id(format!("collection-{}", collection.slug))
                    .font_semibold(),
            )
            .child(
                Label::new(details.into_owned())
                    .id("collection-details")
                    .text_sm(),
            )
            .when(collection.is_landing, |this| {
                this.child(Label::new(self.text("landing_collection")).text_sm())
            })
    }

    fn render_collections(&self, cx: &App) -> impl IntoElement {
        v_flex()
            .h_full()
            .flex_1()
            .min_w_0()
            .child(Label::new(self.text("collections")).font_semibold())
            .child(
                div()
                    .id("collections")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(self.collections.is_empty(), |this| {
                        this.child(Label::new(self.text("empty_collections")).p_3())
                    })
                    .children(
                        self.collections
                            .iter()
                            .map(|collection| self.collection_row(collection, cx)),
                    ),
            )
    }
}

impl Render for CatalogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .gap_4()
            .p_5()
            .bg(cx.theme().background)
            .child(
                Label::new(self.text("app_title"))
                    .id("heading")
                    .text_2xl()
                    .font_semibold(),
            )
            .child(Label::new(self.text("local_only")))
            .when(self.form.is_none() && self.error.is_none(), |this| {
                this.child(Label::new(self.text("loading")))
            })
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    Label::new(error)
                        .id("catalog-error")
                        .text_color(cx.theme().danger),
                )
            })
            .when_some(self.form.as_ref(), |this, form| {
                this.child(
                    h_flex()
                        .items_start()
                        .gap_5()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("creation")
                                .h_full()
                                .overflow_y_scroll()
                                .w(px(270.))
                                .flex_shrink_0()
                                .child(self.render_form(form, cx)),
                        )
                        .child(self.render_collections(cx)),
                )
            })
    }
}
