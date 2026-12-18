use super::cursor_tests::requests;
use super::{
    LayerTransition, WindowState, apply_transition_to_controller, layer_surface_visibility,
};
use std::os::unix::net::UnixStream;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::{Connection, Proxy};

const SET_TRANSITION: u16 = 3;
const PANEL: u32 = 4;
const CARD: u32 = 11;

/// The transitions a surface's controller asks for with `transition`, against a compositor
/// offering `layer_surface_visibility` at `version`.
fn asked(transition: LayerTransition, version: u32) -> Vec<u32> {
    let (socket, mut peer) = UnixStream::pair().unwrap();
    peer.set_nonblocking(true).unwrap();
    let connection = Connection::from_socket(socket).unwrap();
    let queue = connection.new_event_queue::<WindowState<()>>();
    let qh = queue.handle();
    let registry = connection.display().get_registry(&qh, ());
    let compositor = registry.bind::<WlCompositor, _, _>(1, 4, &qh, ());
    let manager = registry.bind::<
        layer_surface_visibility::zcosmic_layer_surface_visibility_manager_v1::ZcosmicLayerSurfaceVisibilityManagerV1,
        _,
        _,
    >(2, version, &qh, layer_surface_visibility::LayerSurfaceVisibilityManagerData);
    let surface = compositor.create_surface(&qh, ());
    let data = layer_surface_visibility::LayerSurfaceVisibilityData {
        surface: surface.clone(),
        hidden: false,
    };
    let controller = manager.get_visibility_controller(&surface, &qh, data);
    connection.flush().unwrap();
    requests(&mut peer);

    apply_transition_to_controller(&controller, Some(transition));
    connection.flush().unwrap();
    requests(&mut peer)
        .into_iter()
        .filter(|(object, opcode, _)| {
            *object == controller.id().protocol_id() && *opcode == SET_TRANSITION
        })
        .map(|(_, _, arguments)| arguments[0])
        .collect()
}

#[test]
fn a_card_asks_for_its_own_motion() {
    assert_eq!(asked(LayerTransition::Card, 8), [CARD]);
}

#[test]
fn a_compositor_that_knows_no_card_moves_it_as_a_panel() {
    assert_eq!(asked(LayerTransition::Card, 7), [PANEL]);
    assert_eq!(asked(LayerTransition::Panel, 8), [PANEL]);
}
