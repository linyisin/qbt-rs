// qbt-rs 網頁 — torrent 列表：只畫看得見的列
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 寬的畫面是表格，窄的是兩行的卡片。整個列表是一個焦點（方向鍵移動游標），同桌面。

use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use qbt_core::format::{format_eta, format_progress, format_speed};
use qbt_core::model::status_group::status_text;
use qbt_core::model::{Align, Column, StatusGroup};
use qbt_core::size;

use crate::icons::{self, icon};
use crate::menu::MenuKind;
use crate::store::{Row, Store, UNITS};
use crate::toolbar;

/// 畫面外上下各多畫幾列：捲動時不會看到空白。
const EXTRA: usize = 6;
const CARD_HEIGHT: f64 = 56.0;

/// 選取的方式。
#[derive(Clone, Copy)]
enum Pick {
    Only,
    Toggle,
    /// 從起點到這裡。
    Range,
}

fn pick(store: Store, id: &str, how: Pick) {
    let range = |anchor: &str| {
        store.rows.with_untracked(|rows| {
            let at = |id: &str| rows.iter().position(|r| r.id.as_str() == id);
            let (a, b) = (at(anchor)?, at(id)?);
            Some(rows[a.min(b)..=a.max(b)].iter().map(|r| r.id.0.clone()).collect())
        })
    };
    let anchor = store.anchor.get_untracked();
    match (how, anchor.as_deref().and_then(range)) {
        (Pick::Range, Some(ids)) => store.selected.set(ids),
        (Pick::Toggle, _) => {
            store.selected.update(|s| {
                if !s.remove(id) {
                    s.insert(id.to_string());
                }
            });
            store.anchor.set(Some(id.to_string()));
        }
        _ => return store.select(Some(id.to_string())),
    }
    store.cursor.set(Some(id.to_string()));
}

#[component]
pub fn Table() -> impl IntoView {
    let store = expect_context::<Store>();
    let scroller = NodeRef::<html::Div>::new();
    let (top, height) = (RwSignal::new(0.0), RwSignal::new(600.0));
    let row_height = move || {
        if store.narrow.get() {
            CARD_HEIGHT
        } else {
            f64::from(size::ROW_HEIGHT)
        }
    };

    // 高度會因為視窗、詳細面板而變。
    Effect::new(move |_| {
        let Some(element) = scroller.get() else {
            return;
        };
        let target = element.clone();
        let changed = Closure::<dyn Fn()>::new(move || height.set(f64::from(target.client_height())));
        if let Ok(observer) = web_sys::ResizeObserver::new(changed.as_ref().unchecked_ref()) {
            observer.observe(&element);
            let keep = StoredValue::new_local((observer, changed));
            on_cleanup(move || keep.with_value(|(observer, _)| observer.disconnect()));
        }
    });

    let window = Memo::new(move |_| {
        let row = row_height();
        let first = ((top.get() / row) as usize).saturating_sub(EXTRA);
        let count = (height.get() / row) as usize + 2 * EXTRA + 1;
        store.rows.with(|rows| {
            let list = rows.iter().enumerate().skip(first).take(count);
            list.map(|(i, r)| (i, r.id.0.clone())).collect::<Vec<_>>()
        })
    });
    let total = Memo::new(move |_| store.rows.with(Vec::len));
    let columns = move || {
        let widths = store.columns.with(|c| c.0.iter().map(|(_, w)| format!("{w}px")).collect::<Vec<_>>());
        format!("--columns:{}", widths.join(" "))
    };

    let show = move |index: usize| {
        let Some(element) = scroller.get_untracked() else {
            return;
        };
        let (row, header) =
            untrack(|| (row_height(), if store.narrow.get() { 0.0 } else { size::HEADER_HEIGHT.into() }));
        let (from, view) = (index as f64 * row, height.get_untracked() - header);
        let now = f64::from(element.scroll_top());
        if from < now {
            element.set_scroll_top(from as i32);
        } else if from + row > now + view {
            element.set_scroll_top((from + row - view).ceil() as i32);
        }
    };
    let on_key = move |e: web_sys::KeyboardEvent| {
        // 焦點在欄位標題的按鈕上：那是按鈕的按鍵。
        if e.target() != e.current_target() {
            return;
        }
        let rows = store.rows.get_untracked();
        let command = e.ctrl_key() || e.meta_key();
        let now = store.cursor.with_untracked(|c| {
            let id = c.as_deref()?;
            rows.iter().position(|r| r.id.as_str() == id)
        });
        let page = (height.get_untracked() / untrack(row_height)) as usize;
        let last = rows.len().saturating_sub(1);
        let next = match e.key().as_str() {
            "ArrowDown" => now.map_or(0, |i| (i + 1).min(last)),
            "ArrowUp" => now.map_or(0, |i| i.saturating_sub(1)),
            "PageDown" => now.map_or(0, |i| (i + page).min(last)),
            "PageUp" => now.map_or(0, |i| i.saturating_sub(page)),
            "Home" => 0,
            "End" => last,
            "a" if command => {
                e.prevent_default();
                store.selected.set(rows.iter().map(|r| r.id.0.clone()).collect());
                if now.is_none() {
                    store.cursor.set(rows.first().map(|r| r.id.0.clone()));
                }
                return;
            }
            " " => {
                e.prevent_default();
                if let Some(row) = now.and_then(|i| rows.get(i)) {
                    pick(store, row.id.as_str(), if command { Pick::Toggle } else { Pick::Only });
                }
                return;
            }
            "Enter" => return store.details_open.set(true),
            "Escape" => return store.select(None),
            _ => {
                if toolbar::shortcut(store, &e) {
                    e.prevent_default();
                }
                return;
            }
        };
        e.prevent_default();
        if let Some(row) = rows.get(next) {
            let id = row.id.as_str();
            if command {
                store.cursor.set(Some(id.to_string()));
            } else {
                pick(store, id, if e.shift_key() { Pick::Range } else { Pick::Only });
            }
            show(next);
        }
    };
    // 鍵盤的選單鍵：位置在游標那一列。
    let on_menu = move |e: web_sys::MouseEvent| {
        e.prevent_default();
        let target = event_target::<web_sys::Element>(&e);
        let row = target.closest("[data-id]").ok().flatten();
        let id = row.as_ref().and_then(|r| r.get_attribute("data-id"));
        let id = id.or_else(|| store.cursor.get_untracked());
        let Some(id) = id else { return };
        if !store.selected.with_untracked(|s| s.contains(&id)) {
            store.select(Some(id.clone()));
        }
        let at = match row {
            Some(_) => (f64::from(e.client_x()), f64::from(e.client_y())),
            None => {
                let row = document().get_element_by_id(&format!("row-{id}")).unwrap_or(target);
                let place = row.get_bounding_client_rect();
                (place.left() + 24.0, place.bottom())
            }
        };
        store.menu.set(Some((MenuKind::Torrent, at.0, at.1)));
    };

    view! {
        <div
            id="torrents" class="table" role="grid" tabindex="0" aria-label="torrent" aria-multiselectable="true"
            aria-rowcount=move || total.get() + 1
            aria-activedescendant=move || store.cursor.get().map(|id| format!("row-{id}"))
            node_ref=scroller style=columns
            on:scroll=move |_| if let Some(s) = scroller.get_untracked() { top.set(f64::from(s.scroll_top())) }
            on:keydown=on_key on:contextmenu=on_menu
        >
            <Show when=move || !store.narrow.get()><Header/></Show>
            <div
                class="rows" role="rowgroup"
                style:height=move || format!("{}px", total.get() as f64 * row_height())
            >
                <div style:transform=move || {
                    let first = window.with(|w| w.first().map_or(0, |(i, _)| *i));
                    format!("translateY({}px)", first as f64 * row_height())
                }>
                    <For each=move || window.get() key=|row| row.clone() let:row>
                        <TableRow index=row.0 id=row.1/>
                    </For>
                </div>
            </div>
            {move || (total.get() == 0).then(|| view! {
                <p class="empty">{move || if store.torrents.with(|t| t.is_empty()) {
                    "還沒有 torrent。按上面的「＋」，或把 .torrent 檔拖進來"
                } else {
                    "沒有符合條件的 torrent"
                }}</p>
            })}
        </div>
    }
}

/// 窄的畫面沒有欄位標題：用選的排序。
#[component]
pub fn SortBar() -> impl IntoView {
    let store = expect_context::<Store>();
    let change = move |e| {
        let wanted = event_target_value(&e);
        if let Some(column) = Column::ALL.into_iter().find(|c| c.index().to_string() == wanted) {
            store.sort.update(|s| {
                if s.column != column {
                    *s = s.toggled(column)
                }
            });
        }
    };
    let descending = move || store.sort.with(|s| s.descending);
    view! {
        <div class="sort-bar">
            <label class="inline">"排序"
                <select on:change=change>
                    {Column::ALL.map(|c| view! {
                        <option value=c.index() selected=move || store.sort.with(|s| s.column == c)>{c.title()}</option>
                    })}
                </select>
            </label>
            <button
                class="tool" title=move || if descending() { "由大到小" } else { "由小到大" } aria-label="由大到小"
                aria-pressed=move || descending().to_string()
                on:click=move |_| store.sort.update(|s| *s = s.toggled(s.column))
            >{move || icon(if descending() { icons::CHEVRON_DOWN } else { icons::CHEVRON_UP })}</button>
        </div>
    }
}

#[component]
fn Header() -> impl IntoView {
    let store = expect_context::<Store>();
    let shown = Memo::new(move |_| store.columns.with(|c| c.0.iter().map(|(c, _)| *c).collect::<Vec<_>>()));
    view! {
        <div class="header row" role="row" aria-rowindex="1">
            <For each=move || shown.get() key=|c| *c let:column>
                <HeaderCell column/>
            </For>
        </div>
    }
}

#[component]
fn HeaderCell(column: Column) -> impl IntoView {
    let store = expect_context::<Store>();
    let sorted = Memo::new(move |_| store.sort.with(|s| (s.column == column).then_some(s.descending)));
    // 拖曳中：（開始時滑鼠的位置, 開始時的寬度）。
    let drag = RwSignal::new(None::<(f64, f32)>);
    let width = move || store.columns.with_untracked(|c| c.0.iter().find(|(c, _)| *c == column).map(|(_, w)| *w));
    let grab = move |e: web_sys::PointerEvent| {
        e.stop_propagation();
        let _ = event_target::<web_sys::Element>(&e).set_pointer_capture(e.pointer_id());
        drag.set(width().map(|w| (f64::from(e.client_x()), w)));
    };
    let set_width = move |width: f32| {
        store.columns.update(|c| {
            if let Some((_, w)) = c.0.iter_mut().find(|(c, _)| *c == column) {
                *w = width.round().clamp(size::COLUMN_MIN_WIDTH, 2000.0);
            }
        });
    };
    let resize = move |e: web_sys::PointerEvent| {
        if let Some((from, width)) = drag.get_untracked() {
            set_width(width + (f64::from(e.client_x()) - from) as f32);
        }
    };
    // 不用滑鼠也能調整寬度。
    let on_key = move |e: web_sys::KeyboardEvent| {
        let step = match e.key().as_str() {
            "ArrowLeft" if e.shift_key() => -16.0,
            "ArrowRight" if e.shift_key() => 16.0,
            _ => return,
        };
        e.prevent_default();
        set_width(width().unwrap_or_default() + step);
    };
    let title = format!("{}（Shift＋左右鍵調整寬度）", column.header_tooltip().unwrap_or(column.title()));
    view! {
        <div
            class="cell" class:right=column.align() == Align::Right role="columnheader"
            aria-sort=move || match sorted.get() {
                None => "none",
                Some(false) => "ascending",
                Some(true) => "descending",
            }
        >
            <button
                class="plain" title=title on:keydown=on_key
                on:click=move |_| store.sort.update(|s| *s = s.toggled(column))
            >
                {column.title()}
                {move || sorted.get().map(|down| icon(if down { icons::CHEVRON_DOWN } else { icons::CHEVRON_UP }))}
            </button>
            <span class="resize" on:pointerdown=grab on:pointermove=resize on:pointerup=move |_| drag.set(None)></span>
        </div>
    }
}

#[component]
fn TableRow(index: usize, id: String) -> impl IntoView {
    let store = expect_context::<Store>();
    let key = StoredValue::new(id.clone());
    let row = Memo::new(move |_| key.with_value(|id| store.torrents.with(|t| t.get(id).cloned())));
    let selected = Memo::new(move |_| key.with_value(|id| store.selected.with(|s| s.contains(id))));
    let cursor = Memo::new(move |_| key.with_value(|id| store.cursor.with(|c| c.as_ref() == Some(id))));
    let click = move |e: web_sys::MouseEvent| {
        let how = match (e.ctrl_key() || e.meta_key(), e.shift_key()) {
            (_, true) => Pick::Range,
            (true, _) => Pick::Toggle,
            _ => Pick::Only,
        };
        key.with_value(|id| pick(store, id, how));
    };
    view! {
        <div
            id=format!("row-{id}") data-id=id class="row" role="row" aria-rowindex=index + 2
            aria-selected=move || selected.get().to_string() class:cursor=cursor
            on:click=click on:dblclick=move |_| store.details_open.set(true)
        >
            {move || if store.narrow.get() {
                view! { <div class="card-row" role="gridcell">{move || row.get().map(|t| card(&t))}</div> }.into_any()
            } else {
                let shown = store.columns.with(|c| c.0.iter().map(|(c, _)| *c).collect::<Vec<_>>());
                shown.into_iter().map(|column| cell(row, column)).collect_view().into_any()
            }}
        </div>
    }
}

/// 只有內容變了的格子才更新。
fn cell(row: Memo<Option<Row>>, column: Column) -> impl IntoView {
    let text = Memo::new(move |_| row.with(|t| t.as_ref().map(|t| column.display(t, UNITS)).unwrap_or_default()));
    let group = Memo::new(move |_| row.with(|t| t.as_ref().map(|t| StatusGroup::of(t.state))));
    let class = format!("cell{}", if column.is_numeric() { " right number" } else { "" });
    let title = move || column.cell_has_tooltip().then(|| text.get());
    match column {
        Column::Name => view! {
            <div class="cell name" role="gridcell" title=title><span>{text}</span>{bar(row)}</div>
        }
        .into_any(),
        Column::Status => view! {
            <div class="cell" role="gridcell" title=title>{move || group.get().map(|g| view! {
                <span class=format!("tone {}", g.name())>{icon(icons::of(g.icon()))}{text}</span>
            })}</div>
        }
        .into_any(),
        Column::DlSpeed => {
            view! { <div class="cell right number tone downloading" role="gridcell">{text}</div> }.into_any()
        }
        Column::UpSpeed => {
            view! { <div class="cell right number tone seeding" role="gridcell">{text}</div> }.into_any()
        }
        _ => view! { <div class=class role="gridcell" title=title>{text}</div> }.into_any(),
    }
}

/// 名稱下面的進度條；數字在「進度」欄，所以不用再念一次。
fn bar(row: Memo<Option<Row>>) -> impl IntoView {
    let look = Memo::new(move |_| {
        row.with(|t| t.as_ref().map(|t| (StatusGroup::of(t.state).name(), (t.progress * 1000.0).floor() / 10.0)))
    });
    view! {
        <span class="track" aria-hidden="true">
            <span
                class=move || format!("fill {}", look.get().map_or("", |l| l.0))
                style:width=move || format!("{}%", look.get().map_or(0.0, |l| l.1))
            ></span>
        </span>
    }
}

fn card(t: &Row) -> impl IntoView {
    let group = StatusGroup::of(t.state);
    let speed = |rate, svg, tone| {
        (rate > 0).then(
            || view! { <span class=format!("number tone {tone}")>{icon(svg)}{format_speed(Some(rate), UNITS)}</span> },
        )
    };
    let eta = (t.download_rate > 0).then(|| view! { <span class="number">{format_eta(Some(t.eta_secs))}</span> });
    view! {
        <strong>{t.name.clone()}</strong>
        <span class="track" aria-hidden="true">
            <span class=format!("fill {}", group.name()) style:width=format!("{}%", t.progress * 100.0)></span>
        </span>
        <span class="card-info">
            <span class=format!("tone {}", group.name())>{icon(icons::of(group.icon()))}{status_text(t.state)}</span>
            <span class="number">{format_progress(t.progress)}</span>
            {speed(t.download_rate, icons::ARROW_DOWN, "downloading")}
            {speed(t.upload_rate, icons::ARROW_UP, "seeding")}
            {eta}
        </span>
    }
}
