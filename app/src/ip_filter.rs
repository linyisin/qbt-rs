// qbt-rs — IP 過濾檔（eMule .dat、PeerGuardian .p2p 與 .p2b）的解析
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent src/base/bittorrent/filterparserthread.cpp（commit d9aae7f）：
//   - IPv4 位址允許每段有前導零（「001.009.096.105」），其他交給標準的位址解析（IPv6）。
//   - 開頭是「#」或「//」的行是註解。
//   - .dat：「起-迄 , 等級 , 說明」，等級大於 127 的不封鎖（沒有等級也算封鎖）。
//   - .p2p：「名稱:起-迄」，名稱裡可以有冒號；用最後一個「-」分開起迄，再找第一個後面接著合法位址的
//     「:」；整個「名稱:起」本身就是位址的算格式錯誤。
//   - .p2b：二進位，版本 1、2（名稱\0＋起＋迄）與 3（名稱表＋範圍表），數字都是網路位元組順序。
//   - 依副檔名選格式；起迄的類型（IPv4／IPv6）不同或起大於迄的行算格式錯誤，略過。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2006  Christophe Dumez <chris@qbittorrent.org>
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

use std::net::{IpAddr, Ipv4Addr};
use std::ops::RangeInclusive;
use std::path::Path;

/// 解析的結果：封鎖的範圍與格式錯誤的行數。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedFilter {
    pub ranges: Vec<RangeInclusive<IpAddr>>,
    pub errors: usize,
}

/// 讀取並解析 IP 過濾檔；不支援的副檔名或讀不到檔案時回傳說明（「發生什麼事＋怎麼處理」）。
pub fn load(path: &Path) -> Result<ParsedFilter, String> {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !matches!(ext.as_str(), "dat" | "p2p" | "p2b") {
        return Err("只支援 .dat、.p2p、.p2b 三種 IP 過濾檔，請確認檔案的副檔名".into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("讀不到 IP 過濾檔（{e}），請確認路徑與權限"))?;
    Ok(match ext.as_str() {
        "dat" => parse_dat(&String::from_utf8_lossy(&bytes)),
        "p2p" => parse_p2p(&String::from_utf8_lossy(&bytes)),
        _ => parse_p2b(&bytes),
    })
}

/// qBittorrent 的 `IPv4Parser`（允許前導零），不是 IPv4 時用標準解析（IPv6）。
pub fn parse_ip(text: &str) -> Option<IpAddr> {
    let text = text.trim();
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
        let octets: Option<Vec<u8>> =
            parts.iter().map(|p| p.parse::<u32>().ok().filter(|v| *v <= 255).map(|v| v as u8)).collect();
        return octets.map(|o| IpAddr::V4(Ipv4Addr::new(o[0], o[1], o[2], o[3])));
    }
    text.parse().ok()
}

fn is_comment(line: &str) -> bool {
    line.starts_with('#') || line.starts_with("//")
}

/// 起迄要同一類型，而且起不大於迄。
fn range(start: IpAddr, end: IpAddr) -> Option<RangeInclusive<IpAddr>> {
    let same = start.is_ipv4() == end.is_ipv4();
    (same && start <= end).then_some(start..=end)
}

/// eMule 的 .dat：「001.009.096.105 - 001.009.096.105 , 000 , 說明」。
pub fn parse_dat(text: &str) -> ParsedFilter {
    let mut out = ParsedFilter::default();
    for line in text.lines() {
        if line.trim().is_empty() || is_comment(line) {
            continue;
        }
        let mut fields = line.splitn(3, ',');
        let ips = fields.next().unwrap_or_default();
        if let Some(level) = fields.next() {
            // 等級大於 127 的不封鎖（strtol：讀不到數字算 0）。
            let digits: String = level.trim().chars().take_while(char::is_ascii_digit).collect();
            if digits.parse::<i64>().unwrap_or(0) > 127 {
                continue;
            }
        }
        let parsed = ips.split_once('-').and_then(|(a, b)| range(parse_ip(a)?, parse_ip(b)?));
        match parsed {
            Some(r) => out.ranges.push(r),
            None => out.errors += 1,
        }
    }
    out
}

/// PeerGuardian 的 .p2p：「名稱:1.0.0.0-1.255.255.255」或「名稱:2001:db8::1-2001:db8::ff」。
pub fn parse_p2p(text: &str) -> ParsedFilter {
    let mut out = ParsedFilter::default();
    for line in text.lines() {
        if line.trim().is_empty() || is_comment(line) {
            continue;
        }
        let parsed = (|| {
            let (head, end) = line.rsplit_once('-')?;
            // 整個「名稱:起」就是一個位址：沒有名稱，算格式錯誤（同原版）。
            if parse_ip(head).is_some() {
                return None;
            }
            // 第一個後面接著合法位址的冒號。
            let start = head.match_indices(':').find_map(|(i, _)| parse_ip(&head[i + 1..]))?;
            range(start, parse_ip(end)?)
        })();
        match parsed {
            Some(r) => out.ranges.push(r),
            None => out.errors += 1,
        }
    }
    out
}

/// PeerGuardian 的 .p2b（版本 1、2、3）。格式不對時回傳已經讀到的部分（同原版）。
pub fn parse_p2b(bytes: &[u8]) -> ParsedFilter {
    let mut out = ParsedFilter::default();
    let Some(rest) = bytes.strip_prefix(b"\xFF\xFF\xFF\xFFP2B") else { return out };
    let Some((&version, mut rest)) = rest.split_first() else { return out };
    let take_u32 = |rest: &mut &[u8]| -> Option<u32> {
        let (head, tail) = rest.split_first_chunk::<4>()?;
        *rest = tail;
        Some(u32::from_be_bytes(*head))
    };
    let take_name = |rest: &mut &[u8]| -> Option<()> {
        let end = rest.iter().position(|b| *b == 0)?;
        *rest = &rest[end + 1..];
        Some(())
    };
    let push = |out: &mut ParsedFilter, a: u32, b: u32| {
        if let Some(r) = range(IpAddr::V4(Ipv4Addr::from(a)), IpAddr::V4(Ipv4Addr::from(b))) {
            out.ranges.push(r);
        }
    };
    match version {
        1 | 2 => {
            while take_name(&mut rest).is_some() {
                let (Some(a), Some(b)) = (take_u32(&mut rest), take_u32(&mut rest)) else { break };
                push(&mut out, a, b);
            }
        }
        3 => {
            let Some(names) = take_u32(&mut rest) else { return out };
            for _ in 0..names {
                if take_name(&mut rest).is_none() {
                    return out;
                }
            }
            let Some(count) = take_u32(&mut rest) else { return out };
            for _ in 0..count {
                let (Some(_name), Some(a), Some(b)) = (take_u32(&mut rest), take_u32(&mut rest), take_u32(&mut rest))
                else {
                    break;
                };
                push(&mut out, a, b);
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn ipv4_with_leading_zeros() {
        assert_eq!(parse_ip("001.009.096.105"), Some(ip("1.9.96.105")));
        assert_eq!(parse_ip(" 10.0.0.1 "), Some(ip("10.0.0.1")));
        assert_eq!(parse_ip("256.0.0.1"), None);
        assert_eq!(parse_ip("1.2.3"), None);
        assert_eq!(parse_ip("2001:db8::1"), Some(ip("2001:db8::1")));
    }

    #[test]
    fn dat_format() {
        let text = "# 註解\n// 也是註解\n001.009.096.105 - 001.009.096.110 , 000 , 某組織\n\
                    2.0.0.0 - 2.0.0.255 , 200 , 等級太高不封鎖\n3.0.0.0-3.0.0.9\n\
                    4.0.0.9 - 4.0.0.1 , 0 , 起大於迄\n壞掉的一行\n2001:db8::1 - 2001:db8::ff , 100 , v6\n";
        let f = parse_dat(text);
        assert_eq!(
            f.ranges,
            vec![
                ip("1.9.96.105")..=ip("1.9.96.110"),
                ip("3.0.0.0")..=ip("3.0.0.9"),
                ip("2001:db8::1")..=ip("2001:db8::ff")
            ]
        );
        assert_eq!(f.errors, 2);
    }

    #[test]
    fn p2p_format() {
        let text = "Some:Org:Label:1.0.0.0-1.255.255.255\nMy:Company:Label:2001:db8::1-2001:db8::ff\n\
                    # 註解\n5.5.5.5-5.5.5.6\n沒有範圍:1.2.3.4\n";
        let f = parse_p2p(text);
        assert_eq!(f.ranges, vec![ip("1.0.0.0")..=ip("1.255.255.255"), ip("2001:db8::1")..=ip("2001:db8::ff")]);
        assert_eq!(f.errors, 2, "沒有名稱、沒有範圍");
    }

    #[test]
    fn p2b_versions() {
        let mut v2 = b"\xFF\xFF\xFF\xFFP2B\x02".to_vec();
        for (name, a, b) in [("甲", [1, 0, 0, 0], [1, 0, 0, 255]), ("乙", [9, 9, 9, 9], [9, 9, 9, 9])] {
            v2.extend_from_slice(name.as_bytes());
            v2.push(0);
            v2.extend_from_slice(&a);
            v2.extend_from_slice(&b);
        }
        assert_eq!(parse_p2b(&v2).ranges, vec![ip("1.0.0.0")..=ip("1.0.0.255"), ip("9.9.9.9")..=ip("9.9.9.9")]);

        let mut v3 = b"\xFF\xFF\xFF\xFFP2B\x03".to_vec();
        v3.extend_from_slice(&1u32.to_be_bytes());
        v3.extend_from_slice(b"name\0");
        v3.extend_from_slice(&1u32.to_be_bytes());
        v3.extend_from_slice(&0u32.to_be_bytes());
        v3.extend_from_slice(&[7, 0, 0, 0]);
        v3.extend_from_slice(&[7, 0, 0, 3]);
        assert_eq!(parse_p2b(&v3).ranges, vec![ip("7.0.0.0")..=ip("7.0.0.3")]);
        assert!(parse_p2b(b"not a p2b file").ranges.is_empty());
        // 截斷的檔案：讀到哪算到哪。
        assert_eq!(parse_p2b(&v2[..v2.len() - 2]).ranges.len(), 1);
    }

    #[test]
    fn load_checks_extension() {
        assert!(load(Path::new("/tmp/filter.txt")).unwrap_err().contains(".dat"));
        let dir = std::env::temp_dir().join(format!("qbt-rs-ipfilter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("過濾.p2p");
        std::fs::write(&file, "x:1.2.3.4-1.2.3.5\n").unwrap();
        assert_eq!(load(&file).unwrap().ranges.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
