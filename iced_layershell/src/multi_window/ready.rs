use futures::StreamExt;
use iced_futures::BoxStream;
use iced_runtime::Action;
use std::task::{Context, Poll};

/// Takes what `stream` can give right now, in order, and hands back the rest if
/// something in it is still to come.
///
/// Everything that is ready has to come out here. Whatever is left for the
/// executor arrives from another thread, where a later update can overtake it:
/// an older region or margin then lands last, and stays.
pub(super) fn take<T: 'static>(
    mut stream: BoxStream<Action<T>>,
) -> (Vec<Action<T>>, Option<BoxStream<Action<T>>>) {
    let mut cx = Context::from_waker(futures::task::noop_waker_ref());
    let mut ready = Vec::new();
    loop {
        match stream.poll_next_unpin(&mut cx) {
            Poll::Ready(Some(action)) => ready.push(action),
            Poll::Ready(None) => return (ready, None),
            Poll::Pending => return (ready, Some(stream)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_core::window;
    use iced_runtime::{Task, task};

    fn close_window() -> Task<u8> {
        iced_runtime::window::close(window::Id::unique())
    }

    /// The messages of `tasks` as they arrive when the executor is as late as can be:
    /// what is left to it comes after all that was taken at once.
    fn arriving(tasks: impl IntoIterator<Item = Task<u8>>) -> Vec<u8> {
        let mut left = Vec::new();
        let mut actions = Vec::new();
        for task in tasks {
            let (ready, rest) = take(task::into_stream(task).expect("a task with work"));
            actions.extend(ready);
            left.extend(rest);
        }
        actions.extend(left.into_iter().flat_map(|rest| take(rest).0));
        let messages = actions.into_iter().filter_map(|action| match action {
            Action::Output(message) => Some(message),
            _ => None,
        });
        messages.collect()
    }

    #[test]
    fn a_newer_request_never_arrives_before_an_older_one() {
        let older = Task::batch([close_window(), Task::done(1), Task::done(2)]);
        let newer = Task::batch([Task::done(3), close_window(), Task::done(4)]);
        assert_eq!(arriving([older, newer]), [1, 2, 3, 4]);
    }

    #[test]
    fn work_still_to_come_holds_nothing_ready_back() {
        let waiting = Task::future(futures::future::pending());
        let older = Task::batch([waiting, Task::done(1), Task::done(2)]);
        assert_eq!(arriving([older, Task::done(3)]), [1, 2, 3]);
    }

    #[test]
    fn a_tasks_window_action_stays_in_its_place() {
        let task = Task::done(1).chain(close_window()).chain(Task::done(2));
        let (ready, rest) = take(task::into_stream(task).expect("a task with work"));
        assert!(matches!(
            ready.as_slice(),
            [Action::Output(1), Action::Window(_), Action::Output(2)]
        ));
        assert!(rest.is_none());
    }
}
