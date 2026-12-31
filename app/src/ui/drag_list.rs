// qbt-rs — 可以拖曳列的清單
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 包住捲動區裡每一列一樣高的清單，內容照常運作，另外通知「開始拖曳第幾列」「拖到哪裡」「放開」。
// 按著移動超過 `DRAG_DISTANCE` 才算拖曳，所以按一下照樣是選取。
//
// 自己做而不用 `mouse_area`：列的按鈕會先收走「按下」；而且要在按下的當時記住是哪一列，
// 等移動了才查的話，滑鼠甩得快時會拖到隔壁列。

use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::{window, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

const DRAG_DISTANCE: f32 = 6.0;

/// 滑鼠在清單的哪裡。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Row(usize),
    /// 最後一列下面的空白處。
    Blank,
    Outside,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragEvent {
    Started(usize),
    /// 位置是視窗的座標。
    Moved(Spot, Point),
    Dropped,
    Cancelled,
}

/// 列的排列：第一列上面的空白、列高、列與列之間的空隙。
#[derive(Clone, Copy, Debug)]
pub struct Rows {
    pub count: usize,
    pub top: f32,
    pub height: f32,
    pub spacing: f32,
}

impl Rows {
    /// `y` 從清單最上面算起。列與列之間的空隙算上面那一列的。
    fn at(self, y: f32) -> Spot {
        if y < self.top {
            return if self.count == 0 { Spot::Blank } else { Spot::Row(0) };
        }
        let row = ((y - self.top) / (self.height + self.spacing)) as usize;
        if row < self.count {
            Spot::Row(row)
        } else {
            Spot::Blank
        }
    }
}

#[derive(Default)]
struct State {
    /// 按下的是哪一列、在哪裡。
    pressed: Option<(usize, Point)>,
    dragging: bool,
}

pub struct DragList<'a, Message> {
    content: Element<'a, Message>,
    rows: Rows,
    cursor: Option<mouse::Interaction>,
    on_event: fn(DragEvent) -> Message,
}

/// `cursor`：拖曳時的滑鼠游標；`None` 表示沒有在拖曳。
pub fn drag_list<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    rows: Rows,
    cursor: Option<mouse::Interaction>,
    on_event: fn(DragEvent) -> Message,
) -> DragList<'a, Message> {
    DragList { content: content.into(), rows, cursor, on_event }
}

impl<Message> DragList<'_, Message> {
    fn spot(&self, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) -> Spot {
        match cursor.position() {
            Some(position) if viewport.contains(position) => self.rows.at(position.y - layout.bounds().y),
            _ => Spot::Outside,
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for DragList<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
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
        let child = &mut tree.children[0];
        self.content.as_widget_mut().update(child, event, layout, cursor, renderer, clipboard, shell, viewport);

        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                state.dragging = false;
                state.pressed = match (self.spot(layout, cursor, viewport), cursor.position()) {
                    (Spot::Row(row), Some(position)) => Some((row, position - viewport_offset(layout, viewport))),
                    _ => None,
                };
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let Some((row, origin)) = state.pressed else { return };
                let position_in_view = cursor.position().map(|p| p - viewport_offset(layout, viewport));
                if !state.dragging {
                    // 離開清單了也算移動得夠遠。
                    if position_in_view.is_some_and(|p| p.distance(origin) < DRAG_DISTANCE) {
                        return;
                    }
                    state.dragging = true;
                    shell.publish((self.on_event)(DragEvent::Started(row)));
                }
                shell.publish((self.on_event)(DragEvent::Moved(self.spot(layout, cursor, viewport), *position)));
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if std::mem::take(state).dragging {
                    shell.publish((self.on_event)(DragEvent::Dropped));
                }
            }
            Event::Window(window::Event::Unfocused) => {
                if std::mem::take(state).dragging {
                    shell.publish((self.on_event)(DragEvent::Cancelled));
                }
            }
            _ => {}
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
        self.cursor.unwrap_or_else(|| {
            self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
        })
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
        self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

/// 捲動了多少：按著的時候用滾輪捲動，不能當成滑鼠移動。
fn viewport_offset(layout: Layout<'_>, viewport: &Rectangle) -> Vector {
    Vector::new(viewport.x - layout.bounds().x, viewport.y - layout.bounds().y)
}

impl<'a, Message: 'a> From<DragList<'a, Message>> for Element<'a, Message> {
    fn from(list: DragList<'a, Message>) -> Self {
        Element::new(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_found_from_the_height() {
        let rows = Rows { count: 3, top: 4.0, height: 26.0, spacing: 1.0 };
        let found = [0.0, 4.0, 29.9, 30.5, 31.0, 84.9, 85.0, 500.0].map(|y| rows.at(y));
        let row = Spot::Row;
        assert_eq!(found, [row(0), row(0), row(0), row(0), row(1), row(2), Spot::Blank, Spot::Blank]);
        assert_eq!(Rows { count: 0, ..rows }.at(0.0), Spot::Blank);
    }
}
