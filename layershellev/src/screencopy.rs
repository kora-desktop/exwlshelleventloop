//! Screencopy support for capturing toplevel window images
//!
//! Uses the `ext-image-copy-capture v1` protocol to capture window contents
//! as SHM pixel data. Captured frames are forwarded as events which can be
//! used to create thumbnails (e.g. via `iced::widget::image::Handle::from_rgba()`).
//!
//! Requires the `screencopy` feature and the `foreign-toplevel` feature
//! (for `ext_foreign_toplevel_handle_v1` handles).

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::AsFd;
use std::time::Instant;

use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_shm;
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
};
#[cfg(feature = "workspaces")]
use cosmic_protocols::image_capture_source::v1::client::zcosmic_workspace_image_capture_source_manager_v1::ZcosmicWorkspaceImageCaptureSourceManagerV1;
#[cfg(feature = "workspaces")]
use crate::kora_image_capture_size::kora_image_capture_size_manager_v1::KoraImageCaptureSizeManagerV1;
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
    ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1},
    ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
};

/// A captured frame from a toplevel window
#[derive(Debug, Clone)]
pub struct CapturedFrame {
    /// The ext toplevel handle protocol ID this frame was captured from
    pub toplevel_id: u32,
    /// Width of the captured image in pixels
    pub width: u32,
    /// Height of the captured image in pixels
    pub height: u32,
    /// Raw RGBA pixel data (R, G, B, A order, 4 bytes per pixel)
    pub rgba: Vec<u8>,
}

/// Screencopy events forwarded to the application
#[derive(Debug, Clone)]
pub enum ScreencopyEvent {
    /// A frame was successfully captured
    Ready(CapturedFrame),
    /// A capture session failed
    Failed { toplevel_id: u32, reason: String },
}

/// Actions the application can request for screencopy
#[derive(Debug, Clone)]
pub enum ScreencopyAction {
    /// Capture a single frame from the toplevel with the given ext handle ID
    Capture(u32),
    /// Capture a desktop by its `ext_workspace_handle_v1` id; the frame comes
    /// back with that id in `toplevel_id`.
    #[cfg(feature = "workspaces")]
    CaptureWorkspace(u32),
    /// Start continuous capture for all active sessions.
    /// Frames auto-recapture at the wayland level without round-tripping through iced.
    /// The target dimensions are used for server-side downscaling so only small
    /// thumbnail data (≈500KB) flows through the event channel instead of
    /// full-resolution frames (14+ MB).
    StartContinuous {
        target_width: u32,
        target_height: u32,
    },
    /// Stop continuous capture. No more auto-recapture after current in-flight frames.
    StopContinuous,
    /// The size desktop previews are asked for from now on: the compositor
    /// draws them to fit it, so a frame costs a preview's worth. Zero clears.
    #[cfg(feature = "workspaces")]
    SetWorkspacePreviewSize { width: u32, height: u32 },
    /// Keep a desktop's preview live: each frame asks for the next as it
    /// lands, and the compositor answers only once the desktop changed.
    #[cfg(feature = "workspaces")]
    WatchWorkspace(u32),
    /// Let every desktop preview go, sessions included, so the compositor
    /// stops attending to them.
    #[cfg(feature = "workspaces")]
    UnwatchWorkspaces,
    /// The size window previews are asked for from now on, drawn to fit by
    /// the compositor as desktop previews are. Zero clears.
    #[cfg(feature = "workspaces")]
    SetToplevelPreviewSize { width: u32, height: u32 },
    /// Keep a window's preview live: each frame asks for the next as it
    /// lands, and the compositor answers once the window changed.
    #[cfg(feature = "workspaces")]
    WatchToplevel(u32),
    /// Let every live window preview go, sessions included.
    #[cfg(feature = "workspaces")]
    UnwatchToplevels,
}

/// Unchanged answers in a row before a live desktop is let go: a compositor
/// that answers an unchanged desktop at once instead of holding the frame
/// would otherwise be asked again without pause.
#[cfg(feature = "workspaces")]
const UNCHANGED_ANSWERS_TOLERATED: u8 = 3;

/// Minimum interval between captures per toplevel (~30fps)
const MIN_CAPTURE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);

// ============================================================================
// Internal state
// ============================================================================

/// Per-session constraints collected from session events
#[derive(Debug, Clone)]
pub(crate) struct SessionConstraints {
    pub width: u32,
    pub height: u32,
    pub shm_format: Option<wl_shm::Format>,
}

impl SessionConstraints {
    fn matches(&self, width: u32, height: u32, shm_format: wl_shm::Format) -> bool {
        self.width == width && self.height == height && self.shm_format == Some(shm_format)
    }
}

/// One SHM-backed buffer in the double-buffer swapchain
pub(crate) struct ShmBuffer {
    pub file: std::fs::File,
    pub wl_buffer: WlBuffer,
    pub width: u32,
    pub height: u32,
    pub shm_format: wl_shm::Format,
    /// Whether anything was ever captured into it: until then its whole area
    /// is stale and told to the compositor as damage.
    pub captured: bool,
}

impl std::fmt::Debug for ShmBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShmBuffer")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("shm_format", &self.shm_format)
            .finish()
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.wl_buffer.destroy();
    }
}

/// Double-buffer swapchain for a toplevel capture session
#[derive(Debug)]
pub(crate) struct BufferSwapchain {
    pub buffers: [ShmBuffer; 2],
    /// Index of the back buffer (being captured into)
    pub back: usize,
    /// Whether the frame in flight was told of any damage: none means the
    /// compositor found nothing new to draw.
    pub damaged: bool,
}

impl BufferSwapchain {
    /// Swap: current back becomes front, current front becomes back
    pub fn swap(&mut self) {
        self.back = 1 - self.back;
    }
}

/// Internal state for screencopy protocol objects stored in WindowState
#[derive(Debug)]
pub(crate) struct ScreencopyState {
    /// ext_foreign_toplevel_image_capture_source_manager_v1 global
    pub source_manager: Option<ExtForeignToplevelImageCaptureSourceManagerV1>,
    /// zcosmic_workspace_image_capture_source_manager_v1 global, for desktops.
    #[cfg(feature = "workspaces")]
    pub workspace_source_manager: Option<ZcosmicWorkspaceImageCaptureSourceManagerV1>,
    /// ext_image_copy_capture_manager_v1 global
    pub capture_manager: Option<ExtImageCopyCaptureManagerV1>,
    /// Active capture sessions keyed by toplevel ID
    pub sessions: HashMap<u32, ExtImageCopyCaptureSessionV1>,
    /// Per-session constraints (updated by session events, consumed on done)
    pub constraints: HashMap<u32, SessionConstraints>,
    /// Double-buffer swapchains keyed by toplevel ID
    pub swapchains: HashMap<u32, BufferSwapchain>,
    /// Each session's frame, from its request until it is ready or failed.
    /// The protocol allows one at a time, and its buffers stay until it answers.
    pub frames: HashMap<u32, ExtImageCopyCaptureFrameV1>,
    /// Whether continuous capture is active (auto-recapture on Ready)
    pub continuous: bool,
    /// Target thumbnail dimensions for downscaling (set by StartContinuous)
    pub target_size: Option<(u32, u32)>,
    /// Last capture timestamp per toplevel (for throttling)
    pub last_capture: HashMap<u32, Instant>,
    /// kora_image_capture_size_manager_v1 global, for previews drawn small.
    #[cfg(feature = "workspaces")]
    pub size_manager: Option<KoraImageCaptureSizeManagerV1>,
    /// The size desktop previews are asked for; sessions made after get it.
    #[cfg(feature = "workspaces")]
    pub workspace_preview_size: Option<(u32, u32)>,
    /// Every desktop session, with the preview size it was made for.
    #[cfg(feature = "workspaces")]
    pub workspace_sizes: HashMap<u32, Option<(u32, u32)>>,
    /// Desktops kept live: each frame asks for the next as it lands.
    #[cfg(feature = "workspaces")]
    pub live_workspaces: HashSet<u32>,
    /// Unchanged answers in a row per live desktop or window.
    #[cfg(feature = "workspaces")]
    unchanged_answers: HashMap<u32, u8>,
    /// The size window previews are asked for; sessions made after get it.
    #[cfg(feature = "workspaces")]
    pub toplevel_preview_size: Option<(u32, u32)>,
    /// Every window session, with the preview size it was made for.
    #[cfg(feature = "workspaces")]
    pub toplevel_sizes: HashMap<u32, Option<(u32, u32)>>,
    /// Windows kept live: each frame asks for the next as it lands.
    #[cfg(feature = "workspaces")]
    pub live_toplevels: HashSet<u32>,
}

impl ScreencopyState {
    pub fn new() -> Self {
        Self {
            source_manager: None,
            #[cfg(feature = "workspaces")]
            workspace_source_manager: None,
            capture_manager: None,
            sessions: HashMap::new(),
            constraints: HashMap::new(),
            swapchains: HashMap::new(),
            frames: HashMap::new(),
            continuous: false,
            target_size: None,
            last_capture: HashMap::new(),
            #[cfg(feature = "workspaces")]
            size_manager: None,
            #[cfg(feature = "workspaces")]
            workspace_preview_size: None,
            #[cfg(feature = "workspaces")]
            workspace_sizes: HashMap::new(),
            #[cfg(feature = "workspaces")]
            live_workspaces: HashSet::new(),
            #[cfg(feature = "workspaces")]
            unchanged_answers: HashMap::new(),
            #[cfg(feature = "workspaces")]
            toplevel_preview_size: None,
            #[cfg(feature = "workspaces")]
            toplevel_sizes: HashMap::new(),
            #[cfg(feature = "workspaces")]
            live_toplevels: HashSet::new(),
        }
    }

    /// Whether `id` is a desktop's session rather than a window's.
    fn is_workspace(&self, id: u32) -> bool {
        #[cfg(feature = "workspaces")]
        {
            self.workspace_sizes.contains_key(&id)
        }
        #[cfg(not(feature = "workspaces"))]
        {
            let _ = id;
            false
        }
    }

    pub fn is_available(&self) -> bool {
        self.source_manager.is_some() && self.capture_manager.is_some()
    }

    /// Drop every trace of a toplevel's capture state.
    ///
    /// Wayland recycles object IDs, so anything left keyed under a dead
    /// toplevel becomes a trap for the next window that inherits the ID.
    pub fn forget_toplevel(&mut self, toplevel_id: u32) {
        if let Some(frame) = self.frames.remove(&toplevel_id) {
            frame.destroy();
        }
        if let Some(session) = self.sessions.remove(&toplevel_id) {
            session.destroy();
        }
        self.constraints.remove(&toplevel_id);
        self.swapchains.remove(&toplevel_id);
        self.last_capture.remove(&toplevel_id);
        #[cfg(feature = "workspaces")]
        {
            self.workspace_sizes.remove(&toplevel_id);
            self.live_workspaces.remove(&toplevel_id);
            self.unchanged_answers.remove(&toplevel_id);
            self.toplevel_sizes.remove(&toplevel_id);
            self.live_toplevels.remove(&toplevel_id);
        }
    }

    /// Whether `id`'s preview is kept live.
    #[cfg(feature = "workspaces")]
    fn is_live(&self, id: u32) -> bool {
        self.live_workspaces.contains(&id) || self.live_toplevels.contains(&id)
    }

    /// The preview size `kind`'s sessions are made for now, and the one
    /// `id`'s session was made for, if it has one.
    #[cfg(feature = "workspaces")]
    fn preview_sizes(
        &self,
        id: u32,
        kind: SourceKind,
    ) -> (Option<(u32, u32)>, Option<Option<(u32, u32)>>) {
        match kind {
            SourceKind::Workspace => (
                self.workspace_preview_size,
                self.workspace_sizes.get(&id).copied(),
            ),
            SourceKind::Toplevel => (
                self.toplevel_preview_size,
                self.toplevel_sizes.get(&id).copied(),
            ),
        }
    }
}

/// Trait for handling screencopy events (implemented by WindowState)
pub(crate) trait ScreencopyHandler {
    fn screencopy_event(&mut self, event: ScreencopyEvent);
    fn screencopy_state(&self) -> &ScreencopyState;
    fn screencopy_state_mut(&mut self) -> &mut ScreencopyState;
    fn get_shm(&self) -> Option<&wl_shm::WlShm>;
    fn get_ext_toplevel_handle(
        &self,
        id: u32,
    ) -> Option<
        &wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
    >;
    #[cfg(feature = "workspaces")]
    fn get_ext_workspace_handle(
        &self,
        id: u32,
    ) -> Option<&wayland_protocols::ext::workspace::v1::client::ext_workspace_handle_v1::ExtWorkspaceHandleV1>;
}

/// What a capture is of; each kind has its own source manager and handle.
#[derive(Debug, Clone, Copy)]
enum SourceKind {
    Toplevel,
    #[cfg(feature = "workspaces")]
    Workspace,
}

/// The capture source for `id`, or the reason there is none.
fn create_source<D>(
    state: &D,
    id: u32,
    kind: SourceKind,
    qh: &QueueHandle<D>,
) -> Result<ExtImageCaptureSourceV1, String>
where
    D: ScreencopyHandler + Dispatch<ExtImageCaptureSourceV1, ImageCaptureSourceData> + 'static,
{
    let sc = state.screencopy_state();
    if sc.capture_manager.is_none() {
        return Err("Screencopy protocols not available".to_string());
    }
    match kind {
        SourceKind::Toplevel => {
            let manager = sc
                .source_manager
                .as_ref()
                .ok_or_else(|| "Screencopy protocols not available".to_string())?;
            let handle = state
                .get_ext_toplevel_handle(id)
                .ok_or_else(|| format!("No ext toplevel handle for id {id}"))?;
            Ok(manager.create_source(handle, qh, ImageCaptureSourceData))
        }
        #[cfg(feature = "workspaces")]
        SourceKind::Workspace => {
            let manager = sc
                .workspace_source_manager
                .as_ref()
                .ok_or_else(|| "Workspace capture source not available".to_string())?;
            let handle = state
                .get_ext_workspace_handle(id)
                .ok_or_else(|| format!("No ext workspace handle for id {id}"))?;
            Ok(manager.create_source(handle, qh, ImageCaptureSourceData))
        }
    }
}

// ============================================================================
// Public API
// ============================================================================

/// Start a capture for a toplevel.
/// If a session already exists, reuses it and just requests a new frame.
pub(crate) fn start_capture<D>(state: &mut D, toplevel_id: u32, qh: &QueueHandle<D>)
where
    D: ScreencopyHandler
        + Dispatch<ExtImageCaptureSourceV1, ImageCaptureSourceData>
        + Dispatch<ExtImageCopyCaptureSessionV1, CaptureSessionData>
        + Dispatch<ExtImageCopyCaptureFrameV1, CaptureFrameData>
        + Dispatch<WlBuffer, BufferData>
        + Dispatch<WlShmPool, ShmPoolData>
        + 'static,
{
    start_capture_of(state, toplevel_id, SourceKind::Toplevel, qh);
}

/// Start a capture of a desktop, by its workspace handle id.
#[cfg(feature = "workspaces")]
pub(crate) fn start_workspace_capture<D>(state: &mut D, id: u32, qh: &QueueHandle<D>)
where
    D: ScreencopyHandler
        + Dispatch<ExtImageCaptureSourceV1, ImageCaptureSourceData>
        + Dispatch<ExtImageCopyCaptureSessionV1, CaptureSessionData>
        + Dispatch<ExtImageCopyCaptureFrameV1, CaptureFrameData>
        + Dispatch<WlBuffer, BufferData>
        + Dispatch<WlShmPool, ShmPoolData>
        + 'static,
{
    start_capture_of(state, id, SourceKind::Workspace, qh);
}

/// Let every live window preview go, sessions included.
#[cfg(feature = "workspaces")]
pub(crate) fn stop_toplevel_captures(state: &mut impl ScreencopyHandler) {
    let sc = state.screencopy_state_mut();
    let ids: Vec<u32> = sc.live_toplevels.drain().collect();
    for id in ids {
        sc.forget_toplevel(id);
    }
}

/// Let every desktop go: nothing is live, and no session is left for the
/// compositor to keep a desktop's windows drawing for.
#[cfg(feature = "workspaces")]
pub(crate) fn stop_workspace_captures(state: &mut impl ScreencopyHandler) {
    let sc = state.screencopy_state_mut();
    sc.live_workspaces.clear();
    let ids: Vec<u32> = sc.workspace_sizes.keys().copied().collect();
    for id in ids {
        sc.forget_toplevel(id);
    }
}

fn start_capture_of<D>(state: &mut D, toplevel_id: u32, kind: SourceKind, qh: &QueueHandle<D>)
where
    D: ScreencopyHandler
        + Dispatch<ExtImageCaptureSourceV1, ImageCaptureSourceData>
        + Dispatch<ExtImageCopyCaptureSessionV1, CaptureSessionData>
        + Dispatch<ExtImageCopyCaptureFrameV1, CaptureFrameData>
        + Dispatch<WlBuffer, BufferData>
        + Dispatch<WlShmPool, ShmPoolData>
        + 'static,
{
    // A session made for another preview size is made afresh.
    #[cfg(feature = "workspaces")]
    {
        let sc = state.screencopy_state();
        let (wanted, made_for) = sc.preview_sizes(toplevel_id, kind);
        if made_for.is_some_and(|made_for| made_for != wanted) {
            let live = (
                sc.live_workspaces.contains(&toplevel_id),
                sc.live_toplevels.contains(&toplevel_id),
            );
            let sc = state.screencopy_state_mut();
            sc.forget_toplevel(toplevel_id);
            if live.0 {
                sc.live_workspaces.insert(toplevel_id);
            }
            if live.1 {
                sc.live_toplevels.insert(toplevel_id);
            }
        }
    }
    // If we already have a session with constraints, just capture another frame
    if state.screencopy_state().sessions.contains_key(&toplevel_id)
        && state
            .screencopy_state()
            .constraints
            .get(&toplevel_id)
            .is_some_and(|c| c.width > 0 && c.shm_format.is_some())
    {
        capture_frame(state, toplevel_id, qh);
        return;
    }
    // Check availability
    let source = match create_source(state, toplevel_id, kind, qh) {
        Ok(source) => source,
        Err(reason) => {
            log::warn!("{reason}");
            state.screencopy_event(ScreencopyEvent::Failed {
                toplevel_id,
                reason,
            });
            return;
        }
    };

    let sc = state.screencopy_state();
    let capture_manager = sc.capture_manager.as_ref().unwrap();

    // A preview is asked for at its own size, before the session learns its
    // buffer size from the source.
    #[cfg(feature = "workspaces")]
    if let (Some(manager), (Some((width, height)), _)) = (
        sc.size_manager.as_ref(),
        sc.preview_sizes(toplevel_id, kind),
    ) {
        manager.set_size(&source, width as i32, height as i32);
    }

    // Create capture session (options = 0 = don't paint cursors)
    let session = capture_manager.create_session(
        &source,
        ext_image_copy_capture_manager_v1::Options::empty(),
        qh,
        CaptureSessionData { toplevel_id },
    );

    // Source can be destroyed immediately — session holds server-side reference
    source.destroy();

    // Initialize constraints tracking
    let sc = state.screencopy_state_mut();
    #[cfg(feature = "workspaces")]
    match kind {
        SourceKind::Workspace => {
            sc.workspace_sizes
                .insert(toplevel_id, sc.workspace_preview_size);
        }
        SourceKind::Toplevel => {
            sc.toplevel_sizes
                .insert(toplevel_id, sc.toplevel_preview_size);
        }
    }
    sc.sessions.insert(toplevel_id, session);
    sc.constraints.insert(
        toplevel_id,
        SessionConstraints {
            width: 0,
            height: 0,
            shm_format: None,
        },
    );

    log::debug!("Started screencopy capture for toplevel id={}", toplevel_id);
}

// ============================================================================
// Pixel format conversion
// ============================================================================

/// Convert SHM buffer pixels to RGBA order.
///
/// WL_SHM format names describe the pixel as a 32-bit integer in native byte
/// order. On little-endian (x86), the memory byte layout is reversed:
///   Argb8888 → u32 0xAARRGGBB → memory bytes [B, G, R, A]
///   Xrgb8888 → u32 0x__RRGGBB → memory bytes [B, G, R, X]
///   Abgr8888 → u32 0xAABBGGRR → memory bytes [R, G, B, A]  (already RGBA!)
///   Xbgr8888 → u32 0x__BBGGRR → memory bytes [R, G, B, X]
fn convert_to_rgba(data: &mut [u8], format: wl_shm::Format) {
    match format {
        // Memory bytes: [R, G, B, A] — already RGBA, nothing to do
        wl_shm::Format::Abgr8888 => {}
        // Memory bytes: [B, G, R, A] → need [R, G, B, A]
        wl_shm::Format::Argb8888 => {
            for px in data.chunks_exact_mut(4) {
                px.swap(0, 2); // swap B and R
            }
        }
        // Memory bytes: [B, G, R, X] → need [R, G, B, 255]
        wl_shm::Format::Xrgb8888 => {
            for px in data.chunks_exact_mut(4) {
                px.swap(0, 2); // swap B and R
                px[3] = 255;
            }
        }
        // Memory bytes: [R, G, B, X] → need [R, G, B, 255]
        wl_shm::Format::Xbgr8888 => {
            for px in data.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }
        _ => {
            log::warn!("Unsupported SHM format {:?}, leaving as-is", format);
        }
    }
}

/// Create a double-buffer swapchain for a toplevel session
fn create_swapchain<D>(state: &mut D, toplevel_id: u32, qh: &QueueHandle<D>)
where
    D: ScreencopyHandler
        + Dispatch<WlBuffer, BufferData>
        + Dispatch<WlShmPool, ShmPoolData>
        + 'static,
{
    let sc = state.screencopy_state();
    let Some(constraints) = sc.constraints.get(&toplevel_id) else {
        return;
    };
    let width = constraints.width;
    let height = constraints.height;
    let Some(shm_format) = constraints.shm_format else {
        return;
    };

    let Some(shm) = state.get_shm() else {
        log::warn!("No wl_shm available for screencopy");
        return;
    };
    let shm = shm.clone();

    let buf_size = (width as i32) * (height as i32) * 4;

    let make_buffer = || -> Option<ShmBuffer> {
        let file = tempfile::tempfile().ok()?;
        file.set_len(buf_size as u64).ok()?;
        let pool = shm.create_pool(file.as_fd(), buf_size, qh, ShmPoolData);
        let wl_buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            (width as i32) * 4,
            shm_format,
            qh,
            BufferData,
        );
        pool.destroy();
        Some(ShmBuffer {
            file,
            wl_buffer,
            width,
            height,
            shm_format,
            captured: false,
        })
    };

    let Some(buf0) = make_buffer() else {
        log::error!("Failed to allocate screencopy buffer 0");
        return;
    };
    let Some(buf1) = make_buffer() else {
        log::error!("Failed to allocate screencopy buffer 1");
        return;
    };

    state.screencopy_state_mut().swapchains.insert(
        toplevel_id,
        BufferSwapchain {
            buffers: [buf0, buf1],
            back: 0,
            damaged: false,
        },
    );
}

/// Whether the allocated buffers no longer match the session's constraints.
fn swapchain_is_stale(state: &impl ScreencopyHandler, toplevel_id: u32) -> bool {
    let sc = state.screencopy_state();
    let (Some(swap), Some(constraints)) = (
        sc.swapchains.get(&toplevel_id),
        sc.constraints.get(&toplevel_id),
    ) else {
        return false;
    };
    let buffer = &swap.buffers[0];
    !constraints.matches(buffer.width, buffer.height, buffer.shm_format)
}

/// Start capturing into the back buffer of the swapchain, first making the
/// buffers afresh when the session's constraints changed. Nothing is asked
/// while the session's frame is out: a second one is a protocol error.
fn capture_frame<D>(state: &mut D, toplevel_id: u32, qh: &QueueHandle<D>)
where
    D: ScreencopyHandler
        + Dispatch<ExtImageCopyCaptureFrameV1, CaptureFrameData>
        + Dispatch<WlBuffer, BufferData>
        + Dispatch<WlShmPool, ShmPoolData>
        + 'static,
{
    let sc = state.screencopy_state();
    if sc.frames.contains_key(&toplevel_id) || !sc.sessions.contains_key(&toplevel_id) {
        return;
    }
    if swapchain_is_stale(state, toplevel_id) {
        state.screencopy_state_mut().swapchains.remove(&toplevel_id);
    }
    if !state
        .screencopy_state()
        .swapchains
        .contains_key(&toplevel_id)
    {
        create_swapchain(state, toplevel_id, qh);
    }

    let sc = state.screencopy_state_mut();
    let (Some(session), Some(swap)) = (
        sc.sessions.get(&toplevel_id),
        sc.swapchains.get_mut(&toplevel_id),
    ) else {
        return;
    };
    let frame = session.create_frame(qh, CaptureFrameData { toplevel_id });

    // Attach back buffer. Only a buffer never drawn into is all stale; after
    // that the compositor knows what changed, and draws and copies just that.
    let back = &mut swap.buffers[swap.back];
    frame.attach_buffer(&back.wl_buffer);
    if !back.captured {
        frame.damage_buffer(0, 0, back.width as i32, back.height as i32);
        back.captured = true;
    }
    frame.capture();
    swap.damaged = false;
    sc.frames.insert(toplevel_id, frame);
}

/// Let a frame that answered go, so the session may ask for the next.
fn release_frame(
    state: &mut impl ScreencopyHandler,
    toplevel_id: u32,
    frame: &ExtImageCopyCaptureFrameV1,
) {
    let frames = &mut state.screencopy_state_mut().frames;
    if frames.get(&toplevel_id) == Some(frame) {
        frames.remove(&toplevel_id);
    }
    frame.destroy();
}

/// Read pixels from the back buffer (just captured), swap, and emit the event.
/// If a target_size is set, downscales and converts format in a single pass
/// so only small thumbnail data flows through the event channel.
fn read_frame_pixels(state: &mut impl ScreencopyHandler, toplevel_id: u32) {
    let sc = state.screencopy_state_mut();
    let Some(swap) = sc.swapchains.get_mut(&toplevel_id) else {
        return;
    };

    let back = &mut swap.buffers[swap.back];
    let src_w = back.width;
    let src_h = back.height;
    let shm_format = back.shm_format;

    let byte_count = (src_w as usize) * (src_h as usize) * 4;
    let mut raw = vec![0u8; byte_count];

    if let Err(e) = back.file.seek(SeekFrom::Start(0)) {
        log::error!("Failed to seek screencopy buffer: {}", e);
        return;
    }
    if let Err(e) = back.file.read_exact(&mut raw) {
        log::error!("Failed to read screencopy buffer: {}", e);
        return;
    }

    // Swap buffers — the just-read back becomes front, old front becomes back
    swap.swap();

    let target_size = sc.target_size;

    // Downscale + convert in one pass if a target size is set
    let (rgba, out_w, out_h) = if let Some((tw, th)) = target_size {
        downscale_and_convert(&raw, src_w, src_h, tw, th, shm_format)
    } else {
        convert_to_rgba(&mut raw, shm_format);
        (raw, src_w, src_h)
    };

    state.screencopy_event(ScreencopyEvent::Ready(CapturedFrame {
        toplevel_id,
        width: out_w,
        height: out_h,
        rgba,
    }));
}

/// Downscale source pixels to fit within target dimensions and convert from
/// SHM format to RGBA in a single pass. Uses nearest-neighbor sampling for
/// speed (the result is displayed at thumbnail size so quality loss is minimal).
fn downscale_and_convert(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    target_w: u32,
    target_h: u32,
    format: wl_shm::Format,
) -> (Vec<u8>, u32, u32) {
    if src_w <= target_w && src_h <= target_h {
        let mut data = src.to_vec();
        convert_to_rgba(&mut data, format);
        return (data, src_w, src_h);
    }

    // Maintain aspect ratio
    let scale = (target_w as f32 / src_w as f32).min(target_h as f32 / src_h as f32);
    let dst_w = ((src_w as f32 * scale).round() as u32).max(1);
    let dst_h = ((src_h as f32 * scale).round() as u32).max(1);

    let src_stride = src_w as usize * 4;
    let mut dst = vec![0u8; (dst_w * dst_h * 4) as usize];

    // Determine byte-level swizzle for the SHM format → RGBA conversion.
    // On LE: Argb8888 memory = [B,G,R,A], Xrgb8888 = [B,G,R,X], etc.
    let (ri, gi, bi, ai, force_alpha) = match format {
        wl_shm::Format::Abgr8888 => (0, 1, 2, 3, false), // already RGBA
        wl_shm::Format::Argb8888 => (2, 1, 0, 3, false), // BGRA→RGBA
        wl_shm::Format::Xrgb8888 => (2, 1, 0, 3, true),  // BGRX→RGB+255
        wl_shm::Format::Xbgr8888 => (0, 1, 2, 3, true),  // RGBX→RGB+255
        _ => (0, 1, 2, 3, false),
    };

    // Nearest-neighbor sampling
    for dy in 0..dst_h {
        let sy = ((dy as f32 + 0.5) / scale) as u32;
        let sy = sy.min(src_h - 1);
        let src_row = sy as usize * src_stride;

        for dx in 0..dst_w {
            let sx = ((dx as f32 + 0.5) / scale) as u32;
            let sx = sx.min(src_w - 1);
            let si = src_row + sx as usize * 4;
            let di = (dy * dst_w + dx) as usize * 4;

            dst[di] = src[si + ri];
            dst[di + 1] = src[si + gi];
            dst[di + 2] = src[si + bi];
            dst[di + 3] = if force_alpha { 255 } else { src[si + ai] };
        }
    }

    (dst, dst_w, dst_h)
}

// ============================================================================
// User data types for Dispatch
// ============================================================================

#[derive(Debug, Clone, Default)]
pub(crate) struct CaptureManagerData;

#[derive(Debug, Clone, Default)]
pub(crate) struct CaptureSourceManagerData;

#[derive(Debug, Clone, Default)]
pub(crate) struct ImageCaptureSourceData;

#[derive(Debug)]
pub(crate) struct CaptureSessionData {
    pub toplevel_id: u32,
}

#[derive(Debug)]
pub(crate) struct CaptureFrameData {
    pub toplevel_id: u32,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct BufferData;

#[derive(Debug, Clone, Default)]
pub(crate) struct ShmPoolData;

// ============================================================================
// Dispatch implementations
// ============================================================================

/// ext_image_copy_capture_manager_v1 — global, no events
impl<D> Dispatch<ExtImageCopyCaptureManagerV1, CaptureManagerData, D> for ()
where
    D: Dispatch<ExtImageCopyCaptureManagerV1, CaptureManagerData> + 'static,
{
    fn event(
        _state: &mut D,
        _proxy: &ExtImageCopyCaptureManagerV1,
        _event: <ExtImageCopyCaptureManagerV1 as Proxy>::Event,
        _data: &CaptureManagerData,
        _conn: &Connection,
        _qh: &QueueHandle<D>,
    ) {
    }
}

/// ext_foreign_toplevel_image_capture_source_manager_v1 — global, no events
impl<D> Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, CaptureSourceManagerData, D> for ()
where
    D: Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, CaptureSourceManagerData> + 'static,
{
    fn event(
        _state: &mut D,
        _proxy: &ExtForeignToplevelImageCaptureSourceManagerV1,
        _event: <ExtForeignToplevelImageCaptureSourceManagerV1 as Proxy>::Event,
        _data: &CaptureSourceManagerData,
        _conn: &Connection,
        _qh: &QueueHandle<D>,
    ) {
    }
}

/// ext_image_capture_source_v1 — opaque, no events
impl<D> Dispatch<ExtImageCaptureSourceV1, ImageCaptureSourceData, D> for ()
where
    D: Dispatch<ExtImageCaptureSourceV1, ImageCaptureSourceData> + 'static,
{
    fn event(
        _state: &mut D,
        _proxy: &ExtImageCaptureSourceV1,
        _event: <ExtImageCaptureSourceV1 as Proxy>::Event,
        _data: &ImageCaptureSourceData,
        _conn: &Connection,
        _qh: &QueueHandle<D>,
    ) {
    }
}

/// ext_image_copy_capture_session_v1 — receives constraints then done
impl<D> Dispatch<ExtImageCopyCaptureSessionV1, CaptureSessionData, D> for ()
where
    D: ScreencopyHandler
        + Dispatch<ExtImageCopyCaptureSessionV1, CaptureSessionData>
        + Dispatch<ExtImageCopyCaptureFrameV1, CaptureFrameData>
        + Dispatch<WlBuffer, BufferData>
        + Dispatch<WlShmPool, ShmPoolData>
        + 'static,
{
    fn event(
        state: &mut D,
        proxy: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        data: &CaptureSessionData,
        _conn: &Connection,
        qh: &QueueHandle<D>,
    ) {
        let tid = data.toplevel_id;
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                log::debug!(
                    "Screencopy buffer_size: {}x{} toplevel={}",
                    width,
                    height,
                    tid
                );
                if let Some(c) = state.screencopy_state_mut().constraints.get_mut(&tid) {
                    c.width = width;
                    c.height = height;
                }
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat { format } => {
                if let WEnum::Value(f) = format {
                    log::debug!("Screencopy shm_format: {:?} toplevel={}", f, tid);
                    if let Some(c) = state.screencopy_state_mut().constraints.get_mut(&tid) {
                        // Prefer ABGR/ARGB; take the first format offered
                        if c.shm_format.is_none() {
                            c.shm_format = Some(f);
                        }
                    }
                }
            }
            ext_image_copy_capture_session_v1::Event::Done => {
                log::debug!("Screencopy constraints done toplevel={}", tid);
                // Constraints change while the session is live when the window
                // resizes. A frame still out keeps its buffers until it fails
                // or lands; the next one is asked for at the new size.
                capture_frame(state, tid, qh);
            }
            ext_image_copy_capture_session_v1::Event::Stopped => {
                log::debug!("Screencopy session stopped toplevel={}", tid);
                if let Some(frame) = state.screencopy_state_mut().frames.remove(&tid) {
                    frame.destroy();
                }
                state.screencopy_state_mut().sessions.remove(&tid);
                state.screencopy_state_mut().constraints.remove(&tid);
                state.screencopy_state_mut().swapchains.remove(&tid);
                proxy.destroy();
            }
            _ => {}
        }
    }
}

/// ext_image_copy_capture_frame_v1 — ready / failed
impl<D> Dispatch<ExtImageCopyCaptureFrameV1, CaptureFrameData, D> for ()
where
    D: ScreencopyHandler
        + Dispatch<ExtImageCopyCaptureFrameV1, CaptureFrameData>
        + Dispatch<WlBuffer, BufferData>
        + Dispatch<WlShmPool, ShmPoolData>
        + 'static,
{
    fn event(
        state: &mut D,
        proxy: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        data: &CaptureFrameData,
        _conn: &Connection,
        qh: &QueueHandle<D>,
    ) {
        let tid = data.toplevel_id;
        match event {
            ext_image_copy_capture_frame_v1::Event::Damage { .. } => {
                if let Some(swap) = state.screencopy_state_mut().swapchains.get_mut(&tid) {
                    swap.damaged = true;
                }
            }
            ext_image_copy_capture_frame_v1::Event::Ready => {
                log::debug!("Screencopy frame ready toplevel={}", tid);
                release_frame(state, tid, proxy);
                let sc = state.screencopy_state();
                let changed = sc.swapchains.get(&tid).is_some_and(|swap| swap.damaged);
                // A desktop answered unchanged has nothing new to read.
                if changed || !sc.is_workspace(tid) {
                    read_frame_pixels(state, tid);
                }
                #[cfg(feature = "workspaces")]
                if state.screencopy_state().is_live(tid) {
                    let sc = state.screencopy_state_mut();
                    let unchanged = sc.unchanged_answers.entry(tid).or_default();
                    *unchanged = if changed { 0 } else { *unchanged + 1 };
                    if *unchanged >= UNCHANGED_ANSWERS_TOLERATED {
                        log::warn!(
                            "Preview {tid} answered unchanged {unchanged} times: the compositor does not hold captures, preview left as is"
                        );
                        sc.live_workspaces.remove(&tid);
                        sc.live_toplevels.remove(&tid);
                    } else {
                        capture_frame(state, tid, qh);
                    }
                    return;
                }
                // Auto-recapture with throttling (~30fps per toplevel).
                // Without throttling, continuous capture at max speed floods
                // the event loop and blocks keyboard/render processing.
                if state.screencopy_state().continuous {
                    let now = Instant::now();
                    let should_capture = state
                        .screencopy_state()
                        .last_capture
                        .get(&tid)
                        .map_or(true, |last| {
                            now.duration_since(*last) >= MIN_CAPTURE_INTERVAL
                        });
                    if should_capture {
                        state.screencopy_state_mut().last_capture.insert(tid, now);
                        capture_frame(state, tid, qh);
                    }
                }
            }
            ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                let reason_str = match reason {
                    WEnum::Value(
                        ext_image_copy_capture_frame_v1::FailureReason::BufferConstraints,
                    ) => "buffer constraints changed".to_string(),
                    WEnum::Value(ext_image_copy_capture_frame_v1::FailureReason::Stopped) => {
                        "session stopped".to_string()
                    }
                    WEnum::Value(ext_image_copy_capture_frame_v1::FailureReason::Unknown) => {
                        "unknown".to_string()
                    }
                    WEnum::Unknown(v) => format!("unknown reason ({v})"),
                    _ => "unrecognized".to_string(),
                };
                log::warn!("Screencopy frame failed toplevel={}: {}", tid, reason_str);
                // A frame failed for buffers of the old size is asked again at
                // the new one; only constraints that did change are worth it.
                let retry = matches!(
                    reason,
                    WEnum::Value(ext_image_copy_capture_frame_v1::FailureReason::BufferConstraints)
                ) && swapchain_is_stale(state, tid);
                release_frame(state, tid, proxy);
                if retry {
                    capture_frame(state, tid, qh);
                }
                if !state.screencopy_state().frames.contains_key(&tid) {
                    state.screencopy_event(ScreencopyEvent::Failed {
                        toplevel_id: tid,
                        reason: reason_str,
                    });
                }
            }
            _ => {}
        }
    }
}

/// wl_buffer — release event (buffer can be reused)
impl<D> Dispatch<WlBuffer, BufferData, D> for ()
where
    D: Dispatch<WlBuffer, BufferData> + 'static,
{
    fn event(
        _state: &mut D,
        _proxy: &WlBuffer,
        _event: <WlBuffer as Proxy>::Event,
        _data: &BufferData,
        _conn: &Connection,
        _qh: &QueueHandle<D>,
    ) {
    }
}

/// wl_shm_pool — no client events
impl<D> Dispatch<WlShmPool, ShmPoolData, D> for ()
where
    D: Dispatch<WlShmPool, ShmPoolData> + 'static,
{
    fn event(
        _state: &mut D,
        _proxy: &WlShmPool,
        _event: <WlShmPool as Proxy>::Event,
        _data: &ShmPoolData,
        _conn: &Connection,
        _qh: &QueueHandle<D>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constraints(
        width: u32,
        height: u32,
        shm_format: Option<wl_shm::Format>,
    ) -> SessionConstraints {
        SessionConstraints {
            width,
            height,
            shm_format,
        }
    }

    #[test]
    fn constraints_match_a_buffer_of_the_same_shape() {
        assert!(
            constraints(960, 576, Some(wl_shm::Format::Abgr8888)).matches(
                960,
                576,
                wl_shm::Format::Abgr8888
            )
        );
    }

    #[test]
    fn a_resized_window_no_longer_matches_its_buffers() {
        let c = constraints(1440, 864, Some(wl_shm::Format::Abgr8888));
        assert!(!c.matches(1440, 800, wl_shm::Format::Abgr8888));
        assert!(!c.matches(1280, 864, wl_shm::Format::Abgr8888));
    }

    #[test]
    fn a_different_format_no_longer_matches() {
        assert!(
            !constraints(960, 576, Some(wl_shm::Format::Abgr8888)).matches(
                960,
                576,
                wl_shm::Format::Xbgr8888
            )
        );
    }

    #[test]
    fn constraints_that_never_arrived_match_nothing() {
        assert!(!constraints(0, 0, None).matches(0, 0, wl_shm::Format::Abgr8888));
    }
}

#[cfg(test)]
mod resize_tests;
