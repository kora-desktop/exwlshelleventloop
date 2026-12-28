//! A surface is whole points, and what it was measured for seldom is, so a card that keeps its
//! own size leaves a line of the surface bare.

use iced_core::layout::{Layout, Limits, Node};
use iced_core::widget::tree::{self, Tree};
use iced_core::widget::{Id, Operation, Widget};
use iced_core::{Element, Event, Length, Rectangle, Shell, Size, Vector, mouse, overlay, renderer};

/// Has `content` reach the end of its surface where it ends less than a point short of it.
pub(crate) fn fitted<'a, Message: 'a, Theme: 'a, Renderer: iced_core::Renderer + 'a>(
    content: Element<'a, Message, Theme, Renderer>,
) -> Element<'a, Message, Theme, Renderer> {
    Element::new(Fitted(content))
}

/// Stands in the tree and the layout as its content does.
struct Fitted<'a, Message, Theme, Renderer>(Element<'a, Message, Theme, Renderer>);

/// All of `room` if that is the surface measured for `taken`: its whole points, and what its
/// last pixel shows past them.
fn grown(taken: f32, room: f32) -> f32 {
    if room < taken.ceil() + 1.0 {
        room.max(taken)
    } else {
        taken
    }
}

/// `node`, and every box in it as large as itself, at the size `to`: the card may lie in some
/// that draw nothing. What is on the card stays where it is.
fn stretched(node: &Node, from: Size, to: Size) -> Node {
    let children = node.children().iter().map(|child| {
        if child.bounds() == Rectangle::with_size(from) {
            stretched(child, from, to)
        } else {
            child.clone()
        }
    });
    Node::with_children(to, children.collect())
}

impl<Message, Theme, Renderer: iced_core::Renderer> Widget<Message, Theme, Renderer>
    for Fitted<'_, Message, Theme, Renderer>
{
    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &Limits) -> Node {
        let node = self.0.as_widget_mut().layout(tree, renderer, limits);
        let (taken, room) = (node.size(), limits.max());
        let size = Size::new(
            grown(taken.width, room.width),
            grown(taken.height, room.height),
        );
        if size == taken {
            node
        } else {
            stretched(&node, taken, size)
        }
    }

    fn tag(&self) -> tree::Tag {
        self.0.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.0.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.0.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.0.as_widget().diff(tree);
    }

    fn id(&self) -> Option<Id> {
        self.0.as_widget().id()
    }

    fn set_id(&mut self, id: Id) {
        self.0.as_widget_mut().set_id(id);
    }

    fn size(&self) -> Size<Length> {
        self.0.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.0.as_widget().size_hint()
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let content = self.0.as_widget_mut();
        content.operate(tree, layout, renderer, operation);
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
        let content = self.0.as_widget_mut();
        content.update(tree, event, layout, cursor, renderer, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let content = self.0.as_widget();
        content.mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        let content = self.0.as_widget();
        content.draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        let content = self.0.as_widget_mut();
        content.overlay(tree, layout, renderer, viewport, translation)
    }
}
