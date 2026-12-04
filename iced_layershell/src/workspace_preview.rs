//! A desktop drawn live by the compositor into a part of the surface.
//!
//! [`workspace_preview`] wraps the content that shows under the desktop's
//! windows, such as a wallpaper. Each frame it is drawn, it records where it
//! landed on the surface; the event loop sends those places to the compositor
//! before presenting the frame, so a preview moves in the same commit as the
//! content around it. See `kora_workspace_preview_v1`.
//!
//! The compositor draws the windows over the surface's whole content in that
//! rectangle, so anything of the content that must stay on top, such as a
//! badge, is named with [`WorkspacePreview::above`].

use std::cell::RefCell;

use iced_core::layout::{self, Layout};
use iced_core::widget::{Operation, Tree, tree};
use iced_core::{Element, Event, Length, Rectangle, Shell, Size, Vector, mouse, overlay, renderer};
pub use layershellev::workspace_preview::Placement;

/// Whether the compositor draws desktops into surfaces. Without it,
/// [`workspace_preview`] shows only its content.
pub fn supported() -> bool {
    layershellev::workspace_preview::supported()
}

/// Shows the desktop `workspace` (its `ext_workspace_handle_v1` id) over
/// `content`, the size of `content`.
pub fn workspace_preview<'a, Message, Theme, Renderer>(
    workspace: u32,
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> WorkspacePreview<'a, Message, Theme, Renderer> {
    WorkspacePreview {
        workspace,
        content: content.into(),
        radius: 0.0,
        inset: 0.0,
        above: Vec::new(),
    }
}

/// A desktop drawn by the compositor over some content. See [`workspace_preview`].
///
/// Place it outside any container that clips (`clip(true)`): it finds where it
/// is on the surface from the viewport it is drawn in, which a clipping
/// container narrows. A scrollable is fine.
pub struct WorkspacePreview<'a, Message, Theme, Renderer> {
    workspace: u32,
    content: Element<'a, Message, Theme, Renderer>,
    radius: f32,
    inset: f32,
    above: Vec<(Rectangle, f32)>,
}

impl<Message, Theme, Renderer> WorkspacePreview<'_, Message, Theme, Renderer> {
    /// Rounds the preview's corners.
    #[must_use]
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// Keeps `inset` of the content's edge, such as a border, outside the preview.
    #[must_use]
    pub fn inset(mut self, inset: f32) -> Self {
        self.inset = inset.max(0.0);
        self
    }

    /// Keeps a rounded part of the content, relative to its top left corner,
    /// over the desktop's windows.
    #[must_use]
    pub fn above(mut self, rect: Rectangle, radius: f32) -> Self {
        self.above.push((rect, radius));
        self
    }
}

/// Where a preview was drawn this frame, in the surface's logical pixels as
/// the application lays them out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Drawn {
    pub workspace: u32,
    pub rect: Rectangle,
    pub radius: f32,
    pub clip: Option<Rectangle>,
    pub above: Vec<(Rectangle, f32)>,
}

thread_local! {
    static FRAME: RefCell<Option<Vec<Drawn>>> = const { RefCell::new(None) };
}

/// Starts recording the previews a surface's draw passes through.
pub(crate) fn begin_frame() {
    FRAME.with(|frame| *frame.borrow_mut() = Some(Vec::new()));
}

/// The previews drawn since [`begin_frame`], as the compositor takes them:
/// scaled by the application's scale factor and in whole pixels.
pub(crate) fn finish_frame(scale: f64) -> Vec<Placement> {
    let drawn = FRAME
        .with(|frame| frame.borrow_mut().take())
        .unwrap_or_default();
    placements(&drawn, scale)
}

/// Runs `draw` and returns what it returns with the previews drawn in it, as
/// the event loop sends them for a frame at `scale`. For testing views that
/// hold previews.
pub fn recorded<R>(scale: f64, draw: impl FnOnce() -> R) -> (R, Vec<Placement>) {
    begin_frame();
    let out = draw();
    (out, finish_frame(scale))
}

#[allow(clippy::cast_possible_truncation)]
fn edges(rect: Rectangle, scale: f64) -> [i32; 4] {
    let at = |v: f32| (f64::from(v) * scale).round() as i32;
    let (x, y) = (at(rect.x), at(rect.y));
    [
        x,
        y,
        at(rect.x + rect.width) - x,
        at(rect.y + rect.height) - y,
    ]
}

pub(crate) fn placements(drawn: &[Drawn], scale: f64) -> Vec<Placement> {
    #[allow(clippy::cast_possible_truncation)]
    let radius = |r: f32| (f64::from(r) * scale).round().max(0.0) as i32;
    drawn
        .iter()
        .map(|d| Placement {
            workspace: d.workspace,
            rect: edges(d.rect, scale),
            radius: radius(d.radius),
            clip: d.clip.map(|clip| edges(clip, scale)),
            above: d
                .above
                .iter()
                .map(|(rect, r)| {
                    let [x, y, w, h] = edges(*rect, scale);
                    [x, y, w, h, radius(*r)]
                })
                .collect(),
        })
        .collect()
}

/// The viewport the last overlay pass gave the preview: the visible part of
/// an enclosing scrollable where the drawn viewport is that part moved by the
/// scroll offset, so the two together say where the preview is on screen.
#[derive(Debug, Default)]
struct State {
    seen: Option<Rectangle>,
}

impl<Message, Theme, Renderer> iced_core::Widget<Message, Theme, Renderer>
    for WorkspacePreview<'_, Message, Theme, Renderer>
where
    Renderer: iced_core::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let seen = tree.state.downcast_ref::<State>().seen;
        let drawn = place(
            self.workspace,
            layout.bounds(),
            self.inset,
            self.radius,
            &self.above,
            seen,
            *viewport,
        );
        FRAME.with(|frame| {
            if let Some(frame) = frame.borrow_mut().as_mut() {
                frame.push(drawn);
            }
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        tree.state.downcast_mut::<State>().seen = Some(*viewport);
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// Where a preview laid out at `bounds` and drawn in `drawn_in` is on the
/// surface. A scrollable draws its content in its visible part moved by the
/// scroll offset and hands the overlay pass the visible part itself, so the
/// difference between the two is the offset. Before any overlay pass the
/// preview is taken to be unscrolled.
fn place(
    workspace: u32,
    bounds: Rectangle,
    inset: f32,
    radius: f32,
    above: &[(Rectangle, f32)],
    seen: Option<Rectangle>,
    drawn_in: Rectangle,
) -> Drawn {
    let shift = seen.map_or(Vector::ZERO, |seen| {
        Vector::new(seen.x - drawn_in.x, seen.y - drawn_in.y)
    });
    let on_screen = bounds + shift;
    let rect = Rectangle {
        x: on_screen.x + inset,
        y: on_screen.y + inset,
        width: (on_screen.width - inset * 2.0).max(0.0),
        height: (on_screen.height - inset * 2.0).max(0.0),
    };
    Drawn {
        workspace,
        rect,
        radius: (radius - inset).max(0.0),
        clip: seen,
        above: above
            .iter()
            .map(|(r, radius)| {
                (
                    Rectangle {
                        x: on_screen.x + r.x,
                        y: on_screen.y + r.y,
                        ..*r
                    },
                    *radius,
                )
            })
            .collect(),
    }
}

impl<'a, Message, Theme, Renderer> From<WorkspacePreview<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: iced_core::Renderer + 'a,
{
    fn from(preview: WorkspacePreview<'a, Message, Theme, Renderer>) -> Self {
        Element::new(preview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn an_unscrolled_preview_is_where_it_was_laid_out() {
        let screen = rect(0.0, 0.0, 600.0, 300.0);
        let drawn = place(
            3,
            rect(20.0, 40.0, 160.0, 90.0),
            0.0,
            8.0,
            &[],
            Some(screen),
            screen,
        );
        assert_eq!(drawn.rect, rect(20.0, 40.0, 160.0, 90.0));
        assert_eq!(drawn.clip, Some(screen));
        // Before an overlay pass it is taken to be unscrolled, and unclipped.
        let early = place(
            3,
            rect(20.0, 40.0, 160.0, 90.0),
            0.0,
            8.0,
            &[],
            None,
            screen,
        );
        assert_eq!(early.rect, rect(20.0, 40.0, 160.0, 90.0));
        assert_eq!(early.clip, None);
    }

    #[test]
    fn a_scrolled_preview_moves_by_the_offset_and_is_clipped_to_the_scrollable() {
        // A strip at x 12 scrolled 100 to the right: its content is drawn in the
        // visible part moved by the offset, and the overlay pass is given the part itself.
        let visible = rect(12.0, 30.0, 400.0, 120.0);
        let drawn_in = rect(112.0, 30.0, 400.0, 120.0);
        let drawn = place(
            3,
            rect(200.0, 40.0, 160.0, 90.0),
            1.0,
            8.0,
            &[(rect(130.0, 6.0, 24.0, 24.0), 12.0)],
            Some(visible),
            drawn_in,
        );
        assert_eq!(drawn.rect, rect(101.0, 41.0, 158.0, 88.0));
        assert_eq!(drawn.radius, 7.0);
        assert_eq!(drawn.clip, Some(visible));
        assert_eq!(drawn.above, vec![(rect(230.0, 46.0, 24.0, 24.0), 12.0)]);
    }

    #[test]
    fn placements_scale_to_whole_surface_pixels() {
        let drawn = Drawn {
            workspace: 9,
            rect: rect(10.25, 20.0, 100.5, 50.0),
            radius: 8.0,
            clip: Some(rect(0.0, 0.0, 300.0, 200.0)),
            above: vec![(rect(1.0, 2.0, 3.0, 4.0), 1.5)],
        };
        assert_eq!(
            placements(&[drawn], 2.0),
            vec![Placement {
                workspace: 9,
                rect: [21, 40, 201, 100],
                radius: 16,
                clip: Some([0, 0, 600, 400]),
                above: vec![[2, 4, 6, 8, 3]],
            }]
        );
    }

    #[test]
    fn a_frame_records_only_between_begin_and_finish() {
        FRAME.with(|frame| *frame.borrow_mut() = None);
        assert!(finish_frame(1.0).is_empty());
        begin_frame();
        FRAME.with(|frame| {
            frame.borrow_mut().as_mut().unwrap().push(Drawn {
                workspace: 1,
                rect: rect(0.0, 0.0, 10.0, 10.0),
                radius: 0.0,
                clip: None,
                above: Vec::new(),
            });
        });
        assert_eq!(finish_frame(1.0).len(), 1);
        assert!(finish_frame(1.0).is_empty());
        let (answer, none) = recorded(1.0, || 42);
        assert_eq!((answer, none), (42, Vec::new()));
    }
}
