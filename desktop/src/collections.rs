use crate::{
    app::run_in_background,
    components::{
        DesktopIcon, compact_tag, confirm_destructive, confirm_discard, confirm_empty_homepage,
        fuzzy_match,
    },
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
        menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
        select::{SearchableVec, Select, SelectItem, SelectState},
        sidebar::{Sidebar, SidebarMenu, SidebarMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder,
    px,
};
use rust_i18n::t;
use std::collections::BTreeMap;

#[cfg(test)]
mod appearance_tests;

gpui_kit::actions!(
    desktop,
    [
        CancelCollection,
        SaveCollection,
        SavePhoto,
        ToggleSidebar,
        NewPhoto,
        FindPhotos,
        ClosePhotoSearch
    ]
);

const FORM_CONTEXT: &str = "CollectionForm";
const PHOTO_LIST_CONTEXT: &str = "PhotoList";
const SIDEBAR_WIDTH: gpui_kit::Pixels = px(152.);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CancelCollection, Some(FORM_CONTEXT)),
        KeyBinding::new("cmd-s", SaveCollection, Some("EditCollection")),
        KeyBinding::new("cmd-s", SavePhoto, Some("EditPhoto")),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-n", NewPhoto, Some(PHOTO_LIST_CONTEXT)),
        KeyBinding::new("cmd-f", FindPhotos, Some(PHOTO_LIST_CONTEXT)),
        KeyBinding::new("escape", ClosePhotoSearch, Some(PHOTO_LIST_CONTEXT)),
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
            busy: false,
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

async fn load_source_counts(db_url: &str) -> gpui_kit::Result<BTreeMap<String, i64>> {
    let mut conn = SqliteConnection::connect(db_url).await?;

    Ok(Tag::list_active_with_photo_counts(&mut conn)
        .await?
        .into_iter()
        .collect())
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
        fuzzy_match(&self.0, query)
    }
}

enum FormTarget {
    Create(Entity<InputState>),
    Edit {
        original: Collection,
        counts: BTreeMap<String, i64>,
    },
}

struct CollectionForm {
    target: FormTarget,
    title: Entity<InputState>,
    tag: Entity<SelectState<SearchableVec<SourceTag>>>,
    has_tags: bool,
}

impl CollectionForm {
    fn new(tags: Vec<String>, target: FormTarget, window: &mut Window, cx: &mut App) -> Self {
        let title = match &target {
            FormTarget::Edit { original, .. } => original.title.clone(),
            FormTarget::Create(_) => String::new(),
        };

        let has_tags = !tags.is_empty();

        let tag = cx.new(|cx| {
            let items = tags.into_iter().map(SourceTag).collect::<Vec<_>>();
            let mut select =
                SelectState::new(SearchableVec::new(items), None, window, cx).searchable(true);
            if let FormTarget::Edit { original, .. } = &target {
                select.set_selected_value(&original.source_tag, window, cx);
            }
            select
        });

        Self {
            target,
            title: cx.new(|cx| InputState::new(window, cx).default_value(title)),
            has_tags,
            tag,
        }
    }

    fn changes(&self, cx: &App) -> Option<CatalogEdit> {
        let FormTarget::Edit { original, .. } = &self.target else {
            return None;
        };

        let title = self.title.read(cx).value();
        let title = (title.as_ref() != original.title).then(|| title.to_string());

        let tag = self
            .tag
            .read(cx)
            .selected_value()
            .filter(|name| **name != original.source_tag)
            .cloned();

        if title.is_none() && tag.is_none() {
            return None;
        }

        Some(CatalogEdit::Update {
            slug: original.slug.clone(),
            title,
            tag,
        })
    }
}

enum CatalogEdit {
    Update {
        slug: String,
        title: Option<String>,
        tag: Option<String>,
    },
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
    },
    Retire {
        slug: String,
    },
}

impl CatalogEdit {
    async fn save(
        &self,
        db_url: &str,
        allow_empty_homepage: bool,
    ) -> Result<Vec<Collection>, CollectionError> {
        let mut conn = SqliteConnection::connect(db_url)
            .await
            .map_err(|source| match self {
                Self::Update { .. } => CollectionError::Edit { source },
                Self::Append { .. } => CollectionError::Create { source },
                Self::Move { .. } => CollectionError::Reorder { source },
                Self::SetLanding { .. } => CollectionError::Landing { source },
                Self::Retire { .. } => CollectionError::Retire { source },
            })?;

        match self {
            Self::Update { slug, title, tag } => {
                Collection::edit(
                    &mut conn,
                    slug,
                    title.as_deref(),
                    tag.as_deref(),
                    allow_empty_homepage,
                )
                .await?;
            }
            Self::Append { title, slug, tag } => {
                Collection::append(&mut conn, title, slug, tag).await?;
            }
            Self::Move { slug, position } => {
                Collection::reorder(&mut conn, slug, *position).await?;
            }
            Self::SetLanding { slug } => {
                Collection::set_landing(&mut conn, slug, allow_empty_homepage).await?;
            }
            Self::Retire { slug } => Collection::retire(&mut conn, slug).await?,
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
    form: Option<CollectionForm>,
    collections: Vec<Collection>,
    photos: Option<Entity<crate::photos::PhotosView>>,
    destination: Destination,
    sidebar_collapsed: bool,
    focus: FocusHandle,
    _restore_focus: Subscription,
    scroll: ScrollHandle,
    busy: bool,
    error: Option<SharedString>,
}

impl CatalogView {
    fn text(&self, key: &str) -> SharedString {
        t!(key, locale = self.locale).into_owned().into()
    }

    fn editor(&self) -> Option<&CollectionForm> {
        self.form
            .as_ref()
            .filter(|form| matches!(form.target, FormTarget::Edit { .. }))
    }

    fn navigate(&mut self, destination: Destination, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination == destination || self.busy {
            return;
        }

        let warning = if let Some(form) = self.editor() {
            form.changes(cx).is_some().then_some("discard_changes")
        } else if let Some(photos) = &self.photos {
            let photos = photos.read(cx);
            if photos.saving() {
                return;
            }
            photos
                .has_unsaved_changes(cx)
                .then_some("discard_photo_changes")
        } else {
            None
        };

        if let Some(key) = warning {
            return confirm_discard(
                self.locale,
                &self.text(key),
                window,
                cx,
                move |view, window, cx| {
                    view.switch_destination(destination, window, cx);
                },
            );
        }

        self.switch_destination(destination, window, cx);
    }

    fn switch_destination(
        &mut self,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor().is_some() {
            self.cancel_form(cx);
        }

        if self.destination == Destination::Photos
            && let Some(photos) = &self.photos
        {
            photos.update(cx, |view, cx| view.cancel_edit(cx));
        }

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

    fn open_editor(&mut self, original: Collection, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;

        cx.notify();

        let url = self.db_url.clone();
        let load = run_in_background(cx, async move { load_source_counts(&url).await });

        cx.spawn_in(window, async move |view, cx| {
            let result = load.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.busy = false;
                match result {
                    Ok(counts) => {
                        view.tags = Some(counts.keys().cloned().collect());
                        view.open_form(FormTarget::Edit { original, counts }, window, cx);
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        view.show_error("open_failed", cx);
                    }
                }
            });
        })
        .detach();
    }

    fn open_form(&mut self, target: FormTarget, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tags) = &self.tags else { return };

        match &target {
            FormTarget::Edit { original, .. } => self
                .scroll
                .scroll_to_item(original.navigation_position as usize),
            FormTarget::Create(_) => self.scroll.scroll_to_bottom(),
        }
        let form = CollectionForm::new(tags.clone(), target, window, cx);

        cx.observe(&form.tag, |_, _, cx| cx.notify()).detach();
        form.title.update(cx, |title, cx| title.focus(window, cx));

        self.form = Some(form);
        self.error = None;

        cx.notify();
    }

    fn cancel_form(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.form = None;
            self.error = None;
            cx.notify();
        }
    }

    fn save_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref().filter(|_| !self.busy) else {
            return;
        };

        let FormTarget::Create(input) = &form.target else {
            return match form.changes(cx) {
                Some(edit) => self.edit(edit, window, cx),
                None => self.cancel_form(cx),
            };
        };
        let title = form.title.read(cx).value().trim().to_owned();
        let slug = input.read(cx).value().trim().to_owned();

        if title.is_empty() || slug.is_empty() {
            return self.show_error("required_fields", cx);
        }

        let Some(tag) = form.tag.read(cx).selected_value().cloned() else {
            return self.show_error("required_tag", cx);
        };

        self.edit(CatalogEdit::Append { title, slug, tag }, window, cx);
    }

    fn confirm_retirement(
        &mut self,
        collection: &Collection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slug = collection.slug.clone();
        confirm_destructive(
            self.locale,
            &t!(
                "remove_collection",
                locale = self.locale,
                title = &collection.title
            ),
            Some(&self.text("remove_collection_links")),
            ["cancel", "delete"],
            window,
            cx,
            move |view, window, cx| view.edit(CatalogEdit::Retire { slug }, window, cx),
        );
    }

    fn edit(&mut self, edit: CatalogEdit, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.submit(edit, false, window, cx);
    }

    fn submit(
        &mut self,
        edit: CatalogEdit,
        allow_empty_homepage: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.busy = true;
        cx.notify();

        let db_url = self.db_url.clone();
        let save = run_in_background(cx, async move {
            let result = edit.save(&db_url, allow_empty_homepage).await;
            (edit, result)
        });

        cx.spawn_in(window, async move |view, cx| {
            let (edit, result) = save.await;
            let _ = view.update_in(cx, |view, window, cx| {
                if matches!(result, Err(CollectionError::HomepageConfirmation)) {
                    return confirm_empty_homepage(
                        view.locale,
                        window,
                        cx,
                        move |view, confirmed, window, cx| {
                            view.busy = false;
                            if confirmed {
                                view.submit(edit, true, window, cx);
                            }
                        },
                    );
                }
                view.busy = false;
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
                if saved
                    && matches!(
                        edit,
                        CatalogEdit::Append { .. } | CatalogEdit::Update { .. }
                    )
                {
                    view.form = None;
                    if matches!(edit, CatalogEdit::Append { .. }) {
                        view.scroll.scroll_to_bottom();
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
            CollectionError::InvalidTitle => self.text("required_title"),
            CollectionError::InactiveSourceTag { .. } => self.text("inactive_tag"),
            CollectionError::SlugInUse { .. } => self.text("slug_in_use"),
            CollectionError::RetireLanding => self.text("change_landing_first"),
            CollectionError::Retire { .. } => {
                eprintln!("{error}");
                self.text("remove_collection_failed")
            }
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

    fn render_form(&self, form: &CollectionForm, cx: &mut Context<Self>) -> impl IntoElement {
        let creating = matches!(form.target, FormTarget::Create(_));
        let field = |key: &'static str, input: &Entity<InputState>| {
            let label = self.text(key);
            v_flex()
                .gap_1()
                .child(Label::new(label.clone()).id(format!("field-{key}")))
                .child(
                    Input::new(input)
                        .id(key)
                        .aria_label(label)
                        .disabled(self.busy),
                )
        };
        let no_matches = self.text("no_tag_matches");
        let selected = form.tag.read(cx).selected_value();

        let placeholder = match &form.target {
            FormTarget::Edit { original, .. } if selected.is_none() => t!(
                "unavailable_source",
                locale = self.locale,
                name = &original.source_tag
            )
            .into_owned()
            .into(),
            _ => self.text("choose_tag"),
        };

        v_flex()
            .gap_3()
            .key_context(FORM_CONTEXT)
            .on_action(cx.listener(|view, _: &CancelCollection, _, cx| view.cancel_form(cx)))
            .when(creating, |this| {
                this.child(Label::new(self.text("create_collection")).font_semibold())
            })
            .child(field("title", &form.title))
            .map(|this| match &form.target {
                FormTarget::Create(slug) => this.child(field("slug", slug)),
                FormTarget::Edit { original, .. } => {
                    this.child(Label::new(format!("/{}", original.slug)).id("readonly-slug"))
                }
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(Label::new(self.text("source_tag")))
                    .child(
                        Select::new(&form.tag)
                            .id("source-tag")
                            .accessibility_label(self.text("source_tag"))
                            .placeholder(placeholder)
                            .search_placeholder(self.text("search_tags"))
                            .empty(move |_, _| {
                                Label::new(no_matches.clone()).id("no-tag-matches").p_2()
                            })
                            .disabled(self.busy || !form.has_tags),
                    ),
            )
            .when(!form.has_tags, |this| {
                this.child(Label::new(self.text("no_active_tags")))
            })
            .map(|this| {
                let FormTarget::Edit { counts, .. } = &form.target else {
                    return this;
                };
                let count = selected
                    .and_then(|name| counts.get(name))
                    .copied()
                    .unwrap_or(0);
                this.child(
                    Label::new(
                        t!("member_count", locale = self.locale, count = count).into_owned(),
                    )
                    .id("member-count"),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-collection")
                            .secondary()
                            .label(self.text("cancel"))
                            .disabled(self.busy)
                            .on_click(cx.listener(|view, _, _, cx| view.cancel_form(cx))),
                    )
                    .child(
                        Button::new(if creating {
                            "create-collection"
                        } else {
                            "save-collection"
                        })
                        .primary()
                        .label(self.text(if self.busy {
                            "saving"
                        } else if creating {
                            "create_collection"
                        } else {
                            "save"
                        }))
                        .disabled(self.busy || (creating && !form.has_tags))
                        .on_click(cx.listener(|view, _, window, cx| view.save_form(window, cx))),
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
        let actions = t!(
            "collection_actions",
            locale = self.locale,
            title = &collection.title
        )
        .into_owned();
        let menu = self.collection_menu(collection.clone(), cx);
        let busy = self.busy || self.form.is_some();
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
            .when(!busy, |row| {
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
            .child(
                Button::new(format!("collection-actions-{}", collection.slug))
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .accessibility_label(actions.clone())
                    .tooltip(actions)
                    .dropdown_menu(menu.clone()),
            )
            .context_menu(menu)
    }

    fn collection_menu(
        &self,
        collection_to_edit: Collection,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + use<> {
        let view = cx.weak_entity();
        let edit_label = self.text("edit");
        let set_landing = self.text("set_landing");
        let delete = self.text("delete");
        let busy = self.busy || self.form.is_some();
        let disabled = collection_to_edit.is_landing || busy;
        move |menu, _, _| {
            let landing = view.clone();
            let slug = collection_to_edit.slug.clone();
            let menu = menu.item(
                PopupMenuItem::new(set_landing.clone())
                    .icon(DesktopIcon::House)
                    .disabled(disabled)
                    .on_click(move |_, window, cx| {
                        let _ = landing.update(cx, |view, cx| {
                            view.edit(CatalogEdit::SetLanding { slug: slug.clone() }, window, cx);
                        });
                    }),
            );
            let editor = view.clone();
            let collection = collection_to_edit.clone();
            let menu = menu.separator().item(
                PopupMenuItem::new(edit_label.clone())
                    .icon(DesktopIcon::Pencil)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        let _ = editor.update(cx, |view, cx| {
                            view.open_editor(collection.clone(), window, cx);
                        });
                    }),
            );
            let view = view.clone();
            let collection = collection_to_edit.clone();
            menu.separator().item(
                PopupMenuItem::new(delete.clone())
                    .icon(DesktopIcon::Trash)
                    .disabled(disabled)
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |view, cx| {
                            view.confirm_retirement(&collection, window, cx);
                        });
                    }),
            )
        }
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
                    .map(|collection| {
                        if let Some(form) = &self.form
                            && matches!(&form.target, FormTarget::Edit {original, ..} if original.slug == collection.slug)
                        {
                            return div().p_3().child(self.render_form(form, cx)).into_any_element();
                        }
                        self.collection_row(collection, cx).into_any_element()
                    }),
            )
            .child(div().id("collection-list-footer").p_3().map(|footer| {
                if let Some(form) = &self.form && matches!(form.target, FormTarget::Create(_)) {
                    footer.child(self.render_form(form, cx))
                } else {
                    footer.child(
                        Button::new("add-collection")
                            .primary()
                            .icon(DesktopIcon::Plus)
                            .disabled(self.busy || self.form.is_some())
                            .label(self.text("add_collection"))
                            .on_click(cx.listener(|view, _, window, cx| {
                                let slug = cx.new(|cx| InputState::new(window, cx));
                                view.open_form(FormTarget::Create(slug), window, cx);
                            })),
                    )
                }
            }))
    }

    fn photo_list(&self, cx: &App) -> Option<&Entity<crate::photos::PhotosView>> {
        self.photos
            .as_ref()
            .filter(|photos| self.destination == Destination::Photos && photos.read(cx).is_list())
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
            .children(photos.and_then(|photos| crate::photos::PhotosView::back_button(photos, cx)));

        TitleBar::new()
            .pl_0()
            .child(
                h_flex().h_full().child(controls).child(
                    Label::new(crate::app::APP_NAME)
                        .id("window-title")
                        .ml_5()
                        .font_semibold(),
                ),
            )
            .children(
                self.photo_list(cx)
                    .map(|photos| crate::photos::PhotosView::list_controls(photos, cx)),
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
                        Destination::Collections => "collections_heading",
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
            .when_some(self.photo_list(cx).cloned(), |this, photos| {
                let find = photos.clone();
                let new_photo = photos.clone();
                this.key_context(PHOTO_LIST_CONTEXT)
                    .on_action(move |_: &NewPhoto, window, cx| {
                        new_photo.update(cx, |view, cx| view.new_photo(window, cx))
                    })
                    .on_action(move |_: &FindPhotos, window, cx| {
                        find.update(cx, |view, cx| view.focus_search(window, cx))
                    })
                    .on_action(move |_: &ClosePhotoSearch, _, cx| {
                        photos.update(cx, |view, cx| view.close_search(cx))
                    })
            })
            .when(self.editor().is_some(), |this| {
                this.key_context("EditCollection").on_action(
                    cx.listener(|view, _: &SaveCollection, window, cx| view.save_form(window, cx)),
                )
            })
            .when_some(
                self.photos
                    .as_ref()
                    .filter(|photos| {
                        self.destination == Destination::Photos && photos.read(cx).editing()
                    })
                    .cloned(),
                |this, photos| {
                    this.key_context("EditPhoto")
                        .on_action(move |_: &SavePhoto, window, cx| {
                            photos.update(cx, |view, cx| view.save_photo(window, cx))
                        })
                },
            )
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
