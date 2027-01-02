// qbt-rs — 從 iced 的元件樹產生無障礙樹
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 元件用 `Info` 說明自己是什麼（`operation.custom()`），接著走進去的文字就是它的名稱；沒有說明的文字自成一項。

use std::hash::{DefaultHasher, Hash, Hasher};

pub use accesskit::Role;
use accesskit::{Action, Affine, Live, Node, NodeId, Toggled, TreeId, TreeInfo, TreeUpdate};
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
    /// 下拉選單有沒有展開。
    pub expanded: Option<bool>,
    /// 展開的清單：屬於前面那個展開的下拉選單，焦點在它目前的那一項上。
    pub popup: bool,
    pub disabled: bool,
    /// 可以取得鍵盤焦點。
    pub focusable: bool,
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
            expanded: None,
            popup: false,
            disabled: false,
            focusable: false,
            current: false,
            position: None,
            key: None,
            press: false,
        }
    }

    /// 清單的一列；`current` 是鍵盤游標所在。
    pub fn row(selected: bool, current: bool) -> Self {
        Info { selected: Some(selected), current, ..Info::new(Role::ListBoxOption) }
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
    /// 裡面的文字是它的名稱，不自成一項。
    takes_text: bool,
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
    dialog: Option<usize>,
    /// 展開的下拉選單，與它的清單裡目前的那一項。
    expanded: Option<usize>,
    in_popup: bool,
    popup_current: Option<usize>,
    /// 前面緊接著的文字：沒有名稱的輸入框與選單用它當名稱（欄位名稱都在欄位前面）。
    before: Option<String>,
    target: Option<Target>,
    scale: f32,
}

const ROOT: u64 = 1;

impl Collect {
    pub fn new(title: String, scale: f32, target: Option<Target>) -> Self {
        let mut node = Node::new(Role::Window);
        node.set_label(title);
        node.set_language("zh-TW");
        let root = Item { id: ROOT, node, takes_text: false, texts: Vec::new(), children: Vec::new() };
        let place = Place { item: 0, moved: Vector::ZERO, clip: None };
        Collect {
            items: vec![root],
            here: place,
            inside: place,
            focus: None,
            current: None,
            dialog: None,
            expanded: None,
            in_popup: false,
            popup_current: None,
            before: None,
            target,
            scale,
        }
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
        self.items.push(Item { id, node, takes_text: false, texts: Vec::new(), children: Vec::new() });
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
        if role == Role::Dialog {
            self.dialog = Some(self.inside.item);
        }
    }

    fn scrollable(&mut self, _: Option<&Id>, bounds: Rectangle, _: Rectangle, by: Vector, _: &mut dyn Scrollable) {
        let shown = bounds - self.here.moved;
        let clip = self.here.clip.map_or(Some(shown), |clip| clip.intersection(&shown)).unwrap_or(shown);
        self.inside = Place { item: self.here.item, moved: self.here.moved + by, clip: Some(clip) };
    }

    fn custom(&mut self, _: Option<&Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        let Some(info) = state.downcast_mut::<Info>() else { return };
        // 只是替裡面的輸入框取名稱（`focusable::named`）。
        if info.role == Role::GenericContainer {
            self.before = info.name.clone();
            self.inside = self.here;
            return;
        }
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
        if let Some(expanded) = info.expanded {
            node.set_expanded(expanded);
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
            // 只有容器或訊息的不能按。
            if !matches!(
                info.role,
                Role::ListBox | Role::Menu | Role::Alert | Role::Status | Role::Image | Role::MultilineTextInput
            ) {
                node.add_action(Action::Click);
            }
            if info.focusable {
                node.add_action(Action::Focus);
            }
        }
        if matches!(info.role, Role::ComboBox | Role::MultilineTextInput) && info.name.is_none() {
            if let Some(name) = self.before.clone() {
                node.set_label(name);
            }
        }
        if info.role == Role::Alert {
            node.set_live(Live::Assertive);
        }
        if !matches!(info.role, Role::CheckBox | Role::ComboBox) {
            self.before = None;
        }
        if info.popup {
            self.in_popup = true;
            self.here.item = self.expanded.unwrap_or(self.here.item);
        }
        let index = self.add(node, info.key, bounds);
        self.items[index].takes_text = !matches!(info.role, Role::ListBox | Role::Menu);
        if info.expanded == Some(true) {
            self.expanded = Some(index);
        }
        if info.current && self.in_popup {
            self.popup_current = Some(index);
        } else if info.current {
            self.current = Some(index);
        }
        info.press = self.target.is_some_and(|t| t.press && t.node == self.items[index].id);
        self.inside = Place { item: index, ..self.here };
    }

    fn text_input(&mut self, _: Option<&Id>, bounds: Rectangle, state: &mut dyn TextInput) {
        let mut node = Node::new(Role::TextInput);
        node.set_value(state.text());
        if let Some(name) = self.before.clone() {
            node.set_label(name);
        }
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
        self.before = Some(text.to_owned());
        // 對話框的第一段文字是標題。
        if let Some(dialog) = self.dialog.filter(|&d| self.items[d].node.label().is_none()) {
            self.items[dialog].node.set_label(text);
        }
        if self.items[self.here.item].takes_text {
            self.items[self.here.item].texts.push(text.to_owned());
        } else if !self.hidden(bounds) {
            let mut node = Node::new(Role::Label);
            node.set_value(text);
            self.add(node, None, bounds);
        }
    }

    fn finish(&self) -> Outcome<TreeUpdate> {
        let focus = self
            .popup_current
            .or(self.focus)
            .or(if self.dialog.is_some() { self.dialog } else { self.current })
            .unwrap_or(0);
        let nodes = self.items.iter().enumerate().map(|(index, item)| {
            let mut node = item.node.clone();
            if !item.texts.is_empty() && node.label().is_none() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Field(bool);

    impl Focusable for Field {
        fn is_focused(&self) -> bool {
            self.0
        }
        fn focus(&mut self) {
            self.0 = true;
        }
        fn unfocus(&mut self) {
            self.0 = false;
        }
    }

    const AREA: Rectangle = Rectangle { x: 0.0, y: 0.0, width: 10.0, height: 10.0 };

    fn item(tree: &mut dyn Operation<TreeUpdate>, info: &mut Info, text: &str) {
        tree.custom(None, AREA, info);
        tree.traverse(&mut |tree| tree.text(None, AREA, text));
    }

    fn named(update: &TreeUpdate, name: &str) -> (NodeId, Node) {
        update.nodes.iter().find(|(_, n)| n.label() == Some(name)).unwrap_or_else(|| panic!("沒有「{name}」")).clone()
    }

    fn finish(tree: &Collect) -> TreeUpdate {
        let Outcome::Some(update) = tree.finish() else { panic!() };
        update
    }

    #[test]
    fn names_come_from_the_text_inside_unless_given() {
        let mut tree = Collect::new("視窗".into(), 1.0, None);
        item(&mut tree, &mut Info::new(Role::Button), "確定");
        item(&mut tree, &mut Info { name: Some("完整名稱".into()), ..Info::row(true, true) }, "被截斷…");
        tree.text(None, AREA, "說明");
        let update = finish(&tree);
        assert_eq!(named(&update, "確定").1.role(), Role::Button);
        assert_eq!(update.focus, named(&update, "完整名稱").0, "鍵盤游標所在的列");
        assert_eq!(update.nodes[0].1.children().len(), 3);
        assert!(update.nodes.iter().all(|(_, n)| n.value() != Some("被截斷…")));
    }

    #[test]
    fn an_open_dialog_is_read_first() {
        let mut tree = Collect::new("視窗".into(), 1.0, None);
        item(&mut tree, &mut Info::row(true, true), "列");
        tree.container(Some(&DIALOG), AREA);
        tree.traverse(&mut |tree| tree.text(None, AREA, "設定"));
        let update = finish(&tree);
        assert_eq!(update.focus, named(&update, "設定").0);
        assert_eq!(named(&update, "設定").1.role(), Role::Dialog);
    }

    /// 展開的清單畫在最上層，但是屬於下拉選單，而且螢幕閱讀器要讀的是裡面的那一項。
    #[test]
    fn an_open_list_belongs_to_its_dropdown() {
        let mut tree = Collect::new("視窗".into(), 1.0, None);
        let mut face = Info { expanded: Some(true), ..Info::new(Role::ComboBox) };
        tree.text(None, AREA, "分類");
        tree.custom(None, AREA, &mut face);
        tree.focusable(None, AREA, &mut Field(true));
        tree.traverse(&mut |_| {});
        tree.custom(None, AREA, &mut Info { popup: true, ..Info::new(Role::ListBox) });
        tree.traverse(&mut |tree| {
            item(tree, &mut Info::row(true, false), "全部");
            item(tree, &mut Info::row(false, true), "影片");
        });
        let update = finish(&tree);
        let (face, node) = named(&update, "分類");
        assert_eq!((node.role(), node.is_expanded()), (Role::ComboBox, Some(true)));
        let (list, _) = update.nodes.iter().find(|(_, n)| n.role() == Role::ListBox).unwrap();
        assert_eq!(node.children(), [*list]);
        assert_ne!(update.focus, face);
        assert_eq!(update.focus, named(&update, "影片").0);
    }

    #[test]
    fn a_row_keeps_its_id_when_the_order_changes() {
        let ids = |order: [u64; 2]| {
            let mut tree = Collect::new("視窗".into(), 1.0, None);
            for key in order {
                item(&mut tree, &mut Info { key: Some(key), ..Info::row(false, false) }, &key.to_string());
            }
            let update = finish(&tree);
            (named(&update, "7").0, named(&update, "8").0)
        };
        assert_eq!(ids([7, 8]), ids([8, 7]));
    }

    #[test]
    fn a_multi_line_field_is_named_by_its_caption_and_takes_the_focus() {
        let mut tree = Collect::new("視窗".into(), 1.0, None);
        tree.text(None, AREA, "Tracker 網址");
        let info = Info { value: Some("udp://a".into()), focusable: true, ..Info::new(Role::MultilineTextInput) };
        tree.custom(None, AREA, &mut { info });
        // iced 的 text_editor 只報告焦點。
        tree.traverse(&mut |tree| tree.focusable(None, AREA, &mut Field(true)));
        let update = finish(&tree);
        let (id, node) = named(&update, "Tracker 網址");
        assert_eq!((update.focus, node.value()), (id, Some("udp://a")));
        assert!(node.supports_action(Action::Focus) && !node.supports_action(Action::Click));
    }

    #[test]
    fn requests_reach_the_right_control() {
        let build = |target| {
            let mut tree = Collect::new("視窗".into(), 1.0, target);
            let (mut infos, mut fields) =
                ([Info::new(Role::Button), Info::new(Role::Button)], [Field(true), Field(false)]);
            for (i, text) in ["甲", "乙"].into_iter().enumerate() {
                tree.custom(None, AREA, &mut infos[i]);
                tree.focusable(None, AREA, &mut fields[i]);
                tree.traverse(&mut |tree| tree.text(None, AREA, text));
            }
            (finish(&tree), infos.map(|i| i.press), fields.map(|f| f.0))
        };
        let (update, pressed, _) = build(None);
        assert_eq!(pressed, [false, false]);
        let node = named(&update, "乙").0 .0;
        assert_eq!(build(Some(Target { node, press: true })).1, [false, true]);
        let (update, pressed, focused) = build(Some(Target { node, press: false }));
        assert_eq!((pressed, focused), ([false, false], [false, true]));
        assert_eq!(update.focus.0, node);
    }
}
