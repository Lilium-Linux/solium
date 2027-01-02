//! A pointer hidden while touch is what is being used
//! (`cursor.hide_on_touch`, `state::hidden_pointer`).

use super::*;
use crate::input::devices::{DeviceInfo, DeviceKind, Report};

/// Far from every window these tests open.
const AWAY: (f64, f64) = (1500.0, 900.0);

/// A desk with the mouse over a window, and the window's own cursor surface
/// showing.
fn over_a_window() -> (Desk, Opened) {
    let mut desk = Desk::new(1);
    let opened = desk.open();
    let pointer = desk.client.seat_pointer(&desk.qh);
    desk.pump();
    let over = desk
        .state
        .space
        .element_geometry(&opened.window)
        .expect("the window is in the space");
    desk.mouse_to(centre(over));
    desk.pump();
    let serial = desk.client.pointer_entered.expect("the window was entered");
    let compositor = desk.client.compositor.clone().expect("wl_compositor bound");
    let cursor = compositor.create_surface(&desk.qh, ());
    pointer.set_cursor(serial, Some(&cursor), 0, 0);
    desk.pump();
    assert!(
        desk.under().as_ref() == Some(&opened.server) && surface_shown(&mut desk),
        "the premise: the pointer is on the window, showing its surface"
    );
    (desk, opened)
}

fn surface_shown(desk: &mut Desk) -> bool {
    matches!(desk.state.pointer.showing(), CursorImageStatus::Surface(_))
}

fn nothing_drawn(desk: &mut Desk) -> bool {
    matches!(desk.state.pointer.showing(), CursorImageStatus::Hidden)
}

/// Whether the client was told the pointer is on a surface of its.
fn client_has_it(desk: &Desk) -> bool {
    desk.client.pointer_on.is_some()
}

fn tap(desk: &mut Desk, at: (f64, f64)) {
    desk.time += 8_000;
    let region = desk.region();
    crate::synth::send_touch(&mut desk.state, region, at, desk.time);
    desk.pump();
}

/// **A finger hides the pointer and the mouse brings it back**, with what the
/// window under it asked for. While hidden the window does not have it.
#[test]
fn a_finger_hides_the_pointer_and_the_mouse_brings_it_back() {
    let (mut desk, opened) = over_a_window();
    desk.state.redraw = false;
    tap(&mut desk, AWAY);
    assert!(
        nothing_drawn(&mut desk),
        "the pointer was drawn after a touch"
    );
    assert!(desk.state.redraw, "no frame was asked for");
    assert!(
        desk.under().is_none() && !client_has_it(&desk),
        "the window under a hidden pointer kept it"
    );

    desk.state.redraw = false;
    desk.nudge((1.0, 0.0));
    desk.pump();
    assert!(
        surface_shown(&mut desk),
        "the window's cursor did not come back"
    );
    assert!(desk.state.redraw, "no frame was asked for");
    assert!(
        desk.under().as_ref() == Some(&opened.server) && client_has_it(&desk),
        "the window did not get the pointer back"
    );
}

/// **A button or a scroll alone brings it back onto the window before it is
/// delivered**, and a virtual pointer counts as a device.
#[test]
fn a_button_a_scroll_or_a_programs_pointer_brings_it_back() {
    let (mut desk, opened) = over_a_window();
    let region = desk.region();

    tap(&mut desk, AWAY);
    desk.button(true);
    assert!(
        surface_shown(&mut desk),
        "a button did not show the pointer"
    );
    assert_eq!(desk.under().as_ref(), Some(&opened.server), "a button");
    desk.button(false);

    tap(&mut desk, AWAY);
    crate::synth::send_axis(&mut desk.state, region, (0.0, 120.0), desk.time);
    assert!(
        surface_shown(&mut desk),
        "a scroll did not show the pointer"
    );
    assert_eq!(desk.under().as_ref(), Some(&opened.server), "a scroll");

    tap(&mut desk, AWAY);
    desk.state.declare_seats(crate::seats::Asked {
        programs: true,
        others: Vec::new(),
    });
    assert!(nothing_drawn(&mut desk), "the premise");
    desk.state
        .program_event(&Some(None), crate::synth::motion((1.0, 0.0).into(), 1));
    assert!(
        surface_shown(&mut desk),
        "a program's pointer did not show it"
    );
}

/// **Nothing else gives a hidden pointer to a window**: a warp moves it and a
/// repoint asks again, and it stays hidden and on nothing.
#[test]
fn nothing_else_gives_a_hidden_pointer_to_a_window() {
    let (mut desk, opened) = over_a_window();
    let at = desk.at();
    tap(&mut desk, AWAY);

    desk.state.repoint_clients();
    desk.pump();
    assert!(desk.under().is_none() && !client_has_it(&desk), "a repoint");

    desk.warp(
        WarpTo::Point {
            x: AWAY.0,
            y: AWAY.1,
        },
        None,
    );
    desk.warp(WarpTo::Point { x: at.x, y: at.y }, None);
    assert_eq!(desk.at(), at, "the warp did not move the pointer");
    assert!(desk.under().is_none() && !client_has_it(&desk), "a warp");
    assert!(nothing_drawn(&mut desk), "a warp showed the pointer");

    desk.nudge((1.0, 0.0));
    desk.pump();
    assert_eq!(desk.under().as_ref(), Some(&opened.server));
}

/// **A held button keeps its window**: a finger during a drag hides the
/// pointer and takes nothing from the grab.
#[test]
fn a_finger_during_a_drag_hides_the_pointer_and_leaves_the_grab() {
    let (mut desk, opened) = over_a_window();
    desk.button(true);
    tap(&mut desk, AWAY);
    assert!(nothing_drawn(&mut desk), "the pointer was drawn");
    assert!(
        desk.under().as_ref() == Some(&opened.server) && client_has_it(&desk),
        "the drag lost its window"
    );
    desk.button(false);
    assert!(surface_shown(&mut desk));
}

/// **With `cursor.hide_on_touch` off a finger changes nothing.**
#[test]
fn with_the_setting_off_a_finger_changes_nothing() {
    let (mut desk, opened) = over_a_window();
    desk.state.pointer.configure(
        &crate::cursor::theme::Configured {
            hide_on_touch: Some(false),
            ..crate::cursor::theme::Configured::default()
        },
        &crate::cursor::theme::Environment::default(),
    );
    tap(&mut desk, AWAY);
    assert!(surface_shown(&mut desk), "the pointer was hidden");
    assert!(
        desk.under().as_ref() == Some(&opened.server) && client_has_it(&desk),
        "the window lost the pointer"
    );
}

fn device(id: &str, kind: DeviceKind) -> DeviceInfo {
    DeviceInfo {
        id: id.to_owned(),
        name: id.to_owned(),
        kind,
        vendor: None,
        product: None,
        output: None,
    }
}

fn plug(desk: &mut Desk, id: &str, kind: DeviceKind) {
    desk.state
        .input
        .device_seen(device(id, kind), Report::default());
    desk.state.pointer_devices_changed();
}

fn unplug(desk: &mut Desk, id: &str) {
    desk.state.input.device_gone(id);
    desk.state.pointer_devices_changed();
}

/// **With a touchscreen and no pointer device there is no pointer**; one
/// plugged in shows it when it first moves, and unplugging the last takes it
/// away. With no touchscreen nothing changes.
#[test]
fn a_touchscreen_with_no_pointer_device_has_no_pointer() {
    let mut desk = Desk::new(1);
    plug(&mut desk, "screen", DeviceKind::Touchscreen);
    assert!(nothing_drawn(&mut desk), "a pointer on a tablet");
    plug(&mut desk, "mouse", DeviceKind::Mouse);
    assert!(nothing_drawn(&mut desk), "shown by being plugged in");
    desk.nudge((1.0, 0.0));
    assert!(!nothing_drawn(&mut desk), "not shown by moving");
    unplug(&mut desk, "mouse");
    assert!(nothing_drawn(&mut desk), "kept with nothing to move it");

    // Both there when the first frame is drawn, as at start-up.
    let mut laptop = Desk::new(1);
    plug(&mut laptop, "screen", DeviceKind::Touchscreen);
    plug(&mut laptop, "pad", DeviceKind::Touchpad);
    assert!(!nothing_drawn(&mut laptop), "a laptop lost its pointer");

    let mut desktop = Desk::new(1);
    plug(&mut desktop, "mouse", DeviceKind::Mouse);
    unplug(&mut desktop, "mouse");
    assert!(!nothing_drawn(&mut desktop), "no touchscreen");
}
