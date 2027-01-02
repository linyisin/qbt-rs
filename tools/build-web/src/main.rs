// qbt-rs — 產生網頁介面的檔案：cargo run -p build-web
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 1. 把 web/ 編譯成 WebAssembly（需要 rustup target add wasm32-unknown-unknown）。
// 2. 用 wasm-bindgen 產生 JavaScript 的部分。
// 3. 加上顏色與尺寸的 CSS 變數、壓縮，放進 web/dist。
//
// 之後用 `cargo build -p qbt-rs --features web-page` 就會把 web/dist 編進執行檔。

use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

use qbt_core::palette::{DARK, LIGHT};
use qbt_core::size;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const TARGET: &str = "wasm32-unknown-unknown";

fn main() -> Result {
    // 不用 canonicalize()：Windows 上會變成 `\\\\?\\` 開頭，有些編譯工具不能在那種資料夾裡執行。
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).ok_or("找不到專案的資料夾")?;
    let web = root.join("web");
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .args(["build", "--locked", "--profile", "web", "-p", "qbt-web", "--target", TARGET])
        .current_dir(root)
        .status()?;
    if !status.success() {
        return Err(format!("網頁編譯失敗。缺少編譯目標時執行：rustup target add {TARGET}").into());
    }
    let target = env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), |dir| root.join(dir));
    let made = target.join("web-bindgen");
    wasm_bindgen_cli_support::Bindgen::new()
        .input_path(target.join(TARGET).join("web/qbt-web.wasm"))
        .out_name("app")
        .web(true)?
        .typescript(false)
        .remove_name_section(true)
        .remove_producers_section(true)
        .generate(&made)?;

    let dist = web.join("dist");
    fs::create_dir_all(&dist)?;
    let css = format!("{}\n{}", variables(), fs::read_to_string(web.join("style.css"))?);
    for (name, data) in [
        ("index.html", fs::read(web.join("index.html"))?),
        ("start.js", fs::read(web.join("start.js"))?),
        ("style.css", css.into_bytes()),
        ("icon.svg", icon().into_bytes()),
        ("app.js", fs::read(made.join("app.js"))?),
        ("app.wasm", fs::read(made.join("app_bg.wasm"))?),
    ] {
        let packed = gzip(&data)?;
        println!("{name}：{} KiB，壓縮後 {} KiB", data.len().div_ceil(1024), packed.len().div_ceil(1024));
        fs::write(dist.join(format!("{name}.gz")), packed)?;
    }
    Ok(())
}

/// 跟隨系統的深淺色，或使用者選的（`data-theme`）。
fn variables() -> String {
    let (light, dark) = (LIGHT.css(), DARK.css());
    let mut css = format!(
        ":root{{{}{light}}}\n@media (prefers-color-scheme:dark){{:root{{{dark}}}}}\n\
         :root[data-theme=light]{{{light}}}\n:root[data-theme=dark]{{{dark}}}\n",
        size::css()
    );
    for group in qbt_core::model::StatusGroup::ALL {
        let name = group.name();
        css += &format!(
            ".tone.{name}{{color:var(--{name}-text)}}.tone.{name} .icon{{color:var(--{name}-icon)}}\
             .fill.{name}{{background:var(--{name}-icon)}}polyline.{name}{{stroke:var(--{name}-icon)}}.pieces.{name}{{fill:var(--{name}-icon)}}\n"
        );
    }
    css
}

/// 分頁的圖示：強調色的底、白色的下載箭頭，同桌面的程式圖示。
fn icon() -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><rect width=\"24\" height=\"24\" rx=\"5\" \
         fill=\"#{:06x}\"/><path d=\"M12 5v13m-6-6 6 6 6-6\" fill=\"none\" stroke=\"#{:06x}\" stroke-width=\"2.5\" \
         stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>",
        LIGHT.accent, LIGHT.on_accent
    )
}

fn gzip(data: &[u8]) -> Result<Vec<u8>> {
    // 沒有檔名與時間：同樣的內容產生同樣的檔案。
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    out.write_all(data)?;
    Ok(out.finish()?)
}
