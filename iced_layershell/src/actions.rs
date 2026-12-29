use crate::reexport::{Anchor, KeyboardInteractivity, Layer, WlRegion};
use iced_core::window::Id as IcedId;
use layershellev::{NewInputPanelSettings, NewLayerShellSettings, NewXdgWindowSettings};

// Re-export ToplevelAction for consumers
#[cfg(feature = "foreign-toplevel")]
pub use layershellev::foreign_toplevel::ToplevelAction;

// Stub type when feature is disabled (uninhabited — cannot be constructed)
#[cfg(not(feature = "foreign-toplevel"))]
#[derive(Debug, Clone)]
pub enum ToplevelAction {}

// Re-export ScreencopyAction for consumers
#[cfg(feature = "screencopy")]
pub use layershellev::screencopy::ScreencopyAction;

// Stub type when feature is disabled (uninhabited — cannot be constructed)
#[cfg(not(feature = "screencopy"))]
#[derive(Debug, Clone)]
pub enum ScreencopyAction {}

// Re-export WorkspaceAction for consumers
#[cfg(feature = "workspaces")]
pub use layershellev::ext_workspace::WorkspaceAction;

// Stub type when feature is disabled (uninhabited — cannot be constructed)
#[cfg(not(feature = "workspaces"))]
#[derive(Debug, Clone)]
pub enum WorkspaceAction {}

use std::sync::Arc;

#[derive(Debug, PartialEq, Eq, Clone, Default)]
pub struct IcedXdgWindowSettings {
    pub maximized: bool,
    /// Open fullscreen on the output the compositor picks; see `NewXdgWindowSettings`.
    pub fullscreen: bool,
    pub size: Option<(u32, u32)>,
    /// xdg-shell app_id — used by compositors for the SSD titlebar icon, taskbar
    /// grouping, and `.desktop` matching. `None` leaves it unset.
    pub app_id: Option<String>,
    /// The largest size the window asks for, in logical px; see `NewXdgWindowSettings`.
    pub max_size: Option<(u32, u32)>,
    /// The activation token the app was started with; see `NewXdgWindowSettings`.
    pub activation_token: Option<String>,
}

impl From<IcedXdgWindowSettings> for NewXdgWindowSettings {
    fn from(val: IcedXdgWindowSettings) -> Self {
        NewXdgWindowSettings {
            maximized: val.maximized,
            fullscreen: val.fullscreen,
            title: None,
            size: val.size,
            app_id: val.app_id,
            max_size: val.max_size,
            activation_token: val.activation_token,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct IcedNewPopupSettings {
    pub size: (u32, u32),
    pub position: (i32, i32),
    /// Request shadow effect for this popup (requires compositor support for layer_shadow_manager_v1)
    pub shadow: bool,
    /// Corner radius in pixels [top_left, top_right, bottom_right, bottom_left]
    /// (requires compositor support for layer_corner_radius_manager_v1)
    pub corner_radius: Option<[u32; 4]>,
    /// Auto-size the popup to fit content after first layout.
    pub auto_size: bool,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum MenuDirection {
    Up,
    Down,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct IcedNewMenuSettings {
    pub size: (u32, u32),
    pub direction: MenuDirection,
}

type Callback = Arc<dyn Fn(&WlRegion) + Send + Sync>;

// Callback wrapper around dyn Fn(&WlRegion)
#[derive(Clone)]
pub struct ActionCallback(pub Callback);

impl std::fmt::Debug for ActionCallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "callback function")
    }
}

impl ActionCallback {
    pub fn new<F>(callback: F) -> Self
    where
        F: Fn(&WlRegion) + Send + Sync + 'static,
    {
        ActionCallback(Arc::new(callback))
    }
}

/// A new picture for the drag in flight: pre-multiplied ARGB (`Argb8888`,
/// little-endian) pixels at a buffer scale, as `Shell::start_dnd_with_icon` takes.
#[derive(Clone)]
pub struct DragIcon {
    pub width: u32,
    pub height: u32,
    pub scale: i32,
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for DragIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragIcon")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("scale", &self.scale)
            .finish_non_exhaustive()
    }
}

/// NOTE: DO NOT USE THIS ENUM DIERCTLY
/// use macro to_layer_message
#[derive(Debug, Clone)]
pub enum LayershellCustomAction {
    AnchorChange(Anchor),
    LayerChange(Layer),
    AnchorSizeChange(Anchor, (u32, u32)),
    MarginChange((i32, i32, i32, i32)),
    SizeChange((u32, u32)),
    CornerRadiusChange(Option<[u32; 4]>),
    TransitionChange(layershellev::LayerTransition),
    /// Ask the compositor to give this surface keyboard focus.
    ///
    /// Widget-level focus (`operation::focus`) only moves iced's own caret; a
    /// layer surface additionally needs keyboard focus from the compositor, which
    /// it otherwise only gets from a pointer click. Use this when something other
    /// than a click should start text entry — a file dropped on an input, say.
    ///
    /// One-shot and advisory: the compositor may refuse, and it is not a grab.
    RequestFocus,
    /// Ask the compositor to position the surface vertically within its output's
    /// usable (non-exclusive) area — top edge at
    /// `usable_top + round(fraction * usable_height) + offset`, clamped to at
    /// least `min_margin` below the usable top — and keep it there across
    /// relayouts (requires compositor support for
    /// `layer_surface_placement_manager_v1`). Lets a centered/anchored overlay
    /// avoid the position jump that comes from learning the usable area only
    /// after the surface is mapped.
    SetVerticalPlacement {
        fraction: f64,
        offset: i32,
        min_margin: i32,
    },
    /// Clear any compositor-side vertical placement, reverting to standard
    /// layer-shell positioning.
    UnsetVerticalPlacement,
    /// Ask the compositor to cap the surface height to
    /// `max(round(fraction * usable_height), min_height)` logical px — lets the
    /// client commit its full content height and have the compositor clamp it to
    /// a fraction of the usable area across relayouts (requires compositor support).
    SetMaxHeight {
        fraction: f64,
        min_height: i32,
    },
    /// Clear any compositor-side height cap.
    UnsetMaxHeight,
    /// Opt the surface into the compositor-drawn edge resize sash, with width
    /// bounds in logical px (`max_width == 0` means full output width). Requires
    /// compositor support for `layer_edge_resize_manager_v1`.
    SetEdgeResize {
        min_width: i32,
        max_width: i32,
    },
    /// Disable the compositor-drawn edge resize for the surface.
    UnsetEdgeResize,
    /// Enable or disable blur effect for the surface (requires compositor support).
    BlurChange(bool),
    /// Enable blur on the surface with explicit frosted-glass params, storing
    /// them so an auto-size deferred re-enable keeps them. Unlike
    /// `BlurChange(true)` — which reuses the params captured when the surface was
    /// created — this lets a popup made via `popup::show` (which captures no blur
    /// params) get blur with the requested radius/saturation/tint/border.
    SetSurfaceBlur {
        radius: Option<f32>,
        saturation: Option<f32>,
        tint: Option<f32>,
        border: Option<f32>,
    },
    /// Enable or disable shadow effect for the surface (requires compositor support).
    ShadowChange(bool),
    /// Enable or disable a keyboard-shortcuts inhibitor for the surface. While
    /// enabled, the compositor forwards all keys — including its own global
    /// shortcuts (e.g. Alt+Tab) — to this surface instead of acting on them, so an
    /// overlay like the Alt-Tab switcher receives `Tab` presses + key-repeat
    /// directly. Requires compositor support for
    /// `zwp_keyboard_shortcuts_inhibit_manager_v1`.
    KeyboardShortcutsInhibitChange(bool),
    /// Leave the surface out of screen captures and recordings while it stays
    /// on screen (`true`), or put it back in them (`false`), from the commit
    /// this makes. For a capture the app asks for from that surface, such as a
    /// screenshot button on it. Requires compositor support for
    /// `kora_capture_exclusion_manager_v1`; without it nothing changes.
    CaptureExcludedChange(bool),
    /// Enable compositor-driven auto-hide for the surface. The compositor will
    /// animate hide/show transitions based on the specified mode.
    /// `edge`: which edge to slide off (0 = bottom)
    /// `edge_zone`: hover detection zone in pixels at the screen edge
    /// `mode`: 0 = always, 1 = maximized/fullscreen, 2 = fullscreen only (protocol v2)
    AutoHideChange {
        edge: u32,
        edge_zone: u32,
        mode: u32,
    },
    /// Disable compositor-driven auto-hide for the surface.
    AutoHideUnset,
    ExclusiveZoneChange(i32),
    /// The edge the exclusive zone is taken from: one of the surface's anchors, or none
    /// (empty) to let the anchors imply it. A corner-anchored surface needs one to reserve
    /// anything. Requires layer shell version 5; without it nothing changes.
    ExclusiveEdgeChange(Anchor),
    KeyboardInteractivityChange(KeyboardInteractivity),
    VirtualKeyboardPressed {
        time: u32,
        key: u32,
    },
    // settings, info, single_tone
    NewLayerShell {
        settings: NewLayerShellSettings,
        id: IcedId,
    },
    SetInputRegion(ActionCallback),
    /// Set a specific blur region for the surface. The callback receives a `WlRegion`
    /// to which the caller adds rectangles defining where blur should be applied.
    /// To clear blur, add no rectangles.
    ///
    /// `radii` rounds each rectangle individually — `[top-left, top-right,
    /// bottom-right, bottom-left]` in logical px, in the SAME order the callback
    /// adds the rectangles — so one surface can back a pill and smaller-radius
    /// cards with correctly shaped backdrops. Empty leaves every rectangle on the
    /// surface's single corner radius, as does any rectangle past the end of the
    /// list. Requires blur protocol v4; older compositors ignore the radii.
    ///
    /// `geometry` is the EXACT sub-pixel area of each rectangle — `(x, y, width,
    /// height)` in logical px, in the same order — for a surface that does not
    /// sit on whole pixels, e.g. one laid out from measured text or under a
    /// scale animation. The rectangles added by the callback stay the
    /// whole-pixel bound; this is what the backdrop is drawn to, so it stops
    /// being rounded away from the shape drawn over it. Empty leaves every
    /// rectangle on its whole-pixel bound. Requires blur protocol v5.
    ///
    /// `opacity` is how strongly each rectangle's backdrop is drawn, 0 to 1, in
    /// the same order, so content fading out inside the surface takes its
    /// backdrop with it. Empty, or past its end, draws a rectangle at full
    /// strength. Requires blur protocol v6.
    SetBlurRegion {
        callback: ActionCallback,
        radii: Vec<[u32; 4]>,
        geometry: Vec<(f32, f32, f32, f32)>,
        opacity: Vec<f32>,
    },
    /// Mark the zones of this surface to be told the backdrop luminance behind,
    /// so content drawn straight onto the wallpaper can stay legible against it.
    ///
    /// The callback receives a cleared `WlRegion` to add one rectangle per zone,
    /// in surface-local logical px. Their order is the zone index the compositor
    /// reports readings against, so a caller with more than one zone must add
    /// them in a stable order -- typically the order they were measured.
    ///
    /// Adding no rectangles disables reporting for the surface.
    SetAdaptiveForegroundRegion {
        callback: ActionCallback,
    },
    NewPopUp {
        settings: IcedNewPopupSettings,
        id: IcedId,
    },
    NewBaseWindow {
        settings: IcedXdgWindowSettings,
        id: IcedId,
    },
    NewMenu {
        settings: IcedNewMenuSettings,
        id: IcedId,
    },
    NewInputPanel {
        settings: NewInputPanelSettings,
        id: IcedId,
    },
    /// is same with WindowAction::Close(id)
    RemoveWindow,
    ForgetLastOutput,
    /// Redraw the icon of the drag this app has in flight; it keeps its place
    /// under the pointer. Ignored when no drag with an icon is in flight.
    DragIconChange(DragIcon),
    /// Hide the window without destroying it (uses layer_surface_visibility protocol)
    /// The surface is not rendered and doesn't receive input, but maintains its configuration.
    HideWindow,
    /// Show the window if it was previously hidden
    ShowWindow,
    /// Make a base window fullscreen, or no longer. Send it once the window
    /// exists (after its first resize): a window being created ignores it.
    /// To open one fullscreen, set `IcedXdgWindowSettings::fullscreen`.
    SetFullscreen(bool),
    /// Put this layer surface in a Kora workspace: the compositor shows,
    /// hit-tests and captures it only while that workspace is on screen
    /// (`kora_workspace_realm_v1` v2). Machine-plane clients only — one inside
    /// a workspace has its surfaces there already and is refused.
    AssignRealm {
        workspace: String,
    },
    /// Execute a toplevel action (activate, close, minimize, etc.)
    ToplevelAction(ToplevelAction),
    /// Name the part of this surface, in its own logical pixels, that stands for the window
    /// `toplevel` (the id a `ToplevelAction` takes): the compositor may send the window there
    /// as it is minimized. `None` takes it back. Ignored, with a warning in the log, for an
    /// empty rectangle and where the compositor offers no toplevel management.
    SetToplevelRectangle {
        toplevel: u32,
        rectangle: Option<iced_core::Rectangle<i32>>,
    },
    /// Execute a screencopy action (capture a toplevel window screenshot)
    ScreencopyAction(ScreencopyAction),
    /// Show, add or remove a desktop.
    WorkspaceAction(WorkspaceAction),
    /// Arm dismiss notifications for this window.
    /// Once armed, a DismissRequested event will be sent when the user
    /// clicks/touches outside the window's dismiss group.
    ArmDismiss,
    /// Disarm dismiss notifications for this window.
    DisarmDismiss,
    /// Add the main panel surface to this popup's dismiss group.
    /// When the popup is armed, clicks outside both the popup and the panel
    /// will trigger dismiss.
    AddMainSurfaceToDismissGroup,
    /// Add ALL panel/window surfaces to this popup's dismiss group.
    /// In AllScreens mode each monitor has its own panel surface; this
    /// ensures that clicking any of them won't trigger dismiss.
    AddAllSurfacesToDismissGroup,
    /// Remove the main panel surface from this popup's dismiss group.
    RemoveMainSurfaceFromDismissGroup,
    /// Opt this surface's dismiss controller out of dismissing on clicks that
    /// land on OTHER layer-shell surfaces (panels, docks, popovers). Clicks on
    /// app content or the bare desktop still dismiss. For a surface whose
    /// open/close is driven by a panel/dock button (e.g. a launcher), so the
    /// controlling click can't race the button's toggle into a dismiss.
    /// Requires the compositor's dismiss protocol v2 (no-op otherwise).
    SetDismissIgnoreLayerClicks,
}

/// Please do not use this struct directly
/// Use macro to_layer_message instead
#[derive(Debug, Clone)]
pub struct LayershellCustomActionWithId(pub Option<IcedId>, pub LayershellCustomAction);

impl LayershellCustomActionWithId {
    pub fn new(id: Option<IcedId>, action: LayershellCustomAction) -> Self {
        Self(id, action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Dropped here, the window would open under the pointer instead of where it was asked for.
    #[test]
    fn a_window_keeps_the_token_it_was_started_with() {
        let settings: NewXdgWindowSettings = IcedXdgWindowSettings {
            activation_token: Some("panel-token".into()),
            ..Default::default()
        }
        .into();
        assert_eq!(settings.activation_token.as_deref(), Some("panel-token"));
    }
}
