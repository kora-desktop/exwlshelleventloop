use iced_core::{Event, window::Id};

use crate::swipe::Swipe;

type Events = Vec<(Id, Event)>;

/// Parts the events of open windows from those that wait for one still joining.
pub(super) fn part(events: Events, mut is_open: impl FnMut(Id) -> bool) -> (Events, Events) {
    events.into_iter().partition(|(window, _)| is_open(*window))
}

/// `window` closed: what is queued or would still come for it can never be handed out, and
/// the loop would wake for it for ever.
pub(super) fn closed(events: &mut Events, swipe: &mut Swipe, window: Id) {
    events.retain(|(id, _)| *id != window);
    swipe.closed(window);
}

pub(super) fn batches(events: Events) -> impl Iterator<Item = (Id, Vec<Event>)> {
    let mut events = events.into_iter().peekable();

    std::iter::from_fn(move || {
        let (window, event) = events.next()?;
        let mut batch = vec![event];
        while events.peek().is_some_and(|(id, _)| *id == window) {
            batch.push(events.next().expect("peeked event").1);
        }
        Some((window, batch))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_core::keyboard::{self, Key, key::Named};

    fn release(key: Named) -> Event {
        Event::Keyboard(keyboard::Event::KeyReleased {
            key: Key::Named(key),
            modified_key: Key::Named(key),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
        })
    }

    fn press(key: Named) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key),
            modified_key: Key::Named(key),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        })
    }

    #[test]
    fn a_departing_windows_release_precedes_the_next_windows_press() {
        let main = Id::unique();
        let drawer = Id::unique();
        assert!(main < drawer);

        for key in [Named::Enter, Named::Space] {
            let events = vec![(drawer, release(key)), (main, press(key))];
            assert_eq!(
                batches(events).collect::<Vec<_>>(),
                vec![(drawer, vec![release(key)]), (main, vec![press(key)])],
            );
        }
    }

    #[test]
    fn a_window_that_closed_under_a_swipe_does_not_wake_the_loop() {
        use crate::event::WindowEvent;

        let [panel, popover] = [Id::unique(), Id::unique()];
        let swiped = WindowEvent::PixelDelta {
            x: 0.0,
            y: 4.0,
            is_fingers: true,
        };

        for is_closed in [true, false] {
            for end in [
                WindowEvent::ScrollStop,
                WindowEvent::CursorMoved { x: 9.0, y: 9.0 },
            ] {
                let mut swipe = Swipe::default();
                let mut events: Vec<_> = swipe.hear(popover, &swiped).into_iter().collect();
                assert_eq!(events.len(), 1);
                if is_closed {
                    closed(&mut events, &mut swipe, popover);
                }
                // The fingers lift over the panel.
                events.extend(swipe.hear(panel, &end));

                let mut wakes = 0;
                for _ in 0..20 {
                    let (_, waiting) = part(std::mem::take(&mut events), |window| window == panel);
                    wakes += usize::from(!waiting.is_empty());
                    events = waiting;
                }
                // One still joining is waited for.
                assert_eq!(wakes, if is_closed { 0 } else { 20 }, "{end:?}");
            }
        }
    }

    #[test]
    fn returning_to_a_window_starts_another_batch() {
        let first = Id::unique();
        let second = Id::unique();
        let events = vec![
            (first, press(Named::Enter)),
            (first, release(Named::Enter)),
            (second, press(Named::Space)),
            (first, press(Named::Enter)),
        ];
        assert_eq!(
            batches(events).collect::<Vec<_>>(),
            vec![
                (first, vec![press(Named::Enter), release(Named::Enter)]),
                (second, vec![press(Named::Space)]),
                (first, vec![press(Named::Enter)]),
            ],
        );
        assert!(batches(Vec::new()).next().is_none());
    }
}
