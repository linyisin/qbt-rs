// qbt-rs — 把文章內容的 HTML 轉成純文字
// SPDX-License-Identifier: GPL-3.0-or-later
//
// qBittorrent 用 QTextBrowser 直接顯示文章的 HTML（src/gui/rss/htmlbrowser.cpp）；iced 沒有 HTML
// 排版元件，所以這裡轉成純文字：去掉標籤，段落、換行、清單項目轉成換行，解開字元實體，
// 不執行任何腳本、不載入圖片或外部資源。

use crate::entities;

/// 會造成換行的區塊元素。
const BLOCK_TAGS: [&str; 16] =
    ["p", "div", "br", "li", "tr", "h1", "h2", "h3", "h4", "h5", "h6", "pre", "blockquote", "ul", "ol", "table"];

pub fn to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    // <script> 與 <style> 的內容整段略過。
    let mut skip_until: Option<&'static str> = None;
    while !rest.is_empty() {
        if let Some(end_tag) = skip_until {
            match find_ignore_case(rest, end_tag) {
                Some(i) => {
                    rest = &rest[i..];
                    skip_until = None;
                }
                None => break,
            }
            continue;
        }
        match rest.find(['<', '&']) {
            None => {
                out.push_str(rest);
                break;
            }
            Some(i) => {
                out.push_str(&rest[..i]);
                rest = &rest[i..];
            }
        }
        if rest.starts_with('<') {
            let Some(end) = rest.find('>') else {
                out.push_str(rest);
                break;
            };
            let tag = &rest[1..end];
            let name: String = tag
                .trim_start_matches('/')
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_lowercase();
            if !tag.starts_with('/') && (name == "script" || name == "style") {
                skip_until = Some(if name == "script" { "</script" } else { "</style" });
            } else if name == "li" && !tag.starts_with('/') {
                line_break(&mut out);
                out.push_str("• ");
            } else if BLOCK_TAGS.contains(&name.as_str()) {
                line_break(&mut out);
            } else if name == "img" {
                // 圖片只留替代文字。
                if let Some(alt) = attribute(tag, "alt").filter(|a| !a.is_empty()) {
                    out.push_str(&format!("[{alt}]"));
                }
            }
            rest = &rest[end + 1..];
        } else {
            // 字元實體
            let end = rest.find(';').filter(|&e| e <= 12);
            match end.and_then(|e| decode_entity(&rest[1..e]).map(|s| (e, s))) {
                Some((e, decoded)) => {
                    out.push_str(&decoded);
                    rest = &rest[e + 1..];
                }
                None => {
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
    }
    tidy(&out)
}

/// 換行；已經在行首就不再多一行（區塊元素的開始與結束標籤都會呼叫）。
fn line_break(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn find_ignore_case(haystack: &str, needle: &str) -> Option<usize> {
    haystack.to_ascii_lowercase().find(needle)
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let start = lower.find(&format!("{name}="))? + name.len() + 1;
    let value = &tag[start..];
    let quote = value.chars().next()?;
    if quote == '"' || quote == '\'' {
        value[1..].split(quote).next()
    } else {
        value.split_whitespace().next()
    }
}

fn decode_entity(name: &str) -> Option<String> {
    if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(code).map(String::from);
    }
    let simple = match name {
        "lt" => "<",
        "gt" => ">",
        "amp" => "&",
        "quot" => "\"",
        "apos" => "'",
        other => return entities::resolve(other).map(str::to_string),
    };
    Some(simple.to_string())
}

/// 合併多餘的空白：每行內的連續空白縮成一個，去掉頭尾空白，連續空行最多留一行。
fn tidy(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() && lines.last().is_none_or(std::string::String::is_empty) {
            continue;
        }
        lines.push(collapsed);
    }
    while lines.last().is_some_and(std::string::String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tags_and_keeps_structure() {
        let html =
            "<p>第一段 <b>粗體</b>&nbsp;與&amp;符號</p><p>第二段<br/>換行</p><ul><li>項目一</li><li>項目二</li></ul>";
        assert_eq!(to_text(html), "第一段 粗體 與&符號\n第二段\n換行\n• 項目一\n• 項目二");
    }

    #[test]
    fn drops_scripts_and_keeps_image_alt_text() {
        let html = "前<script>alert('x')</script>後<style>p{}</style><img src=\"a.png\" alt=\"封面\">";
        assert_eq!(to_text(html), "前後[封面]");
    }

    #[test]
    fn plain_text_and_broken_markup() {
        assert_eq!(to_text("純文字  多個   空白"), "純文字 多個 空白");
        assert_eq!(to_text("a < b && c"), "a < b && c");
        assert_eq!(to_text("&#20013;&#x6587;"), "中文");
        assert_eq!(to_text("\n\n<p></p>\n\n文字\n\n\n\n下一段"), "文字\n\n下一段");
    }
}
