// qbt-rs — engine-bench：傳輸時，同一條線路上的其他程式受多少影響（自己當子行程，在模擬的網路裡執行）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 一個一般的 TCP 下載（系統的 CUBIC），與每 20 毫秒一次的 UDP 來回（像遊戲或通話）。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Probe {
    /// 同時跑一個 TCP 下載。
    pub tcp: bool,
    pub seconds: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Felt {
    pub tcp_mib_per_second: f64,
    /// UDP 來回時間的中位數。
    pub round_trip_ms: f64,
}

pub fn run(config: &str) -> Result<()> {
    let probe: Probe = serde_json::from_str(config)?;
    println!("{}", serde_json::to_string(&probe.measure()?)?);
    Ok(())
}

impl Probe {
    fn measure(self) -> Result<Felt> {
        let time = Duration::from_secs_f64(self.seconds);
        let tcp = self.tcp.then(|| std::thread::spawn(move || tcp_speed(time)));
        let round_trip_ms = round_trip(time)?;
        let tcp_mib_per_second = match tcp {
            Some(tcp) => tcp.join().ok().context("TCP 的執行緒失敗")??,
            None => 0.0,
        };
        Ok(Felt { tcp_mib_per_second, round_trip_ms })
    }
}

fn tcp_speed(time: Duration) -> Result<f64> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut to = TcpStream::connect(listener.local_addr()?)?;
    let (mut from, _) = listener.accept()?;
    // 收的那邊關閉就結束。
    let sender = std::thread::spawn(move || while to.write_all(&[7; 1 << 16]).is_ok() {});
    // 一開始還在加速，不算。
    let warm_up = time / 4;
    let (start, mut counted, mut total) = (Instant::now(), None, 0u64);
    let mut buf = vec![0; 1 << 16];
    from.set_read_timeout(Some(Duration::from_secs(2)))?;
    while start.elapsed() < time {
        total += from.read(&mut buf).unwrap_or(0) as u64;
        if counted.is_none() && start.elapsed() > warm_up {
            counted = Some((Instant::now(), total));
        }
    }
    let (since, before) = counted.context("時間太短")?;
    let speed = (total - before) as f64 / (1 << 20) as f64 / since.elapsed().as_secs_f64();
    drop(from);
    let _ = sender.join();
    Ok(speed)
}

fn round_trip(time: Duration) -> Result<f64> {
    let (here, there) = (UdpSocket::bind("127.0.0.1:0")?, UdpSocket::bind("127.0.0.1:0")?);
    let (here_addr, there_addr) = (here.local_addr()?, there.local_addr()?);
    let start = Instant::now();
    // 另一端收到就送回去。
    there.set_read_timeout(Some(Duration::from_secs(1)))?;
    let echo = std::thread::spawn(move || {
        let mut buf = [0; 64];
        while let Ok(n) = there.recv(&mut buf) {
            let _ = there.send_to(&buf[..n], here_addr);
        }
    });
    let sender = here.try_clone()?;
    let send = std::thread::spawn(move || {
        while start.elapsed() < time {
            let _ = sender.send_to(&(start.elapsed().as_nanos() as u64).to_le_bytes(), there_addr);
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    here.set_read_timeout(Some(Duration::from_secs(1)))?;
    let mut samples = Vec::new();
    let mut buf = [0; 8];
    while let Ok(8) = here.recv(&mut buf) {
        samples.push((start.elapsed().as_nanos() as u64 - u64::from_le_bytes(buf)) as f64 / 1e6);
    }
    let _ = (send.join(), echo.join());
    Ok(crate::report::median(&samples))
}
