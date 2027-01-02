//! The regions of a hosted scene: the items the compositor draws something
//! for, named by `Solium.region` or given a `Solium.material`, each where its
//! scene draws it this frame (#199, `qml/region.h`).

use std::ffi::{CStr, c_char, c_int, c_uint};

use smithay::utils::{Logical, Point, Rectangle, Size};

use super::Scene;
use solium_effects::fragment::Corners;

#[expect(unsafe_code, reason = "the Qt host is C++; this is its C ABI")]
mod ffi {
    use std::ffi::{c_int, c_uint};

    unsafe extern "C" {
        pub(super) fn solium_qml_scene_read_regions(
            scene: *mut super::super::ffi::Scene,
            out: *mut super::Raw,
            cap: c_int,
            again: c_int,
        ) -> c_int;
        pub(super) fn solium_qml_scene_set_region_drawn(
            scene: *mut super::super::ffi::Scene,
            id: c_uint,
            drawn: c_int,
        );
        pub(super) fn solium_qml_scene_set_region_texture(
            scene: *mut super::super::ffi::Scene,
            id: c_uint,
            lent: *const super::RawLent,
        );
        pub(super) fn solium_qml_scene_set_region_shown(
            scene: *mut super::super::ffi::Scene,
            id: c_uint,
            shown: c_int,
            x: f64,
            y: f64,
            width: f64,
            height: f64,
        );
    }
}

/// `SoliumQmlRegion` in `qml/region.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Raw {
    id: c_uint,
    name: *const c_char,
    material: *const c_char,
    material_revision: u64,
    picture: *const c_char,
    picture_color: [f64; 4],
    picture_card: f64,
    picture_instead: c_int,
    picture_covers: c_int,
    picture_texture: c_int,
    picture_part: [f64; 4],
    width: f64,
    height: f64,
    corners: [f64; 8],
    radii: [f64; 4],
    smoothing: f64,
    opacity: f64,
    own_opacity: f64,
    clip: [f64; 4],
    clipped: c_int,
}

impl Raw {
    const NONE: Self = Self {
        id: 0,
        name: std::ptr::null(),
        material: std::ptr::null(),
        material_revision: 0,
        picture: std::ptr::null(),
        picture_color: [0.0; 4],
        picture_card: 0.0,
        picture_instead: 0,
        picture_covers: 0,
        picture_texture: 0,
        picture_part: [0.0; 4],
        width: 0.0,
        height: 0.0,
        corners: [0.0; 8],
        radii: [0.0; 4],
        smoothing: 0.0,
        opacity: 0.0,
        own_opacity: 0.0,
        clip: [0.0; 4],
        clipped: 0,
    };
}

/// How many regions a read has room for at first: a scene with more is read
/// once more with room for all.
/// `tests::a_scene_of_many_regions_is_read_whole`.
const ROOM: usize = 16;

/// What a `Thumbnail` is told of its picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    /// There is none.
    Nothing,
    /// There is, of what is here in its scene.
    At(Rectangle<i32, Logical>),
    /// Its window has closed, and a scene that was lent the picture may keep
    /// the last of it.
    Closed,
}

/// `SoliumLent` in `region.h`.
#[repr(C)]
struct RawLent {
    number: u64,
    fd: c_int,
    stride: c_int,
    modifier: u64,
    fourcc: c_uint,
    width: c_int,
    height: c_int,
    fence: c_int,
}

/// One item of a hosted scene the compositor draws something for, in the
/// scene's own logical pixels.
/// `tests::a_region_is_where_its_item_is_drawn`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Region {
    /// Its number, which no other item of the process has.
    pub(crate) id: u32,
    /// `Solium.region`; empty for one with only a material.
    pub(crate) name: String,
    /// `Solium.material` as JSON, `{"material": …}`; `None` for none.
    pub(crate) material: Option<String>,
    /// How many times its material has changed.
    pub(crate) revision: u64,
    /// What it is a picture of, for a `Thumbnail`.
    pub(crate) picture: Option<crate::thumbnail::Subject>,
    /// What is under its picture where that is see-through, premultiplied.
    pub(crate) under: [f32; 4],
    /// How opaque the card is that its picture is on, its opacity with it.
    pub(crate) card: f64,
    /// Whether it is there instead of the window it pictures: that window is
    /// drawn nowhere else meanwhile.
    pub(crate) instead: bool,
    /// Whether its picture keeps its own shape and covers it.
    pub(crate) covers: bool,
    /// Whether its scene draws the picture, lent it as a texture
    /// (`crate::lent`).
    pub(crate) texture: bool,
    /// Whether it has been lent one.
    pub(crate) lent: bool,
    /// The part of what it pictures that it shows, in that one's logical
    /// pixels; `None` for all of it.
    pub(crate) part: Option<Rectangle<f64, Logical>>,
    /// The item's own size, before any transform.
    pub(crate) size: Size<f64, Logical>,
    /// Where its corners are drawn: top-left, top-right, bottom-right and
    /// bottom-left.
    pub(crate) corners: [Point<f64, Logical>; 4],
    /// Its corner radii, in its own pixels.
    pub(crate) radii: Corners,
    /// `Solium.smoothing`, 0 to 1: how far its corners ease into its sides.
    pub(crate) smoothing: f64,
    /// Its opacity, its ancestors' included: 0 while it is not visible.
    pub(crate) opacity: f64,
    /// Its own, its ancestors' left out.
    pub(crate) own_opacity: f64,
    /// What its ancestors clip it to.
    pub(crate) clip: Option<Rectangle<f64, Logical>>,
}

/// How far from upright an item's sides may be drawn and still be a
/// rectangle: below what a pixel of any screen shows.
const UPRIGHT: f64 = 1.0 / 256.0;

impl Region {
    /// The rectangle it is drawn as; `None` for one that is turned, sheared,
    /// mirrored or has no area. `tests::a_turned_item_is_no_rectangle`.
    pub(crate) fn upright(&self) -> Option<Rectangle<f64, Logical>> {
        let [top_left, top_right, bottom_right, bottom_left] = self.corners;
        let near = |a: f64, b: f64| (a - b).abs() < UPRIGHT;
        let upright = near(top_left.y, top_right.y)
            && near(bottom_left.y, bottom_right.y)
            && near(top_left.x, bottom_left.x)
            && near(top_right.x, bottom_right.x)
            && bottom_right.x > top_left.x
            && bottom_right.y > top_left.y;
        upright.then(|| {
            Rectangle::new(
                top_left,
                (bottom_right.x - top_left.x, bottom_right.y - top_left.y).into(),
            )
        })
    }

    /// The upright box round where it is drawn.
    /// `tests::a_turned_item_is_no_rectangle`.
    pub(crate) fn bounds(&self) -> Rectangle<f64, Logical> {
        let edge = |of: fn(&Point<f64, Logical>) -> f64, pick: fn(f64, f64) -> f64| {
            self.corners.iter().map(of).reduce(pick).unwrap_or_default()
        };
        let (left, right) = (edge(|at| at.x, f64::min), edge(|at| at.x, f64::max));
        let (top, bottom) = (edge(|at| at.y, f64::min), edge(|at| at.y, f64::max));
        Rectangle::new((left, top).into(), (right - left, bottom - top).into())
    }

    /// How much larger it is drawn than it is, along its top edge: what its
    /// radii are drawn larger by.
    /// `tests::a_region_is_where_its_item_is_drawn`.
    pub(crate) fn zoom(&self) -> f64 {
        let [from, to, ..] = self.corners;
        if self.size.w > 0.0 {
            (to.x - from.x).hypot(to.y - from.y) / self.size.w
        } else {
            1.0
        }
    }
}

/// A string the host handed out, copied; empty for none.
#[expect(unsafe_code, reason = "reading a string the host lent")]
fn text(given: *const c_char) -> String {
    if given.is_null() {
        return String::new();
    }
    // SAFETY: the host's strings are NUL-terminated and live until the
    // scene's next read, which is after this.
    unsafe { CStr::from_ptr(given) }
        .to_string_lossy()
        .into_owned()
}

/// A colour's share, for GL.
#[expect(clippy::cast_possible_truncation, reason = "a share of one")]
fn colour(share: f64) -> f32 {
    share as f32
}

impl From<&Raw> for Region {
    fn from(raw: &Raw) -> Self {
        let [ax, ay, bx, by, cx, cy, dx, dy] = raw.corners;
        let [top_left, top_right, bottom_right, bottom_left] = raw.radii;
        let material = text(raw.material);
        let [x, y, w, h] = raw.clip;
        Self {
            id: raw.id,
            name: text(raw.name),
            material: (!material.is_empty()).then_some(material),
            revision: raw.material_revision,
            picture: crate::thumbnail::Subject::read(&text(raw.picture)),
            under: raw.picture_color.map(colour),
            card: raw.picture_card,
            instead: raw.picture_instead != 0,
            covers: raw.picture_covers != 0,
            texture: raw.picture_texture != 0,
            lent: raw.picture_texture == 2,
            part: Some(raw.picture_part)
                .filter(|[_, _, w, h]| *w > 0.0 && *h > 0.0)
                .map(|[x, y, w, h]| Rectangle::new((x, y).into(), (w, h).into())),
            size: (raw.width, raw.height).into(),
            corners: [
                (ax, ay).into(),
                (bx, by).into(),
                (cx, cy).into(),
                (dx, dy).into(),
            ],
            radii: Corners {
                top_left,
                top_right,
                bottom_left,
                bottom_right,
            },
            smoothing: raw.smoothing,
            opacity: raw.opacity,
            own_opacity: raw.own_opacity,
            clip: (raw.clipped != 0)
                .then(|| Rectangle::new((x, y).into(), (w.max(0.0), h.max(0.0)).into())),
        }
    }
}

impl Scene {
    /// The scene's regions, when anything in it changed since they were last
    /// read; `None` when nothing did, so a still scene costs one question.
    /// Its items are polished first, so each is where this frame draws it.
    /// `tests::a_still_scene_is_not_asked_for_its_regions`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn read_regions(&mut self) -> Option<Vec<Region>> {
        let mut raw = [Raw::NONE; ROOM];
        // SAFETY: the scene lives as long as `self`, and `raw` has the room
        // it is said to have.
        let count = unsafe {
            ffi::solium_qml_scene_read_regions(
                self.scene,
                raw.as_mut_ptr(),
                c_int::try_from(ROOM).unwrap_or(0),
                0,
            )
        };
        let count = usize::try_from(count).ok()?;
        if count <= ROOM {
            return Some(raw.iter().take(count).map(Region::from).collect());
        }
        let mut raw = vec![Raw::NONE; count];
        // SAFETY: as above.
        let held = unsafe {
            ffi::solium_qml_scene_read_regions(
                self.scene,
                raw.as_mut_ptr(),
                c_int::try_from(count).unwrap_or(0),
                1,
            )
        };
        let held = usize::try_from(held).unwrap_or(0);
        Some(raw.iter().take(held).map(Region::from).collect())
    }

    /// Tell a `Thumbnail` how large what it pictures is and where in the
    /// scene, or that it has no picture.
    /// `tests::a_thumbnail_is_a_hole_in_its_scene_while_it_is_shown`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn set_region_shown(&mut self, id: u32, of: Shown) {
        super::hosted::touched();
        let (shown, place) = match of {
            Shown::Nothing => (0, Rectangle::default()),
            Shown::At(place) => (1, place),
            Shown::Closed => (2, Rectangle::default()),
        };
        // SAFETY: the scene lives as long as `self`.
        unsafe {
            ffi::solium_qml_scene_set_region_shown(
                self.scene,
                id,
                shown,
                f64::from(place.loc.x),
                f64::from(place.loc.y),
                f64::from(place.size.w),
                f64::from(place.size.h),
            );
        }
    }

    /// Lend a `Thumbnail { texture: true }` its picture: `buffer` as it is
    /// once `fence` is signalled.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn set_region_texture(
        &mut self,
        id: u32,
        buffer: &super::Target,
        fence: Option<std::os::fd::OwnedFd>,
    ) -> anyhow::Result<()> {
        use std::os::fd::IntoRawFd as _;
        super::hosted::touched();
        let (fd, stride, modifier, fourcc) = buffer.as_ffi()?;
        let lent = RawLent {
            number: buffer.id,
            fd,
            stride,
            modifier,
            fourcc,
            width: buffer.width,
            height: buffer.height,
            fence: fence.map_or(-1, std::os::fd::OwnedFd::into_raw_fd),
        };
        // SAFETY: the scene lives as long as `self`; the host copies the
        // plane's descriptor and takes the fence's.
        unsafe { ffi::solium_qml_scene_set_region_texture(self.scene, id, &raw const lent) };
        Ok(())
    }

    /// Say whether something is drawn behind a region's item
    /// (`Solium.materialState`).
    /// `tests::an_item_is_told_whether_its_material_is_drawn`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn set_region_drawn(&mut self, id: u32, drawn: bool) {
        super::hosted::touched();
        // SAFETY: the scene lives as long as `self`.
        unsafe { ffi::solium_qml_scene_set_region_drawn(self.scene, id, c_int::from(drawn)) }
    }
}

#[cfg(test)]
mod tests {
    use crate::qml::hosted::tests::hosted;
    use crate::qml::qt_test::on_the_qt_thread;
    use crate::qml::wake::tests::now;

    /// `body` inside an `Item` in a scene of 400 by 200.
    fn scene(name: &str, body: &str) -> (std::path::PathBuf, crate::qml::Scene) {
        let (directory, mut scene) = hosted(
            name,
            &format!("import QtQuick\nimport Solium\nItem {{ {body} }}\n"),
            name,
        );
        scene.resize(400, 200, 1.0);
        (directory, scene)
    }

    /// **A region is where its item is drawn this frame**, through a scaled
    /// parent and a positioner that has not laid it out yet: its rectangle,
    /// its radii with it, its opacity its ancestors' included, and what they
    /// clip it to.
    #[test]
    fn a_region_is_where_its_item_is_drawn() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-place",
                r#"
                Item { x: 100; y: 20; width: 60; height: 15; clip: true; opacity: 0.5
                    Item { scale: 2; transformOrigin: Item.TopLeft
                        Row { spacing: 4
                            Rectangle { width: 10; height: 10 }
                            Rectangle { width: 10; height: 10; radius: 3; opacity: 0.5
                                Solium.region: "card"
                                Solium.material: "blur" } } } }"#,
            );
            let read = scene.read_regions().expect("new");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            let [card] = read.as_slice() else {
                panic!("{read:?}");
            };
            assert_eq!(card.name, "card");
            assert_eq!(card.material.as_deref(), Some(r#"{"material":"blur"}"#));
            let at = card.upright().expect("upright");
            assert_eq!(
                (at.loc.x, at.loc.y, at.size.w, at.size.h),
                (128.0, 20.0, 20.0, 20.0)
            );
            assert!((card.zoom() - 2.0).abs() < 1e-9);
            assert!((card.radii.top_left - 3.0).abs() < 1e-9);
            assert!((card.opacity - 0.25).abs() < 1e-9);
            let clip = card.clip.expect("clipped");
            assert_eq!((clip.loc.x, clip.size.w, clip.size.h), (100.0, 60.0, 15.0));
        });
    }

    /// **Regions are read in the order their items are painted**, not in the
    /// order they were made: a material that lies over another is drawn over
    /// it. By `z`, then as declared; what is in an item over it, but for a `z`
    /// under 0.
    #[test]
    fn regions_are_read_in_the_order_their_items_are_painted() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-paint-order",
                r#"
                Rectangle { width: 10; height: 10; z: 1; Solium.region: "over" }
                Loader { active: true; sourceComponent: Rectangle {
                    width: 10; height: 10; Solium.region: "under"
                    Rectangle { width: 5; height: 5; Solium.region: "inside" }
                    Rectangle { width: 5; height: 5; z: -1; Solium.region: "behind" } } }
                Rectangle { width: 10; height: 10; Solium.region: "between" }"#,
            );
            let read = scene.read_regions().expect("new");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            let names: Vec<_> = read.iter().map(|region| region.name.as_str()).collect();
            assert_eq!(names, ["behind", "under", "inside", "between", "over"]);
        });
    }

    /// **A region is where its item will be drawn before the scene ever is**:
    /// the scene is laid out at its monitor's size when it is put there, not
    /// by its first draw, and one laid out anew has its regions read again.
    #[test]
    fn a_regions_place_is_right_before_the_scene_is_drawn() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted(
                "solium-region-first",
                "import QtQuick\nimport Solium\nItem { Rectangle { anchors.right: parent.right\n\
                 width: 20; height: 10; Solium.material: \"glass\" } }\n",
                "solium-region-first",
            );
            let mut across = |width: i32| {
                scene.set_stance(0, smithay::utils::Rectangle::from_size((width, 200).into()));
                let read = scene.read_regions().expect("laid out anew");
                read[0].upright().expect("upright").loc.x
            };
            let places = (across(400), across(300));
            scene.resize(200, 200, 1.0);
            let _ = scene.render();
            let resized = scene.read_regions().expect("resized and drawn");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!(places, (380.0, 280.0));
            assert!((resized[0].upright().expect("upright").loc.x - 180.0).abs() < 1e-9);
        });
    }

    /// **A still scene is not asked for its regions**, nor drawn: a read after
    /// a render that changed nothing says nothing, a move of the item's parent says
    /// where it is now, and a scene with no region never reads.
    #[test]
    fn a_still_scene_is_not_asked_for_its_regions() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-still",
                r#"property real at: 0
                Item { x: parent.at; width: 50; height: 50
                    Rectangle { anchors.fill: parent; Solium.region: "a" } }"#,
            );
            assert_eq!(scene.read_regions().map(|read| read.len()), Some(1));
            // Qt asks for one frame more while it makes a scene's first.
            let drawn: Vec<bool> = (0..4)
                .map(|_| scene.render().is_ok_and(|drawn| drawn.changed))
                .collect();
            let still = scene.read_regions();
            scene.set_json("at", &crate::json::Json::Number(30.5));
            let moved = scene.read_regions();
            let (other, mut none) = super::tests::scene("solium-region-none", "Rectangle { }");
            let without = none.read_regions();
            drop((scene, none));
            let _ = std::fs::remove_dir_all(&directory);
            let _ = std::fs::remove_dir_all(&other);
            assert_eq!(drawn[2..], [false; 2], "a still scene was drawn: {drawn:?}");
            assert_eq!(still, None, "a still scene was read");
            assert_eq!(without, None, "a scene without regions was read");
            let moved = moved.expect("moved");
            assert!((moved[0].bounds().loc.x - 30.5).abs() < 1e-9);
        });
    }

    /// **A thumbnail knows how opaque the card it is on is**: the rectangles
    /// it is in whole, each as faded as it is drawn, and none it sticks out
    /// of.
    #[test]
    fn a_thumbnail_knows_how_opaque_the_card_it_is_on_is() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-card",
                r##"Rectangle { width: 200; height: 100; color: "#80000000"
                    Item { opacity: 0.5
                        Rectangle { width: 100; height: 50; color: "black"
                            Thumbnail { width: 50; height: 20; window: 1 }
                            Thumbnail { width: 100.0000001; height: 20; window: 4 }
                            Thumbnail { width: 150; height: 20; window: 2 }
                            Thumbnail { width: 250; height: 20; window: 3 } } } }"##,
            );
            let read = scene.read_regions().expect("new");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            let half = 128.0 / 255.0;
            for (width, wanted) in [
                (50.0, 1.0 - (1.0 - half) * 0.5),
                // All of the card, and a rounding more.
                (100.000_000_1, 1.0 - (1.0 - half) * 0.5),
                (150.0, half),
                (250.0, 0.0),
            ] {
                let card = read
                    .iter()
                    .find(|each| (each.size.w - width).abs() < 1e-9)
                    .map(|each| each.card)
                    .expect("read");
                assert!((card - wanted).abs() < 1e-3, "{width}: {card}");
            }
        });
    }

    /// **A turned item is no rectangle**, and its bounds are the box round it.
    #[test]
    fn a_turned_item_is_no_rectangle() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-turned",
                r#"Rectangle { x: 100; y: 100; width: 100; height: 20; rotation: 90
                    Solium.region: "a" }"#,
            );
            let read = scene.read_regions().expect("new");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!(read[0].upright(), None);
            let bounds = read[0].bounds();
            assert!((bounds.size.w - 20.0).abs() < 1e-9 && (bounds.size.h - 100.0).abs() < 1e-9);
            assert!((read[0].zoom() - 1.0).abs() < 1e-9);
        });
    }

    /// **An item's own radius is its region's**, each corner's where it has
    /// one, and `Solium.radius` is instead of it: for an item that draws
    /// nothing itself.
    #[test]
    fn an_items_radius_is_its_regions() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-radius",
                r#"
                Rectangle { width: 50; height: 50; radius: 8; topRightRadius: 2; Solium.region: "a" }
                Item { width: 50; height: 50; Solium.region: "b"; Solium.radius: [1, 2, 3, 4] }
                Item { width: 50; height: 50; Solium.region: "c"; Solium.radius: 5 }
                Item { width: 50; height: 50; Solium.region: "d" }"#,
            );
            let read = scene.read_regions().expect("new");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            let radii: Vec<[f64; 4]> = read
                .iter()
                .map(|each| {
                    let radii = each.radii;
                    [
                        radii.top_left,
                        radii.top_right,
                        radii.bottom_right,
                        radii.bottom_left,
                    ]
                })
                .collect();
            assert_eq!(
                radii,
                [
                    [8.0, 2.0, 8.0, 8.0],
                    [1.0, 2.0, 3.0, 4.0],
                    [5.0; 4],
                    [0.0; 4]
                ]
            );
        });
    }

    /// **An item's smoothing is its region's**, held to 0..1, none for one
    /// that is not a number, and a change of it alone is read again though
    /// the scene draws nothing new.
    #[test]
    fn an_items_smoothing_is_its_regions() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-smoothing",
                r#"property real at: 0
                Item { width: 50; height: 50; Solium.region: "a"; Solium.radius: 8; Solium.smoothing: parent.at }
                Item { width: 50; height: 50; Solium.region: "b"; Solium.smoothing: 2.5 }
                Item { width: 50; height: 50; Solium.region: "c"; Solium.smoothing: -1 }
                Item { width: 50; height: 50; Solium.region: "d"; Solium.smoothing: 0 / 0 }
                Item { width: 50; height: 50; Solium.region: "e" }"#,
            );
            let smoothing = |read: &[super::Region]| -> Vec<f64> {
                read.iter().map(|each| each.smoothing).collect()
            };
            let first = scene.read_regions().expect("new");
            let _ = scene.render();
            let _ = scene.render();
            let still = scene.read_regions();
            scene.set_json("at", &crate::json::Json::Number(0.5));
            let moved = scene.read_regions();
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!(smoothing(&first), [0.0, 1.0, 0.0, 0.0, 0.0]);
            drop(still);
            assert_eq!(
                moved.as_deref().map(smoothing),
                Some(vec![0.5, 1.0, 0.0, 0.0, 0.0])
            );
        });
    }

    /// **A material that says the same is no change**: a binding that gives
    /// an object makes a new one each time it runs; one whose number moved
    /// is, though the scene draws nothing new for it.
    #[test]
    fn a_material_that_says_the_same_is_no_change() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-same",
                r#"property real tint: 0.1; property int other: 0
                Item { width: 50; height: 50
                    Solium.material: ({ effect: "blur", tint: parent.tint + 0 * parent.other }) }"#,
            );
            let first = scene.read_regions().expect("new");
            assert!(scene.render().is_ok());
            scene.set_json("other", &crate::json::Json::Number(1.0));
            let same = scene.read_regions();
            scene.set_json("tint", &crate::json::Json::Number(0.2));
            let moved = scene.read_regions().expect("the tint moved");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!(same, None, "a material said again was a change");
            assert_eq!(moved[0].revision, first[0].revision + 1);
            assert_eq!(moved[0].id, first[0].id);
        });
    }

    /// **A material's colour is four numbers**, red, green, blue and alpha,
    /// so a param may be bound to a colour and animate with it.
    #[test]
    fn a_materials_colour_is_four_numbers() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-colour",
                r#"Item { width: 50; height: 50
                    Solium.material: ({ effect: "shade", color: Qt.rgba(1, 0, 0, 1) }) }"#,
            );
            let read = scene.read_regions().expect("new");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!(
                read[0].material.as_deref(),
                Some(r#"{"material":{"color":[1,0,0,1],"effect":"shade"}}"#)
            );
        });
    }

    /// **An item is told whether its material is drawn**: `"off"` until the
    /// compositor says so, `"full"` while it does.
    #[test]
    fn an_item_is_told_whether_its_material_is_drawn() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-state",
                r#"property alias shown: card.opacity
                Item { id: card; width: 50; height: 50; Solium.material: "blur"
                    opacity: Solium.materialState === "full" ? 1 : 0.5 }"#,
            );
            let read = scene.read_regions().expect("new");
            let halves = |opacity: f64| (opacity * 2.0).round() as i32;
            let before = halves(read[0].opacity);
            scene.set_region_drawn(read[0].id, true);
            let drawn = halves(scene.read_regions().expect("it changed")[0].opacity);
            scene.set_region_drawn(read[0].id, false);
            let off = halves(scene.read_regions().expect("it changed")[0].opacity);
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!((before, drawn, off), (1, 2, 1));
        });
    }

    /// **A scene of many regions is read whole**, and an item that loses its
    /// name and its material, or goes, is no region any more.
    #[test]
    fn a_scene_of_many_regions_is_read_whole() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-many",
                r#"property int count: 40
                Repeater { model: parent.count
                    Rectangle { x: index; width: 1; height: 1; Solium.region: "icon" + index } }"#,
            );
            let many = scene.read_regions().map(|read| read.len());
            scene.set_json("count", &crate::json::Json::Number(0.0));
            let none = scene.read_regions().map(|read| read.len());
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!((many, none), (Some(40), Some(0)));
        });
    }

    /// **A thumbnail may show a part of its window**, and another is read at
    /// once; with none, it shows all of it.
    #[test]
    fn a_thumbnail_says_which_part_of_its_window_it_shows() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-part",
                r#"
                property bool part: true
                Thumbnail { window: 12; width: 200; height: 100
                    source: part ? Qt.rect(5, 6, 70, 80) : Qt.rect(0, 0, 0, 0) }"#,
            );
            let some = scene.read_regions().expect("new")[0].part;
            scene.set_bool("part", false);
            let all = scene.read_regions().expect("changed")[0].part;
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            let wanted = smithay::utils::Rectangle::new((5.0, 6.0).into(), (70.0, 80.0).into());
            assert_eq!((some, all), (Some(wanted), None));
        });
    }

    /// **A changed material asks for a frame**, though it changes no pixel of
    /// its scene: changed by a `Timer` while nothing is drawn, the drain says
    /// a frame is wanted.
    #[test]
    fn a_changed_material_asks_for_a_frame() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-asks",
                r#"Item { id: card; width: 50; height: 50; property real tint: 0
                    Solium.material: ({ effect: "blur", tint: tint })
                    Timer { interval: 100; running: true; onTriggered: card.tint = 1 } }"#,
            );
            let _ = scene.read_regions();
            assert!(scene.render().is_ok());
            crate::qml::tick(now());
            let _ = scene.read_regions();
            let _ = scene.render();
            let mut asked = false;
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                asked |= crate::qml::drain(now(), true);
            }
            let read = scene.read_regions();
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert!(asked, "nothing asked for a frame");
            assert!(read.is_some());
        });
    }

    /// **A scene that cannot be lent a texture has the picture as before**:
    /// drawn in software, an item asked to be one is a hole the compositor
    /// draws through, and says it has no texture.
    #[test]
    fn a_thumbnail_asked_for_as_a_texture_says_so() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-texture",
                r#"
                property string told: picture.texture + " " + picture.ready + " " + picture.closed
                Thumbnail { id: picture; window: 12; texture: true; width: 200; height: 100 }"#,
            );
            let read = scene.read_regions().expect("new");
            let told = scene.get_string_for_test("told");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!((read[0].texture, read[0].lent), (false, false));
            assert_eq!(told, "true false false");
        });
    }

    /// **What changes while a scene is drawn is in its next frame**, and not
    /// left until something else changes.
    #[test]
    fn a_change_made_while_a_scene_is_drawn_is_drawn_next() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-during",
                r##"
                id: root
                Rectangle { id: sheet; anchors.fill: parent; color: "#ff0000" }
                Connections { target: root.Window.window
                    function onAfterSynchronizing() { sheet.color = "#00ff00" } }"##,
            );
            let pixel = |scene: &mut crate::qml::Scene| {
                let drawn = scene.render().expect("renders");
                drawn.pixels[..4].to_vec()
            };
            let first = pixel(&mut scene);
            let next = pixel(&mut scene);
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!((first, next), (vec![0, 0, 255, 255], vec![0, 255, 0, 255]));
        });
    }

    /// **A thumbnail is a hole in its scene while it is shown**: what the
    /// scene drew under it is taken out in its rounded shape and as far as it
    /// is opaque, its corner is left, what the scene draws over it stays, and
    /// it has the size of what it pictures. With no picture it is nothing.
    #[test]
    fn a_thumbnail_is_a_hole_in_its_scene_while_it_is_shown() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-thumbnail",
                r##"
                property bool over: false
                property bool half: false
                Rectangle { anchors.fill: parent; color: "#ff0000"
                    Thumbnail { id: picture; window: 12; radius: 20
                        width: 200; height: 100; opacity: half ? 0.5 : 1
                        Rectangle { visible: over; x: 90; y: 40; width: 20; height: 20; color: "#00ff00" } } }
                property string told: picture.shown + " " + picture.sourceWidth + "x" + picture.implicitHeight
                    + " " + picture.place.x + "," + picture.place.y"##,
            );
            // The four bytes of a pixel, blue first.
            let pixel = |scene: &mut crate::qml::Scene, x: usize, y: usize| {
                let drawn = scene.render().expect("renders");
                let at = y * drawn.stride + 4 * x;
                drawn.pixels[at..at + 4].to_vec()
            };
            let red = vec![0, 0, 255, 255];
            let read = scene.read_regions().expect("new");
            let whole = pixel(&mut scene, 100, 50);
            let before = scene.get_string_for_test("told");
            let id = read[0].id;
            scene.set_region_shown(
                id,
                super::Shown::At(smithay::utils::Rectangle::new(
                    (40, -30).into(),
                    (1600, 800).into(),
                )),
            );
            crate::qml::tick(now() + std::time::Duration::from_millis(16));
            let hole = pixel(&mut scene, 100, 50);
            let corner = pixel(&mut scene, 1, 1);
            let beside = pixel(&mut scene, 300, 150);
            let told = scene.get_string_for_test("told");
            scene.set_bool("over", true);
            crate::qml::tick(now() + std::time::Duration::from_millis(32));
            let label = pixel(&mut scene, 100, 50);
            scene.set_bool("over", false);
            scene.set_bool("half", true);
            crate::qml::tick(now() + std::time::Duration::from_millis(48));
            let half = pixel(&mut scene, 100, 50);
            scene.set_region_shown(id, super::Shown::Nothing);
            crate::qml::tick(now() + std::time::Duration::from_millis(64));
            let after = pixel(&mut scene, 100, 50);
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!(
                read[0].picture,
                Some(crate::thumbnail::Subject::Window(12)),
                "{read:?}"
            );
            assert_eq!(before, "false 0x0 0,0");
            assert_eq!(whole, red, "nothing is taken out with no picture");
            assert_eq!(told, "true 1600x800 40,-30");
            assert_eq!(hole, vec![0; 4]);
            assert_eq!(corner, red, "outside its rounded corner");
            assert_eq!(beside, red);
            assert_eq!(label, vec![0, 255, 0, 255]);
            assert!(
                (126..=129).contains(&half[3]) && (126..=129).contains(&half[2]),
                "{half:?}"
            );
            assert_eq!(after, red);
        });
    }

    /// **A thumbnail's hole follows its `Solium.smoothing`**, and is cut anew
    /// when that alone changes: just past a corner's arc, on its top row, an
    /// arc takes out what is under it whole and an eased corner only part.
    #[test]
    fn a_thumbnails_hole_follows_its_smoothing() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = scene(
                "solium-region-smoothed-hole",
                r##"
                property real eased: 0
                Rectangle { anchors.fill: parent; color: "#ff0000"
                    Thumbnail { window: 12; radius: 48; width: 300; height: 120
                        Solium.smoothing: eased } }"##,
            );
            // How much red is left at a pixel.
            let red = |scene: &mut crate::qml::Scene, x: usize| {
                let drawn = scene.render().expect("renders");
                drawn.pixels[4 * x + 2]
            };
            let read = scene.read_regions().expect("new");
            scene.set_region_shown(
                read[0].id,
                super::Shown::At(smithay::utils::Rectangle::new(
                    (0, 0).into(),
                    (300, 120).into(),
                )),
            );
            crate::qml::tick(now() + std::time::Duration::from_millis(16));
            let (arc, far) = (red(&mut scene, 48), red(&mut scene, 150));
            scene.set_json("eased", &crate::json::Json::Number(1.0));
            crate::qml::tick(now() + std::time::Duration::from_millis(32));
            let (eased, middle) = (red(&mut scene, 48), red(&mut scene, 150));
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!((far, middle), (0, 0), "the straight side is cut whole");
            assert!(arc < 32, "{arc}");
            assert!(eased > 64, "{eased}");
        });
    }
}
