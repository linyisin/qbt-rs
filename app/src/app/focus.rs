// qbt-rs — 鍵盤焦點怎麼移動
// SPDX-License-Identifier: GPL-3.0-or-later
//
// iced 只有「下一個、上一個」，而且會走到對話框後面的主畫面。這裡自己走一遍元件樹：
//   - Tab、Shift+Tab：照畫面順序，到底就從頭開始；一組（`focusable::GROUP`）只停一次，停在組內目前選的。
//     對話框開著時只在對話框裡。
//   - 方向鍵、Home、End：在同一組裡移動。
//   - 新的位置在捲動區外面時捲過去（WCAG 2.4.11）。
//   - 開啟對話框時記住主畫面的焦點，關閉後放回去。

use iced::advanced::widget::operation::{self, Focusable, Outcome, Scrollable};
use iced::advanced::widget::{operate, Operation};
use iced::keyboard::key::Named;
use iced::widget::{scrollable::AbsoluteOffset, Id};
use iced::{Rectangle, Task, Vector};

use super::{App, FocusArea, Message, TABLE_BODY_ID, TABLE_HEADER_ID};
use crate::theme::size;
use crate::ui::focusable::{GROUP, SELECTED};

/// 對話框的容器。
pub const DIALOG: Id = Id::new("dialog");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Next,
    Previous,
    /// 同一組裡的。
    NextInGroup,
    PreviousInGroup,
    FirstInGroup,
    LastInGroup,
}

/// 主畫面上有焦點的是第幾個、總共幾個。數量變了就是畫面變了，不放回去。
pub type Saved = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Item {
    bounds: Rectangle,
    group: Option<usize>,
    selected: bool,
    focused: bool,
    in_dialog: bool,
    scroll: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
struct Scroll {
    /// 外面那一層捲動區。
    outer: Option<usize>,
    header: bool,
    bounds: Rectangle,
    content: Rectangle,
    translation: Vector,
}

/// 走到元件樹的哪裡。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Place {
    in_dialog: bool,
    group: Option<usize>,
    scroll: Option<usize>,
}

/// 記錄所在的位置。元件先報告自己是什麼，接著才走進去。
#[derive(Debug, Default)]
struct Path {
    here: Place,
    inside: Place,
    groups: usize,
    scrolls: usize,
}

impl Path {
    fn container(&mut self, id: Option<&Id>) {
        self.inside = self.here;
        if id == Some(&DIALOG) {
            self.inside.in_dialog = true;
        } else if id == Some(&GROUP) {
            self.inside.group = Some(self.groups);
            self.groups += 1;
        }
    }

    fn scrollable(&mut self) -> usize {
        self.inside = Place { scroll: Some(self.scrolls), ..self.here };
        self.scrolls += 1;
        self.scrolls - 1
    }
}

/// 走進去，出來時回到原本的位置。
macro_rules! walk {
    ($path:ident, $output:ty) => {
        fn container(&mut self, id: Option<&Id>, _bounds: Rectangle) {
            self.$path.container(id);
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<$output>)) {
            let outside = self.$path.here;
            self.$path.here = self.$path.inside;
            operate(self);
            self.$path.here = outside;
            self.$path.inside = outside;
        }
    };
}

/// 移動的結果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Moved {
    #[default]
    Done,
    /// 有焦點的元件不屬於任何一組。
    NotInGroup,
    /// 沒有元件有焦點（例如按下的按鈕已經不見了）。
    NoFocus,
}

/// 要做的事：第幾個取得焦點（`None` 是都沒有）、哪些捲動區捲到哪裡。
#[derive(Clone, Debug, Default, PartialEq)]
struct Plan {
    target: Option<usize>,
    scrolls: Vec<(usize, AbsoluteOffset<Option<f32>>)>,
    /// torrent 列表的表頭捲到這裡，下面的列要一起捲。
    table_x: Option<f32>,
    /// `Done` 以外的什麼都不改。
    result: Moved,
}

#[derive(Debug)]
struct Look {
    path: Path,
    step: Step,
    only_dialog: bool,
    items: Vec<Item>,
    scrolls: Vec<Scroll>,
}

impl Operation<Plan> for Look {
    walk!(path, Plan);

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        let outer = self.path.here.scroll;
        self.path.scrollable();
        let header = id == Some(&Id::new(TABLE_HEADER_ID));
        self.scrolls.push(Scroll { outer, header, bounds, content, translation });
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        let Place { in_dialog, group, scroll } = self.path.here;
        let (selected, focused) = (id == Some(&SELECTED), state.is_focused());
        self.items.push(Item { bounds, group, selected, focused, in_dialog, scroll });
    }

    fn finish(&self) -> Outcome<Plan> {
        let Some(target) = find(&self.items, self.step, self.only_dialog) else {
            let focused = self.items.iter().any(|i| i.focused && (i.in_dialog || !self.only_dialog));
            let result = if focused { Moved::NotInGroup } else { Moved::NoFocus };
            return Outcome::Some(Plan { result, ..Plan::default() });
        };
        let item = self.items[target];
        let scrolls = scrolls_to_show(item.bounds, item.scroll, &self.scrolls);
        let table_x = scrolls.iter().find(|(i, _)| self.scrolls[*i].header).and_then(|(_, to)| to.x);
        Outcome::Some(Plan { target: Some(target), scrolls, table_x, result: Moved::Done })
    }
}

/// 下一個取得焦點的是第幾個。
fn find(items: &[Item], step: Step, only_dialog: bool) -> Option<usize> {
    let allowed = |i: &usize| items[*i].in_dialog || !only_dialog;
    let now = (0..items.len()).filter(allowed).find(|&i| items[i].focused);
    if matches!(step, Step::Next | Step::Previous) {
        // 每一組只留一個：選的那個，沒有就是第一個。
        let mut stops: Vec<usize> = Vec::new();
        for i in (0..items.len()).filter(allowed) {
            let same_group = |s: &usize| items[i].group.is_some() && items[*s].group == items[i].group;
            match stops.iter().position(same_group) {
                Some(at) if items[i].selected && !items[stops[at]].selected => stops[at] = i,
                Some(_) => {}
                None => stops.push(i),
            }
        }
        let count = stops.len();
        let at = now.and_then(|n| {
            stops.iter().position(|&s| s == n || (items[n].group.is_some() && items[s].group == items[n].group))
        });
        let next = match (at, step) {
            (_, _) if count == 0 => return None,
            (None, Step::Next) => 0,
            (None, _) => count - 1,
            (Some(at), Step::Next) => (at + 1) % count,
            (Some(at), _) => (at + count - 1) % count,
        };
        return Some(stops[next]);
    }
    let now = now?;
    let group = items[now].group?;
    let members: Vec<usize> = (0..items.len()).filter(|&i| items[i].group == Some(group)).collect();
    let at = members.iter().position(|&i| i == now)?;
    let last = members.len() - 1;
    Some(
        members[match step {
            Step::NextInGroup => (at + 1).min(last),
            Step::PreviousInGroup => at.saturating_sub(1),
            Step::FirstInGroup => 0,
            _ => last,
        }],
    )
}

/// 要看得到整個元件（和焦點框）的話，每一層捲動區要捲到哪裡；已經看得到的不列出來。
fn scrolls_to_show(
    mut item: Rectangle,
    mut inside: Option<usize>,
    all: &[Scroll],
) -> Vec<(usize, AbsoluteOffset<Option<f32>>)> {
    let mut scrolls = Vec::new();
    while let Some(index) = inside {
        let Scroll { outer, bounds, content, translation, .. } = all[index];
        let x = offset_to_show(item.x - content.x, item.width, translation.x, bounds.width, content.width);
        let y = offset_to_show(item.y - content.y, item.height, translation.y, bounds.height, content.height);
        if x.is_some() || y.is_some() {
            scrolls.push((index, AbsoluteOffset { x, y }));
        }
        // 對外面那一層來說，元件在捲動之後的位置。
        item = item - Vector::new(x.unwrap_or(translation.x), y.unwrap_or(translation.y));
        inside = outer;
    }
    scrolls
}

/// 一個方向：元件的起點與長度、目前捲到哪裡、看得到的長度、內容的長度。
fn offset_to_show(start: f32, length: f32, shown: f32, view: f32, content: f32) -> Option<f32> {
    const MARGIN: f32 = size::SPACE_2;
    let first = start - MARGIN;
    let last = start + length + MARGIN - view;
    let to = if first < shown {
        first
    } else if last > shown {
        // 比看得到的範圍還大時，先看開頭。
        last.min(first)
    } else {
        return None;
    };
    let to = to.clamp(0.0, (content - view).max(0.0));
    ((to - shown).abs() > 0.5).then_some(to)
}

#[derive(Debug)]
struct Apply {
    path: Path,
    plan: Plan,
    seen: usize,
}

impl Operation<Moved> for Apply {
    walk!(path, Moved);

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        _bounds: Rectangle,
        _content: Rectangle,
        _translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        let index = self.path.scrollable();
        if let Some((_, to)) = self.plan.scrolls.iter().find(|(i, _)| *i == index) {
            state.scroll_to(*to);
        }
        if self.plan.table_x.is_some() && id == Some(&Id::new(TABLE_BODY_ID)) {
            state.scroll_to(AbsoluteOffset { x: self.plan.table_x, y: None });
        }
    }

    fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        if self.plan.result == Moved::Done {
            if self.plan.target == Some(self.seen) {
                state.focus();
            } else if state.is_focused() {
                state.unfocus();
            }
        }
        self.seen += 1;
    }

    fn finish(&self) -> Outcome<Moved> {
        Outcome::Some(self.plan.result)
    }
}

fn step(step: Step, only_dialog: bool) -> Task<Moved> {
    let look = Look { path: Path::default(), step, only_dialog, items: Vec::new(), scrolls: Vec::new() };
    operate(operation::then(look, |plan| Apply { path: Path::default(), plan, seen: 0 }))
}

/// 把對話框以外的焦點拿掉，並回報原本在哪裡。
#[derive(Debug, Default)]
struct Save {
    path: Path,
    seen: usize,
    focused: Option<usize>,
}

impl Operation<Option<Saved>> for Save {
    walk!(path, Option<Saved>);

    fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        if self.path.here.in_dialog {
            return;
        }
        if state.is_focused() {
            self.focused = Some(self.seen);
            state.unfocus();
        }
        self.seen += 1;
    }

    fn finish(&self) -> Outcome<Option<Saved>> {
        Outcome::Some(self.focused.map(|i| (i, self.seen)))
    }
}

/// 放回原本的焦點；畫面變了就不放。
fn restore((index, total): Saved) -> Task<Moved> {
    struct Restore {
        wanted: Saved,
        count: operation::focusable::Count,
    }
    impl Operation<(Saved, usize)> for Restore {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<(Saved, usize)>)) {
            operate(self);
        }

        fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, _state: &mut dyn Focusable) {
            self.count.total += 1;
        }

        fn finish(&self) -> Outcome<(Saved, usize)> {
            Outcome::Some((self.wanted, self.count.total))
        }
    }
    let count = Restore { wanted: (index, total), count: Default::default() };
    operate(operation::then(count, |((index, total), now)| {
        let result = if now == total { Moved::Done } else { Moved::NoFocus };
        let plan = Plan { target: Some(index), result, ..Plan::default() };
        Apply { path: Path::default(), plan, seen: 0 }
    }))
}

impl App {
    /// 這一區（側欄、列表、詳細面板）要不要畫焦點框。焦點在某個按鈕上時不畫，不然會有兩個框。
    pub fn area_focused(&self, area: FocusArea) -> bool {
        self.focus == area && !self.widget_focus
    }

    /// 對話框在畫面上：鎖住時它還在，但是看不到。
    fn dialog_shown(&self) -> bool {
        self.dialog.is_some() && !self.locked
    }

    pub(super) fn move_focus(&mut self, to: Step) -> Task<Message> {
        step(to, self.dialog_shown()).map(|moved| Message::WidgetFocus(moved == Moved::Done))
    }

    /// 焦點在按鈕之類的元件上時，方向鍵在同一組裡移動。
    pub(super) fn move_in_group(&mut self, named: Named) -> Option<Task<Message>> {
        let to = match named {
            Named::ArrowDown | Named::ArrowRight => Step::NextInGroup,
            Named::ArrowUp | Named::ArrowLeft => Step::PreviousInGroup,
            Named::Home => Step::FirstInGroup,
            Named::End => Step::LastInGroup,
            _ => return None,
        };
        let in_dialog = self.dialog_shown();
        self.widget_focus.then(|| {
            step(to, in_dialog).map(move |moved| match moved {
                Moved::Done => Message::WidgetFocus(true),
                _ => Message::NotInGroup { key: named, focused: moved == Moved::NotInGroup },
            })
        })
    }

    /// 焦點離開按鈕，回到側欄、列表或詳細面板。
    pub(super) fn leave_widget(&mut self) -> Task<Message> {
        if !std::mem::take(&mut self.widget_focus) {
            return Task::none();
        }
        operate(operation::focusable::unfocus())
    }

    /// 對話框剛開啟或關閉：主畫面的焦點先收起來，關閉後放回去。每次處理完訊息都呼叫。
    pub(super) fn follow_dialog(&mut self) -> Task<Message> {
        let open = self.dialog_shown();
        if std::mem::replace(&mut self.dialog_was_open, open) == open {
            return Task::none();
        }
        self.widget_focus = false;
        if open {
            return operate(Save::default()).map(Message::FocusSaved);
        }
        match self.saved_focus.take() {
            Some(saved) => restore(saved).map(|moved| Message::WidgetFocus(moved == Moved::Done)),
            None => Task::none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每個字元一個元件：小寫同字母的是同一組，大寫是組內選的，`.` 不屬於任何組。
    fn items(text: &str, focused: Option<usize>) -> Vec<Item> {
        let item = |(i, c): (usize, char)| Item {
            bounds: Rectangle::default(),
            group: c.is_alphabetic().then_some(c.to_ascii_lowercase() as usize),
            selected: c.is_uppercase(),
            focused: focused == Some(i),
            in_dialog: false,
            scroll: None,
        };
        text.chars().enumerate().map(item).collect()
    }

    fn walk(text: &str, step: Step) -> Vec<usize> {
        let mut at = None;
        let mut visited = Vec::new();
        for _ in 0..5 {
            at = find(&items(text, at), step, false);
            visited.extend(at);
        }
        visited
    }

    #[test]
    fn tab_stops_once_per_group_and_wraps() {
        assert_eq!(walk(".aAa.bb", Step::Next), [0, 2, 4, 5, 0]);
        assert_eq!(walk(".aAa.bb", Step::Previous), [5, 4, 2, 0, 5]);
        assert!(walk("", Step::Next).is_empty());
        // 焦點在組內沒有選的那個上面時，也是離開這一組。
        assert_eq!(find(&items(".aAa.", Some(3)), Step::Next, false), Some(4));
        assert_eq!(find(&items(".aAa.", Some(1)), Step::Previous, false), Some(0));
    }

    #[test]
    fn arrows_stay_in_the_group() {
        let from = |at, step| find(&items("a.bbb.", Some(at)), step, false);
        assert_eq!(from(2, Step::NextInGroup), Some(3));
        assert_eq!(from(4, Step::NextInGroup), Some(4), "最後一個");
        assert_eq!(from(2, Step::PreviousInGroup), Some(2), "第一個");
        assert_eq!((from(3, Step::FirstInGroup), from(3, Step::LastInGroup)), (Some(2), Some(4)));
        assert_eq!(from(1, Step::NextInGroup), None, "不在組裡");
        assert_eq!(find(&items("bb", None), Step::NextInGroup, false), None, "沒有焦點");
    }

    #[test]
    fn an_open_dialog_keeps_the_focus() {
        let mut all = items("....", Some(0));
        for item in &mut all[2..] {
            item.in_dialog = true;
        }
        assert_eq!(find(&all, Step::Next, true), Some(2), "主畫面的焦點不算");
        (all[0].focused, all[3].focused) = (false, true);
        assert_eq!(find(&all, Step::Next, true), Some(2));
        assert_eq!(find(&all, Step::Next, false), Some(0));
    }

    #[test]
    fn hidden_controls_are_scrolled_into_view() {
        let show = |start, shown| offset_to_show(start, 30.0, shown, 200.0, 1000.0);
        assert_eq!(show(100.0, 0.0), None, "看得到");
        assert_eq!(show(400.0, 0.0), Some(400.0 + 30.0 + 8.0 - 200.0));
        assert_eq!(show(100.0, 300.0), Some(92.0));
        assert_eq!(show(0.0, 300.0), Some(0.0), "不會捲到負的");
        assert_eq!((show(0.0, 0.0), show(970.0, 800.0)), (None, None), "已經在頭尾");
        assert_eq!(offset_to_show(500.0, 400.0, 0.0, 200.0, 1000.0), Some(492.0), "放不下時看開頭");
        assert_eq!(offset_to_show(5.0, 90.0, 0.0, 100.0, 100.0), None, "不能捲的方向");
    }

    #[test]
    fn nested_scrollables_each_scroll_their_own_way() {
        let area = |width, height| Rectangle { x: 0.0, y: 0.0, width, height };
        let scroll = |outer, view: (f32, f32), content: (f32, f32)| Scroll {
            outer,
            header: false,
            bounds: area(view.0, view.1),
            content: area(content.0, content.1),
            translation: Vector::ZERO,
        };
        // 表格：外面左右捲，裡面上下捲。
        let all = [scroll(None, (300.0, 200.0), (900.0, 200.0)), scroll(Some(0), (900.0, 200.0), (900.0, 2000.0))];
        let item = Rectangle { x: 500.0, y: 1000.0, width: 100.0, height: 20.0 };
        let to = scrolls_to_show(item, Some(1), &all);
        assert_eq!(
            to,
            [(1, AbsoluteOffset { x: None, y: Some(828.0) }), (0, AbsoluteOffset { x: Some(308.0), y: None })]
        );
    }
}
