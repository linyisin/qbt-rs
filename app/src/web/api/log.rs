// qbt-rs — WebUI API：執行紀錄
// SPDX-License-Identifier: GPL-3.0-or-later

use serde_json::{json, Value};

use super::{Answer, Call, Reply};
use crate::log::{self, MsgType};

pub fn main(call: &Call) -> Answer {
    let wanted = |name| call.params.bool(name).unwrap_or(true);
    let show = [wanted("normal"), wanted("info"), wanted("warning"), wanted("critical")];
    let index = |kind| MsgType::ALL.iter().position(|k| *k == kind).unwrap_or(0);
    let messages = log::messages(call.params.number("last_known_id"));
    let list = messages.iter().filter(|m| show[index(m.kind)]).map(|m| {
        // 類型是 1、2、4、8（qBittorrent `Log::MsgType`）。
        json!({ "id": m.id, "timestamp": m.timestamp, "type": 1 << index(m.kind), "message": m.text })
    });
    Ok(Reply::Json(list.collect::<Vec<Value>>().into()))
}

pub fn peers(call: &Call) -> Answer {
    let peers = log::peers(call.params.number("last_known_id"));
    let list = peers
        .iter()
        .map(|p| json!({ "id": p.id, "timestamp": p.timestamp, "ip": p.ip, "blocked": p.blocked, "reason": p.reason }));
    Ok(Reply::Json(list.collect::<Vec<Value>>().into()))
}
