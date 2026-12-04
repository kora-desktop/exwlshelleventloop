//! Client-side binding for `kora_workspace_preview_manager_v1`.
//!
//! A surface marks where a desktop goes on it and the compositor draws that
//! desktop's windows there, live, each time it composes the surface. See the
//! matching server protocol in cosmic-comp
//! (`resources/protocols/kora-workspace-preview.xml`).

use std::sync::atomic::{AtomicBool, Ordering};

use wayland_client::{QueueHandle, protocol::wl_surface::WlSurface};
use wayland_protocols::ext::workspace::v1::client::ext_workspace_handle_v1::ExtWorkspaceHandleV1;

pub use generated::{kora_workspace_preview_manager_v1, kora_workspace_preview_v1};
use kora_workspace_preview_manager_v1::KoraWorkspacePreviewManagerV1;
use kora_workspace_preview_v1::KoraWorkspacePreviewV1;

#[allow(
    non_snake_case,
    non_upper_case_globals,
    non_camel_case_types,
    dead_code,
    unused_imports
)]
mod generated {
    use wayland_client;
    use wayland_client::protocol::*;
    use wayland_protocols::ext::workspace::v1::client::*;

    pub mod __interfaces {
        use wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        use wayland_protocols::ext::workspace::v1::client::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/kora-workspace-preview.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/kora-workspace-preview.xml");
}

static SUPPORTED: AtomicBool = AtomicBool::new(false);

/// Whether the compositor draws desktops into surfaces. Without it a client
/// shows pictures of desktops some other way, such as captures.
pub fn supported() -> bool {
    SUPPORTED.load(Ordering::Relaxed)
}

pub(crate) fn set_supported(supported: bool) {
    SUPPORTED.store(supported, Ordering::Relaxed);
}

/// Where one desktop is drawn on a surface, in surface-local logical pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    /// The desktop's `ext_workspace_handle_v1` protocol id.
    pub workspace: u32,
    /// x, y, width, height.
    pub rect: [i32; 4],
    pub radius: i32,
    /// The part of the surface the preview may cover, for one in a scrolled area.
    pub clip: Option<[i32; 4]>,
    /// Rounded rectangles of the surface's own content kept over the windows:
    /// x, y, width, height, radius.
    pub above: Vec<[i32; 5]>,
}

/// A request that brings a preview from what was last sent to a placement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Geometry([i32; 5]),
    Clip([i32; 4]),
    Above(Vec<[i32; 5]>),
}

/// The requests that move a preview from `old` (`None` for a new one) to `new`.
pub(crate) fn changes(old: Option<&Placement>, new: &Placement) -> Vec<Change> {
    let mut out = Vec::new();
    let [x, y, w, h] = new.rect;
    if old.is_none_or(|old| old.rect != new.rect || old.radius != new.radius) {
        out.push(Change::Geometry([x, y, w, h, new.radius]));
    }
    let old_clip = old.and_then(|old| old.clip);
    if old_clip != new.clip {
        out.push(Change::Clip(new.clip.unwrap_or_default()));
    }
    let old_above = old.map_or(&[][..], |old| &old.above[..]);
    if old_above != new.above.as_slice() {
        out.push(Change::Above(new.above.clone()));
    }
    out
}

/// One preview on a surface and what it was last told.
#[derive(Debug)]
pub(crate) struct Shown {
    preview: KoraWorkspacePreviewV1,
    handle: ExtWorkspaceHandleV1,
    placement: Placement,
}

/// The previews on one surface.
#[derive(Debug, Default)]
pub(crate) struct SurfacePreviews {
    shown: Vec<Shown>,
}

impl SurfacePreviews {
    pub(crate) fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    /// Makes the surface show `placements`: previews no longer placed, or
    /// whose desktop's handle changed, go; new ones are made; the rest are
    /// told only what changed. Nothing is committed: the surface's next frame
    /// carries it, so a preview moves with the content around it.
    pub(crate) fn place<D>(
        &mut self,
        manager: &KoraWorkspacePreviewManagerV1,
        surface: &WlSurface,
        handle_of: impl Fn(u32) -> Option<ExtWorkspaceHandleV1>,
        placements: &[Placement],
        qh: &QueueHandle<D>,
    ) where
        D: wayland_client::Dispatch<KoraWorkspacePreviewV1, ()> + 'static,
    {
        self.shown.retain(|shown| {
            let keep = placements
                .iter()
                .any(|p| p.workspace == shown.placement.workspace)
                && handle_of(shown.placement.workspace).as_ref() == Some(&shown.handle);
            if !keep {
                shown.preview.destroy();
            }
            keep
        });
        for placement in placements {
            let index = self
                .shown
                .iter()
                .position(|shown| shown.placement.workspace == placement.workspace);
            let (preview, old) = match index {
                Some(index) => (
                    self.shown[index].preview.clone(),
                    Some(&self.shown[index].placement),
                ),
                None => {
                    let Some(handle) = handle_of(placement.workspace) else {
                        continue;
                    };
                    let preview = manager.get_preview(surface, &handle, qh, ());
                    self.shown.push(Shown {
                        preview: preview.clone(),
                        handle,
                        placement: placement.clone(),
                    });
                    (preview, None)
                }
            };
            for change in changes(old, placement) {
                match change {
                    Change::Geometry([x, y, w, h, r]) => preview.set_geometry(x, y, w, h, r),
                    Change::Clip([x, y, w, h]) => preview.set_clip(x, y, w, h),
                    Change::Above(rects) => preview.set_above(
                        rects
                            .iter()
                            .flatten()
                            .flat_map(|v| v.to_ne_bytes())
                            .collect(),
                    ),
                }
            }
            if let Some(index) = index {
                self.shown[index].placement = placement.clone();
            }
        }
    }

    /// Removes every preview, before the surface goes.
    pub(crate) fn clear(&mut self) {
        for shown in self.shown.drain(..) {
            shown.preview.destroy();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placement() -> Placement {
        Placement {
            workspace: 7,
            rect: [10, 20, 160, 90],
            radius: 8,
            clip: None,
            above: Vec::new(),
        }
    }

    #[test]
    fn a_new_preview_gets_its_geometry_and_only_what_is_set() {
        assert_eq!(
            changes(None, &placement()),
            vec![Change::Geometry([10, 20, 160, 90, 8])]
        );
        let full = Placement {
            clip: Some([0, 0, 300, 200]),
            above: vec![[1, 2, 3, 4, 5]],
            ..placement()
        };
        assert_eq!(
            changes(None, &full),
            vec![
                Change::Geometry([10, 20, 160, 90, 8]),
                Change::Clip([0, 0, 300, 200]),
                Change::Above(vec![[1, 2, 3, 4, 5]]),
            ]
        );
    }

    #[test]
    fn an_unchanged_preview_sends_nothing() {
        assert!(changes(Some(&placement()), &placement()).is_empty());
    }

    #[test]
    fn a_moved_preview_sends_only_what_moved() {
        let scrolled = Placement {
            rect: [-40, 20, 160, 90],
            clip: Some([0, 0, 300, 200]),
            ..placement()
        };
        assert_eq!(
            changes(Some(&placement()), &scrolled),
            vec![
                Change::Geometry([-40, 20, 160, 90, 8]),
                Change::Clip([0, 0, 300, 200]),
            ]
        );
        // A removed clip or above list is sent as an empty one.
        assert_eq!(
            changes(
                Some(&Placement {
                    above: vec![[1, 2, 3, 4, 5]],
                    ..scrolled.clone()
                }),
                &Placement {
                    clip: None,
                    ..scrolled
                }
            ),
            vec![Change::Clip([0, 0, 0, 0]), Change::Above(Vec::new())]
        );
    }
}
