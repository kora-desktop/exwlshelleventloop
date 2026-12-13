//! Tell where a touchpad's scroll begins and ends.
use iced_core::{Event as IcedEvent, mouse, window::Id as IcedId};

use crate::event::WindowEvent;

/// The touchpad scroll under way. The compositor tells only of its end.
#[derive(Debug, Default)]
pub struct Swipe {
    /// The surface told that it began, which is to hear the end too.
    surface: Option<IcedId>,
    pointer: Option<(f64, f64)>,
}

impl Swipe {
    /// What `event` of `surface` tells of a swipe, before what the event itself becomes.
    pub fn hear(&mut self, surface: IcedId, event: &WindowEvent) -> Option<(IcedId, IcedEvent)> {
        let is_over = match event {
            WindowEvent::PixelDelta {
                is_fingers: true, ..
            } => {
                return self.surface.is_none().then(|| {
                    self.surface = Some(surface);
                    (surface, IcedEvent::Mouse(mouse::Event::ScrollStarted))
                });
            }
            WindowEvent::PixelDelta { .. } | WindowEvent::Axis { .. } | WindowEvent::ScrollStop => {
                true
            }
            WindowEvent::CursorEnter { x, y } => {
                self.pointer = Some((*x, *y));
                false
            }
            // Fingers that scroll do not move the pointer, so one that moves tells of an
            // end that went to another app's window.
            WindowEvent::CursorMoved { x, y } => self.pointer.replace((*x, *y)) != Some((*x, *y)),
            _ => false,
        };

        self.surface
            .take_if(|_| is_over)
            .map(|surface| (surface, IcedEvent::Mouse(mouse::Event::ScrollEnded)))
    }

    /// `surface` closed, and hears nothing any more.
    pub fn closed(&mut self, surface: IcedId) {
        self.surface.take_if(|told| *told == surface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layershellev::reexport::wayland_client::wl_pointer::AxisSource;
    use layershellev::{AxisScroll, DispatchMessage};

    const MOVED: AxisScroll = AxisScroll {
        absolute: 4.0,
        discrete: 0,
        stop: false,
    };
    const STOPPED: AxisScroll = AxisScroll {
        absolute: 0.0,
        discrete: 0,
        stop: true,
    };

    /// One pointer frame that scrolls down, as the compositor sends it.
    fn frame(vertical: AxisScroll, source: AxisSource) -> WindowEvent {
        WindowEvent::from(&DispatchMessage::Axis {
            time: 0,
            scale: 1.0,
            horizontal: AxisScroll::default(),
            vertical,
            source: Some(source),
        })
    }

    fn began(surface: IcedId) -> Option<(IcedId, IcedEvent)> {
        Some((surface, IcedEvent::Mouse(mouse::Event::ScrollStarted)))
    }

    fn ended(surface: IcedId) -> Option<(IcedId, IcedEvent)> {
        Some((surface, IcedEvent::Mouse(mouse::Event::ScrollEnded)))
    }

    #[test]
    fn a_swipe_begins_and_ends() {
        let panel = IcedId::unique();
        let mut swipe = Swipe::default();

        for _ in 0..2 {
            let moved = frame(MOVED, AxisSource::Finger);
            assert_eq!(swipe.hear(panel, &moved), began(panel));
            assert_eq!(swipe.hear(panel, &moved), None);
            // A swipe along one axis stops on that one alone.
            let stopped = frame(STOPPED, AxisSource::Finger);
            assert_eq!(swipe.hear(panel, &stopped), ended(panel));
            assert_eq!(swipe.hear(panel, &stopped), None);
        }
    }

    #[test]
    fn a_wheel_or_a_pointing_stick_never_begins_one() {
        let panel = IcedId::unique();

        for source in [AxisSource::Wheel, AxisSource::Continuous] {
            let mut swipe = Swipe::default();
            let turned = frame(MOVED, source);
            assert_eq!(swipe.hear(panel, &turned), None, "{source:?}");

            // But ends one that lost its end.
            let _ = swipe.hear(panel, &frame(MOVED, AxisSource::Finger));
            assert_eq!(swipe.hear(panel, &turned), ended(panel), "{source:?}");
        }
    }

    #[test]
    fn the_surface_it_began_on_hears_the_end() {
        let [panel, popup] = [IcedId::unique(), IcedId::unique()];
        let moved = frame(MOVED, AxisSource::Finger);
        let mut swipe = Swipe::default();
        let _ = swipe.hear(panel, &moved);

        // A popup opened under the pointer, which stays where it is.
        for event in [
            WindowEvent::CursorLeft,
            WindowEvent::CursorEnter { x: 5.0, y: 5.0 },
            WindowEvent::CursorMoved { x: 5.0, y: 5.0 },
            moved.clone(),
        ] {
            assert_eq!(swipe.hear(popup, &event), None, "{event:?}");
        }
        let stopped = frame(STOPPED, AxisSource::Finger);
        assert_eq!(swipe.hear(popup, &stopped), ended(panel));

        let _ = swipe.hear(popup, &moved);
        let away = WindowEvent::CursorMoved { x: 9.0, y: 5.0 };
        assert_eq!(swipe.hear(popup, &away), ended(popup));
    }
}
