//! What scenes and applications give each other (#369, `qml/exchange.h`):
//! the text on Qt's clipboard, a drag over a scene, and two fingers on a
//! touchpad over one. `crate::exchange` is the half that talks to clients.

use std::ffi::{CString, c_char, c_int};

use super::{Scene, hosted::touched};

#[expect(unsafe_code, reason = "the Qt host is C++; this is its C ABI")]
mod ffi {
    use std::ffi::{c_char, c_double, c_int, c_uint, c_ulonglong};

    use super::super::ffi::Scene;

    // SAFETY: the signatures are qml/exchange.h's.
    unsafe extern "C" {
        pub(super) fn solium_qml_clipboard_set(text: *const c_char, len: usize);
        pub(super) fn solium_qml_clipboard_take(text: *mut *const c_char, len: *mut usize)
        -> c_int;
        pub(super) fn solium_qml_scene_takes_drop(
            scene: *const Scene,
            x: c_double,
            y: c_double,
        ) -> c_int;
        pub(super) fn solium_qml_scene_drag(
            scene: *mut Scene,
            kind: c_int,
            x: c_double,
            y: c_double,
            mimes: *const c_char,
            text: *const c_char,
            text_len: usize,
            uris: *const c_char,
            uris_len: usize,
            buttons: c_uint,
            modifiers: c_uint,
        ) -> c_int;
        pub(super) fn solium_qml_scene_pinch(
            scene: *mut Scene,
            kind: c_int,
            x: c_double,
            y: c_double,
            fingers: c_int,
            scale: c_double,
            degrees: c_double,
            time: c_ulonglong,
        );
    }
}

/// Put `text` on Qt's clipboard, where every field of a scene pastes from, or
/// take away what is there. Not heard as a scene's own copy.
/// `tests::what_an_application_copied_is_pasted_into_a_field_and_back`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn set_clipboard(text: Option<&str>) {
    touched();
    let (at, len) = text.map_or((std::ptr::null(), 0), |text| {
        (text.as_ptr().cast::<c_char>(), text.len())
    });
    // SAFETY: the text outlives the call, which copies it, and is read for no
    // more than its length.
    unsafe { ffi::solium_qml_clipboard_set(at, len) }
}

/// The text a scene copied since this was last asked, if one did.
/// `tests::what_an_application_copied_is_pasted_into_a_field_and_back`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn take_copied() -> Option<String> {
    let (mut at, mut len) = (std::ptr::null::<c_char>(), 0);
    // SAFETY: both pointers are to locals that outlive the call.
    if unsafe { ffi::solium_qml_clipboard_take(&mut at, &mut len) } == 0 || at.is_null() {
        return None;
    }
    // SAFETY: the host's text is `len` bytes, valid until the next take, and
    // this copies them.
    let bytes = unsafe { std::slice::from_raw_parts(at.cast::<u8>(), len) };
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// What is dragged, as far as it is known. Told to a scene as it is dropped;
/// until then only the formats are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Dragged {
    /// The formats it is offered in.
    pub(crate) mimes: Vec<String>,
    pub(crate) text: Option<String>,
    /// Its `text/uri-list`, as it was written.
    pub(crate) uris: Option<String>,
}

/// What a drag does over a scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DragKind {
    /// It comes, or moves.
    Over,
    /// It is let go.
    Drop,
    Leave,
}

/// What two fingers on a touchpad do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Pinch {
    Begin,
    /// How much larger than at the last, 1 as large, and by how many degrees
    /// turned clockwise since.
    Update {
        scale: f64,
        degrees: f64,
    },
    End,
}

impl Scene {
    /// Whether a `DropArea` is at a point.
    /// `tests::a_drop_area_is_what_takes_a_drop`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn takes_drop(&self, x: f64, y: f64) -> bool {
        // SAFETY: the scene is live for as long as `self`.
        unsafe { ffi::solium_qml_scene_takes_drop(self.scene, x, y) != 0 }
    }

    /// A drag over this scene, and whether the `DropArea` there takes it.
    /// `tests::a_drop_area_hears_a_drag_and_its_files`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn drag(
        &mut self,
        x: f64,
        y: f64,
        kind: DragKind,
        dragged: &Dragged,
        buttons: u32,
        modifiers: u32,
    ) -> bool {
        touched();
        let kind: c_int = match kind {
            DragKind::Over => 0,
            DragKind::Drop => 1,
            DragKind::Leave => 2,
        };
        let mimes = CString::new(dragged.mimes.join("\n")).unwrap_or_default();
        // What is in them only once it is let go: a megabyte of text is not
        // copied at every motion, and the formats say what it will be.
        let part = |text: &Option<String>| {
            text.as_ref()
                .filter(|_| kind == 1)
                .map_or((std::ptr::null(), 0), |text| {
                    (text.as_ptr().cast::<c_char>(), text.len())
                })
        };
        let (text, uris) = (part(&dragged.text), part(&dragged.uris));
        // SAFETY: the scene is live for as long as `self`, and every string
        // outlives the call, which copies what it keeps.
        unsafe {
            ffi::solium_qml_scene_drag(
                self.scene,
                kind,
                x,
                y,
                mimes.as_ptr(),
                text.0,
                text.1,
                uris.0,
                uris.1,
                buttons,
                modifiers,
            ) != 0
        }
    }

    /// Two fingers on a touchpad over this scene.
    /// `tests::a_pinch_on_the_touchpad_reaches_a_pinch_handler`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn pinch(&mut self, x: f64, y: f64, pinch: Pinch, fingers: u32, time: u64) {
        touched();
        let (kind, scale, degrees) = match pinch {
            Pinch::Begin => (0, 1.0, 0.0),
            Pinch::Update { scale, degrees } => (1, scale, degrees),
            Pinch::End => (2, 1.0, 0.0),
        };
        let fingers = c_int::try_from(fingers).unwrap_or(2);
        // SAFETY: the scene is live for as long as `self`.
        unsafe {
            ffi::solium_qml_scene_pinch(self.scene, kind, x, y, fingers, scale, degrees, time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DragKind, Dragged, Pinch};
    use crate::qml::hosted::tests::hosted;
    use crate::qml::hosted::{Hit, PointerKind, ScenePointer, SceneTouch, TouchKind};
    use crate::qml::{Scene, qt_test::on_the_qt_thread};

    fn pointer(scene: &mut Scene, x: f64, y: f64, kind: PointerKind, buttons: u32) {
        scene.pointer_event(
            x,
            y,
            &ScenePointer {
                kind,
                buttons,
                modifiers: 0,
                time: 1000,
            },
        );
    }

    /// **An item outside its parents' bounds hears the pointer as in Qt.** A
    /// popup that is a child of a button in a row, drawn above the row: its
    /// points are claimed, its press and its hover reach it, and neither
    /// reaches the row; and once an ancestor clips, nothing is claimed there.
    #[test]
    fn a_child_outside_its_parents_bounds_hears_presses_and_hover() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted(
                "solium-outside-bounds",
                r"import QtQuick
                Item {
                    property int opened: 0
                    property int picked: 0
                    property int over: entry.containsMouse ? 1 : 0
                    property bool clips: false
                    Row {
                        id: row
                        x: 4; y: 24; height: 8; clip: parent.clips
                        Repeater {
                            model: 3
                            Item {
                                width: 16; height: 8
                                MouseArea { anchors.fill: parent; onClicked: opened += 1 }
                            }
                        }
                        Item {
                            width: 8; height: 8
                            Rectangle {
                                x: -30; y: -20; width: 24; height: 12
                                MouseArea {
                                    id: entry
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    onClicked: picked += 1
                                }
                            }
                        }
                    }
                }",
                "outside-1",
            );
            assert_eq!(scene.hit(30.0, 8.0), Hit::Press);
            pointer(&mut scene, 30.0, 8.0, PointerKind::Motion, 0);
            assert_eq!(scene.get_int("over"), 1);
            pointer(&mut scene, 30.0, 8.0, PointerKind::Press(1), 1);
            pointer(&mut scene, 30.0, 8.0, PointerKind::Release(1), 0);
            assert_eq!((scene.get_int("picked"), scene.get_int("opened")), (1, 0));
            pointer(&mut scene, 8.0, 28.0, PointerKind::Press(1), 1);
            pointer(&mut scene, 8.0, 28.0, PointerKind::Release(1), 0);
            assert_eq!((scene.get_int("picked"), scene.get_int("opened")), (1, 1));
            scene.set_bool("clips", true);
            assert_eq!(scene.hit(30.0, 8.0), Hit::Nothing);
            drop(scene);
            let _ = std::fs::remove_dir_all(directory);
        });
    }

    /// **Two fingers on a touchscreen pinch a `PinchHandler`**, as it scales
    /// under them. Qt gathers a finger's motions until the scene is next
    /// drawn, so it is drawn in between as the compositor draws it.
    #[test]
    fn two_fingers_on_a_touchscreen_pinch() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted(
                "solium-two-fingers",
                r"import QtQuick
                Item {
                    property real scaled: pinch.activeScale
                    PinchHandler { id: pinch; target: null }
                }",
                "pinch-1",
            );
            let mut finger = |slot, kind, x, time| {
                scene.touch_event(x, 16.0, &SceneTouch { kind, slot, time });
                let _ = scene.render().expect("the scene renders");
            };
            finger(0, TouchKind::Down, 28.0, 1000);
            finger(1, TouchKind::Down, 36.0, 1010);
            for step in 1..=10_u32 {
                let out = f64::from(step) * 2.0;
                let time = 1010 + u64::from(step) * 10;
                finger(0, TouchKind::Motion, 28.0 - out, time);
                finger(1, TouchKind::Motion, 36.0 + out, time);
            }
            let scaled = scene.get_real("scaled", 0.0);
            assert!(scaled > 1.5, "{scaled}");
            drop(scene);
            let _ = std::fs::remove_dir_all(directory);
        });
    }

    /// **A pinch on a touchpad reaches a `PinchHandler`**, with its scale and
    /// its turn.
    #[test]
    fn a_pinch_on_the_touchpad_reaches_a_pinch_handler() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted(
                "solium-touchpad-pinch",
                r"import QtQuick
                Item {
                    property real scaled: pinch.activeScale
                    property real turned: pinch.activeRotation
                    property int active: pinch.active ? 1 : 0
                    PinchHandler { id: pinch; target: null }
                }",
                "pinch-2",
            );
            scene.pinch(20.0, 16.0, Pinch::Begin, 2, 1000);
            for step in 1..=4 {
                let update = Pinch::Update {
                    scale: 1.2,
                    degrees: 5.0,
                };
                scene.pinch(20.0, 16.0, update, 2, 1000 + step * 8);
            }
            let (scaled, turned) = (scene.get_real("scaled", 0.0), scene.get_real("turned", 0.0));
            assert_eq!(scene.get_int("active"), 1);
            assert!(scaled > 1.5 && turned.abs() > 5.0, "{scaled} {turned}");
            scene.pinch(20.0, 16.0, Pinch::End, 2, 1100);
            assert_eq!(scene.get_int("active"), 0);
            drop(scene);
            let _ = std::fs::remove_dir_all(directory);
        });
    }

    /// **What an application copied is pasted into a field, and what a field
    /// copies is heard**, once, and never the compositor's own setting of it.
    #[test]
    fn what_an_application_copied_is_pasted_into_a_field_and_back() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted(
                "solium-clipboard",
                r"import QtQuick
                Item {
                    property string text: field.text
                    property int copy: 0
                    onCopyChanged: { field.selectAll(); field.copy() }
                    property int paste: 0
                    onPasteChanged: { field.selectAll(); field.paste() }
                    TextInput { id: field; text: 'мир' }
                }",
                "clip-1",
            );
            let _ = super::take_copied();
            super::set_clipboard(Some("привет"));
            assert_eq!(super::take_copied(), None);
            scene.set_int("paste", 1);
            assert_eq!(scene.get_string_for_test("text"), "привет");
            scene.set_int("copy", 1);
            assert_eq!(super::take_copied().as_deref(), Some("привет"));
            assert_eq!(super::take_copied(), None);
            super::set_clipboard(None);
            drop(scene);
            let _ = std::fs::remove_dir_all(directory);
        });
    }

    const DROPS: &str = r"import QtQuick
        Item {
            property string heard: ''
            property int inside: area.containsDrag ? 1 : 0
            DropArea {
                id: area
                x: 10; y: 5; width: 20; height: 20
                keys: ['text/uri-list', 'text/plain']
                onEntered: drag => heard += 'in' + (drag.hasUrls ? 'u' : '') + (drag.hasText ? 't' : '')
                onExited: heard += ' out'
                onDropped: drop => { heard += ' ' + drop.urls.join('|') + ' ' + drop.text; drop.accept() }
            }
            DropArea { x: 40; y: 5; width: 10; height: 10; enabled: false }
        }";

    /// **A `DropArea` is what takes a drop**, and one switched off is not.
    #[test]
    fn a_drop_area_is_what_takes_a_drop() {
        on_the_qt_thread(|| {
            let (directory, scene) = hosted("solium-drop-hit", DROPS, "drop-1");
            assert!(scene.takes_drop(12.0, 8.0));
            assert!(!scene.takes_drop(4.0, 8.0));
            assert!(!scene.takes_drop(42.0, 8.0));
            drop(scene);
            let _ = std::fs::remove_dir_all(directory);
        });
    }

    /// **A `DropArea` hears a drag as it comes, leaves and is let go**, knows
    /// its formats before its data, and is given its files and its text; and
    /// one of a format it does not name is not taken.
    #[test]
    fn a_drop_area_hears_a_drag_and_its_files() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted("solium-drop", DROPS, "drop-2");
            let mut dragged = Dragged {
                mimes: vec!["text/uri-list".to_owned(), "text/plain".to_owned()],
                ..Dragged::default()
            };
            let over = DragKind::Over;
            assert!(scene.drag(12.0, 8.0, over, &dragged, 1, 0));
            assert_eq!(scene.get_int("inside"), 1);
            assert!(!scene.drag(4.0, 8.0, over, &dragged, 1, 0));
            assert_eq!(scene.get_int("inside"), 0);
            assert!(scene.drag(14.0, 8.0, over, &dragged, 1, 0));
            scene.drag(0.0, 0.0, DragKind::Leave, &dragged, 1, 0);
            assert_eq!(scene.get_int("inside"), 0);
            assert_eq!(scene.get_string_for_test("heard"), "inut outinut out");
            dragged.text = Some("два".to_owned());
            dragged.uris =
                Some("# from a file manager\r\nfile:///a%20b\r\nfile:///c\r\n".to_owned());
            assert!(scene.drag(14.0, 8.0, DragKind::Drop, &dragged, 0, 0));
            assert!(
                scene
                    .get_string_for_test("heard")
                    .ends_with(" file:///a b|file:///c два"),
                "{}",
                scene.get_string_for_test("heard")
            );
            let image = Dragged {
                mimes: vec!["image/png".to_owned()],
                ..Dragged::default()
            };
            assert!(!scene.drag(14.0, 8.0, over, &image, 1, 0));
            scene.drag(0.0, 0.0, DragKind::Leave, &image, 1, 0);
            drop(scene);
            let _ = std::fs::remove_dir_all(directory);
        });
    }
}
