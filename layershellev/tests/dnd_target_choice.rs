//! What a drop target chooses for a drag reaches the compositor: the actions it
//! takes the drag with, and a refusal, which keeps the drop from being read.
//! The action the compositor settles on reaches the app. An app that finishes its
//! moves itself decides when, and whether, the source hears of the end.
//!
//! The test runs a fake compositor on its own socket and starts this binary again as the
//! client (`CHILD` set). The client answers each drag by the marker type it offers and
//! prints what it hears; the compositor records what the client asks of each offer.

use layershellev::{
    DispatchMessage, DroppedMove, LayerShellEvent, ReturnData, StartMode, WindowState,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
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
    wl_data_device_manager::{self, DndAction, WlDataDeviceManager},
    wl_data_offer::{self, WlDataOffer},
    wl_data_source::WlDataSource,
    wl_region::WlRegion,
    wl_seat::WlSeat,
    wl_shm::WlShm,
    wl_surface::WlSurface,
};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, ListeningSocket, New,
    Resource, WEnum,
};

const CHILD: &str = "LAYERSHELLEV_DND_TARGET_CHOICE_CHILD";
const URI_LIST: &str = "text/uri-list";
/// The client refuses a drag offering this.
const REFUSE: &str = "application/x-test-refuse";
/// The client takes a drag offering this as a copy or a move, a move first.
const MOVE: &str = "application/x-test-move";
/// The client refuses a drag offering this, then takes it as a copy.
const RETHINK: &str = "application/x-test-rethink";
/// Set for a client that finishes its moves itself.
const FINISHES: &str = "LAYERSHELLEV_DND_TARGET_CHOICE_FINISHES";
/// The client takes a drag offering this as a move, and leaves its drop alone.
const IGNORE: &str = "application/x-test-ignore";
/// The client takes a drag offering this as a move, and finishes it when a drag
/// offering [`END`] enters.
const KEEP: &str = "application/x-test-keep";
const END: &str = "application/x-test-end";
const RUNNING: &str = "client: running";
/// How long a step may take before the test gives up on it.
const STEP: Duration = Duration::from_secs(5);

/// What the client asked of one offer.
#[derive(Default, Debug)]
struct Asked {
    accepts: Vec<Option<String>>,
    actions: Vec<(DndAction, DndAction)>,
    receives: Vec<UnixStream>,
    finished: bool,
    destroyed: bool,
}

#[derive(Default)]
struct Compositor {
    surfaces: Vec<WlSurface>,
    devices: Vec<WlDataDevice>,
    offers: HashMap<ObjectId, Asked>,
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

fn action(value: WEnum<DndAction>) -> DndAction {
    value.into_result().unwrap_or(DndAction::empty())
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
        let asked = state.offers.entry(offer.id()).or_default();
        match request {
            wl_data_offer::Request::Accept { mime_type, .. } => asked.accepts.push(mime_type),
            wl_data_offer::Request::SetActions {
                dnd_actions,
                preferred_action,
            } => asked
                .actions
                .push((action(dnd_actions), action(preferred_action))),
            wl_data_offer::Request::Receive { fd, .. } => {
                asked.receives.push(UnixStream::from(fd));
            }
            wl_data_offer::Request::Finish => asked.finished = true,
            wl_data_offer::Request::Destroy => asked.destroyed = true,
            _ => {}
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
                "{what}: timed out; the client printed {:?}, asked {:?}",
                self.seen,
                self.state.offers
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Serve the client a little longer, for what must NOT happen.
    fn settle(&mut self) {
        let until = Instant::now() + Duration::from_millis(300);
        self.until("settling", |_| Instant::now() >= until);
    }

    fn printed(&self, line: &str) -> bool {
        self.seen.iter().any(|seen| seen == line)
    }

    /// A new offer of a path list, and of `marker`, enters the client's surface.
    fn enter(&mut self, marker: Option<&str>) -> WlDataOffer {
        let handle = self.display.handle();
        let device = self.state.devices[0].clone();
        let surface = self.state.surfaces[0].clone();
        let client = device.client().unwrap();
        let offer = client
            .create_resource::<WlDataOffer, (), Compositor>(&handle, device.version(), ())
            .unwrap();
        device.data_offer(&offer);
        offer.offer(URI_LIST.to_owned());
        if let Some(marker) = marker {
            offer.offer(marker.to_owned());
        }
        offer.source_actions(DndAction::Copy | DndAction::Move);
        self.serial += 1;
        device.enter(self.serial, &surface, 4.0, 4.0, Some(&offer));
        offer
    }

    fn device(&self) -> WlDataDevice {
        self.state.devices[0].clone()
    }

    fn asked(&self, offer: &WlDataOffer) -> Option<&Asked> {
        self.state.offers.get(&offer.id())
    }

    fn last_actions(&self, offer: &WlDataOffer) -> Option<(DndAction, DndAction)> {
        self.asked(offer)?.actions.last().copied()
    }

    fn last_accept(&self, offer: &WlDataOffer) -> Option<Option<String>> {
        self.asked(offer)?.accepts.last().cloned()
    }

    /// Answer the drop's read of `offer` with `path`, once the client asked.
    fn answer(&mut self, offer: &WlDataOffer, path: &str) {
        self.until("the drop reads the offer", |s| {
            s.asked(offer).is_some_and(|a| !a.receives.is_empty())
        });
        let asked = self.state.offers.get_mut(&offer.id()).unwrap();
        let socket = &mut asked.receives[0];
        socket
            .write_all(format!("file://{path}\r\n").as_bytes())
            .unwrap();
        socket.shutdown(std::net::Shutdown::Write).unwrap();
    }

    /// Drop `offer`, settled as a move, answering its read with `path`.
    fn drop_move(&mut self, offer: &WlDataOffer, path: &str) {
        let move_ = (DndAction::Move, DndAction::Move);
        self.until("taken as a move", |s| s.last_actions(offer) == Some(move_));
        offer.action(DndAction::Move);
        self.seen.clear();
        self.device().drop();
        self.answer(offer, path);
        self.until("the drop is over", |s| s.printed("left"));
    }

    /// Wait for the client to let `offer` go, and say whether it finished it.
    fn finished(&mut self, offer: &WlDataOffer) -> bool {
        self.until("let go", |s| s.asked(offer).is_some_and(|a| a.destroyed));
        self.asked(offer).unwrap().finished
    }

    /// Whether `offer` was neither finished nor let go.
    fn waits(&mut self, offer: &WlDataOffer) -> bool {
        self.settle();
        let asked = self.asked(offer).unwrap();
        !asked.finished && !asked.destroyed
    }
}

fn start(finishes: bool) -> (Session, Child) {
    let runtime = tempfile::tempdir().unwrap();
    let socket = runtime.path().join("wayland-dnd-target-choice");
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
    let mut command = Command::new(std::env::current_exe().unwrap());
    if finishes {
        command.env(FINISHES, "1");
    }
    let mut child = command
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
    targets_choose();
    moves_wait_for_the_app();
}

/// A client on a compositor of its own, once it runs.
fn running(finishes: bool) -> (Session, Child) {
    let (mut s, child) = start(finishes);
    s.until("the client starts", |s| {
        s.printed(RUNNING) && !s.state.devices.is_empty() && !s.state.surfaces.is_empty()
    });
    (s, child)
}

fn moves_wait_for_the_app() {
    let (mut s, mut child) = running(true);

    // A copy is finished once read, as ever.
    let a = s.enter(None);
    a.action(DndAction::Copy);
    s.until("a is a copy", |s| s.printed("selected: 1"));
    s.device().drop();
    s.answer(&a, "/a");
    assert!(s.finished(&a));
    println!("test a_copy_does_not_wait ... ok");

    // Two moves wait for the app, however long, and end when it says.
    let b = s.enter(Some(KEEP));
    s.drop_move(&b, "/b");
    assert!(s.printed("dropped: /b"));
    assert!(s.waits(&b), "ended before the app said so");
    let c = s.enter(Some(KEEP));
    s.drop_move(&c, "/c");
    assert!(s.waits(&b) && s.waits(&c));
    let end = s.enter(Some(END));
    assert!(s.finished(&b) && s.finished(&c));
    s.device().leave();
    s.until("the last drag leaves", |s| {
        s.asked(&end).is_some_and(|a| a.destroyed)
    });
    println!("test a_move_waits_for_the_app ... ok");

    // One the app leaves alone is let go unfinished: its source hears a cancel.
    let d = s.enter(Some(IGNORE));
    s.drop_move(&d, "/d");
    assert!(!s.finished(&d));
    println!("test a_move_nobody_takes_is_cancelled ... ok");

    // The app gets the files that are here, and the source keeps them all.
    let e = s.enter(Some(KEEP));
    s.drop_move(&e, "/e\r\nfile://another-computer.invalid/f");
    assert!(s.printed("dropped: /e") && !s.printed("dropped: /f"));
    s.enter(Some(END));
    assert!(!s.finished(&e));
    println!("test a_move_of_more_than_the_app_got_is_cancelled ... ok");

    // A source that stops halfway: what came may name another file.
    let f = s.enter(Some(KEEP));
    let move_ = (DndAction::Move, DndAction::Move);
    s.until("f is a move", |s| s.last_actions(&f) == Some(move_));
    f.action(DndAction::Move);
    s.seen.clear();
    s.device().drop();
    s.until("the drop reads f", |s| {
        s.asked(&f).is_some_and(|a| !a.receives.is_empty())
    });
    let asked = s.state.offers.get_mut(&f.id()).unwrap();
    asked.receives[0].write_all(b"file:///folder").unwrap();
    s.until("f is over", |s| s.printed("left"));
    assert!(!s.printed("dropped: /folder"));
    s.enter(Some(END));
    assert!(!s.finished(&f));
    println!("test a_move_cut_short_is_dropped_as_nothing ... ok");

    // Dropped before the compositor answered for the move: finishing with no
    // action settled would be a protocol error.
    let g = s.enter(Some(KEEP));
    g.action(DndAction::Copy);
    s.until("g is a move", |s| s.last_actions(&g) == Some(move_));
    s.seen.clear();
    s.device().drop();
    s.answer(&g, "/g");
    s.until("g is over", |s| s.printed("left"));
    s.enter(Some(END));
    assert!(!s.finished(&g));
    println!("test a_move_not_settled_is_cancelled ... ok");

    child.kill().unwrap();
    child.wait().unwrap();
}

fn targets_choose() {
    let (mut s, mut child) = running(false);
    let copy = (DndAction::Copy, DndAction::Copy);

    // A drag the app says nothing about is taken as its file list, as a copy.
    let a = s.enter(None);
    s.until("a is taken", |s| s.last_actions(&a) == Some(copy));
    assert_eq!(s.last_accept(&a), Some(Some(URI_LIST.to_owned())));
    s.device().drop();
    s.answer(&a, "/a");
    s.until("a drops", |s| s.printed("dropped: /a"));
    println!("test a_drag_the_app_says_nothing_about_is_copied ... ok");

    // The app's actions reach the compositor, and the action it settles on
    // reaches the app.
    let b = s.enter(Some(MOVE));
    let copy_move = (DndAction::Copy | DndAction::Move, DndAction::Move);
    s.until("b is taken as a move", |s| {
        s.last_actions(&b) == Some(copy_move)
    });
    b.action(DndAction::Move);
    s.until("the app hears the move", |s| s.printed("selected: 2"));
    s.device().drop();
    s.answer(&b, "/b");
    s.until("b drops", |s| s.printed("dropped: /b"));
    s.until("b is finished", |s| s.asked(&b).is_some_and(|a| a.finished));
    println!("test the_apps_actions_and_the_settled_one_pass_through ... ok");

    // A refused drag takes no type and no action, and a compositor that drops it
    // anyway gets it back unread and unfinished.
    let c = s.enter(Some(REFUSE));
    let none = (DndAction::empty(), DndAction::empty());
    s.until("c is refused", |s| s.last_actions(&c) == Some(none));
    assert_eq!(s.last_accept(&c), Some(None), "a refusal takes no type");
    s.seen.clear();
    s.device().drop();
    s.until("c leaves", |s| s.printed("left"));
    s.until("c is let go", |s| s.asked(&c).is_some_and(|a| a.destroyed));
    s.settle();
    let asked = s.asked(&c).unwrap();
    assert!(asked.receives.is_empty(), "a refused drop is not read");
    assert!(!asked.finished, "a refused drop is not finished");
    assert!(!s.printed("drop"), "the app sees no drop: {:?}", s.seen);
    println!("test a_refused_drag_is_not_dropped ... ok");

    // A drag refused and then taken is taken as its file list again.
    let d = s.enter(Some(RETHINK));
    s.until("d is taken again", |s| s.last_actions(&d) == Some(copy));
    assert_eq!(s.last_accept(&d), Some(Some(URI_LIST.to_owned())));
    s.device().leave();
    println!("test a_drag_refused_then_taken_is_taken_again ... ok");

    child.kill().unwrap();
    child.wait().unwrap();
}

/// The client: an event loop with a surface of its own for drags to enter,
/// answering each drag by its marker and printing what it hears.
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

    let copy = DndAction::Copy.bits();
    let state = WindowState::<()>::new("dnd-target-choice-test")
        .with_start_mode(StartMode::Background)
        .with_connection(Some(connection))
        .build()
        .expect("the client could not reach the fake compositor");
    let finishes = std::env::var_os(FINISHES).is_some();
    let state = state.with_app_finished_moves(finishes);
    let (mut keep, mut kept) = (false, Vec::new());
    let result = state.running(move |event, ev, _| {
        match event {
            LayerShellEvent::InitRequest => eprintln!("{RUNNING}"),
            LayerShellEvent::RequestMessages(DispatchMessage::DndEntered {
                mime_types, ..
            }) => {
                let offers = |m: &str| mime_types.iter().any(|t| t == m);
                keep = offers(KEEP);
                if offers(KEEP) || offers(IGNORE) {
                    let move_ = DndAction::Move.bits();
                    ev.set_dnd_actions(move_, move_);
                } else if offers(END) {
                    // As an app does, off the event loop's thread.
                    let kept = std::mem::take(&mut kept);
                    std::thread::spawn(|| kept.into_iter().for_each(DroppedMove::finish));
                } else if offers(REFUSE) {
                    ev.accept_dnd_mime_type(None);
                    ev.set_dnd_actions(0, 0);
                } else if offers(MOVE) {
                    let move_ = DndAction::Move.bits();
                    ev.set_dnd_actions(copy | move_, move_);
                } else if offers(RETHINK) {
                    ev.set_dnd_actions(0, 0);
                    ev.set_dnd_actions(copy, copy);
                }
            }
            LayerShellEvent::RequestMessages(DispatchMessage::DndSelectedAction(bits)) => {
                eprintln!("selected: {bits}");
            }
            LayerShellEvent::RequestMessages(DispatchMessage::DndDrop) => eprintln!("drop"),
            LayerShellEvent::RequestMessages(DispatchMessage::FileDropped(path)) => {
                eprintln!("dropped: {}", path.display());
            }
            LayerShellEvent::RequestMessages(DispatchMessage::DndLeft) => {
                if keep {
                    kept.extend(ev.take_dropped_move());
                }
                eprintln!("left");
            }
            _ => {}
        }
        ReturnData::None
    });
    std::process::exit(i32::from(result.is_err()));
}
