// qbt-rs — RSS feed 的網站圖示
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 同 qBittorrent 的 `Feed::downloadIcon`（src/base/rss/rss_feed.cpp）：下載
// `scheme://主機/favicon.ico`，存成資料資料夾裡的 `<feed uid>.ico`，feed 清單用它當圖示；
// 沒有圖示就用預設的 RSS 圖示。
//
// iced 的點陣圖支援要另外開 `image` 功能（會多編譯一套圖片解碼器）。favicon 很小，這裡自己解碼
// ICO（裡面是 PNG 或 BMP）或 PNG，縮成 16×16，再轉成每個像素一個方塊的 SVG，用已經有的 SVG
// 元件畫出來。

use std::fmt::Write as _;

/// 畫在清單裡的大小。
pub const ICON_PIXELS: u32 = 16;
/// 圖示檔最大多大（favicon 通常只有幾 KB）。
const MAX_ICON_BYTES: usize = 256 * 1024;

/// RGBA 點陣圖。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
}

/// favicon 的網址（qBittorrent：`%1://%2/favicon.ico`，scheme 與主機照 feed 網址）。
pub fn favicon_url(feed_url: &str) -> Option<String> {
    let url = reqwest::Url::parse(feed_url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    Some(format!("{}://{}/favicon.ico", url.scheme(), url.host_str()?))
}

/// 下載 favicon（網站沒有就是錯誤，呼叫端不必顯示）。
pub async fn fetch_icon(feed_url: String) -> Result<Vec<u8>, String> {
    let url = favicon_url(&feed_url).ok_or("不是 http 網址")?;
    let bytes = super::fetch::fetch(url).await.map_err(|e| e.detail)?;
    if bytes.len() > MAX_ICON_BYTES {
        return Err("圖示太大".into());
    }
    Ok(bytes)
}

fn u16_le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}

fn u32_le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn decode_png(bytes: &[u8]) -> Option<Rgba> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    // png 的記憶體上限不算輸出緩衝區：標頭寫多大就配多大。favicon 跟 DIB 一樣限制在 256×256，
    // 先擋掉，才不會被一個宣稱幾萬像素寬的小檔案配出好幾 GB。
    let (width, height) = (reader.info().width, reader.info().height);
    if width == 0 || height == 0 || width > 256 || height > 256 {
        return None;
    }
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let pixels: Vec<[u8; 4]> = match info.color_type {
        png::ColorType::Rgba => data.as_chunks::<4>().0.to_vec(),
        png::ColorType::Rgb => data.as_chunks::<3>().0.iter().map(|&[r, g, b]| [r, g, b, 255]).collect(),
        png::ColorType::GrayscaleAlpha => data.as_chunks::<2>().0.iter().map(|&[g, a]| [g, g, g, a]).collect(),
        png::ColorType::Grayscale => data.iter().map(|g| [*g, *g, *g, 255]).collect(),
        png::ColorType::Indexed => return None, // EXPAND 之後不會出現
    };
    (pixels.len() == (info.width * info.height) as usize).then_some(Rgba {
        width: info.width,
        height: info.height,
        pixels,
    })
}

/// ICO 裡的 BMP（DIB）：BITMAPINFOHEADER 開頭，高度是 XOR＋AND 兩張圖的總高。支援 1／4／8／24／32 位元。
fn decode_dib(b: &[u8]) -> Option<Rgba> {
    let header = u32_le(b, 0)? as usize;
    let width = u32_le(b, 4)? as i32;
    let height = (u32_le(b, 8)? as i32) / 2;
    let bpp = u16_le(b, 14)?;
    let compression = u32_le(b, 16)?;
    if width <= 0 || height <= 0 || width > 256 || height > 256 || compression != 0 {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    let colors = match bpp {
        1 | 4 | 8 => {
            let n = u32_le(b, 32).filter(|n| *n > 0).unwrap_or(1 << bpp) as usize;
            Some(n)
        }
        24 | 32 => None,
        _ => return None,
    };
    let palette_at = header;
    let pixels_at = palette_at + colors.unwrap_or(0) * 4;
    let row_bytes = (w * bpp as usize).div_ceil(32) * 4;
    let mask_row = w.div_ceil(32) * 4;
    let mask_at = pixels_at + row_bytes * h;
    let mut pixels = vec![[0u8; 4]; w * h];
    let mut any_alpha = false;
    for y in 0..h {
        // DIB 由下往上存。
        let row = b.get(pixels_at + (h - 1 - y) * row_bytes..)?;
        for x in 0..w {
            let px = match bpp {
                32 => {
                    let p = row.get(x * 4..x * 4 + 4)?;
                    any_alpha |= p[3] != 0;
                    [p[2], p[1], p[0], p[3]]
                }
                24 => {
                    let p = row.get(x * 3..x * 3 + 3)?;
                    [p[2], p[1], p[0], 255]
                }
                _ => {
                    let bit = x * bpp as usize;
                    let byte = *row.get(bit / 8)?;
                    let shift = 8 - bpp as usize - bit % 8;
                    let index = ((byte >> shift) & ((1u16 << bpp) - 1) as u8) as usize;
                    if index >= colors.unwrap_or(0) {
                        return None;
                    }
                    let p = b.get(palette_at + index * 4..palette_at + index * 4 + 4)?;
                    [p[2], p[1], p[0], 255]
                }
            };
            pixels[y * w + x] = px;
        }
    }
    // 沒有 alpha 的圖用 AND 遮罩決定透明（1＝透明）。32 位元而且有 alpha 的就不看遮罩。
    if !(bpp == 32 && any_alpha) {
        if bpp == 32 {
            for p in &mut pixels {
                p[3] = 255;
            }
        }
        if let Some(mask) = b.get(mask_at..mask_at + mask_row * h) {
            for y in 0..h {
                let row = &mask[(h - 1 - y) * mask_row..];
                for x in 0..w {
                    if row[x / 8] & (0x80 >> (x % 8)) != 0 {
                        pixels[y * w + x][3] = 0;
                    }
                }
            }
        }
    }
    Some(Rgba { width: w as u32, height: h as u32, pixels })
}

/// 解碼 ICO 或 PNG。ICO 裡有好幾張圖時，選最接近 16×16（不小於 16 的最小那張，沒有就選最大的）。
pub fn decode(bytes: &[u8]) -> Option<Rgba> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return decode_png(bytes);
    }
    if bytes.len() < 6 || u16_le(bytes, 0)? != 0 || u16_le(bytes, 2)? != 1 {
        return None;
    }
    let count = u16_le(bytes, 4)? as usize;
    let mut entries = Vec::new();
    for i in 0..count.min(64) {
        let at = 6 + i * 16;
        let size = |v: u8| if v == 0 { 256 } else { u32::from(v) };
        let w = size(*bytes.get(at)?);
        let len = u32_le(bytes, at + 8)? as usize;
        let offset = u32_le(bytes, at + 12)? as usize;
        entries.push((w, offset, len));
    }
    entries.sort_by_key(|(w, _, _)| if *w >= ICON_PIXELS { (0, *w) } else { (1, u32::MAX - *w) });
    entries.into_iter().find_map(|(_, offset, len)| {
        let data = bytes.get(offset..offset.checked_add(len)?)?;
        if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            decode_png(data)
        } else {
            decode_dib(data)
        }
    })
}

/// 縮成 `ICON_PIXELS` 見方（區塊平均，透明度加權）。
pub fn resize(image: &Rgba) -> Rgba {
    let n = ICON_PIXELS;
    let mut pixels = Vec::with_capacity((n * n) as usize);
    for oy in 0..n {
        for ox in 0..n {
            let (x0, x1) = (ox * image.width / n, ((ox + 1) * image.width / n).max(ox * image.width / n + 1));
            let (y0, y1) = (oy * image.height / n, ((oy + 1) * image.height / n).max(oy * image.height / n + 1));
            let (mut r, mut g, mut b, mut a, mut count) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in y0..y1.min(image.height) {
                for x in x0..x1.min(image.width) {
                    let p = image.pixels[(y * image.width + x) as usize];
                    let alpha = u64::from(p[3]);
                    r += u64::from(p[0]) * alpha;
                    g += u64::from(p[1]) * alpha;
                    b += u64::from(p[2]) * alpha;
                    a += alpha;
                    count += 1;
                }
            }
            pixels.push(match (r.checked_div(a), g.checked_div(a), b.checked_div(a)) {
                (Some(r), Some(g), Some(b)) => [r as u8, g as u8, b as u8, (a / count.max(1)) as u8],
                _ => [0, 0, 0, 0],
            });
        }
    }
    Rgba { width: n, height: n, pixels }
}

/// 每個不透明的像素畫成一個 1×1 的方塊。
pub fn to_svg(image: &Rgba) -> String {
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {} {}" shape-rendering="crispEdges">"#,
        image.width, image.height
    );
    for (i, p) in image.pixels.iter().enumerate() {
        if p[3] == 0 {
            continue;
        }
        let (x, y) = (i as u32 % image.width, i as u32 / image.width);
        let _ =
            write!(svg, r##"<rect x="{x}" y="{y}" width="1" height="1" fill="#{:02x}{:02x}{:02x}""##, p[0], p[1], p[2]);
        if p[3] < 255 {
            let _ = write!(svg, r#" fill-opacity="{:.3}""#, f32::from(p[3]) / 255.0);
        }
        svg.push_str("/>");
    }
    svg.push_str("</svg>");
    svg
}

/// 圖示檔 → 畫面用的 SVG；看不懂的格式回傳 `None`（改用預設圖示）。
pub fn icon_svg(bytes: &[u8]) -> Option<String> {
    let image = decode(bytes)?;
    if image.width == 0 || image.height == 0 {
        return None;
    }
    Some(to_svg(&resize(&image)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let data: Vec<u8> = (0..w * h).flat_map(|_| color).collect();
            writer.write_image_data(&data).unwrap();
        }
        out
    }

    /// 2×2、32 位元的 ICO（BMP），左上紅、右上透明，下面一排綠。
    fn ico_bmp32() -> Vec<u8> {
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&2u32.to_le_bytes());
        dib.extend_from_slice(&4u32.to_le_bytes()); // 2 × 2（XOR＋AND）
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        dib.extend_from_slice(&[0; 24]);
        // 由下往上：下面一排（綠、綠），再上面一排（紅、透明）。BGRA。
        dib.extend_from_slice(&[0, 255, 0, 255, 0, 255, 0, 255]);
        dib.extend_from_slice(&[0, 0, 255, 255, 0, 0, 0, 0]);
        dib.extend_from_slice(&[0; 8]); // AND 遮罩（有 alpha 時不用）
        let mut ico = vec![0, 0, 1, 0, 1, 0];
        ico.extend_from_slice(&[2, 2, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes());
        ico.extend_from_slice(&dib);
        ico
    }

    /// PNG 區塊用的 CRC-32（IEEE）。
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for b in bytes {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    #[test]
    fn png_claiming_huge_size_is_rejected_before_allocating() {
        // 1×1 的 PNG，把 IHDR 的寬高改成 60000×60000（解出來要 14 GB），CRC 重算，檔案還是幾十 bytes。
        let mut png = png_bytes(1, 1, [0, 0, 0, 255]);
        png[16..20].copy_from_slice(&60_000u32.to_be_bytes());
        png[20..24].copy_from_slice(&60_000u32.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        assert!(png.len() < 200);
        assert!(decode(&png).is_none());
        // 同一個大小但在上限內的照常解。
        assert!(decode(&png_bytes(256, 256, [1, 1, 1, 255])).is_some());
        assert!(decode(&png_bytes(257, 1, [1, 1, 1, 255])).is_none());
    }

    #[test]
    fn favicon_url_uses_scheme_and_host() {
        assert_eq!(
            favicon_url("https://news.example.org/a/rss.xml?x=1").as_deref(),
            Some("https://news.example.org/favicon.ico")
        );
        assert_eq!(favicon_url("ftp://x/rss"), None);
    }

    #[test]
    fn decodes_png_and_bmp_icons() {
        let png = decode(&png_bytes(32, 32, [10, 20, 30, 255])).unwrap();
        assert_eq!((png.width, png.height), (32, 32));
        assert_eq!(resize(&png).pixels[0], [10, 20, 30, 255]);

        let bmp = decode(&ico_bmp32()).unwrap();
        assert_eq!(bmp.pixels, vec![[255, 0, 0, 255], [0, 0, 0, 0], [0, 255, 0, 255], [0, 255, 0, 255]]);

        // PNG 包在 ICO 裡。
        let inner = png_bytes(16, 16, [1, 2, 3, 128]);
        let mut ico = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0];
        ico.extend_from_slice(&(inner.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes());
        ico.extend_from_slice(&inner);
        assert_eq!(decode(&ico).unwrap().pixels[0], [1, 2, 3, 128]);

        assert!(decode(b"<html>not found</html>").is_none());
    }

    #[test]
    fn svg_has_one_rect_per_visible_pixel() {
        let svg = icon_svg(&ico_bmp32()).unwrap();
        assert!(svg.starts_with("<svg"));
        // 2×2 放大成 16×16：3/4 是不透明的。
        assert_eq!(svg.matches("<rect").count(), 16 * 16 * 3 / 4);
        assert!(svg.contains("#ff0000"));
    }
}
