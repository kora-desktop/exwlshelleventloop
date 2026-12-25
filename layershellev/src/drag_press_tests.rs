//! A drag asks with the press it came from, and says at once when there is none.

use super::cursor_tests::requests;
use super::{DispatchMessageInner, WindowState};
use std::os::unix::net::UnixStream;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
use wayland_client::protocol::wl_pointer::{self, ButtonState, WlPointer};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::protocol::wl_touch::{self, WlTouch};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

const LEFT: u32 = 0x110;

struct Seat {
    state: WindowState<()>,
    connection: Connection,
    qh: QueueHandle<WindowState<()>>,
    peer: UnixStream,
    pointer: WlPointer,
    touch: WlTouch,
    surface: WlSurface,
    device: u32,
}

impl Seat {
    fn new() -> Self {
        let (socket, peer) = UnixStream::pair().unwrap();
        peer.set_nonblocking(true).unwrap();
        let connection = Connection::from_socket(socket).unwrap();
        let queue = connection.new_event_queue::<WindowState<()>>();
        let qh = queue.handle();
        let registry = connection.display().get_registry(&qh, ());
        let seat = registry.bind::<WlSeat, _, _>(1, 7, &qh, ());
        let manager = registry.bind::<WlDataDeviceManager, _, _>(2, 3, &qh, ());
        let compositor = registry.bind::<WlCompositor, _, _>(3, 4, &qh, ());
        let surface = compositor.create_surface(&qh, ());
        let device = manager.get_data_device(&seat, &qh, ());
        let mut state = WindowState::<()>::new("drag-press-test");
        state.queue_handle = Some(qh.clone());
        state.data_device_manager = Some(manager);
        state.data_device = Some(device.clone());
        state.current_surface = Some(surface.clone());
        Self {
            state,
            peer,
            pointer: seat.get_pointer(&qh, ()),
            touch: seat.get_touch(&qh, ()),
            surface,
            device: device.id().protocol_id(),
            connection,
            qh,
        }
    }

    fn mouse(&mut self, event: wl_pointer::Event) {
        <WindowState<()> as Dispatch<WlPointer, ()>>::event(
            &mut self.state,
            &self.pointer,
            event,
            &(),
            &self.connection,
            &self.qh,
        );
    }

    fn button(&mut self, state: ButtonState, serial: u32) {
        self.mouse(wl_pointer::Event::Button {
            serial,
            time: 0,
            button: LEFT,
            state: WEnum::Value(state),
        });
    }

    fn finger(&mut self, event: wl_touch::Event) {
        <WindowState<()> as Dispatch<WlTouch, ()>>::event(
            &mut self.state,
            &self.touch,
            event,
            &(),
            &self.connection,
            &self.qh,
        );
    }

    fn finger_down(&mut self, id: i32, serial: u32) {
        self.finger(wl_touch::Event::Down {
            serial,
            time: 0,
            surface: self.surface.clone(),
            id,
            x: 5.0,
            y: 5.0,
        });
    }

    fn finger_up(&mut self, id: i32, serial: u32) {
        self.finger(wl_touch::Event::Up {
            serial,
            time: 0,
            id,
        });
    }

    /// Asks for a drag: the serial it was asked for with, or `None` when the surface heard
    /// its end instead.
    fn drag(&mut self) -> Option<u32> {
        self.state.message.clear();
        self.connection.flush().unwrap();
        requests(&mut self.peer);
        let text = (vec!["text/plain".to_owned()], vec![b"words".to_vec()]);
        self.state.start_drag(text.0, 1, text.1, None, None);
        self.connection.flush().unwrap();
        let asked: Vec<_> = requests(&mut self.peer)
            .into_iter()
            .filter(|(object, opcode, _)| (*object, *opcode) == (self.device, 0))
            .collect();
        let ended = self
            .state
            .message
            .iter()
            .any(|(_, message)| matches!(message, DispatchMessageInner::DndSourceCancelled));
        let serial = asked.first().map(|(_, _, arguments)| arguments[3]);
        assert_eq!(serial.is_none(), ended, "one or the other");
        serial
    }
}

#[test]
fn a_finger_asks_with_its_own_press() {
    let mut seat = Seat::new();
    seat.button(ButtonState::Pressed, 7);
    seat.button(ButtonState::Released, 8);
    seat.finger_down(0, 9);
    assert_eq!(seat.drag(), Some(9), "not with the click before it");

    // The compositor says nothing more of that finger.
    seat.finger_down(1, 12);
    assert_eq!(seat.drag(), Some(12));
}

#[test]
fn a_button_asks_with_its_press() {
    let mut seat = Seat::new();
    seat.finger_down(0, 3);
    seat.finger_up(0, 4);
    seat.button(ButtonState::Pressed, 7);
    assert_eq!(seat.drag(), Some(7));
}

#[test]
fn a_popup_grabs_with_the_press_that_opens_it() {
    let mut seat = Seat::new();
    assert_eq!(seat.state.grab_serial(), 0);
    seat.mouse(wl_pointer::Event::Enter {
        serial: 5,
        surface: seat.surface.clone(),
        surface_x: 1.0,
        surface_y: 1.0,
    });
    assert_eq!(seat.state.grab_serial(), 5);
    seat.button(ButtonState::Pressed, 7);
    assert_eq!(seat.state.grab_serial(), 7, "as the button goes down");
    seat.button(ButtonState::Released, 8);
    assert_eq!(seat.state.grab_serial(), 8, "as it comes up");
    seat.finger_down(0, 9);
    seat.finger_down(1, 10);
    assert_eq!(seat.state.grab_serial(), 9, "the finger that began");
}

#[test]
fn nothing_held_is_no_drag_and_the_surface_hears_it() {
    let mut seat = Seat::new();
    assert_eq!(seat.drag(), None);
    seat.button(ButtonState::Pressed, 7);
    seat.button(ButtonState::Released, 8);
    assert_eq!(seat.drag(), None, "the click is over");
    seat.finger_down(0, 9);
    seat.finger(wl_touch::Event::Cancel);
    assert_eq!(seat.drag(), None, "the compositor took the finger");
    seat.button(ButtonState::Pressed, 10);
    seat.mouse(wl_pointer::Event::Leave {
        serial: 11,
        surface: seat.surface.clone(),
    });
    assert_eq!(seat.drag(), None, "the pointer went to a drag of another's");
}
