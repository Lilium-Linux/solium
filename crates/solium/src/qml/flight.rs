//! A scene's share of a window on its way out of one of its items or back
//! into it (`crate::flight`, `qml/flight.h`): the item, and each part both
//! ends name, lifted out of the scene and drawn under its own picture.

use std::ffi::{CStr, CString};

use smithay::utils::{Logical, Rectangle};

/// How many items one scene lifts at once.
const MOST: usize = 24;

#[expect(unsafe_code, reason = "the Qt host is C++; this is its C ABI")]
mod ffi {
    use std::ffi::{c_char, c_double, c_int};

    /// `SoliumQmlLifted` in `qml/flight.h`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct Lifted {
        pub(super) part: [c_char; 48],
        pub(super) rect: [c_double; 4],
        pub(super) tile: [c_double; 4],
        pub(super) inner: [c_double; 2],
        pub(super) radii: [c_double; 4],
        pub(super) smoothing: c_double,
        pub(super) fill: [c_double; 4],
        pub(super) opacity: c_double,
        pub(super) fit: c_int,
    }

    unsafe extern "C" {
        pub(super) fn solium_qml_scene_flight_parts(
            scene: *mut super::super::ffi::Scene,
            name: *const c_char,
            names: *mut *const c_char,
        ) -> c_int;
        pub(super) fn solium_qml_scene_lift(
            scene: *mut super::super::ffi::Scene,
            name: *const c_char,
            parts: *const c_char,
            wide: c_int,
            high: c_int,
            scale: c_double,
            out: *mut Lifted,
            most: c_int,
            strip: *mut c_int,
        ) -> c_int;
        pub(super) fn solium_qml_scene_put_back(scene: *mut super::super::ffi::Scene);
        pub(super) fn solium_qml_scene_way(
            scene: *mut super::super::ffi::Scene,
            way: c_double,
            flying: c_int,
        );
        pub(super) fn solium_qml_window_end(
            monitor: *const c_char,
            name: *const c_char,
            way: c_double,
            flying: c_int,
        );
    }
}

/// How a part's picture lies in a place of another shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Fit {
    /// Over all of it, its middle kept.
    Cover,
    /// Its height kept, from its left.
    Start,
    #[default]
    Stretch,
}

/// One item lifted out of its scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Lifted {
    /// The part it is; empty for the end itself.
    pub(crate) part: String,
    /// Where it is drawn in its scene.
    pub(crate) rect: Rectangle<f64, Logical>,
    /// Where its picture is in the scene's own, `x, y, w, h` in pixels, and
    /// where in the picture `rect` begins.
    pub(crate) tile: [f64; 4],
    pub(crate) inner: [f64; 2],
    /// Top-left first and clockwise, in logical pixels.
    pub(crate) radii: [f64; 4],
    /// How far they ease into its sides (`Solium.smoothing`).
    pub(crate) smoothing: f64,
    /// What a `Rectangle` is filled with, premultiplied.
    pub(crate) fill: [f64; 4],
    pub(crate) opacity: f64,
    pub(crate) fit: Fit,
}

/// Say how much of the thing `name` of `monitor` is at its window, or, with
/// `None`, that it is no window's: its item is then drawn in its own place
/// from this frame on.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn window_end(
    monitor: &str,
    name: &str,
    way: Option<(f64, bool)>,
    now: std::time::Duration,
) {
    let (Ok(monitor), Ok(name)) = (CString::new(monitor), CString::new(name)) else {
        return;
    };
    let (way, flying) = way.unwrap_or((-1.0, false));
    // SAFETY: both texts live for the call, which touches only the process's
    // scenes, on the thread they are on.
    unsafe {
        ffi::solium_qml_window_end(monitor.as_ptr(), name.as_ptr(), way, i32::from(flying));
    }
    super::morph::step(now);
}

impl super::Scene {
    /// Whether the thing `name` is at an item of this scene that is there to
    /// be seen, always with no name; and the names of the parts in it.
    /// `tests::a_lifted_item_is_drawn_under_the_scene_and_not_in_it`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn flight_parts(&mut self, name: &str) -> Option<Vec<String>> {
        let name = CString::new(name).ok()?;
        let mut names = std::ptr::null();
        // SAFETY: the scene lives as long as `self`; the text it hands out
        // lives until it is asked again.
        let text = unsafe {
            if ffi::solium_qml_scene_flight_parts(self.scene, name.as_ptr(), &raw mut names) == 0
                || names.is_null()
            {
                return None;
            }
            CStr::from_ptr(names)
        };
        Some(text.to_string_lossy().lines().map(str::to_owned).collect())
    }

    /// Lift the end `name` and the `parts` in it, for a scene of `size`
    /// pixels at `scale`: where each is, and how many pixels more the scene
    /// is to be drawn high.
    /// `tests::a_lifted_item_is_drawn_under_the_scene_and_not_in_it`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn lift(
        &mut self,
        (name, parts): (&str, &[String]),
        size: (i32, i32),
        scale: f64,
    ) -> (Vec<Lifted>, i32) {
        super::hosted::touched();
        let (Ok(name), Ok(parts)) = (CString::new(name), CString::new(parts.join("\n"))) else {
            return (Vec::new(), 0);
        };
        let mut told = Vec::<ffi::Lifted>::with_capacity(MOST);
        let mut strip = 0;
        // SAFETY: the scene lives as long as `self`, both texts for the call,
        // and it writes at most `MOST` into the room there is for them.
        unsafe {
            let count = ffi::solium_qml_scene_lift(
                self.scene,
                name.as_ptr(),
                parts.as_ptr(),
                size.0,
                size.1,
                scale,
                told.as_mut_ptr(),
                i32::try_from(MOST).unwrap_or(0),
                &raw mut strip,
            );
            told.set_len(usize::try_from(count).unwrap_or(0).min(MOST));
        }
        let lifted = told
            .iter()
            .map(|each| {
                // SAFETY: the host ends each name with a nul.
                let part = unsafe { CStr::from_ptr(each.part.as_ptr()) };
                Lifted {
                    part: part.to_string_lossy().into_owned(),
                    rect: Rectangle::new(
                        (each.rect[0], each.rect[1]).into(),
                        (each.rect[2].max(0.0), each.rect[3].max(0.0)).into(),
                    ),
                    tile: each.tile,
                    inner: each.inner,
                    radii: each.radii,
                    smoothing: each.smoothing,
                    fill: each.fill,
                    opacity: each.opacity,
                    fit: match each.fit {
                        0 => Fit::Cover,
                        1 => Fit::Start,
                        _ => Fit::Stretch,
                    },
                }
            })
            .collect();
        (lifted, strip)
    }

    /// Everything back in its own place.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn put_back(&mut self) {
        super::hosted::touched();
        // SAFETY: the scene lives as long as `self`.
        unsafe { ffi::solium_qml_scene_put_back(self.scene) }
    }

    /// How much of this scene's window is out of the item it comes from:
    /// what every `Solium.morph` in it says.
    /// `tests::a_windows_scene_hears_how_far_it_is`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn set_way(&mut self, way: f64, flying: bool) {
        // SAFETY: the scene lives as long as `self`.
        unsafe { ffi::solium_qml_scene_way(self.scene, way, i32::from(flying)) }
    }
}

#[cfg(test)]
mod tests {
    use crate::qml::hosted::tests::hosted;
    use crate::qml::qt_test::on_the_qt_thread;
    use crate::qml::wake::tests::now;

    const BAR: &str = r##"import QtQuick
import Solium
Item {
    Rectangle { anchors.fill: parent; color: "#000000" }
    Rectangle { x: 20; y: 10; width: 40; height: 20; radius: 4; color: "#ff0000"
        Solium.smoothing: 0.5
        Solium.morph.name: "thing"
        Rectangle { x: 5; y: 5; width: 10; height: 10; color: "#00ff00"
            Solium.morph.part: "dot" } }
}
"##;

    /// The pixel at `(x, y)` as red, green, blue and alpha.
    fn at(scene: &mut crate::qml::Scene, x: usize, y: usize) -> [u8; 4] {
        let rendered = scene.render().expect("it renders");
        let from = y * rendered.stride + x * 4;
        let bgra = &rendered.pixels[from..from + 4];
        [bgra[2], bgra[1], bgra[0], bgra[3]]
    }

    /// The end and its part are drawn once each, under the scene, on the
    /// pixels they are drawn on in it, and their places in it are empty; put
    /// back, the scene is as it was.
    #[test]
    fn a_lifted_item_is_drawn_under_the_scene_and_not_in_it() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted("lifted", BAR, "lifted");
            scene.resize(200, 40, 1.0);
            crate::qml::tick(now());
            assert_eq!(at(&mut scene, 40, 20), [255, 0, 0, 255]);
            assert_eq!(at(&mut scene, 28, 18), [0, 255, 0, 255]);

            assert_eq!(scene.flight_parts("nothing"), None);
            let parts = scene.flight_parts("thing").expect("it is there");
            assert_eq!(parts, ["dot"]);
            let (lifted, strip) = scene.lift(("thing", &parts), (200, 40), 1.0);
            assert_eq!(lifted.len(), 2);
            assert!(strip >= 20);
            scene.resize(200, 40 + strip, 1.0);
            let end = &lifted[0];
            assert_eq!(
                end.rect,
                smithay::utils::Rectangle::new((20.0, 10.0).into(), (40.0, 20.0).into())
            );
            assert_eq!(end.radii, [4.0; 4]);
            assert!((end.smoothing - 0.5).abs() < 1e-9);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "pixels"
            )]
            let of = |each: &super::Lifted, x: f64, y: f64| {
                (
                    (each.tile[0] + each.inner[0] + x) as usize,
                    (each.tile[1] + each.inner[1] + y) as usize,
                )
            };
            // Neither is in its place.
            assert_eq!(at(&mut scene, 40, 20), [0, 0, 0, 255]);
            assert_eq!(at(&mut scene, 28, 18), [0, 0, 0, 255]);
            // The end under the scene, without the part, which is beside it.
            let (x, y) = of(end, 20.0, 10.0);
            assert_eq!(at(&mut scene, x, y), [255, 0, 0, 255]);
            let (x, y) = of(end, 8.0, 8.0);
            assert_eq!(at(&mut scene, x, y), [255, 0, 0, 255]);
            let (x, y) = of(&lifted[1], 5.0, 5.0);
            assert_eq!(at(&mut scene, x, y), [0, 255, 0, 255]);

            scene.put_back();
            scene.resize(200, 40, 1.0);
            assert_eq!(at(&mut scene, 40, 20), [255, 0, 0, 255]);
            assert_eq!(at(&mut scene, 28, 18), [0, 255, 0, 255]);
            drop(scene);
            let _ = std::fs::remove_dir_all(directory);
        });
    }

    /// Every `Solium.morph` of a window's scene says how much of the window
    /// is out.
    #[test]
    fn a_windows_scene_hears_how_far_it_is() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted(
                "way",
                "import QtQuick\nimport Solium\nRectangle { id: it; color: \"#0000ff\"; \
                 opacity: it.Solium.morph.progress }\n",
                "way",
            );
            scene.resize(10, 10, 1.0);
            scene.set_way(0.0, true);
            crate::qml::tick(now());
            assert_eq!(at(&mut scene, 5, 5)[3], 0);
            scene.set_way(1.0, false);
            crate::qml::tick(now());
            assert_eq!(at(&mut scene, 5, 5), [0, 0, 255, 255]);
            drop(scene);
            let _ = std::fs::remove_dir_all(directory);
        });
    }
}
