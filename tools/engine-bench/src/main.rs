// qbt-rs — 比較 rqbit fork 和 libtorrent（用 qBittorrent 的設定）：速度、CPU、記憶體、硬碟
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 只走本機，DHT、LSD、UPnP、tracker 全部關閉。用法與讀法見 README.md。

#[cfg(target_os = "linux")]
mod app;
mod peer;
mod probe;
mod proc;
mod report;
mod scenario;

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use proc::Program;
use report::Results;
use scenario::{Scenario, Setup, SCENARIOS};

const USAGE: &str = "\
用法：engine-bench [選項]

  --python <路徑>     裝了 libtorrent 的 Python；沒有就只量 rqbit，對手也是 rqbit
  --runs <次數>       每個情境跑幾輪（預設 5）
  --only <名稱,…>     只跑名稱裡有這些字的情境
  --work <資料夾>     工作資料夾，要在記憶體磁碟上（預設是系統的暫存資料夾）
  --disk-dir <資料夾> 真的磁碟上的資料夾；給了才量硬碟的情境
  --rqbit <路徑>      rqbit 改用另一個 engine-bench 執行檔裡的（比較兩個版本）
  --json <路徑>       把結果存起來
  --compare <路徑>    和之前存的結果比
  --mib <大小>        每個情境的內容都改成這個大小（檢查工具本身用）
  --list              列出情境
  --app <qbt-rs>      改成比較完整的程式：這個 qbt-rs 執行檔和 Flatpak 的 qBittorrent
  --torrents <數量,…>  --app：分別用幾個 torrent（預設 0,1000,5000）
  --screen <寬x高>     --app：視窗大小（預設 1280x800）";

#[derive(Default)]
struct Args {
    python: Option<String>,
    runs: usize,
    only: Vec<String>,
    work: Option<PathBuf>,
    disk_dir: Option<PathBuf>,
    rqbit: Option<String>,
    json: Option<PathBuf>,
    compare: Option<PathBuf>,
    mib: Option<u64>,
    app: Option<PathBuf>,
    torrents: Vec<usize>,
    screen: Option<(u16, u16)>,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>> {
    let mut out = Args { runs: 5, torrents: vec![0, 1000, 5000], ..Args::default() };
    while let Some(flag) = args.next() {
        let mut value = || args.next().with_context(|| format!("{flag} 後面少了參數值"));
        match flag.as_str() {
            "--python" => out.python = Some(value()?),
            "--runs" => out.runs = value()?.parse::<usize>()?.max(1),
            "--only" => out.only = value()?.split(',').map(|s| s.trim().to_string()).collect(),
            "--work" => out.work = Some(value()?.into()),
            "--disk-dir" => out.disk_dir = Some(value()?.into()),
            "--rqbit" => out.rqbit = Some(value()?),
            "--json" => out.json = Some(value()?.into()),
            "--compare" => out.compare = Some(value()?.into()),
            "--mib" => out.mib = Some(value()?.parse::<u64>()?.max(1)),
            "--app" => out.app = Some(value()?.into()),
            "--screen" => {
                let size = value()?;
                let (width, height) = size.split_once('x').context("--screen 要像 3840x2160")?;
                out.screen = Some((width.parse()?, height.parse()?));
            }
            "--torrents" => {
                out.torrents = value()?.split(',').map(|n| n.trim().parse()).collect::<Result<_, _>>()?;
            }
            "--list" => {
                for s in SCENARIOS {
                    println!("{}：{}（{} MiB）", s.name, s.about, s.mib);
                }
                return Ok(None);
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(None);
            }
            other => bail!("不認得「{other}」\n\n{USAGE}"),
        }
    }
    Ok(Some(out))
}

/// 剛好是某個情境的名稱時只要那一個（「μTP-20」不包含「μTP-200」），否則是名稱裡有這些字的。
fn matches(wanted: &str, name: &str) -> bool {
    if SCENARIOS.iter().any(|s| s.name == wanted) {
        name == wanted
    } else {
        name.contains(wanted)
    }
}

/// 自己建立、結束時刪掉的工作資料夾。
struct WorkDir(PathBuf);

impl WorkDir {
    fn new(parent: &Path) -> Result<WorkDir> {
        let path = parent.join(format!("engine-bench-{}", std::process::id()));
        std::fs::create_dir(&path).with_context(|| format!("無法建立 {}", path.display()))?;
        Ok(WorkDir(path))
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "linux")]
fn compare_apps(app: &Path, args: &Args, before: Option<&Results>) -> Result<()> {
    let installed = std::process::Command::new("flatpak")
        .args(["info", "--user", "org.qbittorrent.qBittorrent"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let work = WorkDir::new(&args.work.clone().unwrap_or_else(std::env::temp_dir))?;
    let setup = app::Setup {
        qbt_rs: app.canonicalize().with_context(|| format!("找不到 {}", app.display()))?,
        qbittorrent: installed.is_ok_and(|s| s.success()),
        runs: args.runs,
        torrents: args.torrents.clone(),
        screen: args.screen,
        work: work.0.clone(),
    };
    let (results, names) = app::run(&setup)?;
    let order: Vec<&str> = names.iter().map(String::as_str).collect();
    println!("{}", results.table(["qbt-rs", "qBittorrent"], &order, before));
    if let Some(path) = &args.json {
        std::fs::write(path, serde_json::to_vec_pretty(&results)?)?;
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn compare_apps(_: &Path, _: &Args, _: Option<&Results>) -> Result<()> {
    bail!("--app 只能在 Linux 上用")
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1).peekable();
    // 子行程：rqbit 的 peer。
    if args.peek().is_some_and(|a| a == "peer") {
        return peer::run(&args.nth(1).context("少了 peer 的設定")?);
    }
    if args.peek().is_some_and(|a| a == "probe") {
        return probe::run(&args.nth(1).context("少了 probe 的設定")?);
    }
    let Some(args) = parse(args)? else { return Ok(()) };
    if cfg!(debug_assertions) && args.mib.is_none() {
        bail!("請用 cargo run --release：沒有最佳化的數字沒有意義");
    }
    let before: Option<Results> = match &args.compare {
        Some(path) => Some(serde_json::from_slice(&std::fs::read(path)?).context("看不懂之前的結果")?),
        None => None,
    };
    if let Some(app) = &args.app {
        return compare_apps(app, &args, before.as_ref());
    }
    let me = std::env::current_exe()?.to_str().context("執行檔的路徑不是 UTF-8")?.to_string();
    let rqbit = Program(vec![args.rqbit.clone().unwrap_or_else(|| me.clone()), "peer".into()]);
    let work = WorkDir::new(&args.work.clone().unwrap_or_else(std::env::temp_dir))?;
    let disk_work = args.disk_dir.as_deref().map(WorkDir::new).transpose()?;
    let mut engines = vec![("rqbit", rqbit)];
    let other = match &args.python {
        Some(python) => {
            let script = work.0.join("lt_peer.py");
            std::fs::write(&script, include_str!("../lt_peer.py"))?;
            let script = script.to_str().context("工作資料夾的路徑不是 UTF-8")?.to_string();
            let program = Program(vec![python.clone(), "-I".into(), "-W".into(), "ignore".into(), script]);
            engines.push(("libtorrent", program.clone()));
            program
        }
        None => Program(vec![me, "peer".into()]),
    };
    let setup = Setup {
        engines,
        other,
        runs: args.runs,
        work: work.0.clone(),
        disk_work: disk_work.as_ref().map(|d| d.0.clone()),
    };

    let mut results = Results::default();
    let mut failed = Vec::new();
    for scenario in SCENARIOS {
        let wanted = args.only.is_empty() || args.only.iter().any(|o| matches(o, scenario.name));
        if !wanted || (scenario.disk && setup.disk_work.is_none()) {
            continue;
        }
        let scenario = Scenario { mib: args.mib.unwrap_or(scenario.mib), ..*scenario };
        eprintln!("{}：{}", scenario.name, scenario.about);
        // 一個情境失敗不影響其他的，最後再說。
        if let Err(e) = scenario.run(&setup, &mut results) {
            eprintln!("  失敗：{e:#}");
            failed.push(scenario.name);
        }
    }
    let order: Vec<&str> = SCENARIOS.iter().map(|s| s.name).collect();
    println!("{}", results.table(["rqbit", "libtorrent"], &order, before.as_ref()));
    if let Some(path) = &args.json {
        std::fs::write(path, serde_json::to_vec_pretty(&results)?)?;
    }
    if !failed.is_empty() {
        bail!("沒有量完的情境：{}", failed.join("、"));
    }
    if results.0.is_empty() {
        bail!("沒有符合的情境，用 --list 看有哪些");
    }
    Ok(())
}
