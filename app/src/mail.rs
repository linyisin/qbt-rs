// qbt-rs — 下載完成時寄電子郵件通知（qBittorrent「選項 → 下載 → 下載完成時以電子郵件通知」）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent（commit d9aae7f）：
//   - src/base/net/smtpclient.cpp：SMTP 對話（EHLO，不行再 HELO；STARTTLS；AUTH PLAIN／LOGIN；
//     MAIL FROM、RCPT TO、DATA、QUIT）、信件標頭（非 ASCII 用 =?utf-8?b?…?=）、內文用 base64、
//     收件人「;」分成幾封信、「,」是同一封信的多個收件人、伺服器「主機:連接埠」與預設連接埠
//     （25／STARTTLS 587／SMTPS 465）、要求 STARTTLS 但伺服器沒有提供時不寄。
//   - src/app/application.cpp 的 sendNotificationEmail、sendTestEmail：信件內容。
//
// 和 qBittorrent 不同：
//   - 沒有 CRAM-MD5（RFC 8314 建議改用 TLS 加上 PLAIN；伺服器只提供 CRAM-MD5 時會說明無法登入）。
//   - 伺服器不支援我們的驗證方式時直接停止（qBittorrent 會略過驗證繼續寄，通常還是會失敗）。
//   - 內文的 base64 每 76 個字元換行（RFC 2045；qBittorrent 沒有換行）。
//   - 每封信最多等 60 秒。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2026  Vladimir Golovnev <glassez@yandex.ru>
// Copyright (C) 2011  Christophe Dumez <chris@qbittorrent.org>
// Copyright (C) 2015-2026  Vladimir Golovnev <glassez@yandex.ru>（application.cpp）
// Copyright (C) 2006  Christophe Dumez（application.cpp）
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

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// 每封信最多等多久。
const SEND_TIMEOUT: Duration = Duration::from_secs(60);

/// SMTP 連線加密（qBittorrent `SMTPEncryptionType`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SmtpEncryption {
    None,
    StartTls,
    /// 預設值同 qBittorrent `getMailNotificationSMTPEncryptionType`。
    #[default]
    Smtps,
}

impl SmtpEncryption {
    pub const ALL: [SmtpEncryption; 3] = [SmtpEncryption::None, SmtpEncryption::StartTls, SmtpEncryption::Smtps];

    pub fn default_port(self) -> u16 {
        match self {
            SmtpEncryption::None => 25,
            SmtpEncryption::StartTls => 587,
            SmtpEncryption::Smtps => 465,
        }
    }

    pub fn to_code(self) -> u8 {
        match self {
            SmtpEncryption::None => 0,
            SmtpEncryption::StartTls => 1,
            SmtpEncryption::Smtps => 2,
        }
    }

    pub fn from_code(code: u8) -> Self {
        match code {
            1 => SmtpEncryption::StartTls,
            2 => SmtpEncryption::Smtps,
            _ => SmtpEncryption::None,
        }
    }
}

impl std::fmt::Display for SmtpEncryption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SmtpEncryption::None => "不加密",
            SmtpEncryption::StartTls => "STARTTLS",
            SmtpEncryption::Smtps => "SMTPS（SSL/TLS）",
        })
    }
}

/// 電子郵件通知的設定（qBittorrent `Preferences/MailNotification/*`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MailSettings {
    pub enabled: bool,
    /// 寄件人。
    pub sender: String,
    /// 收件人：「;」分成幾封信，「,」是同一封信的多個收件人。
    pub recipients: String,
    /// 「主機」或「主機:連接埠」。
    pub server: String,
    pub encryption: SmtpEncryption,
    pub auth: bool,
    pub username: String,
    /// 同 qBittorrent 以未加密的方式儲存。
    pub password: String,
}

impl MailSettings {
    /// 寄之前的檢查（「發生什麼事，怎麼處理」）。
    pub fn check(&self) -> Result<(), String> {
        if self.sender.trim().is_empty() || !self.sender.contains('@') {
            return Err("寄件人不是電子郵件地址，請填入像 name@example.com 的地址".into());
        }
        let groups = recipient_groups(&self.recipients);
        if groups.is_empty() {
            return Err("沒有填收件人，請填入至少一個電子郵件地址".into());
        }
        if let Some(bad) = groups.iter().flatten().find(|r| !r.contains('@')) {
            return Err(format!("收件人「{bad}」不是電子郵件地址，請檢查拼字，多個地址用「;」或「,」分隔"));
        }
        if self.server.trim().is_empty() {
            return Err("沒有填 SMTP 伺服器，請填入郵件服務提供的寄信伺服器，例如 smtp.example.com:587".into());
        }
        if parse_server(&self.server, self.encryption).is_none() {
            return Err(format!(
                "SMTP 伺服器「{}」的連接埠不正確，請寫成「主機:連接埠」，例如 smtp.example.com:587",
                self.server.trim()
            ));
        }
        if self.auth && (self.username.is_empty() || self.password.is_empty()) {
            return Err("勾選了需要驗證，但沒有填使用者名稱或密碼，請填入或取消勾選「需要驗證」".into());
        }
        Ok(())
    }
}

/// 「a@x.com;b@y.com,c@z.com」→ [[a@x.com], [b@y.com, c@z.com]]（qBittorrent `SMTPClient::sendMail`：
/// 先去掉所有空白）。
pub fn recipient_groups(to: &str) -> Vec<Vec<String>> {
    let normalized: String = to.chars().filter(|c| *c != ' ').collect();
    normalized
        .split(';')
        .filter(|g| !g.is_empty())
        .map(|g| g.split(',').filter(|r| !r.is_empty()).map(str::to_string).collect::<Vec<_>>())
        .filter(|g: &Vec<String>| !g.is_empty())
        .collect()
}

/// 「主機[:連接埠]」→ (主機, 連接埠)；沒寫連接埠用加密方式的預設值。
fn parse_server(server: &str, encryption: SmtpEncryption) -> Option<(String, u16)> {
    let server = server.trim();
    match server.rsplit_once(':') {
        // IPv6 位址用 [::1]:25 的寫法。
        Some((host, port)) if !host.is_empty() && (!host.contains(':') || host.ends_with(']')) => {
            let port: u16 = port.parse().ok().filter(|p| *p != 0)?;
            Some((host.trim_start_matches('[').trim_end_matches(']').to_string(), port))
        }
        _ if !server.is_empty() => {
            Some((server.trim_start_matches('[').trim_end_matches(']').to_string(), encryption.default_port()))
        }
        _ => None,
    }
}

/// 標頭值不能有控制字元（RFC 5322 2.2；換成空白，不是刪掉）。
fn to_valid_header_value(value: &str) -> String {
    value.chars().map(|c| if c < ' ' || c == '\u{7f}' { ' ' } else { c }).collect()
}

/// qBittorrent `encodeMimeHeader`：ASCII 的值照寫（超過 78 個字元在空白處折行），其他的用
/// =?utf-8?b?…?=。
fn encode_mime_header(key: &str, raw: &str) -> String {
    let value = to_valid_header_value(raw);
    let mut out = String::new();
    let mut line = format!("{key}: ");
    if !value.contains("=?") && value.is_ascii() {
        for (i, word) in value.split(' ').enumerate() {
            if line.len() > 78 {
                out.push_str(&line);
                out.push_str("\r\n");
                line.clear();
            }
            // 折行後的下一行要以空白開頭（RFC 5322 的 folding）。
            if i > 0 || line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    } else {
        line.push_str("=?utf-8?b?");
        line.push_str(&base64::engine::general_purpose::STANDARD.encode(value.as_bytes()));
        line.push_str("?=");
    }
    out + &line + "\r\n"
}

/// 組出整封信（標頭＋base64 的內文）。`date` 是 RFC 2822 的日期。
pub fn build_message(sender: &str, recipients: &[String], subject: &str, body: &str, date: &str) -> String {
    let mut message = format!("Date: {date}\r\n");
    message += &encode_mime_header("From", &format!("qbt-rs <{sender}>"));
    message += &encode_mime_header("Subject", subject);
    message += &encode_mime_header("To", &recipients.join(", "));
    message +=
        "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n";
    let crlf = body.replace("\r\n", "\n").replace('\n', "\r\n");
    let encoded = base64::engine::general_purpose::STANDARD.encode(crlf.as_bytes());
    let lines: Vec<&str> = encoded.as_bytes().chunks(76).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
    message += &lines.join("\r\n");
    message
}

/// 以「.」開頭的行前面再加一個「.」，內容才不會自己結束 DATA（RFC 5321 4.5.2）。
fn encode_message_data(message: &str) -> String {
    let mut out = message.replace("\r\n.", "\r\n..");
    if out.starts_with('.') {
        out.insert(0, '.');
    }
    out
}

/// 下載完成的信件（qBittorrent `sendNotificationEmail`）：(主旨, 內文)。
pub fn finished_mail(name: &str, size: &str, save_path: &str, active: &str) -> (String, String) {
    let subject = format!("Torrent「{name}」已下載完成");
    let body = format!(
        "Torrent 名稱：{name}\n大小：{size}\n儲存路徑：{save_path}\n\n這個 torrent 下載了 {active}。\n\n\n感謝使用 qbt-rs。\n"
    );
    (subject, body)
}

/// 測試信（qBittorrent `sendTestEmail`）。
pub fn test_mail() -> (String, String) {
    ("測試郵件".into(), "這是一封測試郵件。\n感謝使用 qbt-rs。\n".into())
}

/// 寄信：每一組收件人寄一封，回傳每一封的結果（失敗的寫成「發生什麼事，怎麼處理」）。
pub async fn send(settings: &MailSettings, subject: &str, body: &str) -> Vec<Result<(), String>> {
    if let Err(e) = settings.check() {
        return vec![Err(e)];
    }
    let date = chrono::Local::now().to_rfc2822();
    let mut results = Vec::new();
    for group in recipient_groups(&settings.recipients) {
        let message = build_message(settings.sender.trim(), &group, subject, body, &date);
        let sent = tokio::time::timeout(SEND_TIMEOUT, send_one(settings, &group, &message)).await;
        results.push(match sent {
            Ok(r) => r,
            Err(_) => Err("郵件伺服器太久沒有回應，請確認伺服器位址與連接埠，或稍後再試".into()),
        });
    }
    results
}

/// 寄完後寫進執行紀錄（qBittorrent 的錯誤也只寫進紀錄）。
pub fn log_results(what: &str, results: &[Result<(), String>]) {
    use crate::log::{log_msg, MsgType};
    for r in results {
        match r {
            Ok(()) => log_msg(format!("已寄出{what}"), MsgType::Normal),
            Err(e) => log_msg(format!("無法寄出{what}：{e}"), MsgType::Warning),
        }
    }
}

/// 本機的主機名稱（EHLO 用；qBittorrent `determineFQDN`）。
fn local_name() -> String {
    let name = gethostname::gethostname().to_string_lossy().into_owned();
    if name.is_empty() || !name.is_ascii() || name.contains(char::is_whitespace) {
        "localhost".into()
    } else {
        name
    }
}

async fn send_one(settings: &MailSettings, recipients: &[String], message: &str) -> Result<(), String> {
    let (host, port) =
        parse_server(&settings.server, settings.encryption).ok_or("SMTP 伺服器的格式不正確，請寫成「主機:連接埠」")?;
    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| format!("連不上郵件伺服器 {host}:{port}（{e}），請確認伺服器位址、連接埠與網路連線"))?;
    let session = Session { settings, recipients, message };
    match settings.encryption {
        SmtpEncryption::Smtps => {
            let tls = connect_tls(&host, tcp).await.map_err(|e| {
                format!("無法和郵件伺服器建立加密連線（{e}），請確認伺服器支援 SMTPS（SSL/TLS），而且連接埠正確（通常是 465）")
            })?;
            let mut stream = BufReader::new(tls);
            session.greeting(&mut stream).await?;
            session.after_greeting(&mut stream).await
        }
        SmtpEncryption::StartTls => {
            let mut stream = BufReader::new(tcp);
            session.greeting(&mut stream).await?;
            let extensions = session.ehlo(&mut stream).await?;
            if !extensions.iter().any(|(k, _)| k == "STARTTLS") {
                return Err("郵件伺服器沒有提供 STARTTLS，為了安全沒有寄出，請改用 SMTPS 或確認伺服器設定".into());
            }
            let (code, line) = command(&mut stream, "STARTTLS").await?;
            if code != 220 {
                return Err(format!("郵件伺服器拒絕 STARTTLS（{line}），請改用 SMTPS 或確認伺服器設定"));
            }
            // TLS 之前收到的資料不能當成伺服器的回應（RFC 3207 第 4 節）：BufReader 裡不應該有剩的。
            if !stream.buffer().is_empty() {
                return Err("郵件伺服器在 STARTTLS 之後多送了資料，為了安全沒有寄出，請改用 SMTPS".into());
            }
            let tls = connect_tls(&host, stream.into_inner())
                .await
                .map_err(|e| format!("無法和郵件伺服器建立加密連線（{e}），請確認伺服器的憑證有效"))?;
            let mut stream = BufReader::new(tls);
            session.after_greeting(&mut stream).await
        }
        SmtpEncryption::None => {
            let mut stream = BufReader::new(tcp);
            session.greeting(&mut stream).await?;
            session.after_greeting(&mut stream).await
        }
    }
}

/// 用系統的憑證驗證伺服器（同 reqwest 的作法）。
async fn connect_tls(host: &str, tcp: TcpStream) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
    use rustls_platform_verifier::BuilderVerifierExt;
    use tokio_rustls::rustls;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_platform_verifier()
        .map_err(|e| e.to_string())?
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
    tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await.map_err(|e| e.to_string())
}

/// 讀一個回應（多行的回應讀到第 4 個字元是空白的那一行）：(代碼, 最後一行的文字)。
async fn read_reply<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
) -> Result<(u16, Vec<String>), String> {
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let n = stream.read_line(&mut line).await.map_err(|e| format!("和郵件伺服器的連線中斷（{e}），請稍後再試"))?;
        if n == 0 {
            return Err("郵件伺服器中斷了連線，請確認伺服器位址、連接埠與加密方式".into());
        }
        let line = line.trim_end_matches(['\r', '\n']).to_string();
        let code: u16 = line
            .get(..3)
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| format!("郵件伺服器的回應看不懂（{line}），請確認這是 SMTP 伺服器，以及加密方式是否正確"))?;
        let more = line.as_bytes().get(3) == Some(&b'-');
        lines.push(line.get(4..).unwrap_or_default().to_string());
        if !more {
            return Ok((code, lines));
        }
    }
}

async fn command<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    line: &str,
) -> Result<(u16, String), String> {
    write(stream, &format!("{line}\r\n")).await?;
    let (code, lines) = read_reply(stream).await?;
    Ok((code, lines.last().cloned().unwrap_or_default()))
}

async fn write<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut BufReader<S>, data: &str) -> Result<(), String> {
    let inner = stream.get_mut();
    inner.write_all(data.as_bytes()).await.map_err(|e| format!("無法傳資料給郵件伺服器（{e}），請稍後再試"))?;
    inner.flush().await.map_err(|e| format!("無法傳資料給郵件伺服器（{e}），請稍後再試"))
}

struct Session<'a> {
    settings: &'a MailSettings,
    recipients: &'a [String],
    message: &'a str,
}

impl Session<'_> {
    /// 伺服器的歡迎訊息（220）。
    async fn greeting<S: AsyncRead + AsyncWrite + Unpin>(&self, stream: &mut BufReader<S>) -> Result<(), String> {
        let (code, lines) = read_reply(stream).await?;
        if code / 100 != 2 {
            return Err(format!("郵件伺服器拒絕連線（{}），請確認伺服器位址與連接埠", lines.join(" ")));
        }
        Ok(())
    }

    /// EHLO，不行再 HELO：回傳伺服器支援的延伸功能（名稱大寫, 參數）。
    async fn ehlo<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: &mut BufReader<S>,
    ) -> Result<Vec<(String, String)>, String> {
        let me = local_name();
        write(stream, &format!("EHLO {me}\r\n")).await?;
        let (code, lines) = read_reply(stream).await?;
        if code == 250 {
            // 第一行是問候，後面每行一個延伸功能。
            return Ok(lines
                .iter()
                .skip(1)
                .map(|l| {
                    let (k, v) = l.split_once(' ').unwrap_or((l, ""));
                    (k.to_ascii_uppercase(), v.to_string())
                })
                .collect());
        }
        let (code, line) = command(stream, &format!("HELO {me}")).await?;
        if code != 250 {
            return Err(format!("郵件伺服器不接受 EHLO 和 HELO（{line}），這可能不是 SMTP 伺服器，請確認位址與連接埠"));
        }
        Ok(Vec::new())
    }

    /// 歡迎訊息之後：EHLO（STARTTLS 之後要重新問一次）、驗證、寄信。
    async fn after_greeting<S: AsyncRead + AsyncWrite + Unpin>(&self, stream: &mut BufReader<S>) -> Result<(), String> {
        let extensions = self.ehlo(stream).await?;
        self.authenticate(stream, &extensions).await?;
        self.transfer(stream).await
    }

    async fn authenticate<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: &mut BufReader<S>,
        extensions: &[(String, String)],
    ) -> Result<(), String> {
        let s = self.settings;
        // 同 qBittorrent：沒勾驗證、或伺服器不要求驗證時略過。
        let Some((_, modes)) = extensions.iter().find(|(k, _)| k == "AUTH") else { return Ok(()) };
        if !s.auth || s.username.is_empty() || s.password.is_empty() {
            return Ok(());
        }
        let modes: Vec<String> = modes.split_whitespace().map(str::to_ascii_uppercase).collect();
        let b64 = |v: &[u8]| base64::engine::general_purpose::STANDARD.encode(v);
        let (code, line) = if modes.iter().any(|m| m == "PLAIN") {
            let token = [b"\0", s.username.as_bytes(), b"\0", s.password.as_bytes()].concat();
            command(stream, &format!("AUTH PLAIN {}", b64(&token))).await?
        } else if modes.iter().any(|m| m == "LOGIN") {
            let (code, line) = command(stream, "AUTH LOGIN").await?;
            if code != 334 {
                return Err(format!("郵件伺服器拒絕登入（{line}），請確認使用者名稱與密碼"));
            }
            let (code, line) = command(stream, &b64(s.username.as_bytes())).await?;
            if code != 334 {
                return Err(format!("郵件伺服器拒絕登入（{line}），請確認使用者名稱與密碼"));
            }
            command(stream, &b64(s.password.as_bytes())).await?
        } else {
            return Err(format!(
                "郵件伺服器只提供 qbt-rs 不支援的登入方式（{}），請改用支援 PLAIN 或 LOGIN 的伺服器或連接埠",
                modes.join("、")
            ));
        };
        if code / 100 != 2 {
            return Err(format!("登入郵件伺服器失敗（{line}），請確認使用者名稱與密碼；有些服務要用「應用程式密碼」"));
        }
        Ok(())
    }

    async fn transfer<S: AsyncRead + AsyncWrite + Unpin>(&self, stream: &mut BufReader<S>) -> Result<(), String> {
        let (code, line) = command(stream, &format!("MAIL FROM:<{}>", self.settings.sender.trim())).await?;
        if code / 100 != 2 {
            return Err(format!("郵件伺服器拒絕寄件人（{line}），請確認寄件人地址，有些服務要求和登入的帳號相同"));
        }
        for r in self.recipients {
            let (code, line) = command(stream, &format!("RCPT TO:<{r}>")).await?;
            if code / 100 != 2 {
                return Err(format!("郵件伺服器拒絕收件人「{r}」（{line}），請確認收件人地址"));
            }
        }
        let (code, line) = command(stream, "DATA").await?;
        if code / 100 != 3 {
            return Err(format!("郵件伺服器不接受信件內容（{line}），請稍後再試"));
        }
        let (code, line) = command(stream, &format!("{}\r\n.", encode_message_data(self.message))).await?;
        if code / 100 != 2 {
            return Err(format!("郵件伺服器拒絕這封信（{line}），請確認寄件人與收件人地址"));
        }
        // QUIT 的回應不重要（qBittorrent 也是送了就關）。
        let _ = write(stream, "QUIT\r\n").await;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::net::TcpListener;

    /// 假的 SMTP 伺服器：記下收到的命令與信件內容。`auth` 是 EHLO 回報的 AUTH 方式（空字串表示不回報）。
    pub(crate) async fn fake_smtp(
        auth: &'static str,
        reject_rcpt: Option<&'static str>,
    ) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log: Arc<Mutex<Vec<String>>> = Default::default();
        let shared = log.clone();
        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else { return };
                let log = shared.clone();
                tokio::spawn(async move {
                    let mut s = BufReader::new(socket);
                    let _ = respond(&mut s, "220-歡迎\r\n220 fake ESMTP".into()).await;
                    let mut in_data = false;
                    let mut data = String::new();
                    loop {
                        let mut line = String::new();
                        if s.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let line = line.trim_end_matches(['\r', '\n']).to_string();
                        if in_data {
                            if line == "." {
                                in_data = false;
                                log.lock().unwrap().push(format!("DATA:{data}"));
                                data.clear();
                                let _ = respond(&mut s, "250 queued".into()).await;
                            } else {
                                data.push_str(&line);
                                data.push('\n');
                            }
                            continue;
                        }
                        log.lock().unwrap().push(line.clone());
                        let upper = line.to_ascii_uppercase();
                        let reply = if upper.starts_with("EHLO") {
                            if auth.is_empty() {
                                "250 fake".to_string()
                            } else {
                                format!("250-fake\r\n250-SIZE 1000\r\n250 AUTH {auth}")
                            }
                        } else if upper.starts_with("AUTH PLAIN") {
                            "235 ok".into()
                        } else if upper == "AUTH LOGIN" {
                            "334 VXNlcm5hbWU6".into()
                        } else if upper.starts_with("MAIL FROM") {
                            "250 ok".into()
                        } else if upper.starts_with("RCPT TO") {
                            if reject_rcpt.is_some_and(|r| line.contains(r)) {
                                "550 no such user".into()
                            } else {
                                "250 ok".into()
                            }
                        } else if upper == "DATA" {
                            in_data = true;
                            "354 go".into()
                        } else if upper == "QUIT" {
                            let _ = respond(&mut s, "221 bye".into()).await;
                            return;
                        } else if upper.starts_with("STARTTLS") {
                            "454 no".into()
                        } else {
                            // AUTH LOGIN 的使用者名稱、密碼。
                            let n = log
                                .lock()
                                .unwrap()
                                .iter()
                                .filter(|l| !l.contains(' ') && !l.starts_with("DATA:"))
                                .count();
                            if n >= 2 {
                                "235 ok".into()
                            } else {
                                "334 UGFzc3dvcmQ6".into()
                            }
                        };
                        let _ = respond(&mut s, reply).await;
                    }
                });
            }
        });
        (port, log)
    }

    async fn respond(s: &mut BufReader<TcpStream>, t: String) -> std::io::Result<()> {
        s.get_mut().write_all((t + "\r\n").as_bytes()).await
    }

    fn settings(port: u16) -> MailSettings {
        MailSettings {
            enabled: true,
            sender: "qbt@example.com".into(),
            recipients: "a@example.com; b@example.com , c@example.com".into(),
            server: format!("127.0.0.1:{port}"),
            encryption: SmtpEncryption::None,
            auth: false,
            username: String::new(),
            password: String::new(),
        }
    }

    fn decode_body(data: &str) -> String {
        let body = data.split("\n\n").nth(1).unwrap_or_default().replace('\n', "");
        String::from_utf8(base64::engine::general_purpose::STANDARD.decode(body).unwrap()).unwrap()
    }

    #[test]
    fn helpers() {
        assert_eq!(
            recipient_groups(" a@x.com;b@y.com, c@z.com;;"),
            vec![vec!["a@x.com".to_string()], vec!["b@y.com".into(), "c@z.com".into()]]
        );
        assert_eq!(parse_server("smtp.example.com", SmtpEncryption::StartTls), Some(("smtp.example.com".into(), 587)));
        assert_eq!(
            parse_server("smtp.example.com:2525", SmtpEncryption::Smtps),
            Some(("smtp.example.com".into(), 2525))
        );
        assert_eq!(parse_server("[::1]:25", SmtpEncryption::None), Some(("::1".into(), 25)));
        assert_eq!(parse_server("smtp:不是數字", SmtpEncryption::None), None);
        assert_eq!(encode_mime_header("Subject", "Hello"), "Subject: Hello\r\n");
        assert_eq!(
            encode_mime_header("Subject", "完成\n了"),
            "Subject: =?utf-8?b?5a6M5oiQIOS6hg==?=\r\n",
            "控制字元換成空白"
        );
        let long = "word ".repeat(30);
        assert!(encode_mime_header("Subject", long.trim()).lines().all(|l| l.len() <= 84));
        assert_eq!(encode_message_data(".a\r\n.b\r\nc"), "..a\r\n..b\r\nc");
        for e in SmtpEncryption::ALL {
            assert_eq!(SmtpEncryption::from_code(e.to_code()), e);
        }
        let mut s = settings(25);
        assert!(s.check().is_ok());
        s.recipients = "不是地址".into();
        assert!(s.check().unwrap_err().contains("不是電子郵件地址"));
        s.recipients = " ; ".into();
        assert!(s.check().is_err());
        let mut s = settings(25);
        s.auth = true;
        assert!(s.check().is_err(), "要驗證但沒有密碼");
        s.server = "smtp:0".into();
        assert!(s.check().is_err());
    }

    #[tokio::test]
    async fn sends_one_mail_per_group() {
        let (port, log) = fake_smtp("", None).await;
        let (subject, body) = finished_mail("範例", "1.0 GiB", "/下載", "2h 41m");
        let results = send(&settings(port), &subject, &body).await;
        assert_eq!(results, vec![Ok(()), Ok(())]);
        let log = log.lock().unwrap().clone();
        assert!(log.iter().all(|l| !l.starts_with("AUTH")), "沒勾驗證");
        assert_eq!(
            log.iter().filter(|l| l.starts_with("RCPT TO")).cloned().collect::<Vec<_>>(),
            vec![
                "RCPT TO:<a@example.com>".to_string(),
                "RCPT TO:<b@example.com>".into(),
                "RCPT TO:<c@example.com>".into(),
            ]
        );
        let mails: Vec<&String> = log.iter().filter(|l| l.starts_with("DATA:")).collect();
        assert_eq!(mails.len(), 2);
        assert!(mails[1].contains("To: b@example.com, c@example.com"));
        assert!(mails[0].contains("From: qbt-rs <qbt@example.com>"));
        assert!(mails[0].contains("Subject: =?utf-8?b?"));
        assert!(decode_body(mails[0]).contains("Torrent 名稱：範例\r\n大小：1.0 GiB"));
    }

    #[tokio::test]
    async fn logs_in_with_plain_or_login() {
        let (port, log) = fake_smtp("LOGIN PLAIN", None).await;
        let mut s = settings(port);
        s.recipients = "a@example.com".into();
        s.auth = true;
        s.username = "使用者".into();
        s.password = "密碼".into();
        assert_eq!(send(&s, "主旨", "內文").await, vec![Ok(())]);
        let plain = base64::engine::general_purpose::STANDARD.encode("\0使用者\0密碼".as_bytes());
        assert!(log.lock().unwrap().contains(&format!("AUTH PLAIN {plain}")));

        let (port, log) = fake_smtp("LOGIN", None).await;
        s.server = format!("127.0.0.1:{port}");
        assert_eq!(send(&s, "主旨", "內文").await, vec![Ok(())]);
        let log = log.lock().unwrap().clone();
        assert!(log.contains(&"AUTH LOGIN".to_string()));
        assert!(log.contains(&base64::engine::general_purpose::STANDARD.encode("使用者".as_bytes())));

        let (port, _) = fake_smtp("CRAM-MD5", None).await;
        s.server = format!("127.0.0.1:{port}");
        let r = send(&s, "主旨", "內文").await;
        assert!(r[0].as_ref().unwrap_err().contains("不支援的登入方式"), "{r:?}");
    }

    #[tokio::test]
    async fn reports_problems() {
        // 收件人被拒絕：只有那一封失敗。
        let (port, _) = fake_smtp("", Some("b@example.com")).await;
        let r = send(&settings(port), "主旨", "內文").await;
        assert!(r[0].is_ok());
        assert!(r[1].as_ref().unwrap_err().contains("拒絕收件人「b@example.com」"));
        // 要求 STARTTLS，伺服器沒有提供：不寄。
        let (port, log) = fake_smtp("", None).await;
        let mut s = settings(port);
        s.encryption = SmtpEncryption::StartTls;
        let r = send(&s, "主旨", "內文").await;
        assert!(r[0].as_ref().unwrap_err().contains("沒有提供 STARTTLS"));
        assert!(log.lock().unwrap().iter().all(|l| !l.starts_with("MAIL")));
        // 連不上。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = listener.local_addr().unwrap().port();
        drop(listener);
        let r = send(&settings(closed), "主旨", "內文").await;
        assert!(r[0].as_ref().unwrap_err().contains("連不上郵件伺服器"));
        // 不是 TLS 的伺服器用 SMTPS：說明要確認加密方式。
        let (port, _) = fake_smtp("", None).await;
        let mut s = settings(port);
        s.recipients = "a@example.com".into();
        s.encryption = SmtpEncryption::Smtps;
        let r = send(&s, "主旨", "內文").await;
        assert!(r[0].as_ref().unwrap_err().contains("SMTPS"), "{r:?}");
    }
}
