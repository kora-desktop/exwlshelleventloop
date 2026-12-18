//! A drag's data read while it hovers: answered once, its socket closed when the
//! drag leaves, drops or gives way to another, and reused by the drop.
//!
//! The test runs a fake compositor on its own socket and starts this binary again as the
//! client (`CHILD` set). The client asks for `text/uri-list` on every enter and prints
//! what it gets; the compositor plays the drags and watches the sockets it was handed.

use layershellev::{DispatchMessage, LayerShellEvent, ReturnData, StartMode, WindowState};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use wayland_protocols::xdg::shell::server::xdg_wm_base::XdgWmBase;
use wayland_protocols::xdg::xdg_output::zv1::server::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_shell_v1::ZwlrLayerShellV1;
use wayland_server::backend::{ClientData, ClientId, DisconnectReason, ObjectId};
use wayland_server::protocol::{
    wl_compositor::{self, WlCompositor},
    wl_data_device::WlDataDevice,
    wl_data_device_manager::{self, WlDataDeviceManager},
    wl_data_offer::{self, WlDataOffer},
    wl_data_source::WlDataSource,
    wl_region::WlRegion,
    wl_seat::WlSeat,
    wl_shm::WlShm,
    wl_surface::WlSurface,
};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, ListeningSocket, New,
    Resource,
};

const CHILD: &str = "LAYERSHELLEV_DND_HOVER_READ_CHILD";
const URI_LIST: &str = "text/uri-list";
const RUNNING: &str = "client: running";
/// How long a step may take before the test gives up on it.
const STEP: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Compositor {
    surfaces: Vec<WlSurface>,
    devices: Vec<WlDataDevice>,
    /// Every `receive`, in order: the offer and the socket the client reads.
    receives: Vec<(ObjectId, UnixStream)>,
}

struct NoClientData;
impl ClientData for NoClientData {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

/// Globals the event loop binds, with nothing behind them.
macro_rules! plain_global {
    ($($interface:ty),*) => {$(
        impl GlobalDispatch<$interface, ()> for Compositor {
            fn bind(
                _: &mut Self,
                _: &DisplayHandle,
                _: &Client,
                resource: New<$interface>,
                _: &(),
                data_init: &mut DataInit<'_, Self>,
            ) {
                data_init.init(resource, ());
            }
        }
    )*};
}
plain_global!(
    WlCompositor,
    WlShm,
    WlSeat,
    XdgWmBase,
    ZxdgOutputManagerV1,
    ZwlrLayerShellV1,
    WlDataDeviceManager
);

/// Objects whose requests the test ignores.
macro_rules! quiet {
    ($($interface:ty),*) => {$(
        impl Dispatch<$interface, ()> for Compositor {
            fn request(
                _: &mut Self,
                _: &Client,
                _: &$interface,
                _: <$interface as Resource>::Request,
                _: &(),
                _: &DisplayHandle,
                _: &mut DataInit<'_, Self>,
            ) {
            }
        }
    )*};
}
quiet!(
    WlShm,
    WlSeat,
    XdgWmBase,
    ZxdgOutputManagerV1,
    ZwlrLayerShellV1,
    WlSurface,
    WlRegion,
    WlDataDevice,
    WlDataSource
);

impl Dispatch<WlCompositor, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlCompositor,
        request: wl_compositor::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_compositor::Request::CreateSurface { id } => {
                state.surfaces.push(data_init.init(id, ()));
            }
            wl_compositor::Request::CreateRegion { id } => {
                data_init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataDeviceManager, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlDataDeviceManager,
        request: wl_data_device_manager::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_data_device_manager::Request::GetDataDevice { id, .. } => {
                state.devices.push(data_init.init(id, ()));
            }
            wl_data_device_manager::Request::CreateDataSource { id } => {
                data_init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataOffer, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        offer: &WlDataOffer,
        request: wl_data_offer::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let wl_data_offer::Request::Receive { mime_type, fd } = request {
            assert_eq!(mime_type, URI_LIST);
            let socket = UnixStream::from(fd);
            socket.set_nonblocking(true).unwrap();
            state.receives.push((offer.id(), socket));
        }
    }
}

/// The fake compositor and the client's printed lines.
struct Session {
    display: Display<Compositor>,
    listening: ListeningSocket,
    state: Compositor,
    lines: Receiver<String>,
    seen: Vec<String>,
    serial: u32,
    /// The socket's folder, removed when the session ends, a failed one included.
    _runtime: tempfile::TempDir,
}

impl Session {
    /// Serve the client until `done` holds, or panic naming `what`.
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + STEP;
        loop {
            if let Some(stream) = self.listening.accept().unwrap() {
                self.display
                    .handle()
                    .insert_client(stream, Arc::new(NoClientData))
                    .unwrap();
            }
            self.display.dispatch_clients(&mut self.state).unwrap();
            self.display.flush_clients().unwrap();
            while let Ok(line) = self.lines.try_recv() {
                self.seen.push(line);
            }
            if done(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: timed out; the client printed {:?}",
                self.seen
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn printed(&self, line: &str) -> bool {
        self.seen.iter().any(|seen| seen == line)
    }

    /// A new offer of a path list enters the client's surface.
    fn enter(&mut self) -> ObjectId {
        let handle = self.display.handle();
        let device = self.state.devices[0].clone();
        let surface = self.state.surfaces[0].clone();
        let client = device.client().unwrap();
        let offer = client
            .create_resource::<WlDataOffer, (), Compositor>(&handle, device.version(), ())
            .unwrap();
        device.data_offer(&offer);
        offer.offer(URI_LIST.to_owned());
        self.serial += 1;
        device.enter(self.serial, &surface, 4.0, 4.0, Some(&offer));
        offer.id()
    }

    fn device(&self) -> WlDataDevice {
        self.state.devices[0].clone()
    }

    /// How many `receive`s the client made on `offer`.
    fn receives(&self, offer: &ObjectId) -> usize {
        self.state
            .receives
            .iter()
            .filter(|(id, _)| id == offer)
            .count()
    }

    /// The socket of the `n`th `receive` on `offer`.
    fn socket(&mut self, offer: &ObjectId, n: usize) -> &mut UnixStream {
        &mut self
            .state
            .receives
            .iter_mut()
            .filter(|(id, _)| id == offer)
            .nth(n)
            .unwrap()
            .1
    }

    /// Answer the `n`th `receive` on `offer` with `path` and close it.
    fn answer(&mut self, offer: &ObjectId, n: usize, path: &str) {
        let socket = self.socket(offer, n);
        socket
            .write_all(format!("file://{path}\r\n").as_bytes())
            .unwrap();
        socket.shutdown(std::net::Shutdown::Write).unwrap();
    }

    /// Whether the client has closed its end of the `n`th `receive` on `offer`.
    fn closed(&mut self, offer: &ObjectId, n: usize) -> bool {
        match self.socket(offer, n).write_all(b"x") {
            Ok(()) => false,
            Err(error) => error.kind() == ErrorKind::BrokenPipe,
        }
    }
}

fn start() -> (Session, Child) {
    let runtime = tempfile::tempdir().unwrap();
    let socket = runtime.path().join("wayland-dnd-hover-read");
    let listening = ListeningSocket::bind_absolute(socket.clone()).unwrap();
    let display = Display::<Compositor>::new().unwrap();
    {
        let handle = display.handle();
        handle.create_global::<Compositor, WlCompositor, ()>(5, ());
        handle.create_global::<Compositor, WlShm, ()>(1, ());
        handle.create_global::<Compositor, WlSeat, ()>(7, ());
        handle.create_global::<Compositor, XdgWmBase, ()>(6, ());
        handle.create_global::<Compositor, ZxdgOutputManagerV1, ()>(3, ());
        handle.create_global::<Compositor, ZwlrLayerShellV1, ()>(4, ());
        handle.create_global::<Compositor, WlDataDeviceManager, ()>(3, ());
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .env(CHILD, "1")
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env("WAYLAND_DISPLAY", &socket)
        .env_remove("WAYLAND_SOCKET")
        .env("RUST_LOG", "error")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (sender, lines) = mpsc::channel();
    let stderr = BufReader::new(child.stderr.take().unwrap());
    std::thread::spawn(move || {
        for line in stderr.lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let session = Session {
        display,
        listening,
        state: Compositor::default(),
        lines,
        seen: Vec::new(),
        serial: 0,
        _runtime: runtime,
    };
    (session, child)
}

fn main() {
    if std::env::var_os(CHILD).is_some() {
        child();
    }
    let (mut s, mut child) = start();
    s.until("the client starts", |s| {
        s.printed(RUNNING) && !s.state.devices.is_empty() && !s.state.surfaces.is_empty()
    });

    // A hover read is answered while the drag hovers.
    let a = s.enter();
    s.until("the client asks a", |s| s.receives(&a) == 1);
    s.answer(&a, 0, "/a");
    s.until("the client gets a", |s| s.printed("data: file:///a"));
    s.device().leave();
    s.until("a leaves", |s| s.printed("left"));
    println!("test a_hover_read_is_answered_while_the_drag_hovers ... ok");

    // A drag that leaves closes the read it left open.
    let b = s.enter();
    s.until("the client asks b", |s| s.receives(&b) == 1);
    assert!(!s.closed(&b, 0), "b's read is open while b hovers");
    s.device().leave();
    s.until("b's read closes on leave", |s| s.closed(&b, 0));
    println!("test leaving_closes_an_open_read ... ok");

    // A new drag entering without a leave closes the old one's read.
    let c = s.enter();
    s.until("the client asks c", |s| s.receives(&c) == 1);
    let d = s.enter();
    s.until("c's read closes when d enters", |s| s.closed(&c, 0));
    s.until("the client asks d", |s| s.receives(&d) == 1);
    println!("test a_new_drag_closes_the_old_ones_read ... ok");

    // A drop while the hover read is open closes it and reads the drop anew.
    s.device().drop();
    s.until("the drop asks d again", |s| s.receives(&d) == 2);
    s.answer(&d, 1, "/d");
    s.until("d's hover read closes on drop", |s| s.closed(&d, 0));
    s.until("d drops", |s| s.printed("dropped: /d"));
    println!("test dropping_closes_an_open_read ... ok");

    // A drop after the hover read finished takes its paths from it.
    let e = s.enter();
    s.until("the client asks e", |s| s.receives(&e) == 1);
    s.answer(&e, 0, "/e");
    s.until("the client gets e", |s| s.printed("data: file:///e"));
    s.device().drop();
    s.until("e drops", |s| s.printed("dropped: /e"));
    assert_eq!(s.receives(&e), 1, "the drop reused the hover read");
    println!("test a_drop_reuses_the_finished_hover_read ... ok");

    child.kill().unwrap();
    child.wait().unwrap();
}

/// The client: an event loop with a surface of its own for drags to enter, asking
/// each drag for its paths and printing what it hears.
fn child() -> ! {
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_compositor, wl_registry, wl_surface};
    use wayland_client::{Connection, QueueHandle};

    struct Surfaces;
    impl wayland_client::Dispatch<wl_registry::WlRegistry, GlobalListContents> for Surfaces {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    wayland_client::delegate_noop!(Surfaces: wl_compositor::WlCompositor);
    wayland_client::delegate_noop!(Surfaces: ignore wl_surface::WlSurface);

    let connection = Connection::connect_to_env().expect("the fake compositor");
    let (globals, mut queue) = registry_queue_init::<Surfaces>(&connection).unwrap();
    let compositor: wl_compositor::WlCompositor = globals.bind(&queue.handle(), 1..=5, ()).unwrap();
    let _surface = compositor.create_surface(&queue.handle(), ());
    queue.roundtrip(&mut Surfaces).unwrap();

    let state = WindowState::<()>::new("dnd-hover-read-test")
        .with_start_mode(StartMode::Background)
        .with_connection(Some(connection))
        .build()
        .expect("the client could not reach the fake compositor");
    let result = state.running(|event, ev, _| {
        match event {
            LayerShellEvent::InitRequest => eprintln!("{RUNNING}"),
            LayerShellEvent::RequestMessages(DispatchMessage::DndEntered { .. }) => {
                ev.request_dnd_data(URI_LIST.to_owned());
            }
            LayerShellEvent::RequestMessages(DispatchMessage::DndDataReceived { data, .. }) => {
                eprintln!("data: {}", String::from_utf8_lossy(data).trim_end());
            }
            LayerShellEvent::RequestMessages(DispatchMessage::FileDropped(path)) => {
                eprintln!("dropped: {}", path.display());
            }
            LayerShellEvent::RequestMessages(DispatchMessage::DndLeft) => eprintln!("left"),
            _ => {}
        }
        ReturnData::None
    });
    std::process::exit(i32::from(result.is_err()));
}
