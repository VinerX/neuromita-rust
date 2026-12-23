//! Single-select composition of native Rune controls with a fallible, generation-checked lens.
//! Keep the Rune state machine, filtering, keyboard policy and virtualized list; do not duplicate them.
use super::scoped_slot::{ScopedSlot, SlotEpoch};
use rune::{El, TextEdit, Tx, col, el, icon, row};
use rune_kit::headless::{
    ComboboxFilter, ComboboxSearchKeyConfig, ComboboxSearchKeyOutcome, anchor_trigger,
    combobox_option_key, handle_combobox_search_key_with, list_nav::page_size,
    on_combobox_search_change, toggle_combobox, trigger_key,
};
use rune_kit::{
    ComboboxOption, ComboboxState, Kit, Placement, Popover, PopupItem, PopupList, PopupRowMetrics,
    TextInput,
};
use std::rc::Rc;

#[derive(Default)]
pub(in crate::desktop) struct ScopedComboboxState(ScopedSlot<ComboboxState>);

impl ScopedComboboxState {
    pub fn state(&self) -> &ComboboxState {
        self.0.get()
    }

    pub fn retire(&mut self) {
        self.0.retire(ComboboxState::close);
    }

    fn epoch(&self) -> SlotEpoch {
        self.0.epoch()
    }

    fn transition<R>(
        &mut self,
        epoch: SlotEpoch,
        f: impl FnOnce(&mut ComboboxState) -> R,
    ) -> Option<R> {
        let state = self.0.get_at(epoch)?;
        let was_open = state.is_open();
        let result = f(state);
        if was_open != state.is_open() {
            self.0.retire(|_| {});
        }
        Some(result)
    }

    fn open_at(&mut self, epoch: SlotEpoch) -> Option<&mut ComboboxState> {
        self.0.get_at(epoch).filter(|state| state.is_open())
    }

    fn edit_at(&mut self, epoch: SlotEpoch) -> Option<&mut TextEdit> {
        Some(self.open_at(epoch)?.search_mut())
    }

    fn close_at(&mut self, epoch: SlotEpoch) -> bool {
        if self.open_at(epoch).is_none() {
            return false;
        }
        self.retire();
        true
    }
}

type Access<S> = Rc<dyn for<'a> Fn(&'a mut S) -> Option<&'a mut ScopedComboboxState>>;
type Choose<S> = Rc<dyn Fn(&mut S, &str, &mut Tx)>;
type RenderOption = Rc<dyn Fn(&ComboboxOption, bool) -> El>;

pub(in crate::desktop) struct View<'a> {
    pub key: &'a str,
    pub title: String,
    pub search: String,
    pub empty: String,
    pub current: Option<String>,
    pub options: Vec<ComboboxOption>,
    pub trigger: El,
    pub width: f32,
    pub max_height: f32,
    pub disabled: bool,
    pub render_option: Option<RenderOption>,
}

impl View<'_> {
    pub fn build<S: 'static>(
        self,
        state: &ScopedComboboxState,
        access: impl for<'a> Fn(&'a mut S) -> Option<&'a mut ScopedComboboxState> + 'static,
        choose: impl Fn(&mut S, &str, &mut Tx) + 'static,
        kit: &Kit,
        layer: &mut Vec<El>,
    ) -> El {
        let Self {
            key,
            title,
            search,
            empty,
            current,
            options,
            trigger,
            width,
            max_height,
            disabled,
            render_option,
        } = self;
        let epoch = state.epoch();
        let state = state.state();
        let access: Access<S> = Rc::new(access);
        let choose: Choose<S> = Rc::new(choose);
        let trigger = if disabled {
            trigger
        } else {
            let (access, current, key) = (access.clone(), current.clone(), key.to_owned());
            trigger.on_press(move |s: &mut S, tx: &mut Tx| {
                if access(s)
                    .and_then(|v| {
                        v.transition(epoch, |combo| {
                            toggle_combobox(combo, current.as_deref(), &key, tx)
                        })
                    })
                    .is_none()
                {
                    tx.live_only();
                }
            })
        };
        if disabled || !state.is_open() {
            return anchor_trigger(trigger_key(key), Some(trigger.expanded(false)));
        }

        let filter = ComboboxFilter::BuiltIn;
        let options: Rc<[ComboboxOption]> = options.into();
        let choices: Rc<[usize]> = filter.apply(&options, &state.search().text).into();
        let active = state.active_index(&options, &choices);
        let page = page_size(
            max_height,
            kit.metrics
                .popup_row
                .unwrap_or_else(|| PopupRowMetrics::kit(kit))
                .height
                .max(0.0),
        );
        let (edit_access, change_access, key_access) =
            (access.clone(), access.clone(), access.clone());
        let (change_options, key_options) = (options.clone(), options.clone());
        let (change_key, key_name) = (key.to_owned(), key.to_owned());
        let key_choose = choose.clone();
        let field = TextInput::new(state.search())
            .plain()
            .leading_icon(kit.glyph.search)
            .height(kit.text_size(36.0))
            .width(None)
            .placeholder(search.clone())
            .label(search)
            .auto_complete(rune::AutoComplete::List)
            .active_descendant(active.map(|i| combobox_option_key(key, &options[i].id)))
            .on_edit_opt(move |s: &mut S| edit_access(s)?.edit_at(epoch))
            .on_change(move |s: &mut S, tx| {
                if let Some(combo) = change_access(s).and_then(|v| v.open_at(epoch)) {
                    on_combobox_search_change(
                        combo,
                        &change_options,
                        &ComboboxFilter::BuiltIn,
                        &change_key,
                        tx,
                    );
                } else {
                    tx.live_only();
                }
            })
            .on_key(move |s: &mut S, ev, tx| {
                let Some(binding) = key_access(s) else {
                    tx.live_only();
                    return false;
                };
                if binding.open_at(epoch).is_none() {
                    tx.live_only();
                    return false;
                }
                match binding.transition(epoch, |combo| {
                    handle_combobox_search_key_with(
                        combo,
                        &key_options,
                        &ComboboxFilter::BuiltIn,
                        &key_name,
                        page,
                        ev,
                        tx,
                        ComboboxSearchKeyConfig {
                            close_on_choose: true,
                            backspace_remove: None,
                        },
                    )
                }) {
                    Some(ComboboxSearchKeyOutcome::Choose(id)) => {
                        key_choose(s, &id, tx);
                        true
                    }
                    Some(ComboboxSearchKeyOutcome::Handled) => true,
                    _ => false,
                }
            })
            .build(kit)
            .key("search");

        let active_pos = active.and_then(|i| choices.iter().position(|&j| i == j));
        let (ids_options, ids_choices) = (options.clone(), choices.clone());
        let (row_options, row_choices) = (options.clone(), choices.clone());
        let check = kit.glyph.check_small;
        let check_size = kit.text_size(14.0);
        let ink = kit.c.icon_base;
        let (choose_access, close_access) = (access.clone(), access);
        let list = PopupList::<S>::new(key, "")
            .label(title.clone())
            .max_height(max_height)
            .active(active_pos)
            .empty_message(empty)
            .from_count_keyed(
                choices.len(),
                move |i| ids_options[ids_choices[i]].id.clone(),
                move |i| {
                    let opt = &row_options[row_choices[i]];
                    let selected = current.as_deref() == Some(opt.id.as_str());
                    let mut item = PopupItem::new(&opt.id, &opt.label)
                        .disabled(opt.disabled)
                        .selected(selected);
                    if let Some(render) = &render_option {
                        item = item.label_with(render(opt, selected));
                    } else {
                        item = item.description(&opt.detail);
                    }
                    item.trailing(icon(check, check_size).color(ink).opacity(if selected {
                        1.0
                    } else {
                        0.0
                    }))
                },
            )
            .on_choose(move |s: &mut S, id, tx| {
                if choose_access(s).is_some_and(|v| v.close_at(epoch)) {
                    choose(s, id, tx);
                } else {
                    tx.live_only();
                }
            })
            .build_list(kit);
        let body = col()
            .w_full()
            .shrink()
            .min_h(0.0)
            .child(row().key("header").w_full().px(4.0).child(field))
            .child(
                el().key("divider")
                    .w_full()
                    .h(1.0)
                    .fill(kit.c.border_weak)
                    .a11y_hidden(),
            )
            .child(
                col()
                    .key("results")
                    .w_full()
                    .padding(4.0)
                    .shrink()
                    .min_h(0.0)
                    .child(list),
            );
        Popover::new(key)
            .label(title)
            .placement(Placement::BottomStart)
            .padding(0.0)
            .width(width)
            .open(true)
            .trigger(trigger)
            .child(body)
            .on_close_tx(move |s: &mut S, tx| {
                if !close_access(s).is_some_and(|v| v.close_at(epoch)) {
                    tx.live_only();
                }
            })
            .build(kit, layer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_kit::ComboboxEvent;

    #[test]
    fn stale_popup_callbacks_cannot_edit_or_close_reopened_popup() {
        let mut binding = ScopedComboboxState::default();
        let closed = binding.epoch();
        binding
            .transition(closed, |s| s.step(ComboboxEvent::Toggle { current: None }))
            .unwrap();
        let first = binding.epoch();
        assert_ne!(first, closed);
        binding.edit_at(first).unwrap().replace_text("first query");
        assert!(binding.close_at(first));
        let closed = binding.epoch();
        binding
            .transition(closed, |s| {
                s.step(ComboboxEvent::Toggle {
                    current: Some("model"),
                })
            })
            .unwrap();
        let reopened = binding.epoch();
        binding
            .edit_at(reopened)
            .unwrap()
            .replace_text("second query");
        assert!(binding.edit_at(first).is_none());
        assert!(!binding.close_at(first));
        assert!(binding.transition(first, |s| s.close()).is_none());
        assert!(binding.state().is_open());
        assert_eq!(binding.state().search().text, "second query");
    }

    #[test]
    fn surface_retirement_rejects_even_old_closed_trigger() {
        let mut binding = ScopedComboboxState::default();
        let old = binding.epoch();
        binding.retire();
        assert!(
            binding
                .transition(old, |s| s.step(ComboboxEvent::Toggle { current: None }))
                .is_none()
        );
        assert!(!binding.state().is_open());
        let fresh = binding.epoch();
        binding
            .transition(fresh, |s| s.step(ComboboxEvent::Toggle { current: None }))
            .unwrap();
        assert!(binding.state().is_open());
        let opened = binding.epoch();
        binding
            .transition(opened, |s| s.step(ComboboxEvent::Close))
            .unwrap();
        assert!(binding.edit_at(opened).is_none());
        assert!(!binding.state().is_open());
    }
}
