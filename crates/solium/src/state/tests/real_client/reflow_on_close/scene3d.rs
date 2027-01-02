//! Windows and scenes drawn in three dimensions, and used where they are seen.

use smithay::backend::input::ButtonState;

use super::*;
use crate::group::{Member, Pose, Selection, Shift};
use crate::mat4::Mat4;
use crate::scripted::{Layer, Stand};

/// A desk whose client listens to the pointer.
fn desk() -> Desk {
    let mut desk = Desk::new();
    let _pointer = desk.client.seat_pointer(&desk.qh);
    desk.pump();
    desk
}

/// A window of `size` at `loc`, mapped and drawn.
fn floating(desk: &mut Desk, loc: (i32, i32), size: (i32, i32)) -> Opened {
    let opened = desk.open_surface();
    commit_buffer(&desk.client, &desk.qh, &opened.surface, size.0, size.1);
    desk.pump();
    let window = desk
        .state
        .panes
        .get(opened.pane)
        .and_then(Pane::client)
        .cloned()
        .expect("the pane has its client");
    desk.state.map_stacked(window, loc, false);
    desk.state.sync_panes();
    desk.state.clock.advance(Duration::from_secs(2));
    let now = desk.state.clock.now();
    desk.state.settle(now);
    desk.pump();
    opened
}

fn outer(desk: &Desk, opened: &Opened) -> Rectangle<i32, Logical> {
    desk.state.pane_outer_of(opened.pane).expect("a pane")
}

/// `opened` drawn through `matrix` about its middle, from now on.
fn tilt(desk: &mut Desk, opened: &Opened, matrix: Mat4, z: f32) {
    let real = outer(desk, opened);
    let now = desk.state.clock.now();
    let pane = desk.state.panes.get(opened.pane).expect("a pane");
    present::present(
        pane,
        real,
        present::Frame {
            matrix,
            z,
            ..present::Frame::real(real)
        },
        now,
        Duration::ZERO,
        present::Curve::Linear,
        None,
    );
    passed(desk);
}

/// A frame has been drawn: what its warps are is what the pointer goes by.
fn passed(desk: &mut Desk) {
    desk.state.clock.advance(Duration::from_millis(4));
    let now = desk.state.clock.now();
    crate::render::plan_warps(
        &mut desk.state,
        &mut crate::effect::host::tests::Refusing,
        now,
    );
    desk.state.settle(now);
    desk.pump();
}

/// Where the point `(x, y)` of the rectangle `rect` is drawn through `matrix`
/// about its middle.
fn seen(rect: Rectangle<i32, Logical>, matrix: Mat4, (x, y): (f64, f64)) -> (f64, f64) {
    let rect = rect.to_f64();
    let middle = (rect.size.w / 2.0, rect.size.h / 2.0);
    #[expect(clippy::cast_possible_truncation, reason = "screen-sized")]
    let (sx, sy) = matrix
        .project((x - middle.0) as f32, (y - middle.1) as f32, 0.0)
        .expect("in front of the viewer");
    (
        rect.loc.x + middle.0 + f64::from(sx),
        rect.loc.y + middle.1 + f64::from(sy),
    )
}

/// The point of the client at `(x, y)` of its window.
fn in_client(desk: &Desk, opened: &Opened, (x, y): (f64, f64)) -> (f64, f64) {
    let insets = desk.state.insets_of(opened.pane);
    (x - f64::from(insets.left), y - f64::from(insets.top))
}

fn near(got: (f64, f64), want: (f64, f64)) {
    assert!(
        (got.0 - want.0).abs() < 0.1 && (got.1 - want.1).abs() < 0.1,
        "{got:?} for {want:?}"
    );
}

fn button(desk: &mut Desk, state: ButtonState, time: u64) {
    let region = crate::monitor::union(&desk.state.space).expect("a monitor");
    crate::synth::send_button(&mut desk.state, region, 0x110, state, time);
    desk.pump();
}

fn motion(desk: &mut Desk, at: (f64, f64), time: u64) {
    move_pointer(&mut desk.state, at, time);
    desk.pump();
}

fn leaning() -> Mat4 {
    Mat4::rotate_y(0.8)
        .then(Mat4::rotate_x(0.2))
        .then(Mat4::perspective(1200.0))
}

/// **A press on a tilted window lands on what is drawn there**, its client
/// and its border, and beside its picture, though inside its rectangle, it is
/// nobody's.
#[test]
fn a_press_on_a_tilted_window_lands_on_what_is_drawn_there() {
    let mut desk = desk();
    let opened = floating(&mut desk, (400, 200), (800, 600));
    let rect = outer(&desk, &opened);
    tilt(&mut desk, &opened, leaning(), 0.0);
    for at in [(60.0, 80.0), (700.0, 500.0), (400.0, 300.0)] {
        motion(&mut desk, seen(rect, leaning(), at), 10);
        near(
            desk.client.pointer_at.expect("the client has it"),
            in_client(&desk, &opened, at),
        );
        assert!(
            desk.state
                .window_under(seen(rect, leaning(), at).into())
                .is_some()
        );
    }
    // Its rectangle's own left edge is bare desktop now.
    let bare = (f64::from(rect.loc.x) + 15.0, 500.0);
    motion(&mut desk, bare, 20);
    assert!(desk.state.surface_under(bare.into()).is_none());
    assert!(desk.state.window_under(bare.into()).is_none());
    // And its right border is where its right edge is seen.
    let width = f64::from(rect.size.w);
    let edge = seen(rect, leaning(), (width + 4.0, 300.0));
    let under = desk.state.chrome_under(edge.into()).expect("its border");
    assert_eq!(under.chrome, Chrome::Resize(ResizeEdge::Right), "{under:?}");
    assert!(
        desk.state
            .chrome_under(seen(rect, leaning(), (width + 20.0, 300.0)).into())
            .is_none()
    );
}

/// **A press held on a tilted window goes on being heard where it is**: on
/// it, past its edge, and with the window turning under a still hand.
#[test]
fn a_press_held_on_a_tilted_window_goes_on_being_heard_where_it_is() {
    let mut desk = desk();
    let opened = floating(&mut desk, (400, 200), (800, 600));
    let rect = outer(&desk, &opened);
    tilt(&mut desk, &opened, leaning(), 0.0);
    motion(&mut desk, seen(rect, leaning(), (200.0, 300.0)), 10);
    button(&mut desk, ButtonState::Pressed, 11);
    for at in [(300.0, 340.0), (700.0, 100.0), (900.0, 300.0)] {
        motion(&mut desk, seen(rect, leaning(), at), 20);
        near(
            desk.client.pointer_at.expect("held"),
            in_client(&desk, &opened, at),
        );
    }
    button(&mut desk, ButtonState::Released, 30);
    assert_eq!(desk.client.buttons.len(), 2, "its press and its release");
    assert!(
        !desk
            .state
            .seat
            .get_pointer()
            .expect("a pointer")
            .is_grabbed()
    );
}

/// **A window turning under a still pointer says where it is on it**, held or
/// not, once for each place and no more once it stands.
#[test]
fn a_window_turning_under_a_still_pointer_says_where_it_is_on_it() {
    let mut desk = desk();
    let opened = floating(&mut desk, (400, 200), (800, 600));
    let rect = outer(&desk, &opened);
    let at = (600.0, 420.0);
    for held in [false, true] {
        tilt(&mut desk, &opened, Mat4::IDENTITY, 0.0);
        motion(&mut desk, at, 10);
        near(
            desk.client.pointer_at.expect("on it"),
            in_client(
                &desk,
                &opened,
                (at.0 - f64::from(rect.loc.x), at.1 - f64::from(rect.loc.y)),
            ),
        );
        if held {
            button(&mut desk, ButtonState::Pressed, 11);
        }
        for turned in [0.3, 0.9] {
            let matrix = Mat4::rotate_y(turned).then(Mat4::perspective(1200.0));
            tilt(&mut desk, &opened, matrix, 0.0);
            if held {
                // The press was smithay's, on a window that lay flat.
                let pointer = desk.state.seat.get_pointer().expect("a pointer");
                desk.state.hold_press(&pointer);
                passed(&mut desk);
            }
            let (x, y) = desk.client.pointer_at.expect("on it");
            let insets = desk.state.insets_of(opened.pane);
            let back = seen(
                rect,
                matrix,
                (x + f64::from(insets.left), y + f64::from(insets.top)),
            );
            near(back, at);
        }
        desk.client.pointer_at = None;
        passed(&mut desk);
        assert_eq!(desk.client.pointer_at, None, "it stands still");
        if held {
            button(&mut desk, ButtonState::Released, 30);
        }
    }
}

/// **The nearest of two posed windows takes the press**, whatever the stack
/// says, and the one behind it where the nearer is not.
#[test]
fn the_nearest_of_two_posed_windows_takes_the_press() {
    let mut desk = desk();
    let below = floating(&mut desk, (400, 200), (800, 600));
    let above = floating(&mut desk, (400, 200), (800, 600));
    let on = |desk: &Desk, at: (f64, f64)| {
        desk.state
            .window_under(at.into())
            .and_then(|(window, _)| desk.state.panes.id_of(&window))
    };
    assert_eq!(on(&desk, (800.0, 500.0)), Some(above.pane));
    tilt(&mut desk, &below, Mat4::IDENTITY, 1.0);
    assert_eq!(on(&desk, (800.0, 500.0)), Some(below.pane));
    tilt(&mut desk, &above, Mat4::scale(0.5, 0.5, 1.0), 2.0);
    assert_eq!(on(&desk, (800.0, 500.0)), Some(above.pane));
    assert_eq!(on(&desk, (450.0, 500.0)), Some(below.pane));
}

/// **Of two windows that cross, the nearer there takes the press**, on each
/// side of the line they cross at, with `effects.depth`; without it the one
/// drawn over the other has both sides.
#[test]
fn of_two_windows_that_cross_the_nearer_there_takes_the_press() {
    let mut desk = desk();
    let below = floating(&mut desk, (400, 200), (800, 600));
    let above = floating(&mut desk, (400, 200), (800, 600));
    let turned = |angle: f32| Mat4::rotate_y(angle).then(Mat4::perspective(1600.0));
    tilt(&mut desk, &below, turned(0.5), 0.0);
    tilt(&mut desk, &above, turned(-0.5), 0.0);
    let on = |desk: &Desk, x: f64| {
        desk.state
            .window_under((x, 500.0).into())
            .and_then(|(window, _)| desk.state.panes.id_of(&window))
    };
    let (left, right) = (600.0, 1000.0);
    assert_eq!(
        (on(&desk, left), on(&desk, right)),
        (Some(above.pane), Some(above.pane))
    );
    desk.state.effect_settings.depth = Some(4);
    let sides = (on(&desk, left), on(&desk, right));
    assert!(
        sides == (Some(above.pane), Some(below.pane))
            || sides == (Some(below.pane), Some(above.pane)),
        "{sides:?}"
    );
}

pub(super) fn pose(desk: &mut Desk, name: &str, member: Member, pose: Pose, backface: bool) {
    let now = desk.state.clock.now();
    desk.state.groups.declare(
        name,
        Selection {
            members: vec![member],
            on: None,
        },
        None,
        now,
    );
    desk.state.groups.present(
        name,
        Shift {
            backface,
            ..Shift::NONE.posed(pose)
        },
        now,
        Duration::ZERO,
        present::Curve::Linear,
    );
    passed(desk);
}

/// A wall on the left of a room, seen from the middle of a 1920 by 1080
/// screen: turned to face the middle, its far end away from the viewer.
pub(super) fn wall() -> Pose {
    Pose {
        translate: [-500.0, 0.0, -900.0],
        rotate: [0.0, 60.0, 0.0],
        origin: [960.0, 540.0, 0.0],
        perspective: 1400.0,
        ..Pose::NONE
    }
}

/// Where a point of the desktop is seen in the room.
fn in_room((x, y): (f64, f64)) -> (f64, f64) {
    #[expect(clippy::cast_possible_truncation, reason = "screen-sized")]
    let (sx, sy) = wall()
        .matrix()
        .project(x as f32, y as f32, 0.0)
        .expect("in front of the viewer");
    (f64::from(sx), f64::from(sy))
}

/// **A posed scene is pressed where it is seen**, its items told the point
/// of themselves, and from behind, where it is not drawn, not at all.
#[test]
fn a_posed_scene_is_pressed_where_it_is_seen() {
    let mut desk = desk();
    let scene = stand_in(
        &mut desk.state,
        "clock",
        Layer::Top,
        Rectangle::new((700, 400).into(), (400, 300).into()),
        Stand::solid(),
    );
    pose(&mut desk, "wall", Member::Surface(scene), wall(), true);
    let told = |desk: &Desk| {
        desk.state
            .surfaces
            .get(scene)
            .and_then(crate::scripted::Surface::stand)
            .and_then(|stand| stand.seen.last().map(|(at, _)| (at.x, at.y)))
    };
    motion(&mut desk, in_room((760.0, 460.0)), 10);
    near(told(&desk).expect("its motion"), (60.0, 60.0));
    button(&mut desk, ButtonState::Pressed, 11);
    near(told(&desk).expect("its press"), (60.0, 60.0));
    motion(&mut desk, in_room((1060.0, 660.0)), 12);
    near(told(&desk).expect("held"), (360.0, 260.0));
    button(&mut desk, ButtonState::Released, 13);

    let before = scene_events(&desk.state, scene).len();
    motion(&mut desk, (760.0, 460.0), 14);
    assert!(
        desk.state
            .topmost_above(
                (760.0, 460.0).into(),
                Some(crate::qml::hosted::Asking::Press)
            )
            .is_none(),
        "nothing of it is there"
    );
    let away = Pose {
        rotate: [0.0, 180.0, 0.0],
        origin: [900.0, 550.0, 0.0],
        ..Pose::NONE
    };
    pose(&mut desk, "wall", Member::Surface(scene), away, true);
    motion(&mut desk, (900.0, 550.0), 15);
    assert_eq!(scene_events(&desk.state, scene).len(), before);
}

/// **A window on a wall is used from across the room**: its client is told
/// the point of itself under the pointer.
#[test]
fn a_window_on_a_wall_is_used_from_across_the_room() {
    let mut desk = desk();
    let opened = floating(&mut desk, (400, 200), (800, 600));
    let member = Member::Window(opened.pane.get());
    pose(&mut desk, "wall", member, wall(), true);
    let rect = outer(&desk, &opened);
    for at in [(100.0, 100.0), (600.0, 400.0)] {
        let on_desk = (f64::from(rect.loc.x) + at.0, f64::from(rect.loc.y) + at.1);
        motion(&mut desk, in_room(on_desk), 10);
        near(
            desk.client.pointer_at.expect("the client has it"),
            in_client(&desk, &opened, at),
        );
    }
}

/// **A window on a wall is dragged along it**: what is under the hand stays
/// under it.
#[test]
fn a_window_on_a_wall_is_dragged_along_it() {
    let mut desk = desk();
    let opened = floating(&mut desk, (400, 200), (800, 600));
    pose(
        &mut desk,
        "wall",
        Member::Window(opened.pane.get()),
        wall(),
        true,
    );
    let window = desk
        .state
        .panes
        .get(opened.pane)
        .and_then(Pane::client)
        .cloned()
        .expect("a client");
    let from = in_room((500.0, 300.0));
    let drag = crate::input::grab::MoveDrag::new(
        &mut desk.state,
        window.clone(),
        (400, 200).into(),
        from.into(),
    );
    drag.to(&mut desk.state, in_room((700.0, 380.0)).into());
    assert_eq!(
        desk.state.space.element_location(&window),
        Some((600, 280).into())
    );
}

/// **A resize of a tilted window is measured along it**: its edge is under
/// the hand, and not where as many pixels of the screen would put it.
#[test]
fn a_resize_of_a_tilted_window_is_measured_along_it() {
    let mut desk = desk();
    let opened = floating(&mut desk, (400, 200), (800, 600));
    let rect = outer(&desk, &opened);
    tilt(&mut desk, &opened, leaning(), 0.0);
    let window = desk
        .state
        .panes
        .get(opened.pane)
        .and_then(Pane::client)
        .cloned()
        .expect("a client");
    let width = f64::from(rect.size.w);
    let drag = crate::input::resize::ResizeDrag::new(
        &mut desk.state,
        window,
        ResizeEdge::Right,
        rect,
        crate::input::resize::LaidOut(rect),
        seen(rect, leaning(), (width, 300.0)).into(),
    );
    drag.to(
        &mut desk.state,
        seen(rect, leaning(), (width - 150.0, 300.0)).into(),
    );
    let asked = desk.state.pending_resize.as_ref().expect("a resize");
    assert!(
        (asked.wanted.size.w - (rect.size.w - 150)).abs() <= 1,
        "{asked:?}"
    );
}

/// **A press on a tilted or a bent window's menu lands on the item drawn
/// there**: on the window's own plane while it leans, and on the menus' own
/// mesh while it is bent.
#[test]
fn a_press_on_a_bent_windows_menu_lands_on_the_item_drawn_there() {
    let mut desk = desk();
    let opened = floating(&mut desk, (400, 200), (800, 600));
    // Reaching past the window's right edge.
    let _menu = drawn_popup(
        &mut desk.display,
        &mut desk.state,
        &desk.conn,
        &desk.qh,
        &mut desk.queue,
        &mut desk.client,
        &opened.xdg,
        (760, 50),
        (160, 120),
    );
    desk.state.sync_panes();
    let rect = outer(&desk, &opened);
    let insets = desk.state.insets_of(opened.pane);
    let on_menu = |x: f64, y: f64| {
        (
            760.0 + x + f64::from(insets.left),
            50.0 + y + f64::from(insets.top),
        )
    };
    let corner = |desk: &Desk, at: (f64, f64)| {
        let at: Point<f64, Logical> = at.into();
        desk.state
            .surface_under(at)
            .map(|(surface, origin)| (surface, ((at - origin).x, (at - origin).y)))
    };
    let (menu, flat) = corner(
        &desk,
        (
            f64::from(rect.loc.x) + on_menu(100.0, 60.0).0,
            f64::from(rect.loc.y) + on_menu(100.0, 60.0).1,
        ),
    )
    .expect("the menu, past the window's edge");
    tilt(&mut desk, &opened, leaning(), 0.0);
    let (tilted, at) = corner(&desk, seen(rect, leaning(), on_menu(100.0, 60.0))).expect("there");
    assert_eq!(tilted, menu);
    near(at, flat);

    // Bent: the menus drawn a hundred pixels down and at half their width.
    tilt(&mut desk, &opened, Mat4::IDENTITY, 0.0);
    let real = rect.to_f64();
    let frame = present::Frame::real(rect);
    let (x0, y0) = on_menu(0.0, 0.0);
    let (w, h) = (real.size.w, real.size.h);
    let part = crate::warp::UnitRect {
        u0: x0 / w,
        v0: y0 / h,
        u1: (x0 + 160.0) / w,
        v1: (y0 + 120.0) / h,
    };
    let (left, top) = (real.loc.x + x0, real.loc.y + y0 + 100.0);
    let (right, bottom) = (left + 80.0, top + 120.0);
    let flat_grid = crate::warp::Grid::identity(real, crate::warp::UnitRect::WHOLE);
    desk.state.presented.bend(opened.pane, frame, flat_grid);
    desk.state.presented.bend_over(
        opened.pane,
        frame,
        crate::warp::Grid {
            cols: 1,
            rows: 1,
            part,
            points: vec![left, top, right, top, left, bottom, right, bottom],
            depths: Vec::new(),
            lens: 0.0,
        },
    );
    let (bent, at) = corner(&desk, (left + 50.0, top + 60.0)).expect("the bent menu");
    assert_eq!(bent, menu);
    near(at, flat);
    let (under, _) = corner(&desk, (left + 10.0, top - 60.0)).expect("the window");
    assert_ne!(under, menu, "no menu is drawn where it lay");
}

/// **A far window is captured small, and a near one's application is asked
/// for more** once it has stayed near, and for what it had once it is flat;
/// with `effects.detail` off a tilted one is captured whole, as it was.
#[test]
fn a_far_window_is_captured_small_and_a_near_one_asked_for_more() {
    let mut desk = desk();
    let opened = floating(&mut desk, (400, 200), (800, 600));
    let real = outer(&desk, &opened);
    let client = desk
        .state
        .panes
        .get(opened.pane)
        .and_then(Pane::client)
        .and_then(|window| window.toplevel().map(|top| top.wl_surface().clone()))
        .expect("its surface");
    let capture = |desk: &mut Desk, z: f32| {
        let now = desk.state.clock.now();
        let frame = present::Frame {
            matrix: Mat4::translate(0.0, 0.0, z).then(Mat4::perspective(1000.0)),
            ..present::Frame::real(real)
        };
        desk.state
            .captured_at(opened.pane, &frame, None, real.size, now)
    };
    let later = |desk: &mut Desk, millis| {
        desk.state.clock.advance(Duration::from_millis(millis));
        let now = desk.state.clock.now();
        desk.state.detail(now);
    };
    assert_eq!(capture(&mut desk, -3000.0), 1.0);
    apply_effects_lua(&mut desk.state, "{ detail = { most = 2 } }");
    assert_eq!(capture(&mut desk, -3000.0), 0.25);
    assert!(
        !desk.state.detail_pending(),
        "a far one is asked for nothing"
    );

    // A pass at a time, as frames are drawn: asked once it has stayed near.
    let mut passes = 0;
    while desk.state.fractional_scale_for(&client) < 2.0 {
        assert_eq!(capture(&mut desk, 450.0), 2.0);
        assert!(desk.state.detail_pending(), "another pass is wanted");
        later(&mut desk, 8);
        passes += 1;
        assert!(passes < 100, "never asked");
    }
    assert!(passes > 20, "not while it is flown past: {passes}");
    capture(&mut desk, 450.0);
    assert!(!desk.state.detail_pending(), "and then the desktop sleeps");

    later(&mut desk, 8);
    later(&mut desk, 8);
    assert_eq!(desk.state.fractional_scale_for(&client), 1.0, "flat again");
    later(&mut desk, 8);
    assert!(
        desk.state
            .panes
            .get(opened.pane)
            .is_some_and(|pane| pane.detail().is_none())
    );
}
