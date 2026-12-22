//! Publishes each surface's accessibility tree to assistive technology
//! (AT-SPI on Linux) and replays the actions it asks for.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use iced_accessibility::accesskit::{
    Action as AtAction, Live, Node, NodeId, Rect, Role, TreeUpdate,
};
use iced_accessibility::{Adapter, TreeBuilder, Waker};
use iced_core::keyboard::key::Named;
use iced_core::widget::operation::focusable;
use iced_core::window::Id as IcedId;
use iced_core::{Event as IcedEvent, Point, Rectangle, widget};
use iced_runtime::Action;

use crate::proxy::IcedProxy;

type NodeMap = HashMap<NodeId, (Option<widget::Id>, Rectangle)>;

/// Announcement nodes count up from here, clear of the low ids widgets
/// rarely hash to.
const FIRST_SPOKEN: u64 = 1 << 63;

/// The last announcement, kept as live-region nodes in one surface's tree
/// until the next announcement replaces it.
///
/// Screen readers read a live region when its node appears and look it up
/// again afterwards, so it must outlive the tree update that added it. A
/// fresh node id per announcement makes repeating the same words heard again.
#[derive(Default)]
pub(crate) struct Spoken {
    surface: Option<IcedId>,
    nodes: Vec<(NodeId, String)>,
    next: u64,
}

impl Spoken {
    /// Replaces what was said with `texts`, said on `surface` alone.
    pub(crate) fn say(&mut self, surface: IcedId, texts: Vec<String>) {
        self.surface = Some(surface);
        self.nodes = texts
            .into_iter()
            .map(|text| {
                let id = NodeId(FIRST_SPOKEN | self.next);
                self.next = (self.next + 1) % FIRST_SPOKEN;
                (id, text)
            })
            .collect();
    }

    /// Adds the kept announcement to `surface`'s tree, when it was said there.
    pub(crate) fn attach(&self, surface: IcedId, update: &mut TreeUpdate) {
        if self.surface != Some(surface) {
            return;
        }
        let Some(root) = update.tree.as_ref().map(|tree| tree.root) else {
            return;
        };

        for (id, text) in &self.nodes {
            if update.nodes.iter().any(|(node_id, _)| node_id == id) {
                continue;
            }
            let mut node = Node::new(Role::Label);
            // A label reads its words from its value.
            node.set_value(text.clone());
            node.set_live(Live::Assertive);
            node.set_bounds(Rect::default());
            update.nodes.push((*id, node));

            if let Some((_, root)) = update
                .nodes
                .iter_mut()
                .find(|(node_id, _)| *node_id == root)
            {
                root.push_child(*id);
            }
        }
    }
}

/// What a surface must do for one action assistive technology asked for.
pub(crate) enum Replay {
    /// Move keyboard focus to the widget with this id.
    Focus(IcedId, widget::Id),
    /// Put iced's cursor here on the surface, then feed it these events.
    Input(IcedId, Point, Vec<IcedEvent>),
}

/// The accessibility state of every surface of one app.
pub(crate) struct A11y {
    /// Names a surface whose program gives it no title.
    pub(crate) namespace: String,
    wake: Waker,
    adapters: HashMap<IcedId, Adapter>,
    node_maps: HashMap<IcedId, NodeMap>,
    /// The surface that holds the keyboard, the one window that is focused.
    keyboard: Option<IcedId>,
    spoken: Spoken,
    dirty: bool,
}

impl A11y {
    pub(crate) fn new<Message: Send + 'static>(proxy: IcedProxy<Action<Message>>) -> Self {
        let proxy = Mutex::new(proxy);

        Self {
            namespace: String::new(),
            wake: Arc::new(move || {
                if let Ok(proxy) = proxy.lock() {
                    proxy.send_action(Action::Tick);
                }
            }),
            adapters: HashMap::new(),
            node_maps: HashMap::new(),
            keyboard: None,
            spoken: Spoken::default(),
            dirty: true,
        }
    }

    /// Marks every tree stale: the next [`Self::refresh`] rebuilds them.
    pub(crate) fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Keeps one adapter per open surface and tells each whether it is the
    /// focused window: only the surface that holds the keyboard is, so screen
    /// readers follow focus on that one, as they do across a desktop's windows.
    pub(crate) fn sync<'a>(
        &mut self,
        surfaces: impl Iterator<Item = (IcedId, &'a str)>,
        keyboard: Option<IcedId>,
    ) {
        let mut open = Vec::new();
        let mut created = false;

        for (id, title) in surfaces {
            open.push(id);
            let title = if title.is_empty() {
                self.namespace.as_str()
            } else {
                title
            };
            let wake = Arc::clone(&self.wake);
            let _ = self.adapters.entry(id).or_insert_with(|| {
                created = true;
                Adapter::new(id, title, wake)
            });
        }

        self.adapters.retain(|id, _| open.contains(id));
        self.node_maps.retain(|id, _| open.contains(id));

        if created || keyboard != self.keyboard {
            self.keyboard = keyboard;
            for (id, adapter) in &mut self.adapters {
                adapter.set_focused(Some(*id) == keyboard);
            }
        }
    }

    /// Says `texts` on `surface` alone, replacing what was said before.
    pub(crate) fn announce(&mut self, surface: IcedId, texts: Vec<String>) {
        self.spoken.say(surface, texts);
        self.dirty = true;
    }

    /// Turns the actions assistive technology asked for into what each
    /// surface must replay.
    pub(crate) fn drain(&mut self) -> Vec<Replay> {
        let mut replays = Vec::new();

        for (id, adapter) in &self.adapters {
            for request in adapter.drain_action_requests() {
                let Some((widget_id, bounds)) = self
                    .node_maps
                    .get(id)
                    .and_then(|nodes| nodes.get(&request.request.target_node))
                else {
                    continue;
                };
                let center = bounds.center();

                let replay = match request.request.action {
                    AtAction::Focus => match widget_id {
                        Some(widget_id) => Replay::Focus(*id, widget_id.clone()),
                        None => Replay::Input(
                            *id,
                            center,
                            vec![iced_accessibility::synthetic_cursor_move(center)],
                        ),
                    },
                    AtAction::Click => Replay::Input(
                        *id,
                        center,
                        iced_accessibility::synthetic_click(center).into(),
                    ),
                    AtAction::Increment => Replay::Input(
                        *id,
                        center,
                        iced_accessibility::synthetic_arrow_key(center, Named::ArrowUp).into(),
                    ),
                    AtAction::Decrement => Replay::Input(
                        *id,
                        center,
                        iced_accessibility::synthetic_arrow_key(center, Named::ArrowDown).into(),
                    ),
                    other => {
                        log::debug!("a11y: unhandled action {other:?}");
                        continue;
                    }
                };

                replays.push(replay);
                self.dirty = true;
            }
        }

        replays
    }

    /// The focus operation for a [`Replay::Focus`], to run at once: it is noted as the screen
    /// reader's, so a tooltip on the widget opens.
    pub(crate) fn focus(widget_id: widget::Id) -> impl iced_core::widget::Operation {
        focusable::note_reader();
        focusable::focus(widget_id)
    }

    /// Whether a surface's tree must be rebuilt: something changed, or
    /// assistive technology just connected and holds only a placeholder.
    pub(crate) fn wants_tree(&mut self, id: IcedId) -> bool {
        let Some(adapter) = self.adapters.get(&id) else {
            return false;
        };
        let activated = adapter.take_activated();

        adapter.is_active() && (self.dirty || activated)
    }

    /// Builds a surface's tree with `operate`, which walks its widgets, and
    /// publishes it.
    pub(crate) fn publish(
        &mut self,
        id: IcedId,
        title: &str,
        operate: impl FnOnce(&mut TreeBuilder),
    ) {
        let Some(adapter) = self.adapters.get_mut(&id) else {
            return;
        };
        let title = if title.is_empty() {
            self.namespace.as_str()
        } else {
            title
        };

        let mut builder = TreeBuilder::new(title);
        operate(&mut builder);
        let mut tree = builder.build();
        self.spoken.attach(id, &mut tree.update);

        let _ = self.node_maps.insert(id, tree.node_map);
        adapter.update_if_active(|| tree.update);
    }

    /// Marks the trees fresh, after every surface had its chance.
    pub(crate) fn published(&mut self) {
        self.dirty = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> TreeUpdate {
        TreeBuilder::new("Surface").build().update
    }

    fn spoken(update: &TreeUpdate) -> Vec<(NodeId, String)> {
        let root = update.tree.as_ref().unwrap().root;
        let children = update
            .nodes
            .iter()
            .find(|(id, _)| *id == root)
            .map(|(_, node)| node.children().to_vec())
            .unwrap();
        update
            .nodes
            .iter()
            .filter(|(id, node)| node.live() == Some(Live::Assertive) && children.contains(id))
            .map(|(id, node)| (*id, node.value().unwrap().to_owned()))
            .collect()
    }

    #[test]
    fn an_announcement_goes_to_one_surface() {
        let (focused, other) = (IcedId::unique(), IcedId::unique());
        let mut said = Spoken::default();
        said.say(focused, vec!["Close".to_owned()]);

        let (mut here, mut there) = (tree(), tree());
        said.attach(focused, &mut here);
        said.attach(other, &mut there);

        assert_eq!(spoken(&here).len(), 1);
        assert_eq!(spoken(&here)[0].1, "Close");
        assert!(spoken(&there).is_empty());
    }

    #[test]
    fn an_announcement_stays_until_the_next_replaces_it() {
        let surface = IcedId::unique();
        let mut said = Spoken::default();
        said.say(surface, vec!["Close".to_owned()]);

        let mut first = tree();
        said.attach(surface, &mut first);
        let mut rebuilt = tree();
        said.attach(surface, &mut rebuilt);
        assert_eq!(spoken(&first), spoken(&rebuilt));

        said.say(surface, vec!["Capture entire screen".to_owned()]);
        let mut next = tree();
        said.attach(surface, &mut next);
        assert_eq!(spoken(&next).len(), 1);
        assert_eq!(spoken(&next)[0].1, "Capture entire screen");
        assert_ne!(spoken(&next)[0].0, spoken(&first)[0].0);
    }

    #[test]
    fn a_replayed_focus_is_the_screen_readers() {
        for event in iced_accessibility::synthetic_click(Point::ORIGIN) {
            focusable::note_event(&event);
        }
        assert_eq!(focusable::last_act(), focusable::LastAct::Pointer);

        let _focus = A11y::focus(widget::Id::new("close"));
        assert_eq!(focusable::last_act(), focusable::LastAct::Reader);
    }

    #[test]
    fn the_same_words_again_get_a_new_node() {
        let surface = IcedId::unique();
        let mut said = Spoken::default();
        said.say(surface, vec!["Options".to_owned()]);
        let mut first = tree();
        said.attach(surface, &mut first);

        said.say(surface, vec!["Options".to_owned()]);
        let mut again = tree();
        said.attach(surface, &mut again);

        assert_ne!(spoken(&first)[0].0, spoken(&again)[0].0);
    }
}
