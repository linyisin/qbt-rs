// qbt-rs — engine-bench：啟動 peer、量它的記憶體、模擬網路、讀磁碟計數
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use crate::peer::{Event, PeerConfig};
use crate::probe::{Felt, Probe};

/// 一種 peer 怎麼啟動（後面接 PeerConfig 的 JSON）。
#[derive(Clone, Debug)]
pub struct Program(pub Vec<String>);

/// 執行中的 peer；丟掉時會等它自己結束，等不到就強制結束。
pub struct Peer {
    child: Child,
    input: Option<ChildStdin>,
    events: mpsc::Receiver<String>,
    memory: Memory,
    pub ports: Vec<u16>,
}

impl Peer {
    pub fn start(program: &Program, config: &PeerConfig, net: Option<&Network>) -> Result<Peer> {
        let mut args = net.map(Network::enter).unwrap_or_default();
        args.extend(program.0.iter().cloned());
        let mut child = Command::new(&args[0])
            .args(&args[1..])
            .arg(serde_json::to_string(config)?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("無法啟動 {}", args[0]))?;
        let output = BufReader::new(child.stdout.take().context("沒有標準輸出")?);
        let (send, events) = mpsc::channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(std::result::Result::ok) {
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        let memory = Memory::watch(child.id());
        let mut peer = Peer { input: child.stdin.take(), child, events, memory, ports: Vec::new() };
        // rqbit 做種前要先檢查檔案。
        match peer.event(Duration::from_secs(120))? {
            Event::Ready { ports } => peer.ports = ports,
            other => bail!("peer 還沒準備好就說 {other:?}"),
        }
        peer.memory.reset();
        Ok(peer)
    }

    pub fn go(&mut self) -> Result<()> {
        let input = self.input.as_mut().context("peer 已經結束")?;
        writeln!(input)?;
        Ok(input.flush()?)
    }

    pub fn event(&mut self, limit: Duration) -> Result<Event> {
        match self.events.recv_timeout(limit) {
            Ok(line) => serde_json::from_str(&line).with_context(|| format!("看不懂 peer 的輸出：{line}")),
            Err(mpsc::RecvTimeoutError::Timeout) => bail!("等了 {} 秒還沒完成", limit.as_secs()),
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("peer 提早結束了，原因在上面的輸出"),
        }
    }

    /// 做種端到目前為止用的 CPU 秒數。
    pub fn cpu(&mut self) -> Result<f64> {
        self.go()?;
        match self.event(Duration::from_secs(30))? {
            Event::Cpu { cpu } => Ok(cpu),
            other => bail!("要的是 CPU 時間，peer 卻說 {other:?}"),
        }
    }

    /// 準備好之後多用了多少記憶體（MiB，最多的時候）；不含共用的程式碼與檔案快取。
    pub fn memory(&self) -> f64 {
        self.memory.growth_mib()
    }

    /// 正常結束，把該寫的寫完。
    pub fn finish(mut self) -> Result<()> {
        self.input = None;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            if let Some(status) = self.child.try_wait()? {
                if !status.success() {
                    bail!("peer 結束時失敗：{status}");
                }
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        bail!("peer 沒有在 20 秒內結束")
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.input = None;
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// 每 10 毫秒看一次私有記憶體（`RssAnon`；沒有 /proc 的平台一律是 0）。
struct Memory {
    shared: Arc<(AtomicBool, AtomicU64)>,
    base: AtomicU64,
    pid: u32,
}

impl Memory {
    fn watch(pid: u32) -> Memory {
        let shared = Arc::new((AtomicBool::new(false), AtomicU64::new(0)));
        let thread = Arc::clone(&shared);
        std::thread::spawn(move || {
            while !thread.0.load(Ordering::Relaxed) {
                let Some(kib) = anon_kib(pid) else { return };
                thread.1.fetch_max(kib, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Memory { shared, base: AtomicU64::new(0), pid }
    }

    fn reset(&self) {
        let now = anon_kib(self.pid).unwrap_or(0);
        self.base.store(now, Ordering::Relaxed);
        self.shared.1.store(now, Ordering::Relaxed);
    }

    fn growth_mib(&self) -> f64 {
        let peak = self.shared.1.load(Ordering::Relaxed);
        peak.saturating_sub(self.base.load(Ordering::Relaxed)) as f64 / 1024.0
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.shared.0.store(true, Ordering::Relaxed);
    }
}

fn anon_kib(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    status.lines().find_map(|l| l.strip_prefix("RssAnon:"))?.split_whitespace().next()?.parse().ok()
}

/// 要模擬的網路。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NetworkSpec {
    pub rtt_ms: f32,
    pub loss_percent: f32,
    /// 這個比例的封包不等延遲就先送到，所以會超前。
    pub reorder_percent: f32,
    /// 路由器最多排多少個封包，超過就丟。
    pub queue: u32,
    pub mbit: u32,
}

/// 隔離的網路：只有 lo，封包 1500 bytes，加上延遲、丟包與頻寬上限。用 user namespace，不需要 root，
/// 也不影響這台電腦的網路。丟掉就消失。
pub struct Network {
    holder: Child,
}

impl Network {
    pub fn new(spec: NetworkSpec) -> Result<Network> {
        // 兩個方向都經過同一個 lo，所以延遲各加一半。TSO／GSO 會把很多個封包合成一個來延遲與丟棄，
        // 所以限制一次一個。
        let reorder = match spec.reorder_percent {
            0.0 => String::new(),
            percent => format!(" reorder {percent}%"),
        };
        let script = format!(
            "ip link set lo mtu 1500 gso_max_segs 1 up && \
             tc qdisc add dev lo root netem limit {} delay {}us{reorder} loss {}% rate {}mbit && echo ready && exec cat",
            spec.queue,
            spec.rtt_ms * 500.0,
            spec.loss_percent,
            spec.mbit
        );
        let mut holder = Command::new("unshare")
            .args(["--user", "--map-root-user", "--net", "sh", "-c", &script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("模擬網路需要 util-linux 的 unshare")?;
        let mut line = String::new();
        BufReader::new(holder.stdout.take().context("沒有標準輸出")?).read_line(&mut line)?;
        if line.trim() != "ready" {
            let _ = holder.wait();
            bail!("無法模擬網路：需要 ip 與 tc（iproute2），系統也要允許一般使用者建立 user namespace");
        }
        Ok(Network { holder })
    }

    /// 在這個網路裡量其他程式受的影響。
    pub fn probe(&self, probe: Probe) -> Result<Felt> {
        let args = self.enter();
        let output = Command::new(&args[0])
            .args(&args[1..])
            .arg(std::env::current_exe()?)
            .args(["probe", &serde_json::to_string(&probe)?])
            .stderr(Stdio::inherit())
            .output()?;
        serde_json::from_slice(&output.stdout).context("沒有量到對其他程式的影響")
    }

    fn enter(&self) -> Vec<String> {
        let pid = self.holder.id().to_string();
        ["nsenter", "--target", &pid, "--user", "--net", "--preserve-credentials", "--"].map(String::from).to_vec()
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        let _ = self.holder.kill();
        let _ = self.holder.wait();
    }
}

/// 整顆磁碟到目前為止的計數（/proc/diskstats），包含其他程式的。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiskCounters {
    pub reads: f64,
    pub written_mib: f64,
    pub writes: f64,
    pub flushes: f64,
}

impl DiskCounters {
    /// 從 `before` 到現在，扣掉 `seconds` 秒的背景活動。
    pub fn since(self, before: Self, idle_per_second: Self, seconds: f64) -> Self {
        let d = |now: f64, before: f64, idle: f64| now - before - idle * seconds;
        DiskCounters {
            reads: d(self.reads, before.reads, idle_per_second.reads),
            written_mib: d(self.written_mib, before.written_mib, idle_per_second.written_mib),
            writes: d(self.writes, before.writes, idle_per_second.writes),
            flushes: d(self.flushes, before.flushes, idle_per_second.flushes),
        }
    }
}

/// 一個資料夾所在的磁碟。
pub struct Disk {
    device: String,
    /// 沒在量的時候每秒的活動。
    pub idle: DiskCounters,
}

impl Disk {
    pub fn of(folder: &Path) -> Result<Disk> {
        let folder = folder.canonicalize()?;
        let mounts = std::fs::read_to_string("/proc/self/mounts").context("硬碟的量測只支援 Linux")?;
        let partition = device_of(&mounts, &folder)
            .with_context(|| format!("{} 不在實體磁碟上，請用 --disk-dir 換一個資料夾", folder.display()))?;
        // 分割區 → 整顆磁碟（flush 只算在整顆磁碟上）。
        let node = Path::new("/sys/class/block").join(&partition).canonicalize()?;
        let device = if node.join("partition").exists() {
            node.parent().and_then(Path::file_name).context("找不到磁碟")?.to_string_lossy().into_owned()
        } else {
            partition
        };
        let mut disk = Disk { device, idle: DiskCounters::default() };
        let before = disk.counters()?;
        const SECONDS: f64 = 8.0;
        std::thread::sleep(Duration::from_secs_f64(SECONDS));
        let d = disk.counters()?.since(before, DiskCounters::default(), 0.0);
        disk.idle = DiskCounters {
            reads: d.reads / SECONDS,
            written_mib: d.written_mib / SECONDS,
            writes: d.writes / SECONDS,
            flushes: d.flushes / SECONDS,
        };
        Ok(disk)
    }

    /// 先把還沒寫的都寫完，再讀計數。
    pub fn counters(&self) -> Result<DiskCounters> {
        sync();
        let stats = std::fs::read_to_string("/proc/diskstats")?;
        parse_diskstats(&stats, &self.device).with_context(|| format!("/proc/diskstats 裡沒有 {}", self.device))
    }
}

/// `/proc/self/mounts` 裡包含這個資料夾的掛載點用的 /dev 裝置。
fn device_of(mounts: &str, folder: &Path) -> Option<String> {
    let (_, device) = mounts
        .lines()
        .filter_map(|l| {
            let mut fields = l.split(' ');
            let (device, point) = (fields.next()?, fields.next()?.replace("\\040", " "));
            folder.starts_with(&point).then_some((point.len(), device.to_string()))
        })
        .max_by_key(|(len, _)| *len)?;
    let device = PathBuf::from(device).canonicalize().ok()?;
    Some(device.strip_prefix("/dev").ok()?.to_str()?.to_string())
}

fn parse_diskstats(stats: &str, device: &str) -> Option<DiskCounters> {
    let fields: Vec<&str> = stats.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|f| f[2] == device)?;
    let number = |i: usize| fields.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    // 一個 sector 固定是 512 bytes（Documentation/admin-guide/iostats.rst）。
    Some(DiskCounters { reads: number(3), writes: number(7), written_mib: number(9) / 2048.0, flushes: number(18) })
}

#[cfg(unix)]
fn sync() {
    // SAFETY: 沒有參數，也不會失敗。
    unsafe { libc::sync() }
}

#[cfg(not(unix))]
fn sync() {}

/// 把檔案從系統的快取拿掉，之後要真的從磁碟讀。
#[cfg(target_os = "linux")]
pub fn drop_from_cache(path: &Path) -> Result<()> {
    use std::os::fd::AsRawFd;
    let file = std::fs::File::open(path)?;
    file.sync_all()?;
    // SAFETY: fd 在 `file` 還在的時候有效。
    match unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) } {
        0 => Ok(()),
        e => Err(std::io::Error::from_raw_os_error(e).into()),
    }
}

#[cfg(not(target_os = "linux"))]
pub fn drop_from_cache(_: &Path) -> Result<()> {
    bail!("硬碟的量測只支援 Linux")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diskstats_fields() {
        let stats = "   8       0 sda 1 0 2 0 3 0 4 0 0 0 0\n \
             259       0 nvme0n1 100 5 8192 7 200 6 4096 9 0 11 12 13 14 15 16 42 17\n";
        let d = parse_diskstats(stats, "nvme0n1").unwrap();
        assert_eq!(d, DiskCounters { reads: 100.0, writes: 200.0, written_mib: 2.0, flushes: 42.0 });
        assert!(parse_diskstats(stats, "nvme0n1p1").is_none());
        let idle = DiskCounters { writes: 5.0, ..DiskCounters::default() };
        let before = DiskCounters { writes: 150.0, ..d };
        assert_eq!(d.since(before, idle, 4.0).writes, 30.0);
    }
}
