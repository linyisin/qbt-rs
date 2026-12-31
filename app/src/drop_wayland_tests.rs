// qbt-rs — Wayland 拖放的測試：假的 Wayland 伺服器
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::Write;
use std::os::fd::OwnedFd;
use std::sync::Arc;

use wayland_client::protocol::{wl_compositor as client_compositor, wl_surface as client_surface};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use wayland_server::protocol::{
    wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_region, wl_seat,
    wl_surface,
};
use wayland_server::{Client, DataInit, Display, DisplayHandle, GlobalDispatch, New, Resource};

use super::*;

#[derive(Debug, PartialEq)]
enum Asked {
    Accept(Option<String>),
    Actions,
    Finish,
    Destroy,
}

#[derive(Default)]
struct Server {
    device: Option<wl_data_device::WlDataDevice>,
    released: bool,
    surface: Option<wl_surface::WlSurface>,
    asked: Vec<Asked>,
    receiving: Option<(String, OwnedFd)>,
}

struct NoData;
impl ClientData for NoData {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

macro_rules! global {
    ($interface:ty) => {
        impl GlobalDispatch<$interface, ()> for Server {
            fn bind(
                _: &mut Server,
                _: &DisplayHandle,
                _: &Client,
                new: New<$interface>,
                _: &(),
                init: &mut DataInit<'_, Server>,
            ) {
                init.init(new, ());
            }
        }
    };
}
global!(wl_compositor::WlCompositor);
global!(wl_seat::WlSeat);
global!(wl_data_device_manager::WlDataDeviceManager);

macro_rules! requests {
    ($interface:ty, |$state:ident, $request:ident, $init:ident| $body:expr) => {
        impl wayland_server::Dispatch<$interface, ()> for Server {
            fn request(
                $state: &mut Server,
                _: &Client,
                _: &$interface,
                $request: <$interface as Resource>::Request,
                _: &(),
                _: &DisplayHandle,
                $init: &mut DataInit<'_, Server>,
            ) {
                $body
            }
        }
    };
}
requests!(wl_compositor::WlCompositor, |state, request, init| match request {
    wl_compositor::Request::CreateSurface { id } => state.surface = Some(init.init(id, ())),
    wl_compositor::Request::CreateRegion { id } => drop(init.init(id, ())),
    _ => {}
});
requests!(wl_region::WlRegion, |_state, _request, _init| {});
requests!(wl_surface::WlSurface, |_state, _request, _init| {});
requests!(wl_seat::WlSeat, |_state, _request, _init| {});
requests!(wl_data_source::WlDataSource, |_state, _request, _init| {});
requests!(wl_data_device_manager::WlDataDeviceManager, |state, request, init| match request {
    wl_data_device_manager::Request::GetDataDevice { id, .. } => state.device = Some(init.init(id, ())),
    wl_data_device_manager::Request::CreateDataSource { id } => drop(init.init(id, ())),
    _ => {}
});
requests!(wl_data_device::WlDataDevice, |state, request, _init| {
    state.released |= matches!(request, wl_data_device::Request::Release);
});
requests!(wl_data_offer::WlDataOffer, |state, request, _init| match request {
    wl_data_offer::Request::Accept { mime_type, .. } => state.asked.push(Asked::Accept(mime_type)),
    wl_data_offer::Request::SetActions { .. } => state.asked.push(Asked::Actions),
    wl_data_offer::Request::Finish => state.asked.push(Asked::Finish),
    wl_data_offer::Request::Destroy => state.asked.push(Asked::Destroy),
    wl_data_offer::Request::Receive { mime_type, fd } => state.receiving = Some((mime_type, fd)),
    _ => {}
});

/// 視窗那一邊（實際上是 winit）：同一個連線、另一個事件佇列。
struct Window;
impl Dispatch<WlRegistry, ()> for Window {
    fn event(
        _: &mut Window,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Window>,
    ) {
        if let wl_registry::Event::Global { name, interface, .. } = event {
            if interface == "wl_compositor" {
                let compositor: client_compositor::WlCompositor = registry.bind(name, 1, queue, ());
                compositor.create_surface(queue, ());
            }
        }
    }
}
wayland_client::delegate_noop!(Window: client_compositor::WlCompositor);
wayland_client::delegate_noop!(Window: ignore client_surface::WlSurface);

struct Desktop {
    display: Display<Server>,
    client: Client,
    server: Server,
    listener: Option<Listener>,
    events: Receiver,
}

impl Desktop {
    fn new() -> Desktop {
        let display = Display::<Server>::new().unwrap();
        let handle = display.handle();
        handle.create_global::<Server, wl_compositor::WlCompositor, ()>(1, ());
        handle.create_global::<Server, wl_seat::WlSeat, ()>(1, ());
        handle.create_global::<Server, wl_data_device_manager::WlDataDeviceManager, ()>(3, ());
        let (ours, theirs) = UnixStream::pair().unwrap();
        let client = display.handle().insert_client(ours, Arc::new(NoData)).unwrap();
        let connection = Connection::from_socket(theirs).unwrap();

        let mut window: EventQueue<Window> = connection.new_event_queue();
        connection.display().get_registry(&window.handle(), ());
        let (sender, events) = tokio::sync::mpsc::unbounded_channel();
        let listener = Some(listen(connection.clone(), sender).unwrap());
        let mut desktop = Desktop { display, client, server: Server::default(), listener, events };
        // 兩個佇列都在讀同一個連線，和實際執行時一樣。
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished = done.clone();
        let window = std::thread::spawn(move || {
            window.roundtrip(&mut Window).unwrap();
            window.roundtrip(&mut Window).unwrap();
            finished.store(true, std::sync::atomic::Ordering::Release);
        });
        desktop.until("視窗與資料裝置", |s| s.surface.is_some() && s.device.is_some());
        desktop.until("視窗準備好", |_| done.load(std::sync::atomic::Ordering::Acquire));
        window.join().unwrap();
        desktop
    }

    fn until(&mut self, what: &str, done: impl Fn(&Server) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.display.dispatch_clients(&mut self.server).unwrap();
            self.display.flush_clients().unwrap();
            if done(&self.server) {
                return;
            }
            assert!(Instant::now() < deadline, "等不到：{what}（{:?}）", self.server.asked);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// 帶著這些格式拖到視窗上。
    fn enter(&mut self, formats: &[&str]) -> wl_data_offer::WlDataOffer {
        let device = self.server.device.clone().unwrap();
        let handle = self.display.handle();
        let offer = self.client.create_resource::<wl_data_offer::WlDataOffer, (), Server>(&handle, 3, ()).unwrap();
        device.data_offer(&offer);
        for format in formats {
            offer.offer(format.to_string());
        }
        device.enter(1, self.server.surface.as_ref().unwrap(), 10.0, 10.0, Some(&offer));
        self.until("回答要不要", |s| !s.asked.is_empty());
        offer
    }

    fn event(&mut self) -> DropEvent {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.until("送出", |_| true);
            match self.events.try_recv() {
                Ok(event) => return event,
                Err(_) => assert!(Instant::now() < deadline, "等不到事件"),
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// 放開，回傳要用哪個格式送、送到哪裡。
    fn drop_it(&mut self) -> (String, std::fs::File) {
        self.server.device.as_ref().unwrap().drop();
        self.until("要求內容", |s| s.receiving.is_some());
        let (format, fd) = self.server.receiving.take().unwrap();
        (format, fd.into())
    }
}

#[test]
fn files_dropped_from_a_file_manager_arrive() {
    let mut desktop = Desktop::new();
    let offer = desktop.enter(&["text/plain", "text/uri-list", "application/x-other"]);
    assert_eq!(desktop.event(), DropEvent::Hovered);
    desktop.until("動作", |s| s.asked.contains(&Asked::Actions));
    offer.action(wl_data_device_manager::DndAction::Copy);
    let (format, mut file) = desktop.drop_it();
    assert_eq!(format, "text/uri-list");
    // 分兩次送：不能只讀第一段。
    file.write_all(b"# files\r\nfile:///tmp/%E7%A8%AE%E5%AD%90.torrent\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(20));
    file.write_all(b"file:///tmp/b.torrent\r\n").unwrap();
    drop(file);
    assert_eq!(desktop.event(), DropEvent::Dropped(vec!["/tmp/種子.torrent".into(), "/tmp/b.torrent".into()]));
    desktop.until("收尾", |s| s.asked.contains(&Asked::Destroy));
    let accept = Asked::Accept(Some("text/uri-list".into()));
    assert_eq!(desktop.server.asked, [accept, Asked::Actions, Asked::Finish, Asked::Destroy]);
}

#[test]
fn finishing_without_an_agreed_action_would_close_the_connection() {
    let mut desktop = Desktop::new();
    desktop.enter(&["text/plain"]);
    assert_eq!(desktop.event(), DropEvent::Hovered);
    let (format, mut file) = desktop.drop_it();
    assert_eq!(format, "text/plain");
    file.write_all(b"magnet:?xt=urn:btih:1\n").unwrap();
    drop(file);
    assert_eq!(desktop.event(), DropEvent::Dropped(vec!["magnet:?xt=urn:btih:1".into()]));
    desktop.until("收尾", |s| s.asked.contains(&Asked::Destroy));
    assert!(!desktop.server.asked.contains(&Asked::Finish));
}

#[test]
fn leaving_and_unknown_formats() {
    let mut desktop = Desktop::new();
    desktop.enter(&["image/png"]);
    desktop.until("拒絕", |s| s.asked == [Asked::Accept(None), Asked::Destroy]);
    desktop.server.device.as_ref().unwrap().leave();
    desktop.server.asked.clear();

    desktop.enter(&["text/uri-list"]);
    assert_eq!(desktop.event(), DropEvent::Hovered, "拒絕的那次沒有通知");
    desktop.server.device.as_ref().unwrap().leave();
    assert_eq!(desktop.event(), DropEvent::Left);
    desktop.until("丟掉", |s| s.asked.contains(&Asked::Destroy));
}

#[test]
fn endless_data_is_refused() {
    let mut desktop = Desktop::new();
    let offer = desktop.enter(&["text/uri-list"]);
    assert_eq!(desktop.event(), DropEvent::Hovered);
    offer.action(wl_data_device_manager::DndAction::Copy);
    let (_, mut file) = desktop.drop_it();
    let writer = std::thread::spawn(move || while file.write_all(&[b'a'; 8192]).is_ok() {});
    assert_eq!(desktop.event(), DropEvent::Failed);
    writer.join().unwrap();
    desktop.until("丟掉", |s| s.asked.contains(&Asked::Destroy));
    assert!(!desktop.server.asked.contains(&Asked::Finish), "沒有收完不能說完成");
}

#[test]
fn stopping_does_not_wait_for_a_silent_source() {
    let mut desktop = Desktop::new();
    desktop.enter(&["text/uri-list"]);
    let (_, file) = desktop.drop_it();
    let started = Instant::now();
    drop(desktop.listener.take());
    assert!(started.elapsed() < READ_FOR / 2, "{:?}", started.elapsed());
    desktop.until("歸還資料裝置", |s| s.released);
    drop(file);
}
