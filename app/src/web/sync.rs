// qbt-rs — WebUI API 的 `sync/…`：只給有變的資料
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 協定同 qBittorrent（commit d9aae7f）src/webui/api/synccontroller.cpp：
//   Copyright (C) 2018-2025  Vladimir Golovnev <glassez@yandex.ru>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）
//
// 對方每次帶著上次收到的回應編號（`rid`）。回應可能遺失，所以記兩份：對方確認收到的，和剛送出去還沒確認的。
// 差別一律和確認過的那一份比；編號對不上（例如重新整理網頁）就給完整的資料（`full_update`）。

use std::sync::Arc;

use serde_json::{json, Value};

use super::serialize::{self, Object};
use super::view::{Item, View};

/// 一個工作階段的同步狀態。
#[derive(Default)]
pub struct State {
    main: Track<Main>,
    peers: Track<Value>,
}

/// 送出過的資料。
struct Track<T> {
    accepted: Option<(u32, T)>,
    sent: Option<(u32, T)>,
}

impl<T> Default for Track<T> {
    fn default() -> Self {
        Track { accepted: None, sent: None }
    }
}

impl<T> Track<T> {
    /// 對方確認的是 `rid`：回傳可以拿來比較的那一份，以及這次回應的編號。
    fn accept(&mut self, rid: u32) -> (Option<&T>, u32) {
        let next = self.sent.as_ref().map_or(0, |(id, _)| *id) % 1_000_000 + 1;
        if rid > 0 && self.sent.as_ref().is_some_and(|(id, _)| *id == rid) {
            self.accepted = self.sent.take();
        }
        (self.accepted.as_ref().filter(|(id, _)| rid > 0 && *id == rid).map(|(_, data)| data), next)
    }
}

/// `sync/maindata` 的內容。
pub struct Main {
    pub view: Arc<View>,
    /// 名稱 → 設定。
    pub categories: Object,
    pub tags: Vec<String>,
    pub server: Object,
}

fn torrents_diff(old: &[Arc<Item>], new: &[Arc<Item>]) -> (Object, Vec<Value>) {
    let (mut changed, mut removed) = (Object::new(), Vec::new());
    let mut old = old.iter().peekable();
    for item in new {
        let id = item.torrent.id.as_str();
        while let Some(gone) = old.next_if(|o| o.torrent.id.as_str() < id) {
            removed.push(gone.torrent.id.as_str().into());
        }
        let before = old.next_if(|o| o.torrent.id.as_str() == id);
        if before.is_some_and(|b| Arc::ptr_eq(b, item)) {
            continue;
        }
        let mut fields = serialize::torrent(item);
        if let Some(before) = before {
            let before = serialize::torrent(before);
            fields.retain(|name, value| before.get(name) != Some(value));
        }
        if !fields.is_empty() {
            changed.insert(id.to_string(), fields.into());
        }
    }
    removed.extend(old.map(|gone| Value::from(gone.torrent.id.as_str())));
    (changed, removed)
}

/// 兩份「名稱 → 值」的差別；值是物件的只留有變的欄位。
fn object_diff(old: &Object, new: &Object) -> (Object, Vec<Value>) {
    let mut changed = Object::new();
    for (name, value) in new {
        match (old.get(name), value) {
            (Some(before), value) if before == value => {}
            (Some(Value::Object(before)), Value::Object(now)) => {
                let fields: Object = now
                    .iter()
                    .filter(|(k, v)| before.get(*k) != Some(v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                changed.insert(name.clone(), fields.into());
            }
            _ => {
                changed.insert(name.clone(), value.clone());
            }
        }
    }
    let removed = old.keys().filter(|name| !new.contains_key(*name)).map(|name| name.as_str().into()).collect();
    (changed, removed)
}

/// 空的不放。
fn put(out: &mut Object, name: &str, (changed, removed): (Object, Vec<Value>)) {
    if !changed.is_empty() {
        out.insert(name.into(), changed.into());
    }
    if !removed.is_empty() {
        out.insert(format!("{name}_removed"), removed.into());
    }
}

impl State {
    pub fn maindata(&mut self, rid: u32, now: Main) -> Object {
        let (before, next) = self.main.accept(rid);
        let mut out = Object::new();
        out.insert("rid".into(), next.into());
        let empty = Main { view: Arc::default(), categories: Object::new(), tags: Vec::new(), server: Object::new() };
        if before.is_none() {
            out.insert("full_update".into(), true.into());
        }
        let old = before.unwrap_or(&empty);

        put(&mut out, "torrents", torrents_diff(&old.view.items, &now.view.items));
        put(&mut out, "categories", object_diff(&old.categories, &now.categories));
        put(&mut out, "server_state", (object_diff(&old.server, &now.server).0, Vec::new()));
        let only_in = |a: &[String], b: &[String]| -> Vec<Value> {
            a.iter().filter(|t| !b.contains(t)).map(|t| t.as_str().into()).collect()
        };
        for (name, list) in [("tags", only_in(&now.tags, &old.tags)), ("tags_removed", only_in(&old.tags, &now.tags))] {
            if !list.is_empty() {
                out.insert(name.into(), list.into());
            }
        }
        if !Arc::ptr_eq(&old.view.trackers, &now.view.trackers) {
            let list =
                |view: &View| view.trackers.iter().map(|(url, ids)| (url.clone(), json!(ids))).collect::<Object>();
            put(&mut out, "trackers", object_diff(&list(&old.view), &list(&now.view)));
        }
        self.main.sent = Some((next, now));
        out
    }

    /// `sync/torrentPeers`：`key` 是 torrent，換了就重來。
    pub fn peers(&mut self, rid: u32, key: &str, peers: Object, show_flags: bool) -> Object {
        let now = json!({ "key": key, "peers": peers, "show_flags": show_flags });
        let (before, next) = self.peers.accept(rid);
        let before = before.filter(|b| b["key"] == now["key"]);
        let mut out = Object::new();
        out.insert("rid".into(), next.into());
        let none = Object::new();
        let old = before.and_then(|b| b["peers"].as_object()).unwrap_or(&none);
        if before.is_none() {
            out.insert("full_update".into(), true.into());
        }
        if before.is_none_or(|b| b["show_flags"] != now["show_flags"]) {
            out.insert("show_flags".into(), show_flags.into());
        }
        put(&mut out, "peers", object_diff(old, now["peers"].as_object().unwrap_or(&none)));
        self.peers.sent = Some((next, now));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Object {
        serialize::object(value)
    }

    fn main(server: Value, categories: Value, tags: &[&str]) -> Main {
        Main {
            view: Arc::default(),
            categories: object(categories),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            server: object(server),
        }
    }

    #[test]
    fn only_changes_since_the_accepted_answer() {
        let mut state = State::default();
        let first =
            state.maindata(0, main(json!({"a": 1, "b": 2}), json!({"x": {"name": "x", "savePath": ""}}), &["t"]));
        assert_eq!(
            Value::from(first),
            json!({"rid": 1, "full_update": true, "server_state": {"a": 1, "b": 2},
                "categories": {"x": {"name": "x", "savePath": ""}}, "tags": ["t"]})
        );
        let second =
            state.maindata(1, main(json!({"a": 1, "b": 3}), json!({"x": {"name": "x", "savePath": "/p"}}), &["u"]));
        assert_eq!(
            Value::from(second),
            json!({"rid": 2, "server_state": {"b": 3}, "categories": {"x": {"savePath": "/p"}},
                "tags": ["u"], "tags_removed": ["t"]})
        );
        // 第 2 個回應遺失了，對方還停在 1：和 1 比，不是和 2 比。
        let again = state.maindata(1, main(json!({"a": 1, "b": 3}), json!({}), &["u"]));
        assert_eq!(
            Value::from(again),
            json!({"rid": 3, "server_state": {"b": 3}, "categories_removed": ["x"], "tags": ["u"], "tags_removed": ["t"]})
        );
        let quiet = state.maindata(3, main(json!({"a": 1, "b": 3}), json!({}), &["u"]));
        assert_eq!(Value::from(quiet), json!({"rid": 4}));
        // 不認得的編號：全部。
        for rid in [0, 1, 99] {
            assert_eq!(state.maindata(rid, main(json!({"a": 1}), json!({}), &[]))["full_update"], true, "{rid}");
        }
    }

    #[test]
    fn peers_start_over_for_another_torrent() {
        let mut state = State::default();
        let peer = |up: u32| object(json!({"1.2.3.4:5": {"up_speed": up, "client": "x"}}));
        state.peers(0, "a", peer(1), true);
        let same = state.peers(1, "a", peer(2), true);
        assert_eq!(Value::from(same), json!({"rid": 2, "peers": {"1.2.3.4:5": {"up_speed": 2}}}));
        let gone = state.peers(2, "a", Object::new(), true);
        assert_eq!(Value::from(gone), json!({"rid": 3, "peers_removed": ["1.2.3.4:5"]}));
        assert_eq!(state.peers(3, "b", peer(1), true)["full_update"], true);
    }
}
