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
use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;

const LEFT: u32 = 0x110;

struct Seat {
    state: WindowState<()>,
    connection: Connection,
    qh: QueueHandle<WindowState<()>>,
    peer: UnixStream,
    pointer: WlPointer,
    touch: WlTouch,
    surface: WlSurface,
    wm_base: XdgWmBase,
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
        let wm_base = registry.bind::<XdgWmBase, _, _>(4, 6, &qh, ());
        let surface = compositor.create_surface(&qh, ());
        let device = manager.get_data_device(&seat, &qh, ());
        let mut state = WindowState::<()>::new("drag-press-test");
        state.queue_handle = Some(qh.clone());
        state.data_device_manager = Some(manager);
        state.data_device = Some(device.clone());
        state.current_surface = Some(surface.clone());
        state.seat = Some(seat.clone());
        Self {
            state,
            peer,
            pointer: seat.get_pointer(&qh, ()),
            touch: seat.get_touch(&qh, ()),
            surface,
            wm_base,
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

    fn finger_moves(&mut self, id: i32, x: f64, y: f64) {
        self.finger(wl_touch::Event::Motion { time: 0, id, x, y });
    }

    /// What the surfaces heard of fingers since the last time: what happened, the finger and
    /// where it is.
    fn heard(&mut self) -> Vec<(&'static str, i32, (f64, f64))> {
        let heard = |(_, message)| match message {
            DispatchMessageInner::TouchDown { id, x, y, .. } => Some(("down", id, (x, y))),
            DispatchMessageInner::TouchMotion { id, x, y, .. } => Some(("moved", id, (x, y))),
            DispatchMessageInner::TouchUp { id, x, y, .. } => Some(("up", id, (x, y))),
            DispatchMessageInner::TouchCancel { id, x, y } => Some(("cancelled", id, (x, y))),
            _ => None,
        };
        self.state.message.drain(..).filter_map(heard).collect()
    }

    fn mouse_enters(&mut self, serial: u32) {
        self.mouse(wl_pointer::Event::Enter {
            serial,
            surface: self.surface.clone(),
            surface_x: 1.0,
            surface_y: 1.0,
        });
    }

    /// Opens a popup that grabs: the serial it asks with.
    fn popup(&mut self) -> u32 {
        let surface = self.wm_base.get_xdg_surface(&self.surface, &self.qh, ());
        let positioner = self.wm_base.create_positioner(&self.qh, ());
        let popup = surface.get_popup(None, &positioner, &self.qh, ());
        self.state.grab_popup(&popup);
        self.connection.flush().unwrap();
        let grab = (popup.id().protocol_id(), 1);
        let asked = requests(&mut self.peer)
            .into_iter()
            .find(|(object, opcode, _)| (*object, *opcode) == grab);
        asked.unwrap().2[1]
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
    assert_eq!(seat.popup(), 0);
    seat.mouse_enters(5);
    assert_eq!(seat.popup(), 5);
    seat.button(ButtonState::Pressed, 7);
    assert_eq!(seat.popup(), 7, "as the button goes down");
    seat.button(ButtonState::Released, 8);
    assert_eq!(seat.popup(), 8, "as it comes up");
    seat.finger_down(0, 9);
    seat.finger_down(1, 10);
    assert_eq!(seat.popup(), 9, "the finger that began");
}

#[test]
fn a_popup_that_hovering_opens_asks_with_a_serial_of_its_own() {
    let mut seat = Seat::new();
    seat.mouse_enters(5);
    seat.button(ButtonState::Pressed, 7);
    seat.button(ButtonState::Released, 8);
    assert_eq!(seat.popup(), 8);
    seat.mouse_enters(9);
    assert_eq!(seat.popup(), 9, "from a row of the first");
}

#[test]
fn a_popup_asks_with_the_held_button_before_a_finger() {
    let mut seat = Seat::new();
    seat.button(ButtonState::Pressed, 7);
    seat.finger_down(0, 9);
    assert_eq!(seat.popup(), 7);
}

#[test]
fn a_finger_that_opened_a_popup_starts_no_drag() {
    let mut seat = Seat::new();
    seat.button(ButtonState::Pressed, 7);
    seat.button(ButtonState::Released, 8);
    seat.finger_down(0, 9);
    assert_eq!(seat.popup(), 9, "a long press");
    assert_eq!(
        seat.drag(),
        None,
        "the pointer would have it, which no lift ends"
    );
    seat.finger_down(1, 10);
    assert_eq!(
        seat.drag(),
        None,
        "the compositor still goes by the first finger"
    );
    seat.finger_up(0, 11);
    seat.finger_up(1, 12);
    seat.finger_down(0, 13);
    assert_eq!(seat.drag(), Some(13));
}

#[test]
fn a_drag_takes_its_finger_from_the_surface() {
    let mut seat = Seat::new();
    seat.mouse_enters(5);
    seat.finger_down(0, 7);
    seat.finger_moves(0, 40.0, 5.0);
    assert_eq!(seat.drag(), Some(7));
    seat.finger_moves(0, 60.0, 5.0);
    seat.finger_up(0, 8);
    assert_eq!(seat.heard(), [("cancelled", 0, (40.0, 5.0))]);

    seat.finger_down(0, 9);
    seat.finger_up(0, 10);
    let at = (5.0, 5.0);
    assert_eq!(seat.heard(), [("down", 0, at), ("up", 0, at)]);
    assert!(seat.state.active_surfaces.contains_key(&None), "the mouse");
}

#[test]
fn a_drag_of_the_mouse_leaves_a_finger_alone() {
    let mut seat = Seat::new();
    seat.finger_down(0, 3);
    seat.button(ButtonState::Pressed, 7);
    assert_eq!(seat.drag(), Some(7));
    seat.finger_up(0, 8);
    assert_eq!(seat.heard(), [("up", 0, (5.0, 5.0))]);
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
