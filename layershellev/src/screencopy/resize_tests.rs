//! A window resized while its frame is out: a fake compositor sends the new
//! buffer size, then fails the frame, as cosmic-comp does. The client must not
//! ask for a second frame before the first one is gone, and must ask for the
//! next one into live buffers of the new size.

use super::*;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::{EventQueue, delegate_dispatch};
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;

/// What the fake compositor saw.
#[derive(Debug, Default)]
struct Seen {
    frames_made: usize,
    /// Each capture's buffer size, and whether the buffer was still alive.
    captures: Vec<(i32, i32, bool)>,
    duplicate_frame: bool,
}

/// Resize the source to this size, then fail the frame that is out.
struct Resize(u32, u32, Sender<()>);

mod compositor {
    use super::Seen;
    use std::sync::{Arc, Mutex};
    use wayland_protocols::ext::image_capture_source::v1::server::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        ext_output_image_capture_source_manager_v1::{self, ExtOutputImageCaptureSourceManagerV1},
    };
    use wayland_protocols::ext::image_copy_capture::v1::server::{
        ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1},
        ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
    };
    use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
    use wayland_server::protocol::{
        wl_buffer::WlBuffer,
        wl_output::WlOutput,
        wl_shm::{self, WlShm},
        wl_shm_pool::{self, WlShmPool},
    };
    use wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
    };

    pub struct Compositor {
        pub seen: Arc<Mutex<Seen>>,
        pub size: (u32, u32),
        pub session: Option<ExtImageCopyCaptureSessionV1>,
        /// The frame not yet destroyed by the client.
        pub frame: Option<ExtImageCopyCaptureFrameV1>,
    }

    impl Compositor {
        pub fn resize(&mut self, width: u32, height: u32) {
            self.size = (width, height);
            let Some(session) = &self.session else { return };
            session.buffer_size(width, height);
            session.shm_format(wl_shm::Format::Argb8888);
            session.done();
            if let Some(frame) = &self.frame {
                frame.failed(ext_image_copy_capture_frame_v1::FailureReason::BufferConstraints);
            }
        }
    }

    /// Set when the client hangs up, the compositor's cue to stop.
    #[derive(Default)]
    pub struct Gone(pub std::sync::atomic::AtomicBool);
    impl ClientData for Gone {
        fn initialized(&self, _: ClientId) {}
        fn disconnected(&self, _: ClientId, _: DisconnectReason) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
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
    global!(
        WlShm,
        WlOutput,
        ExtOutputImageCaptureSourceManagerV1,
        ExtImageCopyCaptureManagerV1
    );

    macro_rules! inert {
        ($($interface:ty: $data:ty),*) => {$(
            impl Dispatch<$interface, $data> for Compositor {
                fn request(
                    _: &mut Self,
                    _: &Client,
                    _: &$interface,
                    _: <$interface as Resource>::Request,
                    _: &$data,
                    _: &DisplayHandle,
                    _: &mut DataInit<'_, Self>,
                ) {
                }
            }
        )*};
    }
    inert!(WlOutput: (), WlBuffer: (i32, i32), ExtImageCaptureSourceV1: ());

    impl Dispatch<WlShm, ()> for Compositor {
        fn request(
            _: &mut Self,
            _: &Client,
            _: &WlShm,
            request: wl_shm::Request,
            _: &(),
            _: &DisplayHandle,
            data_init: &mut DataInit<'_, Self>,
        ) {
            if let wl_shm::Request::CreatePool { id, .. } = request {
                data_init.init(id, ());
            }
        }
    }

    impl Dispatch<WlShmPool, ()> for Compositor {
        fn request(
            _: &mut Self,
            _: &Client,
            _: &WlShmPool,
            request: wl_shm_pool::Request,
            _: &(),
            _: &DisplayHandle,
            data_init: &mut DataInit<'_, Self>,
        ) {
            if let wl_shm_pool::Request::CreateBuffer {
                id, width, height, ..
            } = request
            {
                data_init.init(id, (width, height));
            }
        }
    }

    impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Compositor {
        fn request(
            _: &mut Self,
            _: &Client,
            _: &ExtOutputImageCaptureSourceManagerV1,
            request: ext_output_image_capture_source_manager_v1::Request,
            _: &(),
            _: &DisplayHandle,
            data_init: &mut DataInit<'_, Self>,
        ) {
            if let ext_output_image_capture_source_manager_v1::Request::CreateSource {
                source,
                ..
            } = request
            {
                data_init.init(source, ());
            }
        }
    }

    impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for Compositor {
        fn request(
            state: &mut Self,
            _: &Client,
            _: &ExtImageCopyCaptureManagerV1,
            request: ext_image_copy_capture_manager_v1::Request,
            _: &(),
            _: &DisplayHandle,
            data_init: &mut DataInit<'_, Self>,
        ) {
            if let ext_image_copy_capture_manager_v1::Request::CreateSession { session, .. } =
                request
            {
                state.session = Some(data_init.init(session, ()));
                let (width, height) = state.size;
                state.resize(width, height);
            }
        }
    }

    impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for Compositor {
        fn request(
            state: &mut Self,
            _: &Client,
            session: &ExtImageCopyCaptureSessionV1,
            request: ext_image_copy_capture_session_v1::Request,
            _: &(),
            _: &DisplayHandle,
            data_init: &mut DataInit<'_, Self>,
        ) {
            if let ext_image_copy_capture_session_v1::Request::CreateFrame { frame } = request {
                let frame = data_init.init(frame, Mutex::new(None));
                state.seen.lock().unwrap().frames_made += 1;
                if state.frame.is_some() {
                    state.seen.lock().unwrap().duplicate_frame = true;
                    session.post_error(
                        ext_image_copy_capture_session_v1::Error::DuplicateFrame,
                        "create_frame sent before destroying previous frame",
                    );
                    return;
                }
                state.frame = Some(frame);
            }
        }
    }

    impl Dispatch<ExtImageCopyCaptureFrameV1, Mutex<Option<WlBuffer>>> for Compositor {
        fn request(
            state: &mut Self,
            _: &Client,
            frame: &ExtImageCopyCaptureFrameV1,
            request: ext_image_copy_capture_frame_v1::Request,
            attached: &Mutex<Option<WlBuffer>>,
            _: &DisplayHandle,
            _: &mut DataInit<'_, Self>,
        ) {
            match request {
                ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer } => {
                    *attached.lock().unwrap() = Some(buffer);
                }
                ext_image_copy_capture_frame_v1::Request::Capture => {
                    let buffer = attached.lock().unwrap().clone().expect("a buffer attached");
                    let (width, height) = buffer.data::<(i32, i32)>().copied().unwrap_or_default();
                    let alive = buffer.is_alive();
                    state
                        .seen
                        .lock()
                        .unwrap()
                        .captures
                        .push((width, height, alive));
                }
                ext_image_copy_capture_frame_v1::Request::Destroy
                    if state.frame.as_ref() == Some(frame) =>
                {
                    state.frame = None;
                }
                _ => {}
            }
        }
    }
}

/// The client: the screencopy code under test, with the globals it needs.
#[derive(Default)]
struct Client {
    sc: Option<ScreencopyState>,
    shm: Option<WlShm>,
    output: Option<WlOutput>,
    output_sources: Option<ExtOutputImageCaptureSourceManagerV1>,
    events: Vec<ScreencopyEvent>,
}

impl ScreencopyHandler for Client {
    fn screencopy_event(&mut self, event: ScreencopyEvent) {
        self.events.push(event);
    }
    fn screencopy_state(&self) -> &ScreencopyState {
        self.sc.as_ref().unwrap()
    }
    fn screencopy_state_mut(&mut self) -> &mut ScreencopyState {
        self.sc.as_mut().unwrap()
    }
    fn get_shm(&self) -> Option<&wl_shm::WlShm> {
        self.shm.as_ref()
    }
    fn get_ext_toplevel_handle(
        &self,
        _: u32,
    ) -> Option<
        &wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
    >{
        None
    }
    #[cfg(feature = "workspaces")]
    fn get_ext_workspace_handle(
        &self,
        _: u32,
    ) -> Option<&wayland_protocols::ext::workspace::v1::client::ext_workspace_handle_v1::ExtWorkspaceHandleV1>
    {
        None
    }
}

impl Dispatch<WlRegistry, ()> for Client {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name, interface, ..
        } = event
        else {
            return;
        };
        let sc = state.sc.as_mut().unwrap();
        match interface.as_str() {
            "wl_shm" => state.shm = Some(registry.bind(name, 1, qh, ())),
            "wl_output" => state.output = Some(registry.bind(name, 1, qh, ())),
            "ext_output_image_capture_source_manager_v1" => {
                state.output_sources = Some(registry.bind(name, 1, qh, ()));
            }
            "ext_image_copy_capture_manager_v1" => {
                sc.capture_manager = Some(registry.bind(name, 1, qh, CaptureManagerData));
            }
            _ => {}
        }
    }
}

macro_rules! ignore_events {
    ($($interface:ty),*) => {$(
        impl Dispatch<$interface, ()> for Client {
            fn event(
                _: &mut Self,
                _: &$interface,
                _: <$interface as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}
ignore_events!(WlShm, WlOutput, ExtOutputImageCaptureSourceManagerV1);

delegate_dispatch!(Client: [ExtImageCopyCaptureManagerV1: CaptureManagerData] => ());
delegate_dispatch!(Client: [ExtImageCaptureSourceV1: ImageCaptureSourceData] => ());
delegate_dispatch!(Client: [ExtImageCopyCaptureSessionV1: CaptureSessionData] => ());
delegate_dispatch!(Client: [ExtImageCopyCaptureFrameV1: CaptureFrameData] => ());
delegate_dispatch!(Client: [WlBuffer: BufferData] => ());
delegate_dispatch!(Client: [WlShmPool: ShmPoolData] => ());

const ID: u32 = 7;

/// Run the fake compositor on its own thread; it stops when the client hangs up.
fn serve(socket: UnixStream, seen: Arc<Mutex<Seen>>) -> Sender<Resize> {
    let (tx, rx) = mpsc::channel::<Resize>();
    std::thread::spawn(move || {
        let mut display = wayland_server::Display::<compositor::Compositor>::new().unwrap();
        let dh = display.handle();
        dh.create_global::<compositor::Compositor, wayland_server::protocol::wl_shm::WlShm, ()>(
            1,
            (),
        );
        dh.create_global::<compositor::Compositor, wayland_server::protocol::wl_output::WlOutput, ()>(1, ());
        dh.create_global::<compositor::Compositor, wayland_protocols::ext::image_capture_source::v1::server::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1, ()>(1, ());
        dh.create_global::<compositor::Compositor, wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1, ()>(1, ());
        let gone = Arc::new(compositor::Gone::default());
        display
            .handle()
            .insert_client(socket, gone.clone())
            .unwrap();
        let mut state = compositor::Compositor {
            seen,
            size: (100, 50),
            session: None,
            frame: None,
        };
        loop {
            while let Ok(Resize(width, height, done)) = rx.try_recv() {
                state.resize(width, height);
                let _ = done.send(());
            }
            let _ = display.dispatch_clients(&mut state);
            let _ = display.flush_clients();
            if gone.0.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    tx
}

fn roundtrips(queue: &mut EventQueue<Client>, client: &mut Client) -> Result<(), String> {
    for _ in 0..3 {
        queue.roundtrip(client).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[test]
fn a_resize_while_a_frame_is_out_asks_again_at_the_new_size() {
    let (client_socket, server_socket) = UnixStream::pair().unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let compositor = serve(server_socket, seen.clone());

    let conn = Connection::from_socket(client_socket).unwrap();
    let mut queue = conn.new_event_queue::<Client>();
    let qh = queue.handle();
    let mut client = Client {
        sc: Some(ScreencopyState::new()),
        ..Client::default()
    };
    let _registry = conn.display().get_registry(&qh, ());
    roundtrips(&mut queue, &mut client).unwrap();

    let source = client.output_sources.as_ref().unwrap().create_source(
        client.output.as_ref().unwrap(),
        &qh,
        ImageCaptureSourceData,
    );
    let sc = client.sc.as_mut().unwrap();
    let session = sc.capture_manager.as_ref().unwrap().create_session(
        &source,
        ext_image_copy_capture_manager_v1::Options::empty(),
        &qh,
        CaptureSessionData { toplevel_id: ID },
    );
    source.destroy();
    sc.sessions.insert(ID, session);
    sc.constraints.insert(
        ID,
        SessionConstraints {
            width: 0,
            height: 0,
            shm_format: None,
        },
    );
    roundtrips(&mut queue, &mut client).unwrap();
    assert_eq!(seen.lock().unwrap().captures, [(100, 50, true)]);

    let (done, resized) = mpsc::channel();
    compositor.send(Resize(200, 80, done)).unwrap();
    resized.recv().unwrap();
    let result = roundtrips(&mut queue, &mut client);

    let seen = seen.lock().unwrap();
    assert!(
        !seen.duplicate_frame,
        "a second frame was asked for while the first was out: {result:?}"
    );
    result.unwrap();
    assert_eq!(seen.frames_made, 2);
    assert_eq!(seen.captures, [(100, 50, true), (200, 80, true)]);
    assert!(
        client.events.is_empty(),
        "a frame asked again is no failure: {:?}",
        client.events.len()
    );
}
