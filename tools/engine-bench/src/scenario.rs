// qbt-rs — engine-bench：要量的情境，與一次量測怎麼做
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use librqbit::torrent_creator::{create_torrent_file, TorrentCreatorOptions, TorrentFormat};

use crate::peer::{Encryption, Event, PeerConfig, Role};
use crate::proc::{drop_from_cache, Disk, Network, NetworkSpec, Peer, Program};
use crate::report::{Metric, Results};

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// 從 `processes` 個行程、每個 `sessions` 個 peer 下載，每個 peer 最快 `limit_mib` MiB/s（0 不限）。
    Download { processes: usize, sessions: usize, limit_mib: u32 },
    /// 同時上傳給幾個 peer。
    Upload { peers: usize },
    /// 檢查已經下載好的檔案。
    Check,
}

#[derive(Clone, Copy, Debug)]
pub struct Scenario {
    pub name: &'static str,
    pub about: &'static str,
    pub kind: Kind,
    pub mib: u64,
    pub encryption: Encryption,
    pub network: Option<NetworkSpec>,
    /// 放在真的磁碟上，量磁碟的讀寫。
    pub disk: bool,
}

const fn download(processes: usize, sessions: usize, limit_mib: u32) -> Kind {
    Kind::Download { processes, sessions, limit_mib }
}

const BASE: Scenario = Scenario {
    name: "",
    about: "",
    kind: Kind::Check,
    mib: 2048,
    encryption: Encryption::Disabled,
    network: None,
    disk: false,
};

const fn slow(rtt_ms: f32, loss_percent: f32) -> Option<NetworkSpec> {
    Some(NetworkSpec { rtt_ms, loss_percent, mbit: 1000 })
}

pub const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "連線", about: "1 MiB：從連線到下載完的時間", kind: download(1, 1, 0), mib: 1, ..BASE
    },
    Scenario { name: "下載-1", about: "1 個來源", kind: download(1, 1, 0), ..BASE },
    Scenario { name: "下載-3", about: "3 個來源", kind: download(3, 1, 0), ..BASE },
    Scenario { name: "下載-3限速", about: "3 個來源，每個 200 MiB/s", kind: download(3, 1, 200), ..BASE },
    Scenario {
        name: "下載-50", about: "50 個來源，每個 20 MiB/s", kind: download(5, 10, 20), mib: 1024, ..BASE
    },
    Scenario {
        name: "下載-加密",
        about: "1 個來源，RC4",
        kind: download(1, 1, 0),
        mib: 1024,
        encryption: Encryption::Required,
        ..BASE
    },
    Scenario { name: "上傳-1", about: "給 1 個 peer", kind: Kind::Upload { peers: 1 }, ..BASE },
    Scenario { name: "上傳-4", about: "同時給 4 個 peer", kind: Kind::Upload { peers: 4 }, mib: 1024, ..BASE },
    Scenario {
        name: "上傳-加密",
        about: "給 1 個 peer，RC4",
        kind: Kind::Upload { peers: 1 },
        mib: 1024,
        encryption: Encryption::Required,
        ..BASE
    },
    Scenario { name: "檢查", about: "檢查已經下載好的檔案", ..BASE },
    Scenario {
        name: "區網",
        about: "來回 0.2 ms、1 Gbit/s",
        kind: download(1, 1, 0),
        mib: 512,
        network: slow(0.2, 0.0),
        ..BASE
    },
    Scenario {
        name: "延遲-20",
        about: "來回 20 ms、1 Gbit/s",
        kind: download(1, 1, 0),
        mib: 512,
        network: slow(20.0, 0.0),
        ..BASE
    },
    Scenario {
        name: "延遲-200",
        about: "來回 200 ms、1 Gbit/s",
        kind: download(1, 1, 0),
        mib: 512,
        network: slow(200.0, 0.0),
        ..BASE
    },
    Scenario {
        name: "丟包",
        about: "4 個來源，來回 50 ms、丟包 0.1%",
        kind: download(1, 4, 0),
        mib: 64,
        network: slow(50.0, 0.1),
        ..BASE
    },
    Scenario {
        name: "硬碟-下載",
        about: "寫到真的磁碟，50 MiB/s",
        kind: download(1, 1, 50),
        mib: 512,
        disk: true,
        ..BASE
    },
    Scenario {
        name: "硬碟-上傳",
        about: "從真的磁碟讀，不在快取裡",
        kind: Kind::Upload { peers: 1 },
        mib: 1024,
        disk: true,
        ..BASE
    },
];

/// 要比的引擎，與當對手的那一個（兩個引擎面對的對手一樣）。
pub struct Setup {
    pub engines: Vec<(&'static str, Program)>,
    pub other: Program,
    pub runs: usize,
    /// 記憶體磁碟上的工作資料夾。
    pub work: PathBuf,
    /// 真的磁碟上的工作資料夾。
    pub disk_work: Option<PathBuf>,
}

/// 假內容與它的 .torrent。
struct Content {
    folder: PathBuf,
    torrent: PathBuf,
    mib: u64,
}

const FILE: &str = "content.bin";

impl Content {
    /// 同樣大小的只做一次。
    fn prepare(work: &Path, mib: u64) -> Result<Content> {
        let folder = work.join(format!("content-{mib}"));
        let torrent = work.join(format!("content-{mib}.torrent"));
        if !torrent.exists() {
            std::fs::create_dir_all(&folder)?;
            write_random(&folder.join(FILE), mib)?;
            let options = TorrentCreatorOptions { format: TorrentFormat::V1, ..TorrentCreatorOptions::default() };
            let created =
                create_torrent_file(&folder.join(FILE), &options, &AtomicU64::new(0), &AtomicBool::new(false))?;
            std::fs::write(&torrent, &created.bytes)?;
        }
        Ok(Content { folder, torrent, mib })
    }

    fn check(&self, folder: &Path) -> Result<()> {
        let (mut a, mut b) = (File::open(self.folder.join(FILE))?, File::open(folder.join(FILE))?);
        let (mut x, mut y) = (vec![0; 1 << 20], vec![0; 1 << 20]);
        if a.metadata()?.len() != b.metadata()?.len() {
            bail!("下載的檔案大小不對");
        }
        for _ in 0..self.mib {
            a.read_exact(&mut x)?;
            b.read_exact(&mut y)?;
            if x != y {
                bail!("下載的內容不對");
            }
        }
        Ok(())
    }
}

/// 不能壓縮、每次一樣的內容（SplitMix64）。
fn write_random(path: &Path, mib: u64) -> Result<()> {
    let mut file = File::create(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut state = 0u64;
    for _ in 0..mib {
        for chunk in buf.as_chunks_mut::<8>().0 {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            *chunk = (z ^ (z >> 31)).to_le_bytes();
        }
        file.write_all(&buf)?;
    }
    Ok(())
}

/// 空的資料夾，續傳資料也刪掉：之前失敗的情境可能留下下載到一半的檔案，沿用就等於不用下載。
fn empty(folder: &Path) -> Result<()> {
    for old in [folder.to_owned(), folder.with_extension("state")] {
        if old.exists() {
            std::fs::remove_dir_all(old)?;
        }
    }
    Ok(std::fs::create_dir_all(folder)?)
}

/// 下載超過這個時間就算失敗。
const LIMIT: Duration = Duration::from_secs(120);

impl Scenario {
    /// 跑 `setup.runs` 輪，每一輪兩個引擎輪流先跑（機器溫度與背景活動的影響才會平均）。
    pub fn run(&self, setup: &Setup, results: &mut Results) -> Result<()> {
        let content = Content::prepare(&setup.work, self.mib)?;
        let network = self.network.map(Network::new).transpose()?;
        let network = network.as_ref();
        let disk = match (self.disk, &setup.disk_work) {
            (true, Some(folder)) => Some((Disk::of(folder)?, folder.as_path())),
            _ => None,
        };
        let config = |role, dir: &Path, peers: Vec<u16>| PeerConfig {
            role,
            torrent: content.torrent.clone(),
            dir: dir.to_owned(),
            // 每個下載端自己一份：共用時一個會刪掉另一個的。
            state: dir.with_extension("state"),
            peers: peers.into_iter().map(|p| ([127, 0, 0, 1], p).into()).collect(),
            encryption: self.encryption,
            sessions: 1,
            upload_limit: 0,
        };
        // 下載時的來源從頭到尾是同一批。
        let mut sources = Vec::new();
        if let Kind::Download { processes, sessions, limit_mib } = self.kind {
            let seed = PeerConfig {
                sessions,
                upload_limit: limit_mib << 20,
                ..config(Role::Seed, &content.folder, Vec::new())
            };
            for _ in 0..processes {
                sources.push(Peer::start(&setup.other, &seed, network)?);
            }
        }
        let source_ports: Vec<u16> = sources.iter().flat_map(|s| s.ports.clone()).collect();
        if matches!(self.kind, Kind::Download { limit_mib: 1.., .. }) {
            // libtorrent 的來源有上限時，第一個連上的 peer 要多等 1 秒多（那時還沒有上傳額度）。先下載一次
            // 不計分的，否則總是第一個跑的引擎吃虧。
            let folder = setup.work.join("run");
            empty(&folder)?;
            let mut peer = Peer::start(&setup.other, &config(Role::Get, &folder, source_ports.clone()), network)?;
            peer.go()?;
            done(&mut peer)?;
            peer.finish()?;
            empty(&folder)?;
        }
        for run in 0..setup.runs {
            let mut engines: Vec<_> = setup.engines.iter().collect();
            if run % 2 == 1 {
                engines.reverse();
            }
            for (engine, program) in engines {
                let mut add = |metric, value| results.add(self.name, engine, metric, value);
                let folder = disk.as_ref().map_or(setup.work.as_path(), |(_, f)| f).join("run");
                empty(&folder)?;
                let _ = std::fs::remove_dir_all(content.folder.with_extension("state"));
                match self.kind {
                    Kind::Download { .. } => {
                        let mut peer =
                            Peer::start(program, &config(Role::Get, &folder, source_ports.clone()), network)?;
                        let before = disk.as_ref().map(|(d, _)| d.counters()).transpose()?;
                        let start = std::time::Instant::now();
                        peer.go()?;
                        let (seconds, cpu) = done(&mut peer)?;
                        self.add_transfer(&mut add, seconds, cpu, peer.memory());
                        peer.finish()?;
                        if let (Some((disk, _)), Some(before)) = (&disk, before) {
                            let now = disk.counters()?;
                            let d = now.since(before, disk.idle, start.elapsed().as_secs_f64());
                            add(Metric::Written, d.written_mib);
                            add(Metric::Writes, d.writes);
                            add(Metric::Flushes, d.flushes);
                        }
                        content.check(&folder)?;
                    }
                    Kind::Upload { peers } => {
                        let mut from = content.folder.clone();
                        if disk.is_some() {
                            std::fs::copy(content.folder.join(FILE), folder.join(FILE))?;
                            from = folder.clone();
                        }
                        let mut seed = Peer::start(program, &config(Role::Seed, &from, Vec::new()), network)?;
                        let mut getters = Vec::new();
                        for i in 0..peers {
                            let to = setup.work.join(format!("to-{i}"));
                            empty(&to)?;
                            let get = config(Role::Get, &to, seed.ports.clone());
                            getters.push((Peer::start(&setup.other, &get, network)?, to));
                        }
                        let before = disk.as_ref().map(|(d, _)| d.counters()).transpose()?;
                        if disk.is_some() {
                            drop_from_cache(&from.join(FILE))?;
                        }
                        let cpu = seed.cpu()?;
                        for (peer, _) in &mut getters {
                            peer.go()?;
                        }
                        let mut seconds = 0.0f64;
                        for (peer, _) in &mut getters {
                            seconds = seconds.max(done(peer)?.0);
                        }
                        let cpu = seed.cpu()? - cpu;
                        // 每 GiB 的 CPU 照總共傳出去的量算。
                        self.add_transfer(&mut add, seconds, cpu / peers as f64, seed.memory());
                        if let (Some((disk, _)), Some(before)) = (&disk, before) {
                            add(Metric::Reads, disk.counters()?.since(before, disk.idle, seconds).reads);
                        }
                        for (peer, to) in getters {
                            peer.finish()?;
                            content.check(&to)?;
                            std::fs::remove_dir_all(&to)?;
                            let _ = std::fs::remove_dir_all(to.with_extension("state"));
                        }
                        seed.finish()?;
                    }
                    Kind::Check => {
                        let mut peer = Peer::start(program, &config(Role::Get, &content.folder, Vec::new()), network)?;
                        peer.go()?;
                        let (seconds, cpu) = done(&mut peer)?;
                        self.add_transfer(&mut add, seconds, cpu, peer.memory());
                        peer.finish()?;
                    }
                }
                std::fs::remove_dir_all(&folder)?;
                for used in [&folder, &content.folder] {
                    let _ = std::fs::remove_dir_all(used.with_extension("state"));
                }
            }
        }
        for source in sources {
            source.finish().context("來源")?;
        }
        Ok(())
    }

    fn add_transfer(&self, add: &mut impl FnMut(Metric, f64), seconds: f64, cpu: f64, memory: f64) {
        // 很小的內容看的是等了多久，每 GiB 的數字沒有意義。
        if self.mib <= 1 {
            return add(Metric::Time, seconds * 1000.0);
        }
        add(Metric::Speed, self.mib as f64 / seconds);
        add(Metric::Cpu, cpu * 1024.0 / self.mib as f64);
        add(Metric::Memory, memory);
    }
}

fn done(peer: &mut Peer) -> Result<(f64, f64)> {
    match peer.event(LIMIT)? {
        Event::Done { seconds, cpu } => Ok((seconds, cpu)),
        other => bail!("要等的是下載完成，peer 卻說 {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftovers_of_a_failed_run_are_removed() {
        let root = std::env::temp_dir().join(format!("engine-bench-empty-{}", std::process::id()));
        let run = root.join("run");
        std::fs::create_dir_all(run.with_extension("state")).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join(FILE), "下載到一半").unwrap();
        empty(&run).unwrap();
        assert_eq!(std::fs::read_dir(&run).unwrap().count(), 0);
        assert!(!run.with_extension("state").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
