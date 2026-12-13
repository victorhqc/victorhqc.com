use crate::{
    app::run_in_background,
    components::{DesktopIcon, compact_tag, confirm_empty_homepage},
};
use core_victorhqc_com::{
    models::{
        collection::{Collection, Error as CollectionError},
        tag::Tag,
    },
    sqlx::{Connection, SqliteConnection},
};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, WindowAppearance,
    base::StyledExt,
    component::{
        ActiveTheme, Disableable, IconName, Sizable, Theme, TitleBar,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputState},
        label::Label,
        menu::{ContextMenuExt, PopupMenuItem},
        select::{SearchableVec, Select, SelectItem, SelectState},
        sidebar::{Sidebar, SidebarMenu, SidebarMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder,
    px,
};
use rust_i18n::t;

#[cfg(test)]
mod appearance_tests;

gpui_kit::actions!(desktop, [CancelCreateCollection, ToggleSidebar]);

const CREATE_FORM_CONTEXT: &str = "CreateCollectionForm";
const SIDEBAR_WIDTH: gpui_kit::Pixels = px(152.);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CancelCreateCollection, Some(CREATE_FORM_CONTEXT)),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
    ]);
}

pub fn catalog_view(
    db_url: String,
    locale: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<impl Render + use<>> {
    build_catalog(db_url, locale, window, cx, Window::appearance)
}

fn build_catalog(
    db_url: String,
    locale: &'static str,
    window: &mut Window,
    cx: &mut App,
    appearance: impl Fn(&Window) -> WindowAppearance + 'static,
) -> Entity<CatalogView> {
    let sync_appearance = move |window: &mut Window, cx: &mut App| {
        let mode = appearance(window).into();
        if cx.theme().mode != mode {
            Theme::change(mode, Some(window), cx);
        }
    };
    sync_appearance(window, cx);
    window.observe_window_appearance(sync_appearance).detach();

    cx.new(|cx| {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let restore_focus = cx.on_focus_lost(window, |view: &mut CatalogView, window, cx| {
            view.focus.focus(window, cx);
        });
        let url = db_url.clone();
        let load = run_in_background(cx, async move { open_catalog(&url).await });
        cx.spawn_in(
            window,
            async move |view: gpui_kit::WeakEntity<CatalogView>, cx| {
                let result = load.await;
                let _ = view.update_in(cx, |view, _, cx| {
                    match result {
                        Ok((collections, tags)) => {
                            view.collections = collections;
                            view.tags = Some(tags);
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
            tags: None,
            form: None,
            collections: Vec::new(),
            photos: None,
            destination: Destination::Collections,
            sidebar_collapsed: false,
            focus,
            _restore_focus: restore_focus,
            scroll: ScrollHandle::new(),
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

#[derive(Clone)]
struct SourceTag(String);

impl SelectItem for SourceTag {
    type Value = String;

    fn title(&self) -> SharedString {
        self.0.clone().into()
    }

    fn value(&self) -> &String {
        &self.0
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        Label::new(self.title()).id(format!("tag-option-{}", self.0))
    }

    fn matches(&self, query: &str) -> bool {
        let mut name = self.0.chars().flat_map(char::to_lowercase);
        query
            .chars()
            .flat_map(char::to_lowercase)
            .all(|needle| name.any(|ch| ch == needle))
    }
}

struct CreateForm {
    title: Entity<InputState>,
    slug: Entity<InputState>,
    tag: Entity<SelectState<SearchableVec<SourceTag>>>,
    has_tags: bool,
}

impl CreateForm {
    fn new(tags: Vec<String>, window: &mut Window, cx: &mut App) -> Self {
        Self {
            title: cx.new(|cx| InputState::new(window, cx)),
            slug: cx.new(|cx| InputState::new(window, cx)),
            has_tags: !tags.is_empty(),
            tag: cx.new(|cx| {
                let tags: Vec<_> = tags.into_iter().map(SourceTag).collect();
                SelectState::new(SearchableVec::new(tags), None, window, cx).searchable(true)
            }),
        }
    }
}

enum CatalogEdit {
    Append {
        title: String,
        slug: String,
        tag: String,
    },
    Move {
        slug: String,
        position: i64,
    },
    SetLanding {
        slug: String,
        allow_empty_homepage: bool,
    },
}

impl CatalogEdit {
    async fn save(self, db_url: String) -> Result<Vec<Collection>, CollectionError> {
        let mut conn = SqliteConnection::connect(&db_url)
            .await
            .map_err(|source| match self {
                Self::Append { .. } => CollectionError::Create { source },
                Self::Move { .. } => CollectionError::Reorder { source },
                Self::SetLanding { .. } => CollectionError::Landing { source },
            })?;
        match self {
            Self::Append { title, slug, tag } => {
                Collection::append(&mut conn, &title, &slug, &tag).await?;
            }
            Self::Move { slug, position } => {
                Collection::reorder(&mut conn, &slug, position).await?;
            }
            Self::SetLanding {
                slug,
                allow_empty_homepage,
            } => {
                Collection::set_landing(&mut conn, &slug, allow_empty_homepage).await?;
            }
        }
        Collection::list(&mut conn).await
    }
}

#[derive(Clone)]
struct DraggedCollection {
    slug: String,
    title: SharedString,
    position: i64,
}

impl Render for DraggedCollection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Label::new(self.title.clone())
            .px_3()
            .py_2()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination {
    Collections,
    Photos,
}

impl Destination {
    fn label(self) -> &'static str {
        match self {
            Self::Collections => "collections",
            Self::Photos => "photos",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Collections => IconName::Folder,
            Self::Photos => IconName::GalleryVerticalEnd,
        }
    }
}

struct CatalogView {
    db_url: String,
    locale: &'static str,
    tags: Option<Vec<String>>,
    form: Option<CreateForm>,
    collections: Vec<Collection>,
    photos: Option<Entity<crate::photos::PhotosView>>,
    destination: Destination,
    sidebar_collapsed: bool,
    focus: FocusHandle,
    _restore_focus: Subscription,
    scroll: ScrollHandle,
    saving: bool,
    error: Option<SharedString>,
}

impl CatalogView {
    fn text(&self, key: &str) -> SharedString {
        t!(key, locale = self.locale).into_owned().into()
    }

    fn navigate(&mut self, destination: Destination, window: &mut Window, cx: &mut Context<Self>) {
        if destination == Destination::Photos && self.photos.is_none() {
            let photos = cx.new(|cx| {
                crate::photos::PhotosView::new(self.db_url.clone(), self.locale, window, cx)
            });
            cx.observe(&photos, |_, _, cx| cx.notify()).detach();
            self.photos = Some(photos);
        }
        self.destination = destination;
        cx.notify();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        cx.notify();
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tags) = &self.tags {
            let form = CreateForm::new(tags.clone(), window, cx);
            form.title.update(cx, |title, cx| title.focus(window, cx));
            self.form = Some(form);
            self.error = None;
            self.scroll.scroll_to_bottom();
            cx.notify();
        }
    }

    fn cancel_form(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            self.form = None;
            self.error = None;
            cx.notify();
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref().filter(|_| !self.saving) else {
            return;
        };
        let title = form.title.read(cx).value().trim().to_owned();
        let slug = form.slug.read(cx).value().trim().to_owned();
        if title.is_empty() || slug.is_empty() {
            return self.show_error("required_fields", cx);
        }
        let Some(tag) = form.tag.read(cx).selected_value().cloned() else {
            return self.show_error("required_tag", cx);
        };
        self.edit(CatalogEdit::Append { title, slug, tag }, window, cx);
    }

    fn edit(&mut self, edit: CatalogEdit, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.error = None;
        self.saving = true;
        cx.notify();

        let append = matches!(&edit, CatalogEdit::Append { .. });
        let landing = match &edit {
            CatalogEdit::SetLanding { slug, .. } => Some(slug.clone()),
            _ => None,
        };
        let save = run_in_background(cx, edit.save(self.db_url.clone()));
        cx.spawn_in(window, async move |view, cx| {
            let result = save.await;
            let _ = view.update_in(cx, |view, window, cx| {
                if let (Some(slug), Err(CollectionError::HomepageConfirmation)) = (landing, &result)
                {
                    return confirm_empty_homepage(
                        view.locale,
                        window,
                        cx,
                        move |view, confirmed, window, cx| {
                            view.saving = false;
                            if confirmed {
                                view.edit(
                                    CatalogEdit::SetLanding {
                                        slug,
                                        allow_empty_homepage: true,
                                    },
                                    window,
                                    cx,
                                );
                            }
                        },
                    );
                }
                view.saving = false;
                let saved = matches!(&result, Ok(_) | Err(CollectionError::List { .. }));
                match result {
                    Ok(collections) => {
                        if let Some(photos) = &view.photos {
                            photos.update(cx, |photos, cx| {
                                photos.refresh_memberships(&collections, cx)
                            });
                        }
                        view.collections = collections;
                    }
                    Err(error) => view.error = Some(view.save_error(error)),
                }
                if saved && append {
                    view.form = None;
                    view.scroll.scroll_to_bottom();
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
            CollectionError::List { .. } => {
                eprintln!("{error}");
                self.text("list_failed")
            }
            CollectionError::Reorder { .. } | CollectionError::InvalidReorderPosition { .. } => {
                eprintln!("{error}");
                self.text("move_failed")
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
        v_flex()
            .gap_3()
            .key_context(CREATE_FORM_CONTEXT)
            .on_action(cx.listener(|view, _: &CancelCreateCollection, _, cx| view.cancel_form(cx)))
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
                            .empty(move |_, _| {
                                Label::new(no_matches.clone()).id("no-tag-matches").p_2()
                            })
                            .disabled(self.saving || !form.has_tags),
                    ),
            )
            .when(!form.has_tags, |this| {
                this.child(Label::new(self.text("no_active_tags")))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-collection")
                            .secondary()
                            .label(self.text("cancel"))
                            .disabled(self.saving)
                            .on_click(cx.listener(|view, _, _, cx| view.cancel_form(cx))),
                    )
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
                    ),
            )
    }

    fn collection_row(&self, collection: &Collection, cx: &Context<Self>) -> impl IntoElement {
        let title = t!(
            "collection_title",
            locale = self.locale,
            position = collection.navigation_position,
            title = &collection.title,
        );
        let position = collection.navigation_position;
        let slug = collection.slug.clone();
        let view = cx.weak_entity();
        let set_landing = self.text("set_landing");
        let disabled = collection.is_landing || self.saving;
        let payload = DraggedCollection {
            slug: collection.slug.clone(),
            title: collection.title.clone().into(),
            position,
        };
        h_flex()
            .id(format!("row-{}", collection.slug))
            .gap_3()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(!self.saving, |row| {
                row.cursor_move()
                    .on_drag(payload, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .drag_over::<DraggedCollection>(move |style, drag, _, cx| {
                        if drag.position == position {
                            style
                        } else {
                            style.bg(cx.theme().accent)
                        }
                    })
                    .on_drop(
                        cx.listener(move |view, drag: &DraggedCollection, window, cx| {
                            if drag.position != position {
                                view.edit(
                                    CatalogEdit::Move {
                                        slug: drag.slug.clone(),
                                        position,
                                    },
                                    window,
                                    cx,
                                );
                            }
                        }),
                    )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Label::new(title.into_owned())
                            .id(format!("collection-{}", collection.slug))
                            .font_semibold(),
                    )
                    .child(Label::new(format!("/{}", collection.slug)).text_sm()),
            )
            .child(compact_tag(&collection.source_tag, cx))
            .when(collection.is_landing, |this| {
                this.child(
                    Label::new(self.text("landing_collection"))
                        .id("landing")
                        .text_sm(),
                )
            })
            .context_menu(move |menu, _, _| {
                let view = view.clone();
                let slug = slug.clone();
                menu.item(
                    PopupMenuItem::new(set_landing.clone())
                        .disabled(disabled)
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.edit(
                                    CatalogEdit::SetLanding {
                                        slug: slug.clone(),
                                        allow_empty_homepage: false,
                                    },
                                    window,
                                    cx,
                                );
                            });
                        }),
                )
            })
    }

    fn render_collections(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("collections")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .when(self.collections.is_empty(), |this| {
                this.child(Label::new(self.text("empty_collections")).p_3())
            })
            .children(
                self.collections
                    .iter()
                    .map(|collection| self.collection_row(collection, cx)),
            )
            .child(div().id("collection-list-footer").p_3().map(|footer| {
                if let Some(form) = &self.form {
                    footer.child(self.render_form(form, cx))
                } else {
                    footer.child(
                        Button::new("add-collection")
                            .primary()
                            .icon(DesktopIcon::Plus)
                            .label(self.text("add_collection"))
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.open_form(window, cx);
                            })),
                    )
                }
            }))
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (icon, label) = if self.sidebar_collapsed {
            (DesktopIcon::PanelLeftOpen, "open_sidebar")
        } else {
            (DesktopIcon::PanelLeftClose, "close_sidebar")
        };
        let label = self.text(label);
        let toggle = Button::new("toggle-sidebar")
            .ghost()
            .small()
            .icon(icon)
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(cx.listener(|view, _, _, cx| view.toggle_sidebar(cx)));
        let photos = self
            .photos
            .as_ref()
            .filter(|_| self.destination == Destination::Photos);
        let detail = photos.filter(|photos| photos.read(cx).is_detail());
        let controls = h_flex()
            .pl(px(80.))
            .pr_1()
            .h_full()
            .when(!self.sidebar_collapsed, |bar| {
                bar.w(SIDEBAR_WIDTH).bg(cx.theme().sidebar)
            })
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .child(toggle)
            .when_some(detail.cloned(), |controls, photos| {
                let back = self.text("back_to_photos");
                controls.child(
                    Button::new("back-to-photos")
                        .ghost()
                        .small()
                        .icon(DesktopIcon::ArrowLeft)
                        .accessibility_label(back.clone())
                        .tooltip(back)
                        .on_click(move |_, _, cx| {
                            photos.update(cx, |view, cx| view.back_to_list(cx))
                        }),
                )
            });
        TitleBar::new()
            .pl_0()
            .child(
                h_flex().h_full().child(controls).child(
                    Label::new(self.text("app_title"))
                        .id("window-title")
                        .ml_5()
                        .font_semibold(),
                ),
            )
            .children(
                photos.and_then(|photos| crate::photos::PhotosView::layout_controls(photos, cx)),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = SidebarMenu::new().children(
            [Destination::Collections, Destination::Photos].map(|destination| {
                SidebarMenuItem::new(self.text(destination.label()))
                    .icon(destination.icon())
                    .active(destination == self.destination)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.navigate(destination, window, cx);
                    }))
            }),
        );
        Sidebar::new("destinations").w(SIDEBAR_WIDTH).child(menu)
    }

    fn render_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let photo_heading = self
            .photos
            .as_ref()
            .filter(|_| self.destination == Destination::Photos)
            .and_then(|photos| photos.read(cx).detail_heading(cx));
        v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .gap_4()
            .p_5()
            .map(|content| match photo_heading {
                Some(heading) => content.child(heading),
                None => content.child(
                    Label::new(self.text(match self.destination {
                        Destination::Collections => "app_title",
                        Destination::Photos => "photos",
                    }))
                    .id("heading")
                    .text_2xl()
                    .font_semibold(),
                ),
            })
            .map(|content| match self.destination {
                Destination::Photos => content.children(self.photos.clone()),
                Destination::Collections => content
                    .when_some(self.error.clone(), |content, error| {
                        content.child(
                            Label::new(error)
                                .id("catalog-error")
                                .text_color(cx.theme().danger),
                        )
                    })
                    .when(self.tags.is_some(), |content| {
                        content.child(self.render_collections(cx))
                    })
                    .when(self.tags.is_none() && self.error.is_none(), |content| {
                        content.child(Label::new(self.text("loading")))
                    }),
            })
    }
}

impl Render for CatalogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .track_focus(&self.focus)
            .on_action(cx.listener(|view, _: &ToggleSidebar, _, cx| view.toggle_sidebar(cx)))
            .child(self.render_title_bar(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .when(!self.sidebar_collapsed, |body| {
                        body.child(self.render_sidebar(cx))
                    })
                    .child(self.render_content(cx)),
            )
    }
}
