// qbt-rs — 介面鎖定密碼的雜湊（qBittorrent「檢視 → 鎖定 qBittorrent」的密碼）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent（commit d9aae7f）src/base/utils/password.cpp 的 PBKDF2 部分：
//   PBKDF2-HMAC-SHA512、100000 次、16 位元組隨機 salt、64 位元組輸出，存成
//   「base64(salt):base64(key)」（和 qBittorrent 的 Locking/password_PBKDF2 格式相同）；
//   比對時用固定時間的比較（這裡交給 aws-lc-rs 的 pbkdf2::verify）。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2023  Vladimir Golovnev <glassez@yandex.ru>
// Copyright (C) 2018  Mike Tzou (Chocobo1)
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

use std::num::NonZeroU32;

use aws_lc_rs::pbkdf2;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// qBittorrent `hashIterations`。
const ITERATIONS: NonZeroU32 = NonZeroU32::new(100_000).unwrap();
const SALT_LEN: usize = 16;
const KEY_LEN: usize = 64;

/// 鎖定密碼最少幾個字（qBittorrent `defineUILockPassword`）。
pub const MIN_LOCK_PASSWORD_CHARS: usize = 3;

/// 產生「salt:key」；隨機數取不到時是 `None`（qBittorrent 回傳空的）。
pub fn generate(password: &str) -> Option<String> {
    let mut salt = [0u8; SALT_LEN];
    aws_lc_rs::rand::fill(&mut salt).ok()?;
    let mut key = [0u8; KEY_LEN];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA512, ITERATIONS, &salt, password.as_bytes(), &mut key);
    Some(format!("{}:{}", STANDARD.encode(salt), STANDARD.encode(key)))
}

/// 密碼對不對（qBittorrent `PBKDF2::verify`）。格式不對的一律不對。
pub fn verify(secret: &str, password: &str) -> bool {
    let Some((salt, key)) = secret.split_once(':') else { return false };
    let (Ok(salt), Ok(key)) = (STANDARD.decode(salt), STANDARD.decode(key)) else { return false };
    if key.len() != KEY_LEN {
        return false;
    }
    pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA512, ITERATIONS, &salt, password.as_bytes(), &key).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_and_verify() {
        let secret = generate("鎖定密碼").unwrap();
        let (salt, key) = secret.split_once(':').unwrap();
        assert_eq!(STANDARD.decode(salt).unwrap().len(), SALT_LEN);
        assert_eq!(STANDARD.decode(key).unwrap().len(), KEY_LEN);
        assert!(verify(&secret, "鎖定密碼"));
        assert!(!verify(&secret, "鎖定密"));
        assert!(!verify(&secret, ""));
        assert_ne!(generate("鎖定密碼").unwrap(), secret, "每次的 salt 不同");
        // 格式不對。
        assert!(!verify("", "x"));
        assert!(!verify("沒有冒號", "x"));
        assert!(!verify("!!!:???", "x"));
        assert!(!verify(&format!("{salt}:{}", STANDARD.encode([0u8; 8])), "鎖定密碼"));
    }

    // 和 qBittorrent 的格式相容：這個值是用 Python 的 hashlib.pbkdf2_hmac("sha512", b"adminadmin",
    // salt=16 個 0x07, 100000, 64) 另外算出來的（qBittorrent 用同一組參數）。
    #[test]
    fn matches_an_independently_computed_value() {
        let secret = "BwcHBwcHBwcHBwcHBwcHBw==:fSlFlw86ctChTdrGyHgnwD2ftPH5Jn7dtQvnGMNrRYabFJ276Xd6RqHer14Pyi/zI0DRYxFxPWEmseu6xD80Sg==";
        assert!(verify(secret, "adminadmin"));
        assert!(!verify(secret, "adminadmiN"));
    }
}
