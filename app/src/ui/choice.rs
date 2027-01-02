// qbt-rs — 下拉選單
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 為什麼不直接用 iced 的 `pick_list`：它展開後的清單不能用鍵盤選，也不會告訴螢幕閱讀器裡面有什麼。
// 這裡只用它畫沒展開時的樣子，展開的清單自己畫。
//
//   沒展開：上下鍵換成上一個、下一個（在表格的列裡改用左右鍵，上下鍵用來換列）；空白鍵、Alt+↓、F4 展開。
//   展開後：上下鍵、Home、End、PageUp、PageDown 移動，Enter 或空白鍵選擇，Esc 或點外面關閉。

use accesskit::Role;
use iced::advanced::widget::{operation, tree, Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, text, Clipboard, Layout, Shell, Widget};
use iced::keyboard::{self, key::Named, Key, Modifiers};
use iced::widget::pick_list::PickList;
use iced::{alignment, touch, Background, Border, Color, Element, Event, Length, Point, Rectangle, Renderer, Size};
use iced::{Theme, Vector};

use crate::a11y::{self, tree::Info};
use crate::app::Message;
use crate::theme::{self, size};

use super::focusable::draw_ring;
use super::widgets::text_width;

const ROW: f32 = size::MENU_ITEM_HEIGHT;
const PADDING: f32 = size::SPACE_1;
const TEXT: f32 = size::TEXT_BODY;

pub type Face<'a, T> = PickList<'a, T, Vec<T>, T, Message>;

pub struct Choice<'a> {
    face: Element<'a, Message>,
    labels: Vec<String>,
    selected: Option<usize>,
    choose: Box<dyn Fn(usize) -> Message + 'a>,
    in_list: bool,
    on_toggle: Option<fn(bool) -> Message>,
    info: Info,
}

/// `look` 調整沒展開時的大小（字級、內距、寬度）。
pub fn choice<'a, T>(
    options: impl Into<Vec<T>>,
    selected: Option<T>,
    on_select: impl Fn(T) -> Message + 'a,
    look: impl FnOnce(Face<'a, T>) -> Face<'a, T>,
) -> Choice<'a>
where
    T: ToString + PartialEq + Clone + 'a,
{
    let options = options.into();
    let labels: Vec<String> = options.iter().map(T::to_string).collect();
    let index = selected.as_ref().and_then(|s| options.iter().position(|o| o == s));
    let info = Info {
        focusable: true,
        value: selected.as_ref().map(T::to_string),
        expanded: Some(false),
        ..Info::new(Role::ComboBox)
    };
    let face = iced::widget::pick_list(options.clone(), selected, |_| Message::Noop)
        .font(theme::FONT_UI)
        .text_size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::pick_list);
    Choice {
        face: look(face).into(),
        labels,
        selected: index,
        choose: Box::new(move |i| on_select(options[i].clone())),
        in_list: false,
        on_toggle: None,
        info,
    }
}

impl Choice<'_> {
    /// 給螢幕閱讀器的名稱；沒有就用前面的文字（欄位名稱）。
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.info.name = Some(name.into());
        self
    }

    /// 在表格的列裡：上下鍵用來換列。
    pub fn in_list(mut self) -> Self {
        self.in_list = true;
        self
    }

    /// 清單打開或關閉時通知一聲。
    pub fn on_toggle(mut self, message: fn(bool) -> Message) -> Self {
        self.on_toggle = Some(message);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Open,
    Previous,
    Next,
}

fn on_key(key: &Key, modifiers: Modifiers, in_list: bool) -> Option<Act> {
    let Key::Named(named) = key else { return None };
    if modifiers.command() || modifiers.control() {
        return None;
    }
    match named {
        Named::ArrowDown if modifiers.alt() => Some(Act::Open),
        _ if modifiers.alt() => None,
        Named::Space | Named::F4 => Some(Act::Open),
        Named::ArrowUp if !in_list => Some(Act::Previous),
        Named::ArrowDown if !in_list => Some(Act::Next),
        Named::ArrowLeft if in_list => Some(Act::Previous),
        Named::ArrowRight if in_list => Some(Act::Next),
        _ => None,
    }
}

/// 展開的清單。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Open {
    highlight: Option<usize>,
    /// 最上面看得到的是第幾個。
    top: usize,
    /// 一次看得到幾個（排版時填入）。
    shown: usize,
}

impl Open {
    /// 移到 `index`，看不到就捲過去。
    fn go(&mut self, index: usize, count: usize) {
        let index = index.min(count.saturating_sub(1));
        self.highlight = Some(index);
        self.show(index);
    }

    fn show(&mut self, index: usize) {
        let shown = self.shown.max(1);
        self.top = self.top.clamp((index + 1).saturating_sub(shown), index);
    }

    fn scroll(&mut self, rows: isize, count: usize) {
        self.top = self.top.saturating_add_signed(rows).min(count.saturating_sub(self.shown));
    }

    /// 按了移動的鍵；`None`：不是移動的鍵。
    fn moved_to(&self, key: Named, count: usize) -> Option<usize> {
        let at = self.highlight;
        let page = self.shown.max(1);
        Some(match key {
            Named::ArrowDown => at.map_or(0, |i| i + 1),
            Named::ArrowUp => at.map_or(count.saturating_sub(1), |i| i.saturating_sub(1)),
            Named::PageDown => at.unwrap_or(0) + page,
            Named::PageUp => at.unwrap_or(0).saturating_sub(page),
            Named::Home => 0,
            Named::End => count.saturating_sub(1),
            _ => return None,
        })
    }
}

#[derive(Default)]
struct State {
    focused: bool,
    /// 螢幕閱讀器要求按下、選擇。
    pressed: bool,
    chosen: Option<usize>,
    open: Option<Open>,
}

impl operation::Focusable for State {
    fn is_focused(&self) -> bool {
        self.focused
    }

    fn focus(&mut self) {
        self.focused = true;
    }

    fn unfocus(&mut self) {
        self.focused = false;
    }
}

/// 打開、關閉、移動之後：重畫，並且讓螢幕閱讀器知道（沒有訊息就不會重新說明）。
fn changed(shell: &mut Shell<'_, Message>) {
    shell.request_redraw();
    shell.invalidate_layout();
    if a11y::is_active() {
        shell.publish(Message::Noop);
    }
}

fn toggle(
    state: &mut State,
    open: Option<Open>,
    on_toggle: Option<fn(bool) -> Message>,
    shell: &mut Shell<'_, Message>,
) {
    if state.open.is_some() != open.is_some() {
        publish(shell, on_toggle.map(|message| message(open.is_some())));
    }
    state.open = open;
    changed(shell);
}

fn publish(shell: &mut Shell<'_, Message>, message: Option<Message>) {
    if let Some(message) = message {
        shell.publish(message);
    }
}

impl Widget<Message, Theme, Renderer> for Choice<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.face)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.face));
    }

    fn size(&self) -> Size<Length> {
        self.face.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.face.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, _: &Renderer, operation: &mut dyn Operation) {
        let state = tree.state.downcast_mut::<State>();
        self.info.expanded = Some(state.open.is_some());
        operation.custom(None, layout.bounds(), &mut self.info);
        state.pressed |= std::mem::take(&mut self.info.press);
        operation.focusable(None, layout.bounds(), state);
        operation.traverse(&mut |_| {});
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
        let state = tree.state.downcast_mut::<State>();
        let pressed = std::mem::take(&mut state.pressed);
        if let Some(index) = state.chosen.take().filter(|i| *i < self.labels.len()) {
            shell.publish((self.choose)(index));
            return toggle(state, None, self.on_toggle, shell);
        }
        let mut act = pressed.then_some(Act::Open);
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if state.focused && state.open.is_none() && !shell.is_event_captured() =>
            {
                act = act.or_else(|| on_key(key, *modifiers, self.in_list));
                if act.is_some() {
                    shell.capture_event();
                }
            }
            // 沒展開時點在上面；展開後的點擊由清單處理。不交給 `pick_list`，它會打開自己的清單。
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                // 改用滑鼠了。
                if std::mem::take(&mut state.focused) {
                    shell.request_redraw();
                }
                if !cursor.is_over(layout.bounds()) {
                    return;
                }
                shell.capture_event();
                act = Some(Act::Open);
            }
            Event::Mouse(mouse::Event::WheelScrolled { .. }) => return,
            _ => {}
        }
        match act {
            Some(Act::Open) => {
                let open = (state.open.is_none() && !self.labels.is_empty())
                    .then(|| Open { highlight: self.selected, ..Open::default() });
                return toggle(state, open, self.on_toggle, shell);
            }
            Some(step) => {
                let last = self.labels.len().saturating_sub(1);
                let to = match (self.selected, step) {
                    (None, Act::Previous) => last,
                    (None, _) => 0,
                    (Some(at), Act::Previous) => at.saturating_sub(1),
                    (Some(at), _) => (at + 1).min(last),
                };
                if self.selected != Some(to) && !self.labels.is_empty() {
                    shell.publish((self.choose)(to));
                }
                return;
            }
            None => {}
        }
        let face = self.face.as_widget_mut();
        face.update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.face.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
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
        self.face.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
        let state = tree.state.downcast_ref::<State>();
        if state.focused {
            draw_ring(renderer, theme, layout.bounds(), false);
        } else if state.open.is_some() {
            draw_ring(renderer, theme, layout.bounds(), true);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _: &Renderer,
        _: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        state.open?;
        Some(overlay::Element::new(Box::new(List {
            state,
            labels: &self.labels,
            selected: self.selected,
            choose: &*self.choose,
            on_toggle: self.on_toggle,
            face: layout.bounds() + translation,
        })))
    }
}

impl<'a> From<Choice<'a>> for Element<'a, Message> {
    fn from(widget: Choice<'a>) -> Self {
        Element::new(widget)
    }
}

/// 展開的清單，疊在畫面最上層。
struct List<'b> {
    state: &'b mut State,
    labels: &'b [String],
    selected: Option<usize>,
    choose: &'b dyn Fn(usize) -> Message,
    on_toggle: Option<fn(bool) -> Message>,
    face: Rectangle,
}

/// 清單放在哪裡、一次看得到幾個：下面放得下（或比上面寬敞）就放下面。
fn place(face: Rectangle, width: f32, count: usize, window: Size) -> (Rectangle, usize) {
    let below = window.height - (face.y + face.height);
    let wanted = count as f32 * ROW + PADDING * 2.0;
    let under = wanted <= below || below >= face.y;
    let room = if under { below } else { face.y };
    let shown = (((room - PADDING * 2.0) / ROW).floor().max(1.0) as usize).min(count);
    let height = shown as f32 * ROW + PADDING * 2.0;
    let width = width.max(face.width).min(window.width);
    let x = face.x.min(window.width - width).max(0.0);
    let y = if under { face.y + face.height } else { face.y - height };
    (Rectangle { x, y, width, height }, shown)
}

impl List<'_> {
    fn open(&self) -> Open {
        self.state.open.unwrap_or_default()
    }

    fn row_bounds(&self, list: Rectangle, index: usize) -> Rectangle {
        let y = list.y + PADDING + (index as f32 - self.open().top as f32) * ROW;
        Rectangle { y, height: ROW, ..list }
    }

    fn row_at(&self, list: Rectangle, cursor: mouse::Cursor) -> Option<usize> {
        let at = cursor.position_in(list)?;
        let open = self.open();
        let row = ((at.y - PADDING) / ROW).floor();
        (row >= 0.0 && (row as usize) < open.shown).then(|| open.top + row as usize).filter(|i| *i < self.labels.len())
    }

    fn close(&mut self, chosen: Option<usize>, shell: &mut Shell<'_, Message>) {
        publish(shell, chosen.map(self.choose));
        toggle(self.state, None, self.on_toggle, shell);
        shell.capture_event();
    }
}

impl overlay::Overlay<Message, Theme, Renderer> for List<'_> {
    fn layout(&mut self, _: &Renderer, window: Size) -> layout::Node {
        let widest = self.labels.iter().map(|l| text_width(l, TEXT, false)).fold(0.0, f32::max);
        let (bounds, shown) = place(self.face, widest + size::SPACE_2 * 3.0, self.labels.len(), window);
        if let Some(open) = &mut self.state.open {
            if open.shown != shown {
                open.shown = shown;
                open.show(open.highlight.unwrap_or(0));
                open.scroll(0, self.labels.len());
            }
        }
        layout::Node::new(bounds.size()).move_to(bounds.position())
    }

    fn operate(&mut self, layout: Layout<'_>, _: &Renderer, operation: &mut dyn Operation) {
        let list = layout.bounds();
        let open = self.open();
        operation.custom(None, list, &mut Info { popup: true, ..Info::new(Role::ListBox) });
        operation.traverse(&mut |operation| {
            for (index, label) in self.labels.iter().enumerate() {
                let mut info = Info {
                    name: Some(label.clone()),
                    position: Some((index, self.labels.len())),
                    ..Info::row(self.selected == Some(index), open.highlight == Some(index))
                };
                operation.custom(None, self.row_bounds(list, index), &mut info);
                if info.press {
                    self.state.chosen = Some(index);
                }
            }
        });
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        let list = layout.bounds();
        let count = self.labels.len();
        let Some(mut open) = self.state.open else { return };
        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let row = self.row_at(list, cursor);
                if row.is_some() && row != open.highlight {
                    open.highlight = row;
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(_)) | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let row = self.row_at(list, cursor);
                if row.is_some() || !cursor.is_over(list) {
                    self.close(row, shell);
                }
                return shell.capture_event();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                shell.capture_event();
                if cursor.is_over(list) {
                    let y = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => *y,
                        mouse::ScrollDelta::Pixels { y, .. } => *y / ROW,
                    };
                    // 不到一列的也捲一列，不然觸控板慢慢滑會沒有反應。
                    open.scroll(if y > 0.0 { -(y.ceil() as isize) } else { -(y.floor() as isize) }, count);
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => {
                match key {
                    // 換到下一個元件：讓外面處理。
                    Key::Named(Named::Tab) => return toggle(self.state, None, self.on_toggle, shell),
                    Key::Named(Named::Escape) => {
                        shell.publish(Message::ListEscaped);
                        return self.close(None, shell);
                    }
                    Key::Named(Named::Enter | Named::Space) => return self.close(open.highlight, shell),
                    Key::Named(named) => {
                        if let Some(index) = open.moved_to(*named, count) {
                            open.go(index, count);
                        }
                    }
                    _ => {}
                }
                shell.capture_event();
            }
            _ => {}
        }
        if self.state.open != Some(open) {
            self.state.open = Some(open);
            changed(shell);
        }
    }

    fn mouse_interaction(&self, layout: Layout<'_>, cursor: mouse::Cursor, _: &Renderer) -> mouse::Interaction {
        match self.row_at(layout.bounds(), cursor) {
            Some(_) => mouse::Interaction::Pointer,
            None => mouse::Interaction::default(),
        }
    }

    fn draw(&self, renderer: &mut Renderer, theme: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor) {
        use renderer::Renderer as _;
        use text::Renderer as _;
        let list = layout.bounds();
        let open = self.open();
        let style = theme::pick_list_menu(theme);
        let quad = renderer::Quad { bounds: list, border: style.border, shadow: style.shadow, ..Default::default() };
        renderer.fill_quad(quad, style.background);
        let rows = (open.top..self.labels.len()).take(open.shown);
        for index in rows {
            let bounds = self.row_bounds(list, index);
            if open.highlight == Some(index) {
                let bounds = Rectangle { x: bounds.x + 1.0, width: bounds.width - 2.0, ..bounds };
                renderer.fill_quad(renderer::Quad { bounds, ..Default::default() }, style.selected_background);
            }
            let font = if self.selected == Some(index) { theme::FONT_UI_MEDIUM } else { theme::FONT_UI };
            let content = text::Text {
                content: self.labels[index].clone(),
                bounds: Size::new(f32::INFINITY, ROW),
                size: TEXT.into(),
                line_height: text::LineHeight::default(),
                font,
                align_x: text::Alignment::Default,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::None,
            };
            let at = Point::new(bounds.x + size::SPACE_2, bounds.center_y());
            renderer.fill_text(content, at, style.text_color, bounds);
        }
        // 還有看不到的：捲軸。
        if open.shown < self.labels.len() {
            let (count, track) = (self.labels.len() as f32, list.height - PADDING * 2.0);
            let bounds = Rectangle {
                x: list.x + list.width - size::SPACE_1 - 2.0,
                y: list.y + PADDING + track * open.top as f32 / count,
                width: size::SPACE_1,
                height: track * open.shown as f32 / count,
            };
            let border = Border { radius: theme::radius(size::SPACE_1 / 2.0), ..Border::default() };
            let color = Color { a: 0.6, ..style.text_color };
            renderer.fill_quad(renderer::Quad { bounds, border, ..Default::default() }, Background::Color(color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_when_closed() {
        let act = |named, in_list| on_key(&Key::Named(named), Modifiers::empty(), in_list);
        assert_eq!(act(Named::ArrowDown, false), Some(Act::Next));
        assert_eq!(act(Named::ArrowDown, true), None, "上下鍵換列");
        assert_eq!(act(Named::ArrowLeft, true), Some(Act::Previous));
        assert_eq!(act(Named::Space, true), Some(Act::Open));
        assert_eq!(act(Named::Enter, false), None, "Enter 是對話框的預設按鈕");
        assert_eq!(on_key(&Key::Named(Named::ArrowDown), Modifiers::ALT, true), Some(Act::Open));
        assert_eq!(on_key(&Key::Named(Named::ArrowDown), Modifiers::COMMAND, false), None, "快捷鍵不算");
    }

    #[test]
    fn moving_keeps_the_highlight_in_view() {
        let mut open = Open { highlight: Some(1), top: 0, shown: 3 };
        let mut press = |key| {
            open.go(open.moved_to(key, 10).unwrap(), 10);
            (open.highlight.unwrap(), open.top)
        };
        assert_eq!(press(Named::ArrowDown), (2, 0));
        assert_eq!(press(Named::ArrowDown), (3, 1));
        assert_eq!(press(Named::PageDown), (6, 4));
        assert_eq!(press(Named::End), (9, 7));
        assert_eq!(press(Named::ArrowDown), (9, 7), "到底了");
        assert_eq!(press(Named::Home), (0, 0));
        assert_eq!(press(Named::ArrowUp), (0, 0));
        open.scroll(100, 10);
        assert_eq!(open.top, 7);
    }

    #[test]
    fn the_list_goes_where_it_fits() {
        let window = Size::new(400.0, 300.0);
        let face = |y| Rectangle { x: 350.0, y, width: 40.0, height: 30.0 };
        let (list, shown) = place(face(10.0), 100.0, 4, window);
        assert_eq!((list.x, list.y, list.width, shown), (300.0, 40.0, 100.0, 4), "不超出視窗右邊");
        let (list, shown) = place(face(250.0), 100.0, 4, window);
        assert_eq!((list.y + list.height, shown), (250.0, 4), "放上面");
        let (list, shown) = place(face(135.0), 100.0, 50, window);
        assert!(shown < 50 && list.y >= 0.0 && list.y + list.height <= 300.0, "{list:?}");
    }
}
