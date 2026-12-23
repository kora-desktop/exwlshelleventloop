use super::{PopupPlacement, Shell, WindowState, WindowStateUnitBuilder, id};
use std::io::Read;
use std::os::unix::net::UnixStream;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
    Layer, ZwlrLayerShellV1,
};

/// `xdg_surface.get_popup` and `zwlr_layer_surface_v1.get_popup` on the wire.
const XDG_GET_POPUP: u16 = 2;
const LAYER_GET_POPUP: u16 = 5;

/// A flyout on a connection whose other end is read instead of answered.
struct Fixture {
    connection: Connection,
    wire: UnixStream,
    qh: QueueHandle<WindowState<()>>,
    compositor: WlCompositor,
    wm_base: XdgWmBase,
    state: WindowState<()>,
    flyout: id::Id,
}

impl Fixture {
    fn new() -> Self {
        let (socket, wire) = UnixStream::pair().unwrap();
        wire.set_nonblocking(true).unwrap();
        let connection = Connection::from_socket(socket).unwrap();
        let qh = connection.new_event_queue::<WindowState<()>>().handle();
        let registry = connection.display().get_registry(&qh, ());
        let compositor = registry.bind::<WlCompositor, _, _>(1, 4, &qh, ());
        let wm_base = registry.bind::<XdgWmBase, _, _>(2, 6, &qh, ());
        let layers = registry.bind::<ZwlrLayerShellV1, _, _>(3, 4, &qh, ());
        let surface = compositor.create_surface(&qh, ());
        let layer = layers.get_layer_surface(&surface, None, Layer::Top, "bar".into(), &qh, ());
        let flyout = id::Id::unique();
        let mut state = WindowState::<()>::new("nested-popup-test");
        state.push_window(
            WindowStateUnitBuilder::new(
                flyout,
                qh.clone(),
                connection.display(),
                surface,
                Shell::LayerShell(layer),
            )
            .build(),
        );
        Self {
            connection,
            wire,
            qh,
            compositor,
            wm_base,
            state,
            flyout,
        }
    }

    fn open_from(&mut self, parent: id::Id) -> id::Id {
        let placement = PopupPlacement {
            parent,
            grab: false,
            wm_base: self.wm_base.clone(),
            anchor_rect: (0, 0, 10, 10),
            anchor: 1,
            gravity: 1,
            constraint_adjustment: 0,
            offset: None,
            reactive: false,
        };
        let surface = self.compositor.create_surface(&self.qh, ());
        let xdg = self.wm_base.get_xdg_surface(&surface, &self.qh, ());
        let positioner = placement.positioner(&self.qh, (40, 20));
        let shell = &self.unit(parent).shell;
        assert!(shell.takes_popups());
        let popup = shell.open_popup(&xdg, &positioner, &self.qh);
        let id = id::Id::unique();
        self.state.push_window(
            WindowStateUnitBuilder::new(
                id,
                self.qh.clone(),
                self.connection.display(),
                surface,
                Shell::PopUp((popup, xdg)),
            )
            .popup_placement(placement)
            .build(),
        );
        id
    }

    fn unit(&self, id: id::Id) -> &super::WindowStateUnit<()> {
        self.state.units.iter().find(|unit| unit.id == id).unwrap()
    }

    fn close(&mut self, id: id::Id) {
        let unit = self.state.units.iter_mut().find(|unit| unit.id == id);
        unit.unwrap().request_close();
    }

    fn xdg_surface(&self, id: id::Id) -> u32 {
        let Shell::PopUp((_, surface)) = &self.unit(id).shell else {
            panic!("{id:?} is no popup");
        };
        surface.id().protocol_id()
    }

    /// The requests sent since the last call: object, opcode and arguments.
    fn sent(&mut self) -> Vec<(u32, u16, Vec<u32>)> {
        self.connection.flush().unwrap();
        let mut bytes = vec![0; 65536];
        let read = self.wire.read(&mut bytes).unwrap();
        let words: Vec<u32> = bytes[..read]
            .chunks_exact(4)
            .map(|word| u32::from_ne_bytes(word.try_into().unwrap()))
            .collect();
        let (mut requests, mut at) = (Vec::new(), 0);
        while at < words.len() {
            let end = at + (words[at + 1] >> 16) as usize / 4;
            let opcode = (words[at + 1] & 0xffff) as u16;
            requests.push((words[at], opcode, words[at + 2..end].to_vec()));
            at = end;
        }
        requests
    }
}

/// A menu's own list opens beside it, so its parent is the menu's popup. Such a popup was
/// dropped without a word, and the list never came.
#[test]
fn a_popup_opens_from_a_popup() {
    let mut fixture = Fixture::new();
    let flyout = fixture.flyout;
    let layer = match &fixture.unit(flyout).shell {
        Shell::LayerShell(layer) => layer.id().protocol_id(),
        _ => unreachable!(),
    };

    let menu = fixture.open_from(flyout);
    let menu_surface = fixture.xdg_surface(menu);
    let sent = fixture.sent();
    let made = sent
        .iter()
        .find(|(object, opcode, _)| *object == menu_surface && *opcode == XDG_GET_POPUP)
        .expect("the menu is made");
    assert_eq!(made.2[1], 0, "a layer surface is named afterwards");
    assert!(
        sent.iter()
            .any(|(object, opcode, _)| *object == layer && *opcode == LAYER_GET_POPUP),
        "the flyout takes the menu"
    );

    let list = fixture.open_from(menu);
    let list_surface = fixture.xdg_surface(list);
    let sent = fixture.sent();
    let made = sent
        .iter()
        .find(|(object, opcode, _)| *object == list_surface && *opcode == XDG_GET_POPUP)
        .expect("the list is made");
    assert_eq!(made.2[1], menu_surface, "its parent is the menu");
    assert!(!sent.iter().any(|(object, ..)| *object == layer));
}

/// The compositor ends the app when a popup goes before the one opened from it.
#[test]
fn popups_close_from_the_last_opened_to_the_first() {
    let mut fixture = Fixture::new();
    let flyout = fixture.flyout;
    let menu = fixture.open_from(flyout);
    let list = fixture.open_from(menu);

    fixture.close(menu);
    assert_eq!(fixture.state.closing_order(), vec![list, menu]);
    fixture.close(list);
    assert_eq!(fixture.state.closing_order(), vec![list, menu]);

    let mut fixture = Fixture::new();
    let flyout = fixture.flyout;
    let menu = fixture.open_from(flyout);
    let list = fixture.open_from(menu);
    fixture.close(flyout);
    assert_eq!(fixture.state.closing_order(), vec![list, menu, flyout]);
}
