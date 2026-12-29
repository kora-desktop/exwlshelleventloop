use super::cursor_tests::requests;
use super::layer_surface_visibility::{
    LayerSurfaceVisibilityData, LayerSurfaceVisibilityManagerData,
    zcosmic_layer_surface_visibility_manager_v1::ZcosmicLayerSurfaceVisibilityManagerV1,
    zcosmic_layer_surface_visibility_v1::{Event, ZcosmicLayerSurfaceVisibilityV1},
};
use super::{
    RefreshRequest, Shell, SizeAnswer, WindowState, WindowStateUnitBuilder, ZxdgOutputInfo, id,
};
use std::os::unix::net::UnixStream;
use std::time::Instant;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
    Layer, ZwlrLayerShellV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    self, Anchor, ZwlrLayerSurfaceV1,
};

const SET_HIDDEN: u16 = 1;
const SET_VISIBLE: u16 = 2;
const STRIP: (u32, u32) = (1256, 210);
const MENU: (u32, u32) = (544, 591);

struct Fixture {
    connection: Connection,
    peer: UnixStream,
    qh: QueueHandle<WindowState<()>>,
    state: WindowState<()>,
    surface: WlSurface,
}

/// A surface hidden after its picture was drawn as a wide strip.
fn hidden_strip() -> Fixture {
    let (socket, peer) = UnixStream::pair().unwrap();
    peer.set_nonblocking(true).unwrap();
    let connection = Connection::from_socket(socket).unwrap();
    let queue = connection.new_event_queue::<WindowState<()>>();
    let qh = queue.handle();
    let registry = connection.display().get_registry(&qh, ());
    let compositor = registry.bind::<WlCompositor, _, _>(1, 4, &qh, ());
    let layer_shell = registry.bind::<ZwlrLayerShellV1, _, _>(2, 4, &qh, ());
    let manager = registry.bind::<ZcosmicLayerSurfaceVisibilityManagerV1, _, _>(
        3,
        4,
        &qh,
        LayerSurfaceVisibilityManagerData,
    );
    let output = registry.bind::<WlOutput, _, _>(4, 4, &qh, ());
    let xdg_outputs = registry.bind::<ZxdgOutputManagerV1, _, _>(5, 3, &qh, ());
    let mut output = ZxdgOutputInfo::new(xdg_outputs.get_xdg_output(&output, &qh, ()));
    output.logical_size = (1600, 1000);
    let surface = compositor.create_surface(&qh, ());
    let layer = layer_shell.get_layer_surface(&surface, None, Layer::Top, "menu".into(), &qh, ());
    let mut state = WindowState::<()>::new("show-size-test");
    state.layer_surface_visibility_manager = Some(manager);
    state.push_window(
        WindowStateUnitBuilder::new(
            id::Id::unique(),
            qh.clone(),
            connection.display(),
            surface.clone(),
            Shell::LayerShell(layer),
        )
        .build(),
    );
    let mut fixture = Fixture {
        connection,
        peer,
        qh,
        state,
        surface,
    };
    fixture.state.units[0].zxdgoutput = Some(output);
    fixture.state.units[0].configured = true;
    fixture.state.units[0].size = STRIP;
    fixture.state.units[0].request_refresh(RefreshRequest::NextFrame);
    assert!(fixture.draw());
    fixture.state.hide_surface(&fixture.surface);
    assert_eq!(fixture.told(), [SET_HIDDEN]);
    fixture
}

impl Fixture {
    /// The shows and hides the compositor was told of since the last look.
    fn told(&mut self) -> Vec<u16> {
        self.connection.flush().unwrap();
        let controller = self
            .state
            .layer_surface_visibility_controllers
            .get(&self.surface.id().protocol_id())
            .map(|controller| controller.id().protocol_id());
        requests(&mut self.peer)
            .into_iter()
            .filter(|(object, opcode, _)| {
                Some(*object) == controller && [SET_HIDDEN, SET_VISIBLE].contains(opcode)
            })
            .map(|(_, opcode, _)| opcode)
            .collect()
    }

    /// A pass of the event loop; whether it drew the surface.
    fn draw(&mut self) -> bool {
        let drew = self.state.has_due_frame() && self.state.units[0].take_present_slot();
        self.state.units[0].reset_present_slot();
        self.state.finish_shows();
        drew
    }

    fn resize(&mut self, size: (u32, u32)) {
        self.state.resize(self.state.units[0].id, size);
    }

    fn configure(&mut self, (width, height): (u32, u32)) {
        let Shell::LayerShell(layer) = &self.state.units[0].shell else {
            unreachable!()
        };
        let layer = layer.clone();
        <WindowState<()> as Dispatch<ZwlrLayerSurfaceV1, ()>>::event(
            &mut self.state,
            &layer,
            zwlr_layer_surface_v1::Event::Configure {
                serial: 1,
                width,
                height,
            },
            &(),
            &self.connection,
            &self.qh,
        );
    }

    /// Shown with a new size, the surface is drawn once, at the size `given`.
    fn assert_waits(&mut self, asked: (u32, u32), given: (u32, u32)) {
        let surface = self.surface.clone();
        self.state.hide_surface(&surface);
        self.told();
        self.resize(asked);
        self.state.show_surface(&surface);
        assert!(!self.draw(), "{asked:?} is not drawn before the answer");
        assert_eq!(self.told(), [], "nor is the last picture shown");
        self.configure(given);
        self.answered();
        assert!(self.draw());
        assert_eq!(self.state.units[0].drawn_size, Some(given));
        assert_eq!(self.told(), [SET_VISIBLE]);
    }

    /// The compositor has read one size request, after any configure for it.
    fn answered(&mut self) {
        let unit = self.state.units[0].id;
        let callback = self.connection.display().sync(&self.qh, SizeAnswer(unit));
        <WindowState<()> as Dispatch<WlCallback, SizeAnswer>>::event(
            &mut self.state,
            &callback,
            wl_callback::Event::Done { callback_data: 0 },
            &SizeAnswer(unit),
            &self.connection,
            &self.qh,
        );
    }

    fn compositor_says_hidden(&mut self) {
        let surface_id = self.surface.id().protocol_id();
        let controller = self.state.layer_surface_visibility_controllers[&surface_id].clone();
        <WindowState<()> as Dispatch<
            ZcosmicLayerSurfaceVisibilityV1,
            LayerSurfaceVisibilityData,
        >>::event(
            &mut self.state,
            &controller,
            Event::VisibilityChanged { visible: 0 },
            &LayerSurfaceVisibilityData {
                surface: self.surface.clone(),
                hidden: true,
            },
            &self.connection,
            &self.qh,
        );
    }
}

/// A menu shown after a switcher on the same surface was laid out in the switcher's strip, cut
/// at the screen's edge, until the compositor's configure came.
#[test]
fn a_surface_shown_at_another_size_is_drawn_at_it_first() {
    let mut fixture = hidden_strip();
    fixture.resize(MENU);
    fixture.state.show_surface(&fixture.surface);
    assert_eq!(fixture.told(), [], "the strip's last picture is not shown");
    assert!(fixture.draw(), "and the menu's waits for no answer");
    assert_eq!(fixture.state.units[0].drawn_size, Some(MENU));
    assert_eq!(fixture.told(), [SET_VISIBLE]);
}

/// The surface stays on screen while its content becomes another view.
#[test]
fn a_visible_surface_is_drawn_at_its_new_size_at_once() {
    let mut fixture = hidden_strip();
    fixture.state.show_surface(&fixture.surface);
    fixture.resize(MENU);
    assert!(fixture.draw());
    assert_eq!(fixture.state.units[0].drawn_size, Some(MENU));
}

#[test]
fn an_answer_to_an_earlier_size_changes_nothing() {
    let mut fixture = hidden_strip();
    fixture.resize((544, 111));
    fixture.resize(MENU);
    fixture.configure((544, 111));
    fixture.answered();
    assert_eq!(fixture.state.units[0].size, MENU);
    fixture.configure(MENU);
    fixture.answered();
    assert_eq!(fixture.state.units[0].size, MENU);
}

/// The room other surfaces take is not known here, so the first size it cuts is drawn as asked.
#[test]
fn a_compositor_that_gives_less_is_followed_and_then_waited_for() {
    let mut fixture = hidden_strip();
    fixture.resize(MENU);
    fixture.configure((544, 400));
    fixture.answered();
    assert_eq!(fixture.state.units[0].size, (544, 400));
    assert!(fixture.draw());

    fixture.assert_waits((544, 580), (544, 400));
    fixture.assert_waits((544, 300), (544, 300));
    fixture.resize((544, 350));
    assert_eq!(fixture.state.units[0].size, (544, 350), "it had its way");
}

#[test]
fn a_size_the_compositor_decides_is_never_drawn_as_asked() {
    // No width of its own, as a bar's.
    let mut fixture = hidden_strip();
    fixture.state.units[0].set_anchor(Anchor::Left | Anchor::Right | Anchor::Bottom);
    fixture.assert_waits((0, 60), (1600, 60));
    // A width the anchor overrules.
    fixture.assert_waits((500, 60), (1600, 60));

    let mut fixture = hidden_strip();
    fixture.state.units[0].set_anchor(Anchor::Top | Anchor::Bottom);
    fixture.assert_waits((300, 0), (300, 1000));

    // More than the output has.
    let mut fixture = hidden_strip();
    fixture.assert_waits((1700, 400), (1600, 400));
    let mut fixture = hidden_strip();
    fixture.assert_waits((544, 1200), (544, 1000));

    // An output not known yet.
    let mut fixture = hidden_strip();
    fixture.state.units[0].zxdgoutput = None;
    fixture.assert_waits(MENU, MENU);
}

#[test]
fn a_surface_whose_size_is_never_answered_shows() {
    let mut fixture = hidden_strip();
    fixture.state.units[0].set_anchor(Anchor::Left | Anchor::Right);
    fixture.resize((0, 60));
    fixture.state.show_surface(&fixture.surface);
    let by = fixture.state.units[0].show_by.expect("the show waits");
    assert_eq!(
        fixture.state.next_timed_refresh(),
        Some(by),
        "a pass is due then"
    );
    assert!(!fixture.draw());

    fixture.state.units[0].show_by = Some(Instant::now());
    assert!(fixture.draw());
    assert_eq!(fixture.told(), [SET_VISIBLE]);
}

/// Another notification of the same size: the last one must not come up in its place.
#[test]
fn a_surface_that_keeps_its_size_is_drawn_anew_first() {
    let mut fixture = hidden_strip();
    fixture.state.show_surface(&fixture.surface);
    assert_eq!(fixture.told(), [], "the last picture is not shown");
    assert!(fixture.draw(), "and the new one is due at once");
    assert_eq!(fixture.told(), [SET_VISIBLE]);
}

/// No pass is due for a frame it cannot draw, so nothing would end the wait.
#[test]
fn a_surface_that_keeps_its_size_and_cannot_draw_yet_shows_at_once() {
    let mut fixture = hidden_strip();
    fixture.state.units[0].present_available_state = super::PresentAvailableState::Requested;
    fixture.state.show_surface(&fixture.surface);
    assert_eq!(fixture.told(), [SET_VISIBLE]);
}

/// The compositor may give a hidden surface no frame callback, so waiting for one could keep
/// it hidden for good.
#[test]
fn a_surface_that_cannot_draw_yet_shows() {
    let mut fixture = hidden_strip();
    fixture.state.units[0].present_available_state = super::PresentAvailableState::Requested;
    fixture.resize(MENU);
    fixture.state.show_surface(&fixture.surface);
    fixture.state.finish_shows();
    assert_eq!(fixture.told(), [SET_VISIBLE]);
}

#[test]
fn hiding_takes_back_a_show_that_waits() {
    let mut fixture = hidden_strip();
    fixture.resize(MENU);
    fixture.state.show_surface(&fixture.surface);
    fixture.state.hide_surface(&fixture.surface);
    fixture.draw();
    assert_eq!(fixture.told(), []);
    assert!(fixture.state.all_surfaces_hidden());
}

#[test]
fn an_earlier_hides_answer_does_not_end_a_show_that_waits() {
    let mut fixture = hidden_strip();
    fixture.resize(MENU);
    fixture.state.show_surface(&fixture.surface);
    fixture.compositor_says_hidden();
    assert!(!fixture.state.all_surfaces_hidden());
    assert!(fixture.draw());
    assert_eq!(fixture.told(), [SET_VISIBLE]);
}
