//! `effects.on` (#197): what the compositor plays on a window as it opens,
//! closes, moves and changes size, and a deform aimed at nothing.

use super::*;
use crate::present::{Anchor, Plays};
use crate::render::Planned;

/// A desk with the shipped effects and `sol.effects` given `lua`, compiled as
/// a frame between would have.
fn desk(lua: &str) -> Desk {
    let mut desk = Desk::new();
    fixture_effects(&mut desk.state);
    plays(&mut desk, lua);
    desk
}

fn plays(desk: &mut Desk, lua: &str) {
    apply_effects_lua(&mut desk.state, lua);
    desk.state
        .effects
        .compile_pending(&mut crate::effect::host::tests::Refusing);
}

fn ms(of: u64) -> Duration {
    Duration::from_millis(of)
}

/// How `pane` is drawn `after` the desk's clock.
fn drawn(desk: &Desk, pane: crate::pane::PaneId, after: Duration) -> present::Frame {
    let outer = desk.state.pane_outer_of(pane).expect("a pane");
    desk.state
        .drawn_id_at(pane, outer, desk.state.clock.now() + after)
}

/// What plays on it, and how far it is.
fn playing(desk: &Desk, pane: crate::pane::PaneId, after: Duration) -> Option<(Plays, f64)> {
    drawn(desk, pane, after)
        .deform
        .map(|deform| (deform.effect.plays, deform.effect.progress))
}

/// What `prepare` makes of it now.
fn planned(desk: &mut Desk, pane: crate::pane::PaneId) -> Planned {
    desk.state
        .effects
        .compile_pending(&mut crate::effect::host::tests::Refusing);
    let outer = desk.state.pane_outer_of(pane).expect("a pane");
    let now = desk.state.clock.now();
    crate::render::plan_warp(
        &mut desk.state,
        &mut crate::effect::host::tests::Refusing,
        pane,
        outer,
        1.0,
        now,
    )
}

/// `after` has gone by, and the frame then has settled.
fn later(desk: &mut Desk, after: Duration) -> bool {
    desk.state.clock.advance(after);
    let now = desk.state.clock.now();
    let animating = desk.state.settle(now);
    desk.pump();
    animating
}

/// The desk's events, with every `close_landed` among them.
const LANDED: &str =
    "\nsol.on('close_landed', function(id) events[#events + 1] = 'landed ' .. id end)";

/// Whether the client of `opened` has been sent its close.
fn asked(desk: &Desk, pane: crate::pane::PaneId) -> bool {
    desk.state
        .panes
        .get(pane)
        .is_some_and(|held| held.asked_at().is_some())
}

/// **A deform with no `to` is aimed at the window itself** (#197): drawn
/// through its mesh where the window is, wherever that is, and held there.
#[test]
fn a_deform_with_no_to_is_aimed_at_the_window_itself() {
    let mut desk = desk("{}");
    let pane = desk.open_surface().pane;
    land(&mut desk);
    let command = |lua: &str| crate::script::Command::Present {
        id: pane.get(),
        rect: None,
        opacity: None,
        client_opacity: None,
        matrix: None,
        deform: Some(crate::script::deform_for_test(lua)),
        z: 0.0,
        pivot: (0.5, 0.5),
        animation: crate::script::AnimationSpec {
            duration: Duration::ZERO,
            easing: present::Curve::OutCubic,
        },
        channels: None,
    };
    desk.state.apply(crate::script::Outcome {
        commands: vec![command(
            "{ effect = 'curve', axis = 'right', amount = 60, perspective = 800 }",
        )],
        ..Default::default()
    });
    let frame = drawn(&desk, pane, ms(5000));
    let deform = frame.deform.expect("held bent");
    assert_eq!(deform.anchor, Anchor::Own);
    assert_eq!(deform.effect.lens, 800.0);
    assert_eq!(deform.effect.axis, solium_effects::Axis::Right);
    let aimed = desk
        .state
        .aimed_at_for(pane, &frame)
        .expect("it has an aim");
    assert_eq!(aimed.to, frame.rect, "the window's own rectangle");
    assert!(matches!(
        planned(&mut desk, pane),
        Planned::Warp { grid: Some(_), .. }
    ));
}

/// **An opening plays from all of its effect to none**, from its first frame
/// and at the window's own size and opacity, and then the window is drawn as
/// any other. With nothing configured the plain opening is the same as ever.
#[test]
fn an_opening_plays_from_all_of_its_effect_to_none() {
    let mut desk = desk("{ on = { open = { 'burn', duration = 400, easing = 'linear' } } }");
    desk.install(RECORDER);
    let opened = desk.open_surface();
    let pane = opened.pane;
    let (kind, far) = playing(&desk, pane, Duration::ZERO).expect("it opens through it");
    assert_eq!(kind, Plays::Open);
    assert!(far > 0.9, "from all of it: {far}");
    let half = drawn(&desk, pane, ms(200));
    let effect = half.deform.expect("under way").effect;
    assert!((effect.progress - 0.5).abs() < 0.06, "{}", effect.progress);
    assert_eq!((effect.direction, half.opacity), (1.0, 1.0));
    assert!(matches!(
        planned(&mut desk, pane),
        Planned::Warp { grid: Some(_), .. }
    ));
    assert!(playing(&desk, pane, ms(401)).is_none_or(|(_, at)| at == 0.0));
    later(&mut desk, ms(500));
    assert!(matches!(planned(&mut desk, pane), Planned::Flat));
    assert_eq!(desk.events(), format!("open {}", pane.get()));
}

/// **A layout opening a window elsewhere keeps its effect**: tiled as it
/// opens, the effect plays on over the tile and is not begun again.
#[test]
fn a_layout_opening_a_window_elsewhere_keeps_its_effect() {
    let mut desk = desk("{ on = { open = { 'burn', duration = 400 } } }");
    let first = desk.open_surface();
    desk.arrange("tiling", "");
    let second = desk.open_surface();
    let (kind, _) = playing(&desk, second.pane, ms(50)).expect("it opens through it");
    assert_eq!(kind, Plays::Open);
    let slot = desk.placed(second.pane);
    let there = drawn(&desk, second.pane, ms(399)).rect;
    assert!(
        (there.loc.x - f64::from(slot.loc.x)).abs() < 2.0
            && (there.size.w - f64::from(slot.size.w)).abs() < 2.0,
        "over its tile: {there:?} {slot:?}"
    );
    let _ = first;
}

/// **A close plays its effect and asks when the plain one would**: the layout
/// reflows on the frame it is pressed, the application is asked at 190 ms as
/// ever with the effect still going, and the close lands when the effect has.
/// A shorter effect asks as it ends.
#[test]
fn a_close_plays_its_effect_and_asks_when_the_plain_one_would() {
    let mut desk = desk("{ on = { close = { 'burn', duration = 600, easing = 'linear' } } }");
    let (dying, staying) = (desk.open_surface(), desk.open_surface());
    desk.arrange("tiling", "");
    let recorder = format!("require(\"modes\")\nrequire(\"tiling\")\n{RECORDER}{LANDED}");
    desk.install(&recorder);
    assert!(desk.state.trigger("super+t"));
    land(&mut desk);
    let before = desk.placed(staying.pane);
    desk.state.close_pane(dying.pane);
    assert_ne!(
        desk.placed(staying.pane),
        before,
        "the layout has the space at once"
    );
    assert_eq!(
        playing(&desk, dying.pane, ms(300)).map(|(kind, at)| (kind, (at * 10.0).round())),
        Some((Plays::Close, 5.0))
    );
    later(&mut desk, ms(180));
    assert!(!asked(&desk, dying.pane));
    later(&mut desk, ms(15));
    assert!(asked(&desk, dying.pane), "asked 190 ms in");
    assert!(
        !desk.events().contains("landed"),
        "and it has not landed: {}",
        desk.events()
    );
    assert!(drawn(&desk, dying.pane, Duration::ZERO).shows());
    later(&mut desk, ms(420));
    assert!(
        desk.events()
            .ends_with(&format!("landed {}", dying.pane.get())),
        "{}",
        desk.events()
    );
    assert!(
        !drawn(&desk, dying.pane, Duration::ZERO).shows(),
        "held gone"
    );

    plays(&mut desk, "{ on = { close = { 'burn', duration = 60 } } }");
    desk.state.close_pane(staying.pane);
    later(&mut desk, ms(65));
    assert!(
        asked(&desk, staying.pane),
        "a short one is asked as it ends"
    );
}

/// **A closing's effect plays on in front and takes no press**: asked, with
/// the keyboard gone to the window that grew into its place, the window still
/// burning is drawn over that one, a press there is that one's, and once its
/// client has gone its last picture stays where it was in the stack.
#[test]
fn a_closing_effect_plays_on_in_front_and_takes_no_press() {
    let mut desk = desk("{ on = { close = { 'burn', duration = 900 } } }");
    let (staying, dying) = (desk.open_surface(), desk.open_surface());
    desk.arrange("tiling", "");
    land(&mut desk);
    let at = desk.placed(dying.pane).to_f64();
    let middle: Point<f64, Logical> =
        (at.loc.x + at.size.w / 2.0, at.loc.y + at.size.h / 2.0).into();
    desk.state.close_pane(dying.pane);
    desk.pump();
    desk.answer(&staying);
    later(&mut desk, ms(200));
    assert!(asked(&desk, dying.pane), "the premise");
    later(&mut desk, ms(300));
    assert_eq!(desk.focused(), staying.pane);
    assert!(
        above(&mut desk.state, dying.pane, staying.pane),
        "still burning in front"
    );
    let under = desk
        .state
        .window_under(middle)
        .and_then(|(window, _)| desk.state.panes.id_of(&window));
    assert_eq!(
        under,
        Some(staying.pane),
        "what it burns over has the press"
    );
    dying.toplevel.destroy();
    desk.pump();
    assert!(
        above(&mut desk.state, dying.pane, staying.pane),
        "and its last picture too"
    );
}

/// **A refused close plays its effect back**: given back after the grace, the
/// window comes in through the effect it left by, from all of it to none.
#[test]
fn a_refused_close_plays_its_effect_back() {
    let mut desk = desk("{ on = { close = { 'burn', duration = 400, easing = 'linear' } } }");
    desk.install(RECORDER);
    let pane = desk.open_surface().pane;
    land(&mut desk);
    desk.state.close_pane(pane);
    later(&mut desk, ms(200));
    assert!(asked(&desk, pane), "the premise");
    later(&mut desk, ms(300));
    desk.refuse();
    assert!(desk.events().ends_with(&format!("refused {}", pane.get())));
    let (kind, at) = playing(&desk, pane, ms(200)).expect("the same effect");
    assert_eq!(kind, Plays::Close);
    assert!(
        (at - 0.5).abs() < 0.06,
        "half of it after half its time: {at}"
    );
    assert!(playing(&desk, pane, ms(450)).is_none_or(|(_, at)| at == 0.0));
    later(&mut desk, ms(500));
    assert!(matches!(planned(&mut desk, pane), Planned::Flat));
}

/// **A window that closes itself plays its closing**, the configured one,
/// whole, from its last picture, and is gone when it ends and not at the
/// plain fade's 190 ms.
#[test]
fn a_window_that_closes_itself_plays_its_closing() {
    let mut desk = desk("{ on = { close = { 'burn', duration = 500, easing = 'linear' } } }");
    let opened = desk.open_surface();
    let pane = opened.pane;
    land(&mut desk);
    opened.toplevel.destroy();
    desk.pump();
    assert_eq!(
        playing(&desk, pane, ms(250)).map(|(kind, at)| (kind, (at * 10.0).round())),
        Some((Plays::Close, 5.0))
    );
    let captured = crate::render::captured(&desk.state, pane, None).map(|(what, _)| what);
    assert_eq!(captured, Some(crate::render::Captured::Remains));
    assert!(matches!(planned(&mut desk, pane), Planned::Warp { .. }));
    later(&mut desk, ms(400));
    assert!(desk.state.panes.get(pane).is_some(), "still burning");
    later(&mut desk, ms(110));
    assert!(desk.state.panes.get(pane).is_none(), "and gone");
}

/// **A client that goes mid-effect leaves on that effect**: asked at 190 ms
/// of 600 and gone at 250, its window burns on from where it was to the end.
#[test]
fn a_client_that_goes_mid_effect_leaves_on_that_effect() {
    let mut desk = desk("{ on = { close = { 'burn', duration = 600, easing = 'linear' } } }");
    let opened = desk.open_surface();
    let pane = opened.pane;
    land(&mut desk);
    desk.state.close_pane(pane);
    later(&mut desk, ms(200));
    assert!(asked(&desk, pane), "the premise");
    later(&mut desk, ms(50));
    let (_, before) = playing(&desk, pane, Duration::ZERO).expect("under way");
    opened.toplevel.destroy();
    desk.pump();
    let (_, after) = playing(&desk, pane, Duration::ZERO).expect("still under way");
    assert!(
        (after - before).abs() < 0.05,
        "no jump: {before} to {after}"
    );
    let held = desk
        .state
        .panes
        .get(pane)
        .expect("its window is still here");
    assert!(held.ghost() && present::through_effect(held));
    later(&mut desk, ms(300));
    assert!(
        desk.state.panes.get(pane).is_some(),
        "until the effect ends"
    );
    later(&mut desk, ms(60));
    assert!(desk.state.panes.get(pane).is_none());
}

/// **A close whose shader fails plays the plain fade**: one that never
/// compiled from the start, as if it were not configured, and one whose
/// folder changed under it from where it was.
#[test]
fn a_close_whose_shader_fails_plays_the_plain_fade() {
    let mut desk = desk("{ on = { close = 'fail-compile' } }");
    let pane = desk.open_surface().pane;
    land(&mut desk);
    desk.state.close_pane(pane);
    let half = drawn(&desk, pane, present::CLOSING / 2);
    assert!(half.deform.is_none() && half.opacity > 0.1 && half.opacity < 0.9);

    plays(
        &mut desk,
        "{ on = { close = { 'burn', duration = 1000, easing = 'linear' } } }",
    );
    let pane = desk.open_surface().pane;
    land(&mut desk);
    desk.state.close_pane(pane);
    later(&mut desk, ms(500));
    assert!(matches!(planned(&mut desk, pane), Planned::Warp { .. }));
    // Its program goes, as a reload of an edited folder has it.
    desk.state.effects = crate::effect::host::Host::new(crate::effect::host::Library::with(
        None,
        std::path::PathBuf::from("/nowhere"),
    ));
    assert!(matches!(planned(&mut desk, pane), Planned::Flat));
    let now = drawn(&desk, pane, Duration::ZERO);
    assert!(
        now.deform.is_none() && (now.opacity - 0.5).abs() < 0.06,
        "as far gone as the effect was: {}",
        now.opacity
    );
    let lands = desk.state.panes.get(pane).and_then(Pane::lands_at);
    assert!(
        lands.is_some_and(|at| at < desk.state.clock.now() + present::CLOSING),
        "and it lands as the fade does: {lands:?}"
    );
}

/// **An effect that is not there plays the plain fade**, and the overlay says
/// so, as it does of one whose params do not bind and one with nothing to
/// draw a window with.
#[test]
fn an_effect_that_is_not_there_plays_the_plain_fade() {
    for (link, says) in [
        ("'nothing-here'", "nothing-here"),
        ("{ 'burn', grian = 4 }", "effects.on.close, `burn`"),
        ("'blur'", "effects.on.close, `blur`"),
    ] {
        let mut desk = desk(&format!("{{ on = {{ close = {link} }} }}"));
        assert!(
            desk.state
                .effects
                .problems()
                .iter()
                .any(|problem| problem.message.contains(says) || problem.effect == says),
            "{link}: {:?}",
            desk.state.effects.problems()
        );
        let pane = desk.open_surface().pane;
        land(&mut desk);
        desk.state.close_pane(pane);
        let half = drawn(&desk, pane, present::CLOSING / 2);
        assert!(half.deform.is_none() && half.opacity < 0.9, "{link}");
    }
}

/// **An event is matched per window**, as a rule is: the later entry wins,
/// and `false` in one is the plain motion for those windows.
#[test]
fn an_event_is_matched_per_window() {
    let mut desk = desk(
        "{ on = { close = { \
            { effect = 'burn' }, \
            { match = { title = 'plain' }, effect = false }, \
            { match = { title = 'paper' }, effect = { 'fold', panels = 2 } } } } }",
    );
    let fold = desk.state.effects.upcoming("fold");
    let burn = desk.state.effects.upcoming("burn");
    for (title, expected) in [("plain", None), ("paper", fold), ("any", burn)] {
        let opened = desk.open_surface();
        opened.toplevel.set_title(title.to_owned());
        desk.pump();
        land(&mut desk);
        desk.state.close_pane(opened.pane);
        let effect = drawn(&desk, opened.pane, ms(50))
            .deform
            .map(|deform| deform.effect.effect);
        assert_eq!(effect, expected, "{title}");
    }
}

/// **An effect of pixels alone has a flat grid**: one cell, the window where
/// it is grown by the room the effect draws in.
#[test]
fn an_effect_of_pixels_alone_has_a_flat_grid() {
    let mut desk = desk("{ on = { close = { 'burn', bleed = 30, duration = 1000 } } }");
    let pane = desk.open_surface().pane;
    land(&mut desk);
    let outer = desk.state.pane_outer_of(pane).expect("a pane").to_f64();
    desk.state.close_pane(pane);
    later(&mut desk, ms(100));
    let Planned::Warp {
        grid: Some(grid), ..
    } = planned(&mut desk, pane)
    else {
        panic!("not warped");
    };
    assert_eq!((grid.cols, grid.rows), (1, 1));
    let (left, top) = (outer.loc.x - 30.0, outer.loc.y - 30.0);
    let (right, bottom) = (left + outer.size.w + 60.0, top + outer.size.h + 60.0);
    for (at, want) in grid
        .points
        .iter()
        .zip([left, top, right, top, left, bottom, right, bottom])
    {
        assert!((at - want).abs() < 1e-6, "{:?}", grid.points);
    }
}

/// **A size change crossfades and waits for no commit**: from all of the
/// picture from before, which is asked for once, to none as the glide lands,
/// though the client never drew at its new size. A change of place alone
/// crossfades nothing.
#[test]
fn a_size_change_crossfades_and_waits_for_no_commit() {
    let mut desk = desk("{ on = { resize = 'crossfade' } }");
    let (first, second) = (desk.open_surface(), desk.open_surface());
    desk.arrange("tiling", "");
    desk.answer(&first);
    land(&mut desk);
    let was = desk.placed(first.pane);
    second.toplevel.destroy();
    desk.pump();
    assert_ne!(desk.placed(first.pane).size, was.size, "the premise");
    let (kind, at) = playing(&desk, first.pane, Duration::ZERO).expect("it crossfades");
    assert_eq!(kind, Plays::Resize);
    assert!(at > 0.9, "from the picture from before: {at}");
    let swap = desk
        .state
        .panes
        .get(first.pane)
        .and_then(Pane::swap)
        .expect("a size change");
    assert!(swap.wanted());
    assert_eq!(swap.was(), was.size);
    let later_on = playing(&desk, first.pane, ms(60)).expect("still").1;
    assert!(later_on < at);
    assert!(later(&mut desk, ms(20)), "it asks for frames");
    later(&mut desk, ms(2000));
    assert_eq!(playing(&desk, first.pane, Duration::ZERO), None);
    assert!(
        desk.state
            .panes
            .get(first.pane)
            .is_some_and(|held| held.swap().is_none()),
        "and nothing of it is kept"
    );
}

/// A window dragged by the pointer, its effect the shipped `cloth`.
fn dragged(more: &str) -> (Desk, crate::pane::PaneId) {
    let mut desk = desk(&format!("{{ on = {{ move = {{ 'cloth'{more} }} }} }}"));
    let opened = desk.open_surface();
    commit_buffer(&desk.client, &desk.qh, &opened.surface, 400, 300);
    desk.pump();
    let window = desk
        .state
        .panes
        .get(opened.pane)
        .and_then(Pane::client)
        .cloned()
        .expect("a client");
    desk.state
        .space
        .map_element(window.clone(), (200, 200), false);
    land(&mut desk);
    (desk, opened.pane)
}

/// Super and the left button down at `at`.
fn take(desk: &mut Desk, at: (f64, f64)) {
    use smithay::backend::input::{ButtonState, KeyState};
    move_pointer(&mut desk.state, at, 10_000);
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Pressed, 11);
    let region = crate::monitor::union(&desk.state.space).expect("a monitor");
    crate::synth::send_button(&mut desk.state, region, 0x110, ButtonState::Pressed, 12_000);
}

fn release(desk: &mut Desk) {
    use smithay::backend::input::{ButtonState, KeyState};
    let region = crate::monitor::union(&desk.state.space).expect("a monitor");
    crate::synth::send_button(
        &mut desk.state,
        region,
        0x110,
        ButtonState::Released,
        90_000,
    );
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Released, 99);
}

/// One pass, `after` the last.
fn pass(desk: &mut Desk, after: Duration) -> bool {
    desk.state.clock.advance(after);
    let now = desk.state.clock.now();
    let animating = desk.state.settle(now);
    desk.state.sway(now);
    animating
}

/// **A dragged window lags about the pointer and settles**: held, it is at
/// rest and asks for no frame; moved, it is told where it is held and a lag
/// behind the way it goes; let go of, it settles and nothing of it is kept.
#[test]
fn a_dragged_window_lags_about_the_pointer_and_settles() {
    let (mut desk, pane) = dragged("");
    take(&mut desk, (300.0, 230.0));
    pass(&mut desk, ms(4));
    pass(&mut desk, ms(4));
    assert_eq!(playing(&desk, pane, Duration::ZERO), None, "held still");
    assert!(
        !pass(&mut desk, ms(4)),
        "a window held and not moved asks for no frame"
    );
    for step in 1..=20_u32 {
        move_pointer(
            &mut desk.state,
            (300.0 + 8.0 * f64::from(step), 230.0),
            12_000 + u64::from(step) * 4_000,
        );
        pass(&mut desk, ms(4));
    }
    let effect = drawn(&desk, pane, Duration::ZERO)
        .deform
        .expect("it lags")
        .effect;
    assert_eq!(effect.plays, Plays::Move);
    let outer = desk.state.pane_outer_of(pane).expect("a pane").to_f64();
    let held = (
        outer.loc.x + outer.size.w * effect.grab.0,
        outer.loc.y + outer.size.h * effect.grab.1,
    );
    assert!(
        (held.0 - 460.0).abs() < 1.0 && (held.1 - 230.0).abs() < 1.0,
        "held under the pointer: {held:?}"
    );
    assert!(
        effect.lag.0 < -20.0 && effect.lag.1.abs() < 1e-6,
        "behind: {:?}",
        effect.lag
    );
    release(&mut desk);
    let mut passes = 0;
    while pass(&mut desk, ms(4)) {
        passes += 1;
        assert!(passes < 400, "it never settles");
    }
    pass(&mut desk, ms(4));
    assert!(passes > 10, "it settles and does not stop dead");
    assert_eq!(playing(&desk, pane, Duration::ZERO), None);
    assert!(
        desk.state
            .panes
            .get(pane)
            .is_some_and(|held| held.sway().is_none())
    );
}

/// **A gliding window sways only when asked to**: a layout's glide moves a
/// window with `glide = true` through its effect, about its middle, and
/// leaves one without it alone.
#[test]
fn a_gliding_window_sways_only_when_asked_to() {
    for (more, sways) in [("", false), (", glide = true", true)] {
        let (mut desk, pane) = dragged(more);
        pass(&mut desk, ms(4));
        desk.state.apply(crate::script::Outcome {
            commands: vec![crate::script::Command::Place {
                id: pane.get(),
                rect: crate::script::Rect {
                    x: 900.0,
                    y: 200.0,
                    w: 400.0,
                    h: 300.0,
                },
                animation: crate::script::AnimationSpec {
                    duration: ms(300),
                    easing: present::Curve::InOutCubic,
                },
                tile: false,
                moved: false,
            }],
            ..Default::default()
        });
        for _ in 0..30 {
            pass(&mut desk, ms(4));
        }
        let plays = playing(&desk, pane, Duration::ZERO).map(|(kind, _)| kind);
        assert_eq!(plays, sways.then_some(Plays::Move), "glide{more}");
    }
}

/// **A size change is drawn before a lag**: one effect at a time, the size
/// change's while it plays.
#[test]
fn a_size_change_is_drawn_before_a_lag() {
    use crate::effect::transitions::Spring;
    use crate::transition::{Swap, Sway};
    let mut desk = desk("{}");
    let pane = desk.open_surface().pane;
    land(&mut desk);
    let now = desk.state.clock.now();
    let play = |plays| crate::present::Geometry {
        plays,
        ..crate::present::Geometry::for_test(crate::effect::settings::PresentFailed::Flat)
    };
    let held = desk.state.panes.get_mut(pane).expect("a pane");
    let mut sway = Sway::new(
        play(Plays::Move),
        Spring {
            stiffness: 400.0,
            damping: 40.0,
        },
        false,
    );
    sway.step(now, (0.0, 0.0));
    sway.step(now + ms(8), (50.0, 0.0));
    held.set_sway(Some(sway));
    let kind = |held: &Pane, at| {
        held.transition((400.0, 300.0), at)
            .map(|effect| effect.plays)
    };
    assert_eq!(kind(held, now + ms(8)), Some(Plays::Move));
    held.set_swap(Some(Swap::new(
        play(Plays::Resize),
        solium_animation::Animation::new(now, ms(100), solium_animation::Curve::Linear),
        (1, 1).into(),
    )));
    assert_eq!(kind(held, now + ms(8)), Some(Plays::Resize));
    assert_eq!(kind(held, now + ms(101)), Some(Plays::Move));
    held.let_go_of_transitions();
    assert_eq!(kind(held, now + ms(8)), None);
}

/// **A launched window opens through its effect once**: its loading scene is
/// on screen from the first frame and comes in through it, and its
/// application arriving part of the way does not begin it again.
#[test]
fn a_launched_window_opens_through_its_effect_once() {
    let mut desk = desk("{ on = { open = { 'burn', duration = 800, easing = 'linear' } } }");
    let pane = desk
        .state
        .open_loading("kitty", None, std::path::PathBuf::new(), None);
    let (kind, at) = playing(&desk, pane, Duration::ZERO).expect("it opens through it");
    assert!(kind == Plays::Open && at > 0.9);
    later(&mut desk, ms(400));
    let (_, half) = playing(&desk, pane, Duration::ZERO).expect("under way");
    assert!((half - 0.5).abs() < 0.06, "{half}");
}

/// **A press on a bent window lands on what is drawn there**: through the
/// grid the last pass drew it with, the client hears the point of itself that
/// is under the pointer, a point the window no longer covers is not its, and
/// one it is bent over is, though its rectangle is elsewhere.
#[test]
fn a_press_on_a_bent_window_lands_on_what_is_drawn_there() {
    let (mut desk, pane) = dragged("");
    let outer = desk.state.pane_outer_of(pane).expect("a pane");
    let rect = outer.to_f64();
    // The window drawn at half its width, over its right half and past it.
    let (left, right) = (
        rect.loc.x + rect.size.w * 0.75,
        rect.loc.x + rect.size.w * 1.25,
    );
    let (top, bottom) = (rect.loc.y, rect.loc.y + rect.size.h);
    let now = desk.state.clock.now();
    let frame = desk.state.drawn_id_at(pane, outer, now);
    desk.state.presented.bend(
        pane,
        frame,
        crate::warp::Grid {
            cols: 1,
            rows: 1,
            part: crate::warp::UnitRect::WHOLE,
            points: vec![left, top, right, top, left, bottom, right, bottom],
            depths: Vec::new(),
            lens: 0.0,
        },
    );
    let at: Point<f64, Logical> = (rect.loc.x + rect.size.w, rect.loc.y + rect.size.h / 2.0).into();
    let (_, origin) = desk.state.surface_under(at).expect("the middle of it");
    let local = at - origin;
    let client = inner(outer, desk.state.insets_of(pane)).to_f64();
    let middle = (
        rect.loc.x + rect.size.w / 2.0 - client.loc.x,
        rect.loc.y + rect.size.h / 2.0 - client.loc.y,
    );
    assert!(
        (local.x - middle.0).abs() < 0.01 && (local.y - middle.1).abs() < 0.01,
        "{local:?} for {middle:?}"
    );
    assert!(desk.state.window_under(at).is_some());
    let bare: Point<f64, Logical> = (rect.loc.x + 20.0, at.y).into();
    assert!(
        desk.state.surface_under(bare).is_none(),
        "nothing is drawn there"
    );
    assert!(desk.state.window_under(bare).is_none());
    assert!(desk.state.chrome_under(bare).is_none());
    desk.state.presented = crate::render::Presented::default();
    assert!(desk.state.surface_under(bare).is_some(), "flat again");
}

/// **A window closed before its application arrived plays its effect out**:
/// there is nobody to ask, so nothing takes it away at 190 ms with most of
/// the effect still to go.
#[test]
fn a_loading_window_closed_by_hand_plays_its_effect_out() {
    let mut desk = desk("{ on = { close = { 'burn', duration = 600, easing = 'linear' } } }");
    let pane = desk
        .state
        .open_loading("kitty", None, std::path::PathBuf::new(), None);
    later(&mut desk, ms(1000));
    desk.state.close_pane(pane);
    later(&mut desk, ms(300));
    let (kind, at) = playing(&desk, pane, Duration::ZERO).expect("it is still burning");
    assert!(
        kind == Plays::Close && (at - 0.5).abs() < 0.06,
        "{kind:?} {at}"
    );
    later(&mut desk, ms(310));
    assert!(desk.state.panes.get(pane).is_none(), "and gone as it ends");
}

/// **A window that has just opened is not crossfaded**: the layout changes its
/// size before any of it was on screen, so there is no picture from before.
/// The one that made room for it is.
#[test]
fn a_window_that_has_just_opened_is_not_crossfaded() {
    let mut desk = desk("{ on = { resize = 'crossfade' } }");
    desk.arrange("tiling", "");
    let first = desk.open_surface().pane;
    land(&mut desk);
    let second = desk.open_surface().pane;
    let swaps = |pane| {
        desk.state
            .panes
            .get(pane)
            .is_some_and(|held| held.swap().is_some())
    };
    assert!(swaps(first), "it made room");
    assert!(!swaps(second), "it has no size from before");
}

/// **A lag and a size change never cut to each other**: a window lagging
/// behind a hand keeps its lag when its size changes, and one whose size is
/// changing begins to lag once that has played, from nothing.
#[test]
fn a_lag_and_a_size_change_never_cut_to_each_other() {
    let motion = solium_animation::AnimationSpec {
        duration: ms(100),
        easing: solium_animation::Curve::Linear,
    };
    let sizes = ((400, 300).into(), (500, 300).into());
    let drag = |desk: &mut Desk, from: u32, to: u32| {
        for step in from..to {
            move_pointer(
                &mut desk.state,
                (300.0 + 8.0 * f64::from(step), 230.0),
                12_000 + u64::from(step) * 4_000,
            );
            pass(desk, ms(4));
        }
    };
    let both = |desk: &mut Desk| plays(desk, "{ on = { move = 'cloth', resize = 'crossfade' } }");

    let (mut desk, pane) = dragged("");
    both(&mut desk);
    take(&mut desk, (300.0, 230.0));
    drag(&mut desk, 1, 10);
    desk.state.crossfade_size(pane, sizes, motion);
    assert_eq!(
        playing(&desk, pane, Duration::ZERO).map(|(kind, _)| kind),
        Some(Plays::Move),
        "it goes on lagging"
    );

    let (mut desk, pane) = dragged("");
    both(&mut desk);
    take(&mut desk, (300.0, 230.0));
    pass(&mut desk, ms(4));
    desk.state.crossfade_size(pane, sizes, motion);
    drag(&mut desk, 1, 25);
    assert_eq!(
        playing(&desk, pane, Duration::ZERO).map(|(kind, _)| kind),
        Some(Plays::Resize)
    );
    let mut first = None;
    for step in 25..40 {
        drag(&mut desk, step, step + 1);
        first = first.or_else(|| {
            drawn(&desk, pane, Duration::ZERO)
                .deform
                .map(|deform| deform.effect)
                .filter(|effect| effect.plays == Plays::Move)
        });
    }
    let lag = first.expect("it lags once the size change is over").lag.0;
    assert!(
        lag < 0.0 && lag > -16.0,
        "from nothing and not all at once: {lag}"
    );
}

/// **A closing is not played from another effect's capture**: that one has
/// the other's room round the window, so a window whose client goes under a
/// drag is captured again for its closing, and one that goes while its
/// closing plays is drawn on from what that captured.
#[test]
fn a_client_that_goes_is_captured_again_unless_its_closing_was() {
    let captured = crate::keyed::Kind::Pane;
    for closing in [false, true] {
        let mut desk = desk("{ on = { move = 'cloth', close = { 'burn', duration = 600 } } }");
        let opened = desk.open_surface();
        land(&mut desk);
        if closing {
            desk.state.close_pane(opened.pane);
            later(&mut desk, ms(250));
        }
        let none: [crate::render::Element; 0] = [];
        let inputs = crate::keyed::Inputs::of(captured, (400, 300).into(), 1.0, &none);
        let held = desk.state.panes.get_mut(opened.pane).expect("a window");
        held.captures_mut().pane.say_drawn_from(inputs);
        opened.toplevel.destroy();
        desk.pump();
        let held = desk.state.panes.get(opened.pane).expect("playing out");
        assert!(held.ghost(), "the premise");
        assert_eq!(held.captures().pane.holds(), closing, "closing: {closing}");
    }
}
