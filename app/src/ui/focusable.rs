// qbt-rs — 讓按鈕、核取方塊可以用鍵盤操作
// SPDX-License-Identifier: GPL-3.0-or-later
//
// iced 0.14 只有輸入框能取得鍵盤焦點。這裡用一個元件包住其他的：取得焦點時畫 2px 的 accent 框，按下對應的鍵
// 就替使用者「點一下」，原本的元件不用改。焦點怎麼移動在 app/focus.rs。
//
//   按鈕：Enter 或空白鍵。核取方塊：空白鍵（Enter 留給對話框的預設按鈕）。
//   下拉選單見 choice.rs。
//
// 一組相關的元件（工具列、分頁、選項）用 `group()` 包起來：Tab 只停一次，組內用方向鍵移動。

use iced::advanced::widget::{operation, tree, Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::keyboard::{self, key::Named, Key, Modifiers};
use iced::widget::{container, text_editor, Id};
use iced::{window, Background, Border, Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

use accesskit::Role;

use crate::a11y::tree::Info;
use crate::app::Message;
use crate::theme::{self, size, Tokens};

/// `group()` 的容器都用這個編號，`SELECTED` 是組內目前選的那一個（Tab 進入時停在它上面）。
pub const GROUP: Id = Id::new("focus-group");
pub const SELECTED: Id = Id::new("focus-selected");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Button,
    Check,
}

impl Kind {
    /// 按這個鍵就是按下它。
    fn is_pressed_by(self, key: &Key, modifiers: Modifiers) -> bool {
        if modifiers.command() || modifiers.alt() || modifiers.control() {
            return false;
        }
        matches!(
            (self, key),
            (Kind::Button, Key::Named(Named::Enter | Named::Space)) | (Kind::Check, Key::Named(Named::Space))
        )
    }
}

/// 使用者用滑鼠點一下時，元件收到的事件。
const CLICK: [Event; 2] = [
    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
];

#[derive(Default)]
struct State {
    focused: bool,
    /// 螢幕閱讀器要求按下。
    pressed: bool,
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

pub struct Focusable<'a> {
    content: Element<'a, Message>,
    kind: Kind,
    /// Tab 會停在這裡。
    tab_stop: bool,
    selected: bool,
    inside: bool,
    /// 給螢幕閱讀器的說明。
    info: Info,
}

pub fn focusable<'a>(content: impl Into<Element<'a, Message>>, kind: Kind) -> Focusable<'a> {
    let info = Info::new(match kind {
        Kind::Button => Role::Button,
        Kind::Check => Role::CheckBox,
    });
    let info = Info { focusable: true, ..info };
    Focusable { content: content.into(), kind, tab_stop: true, selected: false, inside: false, info }
}

/// 只給螢幕閱讀器說明，不是 Tab 停留的位置：清單的列、選單的項目、訊息。
pub fn described<'a>(content: impl Into<Element<'a, Message>>, info: Info) -> Focusable<'a> {
    Focusable { content: content.into(), kind: Kind::Button, tab_stop: false, selected: false, inside: false, info }
}

impl Focusable<'_> {
    /// 停用的元件不停留。
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.info.disabled = !enabled;
        self
    }

    /// 組內目前選的。
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self.info.selected = Some(selected);
        self
    }

    /// 給螢幕閱讀器的名稱；沒有就用裡面的文字。純圖示的按鈕一定要有。
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.info.name = Some(name.into());
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.info.checked = Some(checked);
        self
    }

    /// 分頁列上的分頁。
    pub fn tab(mut self) -> Self {
        self.info.role = Role::Tab;
        self
    }

    /// 有鍵盤焦點的區塊裡，螢幕閱讀器要讀的是這一項。
    pub fn current(mut self, current: bool) -> Self {
        self.info.current = current;
        self
    }

    /// 幾個選一個的按鈕。
    pub fn radio(mut self, checked: bool) -> Self {
        self.info.role = Role::RadioButton;
        self.info.checked = Some(checked);
        self
    }

    /// 焦點框畫在裡面：緊貼著別的元件、外面沒有位置的。
    pub fn ring_inside(mut self) -> Self {
        self.inside = true;
        self
    }
}

impl Widget<Message, Theme, Renderer> for Focusable<'_> {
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
        let state = tree.state.downcast_mut::<State>();
        operation.custom(None, layout.bounds(), &mut self.info);
        state.pressed |= std::mem::take(&mut self.info.press);
        // 按下之後才停用的（例如「停止」）留著焦點，不然方向鍵不知道從哪裡繼續。
        if self.tab_stop && (!self.info.disabled || state.focused) {
            operation.focusable(self.selected.then_some(&SELECTED), layout.bounds(), state);
        }
        operation.traverse(&mut |operation| {
            self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
        });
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
        let focused = state.focused;
        let mut click = std::mem::take(&mut state.pressed);
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, repeat, .. })
                if focused && !shell.is_event_captured() =>
            {
                if self.kind.is_pressed_by(key, *modifiers) {
                    shell.capture_event();
                    // 按著不放只按一次。
                    click |= !*repeat;
                }
            }
            // 改用滑鼠了。
            Event::Mouse(mouse::Event::ButtonPressed(_)) if focused => {
                state.focused = false;
                shell.request_redraw();
            }
            _ => {}
        }
        if click {
            // 就像滑鼠在元件的正中央。每個事件用自己的 Shell：前一個「已經處理」的標記會讓元件不理下一個。
            let cursor = mouse::Cursor::Available(layout.bounds().center());
            for event in CLICK {
                let mut messages = Vec::new();
                let mut own = Shell::new(&mut messages);
                let (content, tree) = (self.content.as_widget_mut(), &mut tree.children[0]);
                content.update(tree, &event, layout, cursor, renderer, clipboard, &mut own, viewport);
                shell.merge(own, std::convert::identity);
            }
            return;
        }
        // 鍵盤停留時當成滑鼠在上面，純圖示按鈕的說明才會出現（WCAG 1.4.13）。按下與滾輪除外，不然在別的地方
        // 點一下也會按到這裡。
        let hover = tree.state.downcast_ref::<State>().focused
            && matches!(
                event,
                Event::Window(window::Event::RedrawRequested(_)) | Event::Mouse(mouse::Event::CursorMoved { .. })
            );
        let cursor = if hover { mouse::Cursor::Available(layout.bounds().center()) } else { cursor };
        let content = self.content.as_widget_mut();
        content.update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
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
        if tree.state.downcast_ref::<State>().focused {
            draw_ring(renderer, theme, layout.bounds(), self.inside);
        }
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

impl<'a> From<Focusable<'a>> for Element<'a, Message> {
    fn from(widget: Focusable<'a>) -> Self {
        Element::new(widget)
    }
}

/// 焦點框。
pub(super) fn draw_ring(renderer: &mut Renderer, theme: &Theme, bounds: Rectangle, inside: bool) {
    // 外面的框留 1px 的空隙：主要按鈕的底色和框是同一個顏色，貼在一起看不出來。
    let bounds = if inside { bounds } else { bounds.expand(size::FOCUS_RING + 1.0) };
    let border = Border {
        color: Tokens::of(theme).accent,
        width: size::FOCUS_RING,
        radius: theme::radius(size::RADIUS_CONTROL),
    };
    let quad = renderer::Quad { bounds, border, ..renderer::Quad::default() };
    renderer::Renderer::fill_quad(renderer, quad, Background::Color(Color::TRANSPARENT));
}

/// 替裡面的輸入框取名稱，給螢幕閱讀器。前面有欄位名稱的不用。
pub fn named<'a>(name: &str, content: impl Into<Element<'a, Message>>) -> Focusable<'a> {
    described(content, Info::new(Role::GenericContainer)).name(name)
}

/// 多行輸入框：iced 的 `text_editor` 不會說自己是輸入框，也不會說內容。
pub fn multiline<'a>(content: &text_editor::Content, editor: impl Into<Element<'a, Message>>) -> Focusable<'a> {
    // 內容很長時（封鎖的 IP 清單）不全部交出去；沒有螢幕閱讀器時不用準備。
    let value = crate::a11y::is_active().then(|| content.text().chars().take(2000).collect());
    described(editor, Info { value, focusable: true, ..Info::new(Role::MultilineTextInput) })
}

/// 一組相關的元件：Tab 只停一次，組內用方向鍵移動。
pub fn group<'a>(content: impl Into<Element<'a, Message>>) -> container::Container<'a, Message> {
    container(content).id(GROUP)
}

/// 主畫面。上面蓋著選單或對話框時（`covered`）不收鍵盤，不然底下有焦點的按鈕會先收走 Enter。
/// `on_press`：按下滑鼠時通知一聲。
pub fn shield<'a>(content: impl Into<Element<'a, Message>>, covered: bool, on_press: Option<Message>) -> Shield<'a> {
    Shield { content: content.into(), covered, on_press }
}

pub struct Shield<'a> {
    content: Element<'a, Message>,
    covered: bool,
    on_press: Option<Message>,
}

impl Widget<Message, Theme, Renderer> for Shield<'_> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.content.as_widget_mut().operate(tree, layout, renderer, operation);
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
        if let (Event::Mouse(mouse::Event::ButtonPressed(_)), Some(message)) = (event, &self.on_press) {
            shell.publish(message.clone());
        }
        // 修飾鍵還是要知道，不然關掉對話框之後會以為 Ctrl 還按著。
        let typing = matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed { .. } | keyboard::Event::KeyReleased { .. })
                | Event::InputMethod(_)
        );
        if !(self.covered && typing) {
            let content = self.content.as_widget_mut();
            content.update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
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
        self.content.as_widget().mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        self.content.as_widget().draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a> From<Shield<'a>> for Element<'a, Message> {
    fn from(widget: Shield<'a>) -> Self {
        Element::new(widget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_for_each_kind() {
        let pressed = |kind: Kind, named| kind.is_pressed_by(&Key::Named(named), Modifiers::empty());
        assert!(pressed(Kind::Button, Named::Enter) && pressed(Kind::Button, Named::Space));
        assert!(pressed(Kind::Check, Named::Space));
        assert!(!pressed(Kind::Check, Named::Enter), "Enter 是對話框的預設按鈕");
        assert!(!Kind::Button.is_pressed_by(&Key::Named(Named::Enter), Modifiers::COMMAND), "快捷鍵不算");
    }
}
