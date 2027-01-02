//! `effects.bend`: windows, menus and panels that stand bent, and what turns
//! them.

use smithay::backend::input::{ButtonState, KeyState};

use super::*;
use crate::bend::Key;
use crate::ray::Bent;
use crate::scripted::{Layer, Stand};

fn desk(lua: &str) -> Desk {
    let mut desk = Desk::new();
    fixture_effects(&mut desk.state);
    bends(&mut desk, lua);
    desk
}

fn bends(desk: &mut Desk, lua: &str) {
    apply_effects_lua(&mut desk.state, &format!("{{ bend = {lua} }}"));
    desk.state
        .effects
        .compile_pending(&mut crate::effect::host::tests::Refusing);
}

fn window(desk: &mut Desk) -> Opened {
    let opened = desk.open_surface();
    commit_buffer(&desk.client, &desk.qh, &opened.surface, 800, 600);
    desk.pump();
    let window = desk
        .state
        .panes
        .get(opened.pane)
        .and_then(Pane::client)
        .cloned()
        .expect("a client");
    desk.state.map_stacked(window, (400, 200), false);
    desk.state.sync_panes();
    desk.state.clock.advance(Duration::from_secs(2));
    let now = desk.state.clock.now();
    desk.state.settle(now);
    desk.pump();
    opened
}

/// A pass, 4 ms after the last; whether it asks for another.
fn pass(desk: &mut Desk) -> bool {
    desk.state.clock.advance(Duration::from_millis(4));
    let now = desk.state.clock.now();
    desk.state.bend(now);
    desk.state.settle(now)
}

fn settled(desk: &mut Desk) -> u32 {
    let mut passes = 0;
    while pass(desk) {
        passes += 1;
        assert!(passes < 2000, "it never settles");
    }
    passes
}

fn drawn(desk: &Desk, opened: &Opened) -> Option<present::Geometry> {
    let outer = desk.state.pane_outer_of(opened.pane).expect("a pane");
    desk.state
        .drawn_id_at(opened.pane, outer, desk.state.clock.now())
        .deform
        .map(|deform| deform.effect)
}

/// What `param` of the curve's is now, its only one.
fn amount(desk: &Desk, opened: &Opened) -> f64 {
    f64::from(
        drawn(desk, opened)
            .expect("bent")
            .params
            .as_slice()
            .first()
            .copied()
            .expect("one"),
    )
}

/// **A window stands bent while its entry matches**: from flat to all of it
/// and then still, asking for no frame, and back to flat when nothing bends
/// it any more, with nothing of it kept.
#[test]
fn a_window_stands_bent_while_its_entry_matches() {
    let mut desk = desk("false");
    let opened = window(&mut desk);
    assert!(!pass(&mut desk) && drawn(&desk, &opened).is_none());

    bends(&mut desk, r#"{ { effect = { "curve", amount = 60 } } }"#);
    assert!(pass(&mut desk), "it begins");
    pass(&mut desk);
    let first = drawn(&desk, &opened).expect("bending").progress;
    assert!(first > 0.0 && first < 0.2, "from flat: {first}");
    assert!(settled(&mut desk) > 20);
    let bent = drawn(&desk, &opened).expect("bent");
    assert!((bent.progress - 1.0).abs() < 1e-9 && bent.plays == present::Plays::Stand);
    assert!(!pass(&mut desk), "and then the desktop sleeps");
    assert_eq!(
        drawn(&desk, &opened),
        Some(bent),
        "its mesh is the one it had"
    );

    // Another number: there from where it is, and not at once.
    bends(&mut desk, r#"{ { effect = { "curve", amount = 20 } } }"#);
    pass(&mut desk);
    pass(&mut desk);
    let now = amount(&desk, &opened);
    assert!(now > 50.0 && now < 60.0, "{now}");
    settled(&mut desk);
    assert!((amount(&desk, &opened) - 20.0).abs() < 1e-3);

    bends(
        &mut desk,
        r#"{ { match = { app_id = "another" }, effect = "curve" } }"#,
    );
    pass(&mut desk);
    assert!(drawn(&desk, &opened).is_some(), "not flat at once");
    settled(&mut desk);
    assert!(drawn(&desk, &opened).is_none());
    assert!(
        desk.state
            .panes
            .get(opened.pane)
            .is_some_and(|held| held.bending().is_none())
    );
}

/// **The wheel turns what stands under it, and nobody else hears it**; off it,
/// and without its modifier, the wheel is whose it was.
#[test]
fn the_wheel_turns_what_stands_under_it_and_nobody_else_hears_it() {
    let mut desk = desk(
        r#"{ { effect = { "curve", amount = 0 }, at_once = true, drive = { amount = { by = "wheel", with = "super", per = 10 } } } }"#,
    );
    let opened = window(&mut desk);
    settled(&mut desk);
    let wheel = |desk: &mut Desk, at, time| {
        move_pointer(&mut desk.state, at, time);
        let region = crate::monitor::union(&desk.state.space).expect("a monitor");
        crate::synth::send_axis(&mut desk.state, region, (0.0, 120.0), time + 1);
        settled(desk);
        amount(desk, &opened)
    };
    assert!(wheel(&mut desk, (700.0, 400.0), 10).abs() < 1e-3);
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Pressed, 20);
    assert!((wheel(&mut desk, (700.0, 400.0), 30) - 10.0).abs() < 1e-3);
    assert!((wheel(&mut desk, (700.0, 400.0), 40) - 20.0).abs() < 1e-3);
    assert!((wheel(&mut desk, (50.0, 900.0), 50) - 20.0).abs() < 1e-3);
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Released, 60);
}

/// **What lies over a bent part keeps the wheel from it**: a bar over a bent
/// window, and a window over a panel that stands bent below the windows.
#[test]
fn what_lies_over_a_bent_part_keeps_the_wheel() {
    let drive = r#"drive = { amount = { by = "wheel", per = 10 } }"#;
    let mut desk = desk(&format!(
        r#"{{ {{ effect = {{ "curve", amount = 0 }}, at_once = true, {drive} }} }}"#
    ));
    let _opened = window(&mut desk);
    let held = crate::effect::bend::Held::default();
    let wheel = |desk: &mut Desk, at: (f64, f64)| desk.state.bend_wheel(at.into(), held, 1.0);
    let place = Rectangle::new((500, 300).into(), (200, 200).into());
    stand_in(&mut desk.state, "bar", Layer::Top, place, Stand::solid());
    settled(&mut desk);
    assert!(wheel(&mut desk, (900.0, 400.0)), "the window's own");
    assert!(!wheel(&mut desk, (600.0, 400.0)), "the bar's over it");

    bends(
        &mut desk,
        &format!(
            r#"{{ {{ part = "surface:clock", effect = "curve", at_once = true, {drive} }} }}"#
        ),
    );
    let place = Rectangle::new((1100, 300).into(), (300, 400).into());
    let scene = stand_in(
        &mut desk.state,
        "clock",
        Layer::Bottom,
        place,
        Stand::solid(),
    );
    settled(&mut desk);
    let monitor = desk
        .state
        .space
        .outputs()
        .next()
        .map(smithay::output::Output::name);
    let key = Key::Surface(scene, monitor.expect("a monitor"));
    bend_by_hand(
        &mut desk,
        &key,
        place.to_f64(),
        crate::warp::Grid::identity(place.to_f64(), crate::warp::UnitRect::WHOLE),
    );
    assert!(wheel(&mut desk, (1300.0, 400.0)), "where the panel shows");
    assert!(!wheel(&mut desk, (1150.0, 400.0)), "a window is over it");
}

/// **A drag turns it under the hand, and let go of it goes on**, and the
/// application under it is not pressed.
#[test]
fn a_drag_turns_what_it_began_on_and_throws_it() {
    let mut desk = desk(
        r#"{ { effect = { "curve", amount = 0 }, at_once = true, drive = { amount = { by = "drag_x", with = "super", per = 0.5 } } } }"#,
    );
    let _pointer = desk.client.seat_pointer(&desk.qh);
    let opened = window(&mut desk);
    settled(&mut desk);
    move_pointer(&mut desk.state, (600.0, 400.0), 1);
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Pressed, 2);
    let region = crate::monitor::union(&desk.state.space).expect("a monitor");
    crate::synth::send_button(&mut desk.state, region, 0x110, ButtonState::Pressed, 3);
    let was = desk.state.pane_outer_of(opened.pane);
    for step in 1..=20_u32 {
        move_pointer(
            &mut desk.state,
            (600.0 + 4.0 * f64::from(step), 400.0),
            u64::from(step) * 4_000,
        );
        pass(&mut desk);
    }
    assert!((amount(&desk, &opened) - 40.0).abs() < 1e-3);
    crate::synth::send_button(
        &mut desk.state,
        region,
        0x110,
        ButtonState::Released,
        90_000,
    );
    crate::input::key(&mut desk.state, 133_u32.into(), KeyState::Released, 91_000);
    settled(&mut desk);
    let after = amount(&desk, &opened);
    assert!(after > 45.0, "it was thrown: {after}");
    assert_eq!(desk.state.pane_outer_of(opened.pane), was, "and not moved");
}

/// A menu of `opened`'s, and where it is on the desktop.
fn menu(desk: &mut Desk, opened: &Opened) -> (Key, Rectangle<f64, Logical>, wl_surface::WlSurface) {
    let held = drawn_popup(
        &mut desk.display,
        &mut desk.state,
        &desk.conn,
        &desk.qh,
        &mut desk.queue,
        &mut desk.client,
        &opened.xdg,
        (100, 50),
        (160, 400),
    );
    desk.state.sync_panes();
    let window = desk
        .state
        .panes
        .get(opened.pane)
        .and_then(Pane::client)
        .cloned()
        .expect("a client");
    let menus = crate::bend::draw::menus(&desk.state, &window);
    let only = menus.first().expect("its menu");
    (Key::Popup(only.surface.id()), only.rect, held)
}

/// `rect` as the drum in `effects/drum` has it, `front` pixels from its top
/// in front: what its `.vert` places, whole.
fn drum(rect: Rectangle<f64, Logical>, front: f64) -> crate::warp::Grid {
    let (rows, around) = (96_u32, 300_f64.to_radians());
    let radius = rect.size.h / around;
    let (mut points, mut depths) = (Vec::new(), Vec::new());
    for row in 0..=rows {
        let down = rect.size.h * f64::from(row) / f64::from(rows);
        let angle = (down - front) / radius;
        for x in [rect.loc.x, rect.loc.x + rect.size.w] {
            points.extend([x, rect.loc.y + rect.size.h / 2.0 + radius * angle.sin()]);
            depths.push(radius * (angle.cos() - 1.0));
        }
    }
    crate::warp::Grid {
        cols: 1,
        rows,
        part: crate::warp::UnitRect::WHOLE,
        points,
        depths,
        lens: 1400.0,
    }
}

fn bend_by_hand(
    desk: &mut Desk,
    key: &Key,
    rect: Rectangle<f64, Logical>,
    grid: crate::warp::Grid,
) {
    let frame = present::Frame {
        rect,
        ..present::Frame::real(Rectangle::default())
    };
    desk.state.parts.get_mut(key).expect("it stands bent").bent = Some(Bent::new(frame, grid));
}

/// The surface at `at`, and where on it that is.
fn under(desk: &Desk, at: (f64, f64)) -> Option<(WlSurface, (f64, f64))> {
    let at: Point<f64, Logical> = at.into();
    desk.state
        .surface_under(at)
        .map(|(surface, origin)| (surface, ((at - origin).x, (at - origin).y)))
}

/// **A menu stands bent and a press lands on the item drawn there**, by its
/// own mesh, and where it lay flat and is not drawn now is the window.
#[test]
fn a_menu_stands_bent_and_a_press_lands_on_the_item_drawn_there() {
    let mut desk = desk(r#"{ { part = "popup", effect = "drum", at_once = true } }"#);
    let opened = window(&mut desk);
    let (key, rect, _held) = menu(&mut desk, &opened);
    settled(&mut desk);
    assert!(drawn(&desk, &opened).is_none(), "its window is flat");
    assert!(desk.state.parts.get(&key).is_some());
    bend_by_hand(&mut desk, &key, rect, drum(rect, 120.0));
    let x = rect.loc.x + 80.0;
    let (menu, at) = under(&desk, (x, rect.loc.y + 200.0)).expect("the drum's front");
    assert_eq!(
        menu.id(),
        match &key {
            Key::Popup(id) => id.clone(),
            _ => panic!("a menu"),
        }
    );
    assert!(
        (at.0 - 80.0).abs() < 0.5 && (at.1 - 120.0).abs() < 0.5,
        "{at:?}"
    );
    // Nearer its upper edge, an item further round.
    let (_, at) = under(&desk, (x, rect.loc.y + 150.0)).expect("higher on it");
    assert!(at.1 < 70.0 && at.1 > 20.0, "{at:?}");
    let (other, _) = under(&desk, (x, rect.loc.y + 20.0)).expect("the window");
    assert_ne!(other, menu, "no menu is drawn where its top lay");
}

/// **A press on a drum takes the item in front**, when its entry says so,
/// wherever on the drum it is.
#[test]
fn a_press_on_a_drum_takes_the_item_in_front() {
    let mut desk =
        desk(r#"{ { part = "popup", effect = "drum", at_once = true, press = "front" } }"#);
    let opened = window(&mut desk);
    let (key, rect, _held) = menu(&mut desk, &opened);
    settled(&mut desk);
    for front in [0.0, 120.0, 250.0] {
        bend_by_hand(&mut desk, &key, rect, drum(rect, front));
        let (_, at) = under(&desk, (rect.loc.x + 30.0, rect.loc.y + 240.0)).expect("the drum");
        assert!(
            (at.0 - 80.0).abs() < 0.5 && (at.1 - front).abs() < 2.5,
            "{at:?} for {front}"
        );
    }
    assert!(
        under(&desk, (rect.loc.x + 30.0, rect.loc.y + 390.0)).is_some_and(|(_, at)| at.1 > 300.0)
    );
}

/// **A menu's own keys turn it while it has the keyboard**, a step at a time
/// and to its ends, and any other key goes on to its application. One that
/// does not have it, a tooltip or a list of completions, takes none from
/// whoever is typed in.
#[test]
fn a_menus_keys_turn_it() {
    let mut desk = desk(
        r#"{ { part = "popup", effect = { "drum", front = 10 }, at_once = true,
            drive = { front = { by = "wheel", per = 30, min = 0, max = "height", keys = { "Up", "Down" } } } } }"#,
    );
    let opened = window(&mut desk);
    let (key, rect, _held) = menu(&mut desk, &opened);
    settled(&mut desk);
    let front = |desk: &Desk| {
        desk.state
            .parts
            .get(&key)
            .and_then(|part| part.bending.geometry())
            .and_then(|geometry| geometry.params.as_slice().get(1).copied())
            .map(f64::from)
            .expect("its second param")
    };
    use smithay::input::keyboard::Keysym;
    assert!(
        !desk.state.bend_key(Keysym::Down),
        "the keyboard is elsewhere"
    );
    let window = desk
        .state
        .panes
        .get(opened.pane)
        .and_then(Pane::client)
        .cloned()
        .expect("a client");
    let surface = crate::bend::draw::menus(&desk.state, &window)
        .first()
        .map(|menu| menu.surface.clone());
    desk.state
        .give_keyboard(surface, smithay::utils::SERIAL_COUNTER.next_serial());
    assert!(desk.state.bend_key(Keysym::Down) && desk.state.bend_key(Keysym::Down));
    settled(&mut desk);
    assert!((front(&desk) - 70.0).abs() < 1e-2, "{}", front(&desk));
    assert!(!desk.state.bend_key(Keysym::Return));
    for _ in 0..50 {
        desk.state.bend_key(Keysym::Down);
    }
    settled(&mut desk);
    assert!(
        (front(&desk) - rect.size.h).abs() < 1e-2,
        "{}",
        front(&desk)
    );
}

/// **A panel that stands bent is pressed where it is seen**, and nothing of
/// it is where it lay.
#[test]
fn a_panel_that_stands_bent_is_pressed_where_it_is_seen() {
    let mut desk = desk(r#"{ { part = "surface:clock", effect = "curve", at_once = true } }"#);
    let scene = stand_in(
        &mut desk.state,
        "clock",
        Layer::Top,
        Rectangle::new((700, 400).into(), (160, 400).into()),
        Stand::solid(),
    );
    settled(&mut desk);
    let monitor = desk
        .state
        .space
        .outputs()
        .next()
        .map(smithay::output::Output::name)
        .expect("a monitor");
    let key = Key::Surface(scene, monitor);
    let rect = Rectangle::new((700.0, 400.0).into(), (160.0, 400.0).into());
    bend_by_hand(&mut desk, &key, rect, drum(rect, 100.0));
    let press = |desk: &Desk, at: (f64, f64)| {
        desk.state
            .topmost_above(at.into(), Some(crate::qml::hosted::Asking::Press))
            .is_some()
    };
    assert!(press(&desk, (780.0, 600.0)));
    assert!(!press(&desk, (780.0, 420.0)), "its top is round the back");
    move_pointer(&mut desk.state, (780.0, 600.0), 5);
    let told = desk
        .state
        .surfaces
        .get(scene)
        .and_then(crate::scripted::Surface::stand)
        .and_then(|stand| stand.seen.last().map(|(at, _)| (at.x, at.y)))
        .expect("its motion");
    assert!(
        (told.0 - 80.0).abs() < 0.5 && (told.1 - 100.0).abs() < 0.5,
        "{told:?}"
    );
}

/// **A present says what its back shows**, in the words an entry has, and one
/// that is none of them is a problem at the present.
#[test]
fn a_present_says_what_its_back_shows() {
    let mut desk = desk("false");
    let opened = window(&mut desk);
    let back = |desk: &mut Desk, word: &str| {
        let deform = crate::script::DeformSpec {
            effect: "curve".to_owned(),
            params: vec![(
                "back".to_owned(),
                solium_effects::spec::Value::Word(word.to_owned()),
            )],
            axis: None,
            progress: 1.0,
            aim: crate::script::Aim::Own,
            seed: None,
            failed: None,
            on_reload: None,
            perspective: None,
        };
        desk.state
            .aimed(opened.pane, &deform)
            .map(|deform| deform.effect.back)
    };
    assert_eq!(back(&mut desk, "none"), Some(present::Back::Nothing));
    assert_eq!(
        back(&mut desk, "#ff0000"),
        Some(present::Back::Colour([1.0, 0.0, 0.0, 1.0]))
    );
    assert_eq!(back(&mut desk, "inside out"), None);
    assert!(
        desk.state
            .effects
            .problems()
            .iter()
            .any(|problem| problem.message.contains("`back` is"))
    );
}
