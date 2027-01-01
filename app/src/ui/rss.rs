// qbt-rs — RSS 分頁
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 版面照 qBittorrent src/gui/rss/rsswidget.ui：上面一排按鈕（新增訂閱、標為已讀、全部更新），
// 下面左邊是 feed 列表，中間是文章列表，右邊是文章內容。qBittorrent 的右鍵選單項目
// （新增資料夾、重新命名、刪除、更新、複製 feed 網址）放在按鈕列右邊的圖示按鈕，都有 tooltip 與快捷鍵。
//
// feed 列表：固定的「全部」與「未讀」在最上面，下面是資料夾與 feed 的樹（依名稱排序），
// 每一項顯示未讀數量。feed 正在更新時圖示換成旋轉箭頭，更新失敗時換成警告三角形，滑鼠停留顯示原因。
// 文章列表：未讀文章前面有圓點，標題用 Medium 字重（不只靠顏色）。
// 右鍵選單：feed 列表與文章列表各一個（項目見 `menu_bar::rss_feed_entries`／`rss_article_entries`），
// 列表有焦點時也可以按 Menu 鍵或 Shift+F10 開啟。
// 鍵盤：F6 在 feed 列表與文章列表之間切換焦點，上下鍵、Home、End 在有焦點的列表裡移動；
// Enter 下載選取文章的 torrent，F2 重新命名、Delete 刪除、F5 更新選取的 feed（F5 是本專案加的）。

use iced::mouse::Interaction;
use iced::widget::{button, column, container, mouse_area, row, scrollable, space, text_input, tooltip, Column, Row};
use iced::{Alignment, Element, Length};
use iced_aw::ContextMenu;

use crate::a11y::tree::Info;
use crate::app::{App, Message, Page, RssMessage, RssSelection, RSS_ARTICLE_LIST_ID, RSS_FEED_LIST_ID};
use crate::format::format_timestamp;
use crate::model::StatusGroup;
use crate::rss::html;
use crate::rss::session::{relative_name, Node};
use crate::theme::{self, size, IconTone, Surface};

use super::drag_list::{drag_list, Rows};
use super::focusable::{described, focusable, group, named, Kind};
use super::icons::{icon, Icon};
use super::menu_bar::MenuId;
use super::widgets::{
    body, ellipsize, heading, icon_button, label, note, primary_button, secondary_button, small, tip, vline,
};

fn rss(message: RssMessage) -> Message {
    Message::Rss(message)
}

/// 主視窗的分頁列（qBittorrent 的「傳輸」「搜尋」「RSS」分頁）。只有開啟搜尋引擎或 RSS 閱讀器時才顯示。
pub fn page_tabs(app: &App) -> Element<'_, Message> {
    // 順序同 qBittorrent：傳輸、搜尋、RSS；關閉的分頁不顯示。
    let mut entries = vec![(Page::Transfers, Icon::ArrowDownUp, format!("傳輸（{}）", app.torrents.len()), "Alt+1")];
    if app.search_widget {
        entries.push((Page::Search, Icon::Search, "搜尋".to_string(), "Alt+2"));
    }
    if app.rss.settings.show_widget {
        entries.push((Page::Rss, Icon::Rss, format!("RSS（{}）", app.rss.unread_count()), "Alt+3"));
    }
    // qBittorrent 的「執行紀錄」分頁（檢視 → 執行紀錄 → 顯示）。
    if app.log_page.enabled {
        entries.push((Page::Log, Icon::FileText, "執行紀錄".to_string(), "Alt+4"));
    }
    let mut tabs: Row<'_, Message> = row![];
    for (page, glyph, caption, shortcut) in entries {
        let selected = app.page == page;
        let tone = if selected { IconTone::Accent } else { IconTone::Secondary };
        let text = if selected { label(caption.clone()).font(theme::FONT_UI_MEDIUM) } else { label(caption.clone()) };
        let face = button(
            row![icon(glyph, size::ICON_SMALL, tone), text]
                .spacing(size::SPACE_1 + 2.0)
                .align_y(Alignment::Center)
                .height(Length::Fill),
        )
        .height(Length::Fixed(size::TAB_BAR_HEIGHT - size::FOCUS_RING))
        .padding([0.0, size::SPACE_3])
        .style(theme::tab_button(selected))
        .on_press(Message::SetPage(page));
        // 選取中的分頁：下方 2px accent 指示線＋Medium 字重＋accent 圖示（同詳細面板的分頁列）。
        let indicator = container(space())
            .width(Length::Fill)
            .height(Length::Fixed(size::FOCUS_RING))
            .style(theme::tab_indicator(selected));
        let face = tip(
            column![face, indicator].width(Length::Shrink),
            format!("{caption}（{shortcut}）"),
            tooltip::Position::Bottom,
        );
        tabs = tabs.push(focusable(face, Kind::Button).selected(selected).tab().ring_inside());
    }
    group(tabs)
        .width(Length::Fill)
        .height(Length::Fixed(size::TAB_BAR_HEIGHT))
        .padding([0.0, size::SPACE_1])
        .style(theme::tab_bar)
        .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let mut page: Column<'_, Message> = column![];
    if !app.rss.settings.processing_enabled {
        page = page.push(disabled_notice(app));
    }
    page = page.push(toolbar(app));
    page.push(
        container(
            row![
                // 有鍵盤焦點的列表畫 2px accent 焦點框（F6 切換，同傳輸分頁）。
                container(feed_list(app))
                    .width(Length::Fixed(size::RSS_FEED_LIST_WIDTH))
                    .height(Length::Fill)
                    .style(theme::focus_frame(Surface::Sidebar, app.rss_page.focus_feeds && !app.widget_focus)),
                vline(),
                container(article_list(app))
                    .width(Length::Fixed(size::RSS_ARTICLE_LIST_WIDTH))
                    .height(Length::Fill)
                    .style(theme::focus_frame(Surface::List, !app.rss_page.focus_feeds && !app.widget_focus)),
                vline(),
                container(article_view(app))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::surface(Surface::Panel)),
            ]
            .height(Length::Fill),
        )
        .height(Length::Fill)
        .style(theme::divider_background),
    )
    .into()
}

/// 定時抓取關閉時的提示（qBittorrent 的 labelWarn），連到設定。
fn disabled_notice(app: &App) -> Element<'_, Message> {
    container(
        row![
            icon(Icon::Info, size::ICON, IconTone::Secondary),
            body("RSS feed 的定時抓取目前是關閉的，新文章不會自動出現；按「全部更新」可以手動更新一次。")
                .width(Length::Fill),
            secondary_button("開啟設定…", Some(Message::OpenDialog(Box::new(app.new_settings_dialog())))),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
    )
    .padding([size::SPACE_1, size::SPACE_3])
    .width(Length::Fill)
    .style(theme::surface(Surface::Panel))
    .into()
}

fn toolbar(app: &App) -> Element<'_, Message> {
    let has_item = matches!(app.rss_page.selection, RssSelection::Item(_));
    let has_feeds = app.rss.session.feeds().next().is_some();
    let separator =
        || container(vline()).height(Length::Fixed(size::TOOLBAR_BUTTON - size::SPACE_2)).padding([0.0, size::SPACE_1]);
    container(
        row![
            secondary_button("新增訂閱…", Some(rss(RssMessage::NewFeed))),
            secondary_button(
                "標為已讀",
                (app.rss.session.unread_count(app.rss_selected_path()) > 0).then(|| rss(RssMessage::MarkRead))
            ),
            secondary_button("全部更新", has_feeds.then(|| rss(RssMessage::RefreshAll))),
            separator(),
            icon_button(Icon::Folder, "新增資料夾…", Some(rss(RssMessage::NewFolder))),
            icon_button(Icon::Refresh, "更新選取的項目（F5）", has_feeds.then(|| rss(RssMessage::RefreshSelected))),
            icon_button(Icon::Pencil, "重新命名…（F2）", has_item.then(|| rss(RssMessage::Rename))),
            icon_button(Icon::Trash, "刪除…（Delete）", has_item.then(|| rss(RssMessage::Delete))),
            icon_button(Icon::Copy, "複製 feed 網址", has_feeds.then(|| rss(RssMessage::CopyFeedUrl))),
            space().width(Length::Fill),
            // qBittorrent 的 rssDownloaderBtn，在按鈕列最右邊。
            secondary_button("RSS 下載器…", Some(rss(RssMessage::OpenDownloader))),
            named(
                "篩選文章標題",
                text_input("篩選文章標題…", &app.rss_page.filter)
                    .on_input(|t| rss(RssMessage::FilterChanged(t)))
                    .font(theme::FONT_UI)
                    .size(size::TEXT_TABLE)
                    .padding([size::SPACE_1 + 1.0, size::SPACE_2])
                    .width(Length::Fixed(size::SEARCH_WIDTH))
                    .style(theme::text_field)
            ),
        ]
        .spacing(size::SPACE_1)
        .align_y(Alignment::Center),
    )
    .padding([size::SPACE_1, size::SPACE_2])
    .width(Length::Fill)
    .style(theme::surface(Surface::Base))
    .into()
}

// ───────────────────────────── feed 列表 ─────────────────────────────

/// 列與列之間的空隙。
const ROW_SPACING: f32 = 1.0;

/// feed 列表的一項。
#[allow(clippy::too_many_arguments)]
fn feed_entry<'a>(
    glyph: Icon,
    tone: IconTone,
    // 網站圖示（有的話取代 `glyph`；狀態圖示——更新中、錯誤——優先）。
    site_icon: Option<&str>,
    name: &str,
    count: usize,
    depth: usize,
    selected: bool,
    // 拖曳時：放開會搬到這裡。
    drop_here: bool,
    hint: Option<String>,
    // 拖曳時不能按（放開才不會變成選取）。
    message: Option<Message>,
) -> Element<'a, Message> {
    let indent = depth as f32 * size::SPACE_4;
    let available = size::RSS_FEED_LIST_WIDTH - size::SPACE_2 * 4.0 - size::ICON_SMALL - indent - 40.0;
    let (shown, cut) = ellipsize(name, available, size::TEXT_TABLE, false);
    let face = button(
        row![
            space().width(Length::Fixed(indent)),
            match site_icon {
                Some(svg) => Element::from(
                    iced::widget::Svg::new(iced::widget::svg::Handle::from_memory(svg.as_bytes().to_vec()))
                        .width(Length::Fixed(size::ICON_SMALL))
                        .height(Length::Fixed(size::ICON_SMALL)),
                ),
                None => icon(glyph, size::ICON_SMALL, tone).into(),
            },
            label(shown.into_owned()).width(Length::Fill),
            super::widgets::small_number(if count > 0 { count.to_string() } else { String::new() })
                .style(theme::text_secondary),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(size::SIDEBAR_ITEM_HEIGHT))
    .padding([0.0, size::SPACE_2])
    .style(theme::drop_target(selected, drop_here))
    .on_press_maybe(message.clone());
    // 右鍵先選取這一項，再由外層的 ContextMenu 開啟選單（同 qBittorrent 與傳輸分頁）。
    let mut face = mouse_area(face);
    if let Some(message) = message {
        face = face.on_right_press(message);
    }
    // 名稱被截斷或有狀態說明時，滑鼠停留顯示完整內容。
    match (cut, hint) {
        (_, Some(hint)) => tip(face, format!("{name}\n{hint}"), tooltip::Position::Right),
        (true, None) => tip(face, name.to_string(), tooltip::Position::Right),
        (false, None) => face.into(),
    }
}

fn feed_list(app: &App) -> Element<'_, Message> {
    let session = &app.rss.session;
    let selection = &app.rss_page.selection;
    let dragging = app.rss_page.drag.is_some();
    let drop_folder = app.rss_drop_folder();
    let press = |item| (!dragging).then(|| rss(RssMessage::Select(item)));
    let tree = session.tree_order();
    let rows =
        Rows { count: tree.len() + 2, top: size::SPACE_1, height: size::SIDEBAR_ITEM_HEIGHT, spacing: ROW_SPACING };
    let mut list: Column<'_, Message> = column![].spacing(ROW_SPACING).padding([size::SPACE_1, size::SPACE_1]);
    list = list.push(feed_entry(
        Icon::List,
        IconTone::Secondary,
        None,
        "全部",
        0,
        0,
        *selection == RssSelection::All,
        drop_folder.as_deref() == Some(""),
        None,
        press(RssSelection::All),
    ));
    list = list.push(feed_entry(
        Icon::Inbox,
        IconTone::Secondary,
        None,
        "未讀",
        session.unread_count(""),
        0,
        *selection == RssSelection::Unread,
        false,
        None,
        press(RssSelection::Unread),
    ));

    // 資料夾與 feed 的樹，依名稱排序（資料夾一律展開）。
    for (path, depth) in tree {
        let Some(node) = session.node(&path) else { continue };
        let selected = *selection == RssSelection::Item(path.clone());
        let message = press(RssSelection::Item(path.clone()));
        let count = session.unread_count(&path);
        match node {
            Node::Folder => {
                list = list.push(feed_entry(
                    Icon::Folder,
                    IconTone::Secondary,
                    None,
                    relative_name(&path),
                    count,
                    depth,
                    selected,
                    drop_folder.as_ref() == Some(&path),
                    None,
                    message,
                ));
            }
            Node::Feed(feed) => {
                let (glyph, tone, hint, site) = if feed.loading {
                    (Icon::Refresh, IconTone::Status(StatusGroup::Checking), Some("更新中…".to_string()), None)
                } else if let Some(error) = &feed.error {
                    (Icon::Warning, IconTone::Status(StatusGroup::Error), Some(format!("上次更新失敗：{error}")), None)
                } else {
                    (Icon::Rss, IconTone::Secondary, None, app.rss.icons.get(&feed.uid).map(String::as_str))
                };
                let hint = hint.map(|h| format!("{}\n{h}", feed.url)).or_else(|| Some(feed.url.clone()));
                list = list.push(feed_entry(
                    glyph,
                    tone,
                    site,
                    relative_name(&path),
                    count,
                    depth,
                    selected,
                    false,
                    hint,
                    message,
                ));
            }
        }
    }
    let cursor =
        dragging.then_some(if drop_folder.is_some() { Interaction::Grabbing } else { Interaction::NotAllowed });
    let list = drag_list(list, rows, cursor, |event| rss(RssMessage::Drag(event)));
    let body = scrollable(list).height(Length::Fill).style(theme::scrollbar).id(RSS_FEED_LIST_ID);
    ContextMenu::new(body, move || super::menu_bar::context_panel_for(app, MenuId::RssFeed))
        .style(theme::context_menu)
        .into()
}

/// 拖曳時跟著滑鼠的說明：搬什麼、放開會搬到哪裡。
pub fn drag_hint(app: &App) -> Option<Element<'_, Message>> {
    let drag = app.rss_page.drag.as_ref()?;
    let (glyph, tone, text) = match app.rss_drop_folder().as_deref() {
        Some("") => (Icon::Check, IconTone::Accent, "移到最上層".to_string()),
        Some(folder) => (Icon::Check, IconTone::Accent, format!("移到「{}」", relative_name(folder))),
        None => (Icon::Info, IconTone::Secondary, "拖到資料夾上放開；Esc 取消".to_string()),
    };
    let width = size::DRAG_HINT_WIDTH - size::SPACE_2 * 3.0 - size::ICON_SMALL;
    let line = |s: &str| ellipsize(s, width, size::TEXT_SMALL, false).0.into_owned();
    let hint = container(
        column![
            small(line(relative_name(&drag.path))).font(theme::FONT_UI_MEDIUM),
            row![icon(glyph, size::ICON_SMALL, tone), small(line(&text))]
                .spacing(size::SPACE_2)
                .align_y(Alignment::Center),
        ]
        .spacing(size::SPACE_1),
    )
    .padding(size::SPACE_2)
    .style(theme::elevated);
    let x = (drag.position.x + size::SPACE_3).min(app.window_size.width - size::DRAG_HINT_WIDTH).max(0.0);
    let y = (drag.position.y + size::SPACE_4).min(app.window_size.height - size::ROW_HEIGHT * 2.0).max(0.0);
    Some(iced::widget::pin(hint).x(x).y(y).into())
}

// ───────────────────────────── 文章列表 ─────────────────────────────

fn article_list(app: &App) -> Element<'_, Message> {
    let session = &app.rss.session;
    if session.feeds().next().is_none() {
        return empty_state(
            "還沒有訂閱任何 RSS feed",
            "訂閱之後，新文章會出現在這裡；設定自動下載規則後，符合的 torrent 會自動加入。",
            Some(("新增訂閱…", rss(RssMessage::NewFeed))),
        );
    }
    let articles = app.rss_visible_articles();
    if articles.is_empty() {
        let message = if !app.rss_page.filter.is_empty() {
            "沒有標題符合篩選條件的文章"
        } else if app.rss_page.selection == RssSelection::Unread {
            "沒有未讀的文章"
        } else {
            "這裡還沒有文章"
        };
        return empty_state(message, "", None);
    }
    let available = size::RSS_ARTICLE_LIST_WIDTH - size::SPACE_2 * 4.0 - size::UNREAD_DOT - size::SCROLLBAR;
    let mut list: Column<'_, Message> = column![].spacing(1.0).padding([size::SPACE_1, size::SPACE_1]);
    for (feed, article) in articles {
        let selected = app.rss_page.article.as_ref().is_some_and(|(u, i)| *u == feed.uid && *i == article.id);
        let (shown, cut) = ellipsize(&article.title, available, size::TEXT_TABLE, false);
        let dot: Element<'_, Message> = if article.read {
            space().width(Length::Fixed(size::UNREAD_DOT)).into()
        } else {
            container(space())
                .width(Length::Fixed(size::UNREAD_DOT))
                .height(Length::Fixed(size::UNREAD_DOT))
                .style(theme::unread_dot)
                .into()
        };
        let title = if article.read {
            label(shown.into_owned())
        } else {
            label(shown.into_owned()).font(theme::FONT_UI_MEDIUM)
        };
        let face = button(
            row![dot, title.width(Length::Fill)].spacing(size::SPACE_2).align_y(Alignment::Center).height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(size::ROW_HEIGHT))
        .padding([0.0, size::SPACE_2])
        .style(theme::sidebar_item(selected))
        .on_press(rss(RssMessage::SelectArticle(feed.uid.clone(), article.id.clone())));
        // 雙擊下載（qBittorrent `itemDoubleClicked` → downloadSelectedTorrents）。
        let row = mouse_area(face)
            .on_double_click(rss(RssMessage::DownloadArticle(feed.uid.clone(), article.id.clone())))
            .on_right_press(rss(RssMessage::SelectArticle(feed.uid.clone(), article.id.clone())));
        let state = if article.read { "已讀" } else { "未讀" };
        let hint = if cut {
            format!("{}\n{state}・{}", article.title, feed_name(app, &feed.uid))
        } else {
            format!("{state}・{}", feed_name(app, &feed.uid))
        };
        let info = Info::row(selected, selected && app.page == Page::Rss && !app.rss_page.focus_feeds);
        let row = described(row, info).name(format!("{}，{state}", article.title));
        list = list.push(tip(row, hint, tooltip::Position::Right));
    }
    let body = scrollable(list).height(Length::Fill).style(theme::scrollbar).id(RSS_ARTICLE_LIST_ID);
    ContextMenu::new(body, move || super::menu_bar::context_panel_for(app, MenuId::RssArticle))
        .style(theme::context_menu)
        .into()
}

fn feed_name(app: &App, uid: &str) -> String {
    app.rss.session.path_of(uid).map(relative_name).unwrap_or_default().to_string()
}

// ───────────────────────────── 文章內容 ─────────────────────────────

fn article_view(app: &App) -> Element<'_, Message> {
    let Some((feed, article)) = app.rss_current_article() else {
        return empty_state("選一篇文章來看內容", "雙擊文章或按 Enter 可以下載它的 torrent。", None);
    };
    let field = |name: &'static str, value: String| -> Element<'_, Message> {
        row![small(name).style(theme::text_secondary).width(Length::Fixed(64.0)), small(value).width(Length::Fill)]
            .spacing(size::SPACE_2)
            .into()
    };
    let mut meta: Column<'_, Message> =
        column![field("日期", format_timestamp(Some(article.date / 1000))), field("來源", feed_name(app, &feed.uid)),]
            .spacing(size::SPACE_1);
    if !article.author.is_empty() {
        meta = meta.push(field("作者", article.author.clone()));
    }
    if !article.link.is_empty() {
        meta = meta.push(field("新聞網址", article.link.clone()));
    }
    if !article.torrent_url.is_empty() && article.torrent_url != article.link {
        let (shown, _) = ellipsize(&article.torrent_url, 520.0, size::TEXT_SMALL, false);
        meta = meta.push(field("Torrent", shown.into_owned()));
    }

    let uid = feed.uid.clone();
    let id = article.id.clone();
    let can_open = article.link.starts_with("http://") || article.link.starts_with("https://");
    let actions = row![
        primary_button(
            "下載 torrent",
            (!article.torrent_url.is_empty()).then(|| rss(RssMessage::DownloadArticle(uid, id)))
        ),
        secondary_button("開啟新聞網址", can_open.then(|| rss(RssMessage::OpenLink(article.link.clone())))),
    ]
    .spacing(size::SPACE_2);

    let text = html::to_text(&article.description);
    let description: Element<'_, Message> = if text.is_empty() {
        note("這篇文章沒有內容說明。").into()
    } else {
        body(text).wrapping(iced::widget::text::Wrapping::WordOrGlyph).into()
    };

    scrollable(
        column![
            heading(article.title.clone()).wrapping(iced::widget::text::Wrapping::WordOrGlyph),
            meta,
            actions,
            description
        ]
        .spacing(size::SPACE_4)
        .padding(size::SPACE_4),
    )
    .height(Length::Fill)
    .style(theme::scrollbar)
    .into()
}

/// 沒有資料時的說明：發生什麼事＋可以怎麼做（ui-ux-pro-max「Empty States」）。
fn empty_state<'a>(title: &'a str, detail: &'a str, action: Option<(&'a str, Message)>) -> Element<'a, Message> {
    let mut content: Column<'a, Message> =
        column![row![icon(Icon::Info, size::ICON, IconTone::Secondary), body(title)]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)]
        .spacing(size::SPACE_2)
        .align_x(Alignment::Center)
        .max_width(320.0);
    if !detail.is_empty() {
        content = content.push(note(detail).align_x(Alignment::Center));
    }
    if let Some((caption, message)) = action {
        content = content.push(primary_button(caption, Some(message)));
    }
    container(content).center_x(Length::Fill).center_y(Length::Fill).padding(size::SPACE_4).into()
}
