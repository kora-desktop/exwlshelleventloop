use super::WindowState;
use std::os::unix::net::UnixStream;
use wayland_client::protocol::wl_seat::{self, Capability, WlSeat};
use wayland_client::{Connection, Dispatch, WEnum};

#[test]
fn a_seat_that_lists_what_it_has_again_keeps_its_pointer_and_touch() {
    let (socket, _peer) = UnixStream::pair().unwrap();
    let connection = Connection::from_socket(socket).unwrap();
    let queue = connection.new_event_queue::<WindowState<()>>();
    let qh = queue.handle();
    let registry = connection.display().get_registry(&qh, ());
    let seat = registry.bind::<WlSeat, _, _>(1, 4, &qh, ());
    let mut state = WindowState::<()>::new();
    let mut list = |capabilities| {
        let capabilities = WEnum::Value(capabilities);
        let event = wl_seat::Event::Capabilities { capabilities };
        <WindowState<()> as Dispatch<WlSeat, ()>>::event(
            &mut state,
            &seat,
            event,
            &(),
            &connection,
            &qh,
        );
        (state.pointer.clone(), state.touch.clone())
    };

    let (pointer, touch) = list(Capability::Pointer | Capability::Touch);
    assert!(pointer.is_some() && touch.is_some());
    let again = list(Capability::Keyboard | Capability::Pointer | Capability::Touch);
    assert_eq!(again, (pointer, touch));
    assert_eq!(list(Capability::Keyboard), (None, None));
}
