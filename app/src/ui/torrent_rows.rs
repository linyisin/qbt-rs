// qbt-rs — torrent 列表裡看得到的列
// SPDX-License-Identifier: GPL-3.0-or-later
//
// iced 每次更新都會重建整個畫面並重新排版。列表的元件最多（4K 螢幕上七十幾列、每列十幾格），所以由這個
// 元件記住每一列：torrent 的資料和外觀（選取、欄位、單位……）都沒變的列，直接沿用上次的元件與排版。
// 捲動時也一樣，只有新出現的列要建立。

use std::collections::HashMap;

use accesskit::Role;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{mouse, overlay, renderer, Clipboard, Shell};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

use crate::a11y::{self, tree::Info};
use crate::app::{ColumnState, Message};
use crate::format::UnitSystem;
use crate::model::{Column, TorrentId, TorrentSnapshot};
use crate::theme::size::ROW_HEIGHT;

/// 所有列共同的外觀。
#[derive(Clone, Debug, PartialEq)]
pub struct Shared {
    pub columns: Vec<ColumnState>,
    pub units: UnitSystem,
    pub dark: bool,
}

/// 一列自己的外觀。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub selected: bool,
    pub is_cursor: bool,
    /// 狀態文字的不透明度（淡入時）。
    pub alpha: f32,
}

type Build = fn(&Shared, &TorrentSnapshot, Look) -> Element<'static, Message>;

pub struct TorrentRows<'a> {
    pub shared: Shared,
    /// 全部有幾列（包括看不到的，決定捲動的範圍）。
    pub total: usize,
    /// `rows` 的第一列是全部裡的第幾列。
    pub first: usize,
    pub rows: Vec<(&'a TorrentSnapshot, Look)>,
    pub build: Build,
}

struct Cached {
    torrent: TorrentSnapshot,
    look: Look,
    element: Element<'static, Message>,
    tree: Tree,
    /// 螢幕閱讀器要求按下。
    pressed: bool,
    /// 內容變了就要重新排版。
    node: Option<layout::Node>,
}

#[derive(Default)]
struct State {
    shared: Option<Shared>,
    rows: Vec<Cached>,
}

impl TorrentRows<'_> {
    fn width(&self) -> f32 {
        self.shared.columns.iter().map(|c| c.width).sum()
    }

    fn sync(&self, state: &mut State) {
        if state.shared.as_ref() != Some(&self.shared) {
            state.shared = Some(self.shared.clone());
            state.rows.clear();
        }
        let same_order = state.rows.len() == self.rows.len()
            && state.rows.iter().zip(&self.rows).all(|(old, (new, _))| old.torrent.id == new.id);
        if same_order {
            for (cached, (torrent, look)) in state.rows.iter_mut().zip(&self.rows) {
                self.update_row(cached, torrent, *look);
            }
            return;
        }
        let mut old: HashMap<TorrentId, Cached> =
            state.rows.drain(..).map(|row| (row.torrent.id.clone(), row)).collect();
        state.rows.extend(self.rows.iter().map(|(torrent, look)| match old.remove(&torrent.id) {
            Some(mut cached) => {
                self.update_row(&mut cached, torrent, *look);
                cached
            }
            None => {
                let element = (self.build)(&self.shared, torrent, *look);
                let tree = Tree::new(&element);
                Cached { torrent: (*torrent).clone(), look: *look, element, tree, pressed: false, node: None }
            }
        }));
    }

    fn update_row(&self, cached: &mut Cached, torrent: &TorrentSnapshot, look: Look) {
        if cached.look == look && cached.torrent == *torrent {
            return;
        }
        cached.element = (self.build)(&self.shared, torrent, look);
        cached.tree.diff(&cached.element);
        cached.torrent = torrent.clone();
        cached.look = look;
        cached.node = None;
    }

    /// 第 `index` 個看得到的列離列表左上角多遠。
    fn offset(&self, index: usize) -> Vector {
        Vector::new(0.0, (self.first + index) as f32 * ROW_HEIGHT)
    }
}

/// 螢幕閱讀器讀的：只留最重要的幾項，不然每移一列都要聽完所有的欄位。
fn describe(torrent: &TorrentSnapshot, units: UnitSystem) -> String {
    let mut text = torrent.name.clone();
    for (column, shown) in [
        (Column::Status, true),
        (Column::Progress, true),
        (Column::DlSpeed, torrent.download_rate > 0),
        (Column::UpSpeed, torrent.upload_rate > 0),
        (Column::Eta, torrent.download_rate > 0),
    ] {
        if shown {
            let title = if column == Column::Status { "" } else { column.title() };
            text += &format!("，{title}{}", column.display(torrent, units));
        }
    }
    text
}

fn from_origin(position: Point) -> Vector {
    position - Point::ORIGIN
}

impl Widget<Message, Theme, Renderer> for TorrentRows<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        let mut state = State::default();
        self.sync(&mut state);
        tree::State::new(state)
    }

    fn diff(&self, tree: &mut Tree) {
        self.sync(tree.state.downcast_mut());
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width()), Length::Fixed(self.total as f32 * ROW_HEIGHT))
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, _limits: &layout::Limits) -> layout::Node {
        let row = layout::Limits::new(Size::ZERO, Size::new(self.width(), ROW_HEIGHT));
        for cached in &mut tree.state.downcast_mut::<State>().rows {
            if cached.node.is_none() {
                cached.node = Some(cached.element.as_widget_mut().layout(&mut cached.tree, renderer, &row));
            }
        }
        layout::Node::new(Size::new(self.width(), self.total as f32 * ROW_HEIGHT))
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        let origin = from_origin(layout.position());
        let mut list = Info { name: Some("torrent 列表".into()), ..Info::new(Role::ListBox) };
        operation.custom(None, layout.bounds(), &mut list);
        operation.traverse(&mut |operation| {
            for (index, cached) in tree.state.downcast_mut::<State>().rows.iter_mut().enumerate() {
                let Some(node) = &cached.node else { continue };
                let layout = Layout::with_offset(origin + self.offset(index), node);
                let mut row = Info {
                    selected: Some(cached.look.selected),
                    current: cached.look.is_cursor,
                    position: Some((self.first + index, self.total)),
                    name: Some(describe(&cached.torrent, self.shared.units)),
                    key: Some(a11y::tree::key(&cached.torrent.id)),
                    ..Info::new(Role::ListBoxOption)
                };
                operation.custom(None, layout.bounds(), &mut row);
                cached.pressed |= row.press;
                operation.traverse(&mut |operation| {
                    cached.element.as_widget_mut().operate(&mut cached.tree, layout, renderer, operation);
                });
            }
        });
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let origin = from_origin(layout.position());
        for (index, cached) in tree.state.downcast_ref::<State>().rows.iter().enumerate() {
            let Some(node) = &cached.node else { continue };
            let layout = Layout::with_offset(origin + self.offset(index), node);
            if layout.bounds().intersects(viewport) {
                cached.element.as_widget().draw(&cached.tree, renderer, theme, style, layout, cursor, viewport);
            }
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let origin = from_origin(layout.position());
        for (index, cached) in tree.state.downcast_mut::<State>().rows.iter_mut().enumerate() {
            let Some(node) = &cached.node else { continue };
            let layout = Layout::with_offset(origin + self.offset(index), node);
            if std::mem::take(&mut cached.pressed) {
                shell.publish(Message::RowPressed(cached.torrent.id.clone()));
            }
            let was_invalid = shell.is_layout_invalid();
            cached.element.as_widget_mut().update(
                &mut cached.tree,
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            if !was_invalid && shell.is_layout_invalid() {
                cached.node = None;
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let origin = from_origin(layout.position());
        let rows = &tree.state.downcast_ref::<State>().rows;
        rows.iter()
            .enumerate()
            .filter_map(|(index, cached)| {
                let layout = Layout::with_offset(origin + self.offset(index), cached.node.as_ref()?);
                let widget = cached.element.as_widget();
                cursor
                    .is_over(layout.bounds())
                    .then(|| widget.mouse_interaction(&cached.tree, layout, cursor, viewport, renderer))
            })
            .max()
            .unwrap_or_default()
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        let origin = from_origin(layout.position());
        let first = self.first;
        let children: Vec<_> = tree
            .state
            .downcast_mut::<State>()
            .rows
            .iter_mut()
            .enumerate()
            .filter_map(|(index, cached)| {
                let offset = Vector::new(0.0, (first + index) as f32 * ROW_HEIGHT);
                let layout = Layout::with_offset(origin + offset, cached.node.as_ref()?);
                cached.element.as_widget_mut().overlay(&mut cached.tree, layout, renderer, viewport, translation)
            })
            .collect();
        (!children.is_empty()).then(|| overlay::Group::with_children(children).overlay())
    }
}

impl<'a> From<TorrentRows<'a>> for Element<'a, Message> {
    fn from(rows: TorrentRows<'a>) -> Self {
        Element::new(rows)
    }
}
