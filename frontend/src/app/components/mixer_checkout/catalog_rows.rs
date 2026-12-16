use super::state::{CatalogMatches, ChannelId, Edit};
use crate::{i18n::use_translation, model::t_fmt};
use std::{collections::HashMap, ops::Range, rc::Rc, sync::Arc};
use wasm_bindgen::{closure::Closure, JsCast};
use web_sys::{HtmlElement, Node, ResizeObserver};
use yew::prelude::*;

// One row height for the virtual offsets and the CSS row boxes. Titles remain available via
// their accessible text and tooltip when they don't fit; the row itself never changes height.
const ROW_HEIGHT: f64 = 40.0;
const OVERSCAN: usize = 3;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct CatalogWindow {
    first_visible: usize,
    pub mounted: Range<usize>,
}

pub(super) fn catalog_window(count: usize, top: f64, height: f64, row_height: f64) -> CatalogWindow {
    let height = height.max(row_height);
    let top = top.clamp(0.0, (count as f64 * row_height - height).max(0.0));
    let first_visible = (top / row_height).floor() as usize;
    let end_visible = ((top + height) / row_height).ceil() as usize;
    let start = first_visible.saturating_sub(OVERSCAN).min(count);
    let end = end_visible.saturating_add(OVERSCAN).min(count);
    CatalogWindow { first_visible, mounted: start..end }
}

fn key_destination(key: &str, index: usize, count: usize, page: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match key {
        "ArrowUp" => index.saturating_sub(1),
        "ArrowDown" => index.saturating_add(1).min(last),
        "Home" => 0,
        "End" => last,
        "PageUp" => index.saturating_sub(page),
        "PageDown" => index.saturating_add(page).min(last),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Viewport {
    top: i32,
    height: i32,
}

fn read_viewport(element: &HtmlElement) -> Viewport {
    Viewport { top: element.scroll_top(), height: element.client_height() }
}

#[derive(Clone, PartialEq, Eq)]
struct RowFocus {
    index: usize,
    stream_id: Arc<str>,
}

impl RowFocus {
    fn index_in(&self, matches: &CatalogMatches) -> Option<usize> {
        if matches.get(self.index).is_some_and(|row| row.pair.stream_id == self.stream_id) {
            Some(self.index)
        } else {
            matches.row_index(&self.stream_id)
        }
    }
}

#[derive(Properties)]
pub(super) struct CatalogRowsProps {
    pub(super) matches: Rc<CatalogMatches>,
    pub(super) context: Option<(ChannelId, u64)>,
    pub(super) priorities: HashMap<Arc<str>, usize>,
    pub(super) edit: Callback<Edit>,
}

impl PartialEq for CatalogRowsProps {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.matches, &other.matches)
            && self.context == other.context
            && self.priorities == other.priorities
            && self.edit == other.edit
    }
}

#[component]
pub(super) fn CatalogRows(props: &CatalogRowsProps) -> Html {
    let translate = use_translation();
    let viewport_ref = use_node_ref();
    let pending_ref = use_node_ref();
    let viewport = use_state_eq(|| Viewport { top: 0, height: 160 });
    let focused = use_state_eq(|| None::<RowFocus>);
    let pending_focus = use_state_eq(|| None::<RowFocus>);
    {
        let viewport = viewport.setter();
        let viewport_ref = viewport_ref.clone();
        use_effect_with((), move |()| {
            let element = viewport_ref.cast::<HtmlElement>();
            let update = {
                let element = element.clone();
                move || {
                    if let Some(element) = &element {
                        viewport.set(read_viewport(element));
                    }
                }
            };
            update();
            let resize = {
                let update = update.clone();
                Closure::<dyn FnMut(js_sys::Array, ResizeObserver)>::new(move |_, _| update())
            };
            let observer = ResizeObserver::new(resize.as_ref().unchecked_ref()).ok();
            if let (Some(observer), Some(element)) = (&observer, &element) {
                observer.observe(element);
            }
            move || {
                if let Some(observer) = observer {
                    observer.disconnect();
                }
                drop(resize);
            }
        });
    }
    let measure = {
        let viewport_ref = viewport_ref.clone();
        let viewport = viewport.setter();
        Callback::from(move |_: Event| {
            if let Some(element) = viewport_ref.cast::<HtmlElement>() {
                viewport.set(read_viewport(&element));
            }
        })
    };
    {
        let viewport_ref = viewport_ref.clone();
        let viewport = viewport.setter();
        use_effect_with(Rc::as_ptr(&props.matches), move |_| {
            if let Some(element) = viewport_ref.cast::<HtmlElement>() {
                element.set_scroll_top(0);
                viewport.set(read_viewport(&element));
            }
        });
    }
    {
        let pending_ref = pending_ref.clone();
        let pending = pending_focus.setter();
        use_effect_with((*pending_focus).clone(), move |target| {
            if target.is_some() {
                if let Some(button) = pending_ref.cast::<HtmlElement>() {
                    let _ = button.focus();
                }
                pending.set(None);
            }
        });
    }
    let onfocusout = {
        let viewport_ref = viewport_ref.clone();
        let focused = focused.setter();
        Callback::from(move |event: FocusEvent| {
            let inside = viewport_ref.cast::<HtmlElement>().is_some_and(|element| {
                event
                    .related_target()
                    .and_then(|target| target.dyn_into::<Node>().ok())
                    .is_some_and(|target| element.contains(Some(&target)))
            });
            if !inside {
                focused.set(None);
            }
        })
    };
    let count = props.matches.len();
    let window = catalog_window(count, f64::from(viewport.top), f64::from(viewport.height), ROW_HEIGHT);
    let focus_index = focused.as_ref().and_then(|row| row.index_in(&props.matches));
    let pending_index = pending_focus.as_ref().and_then(|row| row.index_in(&props.matches));
    let tab_stop =
        if viewport.height > 0 && count > 0 { Some(focus_index.unwrap_or(window.first_visible)) } else { None };
    let mut mounted: Vec<_> = window.mounted.collect();
    // A keyboard-focused row should not disappear if the mouse scrolls it off screen.
    mounted.extend(focus_index);
    mounted.extend(pending_index);
    mounted.sort_unstable();
    mounted.dedup();
    html! {
        <div class="tp__mixer-input-catalog__viewport" data-mixer-catalog="true" ref={viewport_ref.clone()}
            onscroll={measure} {onfocusout}>
            <ul role="list" class="tp__mixer-input-catalog__rows" style={format!("block-size: {}px; --mixer-row-height: {ROW_HEIGHT}px", count as f64 * ROW_HEIGHT)}>
                {for mounted.into_iter().filter_map(|index| {
                    let row = props.matches.get(index)?;
                    let pair = row.pair.clone();
                    let priority = props.priorities.get(&pair.stream_id).copied();
                    let selected = priority.is_some();
                    let id = pair.stream_id.clone();
                    let name = if row.title.is_empty() { id.as_ref() } else { row.title.as_ref() };
                    let priority_label = priority.map(|priority| t_fmt(&translate, "MIXER_CHECKOUT.PRIORITY", &[("number", &priority.to_string())]));
                    let edit = props.edit.clone();
                    let context = props.context;
                    let pick = Callback::from(move |_| {
                        if let Some((channel, generation)) = context {
                            edit.emit(Edit::SetCandidate(channel, generation, pair.clone(), !selected));
                        }
                    });
                    let onfocus = {
                        let focused = focused.setter();
                        let stream_id = id.clone();
                        Callback::from(move |_: FocusEvent| focused.set(Some(RowFocus { index, stream_id: stream_id.clone() })))
                    };
                    let onkeydown = {
                        let matches = props.matches.clone();
                        let viewport_ref = viewport_ref.clone();
                        let viewport = viewport.setter();
                        let pending = pending_focus.setter();
                        Callback::from(move |event: KeyboardEvent| {
                            let Some(element) = viewport_ref.cast::<HtmlElement>() else { return };
                            let height = f64::from(element.client_height()).max(ROW_HEIGHT);
                            let page = (height / ROW_HEIGHT).floor() as usize;
                            let Some(next) = key_destination(&event.key(), index, matches.len(), page) else { return };
                            event.prevent_default();
                            if next != index {
                                let Some(row) = matches.get(next) else { return };
                                let top = f64::from(element.scroll_top());
                                let row_top = next as f64 * ROW_HEIGHT;
                                // Reveal the destination before focusing it, including an off-screen End/Home.
                                let new_top = if row_top < top { row_top }
                                    else if row_top + ROW_HEIGHT > top + height { row_top + ROW_HEIGHT - height }
                                    else { top };
                                element.set_scroll_top(new_top as i32);
                                viewport.set(read_viewport(&element));
                                pending.set(Some(RowFocus { index: next, stream_id: row.pair.stream_id.clone() }));
                            }
                        })
                    };
                    Some(html! {
                        <li key={id.to_string()} aria-posinset={index.saturating_add(1).to_string()} aria-setsize={count.to_string()}
                            style={format!("inset-block-start: {}px", index as f64 * ROW_HEIGHT)}>
                            <button type="button" data-mixer-action="pick-origin" data-mixer-stream-id={id.to_string()}
                                aria-pressed={selected.to_string()} aria-disabled={context.is_none().to_string()}
                                tabindex={if Some(index) == tab_stop { "0" } else { "-1" }}
                                ref={if pending_index == Some(index) { pending_ref.clone() } else { NodeRef::default() }}
                                {onfocus} {onkeydown} onclick={pick} title={name.to_owned()}>
                                <span class="tp__mixer-input-catalog__mark" aria-hidden="true">{ if selected { "✓" } else { "+" } }</span>
                                <span class="tp__mixer-input-catalog__stream">{name}</span>
                                if let (Some(priority), Some(label)) = (priority, priority_label) {
                                    <span class="tp__mixer-input-catalog__priority" title={label.clone()} aria-label={label}>{format!("#{priority}")}</span>
                                }
                                <small>{format!("ID {id}")}</small>
                            </button>
                        </li>
                    })
                })}
            </ul>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::components::mixer_checkout::state::CatalogRow;
    use shared::model::MixerLiveCandidateDto;

    #[test]
    fn mixer_catalog_focus_uses_stream_identity_after_filtering() {
        let rows: Rc<Vec<CatalogRow>> = Rc::new(
            ["001", "007", "009"]
                .into_iter()
                .map(|stream_id| CatalogRow {
                    pair: MixerLiveCandidateDto { input: "input-a".into(), stream_id: stream_id.into() },
                    title: stream_id.into(),
                })
                .collect(),
        );
        let focus = RowFocus { index: 1, stream_id: "007".into() };
        assert_eq!(focus.index_in(&CatalogMatches::new(rows.clone(), "")), Some(1));
        assert_eq!(focus.index_in(&CatalogMatches::new(rows.clone(), "007")), Some(0));
        assert_eq!(focus.index_in(&CatalogMatches::new(rows, "009")), None);
    }

    #[test]
    fn mixer_catalog_viewport_clamps_at_empty_and_last_rows() {
        assert_eq!(catalog_window(0, 400.0, 160.0, 40.0).mounted, 0..0);
        assert_eq!(catalog_window(1001, 0.0, 160.0, 40.0).mounted, 0..7);
        assert_eq!(catalog_window(1001, 100_000.0, 160.0, 40.0).mounted, 994..1001);
        assert_eq!(catalog_window(1001, 2_409.0, 160.0, 40.0).mounted, 57..68);
    }

    #[test]
    fn mixer_catalog_keyboard_reaches_the_last_row_and_keeps_native_button_activation() {
        assert_eq!(key_destination("ArrowUp", 0, 1001, 4), Some(0));
        assert_eq!(key_destination("PageDown", 60, 1001, 4), Some(64));
        assert_eq!(key_destination("End", 61, 1001, 4), Some(1000));
        assert_eq!(key_destination("Home", 1000, 1001, 4), Some(0));
        assert_eq!(key_destination("Enter", 60, 1001, 4), None);
        assert_eq!(key_destination(" ", 60, 1001, 4), None);
    }
}
