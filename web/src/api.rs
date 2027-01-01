// qbt-rs 網頁 — 呼叫 WebUI API
// SPDX-License-Identifier: GPL-3.0-or-later

use gloo_net::http::{Request, Response};
use serde_json::Value;

pub enum Failure {
    /// 沒有登入，或工作階段過期了。
    LoggedOut,
    /// 連不上 qbt-rs。
    Offline,
    /// 伺服器的說明。
    Refused(String),
}

impl Failure {
    pub fn message(self) -> String {
        match self {
            Failure::LoggedOut => "登入已經過期，請重新登入".into(),
            Failure::Offline => "連不上 qbt-rs，請確認程式還在執行".into(),
            Failure::Refused(text) => text,
        }
    }
}

fn encode(params: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish()
}

async fn text(response: Result<Response, gloo_net::Error>) -> Result<String, Failure> {
    let response = response.map_err(|_| Failure::Offline)?;
    let status = response.status();
    let text = response.text().await.map_err(|_| Failure::Offline)?;
    match status {
        200..=299 => Ok(text),
        403 => Err(Failure::LoggedOut),
        _ => Err(Failure::Refused(text)),
    }
}

pub async fn get(path: &str, params: &[(&str, &str)]) -> Result<Value, Failure> {
    let answer = text(
        Request::get(&format!("api/v2/{path}?{}", encode(params)))
            .send()
            .await,
    )
    .await?;
    serde_json::from_str(&answer).map_err(|_| Failure::Refused("看不懂伺服器的回應".into()))
}

pub async fn post(path: &str, params: &[(&str, &str)]) -> Result<String, Failure> {
    let request = Request::post(&format!("api/v2/{path}"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(encode(params))
        .map_err(|_| Failure::Offline)?;
    text(request.send().await).await
}

/// 上傳檔案的表單。
pub async fn post_form(path: &str, form: web_sys::FormData) -> Result<String, Failure> {
    let request = Request::post(&format!("api/v2/{path}"))
        .body(form)
        .map_err(|_| Failure::Offline)?;
    text(request.send().await).await
}

/// 登入。錯誤是給使用者看的說明。
pub async fn login(username: &str, password: &str) -> Result<(), String> {
    match post(
        "auth/login",
        &[("username", username), ("password", password)],
    )
    .await
    {
        Ok(_) => Ok(()),
        // 登入時的 403 是封鎖，不是沒有登入。
        Err(Failure::LoggedOut) => {
            Err("登入失敗太多次，這個位址已經暫時封鎖，請一小時後再試".into())
        }
        Err(failure) => Err(failure.message()),
    }
}
