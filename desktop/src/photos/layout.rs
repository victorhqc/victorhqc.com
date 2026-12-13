use super::PhotosView;
use crate::{Preferences, components::DesktopIcon};
use gpui_kit::{
    App, Context, Entity, IntoElement, ParentElement, Styled,
    component::{
        Selectable, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        input::Input,
    },
    px,
};
use std::fs;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    All,
    ByCollection,
}

impl Layout {
    const FILE: &str = "photo-layout";

    fn id(self) -> &'static str {
        match self {
            Self::All => "all-photos",
            Self::ByCollection => "by-collection",
        }
    }

    pub(super) fn restore(cx: &App) -> Self {
        let saved = cx
            .try_global::<Preferences>()
            .and_then(|preferences| fs::read_to_string(preferences.0.join(Self::FILE)).ok());

        if saved.as_deref() == Some(Self::ByCollection.id()) {
            Self::ByCollection
        } else {
            Self::All
        }
    }

    fn save(self, cx: &App) -> std::io::Result<()> {
        let Some(preferences) = cx.try_global::<Preferences>() else {
            return Ok(());
        };

        fs::create_dir_all(&preferences.0)?;
        fs::write(preferences.0.join(Self::FILE), self.id())
    }
}

impl PhotosView {
    fn select_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        if self.layout == layout {
            return;
        }

        self.layout = layout;
        self.reset_grid(cx);

        if let Err(error) = layout.save(cx) {
            eprintln!("Could not save photo layout: {error}");
        }

        cx.notify();
    }

    pub(crate) fn list_controls(photos: &Entity<Self>, cx: &App) -> impl IntoElement + use<> {
        let view = photos.read(cx);

        let buttons = [Layout::All, Layout::ByCollection].map(|layout| {
            let (icon, key) = match layout {
                Layout::All => (DesktopIcon::Rows, "all_photos"),
                Layout::ByCollection => (DesktopIcon::LayoutGrid, "by_collection"),
            };

            let label = view.text(key);
            let active = view.layout == layout;
            let photos = photos.clone();

            Button::new(layout.id())
                .ghost()
                .small()
                .icon(icon)
                .selected(active)
                .toggled(active)
                .accessibility_label(label.clone())
                .tooltip(label)
                .on_click(move |_, _, cx| {
                    photos.update(cx, |view, cx| view.select_layout(layout, cx))
                })
        });

        let searching = view.search.is_some();
        let label = view.text(if searching {
            "close_search"
        } else {
            "search_photos"
        });
        let photos = photos.clone();
        let toggle = Button::new("toggle-photo-search")
            .ghost()
            .small()
            .icon(DesktopIcon::Search)
            .selected(searching)
            .toggled(searching)
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(move |_, window, cx| {
                photos.update(cx, |view, cx| {
                    if view.search.is_some() {
                        view.close_search(cx);
                    } else {
                        view.focus_search(window, cx);
                    }
                })
            });

        h_flex()
            .flex_1()
            .min_w_0()
            .justify_end()
            .ml_2()
            .gap_1()
            .pr_3()
            .children(view.search.as_ref().map(|field| {
                Input::new(field)
                    .id("photo-search")
                    .small()
                    .flex_1()
                    .min_w_0()
                    .max_w(px(288.))
                    .aria_label(view.text("search_photos"))
            }))
            .child(toggle)
            .children(buttons)
    }
}
