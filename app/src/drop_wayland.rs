// qbt-rs — Wayland：從檔案管理員、瀏覽器拖東西進視窗
// SPDX-License-Identifier: GPL-3.0-or-later
//
// winit 0.30 在 Windows、macOS、X11 上會通知拖進來的檔案，在 Wayland 上沒有。所以在 winit 的連線上另外開一個
// 事件佇列，用自己的 `wl_data_device` 接收（iced 的剪貼簿套件 smithay-clipboard 也是這樣做）。Wayland 會把拖放
// 事件送給同一個程式的每一個 `wl_data_device`。
//
// 除了檔案（text/uri-list），也接受文字，例如從瀏覽器拖來的磁力連結（同 qBittorrent
// `TransferListWidget::dropEvent`）。
//
// 連線是 winit 的，事件迴圈結束時會關掉，所以在那之前一定要先 `stop()`。

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use wayland_client::backend::{ObjectId, WaylandError};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};

use crate::app::DropEvent;

/// 接受的格式，前面的優先。
const FORMATS: [&str; 5] = ["text/uri-list", "text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];
/// 對方的程式最多等這麼久、最多讀這麼多：它可能卡住，也可能一直送。
const READ_FOR: Duration = Duration::from_secs(5);
const READ_AT_MOST: usize = 1024 * 1024;

type Sender = tokio::sync::mpsc::UnboundedSender<DropEvent>;
type Receiver = tokio::sync::mpsc::UnboundedReceiver<DropEvent>;

struct Listener {
    /// 丟掉就通知執行緒結束。
    stop: Option<UnixStream>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);
static EVENTS: Mutex<Option<(Sender, Option<Receiver>)>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn with_events<T>(f: impl FnOnce(&mut (Sender, Option<Receiver>)) -> T) -> T {
    f(lock(&EVENTS).get_or_insert_with(|| {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        (sender, Some(receiver))
    }))
}

/// 開始接收；不是 Wayland 或已經在接收時什麼都不做。每次開視窗都呼叫一次。
pub fn start(window: &dyn iced::window::Window) {
    use iced::window::raw_window_handle::RawDisplayHandle;
    let Ok(RawDisplayHandle::Wayland(display)) = window.display_handle().map(|h| h.as_raw()) else { return };
    let mut listener = lock(&LISTENER);
    if listener.is_some() {
        return;
    }
    // SAFETY: 指標來自還開著的視窗；連線在 winit 的事件迴圈結束時才關閉，`stop` 會在那之前等執行緒結束。
    let backend = unsafe { wayland_backend::client::Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let sender = with_events(|(sender, _)| sender.clone());
    match listen(Connection::from_backend(backend), sender) {
        Ok(started) => *listener = Some(started),
        Err(e) => eprintln!("不能從其他程式拖檔案進來：{e}"),
    }
}

/// 停止接收，並等執行緒結束。結束程式之前一定要呼叫。
pub fn stop() {
    let listener = lock(&LISTENER).take();
    drop(listener);
}

pub fn subscription() -> iced::Subscription<DropEvent> {
    iced::Subscription::run(|| {
        use iced::futures::SinkExt;
        iced::stream::channel(16, async |mut output| {
            let Some(mut events) = with_events(|(_, receiver)| receiver.take()) else { return };
            while let Some(event) = events.recv().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
        })
    })
}

fn listen(connection: Connection, events: Sender) -> std::io::Result<Listener> {
    let (stop, stopped) = UnixStream::pair()?;
    let thread = std::thread::Builder::new().name("wayland-drop".into()).spawn(move || {
        if let Err(e) = run(&connection, &stopped, events) {
            eprintln!("不能再從其他程式拖檔案進來：{e}");
        }
    })?;
    Ok(Listener { stop: Some(stop), thread: Some(thread) })
}

type AnyError = Box<dyn std::error::Error>;

fn run(connection: &Connection, stopped: &UnixStream, events: Sender) -> Result<(), AnyError> {
    let mut queue: EventQueue<State> = connection.new_event_queue();
    connection.display().get_registry(&queue.handle(), ());
    let mut state = State {
        connection: connection.clone(),
        manager: None,
        seats: Vec::new(),
        formats: HashMap::new(),
        selection: None,
        dragged: None,
        copying: false,
        stopped: stopped.try_clone()?,
        events,
    };
    loop {
        queue.dispatch_pending(&mut state)?;
        match queue.flush() {
            // 桌面來不及收：下一輪再送。
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            flushed => flushed?,
        }
        // 有別的執行緒剛讀到給我們的事件：先處理。
        let Some(reading) = queue.prepare_read() else { continue };
        let [readable, stop] = poll([reading.connection_fd().as_raw_fd(), stopped.as_raw_fd()], None)?;
        if stop {
            drop(reading);
            state.release();
            let _ = connection.flush();
            return Ok(());
        }
        if readable {
            match reading.read() {
                Ok(_) => {}
                // 別的執行緒先讀走了。
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// 等到有東西可以讀，或對方關閉。
fn poll<const N: usize>(files: [std::os::fd::RawFd; N], timeout: Option<Duration>) -> std::io::Result<[bool; N]> {
    let mut polled = files.map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
    let timeout = timeout.map_or(-1, |t| i32::try_from(t.as_millis()).unwrap_or(i32::MAX));
    // SAFETY: 指標與數量來自同一個陣列。
    let result = unsafe { libc::poll(polled.as_mut_ptr(), N as libc::nfds_t, timeout) };
    if result < 0 {
        let error = std::io::Error::last_os_error();
        return if error.kind() == std::io::ErrorKind::Interrupted { Ok([false; N]) } else { Err(error) };
    }
    Ok(polled.map(|p| p.revents != 0))
}

struct State {
    connection: Connection,
    manager: Option<WlDataDeviceManager>,
    /// 每個座位（一組鍵盤滑鼠）：registry 的編號與它的資料裝置。
    seats: Vec<(u32, WlSeat, Option<WlDataDevice>)>,
    /// 還沒用到的 offer 有哪些格式。
    formats: HashMap<ObjectId, Vec<String>>,
    /// 剪貼簿的內容；用不到，換了新的時要丟掉舊的。
    selection: Option<WlDataOffer>,
    /// 正拖在視窗上的，以及要用哪個格式讀。
    dragged: Option<(WlDataOffer, &'static str)>,
    /// 桌面有沒有同意用「複製」。
    copying: bool,
    /// 對方關閉時就要停止。
    stopped: UnixStream,
    events: Sender,
}

impl State {
    fn send(&self, event: DropEvent) {
        let _ = self.events.send(event);
    }

    fn add_devices(&mut self, queue: &QueueHandle<State>) {
        let Some(manager) = &self.manager else { return };
        for (_, seat, device) in &mut self.seats {
            device.get_or_insert_with(|| manager.get_data_device(seat, queue, ()));
        }
    }

    fn discard(&mut self, offer: &WlDataOffer) {
        self.formats.remove(&offer.id());
        offer.destroy();
    }

    fn entered(&mut self, serial: u32, offer: WlDataOffer) {
        let formats = self.formats.remove(&offer.id()).unwrap_or_default();
        let Some(format) = FORMATS.into_iter().find(|f| formats.iter().any(|have| have == f)) else {
            offer.accept(serial, None);
            offer.destroy();
            return;
        };
        offer.accept(serial, Some(format.to_string()));
        if offer.version() >= 3 {
            offer.set_actions(DndAction::Copy, DndAction::Copy);
        }
        self.copying = false;
        self.dragged = Some((offer, format));
        self.send(DropEvent::Hovered);
    }

    fn left(&mut self) {
        if let Some((offer, _)) = self.dragged.take() {
            offer.destroy();
            self.send(DropEvent::Left);
        }
    }

    fn dropped(&mut self) {
        let Some((offer, format)) = self.dragged.take() else { return };
        let received = self.receive(&offer, format);
        // 沒有讀完就不說完成了，讓對方知道沒有成功。桌面沒同意動作時說完成是違反協定，整個連線會被關掉。
        if received.is_ok() && self.copying && offer.version() >= 3 {
            offer.finish();
        }
        offer.destroy();
        match received {
            Ok(data) => self.send(DropEvent::Dropped(crate::app::dropped_sources(&data, format == FORMATS[0]))),
            Err(e) => {
                eprintln!("讀不到拖進來的東西：{e}");
                self.send(DropEvent::Failed);
            }
        }
    }

    fn receive(&self, offer: &WlDataOffer, format: &str) -> std::io::Result<Vec<u8>> {
        let (mut reader, writer) = std::io::pipe()?;
        offer.receive(format.to_string(), writer.as_fd());
        self.connection.flush().map_err(std::io::Error::other)?;
        // 我們這邊的要關掉，對方寫完才會讀到結尾。
        drop(writer);
        let deadline = Instant::now() + READ_FOR;
        let mut data = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            let [ready, stop] = poll([reader.as_raw_fd(), self.stopped.as_raw_fd()], Some(left))?;
            if stop {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            if !ready {
                continue;
            }
            match reader.read(&mut buffer)? {
                0 => return Ok(data),
                n if data.len() + n > READ_AT_MOST => return Err(std::io::ErrorKind::FileTooLarge.into()),
                n => data.extend_from_slice(&buffer[..n]),
            }
        }
    }

    fn release(&mut self) {
        if let Some((offer, _)) = self.dragged.take() {
            offer.destroy();
        }
        if let Some(offer) = self.selection.take() {
            offer.destroy();
        }
        for (_, _, device) in self.seats.drain(..) {
            if let Some(device) = device.filter(|d| d.version() >= 2) {
                device.release();
            }
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut State,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<State>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } => {
                if interface == WlSeat::interface().name {
                    state.seats.push((name, registry.bind(name, 1, queue, ()), None));
                } else if interface == WlDataDeviceManager::interface().name {
                    state.manager = Some(registry.bind(name, version.min(3), queue, ()));
                }
                state.add_devices(queue);
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.seats.retain(|(seat, _, device)| {
                    if let Some(device) = device.as_ref().filter(|d| *seat == name && d.version() >= 2) {
                        device.release();
                    }
                    *seat != name
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        state: &mut State,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                state.formats.insert(id.id(), Vec::new());
            }
            wl_data_device::Event::Enter { serial, id: Some(offer), .. } => state.entered(serial, offer),
            wl_data_device::Event::Leave => state.left(),
            wl_data_device::Event::Drop => state.dropped(),
            wl_data_device::Event::Selection { id } => {
                if let Some(old) = std::mem::replace(&mut state.selection, id) {
                    state.discard(&old);
                }
                if let Some(new) = &state.selection {
                    state.formats.remove(&new.id());
                }
            }
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(
        state: &mut State,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            wl_data_offer::Event::Offer { mime_type } => {
                if let Some(formats) = state.formats.get_mut(&offer.id()) {
                    formats.push(mime_type);
                }
            }
            wl_data_offer::Event::Action { dnd_action }
                if state.dragged.as_ref().is_some_and(|(dragged, _)| dragged == offer) =>
            {
                state.copying = dnd_action == WEnum::Value(DndAction::Copy);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(_: &mut State, _: &WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
}

impl Dispatch<WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut State,
        _: &WlDataDeviceManager,
        _: wayland_client::protocol::wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

#[cfg(test)]
#[path = "drop_wayland_tests.rs"]
mod tests;
