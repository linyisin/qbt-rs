// qbt-rs — MaxMind DB（.mmdb）讀取器：用 IP 查國家代碼
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent 的 src/base/net/geoipdatabase.{h,cpp} 改寫：
//   Bittorrent Client using Qt and libtorrent.
//   Copyright (C) 2015  Vladimir Golovnev <glassez@yandex.ru>
//   GNU General Public License version 2 or later（含 OpenSSL 例外）。
//
// 格式依 MaxMind DB File Format Specification 2.0（https://maxmind.github.io/MaxMind-DB/）。
// 和 qBittorrent 一樣只接受 binary_format_major_version 2、ip_version 6 的資料庫（DB-IP 的
// dbip-country-lite 就是這種），查詢結果取 `country.iso_code`。和原版不同的地方：
//   - record_size 除了 24 也接受 28、32（規格允許；原版只接受 24）。
//   - IPv4 位址依規格從 `::a.b.c.d`（前 96 位元全 0）的子樹查。原版把 IPv4 轉成 `::ffff:a.b.c.d`
//     再查，要靠資料庫裡的別名才查得到。
//   - 每次讀取都檢查邊界、限制巢狀深度：資料庫是從網路下載的，壞掉的檔案不能讓程式當掉。

use std::cell::Cell;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::RwLock;

/// 資料庫檔案的大小上限（同原版 MAX_FILE_SIZE）。
pub const MAX_FILE_SIZE: usize = 64 * 1024 * 1024;
/// metadata 只在檔案最後這麼多位元組裡找（同原版 MAX_METADATA_SIZE）。
const MAX_METADATA_SIZE: usize = 128 * 1024;
const METADATA_MARK: &[u8] = b"\xab\xcd\xefMaxMind.com";
/// 搜尋樹與資料區之間的 16 個 0。
const DATA_SEPARATOR: usize = 16;
/// map／array 最多巢狀幾層（防止壞掉的指標造成無限遞迴）。
const MAX_DEPTH: u32 = 32;
/// 一次解碼最多解幾個值（防止指標反覆指向同一個大 map，讓解碼時間呈指數成長）。
const MAX_VALUES: u32 = 100_000;

/// 資料區裡的值。
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    String(String),
    Double(f64),
    Bytes(Vec<u8>),
    UInt(u64),
    /// uint128：國家資料庫用不到，只保留低 64 位元以外的資訊不重要，存成位元組。
    UInt128(Vec<u8>),
    Int(i32),
    Map(Vec<(String, Value)>),
    Array(Vec<Value>),
    Bool(bool),
    Float(f32),
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    fn as_uint(&self) -> Option<u64> {
        match self {
            Value::UInt(v) => Some(*v),
            _ => None,
        }
    }
}

/// 載入失敗的原因（顯示給使用者看的說明）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError(pub String);

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn fail<T>(message: impl Into<String>) -> Result<T, LoadError> {
    Err(LoadError(message.into()))
}

/// 一個載入好的資料庫。
#[derive(Debug)]
pub struct GeoIpDatabase {
    data: Vec<u8>,
    node_count: u32,
    record_size: u16,
    /// 一個節點幾位元組（record_size × 2 ÷ 8）。
    node_bytes: usize,
    /// 資料區的開頭位置（搜尋樹＋16 個 0 之後）。
    data_start: usize,
    /// IPv4 位址從哪個節點開始查（走完 96 個 0 位元之後）；`None` 表示資料庫裡沒有 IPv4。
    ipv4_start: Option<u32>,
    /// 資料庫種類（例如 DBIP-Country-Lite）；載入時檢查有這個欄位，目前只有測試會看。
    #[cfg_attr(not(test), allow(dead_code))]
    pub database_type: String,
    /// 建置時間（Unix 秒）。
    pub build_epoch: u64,
    /// 查過的資料位置 → 國家代碼（同原版的 m_countries 快取）。
    cache: RwLock<HashMap<usize, String>>,
}

impl GeoIpDatabase {
    /// 解析整個檔案的內容（同原版 `GeoIPDatabase::load`）。
    pub fn load(data: Vec<u8>) -> Result<GeoIpDatabase, LoadError> {
        if data.is_empty() || data.len() > MAX_FILE_SIZE {
            return fail("資料庫檔案的大小不對");
        }
        let metadata = read_metadata(&data)?;
        let field = |key: &str| metadata.get(key);
        let uint = |key: &str| -> Result<u64, LoadError> {
            match field(key) {
                None => fail(format!("資料庫的 metadata 缺少「{key}」")),
                Some(v) => v.as_uint().ok_or_else(|| LoadError(format!("資料庫的 metadata「{key}」型別不對"))),
            }
        };
        let major = uint("binary_format_major_version")?;
        let minor = uint("binary_format_minor_version")?;
        if major != 2 {
            return fail(format!("不支援這個版本的資料庫：{major}.{minor}"));
        }
        let ip_version = uint("ip_version")?;
        if ip_version != 6 {
            return fail(format!("不支援這個 IP 版本的資料庫：IPv{ip_version}"));
        }
        let record_size = uint("record_size")?;
        if !matches!(record_size, 24 | 28 | 32) {
            return fail(format!("不支援這個 record 大小：{record_size}"));
        }
        let node_count = uint("node_count")?;
        let node_count = u32::try_from(node_count).map_err(|_| LoadError("資料庫的節點數太大".into()))?;
        let database_type = match field("database_type") {
            Some(Value::String(s)) => s.clone(),
            Some(_) => return fail("資料庫的 metadata「database_type」型別不對"),
            None => return fail("資料庫的 metadata 缺少「database_type」"),
        };
        let build_epoch = uint("build_epoch")?;
        let record_size = record_size as u16;
        let node_bytes = usize::from(record_size) / 4;
        let tree_size = node_count as usize * node_bytes;
        // 同原版 `loadDB`：搜尋樹後面要接 16 個 0。
        if data.len() < tree_size + DATA_SEPARATOR
            || data[tree_size..tree_size + DATA_SEPARATOR].iter().any(|&b| b != 0)
        {
            return fail("資料庫檔案損壞：找不到資料區");
        }
        let mut db = GeoIpDatabase {
            data,
            node_count,
            record_size,
            node_bytes,
            data_start: tree_size + DATA_SEPARATOR,
            ipv4_start: None,
            database_type,
            build_epoch,
            cache: RwLock::new(HashMap::new()),
        };
        db.ipv4_start = db.find_ipv4_start();
        Ok(db)
    }

    /// 節點 `node` 的左（0）或右（1）record。
    fn record(&self, node: u32, right: bool) -> Option<u32> {
        let base = node as usize * self.node_bytes;
        let b = self.data.get(base..base + self.node_bytes)?;
        Some(match (self.record_size, right) {
            (24, false) => u32::from_be_bytes([0, b[0], b[1], b[2]]),
            (24, true) => u32::from_be_bytes([0, b[3], b[4], b[5]]),
            // 28 位元：中間那個位元組的高 4 位元屬於左邊、低 4 位元屬於右邊。
            (28, false) => u32::from_be_bytes([b[3] >> 4, b[0], b[1], b[2]]),
            (28, true) => u32::from_be_bytes([b[3] & 0x0f, b[4], b[5], b[6]]),
            (32, false) => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            (_, _) => u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        })
    }

    fn find_ipv4_start(&self) -> Option<u32> {
        let mut node = 0u32;
        for _ in 0..96 {
            if node >= self.node_count {
                return None;
            }
            node = self.record(node, false)?;
        }
        (node < self.node_count).then_some(node)
    }

    /// 查 IP 的國家代碼（ISO 3166-1 兩碼，大寫）；查不到時是 `None`。
    pub fn lookup(&self, ip: IpAddr) -> Option<String> {
        // `::ffff:a.b.c.d` 當成 IPv4 查。
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            v4 => v4,
        };
        let (mut node, bits): (u32, Vec<bool>) = match ip {
            IpAddr::V4(v4) => (self.ipv4_start?, bits_of(&v4.octets())),
            IpAddr::V6(v6) => (0, bits_of(&v6.octets())),
        };
        for bit in bits {
            if node >= self.node_count {
                break;
            }
            node = self.record(node, bit)?;
        }
        if node <= self.node_count {
            // 等於 node_count 表示「沒有資料」；小於表示樹走完了還停在節點上（壞掉的資料庫）。
            return None;
        }
        let offset = ((node - self.node_count) as usize).checked_sub(DATA_SEPARATOR)?;
        if let Some(code) = self.cache.read().ok().and_then(|c| c.get(&offset).cloned()) {
            return (!code.is_empty()).then_some(code);
        }
        let code = Decoder::new(&self.data, self.data_start)
            .decode_at(offset)
            .ok()
            .and_then(|record| record.get("country")?.get("iso_code")?.as_str().map(str::to_ascii_uppercase))
            .unwrap_or_default();
        if let Ok(mut cache) = self.cache.write() {
            cache.insert(offset, code.clone());
        }
        (!code.is_empty()).then_some(code)
    }
}

fn bits_of(bytes: &[u8]) -> Vec<bool> {
    bytes.iter().flat_map(|b| (0..8).rev().map(move |i| (b >> i) & 1 == 1)).collect()
}

/// 讀檔案結尾的 metadata（同原版 `readMetadata`：在最後 128 KiB 找最後一個標記）。
fn read_metadata(data: &[u8]) -> Result<Value, LoadError> {
    let tail_start = data.len().saturating_sub(MAX_METADATA_SIZE);
    let tail = &data[tail_start..];
    let Some(pos) = tail.windows(METADATA_MARK.len()).rposition(|w| w == METADATA_MARK) else {
        return fail("不是 MaxMind DB 格式的資料庫（找不到 metadata）");
    };
    let start = tail_start + pos + METADATA_MARK.len();
    // metadata 裡的指標以 metadata 的開頭為基準（規格）。
    let decoder = Decoder::new(data, start);
    match decoder.decode_at(0) {
        Ok(v @ Value::Map(_)) => Ok(v),
        _ => fail("資料庫的 metadata 格式不對"),
    }
}

/// 資料區的解碼器。`base` 是資料區（或 metadata）的開頭，指標都以它為基準。
struct Decoder<'a> {
    data: &'a [u8],
    base: usize,
    /// 還能解幾個值（`MAX_VALUES` 起算）。
    budget: Cell<u32>,
}

impl<'a> Decoder<'a> {
    fn new(data: &'a [u8], base: usize) -> Self {
        Decoder { data, base, budget: Cell::new(MAX_VALUES) }
    }
}

type DecodeResult<T> = Result<T, ()>;

impl Decoder<'_> {
    fn decode_at(&self, offset: usize) -> DecodeResult<Value> {
        let mut pos = self.base.checked_add(offset).ok_or(())?;
        self.decode(&mut pos, 0)
    }

    fn byte(&self, pos: usize) -> DecodeResult<u8> {
        self.data.get(pos).copied().ok_or(())
    }

    fn bytes(&self, pos: usize, len: usize) -> DecodeResult<&[u8]> {
        self.data.get(pos..pos.checked_add(len).ok_or(())?).ok_or(())
    }

    /// 解一個值，`pos` 移到它後面（指標的話移到指標後面，不是指到的值後面）。
    fn decode(&self, pos: &mut usize, depth: u32) -> DecodeResult<Value> {
        if depth > MAX_DEPTH || self.budget.get() == 0 {
            return Err(());
        }
        self.budget.set(self.budget.get() - 1);
        let control = self.byte(*pos)?;
        *pos += 1;
        let mut kind = control >> 5;
        if kind == 1 {
            // 指標（同原版 `readDataFieldDescriptor` 的 Pointer 分支）。
            let size = (control >> 3) & 0x03;
            let v = u32::from(control & 0x07);
            let b = self.bytes(*pos, usize::from(size) + 1)?;
            let target = match size {
                0 => (v << 8) | u32::from(b[0]),
                1 => ((v << 16) | (u32::from(b[0]) << 8) | u32::from(b[1])) + 2048,
                2 => ((v << 24) | (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2])) + 526_336,
                _ => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            };
            *pos += usize::from(size) + 1;
            let mut at = self.base.checked_add(target as usize).ok_or(())?;
            // 規格：指標指到的不能又是指標。
            if self.byte(at)? >> 5 == 1 {
                return Err(());
            }
            return self.decode(&mut at, depth + 1);
        }
        if kind == 0 {
            // 擴充型別：下一個位元組＋7。
            kind = self.byte(*pos)?.checked_add(7).ok_or(())?;
            *pos += 1;
            if kind <= 7 || kind > 15 {
                return Err(());
            }
        }
        let mut size = usize::from(control & 0x1f);
        match size {
            29 => {
                size = 29 + usize::from(self.byte(*pos)?);
                *pos += 1;
            }
            30 => {
                let b = self.bytes(*pos, 2)?;
                size = 285 + ((usize::from(b[0]) << 8) | usize::from(b[1]));
                *pos += 2;
            }
            31 => {
                let b = self.bytes(*pos, 3)?;
                size = 65_821 + ((usize::from(b[0]) << 16) | (usize::from(b[1]) << 8) | usize::from(b[2]));
                *pos += 3;
            }
            _ => {}
        }
        let take = |pos: &mut usize, len: usize| -> DecodeResult<&[u8]> {
            let b = self.bytes(*pos, len)?;
            *pos += len;
            Ok(b)
        };
        let uint = |b: &[u8]| b.iter().fold(0u64, |acc, &x| (acc << 8) | u64::from(x));
        Ok(match kind {
            2 => Value::String(String::from_utf8(take(pos, size)?.to_vec()).map_err(|_| ())?),
            3 => {
                if size != 8 {
                    return Err(());
                }
                Value::Double(f64::from_be_bytes(take(pos, 8)?.try_into().map_err(|_| ())?))
            }
            4 => Value::Bytes(take(pos, size)?.to_vec()),
            5 | 6 | 9 => {
                let max = match kind {
                    5 => 2,
                    6 => 4,
                    _ => 8,
                };
                if size > max {
                    return Err(());
                }
                Value::UInt(uint(take(pos, size)?))
            }
            7 => {
                let mut entries = Vec::with_capacity(size.min(64));
                for _ in 0..size {
                    let key = match self.decode(pos, depth + 1)? {
                        Value::String(s) => s,
                        _ => return Err(()),
                    };
                    let value = self.decode(pos, depth + 1)?;
                    entries.push((key, value));
                }
                Value::Map(entries)
            }
            8 => {
                if size > 4 {
                    return Err(());
                }
                // 不足 4 位元組時左邊補 0（規格），所以短的值都是正數。
                Value::Int(uint(take(pos, size)?) as u32 as i32)
            }
            10 => {
                if size > 16 {
                    return Err(());
                }
                Value::UInt128(take(pos, size)?.to_vec())
            }
            11 => {
                let mut items = Vec::with_capacity(size.min(64));
                for _ in 0..size {
                    items.push(self.decode(pos, depth + 1)?);
                }
                Value::Array(items)
            }
            14 => Value::Bool(size != 0),
            15 => {
                if size != 4 {
                    return Err(());
                }
                Value::Float(f32::from_be_bytes(take(pos, 4)?.try_into().map_err(|_| ())?))
            }
            // 12（data cache container）、13（end marker）不會出現在資料裡。
            _ => return Err(()),
        })
    }
}

/// 測試用：組出一個小的 MaxMind DB（只放 IPv4 或 IPv6 網段 → 國家代碼）。
#[cfg(test)]
pub mod writer {
    use super::*;

    #[derive(Clone, Copy)]
    enum Rec {
        Empty,
        Node(u32),
        Data(usize),
    }

    /// 編碼一個值（控制位元組＋長度＋內容）。
    pub fn encode(out: &mut Vec<u8>, value: &Value) {
        let header = |out: &mut Vec<u8>, kind: u8, size: usize| {
            let (first, extra): (u8, Vec<u8>) = if size < 29 {
                (size as u8, vec![])
            } else if size < 285 {
                (29, vec![(size - 29) as u8])
            } else if size < 65_821 {
                let s = size - 285;
                (30, vec![(s >> 8) as u8, s as u8])
            } else {
                let s = size - 65_821;
                (31, vec![(s >> 16) as u8, (s >> 8) as u8, s as u8])
            };
            if kind <= 7 {
                out.push((kind << 5) | first);
            } else {
                out.push(first);
                out.push(kind - 7);
            }
            out.extend(extra);
        };
        let trimmed = |v: u64, max: usize| -> Vec<u8> {
            let bytes = v.to_be_bytes();
            let skip = bytes.iter().take_while(|&&b| b == 0).count();
            bytes[skip.max(8 - max)..].to_vec()
        };
        match value {
            Value::String(s) => {
                header(out, 2, s.len());
                out.extend(s.as_bytes());
            }
            Value::UInt(v) => {
                let (kind, max) = if *v <= 0xffff {
                    (5, 2)
                } else if *v <= 0xffff_ffff {
                    (6, 4)
                } else {
                    (9, 8)
                };
                let b = trimmed(*v, max);
                header(out, kind, b.len());
                out.extend(b);
            }
            Value::Map(entries) => {
                header(out, 7, entries.len());
                for (k, v) in entries {
                    encode(out, &Value::String(k.clone()));
                    encode(out, v);
                }
            }
            Value::Array(items) => {
                header(out, 11, items.len());
                for v in items {
                    encode(out, v);
                }
            }
            Value::Bool(b) => header(out, 14, usize::from(*b)),
            Value::Double(d) => {
                header(out, 3, 8);
                out.extend(d.to_be_bytes());
            }
            other => panic!("測試的 writer 不支援 {other:?}"),
        }
    }

    /// 指向資料區 `target` 的指標（用最短的格式）。
    pub fn pointer(target: u32) -> Vec<u8> {
        if target < 2048 {
            vec![0x20 | ((target >> 8) as u8 & 0x07), target as u8]
        } else if target < 526_336 {
            let t = target - 2048;
            vec![0x28 | ((t >> 16) as u8 & 0x07), (t >> 8) as u8, t as u8]
        } else {
            let t = target - 526_336;
            vec![0x30 | ((t >> 24) as u8 & 0x07), (t >> 16) as u8, (t >> 8) as u8, t as u8]
        }
    }

    pub fn country_record(code: &str) -> Value {
        Value::Map(vec![
            ("continent".into(), Value::Map(vec![("code".into(), Value::String("AS".into()))])),
            (
                "country".into(),
                Value::Map(vec![
                    ("iso_code".into(), Value::String(code.into())),
                    ("names".into(), Value::Map(vec![("en".into(), Value::String(format!("Country {code}")))])),
                ]),
            ),
        ])
    }

    /// `networks`：(IPv6 位址的 16 位元組、前綴長度、國家代碼)。IPv4 寫成 `::a.b.c.d`、前綴＋96。
    /// 同一個國家的資料只寫一次，第二次以後用指標（測試指標解碼）。
    pub fn build(networks: &[([u8; 16], u8, &str)], record_size: u16, build_epoch: u64) -> Vec<u8> {
        // 資料區：每個國家一筆，其他網段用指標指過去。
        let mut data_section = Vec::new();
        let mut offsets: HashMap<String, usize> = HashMap::new();
        let mut leaf_offsets = Vec::new();
        for (_, _, code) in networks {
            let offset = match offsets.get(*code) {
                Some(&first) => {
                    let at = data_section.len();
                    data_section.extend(pointer(first as u32));
                    at
                }
                None => {
                    let at = data_section.len();
                    encode(&mut data_section, &country_record(code));
                    offsets.insert(code.to_string(), at);
                    at
                }
            };
            leaf_offsets.push(offset);
        }
        // 搜尋樹。
        let mut nodes: Vec<[Rec; 2]> = vec![[Rec::Empty, Rec::Empty]];
        for ((addr, prefix, _), &offset) in networks.iter().zip(&leaf_offsets) {
            let bits = bits_of(addr);
            let mut node = 0usize;
            for (i, &bit) in bits.iter().take(usize::from(*prefix)).enumerate() {
                let side = usize::from(bit);
                if i + 1 == usize::from(*prefix) {
                    nodes[node][side] = Rec::Data(offset);
                } else {
                    node = match nodes[node][side] {
                        Rec::Node(n) => n as usize,
                        _ => {
                            nodes.push([Rec::Empty, Rec::Empty]);
                            let n = nodes.len() - 1;
                            nodes[node][side] = Rec::Node(n as u32);
                            n
                        }
                    };
                }
            }
        }
        let node_count = nodes.len() as u32;
        let value = |r: Rec| -> u32 {
            match r {
                Rec::Empty => node_count,
                Rec::Node(n) => n,
                Rec::Data(off) => node_count + DATA_SEPARATOR as u32 + off as u32,
            }
        };
        let mut out = Vec::new();
        for [l, r] in &nodes {
            let (l, r) = (value(*l), value(*r));
            match record_size {
                24 => {
                    out.extend(&l.to_be_bytes()[1..]);
                    out.extend(&r.to_be_bytes()[1..]);
                }
                28 => {
                    out.extend(&l.to_be_bytes()[1..]);
                    out.push((((l >> 24) & 0x0f) << 4) as u8 | ((r >> 24) & 0x0f) as u8);
                    out.extend(&r.to_be_bytes()[1..]);
                }
                _ => {
                    out.extend(l.to_be_bytes());
                    out.extend(r.to_be_bytes());
                }
            }
        }
        out.extend([0u8; DATA_SEPARATOR]);
        out.extend(data_section);
        out.extend(METADATA_MARK);
        let metadata = Value::Map(vec![
            ("binary_format_major_version".into(), Value::UInt(2)),
            ("binary_format_minor_version".into(), Value::UInt(0)),
            ("build_epoch".into(), Value::UInt(build_epoch)),
            ("database_type".into(), Value::String("DBIP-Country-Lite".into())),
            ("description".into(), Value::Map(vec![("en".into(), Value::String("test".into()))])),
            ("ip_version".into(), Value::UInt(6)),
            ("languages".into(), Value::Array(vec![Value::String("en".into())])),
            ("node_count".into(), Value::UInt(u64::from(node_count))),
            ("record_size".into(), Value::UInt(u64::from(record_size))),
        ]);
        encode(&mut out, &metadata);
        out
    }

    pub fn v4(a: [u8; 4]) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[12..].copy_from_slice(&a);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::writer::*;
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn sample(record_size: u16) -> GeoIpDatabase {
        let tw6: [u8; 16] = "2001:b000::".parse::<std::net::Ipv6Addr>().unwrap().octets();
        let data = build(
            &[
                (v4([1, 0, 0, 0]), 96 + 8, "AU"),
                (v4([61, 216, 0, 0]), 96 + 16, "TW"),
                (v4([114, 32, 0, 0]), 96 + 11, "tw"),
                (tw6, 20, "TW"),
                (v4([8, 8, 8, 0]), 96 + 24, "US"),
            ],
            record_size,
            1_763_000_000,
        );
        GeoIpDatabase::load(data).expect("載入測試資料庫")
    }

    #[test]
    fn looks_up_ipv4_ipv6_and_mapped_addresses() {
        for record_size in [24, 28, 32] {
            let db = sample(record_size);
            assert_eq!(db.database_type, "DBIP-Country-Lite");
            assert_eq!(db.build_epoch, 1_763_000_000);
            assert_eq!(db.lookup(ip("1.2.3.4")).as_deref(), Some("AU"), "record_size {record_size}");
            assert_eq!(db.lookup(ip("61.216.5.6")).as_deref(), Some("TW"));
            // 代碼一律轉大寫。
            assert_eq!(db.lookup(ip("114.39.255.1")).as_deref(), Some("TW"));
            assert_eq!(db.lookup(ip("114.64.0.1")), None);
            assert_eq!(db.lookup(ip("8.8.8.8")).as_deref(), Some("US"));
            assert_eq!(db.lookup(ip("8.8.9.8")), None);
            // 這一筆在資料區是指向 61.216.0.0/16 那筆的指標。
            assert_eq!(db.lookup(ip("2001:b000::1")).as_deref(), Some("TW"));
            assert_eq!(db.lookup(ip("2001:c000::1")), None);
            // IPv4-mapped IPv6 當成 IPv4 查。
            assert_eq!(db.lookup(ip("::ffff:61.216.1.1")).as_deref(), Some("TW"));
            // 查第二次走快取。
            assert_eq!(db.lookup(ip("61.216.5.6")).as_deref(), Some("TW"));
        }
    }

    #[test]
    fn rejects_broken_files() {
        assert!(GeoIpDatabase::load(Vec::new()).is_err());
        assert!(GeoIpDatabase::load(b"not a database".to_vec()).is_err());
        let good = build(&[(v4([1, 0, 0, 0]), 104, "AU")], 24, 1);
        // 資料區前面的 16 個 0 被改掉。
        let separator = GeoIpDatabase::load(good.clone()).unwrap().data_start - DATA_SEPARATOR;
        let mut broken = good.clone();
        broken[separator + 3] = 1;
        assert_eq!(GeoIpDatabase::load(broken).unwrap_err().0, "資料庫檔案損壞：找不到資料區");
        // 截斷：metadata 不完整。
        let cut = good[..good.len() - 3].to_vec();
        assert!(GeoIpDatabase::load(cut).is_err());
        // 不支援的版本。
        let mut v3 = Vec::new();
        v3.extend(METADATA_MARK);
        encode(
            &mut v3,
            &Value::Map(vec![
                ("binary_format_major_version".into(), Value::UInt(3)),
                ("binary_format_minor_version".into(), Value::UInt(0)),
            ]),
        );
        assert_eq!(GeoIpDatabase::load(v3).unwrap_err().0, "不支援這個版本的資料庫：3.0");
    }

    #[test]
    fn corrupt_data_does_not_panic() {
        let good = build(
            &[(v4([1, 0, 0, 0]), 104, "AU"), (v4([2, 0, 0, 0]), 104, "AU"), (v4([3, 0, 0, 0]), 104, "JP")],
            24,
            1,
        );
        let db = GeoIpDatabase::load(good.clone()).unwrap();
        let data_start = db.data_start;
        let metadata_at = good.windows(METADATA_MARK.len()).rposition(|w| w == METADATA_MARK).unwrap();
        // 把資料區每個位元組都改成各種值，查詢不能 panic。
        for at in data_start..metadata_at {
            for value in [0x00, 0x20, 0x3f, 0xe0, 0xff, 0x5d] {
                let mut bad = good.clone();
                bad[at] = value;
                if let Ok(db) = GeoIpDatabase::load(bad) {
                    for addr in ["1.1.1.1", "2.2.2.2", "3.3.3.3"] {
                        let _ = db.lookup(ip(addr));
                    }
                }
            }
        }
    }

    #[test]
    fn decodes_every_type_and_long_sizes() {
        let long = "x".repeat(300);
        let huge = "y".repeat(70_000);
        let value = Value::Map(vec![
            ("long".into(), Value::String(long)),
            ("huge".into(), Value::String(huge)),
            ("u16".into(), Value::UInt(0x1234)),
            ("u32".into(), Value::UInt(0x1234_5678)),
            ("u64".into(), Value::UInt(0x1234_5678_9abc)),
            ("zero".into(), Value::UInt(0)),
            ("flag".into(), Value::Bool(true)),
            ("pi".into(), Value::Double(std::f64::consts::PI)),
            ("list".into(), Value::Array(vec![Value::String("a".into()), Value::UInt(7)])),
        ]);
        let mut data = Vec::new();
        encode(&mut data, &value);
        let decoded = Decoder::new(&data, 0).decode_at(0).unwrap();
        assert_eq!(decoded, value);
    }

    #[test]
    fn self_referencing_map_stops() {
        // 一個 map 的三個值都是指向自己的指標：要在上限內放棄，不能無限遞迴或跑很久。
        let mut data = vec![0xe3];
        for key in ["a", "b", "c"] {
            encode(&mut data, &Value::String(key.into()));
            data.extend(pointer(0));
        }
        let started = std::time::Instant::now();
        assert!(Decoder::new(&data, 0).decode_at(0).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn pointer_formats() {
        // 三種長度的指標都要指到同一個字串。
        for target in [5u32, 3000, 600_000] {
            let mut data = vec![0u8; target as usize];
            encode(&mut data, &Value::String("TW".into()));
            let at = data.len();
            data.extend(pointer(target));
            let mut pos = at;
            let v = Decoder::new(&data, 0).decode(&mut pos, 0).unwrap();
            assert_eq!(v, Value::String("TW".into()), "target {target}");
            assert_eq!(pos, data.len(), "指標後面就是下一個值");
        }
        // 指到指標：不合法。
        let mut data = pointer(2);
        data.extend(pointer(0));
        assert!(Decoder::new(&data, 0).decode_at(0).is_err());
    }
}
