//! Where the mouse and the last finger are on a surface.

use iced_core::Point;

use crate::event::{IcedButtonState, WindowEvent};

/// Each has a place of its own: a mouse at rest clicks where it is, not where a finger was last.
///
/// The places are the compositor's, on the surface: the app may scale its interface anew under
/// a mouse at rest, and no event tells of it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pointer {
    mouse: Option<Point<f64>>,
    /// The finger stays here once it lifts, until the mouse is used.
    finger: Option<Point<f64>>,
    /// How many of the mouse's buttons are down.
    held: u8,
    /// Put here for input the compositor did not send, whose presses are not counted in `held`.
    placed: bool,
}

impl Pointer {
    #[cfg(any(feature = "a11y", all(feature = "automation", target_os = "linux")))]
    pub fn mouse(at: Point, scale_factor: f64) -> Self {
        let on_surface = |at: f32| f64::from(at) * scale_factor;
        Self {
            mouse: Some(Point::new(on_surface(at.x), on_surface(at.y))),
            placed: true,
            ..Self::default()
        }
    }

    pub fn update(&mut self, event: &WindowEvent) {
        let at = |x: f64, y: f64| Some(Point::new(x, y));

        match *event {
            WindowEvent::CursorEnter { x, y } => {
                *self = Self {
                    mouse: at(x, y),
                    ..Self::default()
                };
            }
            WindowEvent::CursorMoved { x, y } => {
                self.mouse = at(x, y);
                self.finger = None;
                self.placed = false;
            }
            WindowEvent::CursorLeft => *self = Self::default(),
            WindowEvent::TouchDown { x, y, .. }
            | WindowEvent::TouchMotion { x, y, .. }
            | WindowEvent::TouchUp { x, y, .. } => self.finger = at(x, y),
            WindowEvent::MouseInput(button) if self.mouse.is_some() => {
                self.finger = None;
                self.held = match button {
                    IcedButtonState::Pressed(_) => self.held.saturating_add(1),
                    IcedButtonState::Released(_) => self.held.saturating_sub(1),
                };
            }
            WindowEvent::Axis { .. } | WindowEvent::PixelDelta { .. } if self.mouse.is_some() => {
                self.finger = None;
            }
            _ => {}
        }
    }

    /// Where the one used last is in an interface the app scales by `scale_factor`.
    pub fn position(self, scale_factor: f64) -> Option<Point> {
        let at = self.finger.or(self.mouse)?;
        Some(Point::new(
            (at.x / scale_factor) as f32,
            (at.y / scale_factor) as f32,
        ))
    }

    /// Where the mouse is while it holds nothing. An app that scales itself by a drag would
    /// chase its own change if it heard of a move with each.
    pub fn at_rest(self, scale_factor: f64) -> Option<Point> {
        self.position(scale_factor)
            .filter(|_| self.held == 0 && !self.placed && self.finger.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_core::mouse::Button;

    #[test]
    fn a_mouse_at_rest_clicks_where_it_is_after_a_finger() {
        let (at_mouse, at_finger) = (Some(Point::new(10.0, 20.0)), Some(Point::new(30.0, 40.0)));
        let mut pointer = Pointer::default();
        let mut after = |event| {
            pointer.update(&event);
            pointer.position(2.0)
        };
        let (x, y, id) = (60.0, 80.0, 0);
        let click = || WindowEvent::MouseInput(IcedButtonState::Pressed(Button::Left));

        let entered = WindowEvent::CursorEnter { x: 20.0, y: 40.0 };
        assert_eq!(after(entered), at_mouse);
        assert_eq!(after(WindowEvent::TouchDown { id, x, y }), at_finger);
        assert_eq!(after(WindowEvent::TouchUp { id, x, y }), at_finger);
        assert_eq!(after(click()), at_mouse);

        assert_eq!(after(WindowEvent::TouchMotion { id, x, y }), at_finger);
        let wheel = WindowEvent::Axis { x: 0.0, y: 1.0 };
        assert_eq!(after(wheel), at_mouse, "so does its wheel");

        assert_eq!(after(WindowEvent::CursorLeft), None);
        assert_eq!(after(WindowEvent::TouchDown { id, x, y }), at_finger);
        assert_eq!(after(click()), at_finger, "there is no mouse here");
    }

    #[test]
    fn a_pointer_at_rest_is_over_what_the_new_scale_puts_there() {
        let (x, y, id) = (900.0, 45.0, 0);
        for event in [
            WindowEvent::CursorMoved { x, y },
            WindowEvent::TouchDown { id, x, y },
        ] {
            let mut pointer = Pointer::default();
            pointer.update(&event);
            for (scale, at) in [
                (1.0, Point::new(900.0, 45.0)),
                (1.5, Point::new(600.0, 30.0)),
                (0.9, Point::new(1000.0, 50.0)),
            ] {
                assert_eq!(pointer.position(scale), Some(at), "{event:?} at {scale}");
            }
        }
    }

    #[test]
    fn only_a_mouse_that_holds_nothing_is_at_rest() {
        let (x, y, id) = (60.0, 80.0, 0);
        let mut pointer = Pointer::default();
        let mut after = |event| {
            pointer.update(&event);
            pointer.at_rest(2.0).is_some()
        };
        let press = |button| WindowEvent::MouseInput(IcedButtonState::Pressed(button));
        let release = |button| WindowEvent::MouseInput(IcedButtonState::Released(button));

        assert!(after(WindowEvent::CursorEnter { x, y }));
        assert!(!after(press(Button::Left)));
        assert!(!after(press(Button::Right)));
        assert!(!after(WindowEvent::CursorMoved { x, y }), "it drags");
        assert!(!after(release(Button::Left)));
        assert!(after(release(Button::Right)));
        assert!(!after(WindowEvent::TouchDown { id, x, y }), "a finger");
        assert!(after(WindowEvent::CursorMoved { x, y }));

        assert!(!after(press(Button::Left)));
        assert!(!after(WindowEvent::CursorLeft));
        assert!(after(WindowEvent::CursorEnter { x, y }), "let go elsewhere");
    }

    #[cfg(any(feature = "a11y", all(feature = "automation", target_os = "linux")))]
    #[test]
    fn a_placed_mouse_may_hold_a_button_nobody_counted() {
        let mut pointer = Pointer::mouse(Point::new(30.0, 40.0), 2.0);
        assert_eq!(pointer.position(2.0), Some(Point::new(30.0, 40.0)));
        assert_eq!(pointer.at_rest(1.0), None);
        pointer.update(&WindowEvent::CursorMoved { x: 60.0, y: 80.0 });
        assert!(
            pointer.at_rest(1.0).is_some(),
            "the person's own mouse again"
        );
    }
}
