use super::{compact_tag, fuzzy_match};
use core_victorhqc_com::photo::upload::parse_upload_tags;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Styled, Task,
    WeakEntity, Window,
    component::{
        Disableable, IconName, IndexPath, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Backspace, Enter, Input, InputEvent, InputState},
        label::Label,
        list::{ListDelegate, ListItem, ListState},
        v_flex,
    },
    div,
    prelude::FluentBuilder,
};
use rust_i18n::t;

pub(crate) struct TagInput {
    query: Entity<InputState>,
    suggestions: Entity<ListState<Suggestions>>,
    selected: Vec<String>,
}

impl TagInput {
    pub(crate) fn new(selected: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx));
        let suggestions = Suggestions {
            input: cx.weak_entity(),
            active: Vec::new(),
            matches: Vec::new(),
            highlighted: None,
        };
        let suggestions = cx.new(|cx| ListState::new(suggestions, window, cx));

        cx.subscribe_in(&query, window, |this, query, event, window, cx| {
            if matches!(event, InputEvent::Change) && query.read(cx).value().contains(',') {
                this.commit(window, cx);
            }
        })
        .detach();

        Self {
            query,
            suggestions,
            selected,
        }
    }

    pub(crate) fn selected(&self) -> &[String] {
        &self.selected
    }

    pub(crate) fn set_active_tags(&mut self, tags: Vec<String>, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value();
        self.suggestions.update(cx, |list, cx| {
            let suggestions = list.delegate_mut();
            suggestions.active = tags;
            suggestions.filter(query.trim(), &self.selected);
            cx.notify();
        });
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add(&self.query.read(cx).value(), window, cx);
    }

    fn add(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        for name in parse_upload_tags(text) {
            if !self.selected.contains(&name) {
                self.selected.push(name);
            }
        }
        self.query.update(cx, |input, cx| {
            // set_value clears undo history but doesn't tell the suggestion list to reset.
            input.set_value("", window, cx);
            cx.emit(InputEvent::Change);
        });

        cx.notify();
    }

    fn removable_tag(
        state: &Entity<Self>,
        tag: &str,
        locale: &str,
        disabled: bool,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let remove = t!("remove_tag", locale = locale, tag = tag).into_owned();
        let state = state.clone();
        let name = tag.to_owned();
        let button = Button::new(format!("remove-tag-{tag}"))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .accessibility_label(remove.clone())
            .tooltip(remove)
            .disabled(disabled)
            .on_click(move |_, window, cx| {
                state.update(cx, |this, cx| {
                    this.selected.retain(|selected| selected != &name);
                    this.query.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                });
            });

        div()
            .id(tag.to_owned())
            .max_w_full()
            .child(compact_tag(tag, cx).gap_1().child(button))
    }

    pub(crate) fn field(
        state: &Entity<Self>,
        locale: &str,
        disabled: bool,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let label = t!("upload_tags", locale = locale).into_owned();
        let input = state.read(cx);
        let tags = input
            .selected
            .iter()
            .map(|tag| Self::removable_tag(state, tag, locale, disabled, cx));

        v_flex()
            .gap_1()
            .child(Label::new(label.clone()).text_sm())
            .when(!disabled, |field| {
                let enter = state.clone();
                let backspace = state.clone();
                field
                    .on_action(move |_: &Enter, window, cx| {
                        enter.update(cx, |this, cx| this.commit(window, cx));
                    })
                    .capture_action(move |_: &Backspace, _, cx| {
                        backspace.update(cx, |this, cx| {
                            if this.query.read(cx).value().is_empty()
                                && this.selected.pop().is_some()
                            {
                                cx.stop_propagation();
                                cx.notify();
                            }
                        });
                    })
            })
            .child(
                Input::new(&input.query)
                    .id("photo-upload-tags")
                    .list(&input.suggestions)
                    .aria_label(label)
                    .disabled(disabled),
            )
            .child(h_flex().mt_1().min_h_7().flex_wrap().gap_1().children(tags))
    }
}

struct Suggestions {
    input: WeakEntity<TagInput>,
    active: Vec<String>,
    matches: Vec<String>,
    highlighted: Option<IndexPath>,
}

impl Suggestions {
    fn filter(&mut self, query: &str, selected: &[String]) {
        self.matches.clear();
        if !query.is_empty() {
            self.matches.extend(
                self.active
                    .iter()
                    .filter(|tag| !selected.contains(tag) && fuzzy_match(tag, query))
                    .cloned(),
            );
        }
    }
}

impl ListDelegate for Suggestions {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        if let Some(input) = self.input.upgrade() {
            self.filter(query, &input.read(cx).selected);
        }
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.matches.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let tag = self.matches.get(ix.row)?;
        Some(ListItem::new(ix.row).child(Label::new(tag.clone()).id(format!("tag-option-{tag}"))))
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.highlighted = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if let Some(tag) = self.highlighted.and_then(|ix| self.matches.get(ix.row)) {
            let _ = self
                .input
                .update(cx, |input, cx| input.add(tag, window, cx));
        }
    }
}
