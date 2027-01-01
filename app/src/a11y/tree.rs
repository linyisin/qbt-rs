// qbt-rs — 從 iced 的元件樹產生無障礙樹
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 元件用 `Info` 說明自己是什麼（`operation.custom()`），接著走進去的文字就是它的名稱；沒有說明的文字自成一項。

use std::hash::{DefaultHasher, Hash, Hasher};

use accesskit::{Action, Affine, Node, NodeId, Role, Toggled, TreeId, TreeInfo, TreeUpdate};
use iced::advanced::widget::operation::{Focusable, Outcome, Scrollable, TextInput};
use iced::advanced::widget::Operation;
use iced::widget::Id;
use iced::{Rectangle, Vector};

use crate::app::DIALOG;
use crate::ui::focusable::GROUP;

/// 一個元件是什麼。
#[derive(Clone, Debug)]
pub struct Info {
    pub role: Role,
    /// 沒有就用裡面的文字。
    pub name: Option<String>,
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
    pub disabled: bool,
    /// 列表裡鍵盤游標所在的那一項（不是 iced 的焦點）。
    pub current: bool,
    /// 第幾個／全部幾個，只畫出一部分的列表要說明。
    pub position: Option<(usize, usize)>,
    /// 換了順序也還是同一項的識別。
    pub key: Option<u64>,
    /// 走訪時填入：螢幕閱讀器要求按下它。
    pub press: bool,
}

impl Info {
    pub fn new(role: Role) -> Self {
        Info {
            role,
            name: None,
            value: None,
            checked: None,
            selected: None,
            disabled: false,
            current: false,
            position: None,
            key: None,
            press: false,
        }
    }
}

pub fn key(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// 螢幕閱讀器要求操作的元件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub node: u64,
    /// 按下；不然是移動焦點過去。
    pub press: bool,
}

struct Item {
    id: u64,
    node: Node,
    /// 名稱由裡面的文字組成。
    named_by_text: bool,
    texts: Vec<String>,
    children: Vec<usize>,
}

/// 走到哪裡：在哪一項裡面、捲動了多少、看得到的範圍。
#[derive(Clone, Copy)]
struct Place {
    item: usize,
    moved: Vector,
    clip: Option<Rectangle>,
}

pub struct Collect {
    items: Vec<Item>,
    here: Place,
    inside: Place,
    focus: Option<usize>,
    current: Option<usize>,
    target: Option<Target>,
    scale: f32,
}

const ROOT: u64 = 1;

impl Collect {
    pub fn new(title: String, scale: f32, target: Option<Target>) -> Self {
        let mut node = Node::new(Role::Window);
        node.set_label(title);
        node.set_language("zh-TW");
        let root = Item { id: ROOT, node, named_by_text: false, texts: Vec::new(), children: Vec::new() };
        let place = Place { item: 0, moved: Vector::ZERO, clip: None };
        Collect { items: vec![root], here: place, inside: place, focus: None, current: None, target, scale }
    }

    fn add(&mut self, mut node: Node, key: Option<u64>, bounds: Rectangle) -> usize {
        let parent = self.here.item;
        let count = self.items[parent].children.len();
        let mut hasher = DefaultHasher::new();
        (self.items[parent].id, node.role() as u8, key.unwrap_or(count as u64), key.is_some()).hash(&mut hasher);
        // 0 和 1 留著不用。
        let id = hasher.finish().max(2);
        let bounds = bounds - self.here.moved;
        node.set_bounds(accesskit::Rect {
            x0: bounds.x.into(),
            y0: bounds.y.into(),
            x1: (bounds.x + bounds.width).into(),
            y1: (bounds.y + bounds.height).into(),
        });
        let index = self.items.len();
        self.items.push(Item { id, node, named_by_text: false, texts: Vec::new(), children: Vec::new() });
        self.items[parent].children.push(index);
        index
    }

    /// 捲到看不到的地方。
    fn hidden(&self, bounds: Rectangle) -> bool {
        self.here.clip.is_some_and(|clip| !clip.intersects(&(bounds - self.here.moved)))
    }
}

impl Operation<TreeUpdate> for Collect {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<TreeUpdate>)) {
        let outside = self.here;
        self.here = self.inside;
        operate(self);
        self.here = outside;
        self.inside = outside;
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.inside = self.here;
        let role = match id {
            Some(id) if *id == DIALOG => Role::Dialog,
            Some(id) if *id == GROUP => Role::Group,
            _ => return,
        };
        let mut node = Node::new(role);
        if role == Role::Dialog {
            node.set_modal();
        }
        self.inside.item = self.add(node, None, bounds);
    }

    fn scrollable(&mut self, _: Option<&Id>, bounds: Rectangle, _: Rectangle, by: Vector, _: &mut dyn Scrollable) {
        let shown = bounds - self.here.moved;
        let clip = self.here.clip.map_or(Some(shown), |clip| clip.intersection(&shown)).unwrap_or(shown);
        self.inside = Place { item: self.here.item, moved: self.here.moved + by, clip: Some(clip) };
    }

    fn custom(&mut self, _: Option<&Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        let Some(info) = state.downcast_mut::<Info>() else { return };
        let mut node = Node::new(info.role);
        if let Some(name) = &info.name {
            node.set_label(name.clone());
        }
        if let Some(value) = &info.value {
            node.set_value(value.clone());
        }
        if let Some(checked) = info.checked {
            node.set_toggled(Toggled::from(checked));
        }
        if let Some(selected) = info.selected {
            node.set_selected(selected);
        }
        if let Some((index, total)) = info.position {
            node.set_position_in_set(index + 1);
            node.set_size_of_set(total);
        }
        if info.disabled {
            node.set_disabled();
        } else {
            node.add_action(Action::Click);
            node.add_action(Action::Focus);
        }
        let index = self.add(node, info.key, bounds);
        self.items[index].named_by_text = info.name.is_none();
        if info.current {
            self.current = Some(index);
        }
        info.press = self.target.is_some_and(|t| t.press && t.node == self.items[index].id);
        self.inside = Place { item: index, ..self.here };
    }

    fn text_input(&mut self, _: Option<&Id>, bounds: Rectangle, state: &mut dyn TextInput) {
        let mut node = Node::new(Role::TextInput);
        node.set_value(state.text());
        node.add_action(Action::Focus);
        // 接著由 `focusable` 報告有沒有焦點。
        self.inside = Place { item: self.add(node, None, bounds), ..self.here };
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        let index = self.inside.item;
        if let Some(target) = self.target.filter(|t| !t.press) {
            if self.items[index].id == target.node {
                state.focus();
            } else {
                state.unfocus();
            }
        }
        if state.is_focused() {
            self.focus = Some(index);
        }
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.items[self.here.item].named_by_text {
            self.items[self.here.item].texts.push(text.to_owned());
        } else if !self.hidden(bounds) {
            let mut node = Node::new(Role::Label);
            node.set_value(text);
            self.add(node, None, bounds);
        }
    }

    fn finish(&self) -> Outcome<TreeUpdate> {
        let focus = self.focus.or(self.current).unwrap_or(0);
        let nodes = self.items.iter().enumerate().map(|(index, item)| {
            let mut node = item.node.clone();
            if !item.texts.is_empty() {
                node.set_label(item.texts.join(" "));
            }
            node.set_children(item.children.iter().map(|&c| NodeId(self.items[c].id)).collect::<Vec<_>>());
            if index == 0 {
                node.set_transform(Affine::scale(self.scale.into()));
            }
            (NodeId(item.id), node)
        });
        Outcome::Some(TreeUpdate {
            nodes: nodes.collect(),
            tree: Some(TreeInfo::new(NodeId(ROOT))),
            tree_id: TreeId::ROOT,
            focus: NodeId(self.items[focus].id),
        })
    }
}
