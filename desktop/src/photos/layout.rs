use super::{Page, PhotosView};
use crate::{Preferences, components::DesktopIcon};
use gpui_kit::{
    App, Context, Entity, IntoElement, ParentElement, Styled,
    component::{
        Selectable, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
    },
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
        self.reset_grid();

        if let Err(error) = layout.save(cx) {
            eprintln!("Could not save photo layout: {error}");
        }

        cx.notify();
    }

    pub(crate) fn layout_controls(
        photos: &Entity<Self>,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        let view = photos.read(cx);

        if !matches!(view.page, Page::List) {
            return None;
        }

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

        Some(h_flex().gap_1().pr_3().children(buttons))
    }
}
