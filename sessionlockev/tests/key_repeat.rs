//! Keys held and let go around a late frame, against a fake compositor on a socket pair.

use sessionlockev::xkb_keyboard::ElementState;
use sessionlockev::{DispatchMessage, ReturnData, SessionLockEvent, WindowState};
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use wayland_client::Connection;
use wayland_protocols::ext::session_lock::v1::server::{
    ext_session_lock_manager_v1::{self, ExtSessionLockManagerV1},
    ext_session_lock_surface_v1::ExtSessionLockSurfaceV1,
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use wayland_server::protocol::{
    wl_compositor::{self, WlCompositor},
    wl_keyboard::{self, KeyState, WlKeyboard},
    wl_output::WlOutput,
    wl_region::WlRegion,
    wl_seat::{self, WlSeat},
    wl_shm::WlShm,
    wl_surface::WlSurface,
};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource,
};

const KEYMAP: &str = r#"xkb_keymap {
    xkb_keycodes "test" { minimum = 8; maximum = 255; <AC01> = 38; };
    xkb_types "test" {
        type "ONE_LEVEL" { modifiers = none; map[none] = Level1; level_name[Level1] = "Any"; };
    };
    xkb_compat "test" { };
    xkb_symbols "test" { key <AC01> { [ a ] }; };
};"#;
const A: u32 = 30;

/// How long the fake compositor's keyboard waits before it repeats a key.
const DELAY: Duration = Duration::from_millis(600);
/// Longer than that, as a frame can take on a busy machine.
const LATE_FRAME: Duration = Duration::from_millis(1000);
/// Long enough for a repeat that should not come.
const QUIET: Duration = Duration::from_millis(1000);

#[derive(Default)]
struct Compositor {
    seat: Option<WlSeat>,
    keyboard: Option<WlKeyboard>,
    surface: Option<WlSurface>,
}

struct NoClientData;
impl ClientData for NoClientData {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

macro_rules! global {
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
/// Objects whose requests need no answer.
macro_rules! silent {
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
global!(WlCompositor, WlShm, WlOutput, ExtSessionLockManagerV1);
silent!(
    WlShm,
    WlOutput,
    WlKeyboard,
    WlRegion,
    WlSurface,
    ExtSessionLockSurfaceV1
);

impl GlobalDispatch<WlSeat, ()> for Compositor {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlSeat>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let seat = data_init.init(resource, ());
        seat.capabilities(wl_seat::Capability::Keyboard);
        state.seat = Some(seat);
    }
}

impl Dispatch<WlSeat, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlSeat,
        request: wl_seat::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let wl_seat::Request::GetKeyboard { id } = request else {
            return;
        };
        let keyboard = data_init.init(id, ());
        let mut keymap = tempfile::tempfile().unwrap();
        keymap.write_all(KEYMAP.as_bytes()).unwrap();
        keymap.write_all(&[0]).unwrap();
        keyboard.keymap(
            wl_keyboard::KeymapFormat::XkbV1,
            keymap.as_fd(),
            KEYMAP.len() as u32 + 1,
        );
        // Older keyboards never hear of the settings.
        if keyboard.version() >= 4 {
            keyboard.repeat_info(25, DELAY.as_millis() as i32);
        }
        state.keyboard = Some(keyboard);
    }
}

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
                state.surface = Some(data_init.init(id, ()));
            }
            wl_compositor::Request::CreateRegion { id } => {
                data_init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtSessionLockManagerV1, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ExtSessionLockManagerV1,
        request: ext_session_lock_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_session_lock_manager_v1::Request::Lock { id } = request {
            data_init.init(id, ());
        }
    }
}

impl Dispatch<ExtSessionLockV1, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ExtSessionLockV1,
        request: ext_session_lock_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_session_lock_v1::Request::GetLockSurface { id, .. } = request {
            data_init.init(id, ());
        }
    }
}

/// What the client's event loop was given.
#[derive(Debug, PartialEq)]
enum Seen {
    Press {
        repeat: bool,
    },
    Release,
    /// It starts to draw the late frame.
    Drawing,
}

struct Session {
    display: Display<Compositor>,
    compositor: Compositor,
    seen: Receiver<(Instant, Seen)>,
    draw: calloop::channel::Sender<()>,
}

impl Session {
    fn start() -> Self {
        let display = Display::<Compositor>::new().unwrap();
        let mut handle = display.handle();
        handle.create_global::<Compositor, WlCompositor, ()>(5, ());
        handle.create_global::<Compositor, WlShm, ()>(1, ());
        handle.create_global::<Compositor, WlSeat, ()>(9, ());
        handle.create_global::<Compositor, WlOutput, ()>(4, ());
        handle.create_global::<Compositor, ExtSessionLockManagerV1, ()>(1, ());
        let (client, server) = UnixStream::pair().unwrap();
        handle
            .insert_client(server, Arc::new(NoClientData))
            .unwrap();
        let (sender, seen) = mpsc::channel();
        let (draw, drawing) = calloop::channel::channel();
        std::thread::spawn(move || run_client(client, sender, drawing));

        let mut session = Self {
            display,
            compositor: Compositor::default(),
            seen,
            draw,
        };
        session.until(|compositor| compositor.keyboard.is_some() && compositor.surface.is_some());
        session
    }

    fn serve(&mut self) {
        self.display.dispatch_clients(&mut self.compositor).unwrap();
        self.display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }

    fn until(&mut self, done: impl Fn(&Compositor) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(&self.compositor) {
            assert!(Instant::now() < end, "the client never got that far");
            self.serve();
        }
    }

    fn key(&mut self, state: KeyState) {
        self.compositor
            .keyboard
            .as_ref()
            .unwrap()
            .key(1, 0, A, state);
        self.display.flush_clients().unwrap();
    }

    fn next(&mut self) -> (Instant, Seen) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Ok(seen) = self.seen.try_recv() {
                return seen;
            }
            assert!(Instant::now() < end, "the client saw nothing more");
            self.serve();
        }
    }

    /// Presses the key and has the client start a late frame while it is held.
    fn press_before_a_late_frame(&mut self) {
        self.key(KeyState::Pressed);
        assert_eq!(self.next().1, Seen::Press { repeat: false });
        self.draw.send(()).unwrap();
        assert_eq!(self.next().1, Seen::Drawing);
    }

    /// What else the client is given until nothing should come any more.
    fn rest(&mut self) -> Vec<Seen> {
        let end = Instant::now() + LATE_FRAME + QUIET;
        while Instant::now() < end {
            self.serve();
        }
        self.seen.try_iter().map(|(_, seen)| seen).collect()
    }
}

fn run_client(
    socket: UnixStream,
    seen: Sender<(Instant, Seen)>,
    drawing: calloop::channel::Channel<()>,
) {
    let connection = Connection::from_socket(socket).unwrap();
    let state = WindowState::<()>::new()
        .with_connection(Some(connection))
        .build()
        .unwrap();
    // The test ends by closing the connection, which is an error here.
    let _ = state.running_with_proxy(drawing, move |event, _, _| {
        let saw = match event {
            SessionLockEvent::UserEvent(()) => {
                let _ = seen.send((Instant::now(), Seen::Drawing));
                std::thread::sleep(LATE_FRAME);
                return ReturnData::None;
            }
            SessionLockEvent::RequestMessages(DispatchMessage::KeyboardInput { event, .. }) => {
                match event.state {
                    ElementState::Pressed => Seen::Press {
                        repeat: event.repeat,
                    },
                    ElementState::Released => Seen::Release,
                }
            }
            _ => return ReturnData::None,
        };
        let _ = seen.send((Instant::now(), saw));
        ReturnData::None
    });
}

#[test]
fn a_key_let_go_during_a_late_frame_never_repeats() {
    let mut session = Session::start();
    session.press_before_a_late_frame();
    session.key(KeyState::Released);
    assert_eq!(session.rest(), [Seen::Release]);

    // Nor does the first press repeat once the key is down again.
    session.press_before_a_late_frame();
    session.key(KeyState::Released);
    session.key(KeyState::Pressed);
    assert_eq!(session.next().1, Seen::Release);
    assert_eq!(session.next().1, Seen::Press { repeat: false });
    session.key(KeyState::Released);
    assert_eq!(session.rest(), [Seen::Release]);
}

#[test]
fn a_press_and_release_that_wait_for_a_late_frame_give_one_letter() {
    let mut session = Session::start();
    session.draw.send(()).unwrap();
    assert_eq!(session.next().1, Seen::Drawing);
    session.key(KeyState::Pressed);
    session.key(KeyState::Released);
    assert_eq!(
        session.rest(),
        [Seen::Press { repeat: false }, Seen::Release]
    );
}

#[test]
fn a_held_key_repeats_after_the_delay_the_compositor_asks_for() {
    let mut session = Session::start();
    session.key(KeyState::Pressed);
    let (pressed, first) = session.next();
    assert_eq!(first, Seen::Press { repeat: false });
    let (repeated, second) = session.next();
    assert_eq!(second, Seen::Press { repeat: true });
    let waited = repeated - pressed;
    assert!(waited >= DELAY, "repeated after {waited:?}");
}

#[test]
fn a_key_does_not_repeat_once_the_keyboard_has_left() {
    let mut session = Session::start();
    let keyboard = session.compositor.keyboard.clone().unwrap();
    let surface = session.compositor.surface.clone().unwrap();
    keyboard.enter(1, &surface, Vec::new());
    session.press_before_a_late_frame();
    keyboard.leave(2, &surface);
    session.display.flush_clients().unwrap();
    assert_eq!(session.rest(), []);
}

#[test]
fn a_keyboard_made_again_types_one_letter_and_repeats_as_asked() {
    let mut session = Session::start();
    session.press_before_a_late_frame();
    let first = session.compositor.keyboard.take().unwrap();
    let seat = session.compositor.seat.clone().unwrap();
    seat.capabilities(wl_seat::Capability::Keyboard);
    session.until(|compositor| compositor.keyboard.is_some());
    assert_ne!(session.compositor.keyboard.as_ref(), Some(&first));
    // The key held on the first keyboard went with it.
    assert_eq!(session.rest(), []);

    session.key(KeyState::Pressed);
    session.key(KeyState::Released);
    assert_eq!(
        session.rest(),
        [Seen::Press { repeat: false }, Seen::Release]
    );

    session.key(KeyState::Pressed);
    let (pressed, first) = session.next();
    assert_eq!(first, Seen::Press { repeat: false });
    let (repeated, second) = session.next();
    assert_eq!(second, Seen::Press { repeat: true });
    let waited = repeated - pressed;
    assert!(waited >= DELAY, "repeated after {waited:?}");
}

#[test]
fn a_key_held_as_its_keyboard_is_made_again_waits_the_whole_delay() {
    let mut session = Session::start();
    session.key(KeyState::Pressed);
    assert_eq!(session.next().1, Seen::Press { repeat: false });
    let half = Instant::now() + DELAY / 2;
    while Instant::now() < half {
        session.serve();
    }
    session.compositor.keyboard = None;
    let seat = session.compositor.seat.clone().unwrap();
    seat.capabilities(wl_seat::Capability::Keyboard);
    session.until(|compositor| compositor.keyboard.is_some());

    session.key(KeyState::Pressed);
    let (pressed, first) = session.next();
    assert_eq!(first, Seen::Press { repeat: false });
    let (repeated, second) = session.next();
    assert_eq!(second, Seen::Press { repeat: true });
    let waited = repeated - pressed;
    assert!(waited >= DELAY, "repeated after {waited:?}");
}
