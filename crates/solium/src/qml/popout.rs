//! A `Popout` of a hosted scene: a scene of its own for what is in it, placed
//! beside an item of the scene it is written in (`qml/popout.h`). This is the
//! host's side; where it goes is `state::popouts`.

use std::ffi::{c_int, c_uint};
use std::path::Path;

use anyhow::Result;
use smithay::utils::{Logical, Rectangle, Size};

use super::Scene;

#[expect(unsafe_code, reason = "the Qt host is C++; this is its C ABI")]
mod ffi {
    use std::ffi::{c_int, c_uint};

    unsafe extern "C" {
        pub(super) fn solium_qml_popouts_open() -> c_int;
        pub(super) fn solium_qml_scene_popouts(
            scene: *mut super::super::ffi::Scene,
            out: *mut super::Raw,
            cap: c_int,
        ) -> c_int;
        pub(super) fn solium_qml_host_next_popout(id: c_uint);
        pub(super) fn solium_qml_popout_side(id: c_uint, edge: c_int);
    }
}

/// `SoliumQmlPopout` in `qml/popout.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct Raw {
    id: c_uint,
    anchor: [f64; 4],
    edge: c_int,
    align: c_int,
    gap: f64,
}

/// The side of its anchor a popout is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Edge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

/// Where along that side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// One open popout, as its scene has it now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Popout {
    /// No other popout of the process has it.
    pub(crate) id: u32,
    /// What it is beside, in its scene's logical pixels.
    pub(crate) anchor: Rectangle<f64, Logical>,
    pub(crate) edge: Edge,
    pub(crate) align: Align,
    pub(crate) gap: f64,
    /// How large what is in it is, where a test says so for it.
    pub(crate) size: Option<Size<i32, Logical>>,
}

impl From<&Raw> for Popout {
    fn from(raw: &Raw) -> Self {
        let [x, y, w, h] = raw.anchor;
        Self {
            id: raw.id,
            anchor: Rectangle::new((x, y).into(), (w, h).into()),
            edge: match raw.edge {
                1 => Edge::Top,
                2 => Edge::Left,
                3 => Edge::Right,
                _ => Edge::Bottom,
            },
            align: match raw.align {
                1 => Align::Center,
                2 => Align::End,
                _ => Align::Start,
            },
            gap: raw.gap,
            size: None,
        }
    }
}

/// Whether any popout of the process is open.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn any_open() -> bool {
    // SAFETY: reads a process-global counter.
    unsafe { ffi::solium_qml_popouts_open() > 0 }
}

/// Tell a popout which side of its anchor it is on (`Popout.side`).
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn tell_side(id: u32, edge: Edge) {
    super::hosted::touched();
    let edge = match edge {
        Edge::Bottom => 0,
        Edge::Top => 1,
        Edge::Left => 2,
        Edge::Right => 3,
    };
    // SAFETY: a number that names no popout is left alone.
    unsafe { ffi::solium_qml_popout_side(id, edge) }
}

impl Scene {
    /// The scene's open popouts.
    /// `tests::what_is_in_a_popout_is_a_scene_of_its_own`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn popouts(&mut self) -> Vec<Popout> {
        // SAFETY: the scene lives as long as `self`, and nothing is written
        // to a buffer of no room.
        let count = unsafe { ffi::solium_qml_scene_popouts(self.scene, std::ptr::null_mut(), 0) };
        let mut raw = vec![Raw::default(); usize::try_from(count).unwrap_or(0)];
        if raw.is_empty() {
            return Vec::new();
        }
        // SAFETY: as above, with room for `count`, which nothing ran to
        // change.
        let read = unsafe { ffi::solium_qml_scene_popouts(self.scene, raw.as_mut_ptr(), count) };
        raw.truncate(usize::try_from(read).unwrap_or(0));
        raw.iter().map(Popout::from).collect()
    }

    /// The scene of what is in the popout `id`, on `monitor`: as large as
    /// that is, and reading everything of the scene the popout is written in.
    /// `tests::what_is_in_a_popout_is_a_scene_of_its_own`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn for_popout(id: u32, monitor: &str) -> Result<Self> {
        // SAFETY: two integers, copied, for the next scene built.
        unsafe { ffi::solium_qml_host_next_popout(id) };
        Self::next_sized_by_its_root(1);
        let built = Self::for_monitor(Path::new("popout"), 1, 1, None, monitor);
        // Cleared whether or not it was built, as the monitor is.
        Self::next_sized_by_its_root(0);
        // SAFETY: as above; 0 is none.
        unsafe { ffi::solium_qml_host_next_popout(0) };
        built
    }
}

#[cfg(test)]
mod tests {
    use super::{Align, Edge, tell_side};
    use crate::qml::Scene;
    use crate::qml::hosted::tests::hosted;
    use crate::qml::hosted::{GrabReport, Hit};
    use crate::qml::qt_test::on_the_qt_thread;

    const SCENE: &str = r##"
        import QtQuick
        import Solium
        Item {
            id: root
            property bool shown: false
            property string label: "one"
            property int dismissals: 0
            property string where: menu.side
            property string inner: menu.item ? menu.item.said : ""
            Rectangle { x: 100; y: 10; width: 40; height: 20
                Popout {
                    id: menu
                    open: root.shown; edge: "top"; align: "center"; gap: 4
                    onDismissed: root.dismissals += 1
                    Rectangle {
                        property string said: root.label + " on " + Solium.monitor.name
                        width: 120; height: 80; color: "#00ff00"
                        Solium.region: "menu"
                        TapHandler { onTapped: root.Solium.send("tapped") }
                    }
                }
            }
        }"##;

    /// **What is in a popout is a scene of its own, as large as it is, that
    /// reads the scene it is written in**: closed it is nothing; open, its
    /// scene says where it wants to be, and the one built for it has its
    /// size, its picture, its regions and its presses, follows a binding to
    /// the scene round it, and holds the pointer until a press outside it is
    /// told to that scene.
    #[test]
    fn what_is_in_a_popout_is_a_scene_of_its_own() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted("solium-popout", SCENE, "solium-popout");
            scene.resize(400, 200, 1.0);
            let closed = scene.popouts();
            scene.set_bool("shown", true);
            let open = scene.popouts();
            let popout = open.first().expect("open").clone();
            let mut menu = Scene::for_popout(popout.id, "solium-popout").expect("builds");
            let size = menu.root_size();
            menu.resize(120, 80, 1.0);
            let green = {
                let drawn = menu.render().expect("renders");
                drawn.pixels[..4].to_vec()
            };
            let regions = menu.read_regions().expect("new");
            let hit = menu.hit(60.0, 40.0);
            let grab = menu.take_grab();
            let said = scene.get_string_for_test("inner");
            scene.set_json("label", &crate::json::Json::Text("two".to_owned()));
            let heard = scene.get_string_for_test("inner");
            tell_side(popout.id, Edge::Bottom);
            let below = scene.get_string_for_test("where");
            menu.dismiss();
            let dismissals = scene.get_int("dismissals");
            scene.set_bool("shown", false);
            let after = scene.popouts();
            drop(menu);
            let gone = scene.get_string_for_test("inner");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert!(closed.is_empty() && after.is_empty());
            assert_eq!(open.len(), 1);
            assert_eq!((popout.edge, popout.align), (Edge::Top, Align::Center));
            assert_eq!(
                (
                    popout.anchor.loc.x,
                    popout.anchor.loc.y,
                    popout.anchor.size.w
                ),
                (100.0, 10.0, 40.0)
            );
            assert_eq!(size, (120.0, 80.0));
            assert_eq!(green, [0, 255, 0, 255]);
            assert_eq!(regions[0].name, "menu", "its own scene's, {regions:?}");
            assert_eq!(hit, Hit::Press);
            assert!(matches!(grab, GrabReport::Held(_)), "{grab:?}");
            assert_eq!(said, "one on solium-popout");
            assert_eq!(heard, "two on solium-popout");
            assert_eq!(below, "bottom");
            assert_eq!(dismissals, 1);
            assert_eq!(gone, "");
        });
    }

    /// A scene that goes with its popout open leaves what was in it to be let
    /// go of: nothing it was bound to is read, and nothing falls over.
    #[test]
    fn a_popout_outlives_the_scene_it_is_written_in_for_a_moment() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted("solium-popout-gone", SCENE, "solium-popout");
            scene.set_bool("shown", true);
            let id = scene.popouts().first().expect("open").id;
            let mut menu = Scene::for_popout(id, "solium-popout").expect("builds");
            menu.resize(120, 80, 1.0);
            drop(scene);
            crate::qml::tick(crate::qml::wake::tests::now());
            let drawn = menu.render().is_ok();
            drop(menu);
            let none = super::any_open();
            let _ = std::fs::remove_dir_all(&directory);
            assert!(drawn);
            assert!(!none, "none is open");
        });
    }
}
