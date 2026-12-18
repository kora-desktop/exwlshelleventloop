use super::{NewPopUpSettings, NewXdgWindowSettings, ReturnData, WindowState, id};

/// A windowless daemon asked to open its window (an IPC "open") has no surface
/// to bring a Wayland event, so the window must not wait for one.
#[test]
fn a_requested_window_runs_the_next_pass_at_once() {
    let mut state = WindowState::<()>::new("requested-surface-test");
    assert!(
        !state.pass_due_now(false),
        "an idle app with no surface sleeps"
    );

    state.append_return_data(ReturnData::NewXdgBase((
        NewXdgWindowSettings::default(),
        id::Id::unique(),
        None,
    )));
    assert!(
        state.pass_due_now(false),
        "the pass that makes the window runs now"
    );
}

/// A tooltip hidden in the same pass that showed it is closed before the loop makes its
/// popup. It used to be made anyway, and stayed open for as long as its parent.
#[test]
fn a_popup_closed_before_it_is_made_is_never_made() {
    let mut state = WindowState::<()>::new("requested-surface-test");
    let popup = id::Id::unique();
    let settings = NewPopUpSettings {
        size: (80, 24),
        position: (0, 0),
        id: id::Id::unique(),
        blur: false,
        shadow: false,
        corner_radius: None,
        auto_size: true,
        anchor_rect_size: None,
        anchor: 0,
        gravity: 0,
        constraint_adjustment: 0,
        offset: None,
        reactive: false,
        grab: false,
        input_passthrough: true,
        tooltip_offset: None,
        tooltip_anchor: None,
        tooltip_delay_ms: None,
        capture_excluded: false,
    };
    state.append_return_data(ReturnData::NewPopUp((settings, popup, None)));
    state.request_close(popup);
    assert_eq!(state.requested_surfaces().count(), 0);
}
