use super::{PhotoCard, PhotosView, layout::Layout};
use gpui_kit::{
    App, Div, InteractiveElement, IntoElement, ListAlignment, ListState, ParentElement, Pixels,
    Rems, SharedString, Styled, Window,
    base::{ElementExt, StyledExt},
    component::{
        ActiveTheme, IconName, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        label::Label,
        v_flex,
    },
    list, px, rems,
};
use rust_i18n::t;
use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
    rc::Rc,
    sync::Arc,
};

const CARD_GAP: Rems = rems(0.75);

struct Section {
    id: SharedString,
    title: Option<SharedString>,
    indices: Rc<[usize]>,
}

impl Section {
    fn all(indices: impl Iterator<Item = usize>) -> Self {
        Self {
            id: "all".into(),
            title: None,
            indices: indices.collect(),
        }
    }

    fn grouped<'a>(
        photos: impl Iterator<Item = (usize, &'a PhotoCard)>,
        uncategorized: SharedString,
    ) -> Vec<Self> {
        let mut groups = BTreeMap::new();
        let mut other = Vec::new();

        for (index, card) in photos {
            if card.membership.uncategorized() {
                other.push(index);
            }
            for collection in &card.membership.collections {
                groups
                    .entry(collection)
                    .or_insert_with(Vec::new)
                    .push(index);
            }
        }

        let mut sections: Vec<_> = groups
            .into_iter()
            .map(|(collection, indices)| Self {
                id: format!("group-{}", collection.slug).into(),
                title: Some(collection.title.clone().into()),
                indices: indices.into(),
            })
            .collect();

        if !other.is_empty() {
            sections.push(Self {
                id: "uncategorized".into(),
                title: Some(uncategorized),
                indices: other.into(),
            });
        }

        sections
    }

    fn card_rows(&self, columns: usize) -> usize {
        self.indices.len().div_ceil(columns)
    }

    fn heading(
        &self,
        title: &SharedString,
        collapsed: bool,
        locale: &'static str,
        cx: &App,
        toggle: impl Fn(&mut App) + 'static,
    ) -> impl IntoElement {
        let (icon, key) = if collapsed {
            (IconName::ChevronRight, "expand_section")
        } else {
            (IconName::ChevronDown, "collapse_section")
        };
        let label = t!(key, locale = locale, title = title).into_owned();

        h_flex()
            .id(self.id.clone())
            .gap_2()
            .pb(CARD_GAP)
            .child(
                Button::new(format!("toggle-{}", self.id))
                    .ghost()
                    .small()
                    .icon(icon)
                    .aria_expanded(!collapsed)
                    .accessibility_label(label.clone())
                    .tooltip(label)
                    .on_click(move |_, _, cx| toggle(cx)),
            )
            .child(
                Label::new(title.clone())
                    .id("section-title")
                    .min_w_0()
                    .truncate()
                    .font_semibold(),
            )
            .child(
                Label::new(self.indices.len().to_string())
                    .id("section-count")
                    .flex_shrink_0()
                    .text_color(cx.theme().muted_foreground),
            )
    }
}

#[derive(Clone)]
pub(super) struct PhotoGrid {
    rows: ListState,
    columns: Rc<Cell<usize>>,
    sections: Rc<[Section]>,
    collapsed: Rc<HashSet<SharedString>>,
}

impl PhotoGrid {
    pub(super) fn new() -> Self {
        Self {
            rows: ListState::new(0, ListAlignment::Top, px(128.)),
            columns: Rc::new(Cell::new(1)),
            sections: Rc::default(),
            collapsed: Rc::default(),
        }
    }

    pub(super) fn reset(
        &mut self,
        layout: Layout,
        photos: &[PhotoCard],
        query: &str,
        uncategorized: SharedString,
    ) {
        let matches = photos
            .iter()
            .enumerate()
            .filter(|(_, card)| card.matches(query));

        self.sections = match layout {
            Layout::All => Rc::new([Section::all(matches.map(|(index, _)| index))]),
            Layout::ByCollection => Section::grouped(matches, uncategorized).into(),
        };

        self.reset_rows();
    }

    fn reset_rows(&self) {
        self.rows.reset(self.rows_before(self.sections.len()));
    }

    pub(super) fn refresh(
        &mut self,
        layout: Layout,
        photos: &[PhotoCard],
        query: &str,
        uncategorized: SharedString,
    ) {
        let top = self.rows.logical_scroll_top();
        self.reset(layout, photos, query, uncategorized);
        self.rows.scroll_to(top);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rows.item_count() == 0
    }

    fn section_rows(&self, section: &Section, columns: usize) -> usize {
        if self.collapsed.contains(&section.id) {
            return 1;
        }
        usize::from(section.title.is_some()) + section.card_rows(columns)
    }

    fn rows_before(&self, index: usize) -> usize {
        self.sections[..index]
            .iter()
            .map(|section| self.section_rows(section, self.columns.get()))
            .sum()
    }

    fn toggle(&mut self, index: usize) {
        let first = self.rows_before(index) + 1;
        let section = &self.sections[index];
        let count = section.card_rows(self.columns.get());
        let collapsed = Rc::make_mut(&mut self.collapsed);

        if collapsed.remove(&section.id) {
            self.rows.splice(first..first, count);
        } else {
            collapsed.insert(section.id.clone());
            self.rows.splice(first..first + count, 0);
        }
    }

    fn locate(&self, mut row: usize, columns: usize) -> (usize, usize) {
        for (index, section) in self.sections.iter().enumerate() {
            let rows = self.section_rows(section, columns);
            if row < rows {
                return (index, row);
            }
            row -= rows;
        }
        (self.sections.len(), 0)
    }

    fn reflow(&self, width: Pixels, gap: Pixels) {
        let columns = (((width + gap) / (PhotoCard::WIDTH + gap)) as usize).max(1);
        let previous = self.columns.replace(columns);
        if previous != columns {
            let mut top = self.rows.logical_scroll_top();
            let (index, row) = self.locate(top.item_ix, previous);
            top.item_ix = self.rows_before(index);
            if row > 0 {
                let heading = usize::from(self.sections[index].title.is_some());
                top.item_ix += heading + (row - heading) * previous / columns;
            }
            self.reset_rows();
            self.rows.scroll_to(top);
        }
    }

    pub(super) fn render(
        &self,
        photos: Arc<Vec<PhotoCard>>,
        locale: &'static str,
        cx: &mut gpui_kit::Context<PhotosView>,
        render_card: impl Fn(&PhotoCard, &mut Window, &mut App) -> Div + 'static,
    ) -> impl IntoElement {
        let grid = self.clone();
        let content = self.clone();
        let view = cx.weak_entity();

        v_flex()
            .flex_1()
            .min_h_0()
            // GPUI prepaints children in order. Update row counts before the list requests any rows.
            .on_prepaint(move |bounds, window, _| {
                let gap = CARD_GAP.to_pixels(window.rem_size());
                grid.reflow(bounds.size.width, gap);
            })
            .child(
                list(self.rows.clone(), move |index, window, cx| {
                    let columns = content.columns.get();
                    let (section_index, row) = content.locate(index, columns);
                    let section = &content.sections[section_index];
                    if row == 0
                        && let Some(title) = &section.title
                    {
                        let view = view.clone();
                        let collapsed = content.collapsed.contains(&section.id);

                        return section
                            .heading(title, collapsed, locale, cx, move |cx| {
                                let _ = view.update(cx, |view, cx| {
                                    view.grid.toggle(section_index);
                                    cx.notify();
                                });
                            })
                            .into_any_element();
                    }
                    let start = (row - usize::from(section.title.is_some())) * columns;
                    let row = &section.indices[start..(start + columns).min(section.indices.len())];

                    h_flex()
                        .id(format!("{}-row-{start}", section.id))
                        .w_full()
                        .items_start()
                        .gap(CARD_GAP)
                        .pb(CARD_GAP)
                        .children(
                            row.iter()
                                .map(|&index| render_card(&photos[index], window, cx)),
                        )
                        .into_any_element()
                })
                .flex_1()
                .min_h_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photos::Membership;
    use core_victorhqc_com::models::photo::{Orientation, Photo};
    use gpui_kit::ListOffset;
    use std::path::Path;

    #[test]
    fn filter_without_changing_the_layout_restores_hidden_collapsed_sections() {
        let photos = [PhotoCard {
            photo: Photo::new(
                "Montaña".into(),
                Path::new("peak.jpg"),
                Orientation::Landscape,
            )
            .unwrap(),
            sm_digest: None,
            membership: Membership::new(vec![], &[]),
        }];
        let mut grid = PhotoGrid::new();
        let filter = |grid: &mut PhotoGrid, query| {
            grid.reset(Layout::ByCollection, &photos, query, "Uncategorized".into());
        };
        filter(&mut grid, "");
        grid.toggle(0);
        filter(&mut grid, "zzz");
        assert!(grid.is_empty());
        filter(&mut grid, "MNÑ");
        assert_eq!(grid.rows.item_count(), 1);
        filter(&mut grid, "");
        assert_eq!(grid.rows.item_count(), 1);
        grid.toggle(0);
        assert_eq!(grid.rows.item_count(), 2);
    }

    #[test]
    fn keep_every_photo_reachable_after_reflow_of_the_last_row() {
        let mut grid = PhotoGrid::new();
        grid.sections = Rc::new([Section::all(0..13)]);
        grid.reset_rows();
        grid.rows.scroll_to(ListOffset {
            item_ix: 12,
            offset_in_item: px(0.),
        });

        for (width, rows) in [(840., 5), (839., 7), (0., 13), (1408., 3)] {
            grid.reflow(px(width), px(12.));
            assert_eq!(grid.rows.item_count(), rows);
            assert_eq!(grid.rows.logical_scroll_top().item_ix, rows - 1);
        }
    }

    #[test]
    fn collapse_a_section_without_editing_it_reflows_later_sections_around_the_visible_photo() {
        let mut grid = PhotoGrid::new();
        grid.sections = ["first", "middle", "last"]
            .map(|name| Section {
                title: Some(name.into()),
                id: name.into(),
                ..Section::all(0..5)
            })
            .into();
        grid.reset_rows();
        grid.toggle(1);
        grid.rows.scroll_to(ListOffset {
            item_ix: 12,
            offset_in_item: px(7.),
        });

        for (width, count, top) in [(840., 7, 6), (0., 13, 11)] {
            grid.reflow(px(width), px(12.));
            assert_eq!(grid.rows.item_count(), count);
            assert_eq!(grid.rows.logical_scroll_top().item_ix, top);
            assert_eq!(grid.rows.logical_scroll_top().offset_in_item, px(7.));
        }
        grid.toggle(1);
        assert_eq!(grid.rows.item_count(), 18);
        assert_eq!(grid.rows.logical_scroll_top().item_ix, 16);
    }
}
