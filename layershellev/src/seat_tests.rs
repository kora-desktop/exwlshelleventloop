use super::{WindowState, ZwpTextInputManagerV3};
use std::os::unix::net::UnixStream;
use wayland_client::protocol::wl_seat::{self, Capability, WlSeat};
use wayland_client::{Connection, Dispatch, WEnum};

#[test]
fn a_seat_that_lists_what_it_has_again_keeps_its_pointer_touch_and_text_input() {
    let (socket, _peer) = UnixStream::pair().unwrap();
    let connection = Connection::from_socket(socket).unwrap();
    let queue = connection.new_event_queue::<WindowState<()>>();
    let qh = queue.handle();
    let registry = connection.display().get_registry(&qh, ());
    let seat = registry.bind::<WlSeat, _, _>(1, 7, &qh, ());
    let mut state = WindowState::<()>::new("seat-test");
    state.text_input_manager = Some(registry.bind::<ZwpTextInputManagerV3, _, _>(2, 1, &qh, ()));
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
        (
            state.pointer.clone(),
            state.touch.clone(),
            state.text_input.clone(),
        )
    };

    let all = Capability::Keyboard | Capability::Pointer | Capability::Touch;
    let first = list(all);
    assert!(first.0.is_some() && first.1.is_some() && first.2.is_some());
    assert_eq!(list(all), first);
    assert_eq!(list(Capability::Keyboard), (None, None, first.2));
}
