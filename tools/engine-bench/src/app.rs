// qbt-rs — engine-bench：比較完整的程式（qbt-rs 和 qBittorrent）：啟動、閒置與操作
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 兩個程式都在同一個獨立的 X 視窗（Xwayland）裡、用暫時的設定資料夾、在只有 lo 的網路裡執行，不碰
// 使用者自己的設定、桌面與網路。畫面從外面看：像素變了才算數，所以兩邊的量法一樣。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use librqbit::torrent_creator::{create_torrent_file, TorrentCreatorOptions, TorrentFormat};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, MapState, Window, BUTTON_PRESS_EVENT};
use x11rb::protocol::xproto::{BUTTON_RELEASE_EVENT, MOTION_NOTIFY_EVENT};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::report::{Metric, Results};

static SCREEN: std::sync::OnceLock<(u16, u16)> = std::sync::OnceLock::new();

/// 視窗大小，等於整個螢幕。
fn screen() -> (u16, u16) {
    *SCREEN.get().unwrap_or(&(1280, 800))
}

pub struct Setup {
    pub qbt_rs: PathBuf,
    /// 用 Flatpak 裝的 qBittorrent。沒有就只量 qbt-rs。
    pub qbittorrent: bool,
    pub runs: usize,
    pub torrents: Vec<usize>,
    pub screen: Option<(u16, u16)>,
    pub work: PathBuf,
}

#[derive(Clone, Copy, PartialEq)]
enum Program {
    QbtRs,
    QBittorrent,
}

impl Program {
    fn name(self) -> &'static str {
        match self {
            Program::QbtRs => "qbt-rs",
            Program::QBittorrent => "qBittorrent",
        }
    }
}

pub fn run(setup: &Setup) -> Result<(Results, Vec<String>)> {
    if let Some(size) = setup.screen {
        let _ = SCREEN.set(size);
    }
    let mut results = Results::default();
    let mut names = Vec::new();
    let display = Display::start()?;
    let mut programs = vec![Program::QbtRs];
    if setup.qbittorrent {
        programs.push(Program::QBittorrent);
    }
    for &count in &setup.torrents {
        let name = format!("{count} 個 torrent");
        eprintln!("{name}：準備");
        let content = Content::create(&setup.work.join(format!("content-{count}")), count)?;
        let mut profiles = Vec::new();
        for &program in &programs {
            let folder = setup.work.join(format!("{}-{count}", program.name()));
            prepare(setup, &display, program, &folder, &content)?;
            profiles.push((program, folder));
        }
        for run in 0..setup.runs {
            eprintln!("{name}：第 {} 輪", run + 1);
            if run % 2 == 1 {
                profiles.reverse();
            }
            for (program, folder) in &profiles {
                let mut add = |metric, value| results.add(&name, program.name(), metric, value);
                measure(setup, &display, *program, folder, count, &mut add)
                    .with_context(|| format!("{}，{name}", program.name()))?;
            }
        }
        std::fs::remove_dir_all(&content.folder)?;
        for (_, folder) in profiles {
            std::fs::remove_dir_all(folder)?;
        }
        names.push(name);
    }
    Ok((results, names))
}

/// 加入全部的 torrent，等檢查完，正常結束。
fn prepare(setup: &Setup, display: &Display, program: Program, folder: &Path, content: &Content) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    if program == Program::QBittorrent {
        // 命令列上有很多 torrent 時，它幾分鐘都不顯示視窗；直接給它續傳檔。
        content.write_qbittorrent_resume_data(&folder.join("qBittorrent/data/BT_backup"))?;
    }
    let add = if program == Program::QbtRs { &content.torrents[..] } else { &[] };
    let app = App::start(setup, display, program, folder, &content.folder, add)?;
    app.wait_for_window(display)?;
    // 加完之後 CPU 會安靜下來。
    let start = Instant::now();
    let mut quiet = 0;
    while quiet < 3 {
        if start.elapsed() > Duration::from_secs(600) {
            bail!("{} 等了 10 分鐘還沒加完", program.name());
        }
        let before = app.cpu()?;
        std::thread::sleep(Duration::from_secs(2));
        quiet = if app.cpu()? - before < 0.6 { quiet + 1 } else { 0 };
    }
    app.quit()
}

fn measure(
    setup: &Setup,
    display: &Display,
    program: Program,
    folder: &Path,
    count: usize,
    add: &mut impl FnMut(Metric, f64),
) -> Result<()> {
    let app = App::start(setup, display, program, folder, folder, &[])?;
    app.wait_for_window(display)?;
    // 記下每次變化，等畫面不太變了，再回頭看從什麼時候起就和最後的樣子差不多（之後只有零星的狀態更新）。
    let quiet = Duration::from_secs(if count > 0 { 6 } else { 3 });
    let area = (0, 0, screen().0, screen().1);
    let mut frames = vec![(Instant::now(), display.capture(area)?)];
    let start = Instant::now();
    while frames.last().is_some_and(|f| f.0.elapsed() < quiet) && start.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(5));
        let now = display.capture(area)?;
        if frames.last().is_none_or(|f| difference(&f.1, &now) > 0.005) {
            frames.push((Instant::now(), now));
        }
    }
    let last = frames.last().context("沒有畫面")?.1.clone();
    let loading = frames.iter().rposition(|f| difference(&f.1, &last) > 0.05);
    let loaded = frames[loading.map_or(0, |i| i + 1)].0;
    add(Metric::Start, (loaded - app.started()?).as_secs_f64() * 1000.0);
    if let Some(shots) = std::env::var_os("APP_BENCH_SHOTS") {
        let path = PathBuf::from(&shots).join(format!("{}-{count}.ppm", program.name()));
        std::fs::write(path, ppm(&last, screen().1))?;
        let loaded = &frames[loading.map_or(0, |i| i + 1)].1;
        std::fs::write(
            PathBuf::from(shots).join(format!("{}-{count}-loaded.ppm", program.name())),
            ppm(loaded, screen().1),
        )?;
    }

    const IDLE: Duration = Duration::from_secs(15);
    let (cpu, start) = (app.cpu()?, Instant::now());
    std::thread::sleep(IDLE);
    add(Metric::IdleCpu, (app.cpu()? - cpu).max(0.0) / start.elapsed().as_secs_f64() * 100.0);
    add(Metric::Pss, app.memory()?);

    if count > 0 {
        add(Metric::Select, response(display, Input::Click)?);
        add(Metric::Scroll, response(display, Input::Wheel)?);
        if program == Program::QbtRs {
            check_repaint(display)?;
        }
    }
    app.quit()
}

/// 介面只重畫有變的部分。操作之後的畫面，要和整張重畫的一樣，否則就是有殘影。
fn check_repaint(display: &Display) -> Result<()> {
    let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
    // 在列表與側欄到處移動、點選、捲動、開關右鍵選單。避開選單列，才不會按到「結束」。
    for i in 0..30i16 {
        display.move_to(20 + i * 37, 120 + i * 8)?;
        wait(30);
        match i % 6 {
            1 => display.press(1)?,
            2 => display.press(3)?,
            3 => (0..=i).try_for_each(|_| display.press(5))?,
            5 => (0..i / 2).try_for_each(|_| display.press(4))?,
            _ => {}
        }
        wait(30);
    }
    // 關掉還開著的選單：調整視窗大小時選單會自己關掉。
    display.move_to(300, 400)?;
    display.press(1)?;
    compare_with_redrawn(display, "列表")?;
    // 半透明的背景與陰影：重複疊上去會越來越暗。
    let scale = std::env::var("WINIT_X11_SCALE_FACTOR").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0f32);
    display.move_to((349.0 * scale) as i16, (49.0 * scale) as i16)?;
    wait(100);
    display.press(1)?;
    wait(500);
    for i in 0..30i16 {
        display.move_to(screen().0 as i16 / 2 - 200 + i * 13, screen().1 as i16 / 2 - 100 + i * 7)?;
        wait(30);
    }
    compare_with_redrawn(display, "設定")
}

fn compare_with_redrawn(display: &Display, what: &str) -> Result<()> {
    // 不含詳細面板與狀態列：那裡有每秒在變的時間。
    let height = screen().1 / 5 * 3;
    let area = (0, 0, screen().0, height);
    let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
    // 等提示文字與滑過的底色消失。
    display.move_to(screen().0 as i16 - 3, screen().1 as i16 - 3)?;
    wait(1000);
    let kept = display.capture(area)?;
    display.resize(screen().0 - 40, screen().1 - 40)?;
    wait(300);
    display.resize(screen().0, screen().1)?;
    wait(700);
    let redrawn = display.capture(area)?;
    let difference = difference(&kept, &redrawn) * 100.0;
    if let Some(shots) = std::env::var_os("APP_BENCH_SHOTS") {
        std::fs::write(PathBuf::from(&shots).join(format!("{what}.ppm")), ppm(&kept, height))?;
        std::fs::write(PathBuf::from(&shots).join(format!("{what}-整張重畫.ppm")), ppm(&redrawn, height))?;
    }
    // 閃爍的游標大約 0.002%。
    if difference > 0.01 {
        bail!("{what}：重畫之後有 {difference:.3}% 的畫面不一樣，有殘影");
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Input {
    /// 輪流點兩列。
    Click,
    /// 滾輪一格。
    Wheel,
}

/// 操作之後到畫面更新的時間（毫秒，中位數）。
fn response(display: &Display, input: Input) -> Result<f64> {
    // torrent 列表的中間。
    let area = (300, 150, 600, 200);
    let mut times = Vec::new();
    display.move_to(500, 200)?;
    std::thread::sleep(Duration::from_millis(500));
    for i in 0..20 {
        if input == Input::Click {
            display.move_to(500, if i % 2 == 0 { 200 } else { 300 })?;
            std::thread::sleep(Duration::from_millis(300));
        }
        let before = display.capture(area)?;
        let start = Instant::now();
        // 滾輪往下、往上輪流，才不會捲到底。
        display.press(match input {
            Input::Click => 1,
            Input::Wheel => 5 - (i % 2) as u8,
        })?;
        loop {
            if difference(&before, &display.capture(area)?) > 0.002 {
                times.push(start.elapsed().as_secs_f64() * 1000.0);
                break;
            }
            if start.elapsed() > Duration::from_secs(3) {
                let what = if input == Input::Click { "點選" } else { "捲動" };
                if let Some(shots) = std::env::var_os("APP_BENCH_SHOTS") {
                    let now = display.capture((0, 0, screen().0, screen().1))?;
                    std::fs::write(PathBuf::from(shots).join(format!("{what}-沒有變.ppm")), ppm(&now, screen().1))?;
                }
                bail!("第 {} 次{what}之後畫面沒有變", i + 1);
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(crate::report::median(&times))
}

/// 每個像素 4 bytes；不同的像素佔幾成。
fn difference(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() {
        return 1.0;
    }
    let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
    a.iter().zip(b).filter(|(a, b)| a[..3] != b[..3]).count() as f64 / a.len().max(1) as f64
}

fn ppm(pixels: &[u8], height: u16) -> Vec<u8> {
    let mut out = format!("P6 {} {height} 255\n", screen().0).into_bytes();
    out.extend(pixels.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]));
    out
}

/// 每個 torrent 一個 16 KiB 的檔案（一個 piece），資料都在，所以加入後就是做種。
struct Content {
    folder: PathBuf,
    torrents: Vec<PathBuf>,
    info_hashes: Vec<[u8; 20]>,
}

impl Content {
    fn create(folder: &Path, count: usize) -> Result<Content> {
        let list = folder.with_extension("torrents");
        std::fs::create_dir_all(folder)?;
        std::fs::create_dir_all(&list)?;
        let (mut torrents, mut info_hashes) = (Vec::new(), Vec::new());
        for i in 0..count {
            let file = folder.join(format!("Some.Show.S{:02}E{:03}.1080p.WEB.x264-{i}.mkv", i / 100 + 1, i % 100));
            let bytes: Vec<u8> = (0..16 * 1024usize).map(|b| (b * 31 + i * 7 + b / 256) as u8).collect();
            std::fs::write(&file, bytes)?;
            let options = TorrentCreatorOptions { format: TorrentFormat::V1, ..TorrentCreatorOptions::default() };
            let made = create_torrent_file(&file, &options, &AtomicU64::new(0), &AtomicBool::new(false))?;
            let torrent = list.join(format!("{i}.torrent"));
            std::fs::write(&torrent, &made.bytes)?;
            torrents.push(torrent);
            info_hashes.push(made.info_hash_v1.context("沒有 info hash")?.0);
        }
        Ok(Content { folder: folder.to_owned(), torrents, info_hashes })
    }

    /// qBittorrent 的續傳檔（`BencodeResumeDataStorage`）：已經下載完、正在做種。
    fn write_qbittorrent_resume_data(&self, folder: &Path) -> Result<()> {
        std::fs::create_dir_all(folder)?;
        let save_path = self.folder.to_str().context("路徑不是 UTF-8")?;
        let text = |s: &str| [format!("{}:", s.len()).as_bytes(), s.as_bytes()].concat();
        for (torrent, info_hash) in self.torrents.iter().zip(&self.info_hashes) {
            let name: String = info_hash.iter().map(|b| format!("{b:02x}")).collect();
            std::fs::copy(torrent, folder.join(format!("{name}.torrent")))?;
            // 鍵要照順序。
            let entries: [(&str, Vec<u8>); 8] = [
                ("auto_managed", b"i1e".to_vec()),
                ("file-format", text("libtorrent resume file")),
                ("file-version", b"i1e".to_vec()),
                ("info-hash", [b"20:".as_slice(), info_hash].concat()),
                ("pieces", b"1:\x01".to_vec()),
                ("qBt-savePath", text(save_path)),
                ("qBt-seedStatus", b"i1e".to_vec()),
                ("save_path", text(save_path)),
            ];
            let mut resume = b"d".to_vec();
            for (key, value) in entries {
                resume.extend(text(key));
                resume.extend(value);
            }
            resume.push(b'e');
            std::fs::write(folder.join(format!("{name}.fastresume")), resume)?;
        }
        Ok(())
    }
}

/// 執行中的程式。丟掉時強制結束。
struct App {
    program: Program,
    child: Child,
    /// 執行檔的檔名。
    executable: String,
    /// 命令列裡有它的就是這個程式（或它的子行程）。
    folder: String,
}

impl App {
    fn start(
        setup: &Setup,
        display: &Display,
        program: Program,
        folder: &Path,
        save_to: &Path,
        add: &[PathBuf],
    ) -> Result<App> {
        let text = |p: &Path| p.to_str().map(str::to_string).context("路徑不是 UTF-8");
        // 只有 lo（而且沒有啟用）的網路：不會連到任何地方。
        let mut command = Command::new("unshare");
        command.args(["-Urn", "--"]);
        match program {
            Program::QbtRs => {
                command.arg(&setup.qbt_rs).args(["--no-dht", "--no-upnp", "--no-lsd", "--no-tray"]);
                command.args(["--size", &format!("{}x{}", screen().0, screen().1), "--data-dir", &text(folder)?]);
                command.args(["--download-dir", &text(save_to)?]);
                if !add.is_empty() {
                    command.args(["--skip-dialog", "--"]);
                }
            }
            Program::QBittorrent => {
                let config = folder.join("qBittorrent/config");
                std::fs::create_dir_all(&config)?;
                let file = config.join("qBittorrent.conf");
                if !file.exists() {
                    std::fs::write(file, QBITTORRENT_CONFIG)?;
                }
                // 沙盒看不到 /tmp。
                let work = format!("--filesystem={}", text(&setup.work)?);
                command.args(["flatpak", "run", "--user", "--env=QT_QPA_PLATFORM=xcb", &work]);
                command.arg("org.qbittorrent.qBittorrent");
                command.args([&format!("--profile={}", text(folder)?), "--no-splash", "--confirm-legal-notice"]);
            }
        }
        let child = command
            .args(add)
            .env("DISPLAY", &display.name)
            .env_remove("WAYLAND_DISPLAY")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("無法啟動 {}", program.name()))?;
        let executable = match program {
            Program::QbtRs => setup.qbt_rs.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            Program::QBittorrent => "qbittorrent".into(),
        };
        Ok(App { program, child, executable, folder: text(folder)? })
    }

    /// 程式自己的行程（不是 unshare、flatpak、bwrap）。
    fn pid(&self) -> Result<u32> {
        for entry in std::fs::read_dir("/proc")? {
            let Some(pid) = entry?.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let Ok(line) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
            let mut args = line.split(|b| *b == 0).map(String::from_utf8_lossy);
            let first = args.next().unwrap_or_default().into_owned();
            if first.rsplit('/').next() == Some(&self.executable) && args.any(|a| a.contains(&self.folder)) {
                return Ok(pid);
            }
        }
        bail!("{} 沒有在執行", self.program.name())
    }

    fn stat(&self) -> Result<Vec<f64>> {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", self.pid()?))?;
        // 名稱可能有空格，從右括號之後算起；第一個是第 3 欄。
        let fields = stat.rsplit(')').next().context("看不懂 /proc/…/stat")?;
        Ok(fields.split_whitespace().map(|f| f.parse().unwrap_or(0.0)).collect())
    }

    /// 整個程式用掉的 CPU 秒數。不能加總 `/proc/…/task`：結束的執行緒不在裡面，兩次相減會少算；
    /// `/proc/…/stat` 有算，但只精確到 10 毫秒。
    fn cpu(&self) -> Result<f64> {
        let pid = i32::try_from(self.pid()?)?;
        let mut clock = 0;
        let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: 兩個指標都指向上面的變數。
        let failed =
            unsafe { libc::clock_getcpuclockid(pid, &mut clock) != 0 || libc::clock_gettime(clock, &mut time) != 0 };
        if failed {
            bail!("讀不到程式的 CPU 時間");
        }
        Ok(time.tv_sec as f64 + time.tv_nsec as f64 / 1e9)
    }

    /// 什麼時候開始執行的（不含 Flatpak 準備環境的時間）。
    fn started(&self) -> Result<Instant> {
        let uptime = std::fs::read_to_string("/proc/uptime")?;
        let uptime: f64 = uptime.split_whitespace().next().context("看不懂 /proc/uptime")?.parse()?;
        let age = Duration::from_secs_f64((uptime - self.stat()?[19] / TICKS).max(0.0));
        Instant::now().checked_sub(age).context("時間不對")
    }

    /// 佔用的記憶體（MiB，PSS：共用的部分平均分攤）。
    fn memory(&self) -> Result<f64> {
        let rollup = std::fs::read_to_string(format!("/proc/{}/smaps_rollup", self.pid()?))?;
        let kib = rollup.lines().find_map(|l| l.strip_prefix("Pss:")).context("沒有 Pss")?;
        Ok(kib.split_whitespace().next().context("沒有 Pss")?.parse::<f64>()? / 1024.0)
    }

    /// 等主視窗出現。
    fn wait_for_window(&self, display: &Display) -> Result<()> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(120) {
            if display.has_main_window()? {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        bail!("{} 等了 2 分鐘還沒有視窗", self.program.name())
    }

    /// 正常結束，把該寫的寫完。
    fn quit(mut self) -> Result<()> {
        let status = Command::new("kill").arg(self.pid()?.to_string()).status()?;
        if !status.success() {
            bail!("無法結束 {}", self.program.name());
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(120) {
            if self.child.try_wait()?.is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        bail!("{} 沒有在 2 分鐘內結束", self.program.name())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        if let Ok(pid) = self.pid() {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `/proc` 的時間單位（USER_HZ），Linux 上一律是每秒 100。
const TICKS: f64 = 100.0;

/// 關掉會連到外面的功能與結束時的確認，並且同 qbt-rs 的預設不用佇列（全部都在執行）；其他是 qBittorrent
/// 的預設值。
const QBITTORRENT_CONFIG: &str = "\
[BitTorrent]
Session\\DHTEnabled=false
Session\\LSDEnabled=false
Session\\PeXEnabled=false
Session\\QueueingSystemEnabled=false
[Network]
PortForwardingEnabled=false
[Preferences]
General\\CloseToTray=false
General\\ExitConfirm=false
General\\SystrayEnabled=false
";

/// 獨立的 X 視窗。丟掉就關閉。
struct Display {
    name: String,
    server: Child,
    connection: RustConnection,
    root: Window,
}

impl Display {
    fn start() -> Result<Display> {
        let number = (20..100)
            .find(|n| !Path::new(&format!("/tmp/.X11-unix/X{n}")).exists())
            .context("沒有可以用的 DISPLAY 編號")?;
        let name = format!(":{number}");
        let mut server = Command::new("Xwayland")
            .args([&name, "-geometry", &format!("{}x{}", screen().0, screen().1), "-noreset"])
            // 比桌面大的視窗會被縮小，全螢幕的不會。
            .args(SCREEN.get().map(|_| "-fullscreen"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("無法啟動 Xwayland")?;
        let start = Instant::now();
        loop {
            if let Ok((connection, screen)) = RustConnection::connect(Some(&name)) {
                let root = connection.setup().roots[screen].root;
                return Ok(Display { name, server, connection, root });
            }
            if start.elapsed() > Duration::from_secs(10) {
                let _ = server.kill();
                let _ = server.wait();
                bail!("Xwayland 沒有在 10 秒內準備好");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 主視窗出現了；大小不對就調成整個畫面。
    fn has_main_window(&self) -> Result<bool> {
        let Some((_, size)) = self.main_window()? else { return Ok(false) };
        if size != screen() {
            self.resize(screen().0, screen().1)?;
        }
        Ok(true)
    }

    fn main_window(&self) -> Result<Option<(u32, (u16, u16))>> {
        for window in self.connection.query_tree(self.root)?.reply()?.children {
            // 視窗隨時可能消失。
            let Ok(attributes) = self.connection.get_window_attributes(window)?.reply() else { continue };
            let Ok(size) = self.connection.get_geometry(window)?.reply() else { continue };
            let is_shown = attributes.map_state == MapState::VIEWABLE && !attributes.override_redirect;
            if is_shown && size.width >= 600 && size.height >= 400 {
                return Ok(Some((window, (size.width, size.height))));
            }
        }
        Ok(None)
    }

    fn resize(&self, width: u16, height: u16) -> Result<()> {
        use x11rb::protocol::xproto::ConfigureWindowAux;
        let (window, _) = self.main_window()?.context("視窗不見了")?;
        let place = ConfigureWindowAux::new().x(0).y(0).width(u32::from(width)).height(u32::from(height));
        self.connection.configure_window(window, &place)?.check()?;
        Ok(())
    }

    /// 畫面的一部分（x、y、寬、高）。
    fn capture(&self, (x, y, w, h): (i16, i16, u16, u16)) -> Result<Vec<u8>> {
        Ok(self.connection.get_image(ImageFormat::Z_PIXMAP, self.root, x, y, w, h, !0)?.reply()?.data)
    }

    fn move_to(&self, x: i16, y: i16) -> Result<()> {
        self.connection.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, self.root, x, y, 0)?.check()?;
        Ok(())
    }

    fn press(&self, button: u8) -> Result<()> {
        for event in [BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT] {
            self.connection.xtest_fake_input(event, button, 0, self.root, 0, 0, 0)?;
        }
        Ok(self.connection.flush()?)
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        // 被強制結束的伺服器不會收拾，編號會用完。
        let number = self.name.trim_start_matches(':');
        let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{number}"));
        let _ = std::fs::remove_file(format!("/tmp/.X{number}-lock"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_ignore_the_unused_byte() {
        let a = [1, 2, 3, 0, 4, 5, 6, 0];
        assert_eq!(difference(&a, &a), 0.0);
        assert_eq!(difference(&a, &[1, 2, 3, 255, 4, 5, 6, 255]), 0.0);
        assert_eq!(difference(&a, &[1, 2, 3, 0, 4, 5, 7, 0]), 0.5);
        assert_eq!(difference(&a, &a[..4]), 1.0);
    }
}
