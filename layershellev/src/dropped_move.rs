//! A dropped move whose end the app tells the source.
//!
//! `wl_data_offer.finish` is a source's cue to delete what it moved away, so an
//! app that applies its drops itself should send it only once that is done.

use crate::DndAction;
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::{Connection, Proxy};

/// A move dropped on the app, held until the app has applied it.
///
/// [`finish`](Self::finish) tells the source the move is done, and the source may
/// delete its original. Dropping this instead tells it the drop was cancelled, so
/// it keeps what it has. Either may happen on any thread, however long after the
/// drop. See [`WindowState::with_app_finished_moves`](crate::WindowState::with_app_finished_moves).
#[must_use = "dropping it cancels the move"]
pub struct DroppedMove {
    end: Option<Box<dyn FnOnce(bool) + Send>>,
}

impl DroppedMove {
    /// A move whose end goes to `end` instead of a source: `true` when it is
    /// finished, `false` when it is cancelled. For testing an app's drops.
    pub fn stand_in(end: impl FnOnce(bool) + Send + 'static) -> Self {
        Self {
            end: Some(Box::new(end)),
        }
    }

    /// The move of `offer`. `whole` is whether the app was given everything the
    /// drag carried: a source told a partial move finished would delete the rest.
    pub(crate) fn new(offer: WlDataOffer, may_finish: bool, whole: bool) -> Self {
        Self::stand_in(move |done| {
            if done && may_finish && whole {
                offer.finish();
            }
            let backend = offer.backend().upgrade();
            // Destroyed unfinished, the source hears it was cancelled.
            offer.destroy();
            // The event loop may be asleep, or this another thread.
            if let Some(backend) = backend {
                let _ = Connection::from_backend(backend).flush();
            }
        })
    }

    /// Everything dropped is where the app wanted it: tell the source, which may
    /// then delete its original.
    ///
    /// The source is told the move was cancelled all the same when the app was
    /// not given everything it dragged, such as a path on another computer.
    pub fn finish(mut self) {
        if let Some(end) = self.end.take() {
            end(true);
        }
    }
}

impl Drop for DroppedMove {
    fn drop(&mut self) {
        if let Some(end) = self.end.take() {
            end(false);
        }
    }
}

impl std::fmt::Debug for DroppedMove {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DroppedMove").finish_non_exhaustive()
    }
}

/// Whether a drop the app asked to take with `asked` may be a move. The app's
/// word, not the settled action, which can still be on its way at the drop.
pub(crate) fn asks_move(asked: DndAction) -> bool {
    asked.contains(DndAction::Move)
}
