//! Bodies and the frame clock against real windows: what `sol.body` gives a
//! window, `Solium::tick_bodies` moves and a window manager is told.

use super::*;
use crate::script::{AnimationSpec, Command, Outcome};
use smithay::backend::input::{ButtonState, KeyState};

fn ms(of: u64) -> Duration {
    Duration::from_millis(of)
}

/// A desk with `count` windows of 400 by 300, the last one opened on top, each
/// at its `at`, past their openings, and `script` loaded.
fn desk(places: &[(i32, i32)], script: &str) -> (Desk, Vec<u64>) {
    let mut desk = Desk::new();
    let mut ids = Vec::new();
    for at in places {
        let opened = desk.open_surface();
        commit_buffer(&desk.client, &desk.qh, &opened.surface, 400, 300);
        desk.pump();
        let window = desk
            .state
            .panes
            .get(opened.pane)
            .and_then(Pane::client)
            .cloned()
            .expect("its client");
        desk.state.space.map_element(window, *at, false);
        ids.push(opened.pane.get());
    }
    desk.state.space.refresh();
    desk.state.clock.advance(Duration::from_secs(1));
    let now = desk.state.clock.now();
    desk.state.settle(now);
    desk.install(&format!("{script}\n{RUNS}"));
    (desk, ids)
}

/// Run `lua` in the configuration, with the desktop as it is now.
pub(super) fn run(desk: &mut Desk, lua: &str) {
    let scripts = desk.state.scripts.as_ref().expect("the scripts");
    scripts.evaluate(&format!("code = [==[{lua}]==] return ''"));
    desk.state.trigger_relayout();
    assert_eq!(
        desk.state
            .scripts
            .as_ref()
            .map(|scripts| scripts.evaluate("return tostring(code)"))
            .as_deref(),
        Some("nil"),
        "it ran: {lua}"
    );
}

/// What [`run`] hands the configuration, run with its next layout pass.
pub(super) const RUNS: &str = r#"
told = told or {}
sol.on("layout", function()
    if code then
        assert(load(code))()
        code = nil
    end
end)
"#;

/// One pass, `after` the last: whether another is wanted.
fn pass(desk: &mut Desk, after: Duration) -> bool {
    desk.state.clock.advance(after);
    crate::input::operation::end_of_pass(&mut desk.state);
    desk.state.take_redraw();
    let now = desk.state.clock.now();
    desk.state.tick_bodies(now);
    desk.state.settle(now) || desk.state.redraw
}

/// Passes of 4 ms until nothing wants another: how many there were.
fn until_still(desk: &mut Desk) -> u32 {
    for passes in 0..5000 {
        if !pass(desk, ms(4)) {
            return passes;
        }
    }
    panic!("the desktop never slept");
}

fn outer(desk: &Desk, id: u64) -> Rectangle<i32, Logical> {
    let pane = desk.state.panes.by_script_id(id).expect("a pane");
    desk.state.pane_outer(pane)
}

/// How it is drawn now.
fn drawn(desk: &Desk, id: u64) -> present::Frame {
    let pane = desk.state.panes.by_script_id(id).expect("a pane");
    desk.state
        .drawn_at(pane, desk.state.pane_outer(pane), desk.state.clock.now())
}

fn told(desk: &Desk) -> String {
    desk.state
        .scripts
        .as_ref()
        .map(|scripts| scripts.evaluate("return table.concat(told, ';')"))
        .unwrap_or_default()
}

const TELLS: &str = r#"
told = {}
sol.on("bodies", function(list)
    for _, each in ipairs(list) do
        told[#told + 1] = each.did .. " " .. tostring(each.of) .. " "
            .. tostring(each.body or each.wall or each.block or "-")
    end
end)
"#;

pub(super) const FALLS: &str = r#"
sol.world("desk", { gravity = { y = 2000 }, walls = { x = 0, y = 0, w = 1920, h = 1000 } })
"#;

/// **A window given a body falls, lives wherever it has fallen to, and comes
/// to rest**: the pointer finds it where it is drawn on the way, its window
/// manager is told of the floor and of the rest, and once it is still no
/// frame is asked for.
#[test]
fn a_body_falls_to_the_floor_and_the_desktop_sleeps() {
    let (mut desk, ids) = desk(&[(300, 100)], TELLS);
    let id = ids[0];
    run(
        &mut desk,
        &format!("{FALLS} sol.body({id}, {{ world = 'desk' }})"),
    );
    for _ in 0..50 {
        assert!(pass(&mut desk, ms(4)), "it falls by itself");
    }
    let (lives, seen) = (outer(&desk, id), drawn(&desk, id));
    assert!(
        (125..160).contains(&lives.loc.y),
        "part of the way down: {lives:?}"
    );
    assert!((seen.rect.loc.y - f64::from(lives.loc.y)).abs() <= 0.5);
    let foot = (500.0, seen.rect.loc.y + 299.0);
    assert!(
        desk.state
            .window_under(foot.into())
            .is_some_and(|(window, _)| desk.state.window_id(&window) == id),
        "a press at its foot is its own"
    );
    until_still(&mut desk);
    assert_eq!(outer(&desk, id).loc, (300, 700).into(), "on the floor");
    assert!(drawn(&desk, id).is_rest_of(outer(&desk, id)), "and at rest");
    assert_eq!(told(&desk), format!("hit {id} bottom;rest {id} -"));
    assert!(!desk.state.bodies.awake());
}

/// **A window in the hand moves with it, and let go of it is thrown** at the
/// speed of the hand, by the compositor's own drag.
#[test]
fn a_window_let_go_of_goes_on_at_the_speed_of_the_hand() {
    let (mut desk, ids) = desk(&[(200, 200)], "");
    let id = ids[0];
    run(
        &mut desk,
        &format!("sol.body({id}, {{ world = 'desk', drag = 2 }})"),
    );
    until_still(&mut desk);
    let region = crate::monitor::union(&desk.state.space).expect("a monitor");
    move_pointer(&mut desk.state, (250.0, 250.0), 10_000);
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Pressed, 11);
    crate::synth::send_button(&mut desk.state, region, 0x110, ButtonState::Pressed, 12_000);
    for step in 0..40_u32 {
        let x = 250.0 + f64::from(step) * 4.0;
        move_pointer(
            &mut desk.state,
            (x, 250.0),
            13_000 + u64::from(step) * 4_000,
        );
        pass(&mut desk, ms(4));
        let corner = drawn(&desk, id).rect.loc.x;
        assert!(
            (corner - (x - 50.0)).abs() < 0.01,
            "under the hand: {corner}"
        );
    }
    let from = drawn(&desk, id).rect.loc.x;
    crate::synth::send_button(
        &mut desk.state,
        region,
        0x110,
        ButtonState::Released,
        200_000,
    );
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Released, 99);
    pass(&mut desk, ms(4));
    for _ in 0..25 {
        pass(&mut desk, ms(4));
    }
    let gone = drawn(&desk, id).rect.loc.x - from;
    // 1000 pixels a second for a tenth of one, less what the drag took.
    assert!((70.0..115.0).contains(&gone), "thrown {gone}");
    until_still(&mut desk);
    assert!(outer(&desk, id).loc.x > 700, "and coasted on");
}

/// **A press goes to the body that is under the pointer now, and to the place
/// on it that is**, though the pointer has not moved since a window slid
/// under it.
#[test]
fn a_press_goes_to_the_body_under_a_still_pointer() {
    let (mut desk, ids) = desk(&[(200, 200), (1000, 200)], "");
    let _pointer = desk.client.seat_pointer(&desk.qh);
    desk.pump();
    let region = crate::monitor::union(&desk.state.space).expect("a monitor");
    move_pointer(&mut desk.state, (1100.0, 300.0), 10_000);
    desk.pump();
    let right = desk.client.pointer_on.expect("on the right one");
    run(
        &mut desk,
        &format!(
            "for _, id in ipairs({{ {}, {} }}) do sol.body(id, {{ world = 'desk' }}) \
             sol.push(id, {{ x = 1000 }}) end",
            ids[0], ids[1]
        ),
    );
    for _ in 0..50 {
        pass(&mut desk, ms(4));
    }
    desk.pump();
    // 200 on, the right one is past the pointer; further on the left one is
    // under it.
    assert_eq!(desk.client.pointer_on, None, "nothing is there now");
    for _ in 0..150 {
        pass(&mut desk, ms(4));
    }
    crate::synth::send_button(&mut desk.state, region, 0x110, ButtonState::Pressed, 12_000);
    crate::synth::send_button(
        &mut desk.state,
        region,
        0x110,
        ButtonState::Released,
        12_001,
    );
    desk.pump();
    let left = desk.client.clicked_on.last().copied().flatten();
    assert!(left.is_some() && left != Some(right), "{left:?}");
    let seen = drawn(&desk, ids[0]).rect.loc;
    let (x, y) = desk.client.pointer_at.expect("the pointer is on it");
    assert!(
        (x - (1100.0 - seen.x)).abs() < 1.0 && (y - (300.0 - seen.y)).abs() < 1.0,
        "pressed at {x}, {y} of one at {seen:?}"
    );
}

/// **A window that leans is used where it is drawn**: what is pressed is the
/// point of it seen under the pointer, and a corner of its rectangle that it
/// has turned out of is not it.
#[test]
fn a_leaning_body_is_pressed_where_it_is_drawn() {
    let (mut desk, ids) = desk(&[(600, 300)], "");
    let id = ids[0];
    let _pointer = desk.client.seat_pointer(&desk.qh);
    desk.pump();
    run(
        &mut desk,
        &format!(
            "sol.body({id}, {{ world = 'desk', turns = true }}) \
             sol.push({id}, {{ spin = 90 }})"
        ),
    );
    for _ in 0..60 {
        pass(&mut desk, ms(4));
    }
    let frame = drawn(&desk, id);
    let m = frame.matrix.0.map(f64::from);
    assert!(m[1].abs() > 0.2, "it leans: {m:?}");
    let (w, h) = (frame.rect.size.w, frame.rect.size.h);
    let middle = (frame.rect.loc.x + w / 2.0, frame.rect.loc.y + h / 2.0);
    for (x, y) in [(20.0, 20.0), (380.0, 30.0), (200.0, 290.0)] {
        let (u, v) = (x - w / 2.0, y - h / 2.0);
        let at = (
            middle.0 + m[0] * u + m[4] * v,
            middle.1 + m[1] * u + m[5] * v,
        );
        move_pointer(&mut desk.state, at, 20_000);
        desk.pump();
        assert!(desk.client.pointer_on.is_some(), "{x}, {y} is on it");
        let (seen_x, seen_y) = desk.client.pointer_at.expect("the pointer is on it");
        assert!(
            (seen_x - x).abs() < 0.5 && (seen_y - y).abs() < 0.5,
            "{x}, {y} is drawn there and {seen_x}, {seen_y} was told"
        );
    }
    move_pointer(
        &mut desk.state,
        (frame.rect.loc.x + 3.0, frame.rect.loc.y + 3.0),
        30_000,
    );
    desk.pump();
    assert_eq!(desk.client.pointer_on, None, "its corner has turned away");
}

/// **A body given to another world while it is in the hand stays in it**, and
/// is thrown from there, as one dragged to a monitor with a world of its own
/// is.
#[test]
fn a_body_in_the_hand_stays_in_it_into_another_world() {
    let (mut desk, ids) = desk(&[(200, 200)], "");
    let id = ids[0];
    run(&mut desk, &format!("sol.body({id}, {{ world = 'one' }})"));
    let region = crate::monitor::union(&desk.state.space).expect("a monitor");
    move_pointer(&mut desk.state, (250.0, 250.0), 10_000);
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Pressed, 11);
    crate::synth::send_button(&mut desk.state, region, 0x110, ButtonState::Pressed, 12_000);
    for step in 0..40_u32 {
        let x = 250.0 + f64::from(step) * 4.0;
        move_pointer(
            &mut desk.state,
            (x, 250.0),
            13_000 + u64::from(step) * 4_000,
        );
        pass(&mut desk, ms(4));
        if step == 20 {
            run(&mut desk, &format!("sol.body({id}, {{ world = 'two' }})"));
        }
        let corner = drawn(&desk, id).rect.loc.x;
        assert!((corner - (x - 50.0)).abs() < 0.01, "{step}: {corner}");
    }
    let from = drawn(&desk, id).rect.loc.x;
    let up = ButtonState::Released;
    crate::synth::send_button(&mut desk.state, region, 0x110, up, 200_000);
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Released, 99);
    for _ in 0..25 {
        pass(&mut desk, ms(4));
    }
    let gone = drawn(&desk, id).rect.loc.x - from;
    assert!((80.0..115.0).contains(&gone), "thrown {gone}");
}

/// **A button held down with the hand still asks for no frames**, and the
/// window is under the hand when it moves again.
#[test]
fn a_body_in_a_hand_that_is_still_lets_the_desktop_sleep() {
    let (mut desk, ids) = desk(&[(200, 200)], "");
    let id = ids[0];
    run(&mut desk, &format!("sol.body({id}, {{ world = 'desk' }})"));
    let region = crate::monitor::union(&desk.state.space).expect("a monitor");
    move_pointer(&mut desk.state, (250.0, 250.0), 10_000);
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Pressed, 11);
    crate::synth::send_button(&mut desk.state, region, 0x110, ButtonState::Pressed, 12_000);
    pass(&mut desk, ms(4));
    move_pointer(&mut desk.state, (350.0, 250.0), 16_000);
    assert!(until_still(&mut desk) < 200);
    assert!(desk.state.bodies.entries[0].hand.is_some());
    move_pointer(&mut desk.state, (360.0, 250.0), 900_000);
    pass(&mut desk, ms(4));
    assert!((drawn(&desk, id).rect.loc.x - 310.0).abs() < 0.01);
}

/// Two bodies pushed about, and the window over them stays over them.
#[test]
fn bodies_keep_the_stack_as_it_is() {
    let (mut desk, ids) = desk(&[(100, 100), (700, 100), (400, 400)], "");
    let order = |desk: &Desk| -> Vec<u64> {
        desk.state
            .space
            .elements()
            .map(|window| desk.state.window_id(window))
            .collect()
    };
    let before = order(&desk);
    run(
        &mut desk,
        &format!(
            "for _, id in ipairs({{ {}, {} }}) do sol.body(id, {{ world = 'desk', drag = 3 }}) \
             sol.push(id, {{ y = 800 }}) end",
            ids[0], ids[1]
        ),
    );
    for _ in 0..20 {
        pass(&mut desk, ms(4));
        assert_eq!(order(&desk), before);
    }
    assert!(outer(&desk, ids[0]).loc.y > 140, "they did move");
}

/// **A placement takes a window out of its body, and from where it is drawn
/// at the speed it has**: no jump, and no stop.
#[test]
fn a_placed_window_leaves_its_body_with_its_speed() {
    let (mut desk, ids) = desk(&[(200, 200)], "");
    let id = ids[0];
    run(
        &mut desk,
        &format!(
            "sol.body({id}, {{ world = 'desk', turns = true }}) \
             sol.push({id}, {{ x = 1500, spin = 90 }})"
        ),
    );
    for _ in 0..30 {
        pass(&mut desk, ms(4));
    }
    let (before, since) = (drawn(&desk, id), desk.state.clock.now());
    assert!(!before.matrix.is_identity(), "it turns");
    run(
        &mut desk,
        &format!(
            "sol.animate({{ duration = 400, easing = {{ spring = {{}} }} }}) \
             sol.place({id}, {{ x = 1200, y = 200, w = 400, h = 300 }})"
        ),
    );
    assert!(desk.state.bodies.entries.is_empty());
    // The clock goes on by itself while the script runs, and the window with
    // it: a jump is what is left of its way once that is taken off.
    let (after, until) = (drawn(&desk, id), desk.state.clock.now());
    let went = 1500.0 * (until - since).as_secs_f64();
    let off = after.rect.loc.x - before.rect.loc.x;
    assert!(
        (-0.5..went + 0.5).contains(&off),
        "no jump: {off} in the time of {went}"
    );
    let turned = after.matrix.0[1] - before.matrix.0[1];
    assert!(turned.abs() < 0.01, "nor a turn dropped: {turned}");
    desk.state.clock.advance(ms(10));
    let on = drawn(&desk, id).rect.loc.x - after.rect.loc.x;
    assert!((12.0..20.0).contains(&on), "15 pixels in 10 ms, not {on}");
    until_still(&mut desk);
    assert_eq!(outer(&desk, id).loc, (1200, 200).into());
    assert!(drawn(&desk, id).is_rest_of(outer(&desk, id)));
}

/// **One whose application has not drawn yet falls as any other does**, where
/// it is seen to, and the others meet it there.
#[test]
fn one_still_loading_falls_as_well() {
    let (mut desk, _) = desk(&[], "");
    let pane = desk.state.panes.open(Pane::loading(
        "app",
        None,
        Rectangle::new((300, 100).into(), (400, 300).into()),
        std::path::PathBuf::new(),
        None,
        Duration::ZERO,
    ));
    let id = pane.get();
    run(
        &mut desk,
        &format!("{FALLS} sol.body({id}, {{ world = 'desk' }})"),
    );
    let from = outer(&desk, id).loc.y;
    for _ in 0..50 {
        pass(&mut desk, ms(4));
    }
    let gone = outer(&desk, id).loc.y - from;
    assert!((30..70).contains(&gone), "it has fallen {gone}");
    until_still(&mut desk);
    let place = outer(&desk, id);
    assert_eq!(place.loc.y + place.size.h, 1000);
}

/// **A body goes on at its speed while its window is held for an answer**, as
/// one that has just arrived is until its application draws the size it was
/// given.
#[test]
fn a_body_goes_on_while_its_client_draws() {
    let (mut desk, ids) = desk(&[(200, 200)], "");
    let id = ids[0];
    run(
        &mut desk,
        &format!("sol.body({id}, {{ world = 'desk' }}) sol.push({id}, {{ x = 800 }})"),
    );
    let held = desk.state.panes.by_script_id(id).expect("a pane");
    let (pane, client) = (held.id(), held.client().cloned().expect("its client"));
    let now = desk.state.clock.now();
    desk.state.hold_arrival(pane, &client, now);
    assert!(desk.state.holding_resize(pane));
    let from = outer(&desk, id).loc.x;
    for _ in 0..25 {
        pass(&mut desk, ms(4));
    }
    let gone = outer(&desk, id).loc.x - from;
    assert!(
        (75..100).contains(&gone),
        "800 a second for a tenth: {gone}"
    );
}

/// A body taken away slows to a stop where its speed takes it, inside the
/// walls.
#[test]
fn a_body_taken_away_coasts_to_a_stop() {
    for (speed, lands) in [(900, 280..320), (90_000, 1520..1521)] {
        let (mut desk, ids) = desk(&[(200, 200)], "");
        let id = ids[0];
        run(
            &mut desk,
            &format!(
                "sol.world('desk', {{ walls = {{ x = 0, y = 0, w = 1920, h = 1080 }} }}) \
                 sol.body({id}, {{ world = 'desk' }}) sol.push({id}, {{ x = {speed} }}) \
                 sol.animate({{ duration = 300, easing = 'outCubic' }}) sol.body_gone({id})"
            ),
        );
        let first = drawn(&desk, id).rect.loc.x;
        assert!((first - 200.0).abs() < 60.0, "from where it was: {first}");
        until_still(&mut desk);
        let x = outer(&desk, id).loc.x;
        assert!(lands.contains(&x), "pushed at {speed} it stopped at {x}");
        assert!(desk.state.bodies.entries.is_empty());
    }
}

/// **A window covering its monitor is no body, and is one again after**,
/// where it was.
#[test]
fn a_fullscreen_window_is_out_of_its_world() {
    let (mut desk, ids) = desk(&[(300, 100)], "");
    let id = ids[0];
    run(
        &mut desk,
        &format!("{FALLS} sol.body({id}, {{ world = 'desk' }})"),
    );
    for _ in 0..20 {
        pass(&mut desk, ms(4));
    }
    let window = desk
        .state
        .panes
        .by_script_id(id)
        .and_then(Pane::client)
        .cloned()
        .expect("a client");
    desk.state.toggle_fullscreen(&window);
    desk.pump();
    for _ in 0..50 {
        pass(&mut desk, ms(4));
    }
    assert_eq!(outer(&desk, id).loc, (0, 0).into(), "it does not fall");
    assert!(!desk.state.bodies.entries[0].inside);
    desk.state.toggle_fullscreen(&window);
    desk.pump();
    until_still(&mut desk);
    assert!(desk.state.bodies.entries[0].inside);
    let place = outer(&desk, id);
    assert_eq!(place.loc.y + place.size.h, 1000, "back, it falls the rest");
}

/// **What a window manager that went had in the air goes on**, lands, and is
/// an ordinary window; what the one in its place says anew is its own.
#[test]
fn bodies_outlive_the_window_manager_that_made_them() {
    let (mut desk, ids) = desk(&[(300, 100), (1000, 100)], "");
    let bodies = format!(
        "{FALLS} sol.body({}, {{ world = 'desk' }}) sol.body({}, {{ world = 'desk' }})",
        ids[0], ids[1]
    );
    run(&mut desk, &bodies);
    for _ in 0..30 {
        pass(&mut desk, ms(4));
    }
    let speed = |desk: &Desk, id| {
        let entry = desk.state.bodies.find(&crate::bodies::Of::Window(id))?;
        desk.state.bodies.state(entry).map(|state| state.speed.y)
    };
    let falling = speed(&desk, ids[0]).expect("a body");
    let now = desk.state.clock.now();
    desk.state.bodies.orphan(now);
    run(
        &mut desk,
        &format!("{FALLS} sol.body({}, {{ world = 'desk' }})", ids[0]),
    );
    pass(&mut desk, ms(4));
    let on = speed(&desk, ids[0]).expect("taken on");
    assert!(on >= falling, "it goes on falling: {falling} then {on}");
    assert!(speed(&desk, ids[1]).is_some(), "and so does the other");
    until_still(&mut desk);
    assert_eq!(outer(&desk, ids[0]).loc, (300, 700).into());
    assert_eq!(outer(&desk, ids[1]).loc, (1000, 700).into());
    assert!(speed(&desk, ids[0]).is_some());
    assert!(speed(&desk, ids[1]).is_none(), "nobody's, it is a window");
}

/// One that falls for ever with nobody to catch it is put on a monitor.
#[test]
fn a_body_nobody_has_is_not_lost() {
    let (mut desk, ids) = desk(&[(300, 100)], "");
    let id = ids[0];
    run(
        &mut desk,
        &format!(
            "sol.world('desk', {{ gravity = {{ y = 3000 }} }}) \
             sol.body({id}, {{ world = 'desk' }})"
        ),
    );
    let now = desk.state.clock.now();
    desk.state.bodies.orphan(now);
    until_still(&mut desk);
    let place = outer(&desk, id);
    assert!(
        (0..=1080).contains(&(place.loc.y + place.size.h / 2)),
        "{place:?}"
    );
    assert!(desk.state.bodies.idle(), "and nothing of it is kept");
}

/// **A group's body carries its members**, and taken away the group stays
/// where that had it going.
#[test]
fn a_groups_body_carries_its_windows() {
    let (mut desk, ids) = desk(&[(300, 100)], "");
    let id = ids[0];
    run(
        &mut desk,
        &format!(
            "sol.group('pair', {{ windows = {{ {id} }} }}) \
             sol.body('pair', {{ world = 'desk', rect = {{ x = 300, y = 100, w = 400, h = 300 }}, \
             drag = 4 }}) sol.push('pair', {{ x = 400 }})"
        ),
    );
    for _ in 0..25 {
        pass(&mut desk, ms(4));
    }
    let x = drawn(&desk, id).rect.loc.x;
    assert!((325.0..345.0).contains(&x), "carried to {x}");
    assert_eq!(outer(&desk, id).loc, (300, 100).into(), "it lives on there");
    run(
        &mut desk,
        "sol.animate({ duration = 200 }) sol.body_gone('pair')",
    );
    let after = drawn(&desk, id).rect.loc.x;
    assert!((after - x).abs() < 2.0, "no jump: {x} then {after}");
    until_still(&mut desk);
    let last = drawn(&desk, id).rect.loc.x;
    assert!(
        last > x + 5.0 && last < x + 40.0,
        "{x} came to rest at {last}"
    );
}

/// **A window manager that asks for a monitor's frames is told of each, with
/// when it will be seen, for as long as it asks**, and what it places for one
/// is in it, both windows of an answer or neither.
#[test]
fn a_frame_clock_tells_each_frame_and_stops() {
    let (mut desk, ids) = desk(
        &[(100, 100), (600, 100)],
        r#"
        told = {}
        sol.on("frame_coming", function(frame)
            told[#told + 1] = frame.number
            last = frame.at
            interval = frame.interval
            for _, window in ipairs(sol.windows()) do
                sol.place(window.id, { x = window.x, y = 100 + frame.number, w = 400, h = 300 })
            end
            if frame.number == 3 then sol.frame_clock(false) end
        end)
        "#,
    );
    let output = desk.state.space.outputs().next().cloned().expect("one");
    let frame = |desk: &mut Desk| {
        desk.state.take_redraw();
        desk.state.hear_for_frame();
        let now = desk.state.clock.now();
        desk.state.tick_bodies(now);
        desk.state.frame_drawn(&output, ms(8), ms(4));
        desk.state.redraw
    };
    assert!(
        !frame(&mut desk),
        "nobody asked, and nothing is drawn for it"
    );
    assert_eq!(told(&desk), "");
    run(&mut desk, "sol.frame_clock(true)");
    for number in 1..=3 {
        let now = desk.state.clock.now().as_secs_f64() * 1e3;
        let more = frame(&mut desk);
        let at: f64 = evaluated(&desk, "return tostring(last)");
        assert!((7.9..20.0).contains(&(at - now)), "seen {} ms on", at - now);
        for id in &ids {
            assert_eq!(outer(&desk, *id).loc.y, 100 + number, "all of it or none");
        }
        assert!(more, "the next frame is drawn");
    }
    assert!((evaluated(&desk, "return tostring(interval)") - 4.0).abs() < 1e-9);
    desk.state.take_redraw();
    assert!(!frame(&mut desk), "and none once it has stopped asking");
    assert_eq!(told(&desk), "1;2;3");
}

/// Nested, where a pass is a millisecond and nothing waits for the host, a
/// frame is told once in each of the host's, evenly.
#[test]
fn a_frame_clock_nested_keeps_to_the_refresh() {
    let (mut desk, _) = desk(
        &[],
        r#"
        told = {}
        sol.on("frame_coming", function(frame)
            local late = last and frame.at - last - 10 or 0
            told[#told + 1] = (late > -0.01 and late < 0.01) and "even" or tostring(late)
            last = frame.at
        end)
        "#,
    );
    let output = desk.state.space.outputs().next().cloned().expect("one");
    run(&mut desk, "sol.frame_clock(true)");
    let from = desk.state.clock.now();
    while desk.state.clock.now() < from + ms(95) {
        desk.state.take_redraw();
        desk.state.frame_passed(&output, ms(10));
        desk.state.hear_for_frame();
        assert!(desk.state.redraw);
        desk.state.clock.advance(ms(1));
    }
    let told = told(&desk);
    assert!((9..=10).contains(&told.split(';').count()), "{told}");
    assert!(told.split(';').all(|each| each == "even"), "{told}");
}

fn evaluated(desk: &Desk, lua: &str) -> f64 {
    desk.state
        .scripts
        .as_ref()
        .and_then(|scripts| scripts.evaluate(lua).parse().ok())
        .expect("a number")
}

/// A `body` question is answered from the desktop the batch is about.
#[test]
fn a_body_is_read_back() {
    let (mut desk, ids) = desk(&[(300, 100)], "");
    let id = ids[0];
    run(
        &mut desk,
        &format!("sol.body({id}, {{ world = 'desk' }}) sol.push({id}, {{ x = 200 }})"),
    );
    pass(&mut desk, ms(100));
    run(
        &mut desk,
        &format!(
            "local state = sol.body_state({id}) \
             told = {{ math.floor(state.speed_x + 0.5), tostring(state.resting), \
             state.x > 510 and state.x < 540, tostring(sol.body_state('none')) }} \
             told[3] = tostring(told[3])"
        ),
    );
    assert_eq!(told(&desk), "200;false;true;nil");
}

/// With no bodies, a pass does nothing of it and a window is drawn as ever.
#[test]
fn with_no_bodies_there_is_nothing_to_do() {
    let (mut desk, ids) = desk(&[(300, 100)], "");
    assert!(desk.state.bodies.idle());
    until_still(&mut desk);
    assert!(!pass(&mut desk, ms(4)));
    assert!(drawn(&desk, ids[0]).is_rest_of(outer(&desk, ids[0])));
    // Nor is a command for what is not there anything.
    desk.state.apply(Outcome {
        commands: vec![Command::BodyGone {
            of: crate::bodies::Of::Window(ids[0]),
            animation: AnimationSpec {
                duration: ms(100),
                easing: present::Curve::OutCubic,
            },
        }],
        ..Outcome::default()
    });
    assert!(desk.state.bodies.idle());
}
