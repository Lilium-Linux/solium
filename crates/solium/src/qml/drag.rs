//! `Solium.drag`, published from here when a drag changes
//! (`tests::a_published_drag_reaches_solium_drag`).

use std::ffi::CString;

#[expect(unsafe_code, reason = "the Qt host is C++; this is its C ABI")]
mod ffi {
    use std::ffi::{c_char, c_int};

    unsafe extern "C" {
        pub(super) fn solium_qml_drag_publish(json: *const c_char) -> c_int;
    }
}

/// Hand Qt the drag as `Solium.drag` reads it, one JSON object. False when Qt
/// could not take it, before it has started, so the caller sends it again.
/// `tests::a_published_drag_reaches_solium_drag`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn publish(json: &str) -> bool {
    // Nothing of Qt off its own thread: a test that runs a whole pass has
    // none, and another's scenes may be reading this on the one that has.
    #[cfg(test)]
    if !super::qt_test::is_the_qt_thread() {
        return false;
    }
    // A value a binding reads can move a scene's items.
    super::hosted::touched();
    let Ok(json) = CString::new(json) else {
        return false;
    };
    // SAFETY: `json` outlives the call; the host copies what it keeps.
    unsafe { ffi::solium_qml_drag_publish(json.as_ptr()) != 0 }
}

#[cfg(test)]
mod tests {
    use crate::qml::{Scene, pointer::tests::written, qt_test::on_the_qt_thread};

    /// **What the compositor publishes of a drag reaches `Solium.drag` in
    /// every object of a scene**, each value notified when it changes, and
    /// two that changed together seen together.
    #[test]
    fn a_published_drag_reaches_solium_drag() {
        on_the_qt_thread(|| {
            let (directory, path) = written(
                "solium-drag-published",
                r#"
                import QtQuick
                import Solium
                Item {
                    readonly property string drag: [
                        Solium.drag.state, Solium.drag.action, Solium.drag.mimeTypes.join("+"),
                        Solium.drag.icon, Solium.drag.width, Solium.drag.height,
                        Solium.drag.margin, Solium.drag.velocity.x, Solium.drag.velocity.y,
                        Solium.drag.progress
                    ].join(" ")
                    readonly property string inner: child.state_
                    property string together: ""
                    Item {
                        id: child
                        readonly property string state_: Solium.drag.state
                        onState_Changed: parent.together = state_ + "/" + Solium.drag.action
                    }
                }
                "#,
            );
            let scene = Scene::for_host(&path, 32, 32, None).expect("the scene builds");
            let between = scene.get_string_for_test("drag");
            assert!(super::publish(
                r#"{"state":"accepts","action":"copy","mimeTypes":["text/plain","a/b"],"icon":true,"width":48,"height":32,"margin":16,"velocity":{"x":120,"y":-40},"progress":0.5}"#
            ));
            let read = ["drag", "inner", "together"].map(|name| scene.get_string_for_test(name));
            assert!(super::publish(
                r#"{"state":"none","action":"none","mimeTypes":[],"icon":false,"velocity":{"x":0,"y":0},"progress":1}"#
            ));
            let after = scene.get_string_for_test("drag");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert!(between.starts_with("none none  false"), "{between}");
            assert_eq!(
                read,
                [
                    "accepts copy text/plain+a/b true 48 32 16 120 -40 0.5",
                    "accepts",
                    "accepts/copy"
                ]
            );
            assert_eq!(after, "none none  false 48 32 16 0 0 1");
        });
    }
}
