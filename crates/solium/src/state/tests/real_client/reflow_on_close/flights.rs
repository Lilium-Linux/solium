use super::window_scenes::{LISTENER, PLAYER, declared, player, press, pump_scenes, scene, told};
use super::*;
use crate::pane::PaneId;

/// A bar with a player's item in it.
const BAR: &str = r##"import QtQuick
import Solium
Item {
    Rectangle { x: 100; y: 10; width: 120; height: 30; radius: 15; color: "#202020"
        Solium.smoothing: 0.5
        Solium.morph.name: "player"
        Rectangle { x: 4; y: 4; width: 22; height: 22; radius: 5; color: "#e0a030"
            Solium.morph.part: "cover" }
        MouseArea { anchors.fill: parent; onClicked: Solium.send("item", {}) } }
}
"##;

struct Scene {
    desk: Desk,
    folders: Vec<std::path::PathBuf>,
    bar: std::path::PathBuf,
    player: std::path::PathBuf,
}

impl Drop for Scene {
    fn drop(&mut self) {
        for folder in &self.folders {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

fn declare_bar(desk: &mut Desk, bar: &std::path::Path) {
    desk.state
        .declare_surface(crate::scripted::Declaration::for_test(
            "bar",
            bar.to_owned(),
            crate::scripted::Layer::Top,
            crate::scripted::On::Monitor("reflow-test".to_owned()),
        ));
}

/// A desk with a bar.
fn with_a_bar() -> Scene {
    crate::qml::start().expect("Qt starts");
    let bar = scene("Bar.qml", BAR);
    let player = scene("Player.qml", PLAYER);
    let mut desk = Desk::new();
    desk.install(LISTENER);
    declare_bar(&mut desk, &bar);
    tick(&mut desk, 4);
    Scene {
        folders: [&bar, &player]
            .iter()
            .filter_map(|path| path.parent().map(std::path::Path::to_owned))
            .collect(),
        desk,
        bar,
        player,
    }
}

/// One frame, `ms` after the last, and no time but the clock's.
fn tick(desk: &mut Desk, ms: u64) {
    desk.state.clock.advance(Duration::from_millis(ms));
    let now = crate::render::frame_tick(&mut desk.state);
    desk.state.settle(now);
    desk.state.settle_closing(now);
    desk.state.settle_leaving(now);
    pump_scenes(desk);
}

/// The player opened out of the bar, its first frame drawn.
fn opened(scene: &mut Scene) -> PaneId {
    let mut window = declared(&scene.player, "one");
    window.morph = Some("player".to_owned());
    scene.desk.state.open_window_scene(window);
    pump_scenes(&mut scene.desk);
    player(&scene.desk)
}

fn drawn(desk: &Desk, pane: PaneId) -> crate::present::Frame {
    let held = desk.state.panes.get(pane).expect("a pane");
    desk.state
        .drawn_at(held, desk.state.pane_outer(held), desk.state.clock.now())
}

/// How far each edge of one rectangle is from another's, at most.
fn apart(a: Rectangle<f64, Logical>, b: Rectangle<f64, Logical>) -> f64 {
    [
        a.loc.x - b.loc.x,
        a.loc.y - b.loc.y,
        a.loc.x + a.size.w - b.loc.x - b.size.w,
        a.loc.y + a.size.h - b.loc.y - b.size.h,
    ]
    .into_iter()
    .fold(0.0, |most, each| most.max(each.abs()))
}

fn item() -> Rectangle<f64, Logical> {
    Rectangle::new((100.0, 10.0).into(), (120.0, 30.0).into())
}

/// Tick on until it has landed, holding every frame to no more than
/// `most` pixels from the one before. How many frames that took.
fn land(desk: &mut Desk, pane: PaneId, most: f64) -> usize {
    let mut last = drawn(desk, pane).rect;
    for frames in 0..400 {
        if !desk.state.flies(pane) || desk.state.panes.get(pane).is_none() {
            return frames;
        }
        tick(desk, 4);
        if desk.state.panes.get(pane).is_none() {
            return frames;
        }
        let now = drawn(desk, pane);
        if now.shows() {
            assert!(
                apart(now.rect, last) < most,
                "{frames}: {last:?} {:?}",
                now.rect
            );
            last = now.rect;
        }
    }
    panic!("it never landed");
}

/// **A window comes out of its item and goes back**: it is drawn where
/// the item is on its first frame, goes to its own place with no frame
/// far from the last, is an ordinary window there, and its close takes
/// it back into the item before it is gone.
#[test]
fn a_window_comes_out_of_its_item_and_goes_back() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        assert!(desk.state.flies(pane));
        let first = drawn(desk, pane);
        assert!(apart(first.rect, item()) < 1.0, "{:?}", first.rect);
        let eases = |state: &crate::state::Solium| state.flight_smoothing(pane).expect("it flies");
        let set_out = eases(&desk.state);
        assert!((set_out - 0.5).abs() < 0.05, "the item's: {set_out}");
        let rests = desk.state.pane_outer_of(pane).expect("outer").to_f64();
        let frames = land(desk, pane, 60.0);
        assert!((60..260).contains(&frames), "{frames}");
        let there = drawn(desk, pane);
        assert!(apart(there.rect, rests) < 0.01);
        assert!(there.matrix.is_identity());

        desk.state.close_window_scene("player");
        assert!(desk.state.flies(pane));
        assert!(apart(drawn(desk, pane).rect, rests) < 1.0);
        let mut last = rests;
        let mut frames = 0;
        while desk.state.flies(pane) {
            tick(desk, 4);
            if !desk.state.flies(pane) {
                break;
            }
            let now = drawn(desk, pane).rect;
            assert!(apart(now, last) < 80.0, "{last:?} {now:?}");
            last = now;
            frames += 1;
            assert!(frames < 400, "it never landed");
        }
        assert!(apart(last, item()) < 0.1, "{last:?}");
        // Nothing of it is drawn from then on.
        if desk.state.panes.get(pane).is_some() {
            assert!(!drawn(desk, pane).shows());
        }
        for _ in 0..40 {
            tick(desk, 16);
        }
        assert!(desk.state.panes.get(pane).is_none());
        assert!(desk.state.windowed.open.is_empty());
    });
}

/// **Turned round where it is**: closed part of the way out it goes back
/// from there, and the frame after the press is no further on than the
/// one before it was.
#[test]
fn a_flight_is_turned_round_where_it_is() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        for _ in 0..20 {
            tick(desk, 4);
        }
        let before = drawn(desk, pane).rect;
        desk.state.close_window_scene("player");
        // The clock runs on meanwhile, a few milliseconds of it.
        assert!(apart(drawn(desk, pane).rect, before) < 30.0);
        tick(desk, 4);
        let after = drawn(desk, pane).rect;
        // Still going out, at the speed it had.
        assert!(after.size.w > before.size.w, "{before:?} {after:?}");
        assert!(apart(after, before) < 60.0);
        for _ in 0..30 {
            tick(desk, 4);
        }
        assert!(
            desk.state.panes.get(pane).is_none() || drawn(desk, pane).rect.size.w < before.size.w
        );
    });
}

/// **The first passes may take long**: the pictures of both ends are made in
/// them, and the window sets off from its item all the same, as far on as it
/// is after a frame.
#[test]
fn a_slow_first_pass_takes_nothing_off_the_way() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let way = |slow: u64| {
            let mut scene = with_a_bar();
            let pane = opened(&mut scene);
            tick(&mut scene.desk, slow);
            let first = drawn(&scene.desk, pane).rect;
            // And from there on it takes the time it takes.
            land(&mut scene.desk, pane, 60.0);
            first
        };
        let (quick, slow) = (way(17), way(140));
        assert!(apart(quick, slow) < 1.0, "{quick:?} {slow:?}");
        assert!(apart(slow, item()) < 60.0, "{slow:?}");
    });
}

/// **Turned round before it is under way**, in the slow first passes, it is
/// back in its item by the time its close was given.
#[test]
fn one_turned_as_it_sets_off_is_back_when_it_said() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        tick(desk, 140);
        let at = desk.state.clock.now();
        let left = desk.state.fly_back(pane, at).expect("it goes back");
        let mut gone = Duration::ZERO;
        while desk.state.flies(pane) {
            tick(desk, 100);
            gone += Duration::from_millis(100);
            assert!(
                gone < left + Duration::from_millis(100),
                "{gone:?} {left:?}"
            );
        }
    });
}

/// **What does not move is not drawn again**: on its way between two scenes
/// that stand still, Qt is asked for the picture of each once, and the rest
/// is where it is drawn.
#[test]
fn a_flight_asks_for_no_picture_that_has_not_changed() {
    use crate::render::Painted as _;
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        let output = desk.state.space.outputs().next().cloned().expect("one");
        let mut asked = [0, 0];
        for _ in 0..40 {
            tick(desk, 4);
            assert!(desk.state.flies(pane));
            let bar = desk
                .state
                .surfaces
                .iter_mut()
                .find_map(|surface| surface.instance_mut(&output))
                .expect("the bar");
            if bar.something_new_to_draw() {
                asked[0] += 1;
                let _ = bar.scene_for_test().render();
            }
            let window = desk
                .state
                .panes
                .get_mut(pane)
                .and_then(crate::pane::Pane::scene_mut)
                .expect("the player");
            if window.something_new_to_draw() {
                asked[1] += 1;
                let _ = window.scene_for_test().render();
            }
        }
        assert!(asked.iter().all(|each| *each <= 2), "{asked:?}");
    });
}

/// **Opened again as it closes**, before its client is asked to go, it is
/// the same window, and goes out again from where it is.
#[test]
fn a_window_opened_again_as_it_closes_is_the_same_one() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        // No application answers for it, so nothing waits for an answer.
        scene.desk.state.close_patience = Duration::from_millis(100);
        let pane = opened(&mut scene);
        land(&mut scene.desk, pane, 60.0);
        scene.desk.state.close_window_scene("player");
        for _ in 0..10 {
            tick(&mut scene.desk, 4);
        }
        assert!(scene.desk.state.flies(pane), "on its way back already");
        let before = drawn(&scene.desk, pane).rect;
        assert_eq!(opened(&mut scene), pane);
        assert!(apart(drawn(&scene.desk, pane).rect, before) < 60.0);
        land(&mut scene.desk, pane, 80.0);
        for _ in 0..40 {
            tick(&mut scene.desk, 16);
        }
        let rests = scene.desk.state.pane_outer_of(pane).expect("it stayed");
        assert!(apart(drawn(&scene.desk, pane).rect, rests.to_f64()) < 0.01);
    });
}

/// **Opened again while the last one goes back**, the new window goes on
/// from where that is.
#[test]
fn one_opened_again_goes_on_from_where_the_last_is() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let first = opened(&mut scene);
        land(&mut scene.desk, first, 60.0);
        scene.desk.state.close_window_scene("player");
        let mut frames = 0;
        // Until its client is gone, and the window with it.
        while !scene.desk.state.windowed.open.is_empty() {
            tick(&mut scene.desk, 4);
            frames += 1;
            assert!(frames < 300);
        }
        assert!(scene.desk.state.flies(first), "gone after {frames}");
        let before = drawn(&scene.desk, first).rect;
        let second = opened(&mut scene);
        assert_ne!(first, second);
        assert!(scene.desk.state.flies(second) && !scene.desk.state.flies(first));
        assert!(apart(drawn(&scene.desk, second).rect, before) < 60.0);
        land(&mut scene.desk, second, 60.0);
        let rests = scene.desk.state.pane_outer_of(second).expect("outer");
        assert!(apart(drawn(&scene.desk, second).rect, rests.to_f64()) < 0.01);
    });
}

/// **With the item gone** part of the way back, the window fades where
/// it is, and jumps nowhere; gone while it is open, it is a window like
/// any other, and its close is an ordinary one.
#[test]
fn with_the_item_gone_the_window_fades_on_its_way_back() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        land(desk, pane, 60.0);
        desk.state.flights.settings.back = Duration::from_millis(900);
        desk.state.close_window_scene("player");
        for _ in 0..10 {
            tick(desk, 4);
        }
        desk.state.remove_surface("bar");
        let mut last = drawn(desk, pane);
        let mut faded = false;
        for _ in 0..500 {
            tick(desk, 4);
            if desk.state.panes.get(pane).is_none() || !desk.state.flies(pane) {
                break;
            }
            let now = drawn(desk, pane);
            assert!(apart(now.rect, last.rect) < 40.0);
            faded |= now.opacity < 0.5;
            last = now;
        }
        assert!(faded && !desk.state.flies(pane));

        let pane = opened(&mut scene);
        assert!(!scene.desk.state.flies(pane));
        scene.desk.state.close_window_scene("player");
        assert!(!scene.desk.state.flies(pane));
    });
}

/// **A minimized window goes into its item**, and comes out of it when it
/// is shown again.
#[test]
fn a_minimized_window_goes_into_its_item() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        land(desk, pane, 60.0);
        desk.state.minimize(pane);
        assert!(desk.state.flies(pane) && drawn(desk, pane).shows());
        land(desk, pane, 80.0);
        assert!(!drawn(desk, pane).shows());
        desk.state.show_again(pane);
        assert!(desk.state.flies(pane));
        assert!(apart(drawn(desk, pane).rect, item()) < 1.0);
        land(desk, pane, 60.0);
        assert!(drawn(desk, pane).shows());
    });
}

/// **A window on its way out is headed for its place**, not for the item it
/// has just left: that is where a key that brings it out takes the pointer.
#[test]
fn a_window_on_its_way_out_is_headed_for_its_place() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        land(desk, pane, 60.0);
        let rests = drawn(desk, pane).rect;
        desk.state.minimize(pane);
        land(desk, pane, 80.0);
        desk.state.show_again(pane);
        assert!(desk.state.flies(pane));
        let headed = desk.state.headed_for(pane.get()).expect("it is there");
        assert!(apart(headed, rests) < 0.5, "{headed:?} and not {rests:?}");
    });
}

/// **A configuration's own way of putting a window away is not played over its
/// flight**: nothing of it is left on the window as it comes out.
#[test]
fn what_plays_for_a_minimized_window_is_not_played_over_its_flight() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        land(desk, pane, 60.0);
        let heard = format!(
            "{LISTENER}\nsol.on('minimize', function(id)\n\
             sol.animate({{ duration = 2000 }})\n\
             sol.present(id, {{ x = 0, y = 0, w = 40, h = 40, opacity = 0.25 }}) end)"
        );
        desk.install(&heard);
        desk.state.minimize(pane);
        land(desk, pane, 80.0);
        desk.state.show_again(pane);
        assert!(desk.state.flies(pane));
        land(desk, pane, 60.0);
        let frame = drawn(desk, pane);
        let rests = desk.state.pane_outer_of(pane).expect("a pane").to_f64();
        assert!(apart(frame.rect, rests) < 0.5, "{frame:?}");
        assert!((frame.opacity - 1.0).abs() < 1e-3, "{frame:?}");
    });
}

/// **Moved while it is open**, it goes back from where it is now; moved
/// while it flies, it is drawn where it was and ends where it is.
#[test]
fn a_moved_window_goes_back_from_where_it_is() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        for _ in 0..30 {
            tick(desk, 4);
        }
        let window = desk
            .state
            .panes
            .get(pane)
            .and_then(Pane::client)
            .cloned()
            .expect("a client");
        let before = drawn(desk, pane).rect;
        desk.state.space.map_element(window, (700, 400), false);
        tick(desk, 1);
        assert!(apart(drawn(desk, pane).rect, before) < 40.0);
        land(desk, pane, 60.0);
        let moved = desk.state.pane_outer_of(pane).expect("outer").to_f64();
        assert!(apart(drawn(desk, pane).rect, moved) < 0.01);
        desk.state.close_window_scene("player");
        assert!(apart(drawn(desk, pane).rect, moved) < 1.0);
    });
}

/// **A press in flight lands on the nearer end**: near the item it is the
/// item's, though the body is drawn past its place, and near the window
/// it is the window's, at the point of it that is drawn there.
#[test]
fn a_press_in_flight_lands_on_the_nearer_end() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        let _pointer = desk.client.seat_pointer(&desk.qh);
        for _ in 0..8 {
            tick(desk, 4);
        }
        let body = drawn(desk, pane).rect;
        let middle = body.loc + body.size.to_point().downscale(2.0);
        assert!(middle.y > 45.0, "the premise: past the item, {body:?}");
        press(desk, (middle.x, middle.y), 1000);
        pump_scenes(desk);
        assert_eq!(told(desk), ["bar item nil nil nil"]);

        for _ in 0..50 {
            tick(desk, 4);
        }
        assert!(desk.state.flies(pane));
        let body = drawn(desk, pane).rect;
        press(
            desk,
            (
                body.loc.x + body.size.w * 0.8,
                body.loc.y + body.size.h * 0.9,
            ),
            2000,
        );
        pump_scenes(desk);
        let heard = told(desk);
        let x: f64 = heard
            .first()
            .and_then(|each| each.strip_prefix("player press "))
            .and_then(|each| each.split(' ').next())
            .and_then(|x| x.parse().ok())
            .unwrap_or_else(|| panic!("{heard:?}"));
        assert!((x - 288.0).abs() < 4.0, "{x}");
    });
}

/// **A refused close** brings the window out of its item again.
#[test]
fn a_refused_close_brings_the_window_out_again() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let desk = &mut scene.desk;
        let opened = desk.open_surface();
        let _buffer = commit_buffer(&desk.client, &desk.qh, &opened.surface, 400, 300);
        desk.pump();
        desk.state
            .name_flight(opened.pane.get(), Some("player".to_owned()));
        // Once it is there to be seen: before that it has nowhere to go from.
        for _ in 0..40 {
            tick(desk, 16);
        }
        desk.state.close_pane(opened.pane);
        assert!(desk.state.flies(opened.pane), "an application's window too");
        land(desk, opened.pane, 90.0);
        assert!(!drawn(desk, opened.pane).shows());
        desk.ask();
        desk.refuse();
        assert!(desk.state.flies(opened.pane));
        land(desk, opened.pane, 90.0);
        assert!(drawn(desk, opened.pane).shows());
    });
}

/// **A window that is no end any more** leaves the item whole at once: a press
/// on it is the item's again, and the window closes as any other.
#[test]
fn a_window_that_is_no_end_any_more_leaves_the_item_whole() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        let _pointer = desk.client.seat_pointer(&desk.qh);
        land(desk, pane, 60.0);
        press(desk, (160.0, 25.0), 1000);
        pump_scenes(desk);
        assert!(told(desk).is_empty(), "the item is not there");
        desk.state.name_flight(pane.get(), None);
        tick(desk, 4);
        press(desk, (160.0, 25.0), 2000);
        pump_scenes(desk);
        assert_eq!(told(desk), ["bar item nil nil nil"]);
        desk.state.close_window_scene("player");
        assert!(!desk.state.flies(pane));
    });
}

/// **The bar built again on the way**, as a reload does it, is waited for:
/// the window neither fades nor jumps, and goes into the new one's item.
#[test]
fn a_bar_built_again_in_flight_is_gone_back_into() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        land(&mut scene.desk, pane, 60.0);
        scene.desk.state.close_window_scene("player");
        for _ in 0..8 {
            tick(&mut scene.desk, 4);
        }
        scene.desk.state.remove_surface("bar");
        for _ in 0..4 {
            tick(&mut scene.desk, 4);
        }
        declare_bar(&mut scene.desk, &scene.bar);
        let mut last = drawn(&scene.desk, pane);
        for _ in 0..300 {
            tick(&mut scene.desk, 4);
            if !scene.desk.state.flies(pane) {
                break;
            }
            let now = drawn(&scene.desk, pane);
            assert!(now.opacity > 0.999);
            assert!(apart(now.rect, last.rect) < 90.0);
            last = now;
        }
        assert!(apart(last.rect, item()) < 0.1, "{:?}", last.rect);
    });
}

/// **With its monitor gone** part of the way there is nowhere to fly: the
/// window is at once what it is, and no frame waits for the rest.
#[test]
fn with_its_monitor_gone_a_flight_is_over() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        for _ in 0..10 {
            tick(&mut scene.desk, 4);
        }
        let output = scene
            .desk
            .state
            .space
            .outputs()
            .next()
            .cloned()
            .expect("a monitor");
        scene.desk.state.space.unmap_output(&output);
        tick(&mut scene.desk, 4);
        assert!(!scene.desk.state.flies(pane));
        assert!(drawn(&scene.desk, pane).matrix.is_identity());
    });
}

/// **Locked on the way**, the flight runs out under the lock: the window is
/// at rest in its place when the session is back, and never half way.
#[test]
fn a_flight_runs_out_under_the_lock() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        for _ in 0..10 {
            tick(desk, 4);
        }
        assert!(desk.state.flies(pane));
        desk.state.lock_natively_at_once();
        assert!(desk.state.lock.is_some());
        for _ in 0..200 {
            tick(desk, 4);
        }
        assert!(!desk.state.flies(pane));
        desk.state.unlock_natively();
        tick(desk, 4);
        let rests = desk.state.pane_outer_of(pane).expect("outer").to_f64();
        assert!(apart(drawn(desk, pane).rect, rests) < 0.01);
    });
}

/// **A window that stands in space does not fly**: the body it would land as
/// is flat, and the window would jump from there to where it is posed.
#[test]
fn a_window_that_stands_in_space_opens_as_any_other() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        land(desk, pane, 60.0);
        super::scene3d::pose(
            desk,
            "room",
            crate::group::Member::Window(pane.get()),
            super::scene3d::wall(),
            true,
        );
        tick(desk, 4);
        desk.state.close_window_scene("player");
        assert!(!desk.state.flies(pane));
    });
}

/// **A window that falls as it comes out is followed**: its body is where the
/// flight is headed, so it lands on it while it still falls, with no jump,
/// and turned as far as its body is by then.
#[test]
fn a_window_that_falls_as_it_comes_out_is_followed() {
    use super::bodies::{FALLS, RUNS, run};
    crate::qml::qt_test::on_the_qt_thread(|| {
        let mut scene = with_a_bar();
        scene.desk.install(&format!("{LISTENER}\n{RUNS}"));
        declare_bar(&mut scene.desk, &scene.bar);
        tick(&mut scene.desk, 4);
        let pane = opened(&mut scene);
        let desk = &mut scene.desk;
        let id = pane.get();
        run(
            desk,
            &format!(
                "{} sol.body({id}, {{ world = 'desk', turns = true }}) sol.push({id}, {{ spin = 20 }})",
                FALLS.replace("2000", "300")
            ),
        );
        let mut last = drawn(desk, pane);
        let mut frames = 0;
        while desk.state.flies(pane) {
            tick(desk, 4);
            let now = drawn(desk, pane);
            assert!(apart(now.rect, last.rect) < 60.0, "{frames}");
            last = now;
            frames += 1;
            assert!(frames < 260, "it never caught up");
        }
        assert!(desk.state.bodies.awake(), "it still falls");
        let (on, before) = (drawn(desk, pane), last.matrix);
        assert!(!on.matrix.is_identity(), "it has turned");
        for (x, y) in [(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)] {
            let at = |matrix: crate::mat4::Mat4| matrix.project(x, y, 0.0).expect("in front");
            let (a, b) = (at(on.matrix), at(before));
            assert!((a.0 - b.0).hypot(a.1 - b.1) < 1.0, "{a:?} {b:?}");
        }
    });
}
