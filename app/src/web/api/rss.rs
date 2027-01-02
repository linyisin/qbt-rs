// qbt-rs — WebUI API：RSS
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent（commit d9aae7f）src/webui/api/rsscontroller.cpp 與 src/base/rss 的 `toJsonValue`：
//   Copyright (C) 2018  Vladimir Golovnev <glassez@yandex.ru>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）
//
// 和 qBittorrent 不同：feed 多一個 `error`（上次更新失敗的原因）；桌面上正在編輯規則時不能改規則，不然關閉編輯器時
// 會蓋掉。

use iced::Task;
use serde_json::{json, Map, Value};

use super::{done, Answer, ApiError, Call, Reply};
use crate::app::{unix_ms, App, Dialog, Message, RssSelection};
use crate::backend::BackendError;
use crate::rss::rule::Rule;
use crate::rss::rules_json::{export_rules, import_rules, rfc2822, rule_from_json, rule_to_json};
use crate::rss::session::{is_within, parent_path, relative_name, Feed, Node, Session};

type Done = (Result<(), BackendError>, Task<Message>);

fn change(call: &Call, work: impl FnOnce(&mut App) -> Done + Send + 'static) -> Answer {
    call.on_desktop(work)??;
    done()
}

fn text(call: &Call, name: &str) -> Result<String, ApiError> {
    call.params.need(name).map(str::to_string)
}

fn feed_json(feed: &Feed, with_data: bool) -> Value {
    let mut all = Map::new();
    all.insert("uid".into(), feed.uid.as_str().into());
    all.insert("url".into(), feed.url.as_str().into());
    if feed.refresh_interval > 0 {
        all.insert("refreshInterval".into(), feed.refresh_interval.into());
    }
    if with_data {
        let article = |a: &crate::rss::session::Article| {
            let mut one = json!({
                "id": a.id, "date": rfc2822(a.date), "title": a.title, "author": a.author,
                "description": a.description, "torrentURL": a.torrent_url, "link": a.link,
            });
            // 沒有讀過的沒有這一項，同 qBittorrent。
            if a.read {
                one["isRead"] = true.into();
            }
            one
        };
        all.insert("title".into(), feed.title.as_str().into());
        all.insert("lastBuildDate".into(), feed.last_build_date.as_str().into());
        all.insert("isLoading".into(), feed.loading.into());
        all.insert("hasError".into(), feed.error.is_some().into());
        all.insert("error".into(), feed.error.clone().unwrap_or_default().into());
        all.insert("articles".into(), feed.articles.iter().map(article).collect());
    }
    Value::Object(all)
}

fn folder_json(session: &Session, folder: &str, with_data: bool) -> Value {
    let child = |(path, node): (&str, &Node)| {
        let value = match node {
            Node::Folder => folder_json(session, path, with_data),
            Node::Feed(feed) => feed_json(feed, with_data),
        };
        (relative_name(path).to_string(), value)
    };
    Value::Object(session.children(folder).into_iter().map(child).collect())
}

pub fn items(call: &Call) -> Answer {
    let with_data = call.params.bool("withData").unwrap_or(false);
    let items = call.on_desktop(move |app| (folder_json(&app.rss.session, "", with_data), Task::none()))?;
    Ok(Reply::Json(items))
}

pub fn add_folder(call: &Call) -> Answer {
    let path = text(call, "path")?;
    change(call, move |app| (app.rss.add_folder(parent_path(&path), relative_name(&path)).map(drop), Task::none()))
}

pub fn add_feed(call: &Call) -> Answer {
    let (url, path) = (text(call, "url")?.trim().to_string(), text(call, "path")?);
    let interval = call.params.number::<i64>("refreshInterval").unwrap_or(0).max(0) as u64;
    if !crate::search::is_web_url(&url) {
        return Err(ApiError::conflict("RSS feed 的網址要用 http:// 或 https:// 開頭"));
    }
    change(call, move |app| {
        let add = |app: &mut App| {
            let folder = if path.is_empty() { "" } else { parent_path(&path) };
            let uid = app.rss.add_feed(&url, folder)?;
            let added = app.rss.session.path_of(&uid).unwrap_or_default().to_string();
            if !path.is_empty() && path != added {
                if let Err(error) = app.rss.move_item(&added, &path) {
                    let _ = app.rss.remove(&added);
                    return Err(error);
                }
            }
            let now_at = app.rss.session.path_of(&uid).unwrap_or_default().to_string();
            if interval > 0 {
                app.rss.set_feed_options(&now_at, &url, interval, unix_ms())?;
            }
            Ok(())
        };
        let result = add(app);
        (result, app.rss_tick())
    })
}

/// 改一個 feed 的網址或更新間隔，另一個不變。
fn feed_options(call: &Call, url: Option<String>, interval: Option<u64>) -> Answer {
    let path = text(call, "path")?;
    change(call, move |app| {
        let Some(Node::Feed(feed)) = app.rss.session.node(&path) else {
            return (Err(BackendError::new("找不到這個 feed", "請重新整理後再試")), Task::none());
        };
        let (url, interval) = (url.unwrap_or(feed.url.clone()), interval.unwrap_or(feed.refresh_interval));
        (app.rss.set_feed_options(&path, &url, interval, unix_ms()), app.rss_tick())
    })
}

pub fn set_feed_url(call: &Call) -> Answer {
    let url = text(call, "url")?;
    if !crate::search::is_web_url(url.trim()) {
        return Err(ApiError::conflict("RSS feed 的網址要用 http:// 或 https:// 開頭"));
    }
    feed_options(call, Some(url), None)
}

pub fn set_feed_interval(call: &Call) -> Answer {
    call.params.need("refreshInterval")?;
    let interval = call.params.number::<u64>("refreshInterval");
    let interval = interval.ok_or_else(|| ApiError::bad_params("refreshInterval 要是 0 以上的整數"))?;
    feed_options(call, None, Some(interval))
}

pub fn remove_item(call: &Call) -> Answer {
    let path = text(call, "path")?;
    change(call, move |app| {
        let selected = app.rss_page.selection.clone();
        let result = app.rss_remove_item(&path);
        // 桌面選的是別的就不要動它。
        if !matches!(&selected, RssSelection::Item(s) if is_within(s, &path)) {
            app.rss_page.selection = selected;
        }
        (result, Task::none())
    })
}

pub fn move_item(call: &Call) -> Answer {
    let (from, to) = (text(call, "itemPath")?, text(call, "destPath")?);
    change(call, move |app| {
        let result = app.rss.move_item(&from, &to);
        if result.is_ok() {
            if let RssSelection::Item(selected) = &mut app.rss_page.selection {
                if is_within(selected, &from) {
                    *selected = format!("{to}{}", &selected[from.len()..]);
                }
            }
        }
        (result, Task::none())
    })
}

pub fn mark_read(call: &Call) -> Answer {
    let path = text(call, "itemPath")?;
    let article = call.params.get("articleId").map(str::to_string);
    change(call, move |app| {
        let result = match (app.rss.session.node(&path), article) {
            (None, _) if !path.is_empty() => Ok(()),
            (Some(Node::Feed(feed)), Some(id)) => {
                let uid = feed.uid.clone();
                app.rss.mark_article_read(&uid, &id)
            }
            (_, Some(_)) => Ok(()),
            (_, None) => app.rss.mark_read(&path),
        };
        (result, Task::none())
    })
}

pub fn refresh(call: &Call) -> Answer {
    let path = text(call, "itemPath")?;
    change(call, move |app| {
        app.rss.request_refresh(&path);
        (Ok(()), app.rss_tick())
    })
}

// ───────────────────────────── 自動下載規則 ─────────────────────────────

/// 改規則清單，存檔後重新套用到未讀的文章。
fn change_rules(call: &Call, work: impl FnOnce(&mut Vec<Rule>) -> Result<(), BackendError> + Send + 'static) -> Answer {
    change(call, move |app| {
        if matches!(app.dialog, Some(Dialog::RssDownloader(_))) {
            let error = BackendError::new("桌面上正在編輯 RSS 規則", "請先關閉「RSS 下載器」的視窗再試");
            return (Err(error), Task::none());
        }
        let mut rules = app.rss.rules.clone();
        let result = work(&mut rules).and_then(|()| app.rss.set_rules(rules));
        if result.is_ok() {
            app.rss_process_unread();
        }
        (result, Task::none())
    })
}

fn missing() -> BackendError {
    BackendError::new("找不到這條規則", "請重新整理後再試")
}

fn taken(name: &str) -> BackendError {
    BackendError::new(format!("已經有「{name}」這條規則"), "請換一個名稱")
}

pub fn set_rule(call: &Call) -> Answer {
    let name = text(call, "ruleName")?.trim().to_string();
    if name.is_empty() {
        return Err(ApiError::bad_params("規則要有名稱"));
    }
    let Ok(Value::Object(definition)) = serde_json::from_str(call.params.need("ruleDef")?) else {
        return Err(ApiError::bad_params("ruleDef 要是一個物件"));
    };
    let rule = rule_from_json(&name, &definition);
    for (field, text) in [("標題要包含", &rule.must_contain), ("標題不能包含", &rule.must_not_contain)] {
        if crate::rss::rule::validate_expression(text, rule.use_regex).is_err() {
            return Err(ApiError::conflict(format!("「{field}」的寫法不正確，請檢查括號有沒有成對")));
        }
    }
    if !crate::rss::rule::is_valid_episode_filter(&rule.episode_filter) {
        return Err(ApiError::conflict("集數篩選的格式不正確，例如：1x2;8-15;5;30-;"));
    }
    change_rules(call, move |rules| {
        match rules.iter_mut().find(|r| r.name == name) {
            Some(old) => *old = rule,
            None => rules.push(rule),
        }
        Ok(())
    })
}

pub fn rename_rule(call: &Call) -> Answer {
    let (from, to) = (text(call, "ruleName")?, text(call, "newRuleName")?.trim().to_string());
    if to.is_empty() {
        return Err(ApiError::bad_params("規則要有名稱"));
    }
    change_rules(call, move |rules| {
        if from != to && rules.iter().any(|r| r.name == to) {
            return Err(taken(&to));
        }
        rules.iter_mut().find(|r| r.name == from).ok_or_else(missing)?.name = to;
        Ok(())
    })
}

pub fn clone_rule(call: &Call) -> Answer {
    let (from, to) = (text(call, "sourceName")?, text(call, "cloneName")?.trim().to_string());
    if to.is_empty() {
        return Err(ApiError::bad_params("規則要有名稱"));
    }
    change_rules(call, move |rules| {
        if rules.iter().any(|r| r.name == to) {
            return Err(taken(&to));
        }
        let copy = rules.iter().find(|r| r.name == from).cloned().ok_or_else(missing)?;
        rules.push(Rule { name: to, ..copy });
        Ok(())
    })
}

pub fn remove_rule(call: &Call) -> Answer {
    let name = text(call, "ruleName")?;
    change_rules(call, move |rules| {
        rules.retain(|r| r.name != name);
        Ok(())
    })
}

pub fn rules(call: &Call) -> Answer {
    let rules = call.on_desktop(|app| (app.rss.rules.clone(), Task::none()))?;
    Ok(Reply::Json(Value::Object(rules.iter().map(|r| (r.name.clone(), rule_to_json(r))).collect())))
}

pub fn export(call: &Call) -> Answer {
    let rules = call.on_desktop(|app| (app.rss.rules.clone(), Task::none()))?;
    let data = export_rules(&rules).into_bytes();
    Ok(Reply::File { name: "rss-downloader-rules.json".into(), kind: "application/json", data })
}

pub fn import(call: &Call) -> Answer {
    let [(_, data)] = call.params.files.as_slice() else {
        return Err(ApiError::bad_params("要剛好一個規則檔"));
    };
    let new = import_rules(&String::from_utf8_lossy(data)).map_err(ApiError::bad_params)?;
    change_rules(call, move |rules| {
        // 同名的換成檔案裡的，同 qBittorrent。
        rules.retain(|r| new.iter().all(|n| n.name != r.name));
        rules.extend(new);
        Ok(())
    })
}

pub fn matching_articles(call: &Call) -> Answer {
    let name = text(call, "ruleName")?;
    let found = call.on_desktop(move |app| {
        let rule = app.rss.rules.iter().find(|r| r.name == name);
        (rule.map(|r| app.rss.matching_articles(r)).unwrap_or_default(), Task::none())
    })?;
    Ok(Reply::Json(Value::Object(found.into_iter().map(|(feed, titles)| (feed, json!(titles))).collect())))
}
