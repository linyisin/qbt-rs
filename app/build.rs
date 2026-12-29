// qbt-rs — 建置 Windows 版時，把圖示與版本資訊放進執行檔（檔案總管、工作列會顯示）
// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../packaging/windows/qbt-rs.ico");
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../packaging/windows/qbt-rs.ico");
        resource.set("FileDescription", "qbt-rs");
        if let Err(e) = resource.compile() {
            panic!("無法把圖示放進執行檔（需要 Windows SDK 的 rc.exe）：{e}");
        }
    }
}
