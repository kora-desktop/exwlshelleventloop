//! Where the mouse and the last finger are on a surface.

use iced_core::Point;

use crate::event::WindowEvent;

/// Each has a place of its own: a mouse at rest clicks where it is, not where a finger was last.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pointer {
    mouse: Option<Point>,
    /// The finger stays here once it lifts, until the mouse is used.
    finger: Option<Point>,
}

impl Pointer {
    #[cfg(any(feature = "a11y", all(feature = "automation", target_os = "linux")))]
    pub fn mouse(at: Point) -> Self {
        Self {
            mouse: Some(at),
            finger: None,
        }
    }

    pub fn update(&mut self, event: &WindowEvent, scale_factor: f64) {
        let at = |x: f64, y: f64| {
            let point = Point::new((x / scale_factor) as f32, (y / scale_factor) as f32);
            Some(point)
        };

        match *event {
            WindowEvent::CursorEnter { x, y } | WindowEvent::CursorMoved { x, y } => {
                *self = Self {
                    mouse: at(x, y),
                    finger: None,
                };
            }
            WindowEvent::CursorLeft => *self = Self::default(),
            WindowEvent::TouchDown { x, y, .. }
            | WindowEvent::TouchMotion { x, y, .. }
            | WindowEvent::TouchUp { x, y, .. } => self.finger = at(x, y),
            WindowEvent::MouseInput(_)
            | WindowEvent::Axis { .. }
            | WindowEvent::PixelDelta { .. }
                if self.mouse.is_some() =>
            {
                self.finger = None;
            }
            _ => {}
        }
    }

    /// Where the one used last is.
    pub fn position(self) -> Option<Point> {
        self.finger.or(self.mouse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::IcedButtonState;
    use iced_core::mouse::Button;

    #[test]
    fn a_mouse_at_rest_clicks_where_it_is_after_a_finger() {
        let (at_mouse, at_finger) = (Some(Point::new(10.0, 20.0)), Some(Point::new(30.0, 40.0)));
        let mut pointer = Pointer::default();
        let mut after = |event| {
            pointer.update(&event, 2.0);
            pointer.position()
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
}
