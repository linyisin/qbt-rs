// qbt-rs — WebUI API：全域的傳輸資料與限速
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent（commit d9aae7f）src/webui/api/transfercontroller.cpp、synccontroller.cpp 的 `getTransferInfo`：
//   Copyright (C) 2018  Vladimir Golovnev <glassez@yandex.ru>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）

use serde_json::json;

use super::super::serialize::{object, Object};
use super::{done, Answer, ApiError, Call, Reply};
use crate::backend::{Command, DiskStatistics, SpeedSettings, TorrentBackend};
use crate::model::{ConnectionStatus, SessionStats};

fn base(s: &SessionStats) -> Object {
    let (v4, v6) = match s.external_ip.as_deref() {
        Some(ip) if ip.contains(':') => ("", ip),
        other => (other.unwrap_or_default(), ""),
    };
    object(json!({
        "dl_info_speed": s.download_rate,
        "dl_info_data": s.session_downloaded,
        "up_info_speed": s.upload_rate,
        "up_info_data": s.session_uploaded,
        "dl_rate_limit": s.download_limit,
        "up_rate_limit": s.upload_limit,
        "last_external_address_v4": v4,
        "last_external_address_v6": v6,
        "dht_nodes": s.dht_nodes.unwrap_or(0),
        "connection_status": match s.connection_status {
            ConnectionStatus::Connected => "connected",
            ConnectionStatus::Firewalled => "firewalled",
            ConnectionStatus::Disconnected => "disconnected",
        },
    }))
}

/// `sync/maindata` 的 `server_state`。
pub fn server_state(backend: &dyn TorrentBackend, s: &SessionStats) -> Object {
    let mut state = base(s);
    let stats = backend.statistics().unwrap_or_default();
    let (down, up) = (stats.all_time_download, stats.all_time_upload);
    let overload = |waiting| {
        let percent = DiskStatistics::overload(waiting, stats.connected_peers);
        if percent > 0.0 {
            format!("{percent:.2}")
        } else {
            "0".into()
        }
    };
    state.extend(object(json!({
        "alltime_dl": down,
        "alltime_ul": up,
        "global_ratio": if down > 0 && up > 0 { format!("{:.2}", up as f64 / down as f64) } else { "-".into() },
        "total_wasted_session": stats.session_waste,
        "total_peer_connections": stats.connected_peers,
        "read_cache_hits": "0",
        "total_buffers_size": stats.disk.buffered_bytes,
        "write_cache_overload": overload(stats.disk.peers_waiting_to_write),
        "read_cache_overload": overload(stats.disk.peers_waiting_to_read),
        "queued_io_jobs": stats.disk.queued_jobs,
        "average_time_queue": stats.disk.average_job_micros,
        "total_queued_size": stats.disk.queued_bytes,
        "request_latency": stats.disk.request_latency_micros,
        "queued_tracker_announces": stats.queued_tracker_announces,
        "free_space_on_disk": s.free_space.unwrap_or(0),
        "queueing": backend.queue_settings().is_some_and(|q| q.enabled),
        "refresh_interval": 1500,
        "use_alt_speed_limits": s.alt_speed_enabled,
    })));
    state
}

fn session(call: &Call) -> SessionStats {
    call.context.view.view().1
}

pub fn info(call: &Call) -> Answer {
    Ok(Reply::Json(base(&session(call)).into()))
}

/// 目前生效的（替代速率開著時是替代的），同 qBittorrent `downloadSpeedLimit`。
pub fn download_limit(call: &Call) -> Answer {
    Ok(Reply::Text(session(call).download_limit.to_string()))
}

pub fn upload_limit(call: &Call) -> Answer {
    Ok(Reply::Text(session(call).upload_limit.to_string()))
}

/// 0 或負數是不限制。
fn limit(call: &Call, name: &str) -> Result<u64, ApiError> {
    call.params.need(name)?;
    Ok(call.params.number::<i64>(name).unwrap_or(0).max(0) as u64)
}

pub fn set_download_limit(call: &Call) -> Answer {
    call.context.backend.execute(Command::SetGlobalDownloadLimit(limit(call, "limit")?))?;
    done()
}

pub fn set_upload_limit(call: &Call) -> Answer {
    call.context.backend.execute(Command::SetGlobalUploadLimit(limit(call, "limit")?))?;
    done()
}

fn settings(call: &Call) -> Result<SpeedSettings, ApiError> {
    call.context.backend.speed_settings().ok_or_else(|| ApiError::conflict("目前的引擎沒有速度設定"))
}

pub fn speed_limits(call: &Call) -> Answer {
    let s = settings(call)?;
    Ok(Reply::Json(json!({
        "up_limit": s.upload,
        "dl_limit": s.download,
        "alt_up_limit": s.alt_upload,
        "alt_dl_limit": s.alt_download,
    })))
}

pub fn set_speed_limits(call: &Call) -> Answer {
    let speed = SpeedSettings {
        upload: limit(call, "up_limit")?,
        download: limit(call, "dl_limit")?,
        alt_upload: limit(call, "alt_up_limit")?,
        alt_download: limit(call, "alt_dl_limit")?,
        ..settings(call)?
    };
    call.context.backend.execute(Command::SetSpeedSettings(speed))?;
    done()
}

pub fn mode(call: &Call) -> Answer {
    Ok(Reply::Text(u8::from(session(call).alt_speed_enabled).to_string()))
}

pub fn set_mode(call: &Call) -> Answer {
    call.params.need("mode")?;
    let mode: i64 = call.params.number("mode").ok_or_else(|| ApiError::bad_params("mode 要是數字"))?;
    call.context.backend.execute(Command::SetAltSpeed(mode != 0))?;
    done()
}

pub fn toggle_mode(call: &Call) -> Answer {
    call.context.backend.execute(Command::SetAltSpeed(!session(call).alt_speed_enabled))?;
    done()
}

pub fn ban_peers(call: &Call) -> Answer {
    call.params.need("peers")?;
    let ips = call.params.list("peers").into_iter().filter_map(crate::backend::parse_peer_address);
    let ips: Vec<String> = ips.map(|address| address.ip().to_string()).collect();
    if !ips.is_empty() {
        call.context.backend.execute(Command::BanPeers(ips))?;
    }
    done()
}
