//! Monitors with no connector (#246): made by the arrangement, taken away by
//! it, and owed passes of their own. What one shows needs a renderer, and is
//! `dev/virtual-monitor-check.sh`'s.

use super::*;
use crate::monitor::{Arrangement, Placement, Scaling, Wanted};
use crate::state::tests::calls::{msg, scripted};

fn row(name: &str) -> Placement {
    Placement {
        name: name.to_owned(),
        at: None,
        beside: None,
        mode: Wanted::Best,
        vrr: None,
        transform: None,
        enabled: true,
        primary: false,
        scale: Scaling::Fixed(1.0),
        no_connector: false,
        colour: crate::hdr::Wanted::default(),
    }
}

/// A virtual monitor of `width`, 700 high at 90 Hz.
fn tablet(width: i32) -> Placement {
    Placement {
        mode: Wanted::Exact {
            width,
            height: 700,
            refresh: Some(90),
        },
        no_connector: true,
        ..row("TABLET")
    }
}

/// What `sol.monitors{ rows }` does, in a dispatch of its own.
fn arrange(state: &mut Solium, rows: Vec<Placement>) {
    state.apply(crate::script::Outcome {
        commands: vec![Command::Monitors(Arrangement::new(rows))],
        ..Default::default()
    });
}

fn named(state: &Solium, name: &str) -> Option<Output> {
    state
        .space
        .outputs()
        .find(|output| output.name() == name)
        .cloned()
}

fn at(state: &Solium, name: &str) -> Option<(i32, i32, i32, i32)> {
    let at = state.space.output_geometry(&named(state, name)?)?;
    Some((at.loc.x, at.loc.y, at.size.w, at.size.h))
}

/// Asked for by a configuration that loads before there is a monitor, it
/// waits for them and comes up to their right; the backend is not asked to
/// look at its connectors for it, and is not told of it as one missing.
#[test]
fn one_comes_up_beside_the_real_ones() {
    fx2_fixture!(fixture, "virtual-beside");
    let state = &mut fixture.state;
    state.rescan_outputs = false;
    arrange(state, vec![tablet(1000)]);
    assert_eq!(at(state, "TABLET"), None, "before the monitors were ready");
    state.monitors_ready();
    assert_eq!(at(state, "TABLET"), Some((1920, 0, 1000, 700)));
    assert_eq!(at(state, "fx2-virtual-beside"), Some((0, 0, 1920, 1080)));
    assert!(!state.rescan_outputs, "no connector of its own to look at");
    assert!(state.arrangement.unmatched(&[]).is_empty());
    let shown = named(state, "TABLET").expect("it is there");
    assert!(state.is_virtual(&shown));
    assert_eq!(
        state.displays_region().map(|region| region.size.w),
        Some(1920),
        "a nested window has no room for it"
    );
    assert_ne!(state.primary_output(), Some(shown));
}

/// Another size in the same place is the same monitor, so its windows stay and
/// a capture of it goes on; a name that is taken makes nothing.
#[test]
fn a_new_mode_resizes_it_where_it_is() {
    fx2_fixture!(fixture, "virtual-resize");
    let state = &mut fixture.state;
    state.monitors_ready();
    arrange(state, vec![tablet(1000)]);
    let first = named(state, "TABLET").expect("made at once");
    arrange(state, vec![tablet(1400)]);
    assert_eq!(named(state, "TABLET"), Some(first.clone()));
    assert_eq!(at(state, "TABLET"), Some((1920, 0, 1400, 700)));
    assert_eq!(first.modes().len(), 1, "the old mode is not one it has");

    let clash = Placement {
        name: "fx2-virtual-resize".to_owned(),
        ..tablet(1000)
    };
    arrange(state, vec![clash]);
    assert_eq!(state.space.outputs().count(), 1, "the real one alone");
}

/// **A window on one comes home when it goes**, and it goes only after the
/// backend has lit what the same arrangement turned on: with the real
/// monitors off for it, there would else be a moment with none at all.
#[test]
fn its_windows_come_home_once_there_is_a_monitor_to_come_home_to() {
    fx2_fixture!(fixture, "virtual-home");
    let (pane, _window) = one_window(&mut fixture);
    let state = &mut fixture.state;
    state.monitors_ready();
    let real = named(state, "fx2-virtual-home").expect("the fixture's monitor");
    let off = Placement {
        enabled: false,
        ..row("fx2-virtual-home")
    };
    arrange(state, vec![off, tablet(1000)]);
    assert!(state.rescan_outputs, "the real one is to be turned off");
    // The backend's part of it.
    state.rescan_outputs = false;
    state.space.unmap_output(&real);
    state.settle_monitors();
    state.displays_rescanned();
    let slot = |state: &Solium| {
        let pane = state.panes.get(pane).expect("the window");
        state.pane_outer(pane)
    };
    assert_eq!(at(state, "TABLET"), Some((0, 0, 1000, 700)));
    assert!(
        slot(state).loc.x < 1000,
        "the window is on the one there is"
    );

    arrange(state, Vec::new());
    assert!(
        named(state, "TABLET").is_some(),
        "nowhere to come home to yet"
    );
    state.space.map_output(&real, (0, 0));
    state.rescan_outputs = false;
    state.settle_monitors();
    state.displays_rescanned();
    assert_eq!(named(state, "TABLET"), None);
    let home = state.space.output_geometry(&real).expect("lit");
    assert!(
        home.contains(slot(state).loc),
        "{:?} is not on {home:?}",
        slot(state)
    );
}

/// A window on the far side of two monitors is on no screen once the virtual
/// one has gone, and is brought back.
#[test]
fn a_window_on_one_that_goes_is_brought_to_a_real_one() {
    fx2_fixture!(fixture, "virtual-rescue");
    let (pane, _window) = one_window(&mut fixture);
    let state = &mut fixture.state;
    state.monitors_ready();
    arrange(state, vec![tablet(1000)]);
    let outer = Rectangle::new((2000, 100).into(), (400, 300).into());
    let now = state.clock.now();
    state.move_pane(
        pane,
        outer,
        outer,
        AnimationSpec::default(),
        now,
        crate::state::Standing::Kept,
    );
    arrange(state, Vec::new());
    let pane = state.panes.get(pane).expect("the window");
    let now = state.pane_outer(pane);
    assert!(now.loc.x + now.size.w <= 1920, "{now:?} was left behind");
}

/// **A capture of a virtual monitor is a pass over that one**, and wakes no
/// display: a stream from it would else draw every monitor at its rate.
#[test]
fn a_capture_of_one_asks_no_display_for_a_frame() {
    fx2_fixture!(fixture, "virtual-owed");
    let state = &mut fixture.state;
    state.monitors_ready();
    arrange(state, vec![tablet(1000)]);
    let shown = named(state, "TABLET").expect("it is there");
    let real = named(state, "fx2-virtual-owed").expect("the fixture's monitor");

    // Its first pass, after which it owes nothing.
    state.take_redraw();
    state.animating = false;
    let now = crate::pacing::monotonic_now();
    assert_eq!(state.virtual_due(now, false), vec![shown.clone()]);
    state.virtual_monitors.passed(&shown, now);
    assert_eq!(state.virtual_wait(false), None);

    state.owe_picture(&shown);
    assert!(!state.redraw, "a display was asked for a frame");
    assert!(state.virtual_wait(false).is_some());
    state.owe_picture(&real);
    assert!(state.redraw);
}

/// **With a display lit beside it and nothing capturing it, a pass over one
/// makes no picture**: a window moving on that display would else have every
/// effect run again at the virtual monitor's refresh, out of the display's
/// own frames. With the display off, nobody else makes them.
#[test]
fn one_nobody_looks_at_has_no_picture_made() {
    fx2_fixture!(fixture, "virtual-unseen");
    let state = &mut fixture.state;
    state.monitors_ready();
    arrange(state, vec![tablet(1000)]);
    let due = vec![named(state, "TABLET").expect("it is there")];
    let real = named(state, "fx2-virtual-unseen").expect("the fixture's monitor");
    assert!(!state.virtual_pictures(&due));
    state.set_power(&real, false);
    assert!(state.virtual_pictures(&due));
}

/// **What lands in a pass over a virtual monitor is drawn where it landed on
/// the display too.** That pass ends the movement for the whole session, and
/// the display's last frame was of it still on its way.
#[test]
fn what_lands_in_its_pass_is_drawn_landed_on_the_display() {
    fx2_fixture!(fixture, "virtual-landed");
    let state = &mut fixture.state;
    state.monitors_ready();
    arrange(state, vec![tablet(1000)]);
    state.animating = true;
    state.redraw = false;
    let now = state.clock.now();
    assert!(!state.settle_virtual(now, false), "nothing moves");
    assert!(state.redraw, "the display keeps the frame before it landed");
    state.redraw = false;
    assert!(!state.settle_virtual(now, false));
    assert!(
        !state.redraw,
        "a pass in which nothing landed asked for one"
    );
}

/// One turned off is passed over, and owes a pass when it is on again.
#[test]
fn one_turned_off_owes_nothing() {
    fx2_fixture!(fixture, "virtual-dark");
    let state = &mut fixture.state;
    state.monitors_ready();
    arrange(state, vec![tablet(1000)]);
    let now = crate::pacing::monotonic_now();
    let shown = named(state, "TABLET").expect("it is there");
    state.set_power(&shown, false);
    assert!(state.virtual_due(now, true).is_empty());
    assert_eq!(state.virtual_wait(true), None);
    state.set_power(&shown, true);
    assert_eq!(state.virtual_due(now, false).len(), 1);
}

/// **The shipped commands, from the program's end**: a monitor is there when
/// the command that added it returns, a word it does not know and a mode that
/// is none are the command's errors and change nothing, `alone` turns off the
/// monitors the configuration names and those it does not, and removing it
/// has them back.
#[test]
fn the_shipped_commands_add_one_and_take_it_away() {
    fx2_fixture!(fixture, "virtual-msg");
    let state = &mut fixture.state;
    let (scripts, path) = scripted("virtual-msg", r#"require("virtual_monitors")"#);
    std::fs::write(
        path.with_file_name("config.lua"),
        r#"return { monitors = { { name = "DP-7", scale = 1 } } }"#,
    )
    .expect("writing the configuration");
    drop(scripts);
    let (scripts, path) = scripted("virtual-msg", r#"require("virtual_monitors")"#);
    state.scripts = Some(scripts);
    state.monitors_ready();

    for (words, why) in [
        (vec!["TABLET"], "say a name and a mode"),
        (vec!["TABLET", "best"], "is not a mode"),
        (vec!["TABLET", "99999x100"], "is not a mode"),
        (vec!["TABLET", "1000x700", "size=2"], "no such setting"),
        (vec!["TABLET", "1000x700", "scale=big"], "not a value"),
        (vec!["TABLET", "1000x700", "x=1.5"], "not a value"),
        (vec!["TABLET", "1000x700", "x=99999999999"], "not a value"),
        (vec!["DP-7", "1000x700"], "already"),
        (vec!["fx2-virtual-msg", "1000x700"], "already"),
    ] {
        let words: Vec<&str> = std::iter::once("virtual-monitor.add")
            .chain(words)
            .collect();
        let refused = msg(state, &path, &words).expect_err("refused");
        assert!(refused.contains(why), "{words:?}: {refused}");
    }
    assert_eq!(state.space.outputs().count(), 1);

    let add = ["virtual-monitor.add", "TABLET", "2000x1400@120"];
    msg(state, &path, &[add.as_slice(), &["scale=2"]].concat()).expect("added");
    assert_eq!(at(state, "TABLET"), Some((1920, 0, 1000, 700)));
    assert!(state.arrangement.enabled("DP-7"));

    msg(state, &path, &[add.as_slice(), &["alone"]].concat()).expect("alone");
    assert!(!state.arrangement.enabled("DP-7"));
    assert!(!state.arrangement.enabled("fx2-virtual-msg"));
    assert!(state.arrangement.enabled("TABLET"));

    msg(state, &path, &["virtual-monitor.remove", "TABLET"]).expect("removed");
    assert!(state.arrangement.enabled("DP-7"));
    assert!(state.arrangement.enabled("fx2-virtual-msg"));
    state.rescan_outputs = false;
    state.displays_rescanned();
    assert_eq!(named(state, "TABLET"), None);
    assert!(msg(state, &path, &["virtual-monitor.remove", "TABLET"]).is_err());
}
