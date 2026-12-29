// qbt-rs — 只執行一份（qBittorrent 的 ApplicationInstanceManager／LocalPeer）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 照 qBittorrent（commit d9aae7f）src/app/applicationinstancemanager.cpp、localpeer.cpp、
// application.cpp（processMessage、callMainInstance）與 cmdoptions.cpp 改寫：
//   - 資料資料夾裡的 `lockfile` 決定誰是第一份。拿到鎖的那一份在同一個資料夾的
//     `ipc-socket` 上等待；拿不到鎖的那一份把命令列上的 .torrent 檔與磁力連結送過去後結束。
//   - 訊息是「長度＋內容」，收到後回 "ack"；超過 65535 bytes 的丟掉；等待最多 5 秒，
//     連不上時隔 250 毫秒再試一次（同 LocalPeer::sendMessage）。
//   - 空的訊息表示「把視窗叫出來」（同 Application::processMessage）。
//   - 存在的檔案先轉成完整路徑再送（同 cmdoptions.cpp：exists() ? absoluteFilePath() : arg）。
// 和原版不同：
//   - 鎖用作業系統的檔案鎖（flock；程式當掉時系統會自己放開），不必像 QLockFile 處理殘留的鎖檔。
//   - 內容是 JSON 字串陣列（原版用 "|" 接起來，路徑裡有 "|" 時會分錯）。
//   - Windows 還沒有 IPC（標準函式庫沒有 named pipe）：拿不到鎖時只說明已經在執行，不轉送。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2026  Vladimir Golovnev <glassez@yandex.ru>
// Copyright (C) 2019-2026  Mike Tzou (Chocobo1)
//
// This program is free software; you can redistribute it and/or
// modify it under the terms of the GNU General Public License
// as published by the Free Software Foundation; either version 2
// of the License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, write to the Free Software
// Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA  02110-1301, USA.
//
// In addition, as a special exception, the copyright holders give permission to
// link this program with the OpenSSL project's "OpenSSL" library (or with
// modified versions of it that use the same license as the "OpenSSL" library),
// and distribute the linked executables. You must obey the GNU General Public
// License in all respects for all of the code used other than "OpenSSL".  If you
// modify file(s), you may extend this exception to your version of the file(s),
// but you are not obligated to do so. If you do not wish to do so, delete this
// exception statement from your version.
//
// localpeer.cpp 裡 Qt Solutions 部分的原始版權聲明：
//
// Copyright (C) 2013 Digia Plc and/or its subsidiary(-ies).
// Contact: http://www.qt-project.org/legal
//
// This file is part of the Qt Solutions component.
//
// You may use this file under the terms of the BSD license as follows:
//
// "Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are
// met:
//   * Redistributions of source code must retain the above copyright
//     notice, this list of conditions and the following disclaimer.
//   * Redistributions in binary form must reproduce the above copyright
//     notice, this list of conditions and the following disclaimer in
//     the documentation and/or other materials provided with the
//     distribution.
//   * Neither the name of Digia Plc and its Subsidiary(-ies) nor the names
//     of its contributors may be used to endorse or promote products derived
//     from this software without specific prior written permission.
//
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
// "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
// LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
// A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
// OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
// LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
// DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
// THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use iced::Subscription;

/// 一則訊息最大的長度（同 LocalPeer 的 MAX_MESSAGE_SIZE）。
pub const MAX_MESSAGE_SIZE: usize = 65535;
const ACK: &[u8] = b"ack";
const LOCK_FILE: &str = "lockfile";
#[cfg(unix)]
const SOCKET_FILE: &str = "ipc-socket";
/// 送訊息時最多等多久（同 ApplicationInstanceManager::sendMessage 的預設值）。
const TIMEOUT: Duration = Duration::from_secs(5);

/// `acquire` 的結果。
#[derive(Debug)]
pub enum Instance {
    /// 這是第一份：鎖已經拿到，`install` 之後 `subscription` 會收到其他份送來的參數。
    First(Guard),
    /// 已經有一份在執行，參數已經交給它。
    Forwarded,
}

/// 第一份持有的鎖與等待中的 socket。鎖要一直留著，程式結束時由作業系統放開。
#[derive(Debug)]
pub struct Guard {
    _lock: File,
    #[cfg(unix)]
    listener: Option<std::os::unix::net::UnixListener>,
    /// 沒辦法等待其他份時的原因（給記錄檔用）；這時仍然當第一份執行，同 qBittorrent。
    pub warning: Option<String>,
}

/// 用 `data_dir` 判斷是不是第一份；不是的話把 `sources` 交給第一份。
/// 錯誤訊息寫成「發生什麼事＋怎麼處理」。
pub fn acquire(data_dir: &Path, sources: &[String]) -> Result<Instance, String> {
    std::fs::create_dir_all(data_dir).map_err(|e| {
        format!("無法建立資料資料夾「{}」（{e}），請確認有寫入權限，或用 --data-dir 指定別的資料夾", data_dir.display())
    })?;
    let lock_path = data_dir.join(LOCK_FILE);
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|e| format!("無法開啟「{}」（{e}），請確認資料資料夾有寫入權限", lock_path.display()))?;
    match lock.try_lock() {
        Ok(()) => Ok(Instance::First(listen(lock, data_dir))),
        Err(TryLockError::WouldBlock) => forward(data_dir, sources).map(|()| Instance::Forwarded),
        Err(TryLockError::Error(e)) => {
            Err(format!("無法鎖定「{}」（{e}），請確認資料資料夾所在的磁碟支援檔案鎖", lock_path.display()))
        }
    }
}

/// 資料資料夾裡等待其他份連線的 socket。
#[cfg(unix)]
fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SOCKET_FILE)
}

#[cfg(unix)]
fn listen(lock: File, data_dir: &Path) -> Guard {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    let path = socket_path(data_dir);
    // 鎖在我們手上，留下來的 socket 檔一定是上次沒清掉的（同 LocalPeer 的 AddressInUseError 處理）。
    let _ = std::fs::remove_file(&path);
    match UnixListener::bind(&path) {
        Ok(listener) => {
            // 只有自己能連（同 QLocalServer::UserAccessOption）。
            let warning = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .err()
                .map(|e| format!("無法限制「{}」的權限：{e}", path.display()));
            Guard { _lock: lock, listener: Some(listener), warning }
        }
        Err(e) => Guard {
            _lock: lock,
            listener: None,
            warning: Some(format!(
                "無法在「{}」等待其他視窗開啟的 torrent（{e}）；從檔案管理員開啟的 torrent 要等這一份結束後才加得進來",
                path.display()
            )),
        },
    }
}

#[cfg(not(unix))]
fn listen(lock: File, _data_dir: &Path) -> Guard {
    Guard { _lock: lock, warning: None }
}

#[cfg(unix)]
fn forward(data_dir: &Path, sources: &[String]) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    let busy = || {
        format!(
            "qbt-rs 已經在執行（資料資料夾「{}」），但它沒有回應。請等它啟動完成後再試一次；一直這樣的話，請結束那一份再重新開啟",
            data_dir.display()
        )
    };
    let body = encode(sources).ok_or_else(|| "要加入的 torrent 太多，請分幾次開啟".to_string())?;
    let path = socket_path(data_dir);
    // 對方可能剛啟動、還沒開始等待：隔 250 毫秒再試一次（同 LocalPeer::sendMessage）。
    let mut stream = None;
    for attempt in 0..2 {
        match UnixStream::connect(&path) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(_) if attempt == 0 => std::thread::sleep(Duration::from_millis(250)),
            Err(_) => {}
        }
    }
    let mut stream = stream.ok_or_else(busy)?;
    stream.set_read_timeout(Some(TIMEOUT)).map_err(|_| busy())?;
    stream.set_write_timeout(Some(TIMEOUT)).map_err(|_| busy())?;
    stream.write_all(&(body.len() as u32).to_be_bytes()).map_err(|_| busy())?;
    stream.write_all(&body).map_err(|_| busy())?;
    let mut ack = [0u8; ACK.len()];
    stream.read_exact(&mut ack).map_err(|_| busy())?;
    if ack != ACK {
        return Err(busy());
    }
    Ok(())
}

#[cfg(not(unix))]
fn forward(data_dir: &Path, _sources: &[String]) -> Result<(), String> {
    Err(format!(
        "qbt-rs 已經在執行（資料資料夾「{}」）。這個平台還不能把 torrent 交給執行中的那一份，請從它的「檔案」選單加入",
        data_dir.display()
    ))
}

/// 訊息內容：JSON 字串陣列。太長時回傳 None。
pub fn encode(sources: &[String]) -> Option<Vec<u8>> {
    let body = serde_json::to_vec(sources).ok()?;
    (body.len() <= MAX_MESSAGE_SIZE).then_some(body)
}

/// 解析收到的內容；格式不對時回傳 None（那則訊息丟掉）。
pub fn decode(body: &[u8]) -> Option<Vec<String>> {
    serde_json::from_slice(body).ok()
}

/// 存在的檔案轉成完整路徑（另一份的目前資料夾不一樣）；磁力連結與網址照原樣。
pub fn absolute_sources(sources: &[String]) -> Vec<String> {
    sources
        .iter()
        .map(|s| {
            let path = Path::new(s);
            if path.exists() {
                std::path::absolute(path).map(|p| p.display().to_string()).unwrap_or_else(|_| s.clone())
            } else {
                s.clone()
            }
        })
        .collect()
}

// ───────────────────────────── 第一份：接收 ─────────────────────────────

/// 第一份的鎖與 socket，`install` 後一直留到程式結束。
static GUARD: Mutex<Option<Guard>> = Mutex::new(None);

/// `install` 時 socket 有沒有開起來（`subscription` 把它拿走之後也維持 true，訂閱才不會被取消）。
static LISTENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 留住鎖；之後 `subscription` 會開始接收其他份送來的參數。
pub fn install(guard: Guard) {
    #[cfg(unix)]
    LISTENING.store(guard.listener.is_some(), std::sync::atomic::Ordering::Relaxed);
    *GUARD.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(guard);
}

/// 有沒有在等待其他份（`install` 過，而且 socket 有開起來）。
pub fn listening() -> bool {
    LISTENING.load(std::sync::atomic::Ordering::Relaxed)
}

/// 其他份送來的參數（空的表示只要把視窗叫出來）。
pub fn subscription() -> Subscription<Vec<String>> {
    Subscription::run(run)
}

#[cfg(unix)]
fn run() -> impl iced::futures::Stream<Item = Vec<String>> {
    use iced::futures::SinkExt;
    iced::stream::channel(16, async |mut output| {
        let listener = GUARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
            .and_then(|g| g.listener.take())
            .and_then(|l| l.set_nonblocking(true).ok().map(|()| l))
            .and_then(|l| tokio::net::UnixListener::from_std(l).ok());
        let Some(listener) = listener else {
            return;
        };
        let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(serve(listener, sender));
        while let Some(sources) = received.recv().await {
            if output.send(sources).await.is_err() {
                break;
            }
        }
    })
}

#[cfg(not(unix))]
fn run() -> impl iced::futures::Stream<Item = Vec<String>> {
    iced::futures::stream::empty()
}

/// 接受連線；每個連線讀一則訊息、回 "ack"，把內容交給 `sender`。
#[cfg(unix)]
pub async fn serve(listener: tokio::net::UnixListener, sender: tokio::sync::mpsc::UnboundedSender<Vec<String>>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            // 例如暫時開不了更多檔案：等一下再繼續接受。
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        };
        let sender = sender.clone();
        tokio::spawn(async move {
            if let Ok(Ok(Some(sources))) = tokio::time::timeout(TIMEOUT, receive(stream)).await {
                let _ = sender.send(sources);
            }
        });
    }
}

#[cfg(unix)]
async fn receive(mut stream: tokio::net::UnixStream) -> std::io::Result<Option<Vec<String>>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let len = stream.read_u32().await? as usize;
    if len > MAX_MESSAGE_SIZE {
        // 太長的丟掉（同 LocalPeer::receivedConnection）。
        return Ok(None);
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).await?;
    let Some(sources) = decode(&body) else {
        return Ok(None);
    };
    stream.write_all(ACK).await?;
    Ok(Some(sources))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn temp(name: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("qbt-instance-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        TempDir(p)
    }

    #[test]
    fn message_round_trip_and_size_limit() {
        let sources = vec!["/路徑/有|直線.torrent".to_string(), "magnet:?xt=urn:btih:abc".to_string()];
        assert_eq!(decode(&encode(&sources).unwrap()).unwrap(), sources, "路徑裡的 | 不會分錯");
        assert_eq!(decode(&encode(&[]).unwrap()).unwrap(), Vec::<String>::new(), "空的＝叫出視窗");
        assert!(encode(&["x".repeat(MAX_MESSAGE_SIZE)]).is_none(), "超過 65535 bytes 不送");
        assert!(decode(b"not json").is_none());
    }

    #[test]
    fn existing_files_become_absolute() {
        let dir = temp("abs");
        std::fs::create_dir_all(&dir.0).unwrap();
        let file = dir.0.join("a.torrent");
        std::fs::write(&file, b"x").unwrap();
        let cwd = std::env::current_dir().unwrap();
        let relative = pathdiff(&file, &cwd);
        let out = absolute_sources(&[relative, "magnet:?xt=urn:btih:abc".into(), "不存在.torrent".into()]);
        assert_eq!(Path::new(&out[0]).canonicalize().unwrap(), file.canonicalize().unwrap());
        assert!(Path::new(&out[0]).is_absolute());
        assert_eq!(out[1], "magnet:?xt=urn:btih:abc", "磁力連結照原樣");
        assert_eq!(out[2], "不存在.torrent", "不存在的照原樣（同 cmdoptions.cpp）");
    }

    /// 從 `base` 到 `path` 的相對路徑（測試用的簡單版本：用很多個 ..）。
    fn pathdiff(path: &Path, base: &Path) -> String {
        let ups = base.components().count() - 1;
        let mut rel = PathBuf::new();
        for _ in 0..ups {
            rel.push("..");
        }
        rel.push(path.strip_prefix("/").unwrap());
        rel.display().to_string()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn second_instance_forwards_to_the_first() {
        let dir = temp("forward");
        let Instance::First(mut guard) = acquire(&dir.0, &[]).unwrap() else { panic!("第一份要拿到鎖") };
        assert!(guard.warning.is_none(), "{:?}", guard.warning);
        let mode =
            std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(socket_path(&dir.0)).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600, "只有自己能連");

        let listener = guard.listener.take().unwrap();
        listener.set_nonblocking(true).unwrap();
        let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(serve(tokio::net::UnixListener::from_std(listener).unwrap(), sender));

        // 第二份（同一個資料資料夾）：拿不到鎖，把參數交出去。
        let data_dir = dir.0.clone();
        let sent = vec!["magnet:?xt=urn:btih:abc".to_string()];
        let forwarded = {
            let sent = sent.clone();
            tokio::task::spawn_blocking(move || acquire(&data_dir, &sent)).await.unwrap().unwrap()
        };
        assert!(matches!(forwarded, Instance::Forwarded));
        assert_eq!(received.recv().await.unwrap(), sent);

        // 沒有參數：送空的（叫出視窗）。
        let data_dir = dir.0.clone();
        tokio::task::spawn_blocking(move || acquire(&data_dir, &[])).await.unwrap().unwrap();
        assert_eq!(received.recv().await.unwrap(), Vec::<String>::new());

        // 太長、格式不對的訊息丟掉，連線也不回 ack。
        {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut s = tokio::net::UnixStream::connect(socket_path(&dir.0)).await.unwrap();
            s.write_all(b"\0\0\0\x08not json").await.unwrap();
            let mut buf = Vec::new();
            s.read_to_end(&mut buf).await.unwrap();
            assert!(buf.is_empty());
        }

        // 第一份結束（鎖放開）之後，下一份又是第一份；留下來的 socket 檔不影響。
        drop(guard);
        let Instance::First(again) = acquire(&dir.0, &[]).unwrap() else { panic!("鎖放開後要能再拿到") };
        assert!(again.warning.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn locked_but_nobody_answers() {
        let dir = temp("silent");
        // 拿著鎖但沒有在等待（例如還在啟動）：第二份說明狀況，不會卡住。
        let Instance::First(mut guard) = acquire(&dir.0, &[]).unwrap() else { panic!() };
        drop(guard.listener.take());
        let error = acquire(&dir.0, &[]).unwrap_err();
        assert!(error.contains("已經在執行") && error.contains("沒有回應"), "{error}");
    }
}
