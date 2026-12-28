// qbt-rs — 磁碟可用空間
// SPDX-License-Identifier: GPL-3.0-or-later
//
// qBittorrent 的狀態列顯示預設儲存路徑所在磁碟的可用空間（`Utils::Fs::freeDiskSpaceOnPath`，
// 用 QStorageInfo::bytesAvailable：一般使用者可以用的量，不含保留給 root 的部分）。
// 路徑還不存在時（例如還沒下載過任何東西），往上找第一個存在的資料夾。

use std::path::Path;

/// `path` 所在磁碟上，目前使用者可用的位元組數；查不到為 `None`。
pub fn free_space(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.exists())?;
    available(existing)
}

#[cfg(unix)]
fn available(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: c_path 是以 NUL 結尾的字串，stat 是可寫入的 statvfs。
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    // f_bavail：非特權使用者可用的區塊數；單位是 f_frsize。
    #[allow(clippy::unnecessary_cast)]
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

#[cfg(windows)]
fn available(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free_to_caller: u64 = 0;
    // SAFETY: wide 以 0 結尾；其他兩個輸出參數可以是 null。
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_to_caller, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free_to_caller)
}

#[cfg(not(any(unix, windows)))]
fn available(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_of_a_real_folder_and_a_missing_one() {
        let here = std::env::temp_dir();
        let free = free_space(&here).expect("暫存資料夾所在磁碟應該查得到可用空間");
        assert!(free > 0);
        // 不存在的子資料夾：用最近的上層資料夾。
        let missing = here.join("qbt-rs-不存在的資料夾/更深一層");
        assert_eq!(free_space(&missing).map(|f| f > 0), Some(true));
    }
}
