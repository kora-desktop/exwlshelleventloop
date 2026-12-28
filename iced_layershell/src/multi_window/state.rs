use crate::{Appearance, DefaultStyle};
use iced_core::{Color, Point, Size, mouse as IcedMouse};
use iced_graphics::Viewport;
use layershellev::WindowWrapper;
use layershellev::keyboard::ModifiersState;
use layershellev::reexport::wp_viewport::WpViewport;
use layershellev::reexport::xdg_toplevel::XdgToplevel;

use super::pointer::Pointer;
use crate::event::WindowEvent;
use iced_core::window;
use iced_program::Instance;
use iced_program::Program;

pub struct State<P: Program>
where
    P::Theme: DefaultStyle,
{
    id: window::Id,
    application_scale_factor: f64,
    wayland_scale_factor: f64,
    /// viewport_logical_size = window_size / application_scale_factor,
    /// viewport_physical_size = window_size * wayland_scal_factor,
    window_size: Size<u32>,
    viewport: Viewport,
    viewport_version: usize,
    theme: Option<P::Theme>,
    theme_mode: iced_core::theme::Mode,
    default_theme: P::Theme,
    style: Appearance,
    pointer: Pointer,
    /// The application changed its scale, and has not heard where the mouse is since.
    rescaled: bool,
    modifiers: ModifiersState,
    wpviewport: WpViewport,
    toplevel: Option<XdgToplevel>,
    title: String,
}

impl<P: Program> State<P>
where
    P::Theme: DefaultStyle,
{
    /// The title the program gives this surface.
    #[cfg(feature = "a11y")]
    pub fn title(&self) -> &str {
        &self.title
    }

    fn set_title(&mut self, title: &str) {
        self.title = title.to_string();
        if let Some(toplevel) = &self.toplevel {
            toplevel.set_title(title.to_owned());
        }
    }

    pub fn new(
        id: window::Id,
        application: &Instance<P>,
        (width, height): (u32, u32),
        wayland_scale_factor: f64,
        window: &WindowWrapper,
        system_theme: iced_core::theme::Mode,
    ) -> Self {
        let application_scale_factor = application.scale_factor(id) as f64;
        let theme = application.theme(id);
        let theme_mode = theme
            .as_ref()
            .map(iced_core::theme::Base::mode)
            .unwrap_or_default();
        let default_theme = <P::Theme as iced_core::theme::Base>::default(system_theme);
        let style = application.style(&default_theme);

        let window_size = Size::new(width, height);
        let viewport = viewport(window_size, wayland_scale_factor, application_scale_factor);

        let wpviewport = window
            .viewport
            .clone()
            .expect("iced_layershell need viewport support to better wayland hidpi");
        let toplevel = window.toplevel.clone();
        set_wpviewport_destination(&wpviewport, window_size);
        Self {
            id,
            application_scale_factor,
            wayland_scale_factor,
            window_size,
            viewport,
            viewport_version: 0,
            theme_mode,
            theme,
            default_theme,
            style,
            pointer: Pointer::default(),
            rescaled: false,
            modifiers: ModifiersState::default(),
            wpviewport,
            toplevel,
            title: "".to_owned(),
        }
    }

    pub fn modifiers(&self) -> ModifiersState {
        self.modifiers
    }

    pub fn update_view_port(&mut self, width: u32, height: u32, scale: f64) {
        let window_size = Size::new(width, height);
        if self.window_size == window_size && self.wayland_scale_factor == scale {
            return;
        }
        self.window_size = window_size;
        self.wayland_scale_factor = scale;
        self.resize_viewport();
        set_wpviewport_destination(&self.wpviewport, self.window_size);
    }

    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn window_size(&self) -> Size<u32> {
        self.window_size
    }

    /// The window's size with what its last pixels show past it, a part of a point.
    pub fn window_size_f32(&self) -> Size<f32> {
        drawn(self.window_size, self.wayland_scale_factor)
    }

    /// The size to lay the interface out at, in the application's points: all of the window
    /// that is shown. `viewport().logical_size()` may be a part of a point short of it.
    pub fn layout_size(&self) -> Size<f32> {
        self.window_size_f32() / self.application_scale_factor as f32
    }

    pub fn wayland_scale_factor(&self) -> f64 {
        self.wayland_scale_factor
    }

    pub fn application_scale_factor(&self) -> f64 {
        self.application_scale_factor
    }

    pub fn text_color(&self) -> Color {
        self.style.text_color
    }

    pub fn background_color(&self) -> Color {
        self.style.background_color
    }

    pub fn theme(&self) -> &P::Theme {
        self.theme.as_ref().unwrap_or(&self.default_theme)
    }

    #[allow(unused)]
    pub fn theme_mode(&self) -> iced_core::theme::Mode {
        self.theme_mode
    }

    /// Puts iced's cursor for this surface at `position`, in logical pixels, for
    /// input the automation door or assistive technology injects. The
    /// compositor's pointer doesn't move.
    #[cfg(any(feature = "a11y", all(feature = "automation", target_os = "linux")))]
    pub fn place_cursor(&mut self, position: Point) {
        self.pointer = Pointer::mouse(position, self.application_scale_factor);
    }

    /// Forgets the cursor the automation door placed, as when a pointer leaves.
    #[cfg(all(feature = "automation", target_os = "linux"))]
    pub fn clear_cursor(&mut self) {
        self.pointer = Pointer::default();
    }

    /// Where the mouse or the finger is, whichever was used last.
    pub fn pointer_position(&self) -> Option<Point> {
        self.pointer.position(self.application_scale_factor)
    }

    /// The new place of a mouse at rest, once after each new scale of the application: no
    /// event comes for it, and the application knows places only from events.
    pub fn rescaled_mouse(&mut self) -> Option<Point> {
        std::mem::take(&mut self.rescaled)
            .then(|| self.pointer.at_rest(self.application_scale_factor))
            .flatten()
    }

    pub fn cursor(&self) -> IcedMouse::Cursor {
        self.pointer_position()
            .map(IcedMouse::Cursor::Available)
            .unwrap_or(IcedMouse::Cursor::Unavailable)
    }

    pub fn update(&mut self, event: &WindowEvent, application: &Instance<P>) {
        self.pointer.update(event);

        match event {
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = *modifiers;
            }
            WindowEvent::ScaleFactorChanged {
                scale_float,
                scale_u32: _,
            } => {
                tracing::trace!(
                    "State::update ScaleFactorChanged: scale_float={}, prev={}",
                    scale_float,
                    self.wayland_scale_factor
                );
                self.wayland_scale_factor = *scale_float;
                self.resize_viewport();
            }
            WindowEvent::ThemeChanged(mode) => {
                self.default_theme = <P::Theme as iced_core::theme::Base>::default(*mode);
                if self.theme.is_none() {
                    self.style = application.style(&self.default_theme);
                }
            }
            _ => {}
        }
    }

    pub fn synchronize(&mut self, application: &Instance<P>) {
        let new_title = application.title(self.id);
        if new_title != self.title {
            self.set_title(&new_title);
        }
        let new_scale_factor = application.scale_factor(self.id) as f64;
        if self.application_scale_factor != new_scale_factor {
            self.application_scale_factor = new_scale_factor;
            self.resize_viewport();
            self.rescaled = true;
        }
        self.theme = application.theme(self.id);
        self.style = application.style(self.theme());
    }

    fn resize_viewport(&mut self) {
        tracing::debug!(
            "before resizing viewport, window_size: {:?}, viewport physical size: {:?}, viewport logical size: {:?}",
            self.window_size,
            self.viewport.physical_size(),
            self.viewport.logical_size()
        );
        self.viewport = viewport(
            self.window_size,
            self.wayland_scale_factor,
            self.application_scale_factor,
        );
        tracing::debug!(
            "after resizing viewport, window_size: {:?}, viewport physical size: {:?}, viewport logical size: {:?}, wayland scale factor: {}, application scale factor: {}",
            self.window_size,
            self.viewport.physical_size(),
            self.viewport.logical_size(),
            self.wayland_scale_factor,
            self.application_scale_factor
        );

        self.viewport_version = self.viewport_version.wrapping_add(1);
    }
}

fn viewport(
    window_size: Size<u32>,
    wayland_scale_factor: f64,
    application_scale_factor: f64,
) -> Viewport {
    let factor = wayland_scale_factor * application_scale_factor;
    let physical_size = Size::new(
        pixels(window_size.width, wayland_scale_factor),
        pixels(window_size.height, wayland_scale_factor),
    );
    Viewport::with_physical_size(physical_size, factor as f32)
}

/// The pixels of a surface's side: as many as the compositor shows, which rounds half away from
/// zero, as the fractional scale protocol does. It squeezes a buffer with one more.
fn pixels(points: u32, wayland_scale_factor: f64) -> u32 {
    let pixels = (f64::from(points) * wayland_scale_factor).round() as u32;
    pixels.max(points.min(1))
}

/// A surface in its own points up to the end of its last pixels, which may lie past its size.
/// Where they end short of it the size stands: a text measured to fill it would wrap in less.
fn drawn(window_size: Size<u32>, wayland_scale_factor: f64) -> Size {
    let side = |points: u32| {
        let shown = f64::from(pixels(points, wayland_scale_factor)) / wayland_scale_factor;
        shown.max(f64::from(points)) as f32
    };
    Size::new(side(window_size.width), side(window_size.height))
}

fn set_wpviewport_destination(wpviewport: &WpViewport, window_size: Size<u32>) {
    if window_size.width != 0 && window_size.height != 0 {
        // set_destination(0, 0) will panic
        wpviewport.set_destination(window_size.width as i32, window_size.height as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::user_interface::fitted::fitted;
    use iced::widget::{container, space};
    use iced_core::renderer::Headless;
    use iced_core::{Element, Font, Length, Pixels, Theme, mouse, renderer};
    use iced_runtime::user_interface::{Cache, UserInterface};

    const SCALES: [f64; 7] = [1.0, 1.1, 1.25, 4.0 / 3.0, 1.5, 1.75, 2.0];

    #[test]
    fn a_frame_has_the_pixels_the_compositor_shows() {
        for (points, scale, shown) in [
            (100, 1.5, 150),
            (333, 1.0, 333),
            (333, 1.25, 416),
            (334, 1.25, 418),
            (333, 1.5, 500),
            (333, 1.75, 583),
            (1, 0.4, 1),
            (0, 1.5, 0),
        ] {
            let frame = viewport(Size::new(points, points), scale, 1.0).physical_size();
            assert_eq!(frame, Size::new(shown, shown), "{points} at {scale}");
        }
    }

    #[test]
    fn an_interface_has_all_the_points_of_its_surface() {
        for scale in SCALES {
            for points in 1..2000 {
                let width = drawn(Size::new(points, points), scale).width;
                let past = f64::from(width) - f64::from(points);
                assert!(
                    (0.0..=0.5001 / scale).contains(&past),
                    "{points} at {scale}: {width}"
                );
            }
        }
    }

    /// Black on white, so a pixel the interface leaves bare or covers in part is a light one.
    #[test]
    fn a_card_covers_every_pixel_of_the_surface_measured_for_it() {
        let backend = Some("tiny-skia");
        let new = <iced::Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), backend);
        let mut renderer = futures::executor::block_on(new).expect("draws without a GPU");
        let mut light = Vec::new();
        for scale in SCALES {
            for (points, card) in (21..=24).flat_map(|points| {
                let own = Length::Fixed(points as f32 - 0.7);
                [(points, Length::Fill), (points, own)]
            }) {
                let size = Size::new(points, points);
                let frame = viewport(size, scale, 1.0);
                let black = container::Style {
                    background: Some(Color::BLACK.into()),
                    snap: false,
                    ..container::Style::default()
                };
                let page: Element<'_, (), Theme, iced::Renderer> = container(
                    container(space())
                        .width(card)
                        .height(card)
                        .style(move |_| black),
                )
                .into();
                let mut ui = UserInterface::build(
                    fitted(page),
                    drawn(size, scale),
                    Cache::default(),
                    &mut renderer,
                );
                let style = renderer::Style::default();
                let away = mouse::Cursor::Unavailable;
                ui.draw(&mut renderer, &Theme::Light, &style, away);
                let pixels =
                    renderer.screenshot(frame.physical_size(), frame.scale_factor(), Color::WHITE);
                let lightest = pixels.chunks(4).map(|pixel| pixel[0]).max();
                if lightest > Some(8) {
                    light.push(format!("{card:?} of {points} at {scale}: {lightest:?}"));
                }
            }
        }
        assert!(light.is_empty(), "bare pixels:\n{}", light.join("\n"));
    }
}
