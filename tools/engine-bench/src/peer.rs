// qbt-rs — engine-bench 的 rqbit 端（自己當子行程執行）。協定同 lt_peer.py，改一邊要改另一邊：
// 參數是一個 JSON（PeerConfig），標準輸出一行一個 JSON（Event）；標準輸入關閉就結束，所以主程式
// 不管怎麼結束都不會留下子行程。
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{BufRead, Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use librqbit::{
    AddTorrent, AddTorrentOptions, ConnectionOptions, EncryptionPolicy, ListenerMode, ListenerOptions, ManagedTorrent,
    Session, SessionOptions, SessionPersistenceConfig,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Seed,
    /// 下載；資料夾裡已經有全部的內容時就是檢查檔案。
    Get,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Encryption {
    Disabled,
    Enabled,
    Required,
}

/// 連線用哪一種協定；另一種關閉。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Tcp,
    Utp,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PeerConfig {
    pub role: Role,
    pub torrent: PathBuf,
    pub dir: PathBuf,
    /// 續傳資料放這裡（rqbit；同 qbt-rs，下載時會寫）。
    pub state: PathBuf,
    pub peers: Vec<SocketAddr>,
    pub encryption: Encryption,
    pub transport: Transport,
    /// 做種：在一個行程裡開幾個 session，每個是一個 peer。
    pub sessions: usize,
    /// 每個 session 的上傳上限（bytes/s），0 不限。
    pub upload_limit: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "event")]
pub enum Event {
    /// 可以開始了。下載端收到一行輸入才開始。
    Ready { ports: Vec<u16> },
    /// 下載完並檢查過；時間與 CPU 從收到那一行算起。
    Done { seconds: f64, cpu: f64 },
    /// 做種端每收到一行輸入就回報到目前為止用的 CPU 秒數。
    Cpu { cpu: f64 },
}

fn say(event: &Event) -> Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", serde_json::to_string(event)?)?;
    Ok(out.flush()?)
}

/// 這個行程用掉的 CPU 秒數。
#[cfg(unix)]
fn cpu_seconds() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `t` 是有效的指標；失敗時維持 0。
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

#[cfg(not(unix))]
fn cpu_seconds() -> f64 {
    0.0
}

/// 設定同 qbt-rs（app/src/backend/engine/session.rs），只有網路探索關閉、只走本機。
async fn session(cfg: &PeerConfig, persistence: bool) -> Result<Arc<Session>> {
    let options = SessionOptions {
        dht: None,
        fastresume: persistence,
        persistence: persistence.then(|| SessionPersistenceConfig::Json { folder: Some(cfg.state.clone()) }),
        listen: Some(ListenerOptions {
            mode: match cfg.transport {
                Transport::Tcp => ListenerMode::TcpOnly,
                Transport::Utp => ListenerMode::UtpOnly,
            },
            listen_addr: ([127, 0, 0, 1], 0).into(),
            ..ListenerOptions::default()
        }),
        connect: Some(ConnectionOptions {
            enable_tcp: cfg.transport == Transport::Tcp,
            encryption: match cfg.encryption {
                Encryption::Disabled => EncryptionPolicy::Disabled,
                Encryption::Enabled => EncryptionPolicy::Enabled,
                Encryption::Required => EncryptionPolicy::Required,
            },
            ..ConnectionOptions::default()
        }),
        disable_local_service_discovery: true,
        disable_trackers: true,
        ..SessionOptions::default()
    };
    let session = Session::new_with_opts(cfg.dir.clone(), options).await?;
    session.set_upload_slots(Some(20), Some(4));
    session.ratelimits.set_upload_bps(std::num::NonZeroU32::new(cfg.upload_limit));
    Ok(session)
}

async fn add(session: &Arc<Session>, cfg: &PeerConfig, torrent: Vec<u8>) -> Result<Arc<ManagedTorrent>> {
    let options = AddTorrentOptions {
        overwrite: true,
        output_folder: Some(cfg.dir.to_str().context("資料夾名稱不是 UTF-8")?.to_string()),
        initial_peers: Some(cfg.peers.clone()),
        ..AddTorrentOptions::default()
    };
    let torrent = session.add_torrent(AddTorrent::from_bytes(torrent), Some(options)).await?;
    let torrent = torrent.into_handle().context("沒有加入 torrent")?;
    torrent.wait_until_completed().await?;
    Ok(torrent)
}

fn port(session: &Session) -> Result<u16> {
    Ok(session.listen_addr().context("沒有監聽")?.port())
}

pub fn run(config: &str) -> Result<()> {
    let cfg: PeerConfig = serde_json::from_str(config)?;
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let torrent = std::fs::read(&cfg.torrent)?;
    let mut input = std::io::stdin().lock();
    match cfg.role {
        Role::Seed => {
            let mut sessions = Vec::new();
            for _ in 0..cfg.sessions {
                let s = rt.block_on(session(&cfg, false))?;
                rt.block_on(add(&s, &cfg, torrent.clone()))?;
                sessions.push(s);
            }
            say(&Event::Ready { ports: sessions.iter().map(|s| port(s)).collect::<Result<_>>()? })?;
            for line in input.lines() {
                line?;
                say(&Event::Cpu { cpu: cpu_seconds() })?;
            }
        }
        Role::Get => {
            let s = rt.block_on(session(&cfg, true))?;
            say(&Event::Ready { ports: vec![port(&s)?] })?;
            if input.read_line(&mut String::new())? == 0 {
                return Ok(());
            }
            let (start, cpu) = (Instant::now(), cpu_seconds());
            rt.block_on(add(&s, &cfg, torrent))?;
            say(&Event::Done { seconds: start.elapsed().as_secs_f64(), cpu: cpu_seconds() - cpu })?;
            input.read_to_end(&mut Vec::new())?;
            rt.block_on(s.stop());
        }
    }
    rt.shutdown_timeout(std::time::Duration::from_secs(2));
    Ok(())
}
