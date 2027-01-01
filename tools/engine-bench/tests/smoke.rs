// qbt-rs — engine-bench：工具本身跑得起來（rqbit 對 rqbit、很小的內容，不看數字）
// SPDX-License-Identifier: GPL-3.0-or-later

use std::process::Command;

#[test]
fn runs_without_libtorrent() {
    let json = std::env::temp_dir().join(format!("engine-bench-smoke-{}.json", std::process::id()));
    let run = |only: &str, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_engine-bench"))
            .args(["--runs", "1", "--mib", "2", "--only", only])
            .args(extra)
            .output()
            .unwrap()
    };
    let path = json.to_str().unwrap();
    let out = run("下載-加密,上傳-4,檢查,μTP-本機", &["--json", path]);
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{stdout}\n{stderr}");
    for scenario in ["下載-加密", "上傳-4", "檢查", "μTP-本機"] {
        assert!(stdout.contains(&format!("| {scenario} | 速度 MiB/s | ")), "{stdout}\n{stderr}");
    }
    // 和剛才的結果比。
    let out = run("檢查", &["--compare", path]);
    let _ = std::fs::remove_file(&json);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("| 之前 |"));
}
