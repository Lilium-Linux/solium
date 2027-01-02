//! A thing that is an item in one scene and an item in another, and goes from
//! the one to the other (#204, #205, #206, `qml/morph.h`).
//!
//! What goes where is the scenes' own, and Qt's thread has every scene of the
//! process, so the flights are kept beside them in C++. This is the compositor's
//! share: its springs, its clock, and which scene is drawn over which.

use std::time::Duration;

use smithay::utils::{Logical, Rectangle};
use solium_animation::Spring;

#[expect(unsafe_code, reason = "the Qt host is C++; this is its C ABI")]
mod ffi {
    use std::ffi::c_int;

    unsafe extern "C" {
        pub(super) fn solium_qml_set_spring(
            spring: extern "C" fn(f64, f64, f64, f64, f64, f64, *mut f64) -> f64,
        );
        pub(super) fn solium_qml_morphs_step(seconds: f64);
        pub(super) fn solium_qml_scene_set_stance(
            scene: *mut super::super::ffi::Scene,
            height: c_int,
            x: f64,
            y: f64,
            wide: c_int,
            high: c_int,
        );
    }
}

/// Where a spring that was at `from` going at `thrown` a second is, `seconds`
/// later on its way to 1, and its speed then. The spring's own pull over what
/// was left, and what the speed it had adds, so one turned half way carries on
/// from where it is as fast as it was going.
pub(crate) fn along(spring: &Spring, from: f64, thrown: f64, seconds: f64) -> (f64, f64) {
    /// Half the time the speed is measured over.
    const INSTANT: f64 = 5e-5;
    let at = |seconds: f64| {
        1.0 - (1.0 - from) * (1.0 - spring.value_at(seconds)) + thrown * spring.impulse_at(seconds)
    };
    if seconds <= INSTANT {
        return (at(seconds.max(0.0)), thrown);
    }
    (
        at(seconds),
        (at(seconds + INSTANT) - at(seconds - INSTANT)) / (2.0 * INSTANT),
    )
}

#[expect(unsafe_code, reason = "Qt's host writes the speed through a pointer")]
extern "C" fn spring(
    stiffness: f64,
    damping: f64,
    mass: f64,
    from: f64,
    thrown: f64,
    seconds: f64,
    speed: *mut f64,
) -> f64 {
    let spring = Spring {
        stiffness,
        damping,
        mass,
        initial_velocity: 0.0,
        ..Spring::default()
    };
    let (at, going) = along(&spring, from, thrown, seconds);
    if !speed.is_null() {
        // SAFETY: not null, and the caller's own variable for the call.
        unsafe { speed.write(going) };
    }
    at
}

/// Hand the host the compositor's springs, when Qt starts.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(super) fn start() {
    // SAFETY: keeps a function that lives as long as the process.
    unsafe { ffi::solium_qml_set_spring(spring) }
}

/// Every flight a step on, once the frame's tick has moved the items and
/// before any scene's regions are read. Nothing flying and nothing changed is
/// one comparison.
/// `tests::a_thing_goes_from_one_scene_to_the_other`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(super) fn step(now: Duration) {
    // SAFETY: touches only the process's scenes, on the thread they are on.
    unsafe { ffi::solium_qml_morphs_step(now.as_secs_f64()) }
}

impl super::Scene {
    /// How high the scene is drawn over the others of its monitor, and where
    /// on the monitor it begins: a thing going between two scenes is drawn by
    /// both, the higher one over the other. And how large it is, in logical
    /// pixels, so that it is laid out before it is first drawn.
    /// `tests::a_thing_lands_where_its_scene_begins`,
    /// `super::region::tests::a_regions_place_is_right_before_the_scene_is_drawn`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn set_stance(&mut self, height: i32, place: Rectangle<i32, Logical>) {
        super::hosted::touched();
        let at = place.loc.to_f64();
        // SAFETY: the scene lives as long as `self`.
        unsafe {
            ffi::solium_qml_scene_set_stance(
                self.scene,
                height,
                at.x,
                at.y,
                place.size.w,
                place.size.h,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use smithay::utils::{Logical, Rectangle};

    use super::along;
    use crate::qml::Scene;
    use crate::qml::hosted::Hit;
    use crate::qml::hosted::tests::hosted;
    use crate::qml::qt_test::on_the_qt_thread;
    use crate::qml::region::Region;
    use crate::qml::wake::tests::now;

    fn place(x: i32, y: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (400, 200).into())
    }

    /// Two scenes of 400 by 200 on one monitor: a bar with a red thing of 40
    /// by 20 at 20, 10, and a popup over it with the same thing as a blue card
    /// of 200 by 100 at 180, 80 while `open`.
    struct Two {
        directories: Vec<PathBuf>,
        bar: Scene,
        popup: Scene,
        since: Duration,
    }

    impl Two {
        fn new(name: &str) -> Self {
            Self::with(name, "", "")
        }

        /// `small` and `large` are more of the one's and the other's item.
        fn with(name: &str, small: &str, large: &str) -> Self {
            let scene = |which: &str, body: &str| {
                let (directory, mut scene) = hosted(
                    &format!("{name}-{which}"),
                    &format!("import QtQuick\nimport Solium\nItem {{ {body} }}\n"),
                    name,
                );
                scene.resize(400, 200, 1.0);
                (directory, scene)
            };
            let (first, mut bar) = scene(
                "bar",
                &format!(
                    r##"property real here: thing.Solium.morph.progress
                    Rectangle {{ id: thing; x: 20; y: 10; width: 40; height: 20; color: "#ff0000"
                        Solium.morph.name: "thing"; Solium.input: true; {small} }}"##
                ),
            );
            let (second, mut popup) = scene(
                "popup",
                &format!(
                    r##"property bool open: false
                    property real here: thing.Solium.morph.progress
                    Rectangle {{ id: thing; x: 180; y: 80; width: 200; height: 100; color: "#0000ff"
                        radius: 30
                        Solium.morph.name: "thing"; Solium.morph.active: open
                        Solium.input: true; {large} }}"##
                ),
            );
            bar.set_stance(1, place(0, 0));
            popup.set_stance(2, place(0, 0));
            let mut two = Self {
                directories: vec![first, second],
                bar,
                popup,
                since: now(),
            };
            two.at(16);
            two
        }

        fn at(&mut self, millis: u64) {
            crate::qml::tick(self.since + Duration::from_millis(millis));
        }

        fn open(&mut self, open: bool) {
            self.popup.set_bool("open", open);
        }

        /// What both show at a point, the popup over the bar: blue, green,
        /// red and opacity, of 255.
        fn seen(&mut self, x: usize, y: usize) -> [f64; 4] {
            let below = pixel(&mut self.bar, x, y);
            let above = pixel(&mut self.popup, x, y);
            std::array::from_fn(|each| above[each] + below[each] * (1.0 - above[3] / 255.0))
        }

        fn done(self) {
            drop(self.bar);
            drop(self.popup);
            for each in self.directories {
                let _ = std::fs::remove_dir_all(each);
            }
        }
    }

    fn pixel(scene: &mut Scene, x: usize, y: usize) -> [f64; 4] {
        let drawn = scene.render().expect("renders");
        let at = y * drawn.stride + 4 * x;
        std::array::from_fn(|each| f64::from(drawn.pixels[at + each]))
    }

    const RED: [f64; 4] = [0.0, 0.0, 255.0, 255.0];
    const BLUE: [f64; 4] = [255.0, 0.0, 0.0, 255.0];

    /// **A thing goes from the item it is in one scene to the item it is in
    /// another**: it is the first's to the pixel in the frame it sets out, one
    /// opaque box between the two on the way, of both their colours and in
    /// neither's place, and the second's when it lands, where nothing is on
    /// its way any more. The end it is not at is not drawn at all.
    #[test]
    fn a_thing_goes_from_one_scene_to_the_other() {
        on_the_qt_thread(|| {
            let mut two = Two::new("solium-morph-goes");
            let rest = (
                two.seen(30, 15),
                two.seen(280, 130),
                crate::qml::animating(),
            );
            two.open(true);
            two.at(32);
            let sets_out = (two.seen(30, 15), two.seen(59, 29), two.seen(280, 130));
            let flying = crate::qml::animating() && two.bar.animation_in_flight();
            two.at(132);
            let here = two.popup.get_real("here", -1.0);
            // The middle of the box, which goes along a line.
            let middle = |here: f64| (40.0 + 240.0 * here, 20.0 + 110.0 * here);
            let (x, y) = middle(here);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a pixel of a small scene"
            )]
            let on_the_way = two.seen(x as usize, y as usize);
            let left = two.seen(21, 11);
            let not_yet = two.seen(370, 170);
            let both = two.bar.get_real("here", -1.0) + here;
            two.at(5000);
            let landed = (two.seen(30, 15), two.seen(280, 130), two.seen(182, 82));
            let still = !crate::qml::animating();
            two.done();
            assert_eq!(rest, (RED, [0.0; 4], false));
            assert_eq!(sets_out, (RED, RED, [0.0; 4]));
            assert!(flying);
            assert!(here > 0.2 && here < 0.95, "{here}");
            assert!((both - 1.0).abs() < 1e-9);
            assert!(on_the_way[3] > 250.0, "{on_the_way:?}");
            assert!(
                on_the_way[0] > 20.0 && on_the_way[2] > 20.0,
                "{on_the_way:?}"
            );
            assert_eq!(left, [0.0; 4], "it has left the bar");
            assert_eq!(not_yet, [0.0; 4]);
            assert_eq!(landed, ([0.0; 4], BLUE, [0.0; 4]));
            assert!(still, "nothing is on its way");
        });
    }

    /// **One sent back half way turns round from where it is, as fast as it
    /// was going**: it goes a little further before it comes back, and ends
    /// where it began.
    #[test]
    fn a_thing_sent_back_half_way_keeps_its_speed() {
        on_the_qt_thread(|| {
            let mut two = Two::new("solium-morph-back");
            two.open(true);
            two.at(32);
            let mut way = Vec::new();
            for millis in [90, 94, 98] {
                two.at(millis);
                way.push(two.popup.get_real("here", -1.0));
            }
            two.open(false);
            for millis in [102, 106] {
                two.at(millis);
                way.push(two.popup.get_real("here", -1.0));
            }
            two.at(5000);
            let back = (two.seen(30, 15), two.seen(280, 130));
            two.done();
            let steps: Vec<f64> = way.windows(2).map(|pair| pair[1] - pair[0]).collect();
            // The frame it turns in has it where it was; the next goes on.
            assert!(steps[0] > 0.0 && steps[1] > 0.0, "{way:?}");
            assert!(steps[2].abs() < 1e-9, "{way:?}");
            assert!(steps[3] > 0.0 && steps[3] < steps[1], "{way:?}");
            assert_eq!(back, (RED, [0.0; 4]));
        });
    }

    /// **One sent on to a third item keeps the speed it has toward it**: it
    /// goes on in the next frame, where one that set out from rest would have
    /// hardly moved.
    #[test]
    fn a_thing_sent_on_to_a_third_keeps_its_speed() {
        on_the_qt_thread(|| {
            let mut two = Two::new("solium-morph-third");
            // Further along the same way.
            let (directory, mut far) = hosted(
                "solium-morph-third-far",
                r##"import QtQuick
                import Solium
                Item {
                    property bool open: false
                    property real here: thing.Solium.morph.progress
                    Rectangle { id: thing; x: 190; y: 90; width: 205; height: 105; color: "#00ff00"
                        Solium.morph.name: "thing"; Solium.morph.active: parent.open } }"##,
                "solium-morph-third",
            );
            far.resize(400, 200, 1.0);
            far.set_stance(3, place(0, 0));
            two.directories.push(directory);
            two.open(true);
            two.at(32);
            two.at(100);
            let before = two.popup.get_real("here", -1.0);
            two.at(104);
            let went = two.popup.get_real("here", -1.0) - before;
            far.set_bool("open", true);
            two.at(108);
            let turned = far.get_real("here", -1.0);
            two.at(112);
            let goes = far.get_real("here", -1.0);
            two.at(5000);
            let landed = (far.get_real("here", -1.0), crate::qml::animating());
            drop(far);
            two.done();
            assert!(turned.abs() < 1e-9, "where it was in the frame it is sent");
            // What is left is less than half of the way, so as many pixels are
            // a larger share of it.
            assert!(goes > went, "{goes} after {went}");
            assert_eq!(landed, (1.0, false));
        });
    }

    /// **A thing goes to an end that is laid out in the frame it sets out**,
    /// and is not at once there: a card round a list that fills as it opens
    /// has no size before that.
    #[test]
    fn a_thing_goes_to_an_end_laid_out_as_it_sets_out() {
        on_the_qt_thread(|| {
            let mut two = Two::new("solium-morph-filled");
            let (directory, mut filled) = hosted(
                "solium-morph-filled-late",
                r##"import QtQuick
                import Solium
                Item {
                    id: root
                    property bool open: false
                    property real here: thing.Solium.morph.progress
                    Rectangle { id: thing; x: 100; y: 60; width: row.width; height: row.height
                        Solium.morph.name: "thing"; Solium.morph.active: root.open
                        Row { id: row; Item { visible: root.open; width: 90; height: 50 } } } }"##,
                "solium-morph-filled",
            );
            filled.resize(400, 200, 1.0);
            filled.set_stance(3, place(0, 0));
            two.directories.push(directory);
            two.at(32);
            filled.set_bool("open", true);
            two.at(48);
            two.at(100);
            let here = filled.get_real("here", -1.0);
            drop(filled);
            two.done();
            assert!(here > 0.0 && here < 1.0, "{here}");
        });
    }

    /// **A thing on a spring that never rests lands all the same**, and the
    /// desktop sleeps again.
    #[test]
    fn a_thing_on_a_spring_that_never_rests_lands() {
        on_the_qt_thread(|| {
            let mut two = Two::with("solium-morph-restless", "", "Solium.morph.damping: 0");
            two.open(true);
            two.at(32);
            two.at(9000);
            let swings = crate::qml::animating();
            two.at(10_100);
            let rests = !crate::qml::animating();
            let here = two.popup.get_real("here", -1.0);
            two.done();
            assert!(swings && rests);
            assert!((here - 1.0).abs() < 1e-9);
        });
    }

    /// A spring turned at a speed begins at it.
    #[test]
    fn a_spring_carries_on_from_where_it_was() {
        let spring = solium_animation::Spring::default();
        let (from, speed) = along(&spring, 0.3, -4.0, 0.0);
        assert!((from - 0.3).abs() < 1e-9 && (speed + 4.0).abs() < 1e-9);
        let (next, speed) = along(&spring, 0.3, -4.0, 0.001);
        assert!((next - 0.296).abs() < 5e-4, "{next}");
        assert!((speed + 4.0).abs() < 0.4, "{speed}");
        assert!((along(&spring, 0.3, -4.0, 5.0).0 - 1.0).abs() < 1e-6);
    }

    /// **An end the thing is not at takes no press**, nor does either while
    /// it is on its way; one that is kept goes on taking them.
    #[test]
    fn an_end_the_thing_is_not_at_takes_no_press() {
        on_the_qt_thread(|| {
            let mut two = Two::new("solium-morph-press");
            let ask = |two: &Two| (two.bar.hit(30.0, 15.0), two.popup.hit(280.0, 130.0));
            let rest = ask(&two);
            two.open(true);
            two.at(32);
            two.at(100);
            let flying = ask(&two);
            two.at(5000);
            let open = ask(&two);
            two.done();
            let mut kept = Two::with("solium-morph-kept", "Solium.morph.keep: true", "");
            kept.open(true);
            kept.at(32);
            kept.at(5000);
            let stays = (kept.seen(30, 15), ask(&kept));
            kept.done();
            assert_eq!(rest, (Hit::Press, Hit::Nothing));
            assert_eq!(flying, (Hit::Nothing, Hit::Nothing));
            assert_eq!(open, (Hit::Nothing, Hit::Press));
            assert_eq!(stays, (RED, (Hit::Press, Hit::Press)));
        });
    }

    /// **A material goes with the thing**: the item's region is where the
    /// thing is drawn, with its corners and as much of it as is there, and a
    /// region in the item goes with its picture.
    #[test]
    fn a_material_goes_with_the_thing() {
        on_the_qt_thread(|| {
            let mut two = Two::with(
                "solium-morph-material",
                "Solium.smoothing: 0.2",
                r#"Solium.material: "glass"; Solium.smoothing: 0.8
                Item { x: 50; y: 25; width: 100; height: 50; Solium.region: "inner" }"#,
            );
            let read = |two: &mut Two| {
                // Once for the last change, and once for what Qt asks for
                // while it draws a texture the first time.
                for _ in 0..2 {
                    let _ = two.popup.render();
                }
                two.popup.read_regions()
            };
            let rest = two.popup.read_regions().expect("new");
            two.open(true);
            two.at(32);
            let sets_out = two.popup.read_regions().expect("moved");
            two.at(132);
            let here = two.popup.get_real("here", -1.0);
            let between = two.popup.read_regions().expect("moved");
            two.at(5000);
            let landed = two.popup.read_regions().expect("moved");
            let after = read(&mut two);
            two.done();
            let of = |read: &[Region], inner: bool| -> Region {
                let wanted = if inner { "inner" } else { "" };
                let found = read.iter().find(|region| region.name == wanted);
                found.expect("read").clone()
            };
            let corner = |region: &Region| {
                let at = region.upright().expect("upright");
                (at.loc.x, at.loc.y, at.size.w, at.size.h)
            };
            let sets_out = of(&sets_out, false);
            let (card, inner) = (of(&between, false), of(&between, true));
            let landed = of(&landed, false);
            assert!(
                rest.iter().all(|region| region.opacity.abs() < 1e-9),
                "{rest:?}"
            );
            assert_eq!(corner(&sets_out), (20.0, 10.0, 40.0, 20.0));
            assert!(sets_out.opacity.abs() < 1e-9);
            let (x, _, w, _) = corner(&card);
            assert!((w - (40.0 + 160.0 * here)).abs() < 1e-6, "{between:?}");
            assert!((x - (20.0 + 160.0 * here)).abs() < 1e-6, "{between:?}");
            assert!((card.opacity - here).abs() < 1e-9);
            assert!((card.radii.top_left - 30.0 * here).abs() < 1e-6);
            assert!((sets_out.smoothing - 0.2).abs() < 1e-9, "{sets_out:?}");
            assert!(
                (card.smoothing - (0.2 + 0.6 * here)).abs() < 1e-6,
                "{card:?}"
            );
            assert!((landed.smoothing - 0.8).abs() < 1e-9, "{landed:?}");
            let (inner_x, _, inner_w, _) = corner(&inner);
            assert!((inner_w - w / 2.0).abs() < 1e-6 && (inner_x - (x + w / 4.0)).abs() < 1e-6);
            assert_eq!(corner(&landed), (180.0, 80.0, 200.0, 100.0));
            assert!((landed.opacity - 1.0).abs() < 1e-9);
            assert!(after.is_none(), "a still one is not read again: {after:?}");
        });
    }

    /// **A thing is drawn where it is on the monitor in a scene that begins
    /// elsewhere on it**.
    #[test]
    fn a_thing_lands_where_its_scene_begins() {
        on_the_qt_thread(|| {
            let mut two = Two::with("solium-morph-stance", "", r#"Solium.region: "card""#);
            let _ = two.popup.read_regions();
            // The popup's scene begins 10 further right and 5 lower.
            two.popup.set_stance(2, place(10, 5));
            two.open(true);
            two.at(32);
            let sets_out = two.popup.read_regions().expect("moved");
            two.done();
            let at = sets_out[0].upright().expect("upright");
            assert_eq!((at.loc.x, at.loc.y, at.size.w), (10.0, 5.0, 40.0));
        });
    }
}
