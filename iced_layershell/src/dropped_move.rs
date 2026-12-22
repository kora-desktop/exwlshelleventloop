//! Ending a dropped move once it is applied.
//!
//! A source may delete its original as soon as a move is finished. With
//! [`Settings::app_finished_moves`](crate::Settings::app_finished_moves) on, a drop
//! taken with `Shell::set_dnd_actions` as a move is not finished by the runtime:
//! the `update` of a message the drop sent takes it, and finishes it once what was
//! dropped is in its place. A move no `update` takes is cancelled.
//!
//! ```no_run
//! # use iced_layershell::reexport::Task;
//! # enum Message { Dropped(Vec<std::path::PathBuf>), Kept }
//! # fn keep(_: &[std::path::PathBuf]) -> std::io::Result<()> { Ok(()) }
//! # fn update(message: Message) -> Task<Message> {
//! # match message {
//! Message::Dropped(paths) => {
//!     let dropped = iced_layershell::dropped_move::take();
//!     Task::perform(
//!         async move {
//!             if keep(&paths).is_ok() {
//!                 dropped.map(iced_layershell::dropped_move::DroppedMove::finish);
//!             }
//!         },
//!         |()| Message::Kept,
//!     )
//! }
//! # Message::Kept => Task::none(),
//! # }
//! # }
//! ```

use std::cell::RefCell;

pub use layershellev::DroppedMove;

thread_local! {
    static OFFERED: RefCell<Option<DroppedMove>> = const { RefCell::new(None) };
}

/// The move whose drop sent the message now in `update`, if it is one and
/// nothing took it yet.
pub fn take() -> Option<DroppedMove> {
    OFFERED.with_borrow_mut(Option::take)
}

/// Run `update` with `dropped` there to [`take`], as the runtime does for the
/// messages of a drop, and cancel it if it is still there after. For testing an
/// app's drops, with a [`DroppedMove::stand_in`].
pub fn offer<T>(dropped: Option<DroppedMove>, update: impl FnOnce() -> T) -> T {
    /// Cancels what is left, also when `update` panics.
    struct Leftover;
    impl Drop for Leftover {
        fn drop(&mut self) {
            drop(take());
        }
    }
    OFFERED.set(dropped);
    let _leftover = Leftover;
    update()
}

/// The one move of a pass over events: of several, a message can't say which
/// it came from, so none is offered.
pub(crate) fn only(mut dropped: Vec<DroppedMove>) -> Option<DroppedMove> {
    if dropped.len() > 1 {
        dropped.clear();
    }
    dropped.pop()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};

    /// A move and how it ends.
    fn dropped() -> (DroppedMove, Receiver<bool>) {
        let (end, ended) = channel();
        let dropped = DroppedMove::stand_in(move |finished| {
            let _ = end.send(finished);
        });
        (dropped, ended)
    }

    #[test]
    fn a_move_ends_when_the_app_says() {
        let (held, ended) = dropped();
        let taken = offer(Some(held), take).expect("the move of this drop");
        assert!(ended.try_recv().is_err(), "ended before the app said so");
        std::thread::spawn(move || taken.finish()).join().unwrap();
        assert_eq!(ended.try_iter().collect::<Vec<_>>(), [true]);
        assert!(take().is_none());
    }

    #[test]
    fn a_move_the_app_leaves_or_lets_go_is_cancelled() {
        let (held, ended) = dropped();
        offer(Some(held), || ());
        assert_eq!(ended.try_iter().collect::<Vec<_>>(), [false]);

        let (held, ended) = dropped();
        drop(offer(Some(held), take));
        assert_eq!(ended.try_iter().collect::<Vec<_>>(), [false]);
    }

    #[test]
    fn two_drops_in_one_pass_are_both_cancelled() {
        let ((a, a_ended), (b, b_ended)) = (dropped(), dropped());
        assert!(only(vec![a, b]).is_none());
        assert_eq!(
            (a_ended.try_recv(), b_ended.try_recv()),
            (Ok(false), Ok(false))
        );
    }
}
