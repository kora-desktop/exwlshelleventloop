//! A surface's output info can arrive before its iced window exists: the
//! output's xdg_output answers in the same burst as the first configure, while
//! the window waits for the renderer. Sent then, the event names no window, and
//! an app that keys output sizes by window never learns its first output.

use std::collections::HashMap;

use iced_core::window::Id as IcedId;
use layershellev::id::Id as LayerShellId;

use crate::event::OutputInfoEvent;

/// Output info held for surfaces whose window is not registered yet.
#[derive(Debug, Default)]
pub(crate) struct EarlyOutputInfo(HashMap<LayerShellId, OutputInfoEvent>);

impl EarlyOutputInfo {
    /// What to send now for `event` from `surface`, whose window is `window`
    /// if registered: the event, or nothing while the window is on its way
    /// (the newest is kept for [`Self::opened`]).
    pub fn route(
        &mut self,
        surface: Option<LayerShellId>,
        window: Option<IcedId>,
        event: OutputInfoEvent,
    ) -> Option<OutputInfoEvent> {
        match (surface, window) {
            (Some(surface), None) => {
                self.0.insert(surface, event);
                None
            }
            (_, window) => Some(OutputInfoEvent { window, ..event }),
        }
    }

    /// `surface`'s window is registered as `window`: what it was not told yet.
    pub fn opened(&mut self, surface: LayerShellId, window: IcedId) -> Option<OutputInfoEvent> {
        self.0.remove(&surface).map(|event| OutputInfoEvent {
            window: Some(window),
            ..event
        })
    }

    /// `surface` closed before its window was registered.
    pub fn closed(&mut self, surface: LayerShellId) {
        self.0.remove(&surface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(width: u32, name: &str) -> OutputInfoEvent {
        OutputInfoEvent {
            width,
            height: 960,
            name: name.into(),
            x: 0,
            y: 0,
            window: None,
        }
    }

    #[test]
    fn output_info_before_the_window_reaches_it_once_registered() {
        let mut early = EarlyOutputInfo::default();
        let bar = LayerShellId::unique();
        let window = IcedId::unique();

        assert_eq!(early.route(Some(bar), None, info(0, "")), None);
        assert_eq!(early.route(Some(bar), None, info(1707, "Virtual-1")), None);
        assert_eq!(
            early.opened(bar, window),
            Some(OutputInfoEvent {
                window: Some(window),
                ..info(1707, "Virtual-1")
            }),
            "the newest info, for the window"
        );
        assert_eq!(early.opened(bar, window), None, "told once");

        assert_eq!(
            early.route(Some(bar), Some(window), info(2560, "DP-1")),
            Some(OutputInfoEvent {
                window: Some(window),
                ..info(2560, "DP-1")
            }),
            "a registered window is told at once"
        );
        assert_eq!(
            early.route(None, None, info(1707, "Virtual-1")),
            Some(info(1707, "Virtual-1")),
            "info from no surface goes out as it is"
        );
    }

    #[test]
    fn a_surface_closed_early_leaves_nothing_behind() {
        let mut early = EarlyOutputInfo::default();
        let popup = LayerShellId::unique();
        assert_eq!(
            early.route(Some(popup), None, info(1707, "Virtual-1")),
            None
        );
        early.closed(popup);
        assert_eq!(early.opened(popup, IcedId::unique()), None);
    }
}
