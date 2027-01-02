// qbt-rs — 「速度」分頁：整個 session 最近 5 分鐘的上下傳速率折線圖（canvas）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent 的 src/gui/properties/speedwidget.cpp：資料是全域速率，不是單一 torrent。
// 視覺規則（CLAUDE.md §1、ui-ux-pro-max chart 查詢）：
//   - 下載固定用 status.downloading 色、上傳固定用 status.seeding 色。
//   - 兩條線除了顏色，也用線型區分（下載實線、上傳虛線），圖例另外寫出文字與目前數值。

use iced::widget::canvas::{self, Canvas, Frame, Geometry, LineDash, Path, Stroke, Text};
use iced::widget::{column, container, row, space};
use iced::{alignment, mouse, Alignment, Color, Element, Length, Point, Rectangle, Renderer, Theme};

use crate::a11y::tree::{Info, Role};
use crate::app::{App, Message};
use crate::format::{self, UnitSystem};
use crate::theme::{self, size, Tokens};

use super::focusable::described;
use super::widgets::{small, small_number};

/// 上傳線的虛線樣式。
const UPLOAD_DASH: [f32; 2] = [6.0, 4.0];
/// 縱軸格線數。
const GRID_LINES: u64 = 4;
/// 縱軸標籤區寬度。
const AXIS_LABEL_WIDTH: f32 = 84.0;
/// 橫軸標籤區高度。
const AXIS_LABEL_HEIGHT: f32 = 20.0;

pub fn view(app: &App) -> Element<'_, Message> {
    let u = app.settings.units;
    let t = app.tokens();
    let (down, up) = app.speed_history.back().copied().unwrap_or((0, 0));

    let legend = row![
        swatch(t.download().icon, false),
        small("↓ 下載"),
        small_number(format::format_speed(Some(down), u)).color(t.download().text),
        space().width(Length::Fixed(size::SPACE_4)),
        swatch(t.upload().icon, true),
        small("↑ 上傳"),
        small_number(format::format_speed(Some(up), u)).color(t.upload().text),
        space().width(Length::Fill),
        small(format!("最近 {} 分鐘，每秒更新", size::SPEED_HISTORY_SECS / 60)).style(theme::text_secondary),
    ]
    .spacing(size::SPACE_2)
    .align_y(Alignment::Center);

    let chart = Canvas::new(SpeedChart { samples: app.speed_history.iter().copied().collect(), units: u })
        .width(Length::Fill)
        .height(Length::Fill);
    let chart = described(chart, Info::new(Role::Image)).name(if crate::a11y::is_active() {
        summary(app.speed_history.iter().copied(), u)
    } else {
        String::new()
    });

    container(column![legend, chart].spacing(size::SPACE_2))
        .padding(size::SPACE_3)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// 圖的文字版，給螢幕閱讀器。
fn summary(samples: impl Iterator<Item = (u64, u64)> + Clone, units: UnitSystem) -> String {
    let count = samples.clone().count() as u64;
    if count == 0 {
        return "速度圖，還沒有資料".into();
    }
    let line = |name: &str, values: &mut dyn Iterator<Item = u64>| {
        let (mut highest, mut total, mut last) = (0, 0u64, 0);
        for value in values {
            (highest, total, last) = (value.max(highest), total.saturating_add(value), value);
        }
        let [last, highest, average] =
            [last, highest, total / count].map(|value| format::format_speed(Some(value), units));
        format!("{name}目前 {last}，最高 {highest}，平均 {average}")
    };
    format!(
        "速度圖，最近 {}：{}；{}",
        format::format_duration(count),
        line("下載", &mut samples.clone().map(|s| s.0)),
        line("上傳", &mut samples.clone().map(|s| s.1)),
    )
}

/// 圖例的線段樣本（實線或虛線）。
fn swatch<'a>(color: Color, dashed: bool) -> Element<'a, Message> {
    Canvas::new(Swatch { color, dashed })
        .width(Length::Fixed(size::SPACE_6))
        .height(Length::Fixed(size::SPACE_3))
        .into()
}

struct Swatch {
    color: Color,
    dashed: bool,
}

impl canvas::Program<Message> for Swatch {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let y = bounds.height / 2.0;
        let line = Path::line(Point::new(0.0, y), Point::new(bounds.width, y));
        frame.stroke(&line, stroke(self.color, self.dashed));
        vec![frame.into_geometry()]
    }
}

fn stroke(color: Color, dashed: bool) -> Stroke<'static> {
    let stroke = Stroke::default().with_color(color).with_width(size::CHART_LINE);
    if dashed {
        Stroke { line_dash: LineDash { segments: &UPLOAD_DASH, offset: 0 }, ..stroke }
    } else {
        stroke
    }
}

struct SpeedChart {
    /// (下載, 上傳) bytes/s，舊的在前。
    samples: Vec<(u64, u64)>,
    units: UnitSystem,
}

impl canvas::Program<Message> for SpeedChart {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, theme: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let t = Tokens::of(theme);
        let mut frame = Frame::new(renderer, bounds.size());

        let plot = Rectangle {
            x: AXIS_LABEL_WIDTH,
            y: size::SPACE_2,
            width: (bounds.width - AXIS_LABEL_WIDTH - size::SPACE_2).max(1.0),
            height: (bounds.height - AXIS_LABEL_HEIGHT - size::SPACE_2).max(1.0),
        };

        let peak = self.samples.iter().map(|(d, u)| (*d).max(*u)).max().unwrap_or(0);
        let (step, top) = nice_axis(peak, self.units);

        // 格線與縱軸標籤。
        for i in 0..=GRID_LINES {
            let value = step * i;
            let y = plot.y + plot.height - plot.height * (value as f32 / top as f32);
            let line = Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y));
            frame.stroke(&line, Stroke::default().with_color(theme::chart_grid(t)).with_width(size::DIVIDER));
            frame.fill_text(label_text(
                format::format_speed(Some(value), self.units),
                Point::new(plot.x - size::SPACE_2, y),
                t.text_secondary,
                iced::widget::text::Alignment::Right,
            ));
        }

        // 橫軸標籤：左邊是 N 分鐘前，右邊是現在。
        let bottom = plot.y + plot.height + AXIS_LABEL_HEIGHT / 2.0 + 2.0;
        frame.fill_text(label_text(
            format!("{} 分鐘前", size::SPEED_HISTORY_SECS / 60),
            Point::new(plot.x, bottom),
            t.text_secondary,
            iced::widget::text::Alignment::Left,
        ));
        frame.fill_text(label_text(
            "現在".to_string(),
            Point::new(plot.x + plot.width, bottom),
            t.text_secondary,
            iced::widget::text::Alignment::Right,
        ));

        // 兩條折線：最新的一筆在最右邊。
        let capacity = size::SPEED_HISTORY_SECS.max(2);
        let offset = capacity.saturating_sub(self.samples.len());
        let point = |index: usize, value: u64| {
            let x = plot.x + plot.width * ((offset + index) as f32 / (capacity - 1) as f32);
            let y = plot.y + plot.height - plot.height * (value as f32 / top as f32).min(1.0);
            Point::new(x, y)
        };
        if self.samples.len() >= 2 {
            for (pick, color, dashed) in [(0usize, t.download().icon, false), (1usize, t.upload().icon, true)] {
                let path = Path::new(|b| {
                    for (i, sample) in self.samples.iter().enumerate() {
                        let value = if pick == 0 { sample.0 } else { sample.1 };
                        let p = point(i, value);
                        if i == 0 {
                            b.move_to(p);
                        } else {
                            b.line_to(p);
                        }
                    }
                });
                frame.stroke(&path, stroke(color, dashed));
            }
        }

        vec![frame.into_geometry()]
    }
}

fn label_text(content: String, position: Point, color: Color, align_x: iced::widget::text::Alignment) -> Text {
    Text {
        content,
        position,
        color,
        size: size::TEXT_MIN.into(),
        font: theme::FONT_MONO,
        align_x,
        align_y: alignment::Vertical::Center,
        ..Text::default()
    }
}

/// 縱軸刻度：回傳（每格的值, 最上面的值）。每格是「1、2、5 × 單位」，單位依單位制取 1024 或 1000 的次方，
/// 這樣標籤會是 512 KiB/s、1 MiB/s 這類整齊的數字。沒有資料時最上面固定 4 KiB/s。
pub fn nice_axis(peak: u64, units: UnitSystem) -> (u64, u64) {
    let base: u64 = match units {
        UnitSystem::Binary => 1024,
        UnitSystem::Decimal => 1000,
    };
    let minimum_step = base; // 每格至少 1 KiB/s
    let raw = (peak.div_ceil(GRID_LINES)).max(minimum_step);

    let mut unit = 1u64;
    while unit.saturating_mul(base) <= raw {
        unit = unit.saturating_mul(base);
    }
    // raw ∈ [unit, unit×base)：在 1、2、5、10、20、50、100、200、500… 裡找第一個夠大的倍數。
    let mut multiplier = 1u64;
    let mut ladder = [1u64, 2, 5].iter().cycle();
    let mut decade = 1u64;
    loop {
        let m = ladder.next().copied().unwrap_or(1) * decade;
        if unit.saturating_mul(m) >= raw {
            multiplier = m;
            break;
        }
        if m == 5 * decade {
            decade *= 10;
        }
        if decade > base * 10 {
            break;
        }
    }
    let step = unit.saturating_mul(multiplier.max(1));
    (step, step.saturating_mul(GRID_LINES))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;

    #[test]
    fn the_graph_has_a_text_version() {
        let text = summary([(0, 512), (2 * MIB, 512), (MIB, 512)].into_iter(), UnitSystem::Binary);
        assert!(text.contains("下載目前 1.0 MiB/s，最高 2.0 MiB/s，平均 1.0 MiB/s"), "{text}");
        assert!(text.contains("上傳目前 512 B/s，最高 512 B/s"), "{text}");
        assert!(summary([].into_iter(), UnitSystem::Binary).contains("還沒有資料"));
    }

    #[test]
    fn empty_history_still_has_a_scale() {
        assert_eq!(nice_axis(0, UnitSystem::Binary), (KIB, 4 * KIB));
        assert_eq!(nice_axis(0, UnitSystem::Decimal), (1000, 4000));
    }

    #[test]
    fn top_always_covers_the_peak() {
        for peak in [1, 999, 4 * KIB, 4 * KIB + 1, 3 * MIB, 19 * MIB + 123, 980 * MIB, 7 * 1024 * MIB] {
            for units in [UnitSystem::Binary, UnitSystem::Decimal] {
                let (step, top) = nice_axis(peak, units);
                assert!(top >= peak, "{peak} {units:?}: top {top}");
                assert_eq!(top, step * GRID_LINES);
                // 不要大得離譜：最上面不超過峰值的 2.5 倍（再加上最小刻度）。
                assert!(top <= peak * 5 / 2 + 4 * 1024, "{peak} {units:?}: top {top} 太大");
            }
        }
    }

    #[test]
    fn steps_are_round_numbers() {
        // 19.1 MiB/s 的峰值 → 每格 5 MiB/s，最上面 20 MiB/s。
        assert_eq!(nice_axis(19 * MIB + 100 * KIB, UnitSystem::Binary), (5 * MIB, 20 * MIB));
        // 1.5 MiB/s → 每格 512 KiB/s 不是整齊的 1-2-5，應該是 500 KiB/s。
        assert_eq!(nice_axis(3 * MIB / 2, UnitSystem::Binary), (500 * KIB, 2000 * KIB));
    }
}
