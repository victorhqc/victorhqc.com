use super::PhotoCard;
use gpui_kit::{
    App, IntoElement, ListAlignment, ListState, ParentElement, Pixels, Rems, Styled, Window,
    base::ElementExt,
    component::{button::Button, h_flex, v_flex},
    list, px, rems,
};
use std::{cell::Cell, rc::Rc, sync::Arc};

const CARD_GAP: Rems = rems(0.75);

#[derive(Clone)]
pub(super) struct PhotoGrid {
    rows: ListState,
    columns: Rc<Cell<usize>>,
}

impl PhotoGrid {
    pub(super) fn new() -> Self {
        Self {
            rows: ListState::new(0, ListAlignment::Top, px(128.)),
            columns: Rc::new(Cell::new(1)),
        }
    }

    pub(super) fn reset(&self, count: usize) {
        self.rows.reset(count.div_ceil(self.columns.get()));
    }

    fn reflow(&self, count: usize, width: Pixels, gap: Pixels) {
        let columns = (((width + gap) / (PhotoCard::WIDTH + gap)) as usize).max(1);
        let previous = self.columns.replace(columns);
        if previous != columns {
            let mut top = self.rows.logical_scroll_top();
            let first_photo = top.item_ix * previous;
            top.item_ix = first_photo / columns;
            self.reset(count);
            self.rows.scroll_to(top);
        }
    }

    pub(super) fn render(
        &self,
        photos: Arc<[PhotoCard]>,
        render_card: impl Fn(&PhotoCard, &mut Window, &mut App) -> Button + 'static,
    ) -> impl IntoElement {
        let grid = self.clone();
        let columns = self.columns.clone();
        let count = photos.len();

        v_flex()
            .flex_1()
            .min_h_0()
            // GPUI prepaints children in order. Update row counts before the list requests any rows.
            .on_prepaint(move |bounds, window, _| {
                let gap = CARD_GAP.to_pixels(window.rem_size());
                grid.reflow(count, bounds.size.width, gap);
            })
            .child(
                list(self.rows.clone(), move |index, window, cx| {
                    let columns = columns.get();
                    let start = index * columns;
                    let row = &photos[start..(start + columns).min(count)];
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(CARD_GAP)
                        .pb(CARD_GAP)
                        .children(row.iter().map(|card| render_card(card, window, cx)))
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
    use gpui_kit::ListOffset;

    #[test]
    fn keep_every_photo_reachable_after_reflow_of_the_last_row() {
        let grid = PhotoGrid::new();
        grid.reset(13);
        grid.rows.scroll_to(ListOffset {
            item_ix: 12,
            offset_in_item: px(0.),
        });

        for (width, rows) in [(840., 5), (839., 7), (0., 13), (1408., 3)] {
            grid.reflow(13, px(width), px(12.));
            assert_eq!(grid.rows.item_count(), rows);
            assert_eq!(grid.rows.logical_scroll_top().item_ix, rows - 1);
        }
    }
}
