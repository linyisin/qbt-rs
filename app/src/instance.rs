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
//   - Windows 用具名管道（同 QLocalServer），名稱由資料資料夾的路徑算出來。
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
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use iced::Subscription;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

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

/// 等待其他份的地方：Unix 是已經開好的 socket；Windows 是管道的名稱（管道要在 tokio 裡建立）。
#[cfg(unix)]
type Listener = std::os::unix::net::UnixListener;
#[cfg(windows)]
type Listener = String;

/// 第一份持有的鎖與等待中的 socket。鎖要一直留著，程式結束時由作業系統放開。
#[derive(Debug)]
pub struct Guard {
    _lock: File,
    listener: Option<Listener>,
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

/// 資料資料夾裡等待其他份連線的 socket。作業系統限制 socket 路徑的長度（Linux 108、macOS 104 bytes），
/// 資料夾太深時改放在使用者自己的執行期資料夾。
#[cfg(unix)]
fn socket_path(data_dir: &Path) -> PathBuf {
    const MAX: usize = 100;
    let path = data_dir.join(SOCKET_FILE);
    if path.as_os_str().len() <= MAX {
        return path;
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    runtime.join(unique_name(data_dir))
}

/// 每個資料資料夾一個管道。
#[cfg(any(windows, test))]
fn pipe_name(data_dir: &Path) -> String {
    format!(r"\\.\pipe\{}", unique_name(data_dir))
}

/// 由資料資料夾的路徑算出的名稱。Windows 的路徑不分大小寫；用 FNV-1a 是因為新舊版本要算出同一個名稱
/// （標準函式庫的雜湊不保證）。
fn unique_name(data_dir: &Path) -> String {
    let path = data_dir.canonicalize().unwrap_or_else(|_| PathBuf::from(data_dir));
    let hash = path
        .to_string_lossy()
        .to_lowercase()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("qbt-rs-{hash:016x}")
}

#[cfg(unix)]
fn listen(lock: File, data_dir: &Path) -> Guard {
    use std::os::unix::fs::PermissionsExt;
    let path = socket_path(data_dir);
    // 鎖在我們手上，留下來的 socket 檔一定是上次沒清掉的（同 LocalPeer 的 AddressInUseError 處理）。
    let _ = std::fs::remove_file(&path);
    match Listener::bind(&path) {
        Ok(listener) => {
            // 只有自己能連（同 QLocalServer::UserAccessOption）。
            let warning = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .err()
                .map(|e| format!("無法限制「{}」的權限：{e}", path.display()));
            Guard { _lock: lock, listener: Some(listener), warning }
        }
        Err(e) => Guard { _lock: lock, listener: None, warning: Some(listen_warning(&path.display().to_string(), &e)) },
    }
}

#[cfg(windows)]
fn listen(lock: File, data_dir: &Path) -> Guard {
    Guard { _lock: lock, listener: Some(pipe_name(data_dir)), warning: None }
}

fn listen_warning(at: &str, e: &std::io::Error) -> String {
    format!("無法在「{at}」等待其他視窗開啟的 torrent（{e}）；從檔案管理員開啟的 torrent 要等這一份結束後才加得進來")
}

/// 連到第一份。對方可能剛啟動、還沒開始等待：隔 250 毫秒再試一次（同 LocalPeer::sendMessage）。
#[cfg(unix)]
fn connect(data_dir: &Path) -> std::io::Result<std::os::unix::net::UnixStream> {
    let path = socket_path(data_dir);
    let stream = std::os::unix::net::UnixStream::connect(&path).or_else(|_| {
        std::thread::sleep(Duration::from_millis(250));
        std::os::unix::net::UnixStream::connect(&path)
    })?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(stream)
}

/// 連到第一份。Windows 的管道要等介面跑起來才建立，也可能正忙著接另一份，所以一直試到時間到。
#[cfg(windows)]
fn connect(data_dir: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::{
        Storage::FileSystem::SECURITY_IDENTIFICATION,
        UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY},
    };
    // 使用者剛點了檔案，這一份有權把視窗叫到前面：把這個權利讓給第一份。
    // SAFETY: 沒有指標參數。
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let name = pipe_name(data_dir);
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        // SECURITY_IDENTIFICATION：萬一管道是別的程式開的，它也不能冒用我們的身分。
        match OpenOptions::new().read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION).open(&name) {
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            result => return result,
        }
    }
}

/// 送一則訊息並等 "ack"。
fn exchange(mut stream: impl Read + Write, body: &[u8]) -> std::io::Result<()> {
    // 一次寫完：Windows 的管道把每次寫入當成一段。
    let mut message = (body.len() as u32).to_be_bytes().to_vec();
    message.extend_from_slice(body);
    stream.write_all(&message)?;
    let mut ack = [0u8; ACK.len()];
    stream.read_exact(&mut ack)?;
    if ack == ACK {
        Ok(())
    } else {
        Err(std::io::ErrorKind::InvalidData.into())
    }
}

fn forward(data_dir: &Path, sources: &[String]) -> Result<(), String> {
    let body = encode(sources).ok_or_else(|| "要加入的 torrent 太多，請分幾次開啟".to_string())?;
    let (done, result) = std::sync::mpsc::channel();
    let dir = data_dir.to_path_buf();
    // 在另一個執行緒做，時間到就放棄：Windows 的管道沒有逾時設定。
    std::thread::spawn(move || {
        let _ = done.send(connect(&dir).and_then(|stream| exchange(stream, &body)));
    });
    match result.recv_timeout(TIMEOUT * 2) {
        Ok(Ok(())) => Ok(()),
        _ => Err(format!(
            "qbt-rs 已經在執行（資料資料夾「{}」），但它沒有回應。請等它啟動完成後再試一次；一直這樣的話，請結束那一份再重新開啟",
            data_dir.display()
        )),
    }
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

fn run() -> impl iced::futures::Stream<Item = Vec<String>> {
    use iced::futures::SinkExt;
    iced::stream::channel(16, async |mut output| {
        let listener =
            GUARD.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut().and_then(|g| g.listener.take());
        let Some(listener) = listener else {
            return;
        };
        let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            if let Err(e) = serve(listener, sender).await {
                crate::log::log_msg(listen_warning("ipc", &e), crate::log::MsgType::Warning);
            }
        });
        while let Some(sources) = received.recv().await {
            if output.send(sources).await.is_err() {
                break;
            }
        }
    })
}

type Sender = tokio::sync::mpsc::UnboundedSender<Vec<String>>;

/// 接受連線；每個連線讀一則訊息、回 "ack"，把內容交給 `sender`。只有一開始就無法等待時才會結束。
#[cfg(unix)]
async fn serve(listener: Listener, sender: Sender) -> std::io::Result<()> {
    listener.set_nonblocking(true)?;
    let listener = tokio::net::UnixListener::from_std(listener)?;
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(handle(stream, sender.clone()));
            }
            // 例如暫時開不了更多檔案：等一下再繼續接受。
            Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
        }
    }
}

/// 同上。一個具名管道物件只服務一個連線，所以接到一個就先開好下一個。
#[cfg(windows)]
async fn serve(name: Listener, sender: Sender) -> std::io::Result<()> {
    use tokio::net::windows::named_pipe::ServerOptions;
    // first_pipe_instance：名稱已經被別的程式占用時失敗，不和它共用。預設只接受本機的連線，
    // 預設的權限只有自己與系統管理員能寫入。
    let mut server = ServerOptions::new().first_pipe_instance(true).create(&name)?;
    loop {
        let connected = server.connect().await;
        let next = loop {
            match ServerOptions::new().create(&name) {
                Ok(next) => break next,
                Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        };
        let stream = std::mem::replace(&mut server, next);
        if connected.is_ok() {
            tokio::spawn(handle(stream, sender.clone()));
        }
    }
}

/// 處理一個連線。
async fn handle(mut stream: impl AsyncRead + AsyncWrite + Unpin, sender: Sender) {
    let received = tokio::time::timeout(TIMEOUT, receive(&mut stream)).await;
    if let Ok(Ok(Some(sources))) = received {
        let _ = sender.send(sources);
        // 等對方讀完 "ack" 關掉連線：Windows 的管道先關的話，對方可能讀不到。
        let _ = tokio::time::timeout(TIMEOUT, stream.read_u8()).await;
    }
}

async fn receive(stream: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> std::io::Result<Option<Vec<String>>> {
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
        rel.extend(path.components().filter(|c| matches!(c, std::path::Component::Normal(_))));
        rel.display().to_string()
    }

    #[test]
    fn pipe_names() {
        let dir = temp("pipe");
        std::fs::create_dir_all(&dir.0).unwrap();
        let name = pipe_name(&dir.0);
        assert!(name.starts_with(r"\\.\pipe\qbt-rs-"), "{name}");
        assert_eq!(name, pipe_name(&dir.0.join(".")), "同一個資料夾算出同一個名稱");
        assert_ne!(name, pipe_name(&std::env::temp_dir()));
    }

    #[tokio::test]
    async fn second_instance_forwards_to_the_first() {
        forwards_in(temp("forward")).await;
    }

    #[tokio::test]
    async fn long_data_dir_works_too() {
        let mut dir = temp("long");
        dir.0.push("很深的資料夾".repeat(8));
        forwards_in(dir).await;
    }

    async fn forwards_in(dir: TempDir) {
        let Instance::First(mut guard) = acquire(&dir.0, &[]).unwrap() else { panic!("第一份要拿到鎖") };
        assert!(guard.warning.is_none(), "{:?}", guard.warning);
        #[cfg(unix)]
        {
            let mode = std::fs::metadata(socket_path(&dir.0)).unwrap().permissions();
            assert_eq!(std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777, 0o600, "只有自己能連");
        }

        let listener = guard.listener.take().unwrap();
        let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(serve(listener, sender));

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
        let data_dir = dir.0.clone();
        tokio::task::spawn_blocking(move || {
            for bad in [&b"not json"[..], &[b' '; MAX_MESSAGE_SIZE + 1]] {
                assert!(exchange(connect(&data_dir).unwrap(), bad).is_err());
            }
        })
        .await
        .unwrap();
        assert!(received.try_recv().is_err());

        // 第一份結束（鎖放開）之後，下一份又是第一份；留下來的 socket 檔不影響。
        server.abort();
        drop(guard);
        let Instance::First(again) = acquire(&dir.0, &[]).unwrap() else { panic!("鎖放開後要能再拿到") };
        assert!(again.warning.is_none());
    }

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
