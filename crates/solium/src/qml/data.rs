//! What the configuration tells every scene and answers it (#474): the values
//! scenes read as `Solium.data.<name>`, and their `Solium.request`s.

use std::ffi::{CStr, CString, c_char, c_int, c_ulonglong};

use super::hosted::touched;

mod ffi {
    use super::{c_char, c_int, c_ulonglong};

    #[expect(unsafe_code, reason = "the Qt host's C interface, qml/data.h")]
    // SAFETY: the signatures are qml/data.h's.
    unsafe extern "C" {
        pub(super) fn solium_qml_data_set(name: *const c_char, json: *const c_char) -> c_int;
        pub(super) fn solium_qml_take_ask(
            id: *mut c_ulonglong,
            monitor: *mut *const c_char,
            action: *mut *const c_char,
            data_json: *mut *const c_char,
        ) -> c_int;
        pub(super) fn solium_qml_answer(id: c_ulonglong, json: *const c_char, error: *const c_char);
    }
}

/// One `Solium.request` of a scene's, which waits to be answered.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ask {
    pub(crate) id: u64,
    /// The monitor its scene is on, empty for one on none.
    pub(crate) monitor: String,
    pub(crate) action: String,
    pub(crate) data: crate::json::Json,
}

/// `Solium.data.<name>` is `value` now, JSON text, or nothing. Whether Qt
/// took it, which it does not before it has started.
/// `tests::only_what_reads_a_name_hears_it_change`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn set(name: &str, value: Option<&str>) -> bool {
    touched();
    let (Ok(name), Ok(value)) = (CString::new(name), value.map(CString::new).transpose()) else {
        // A NUL is in no identifier and in no JSON text.
        return true;
    };
    let value = value
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    // SAFETY: both strings outlive the call; the host copies what it keeps.
    unsafe { ffi::solium_qml_data_set(name.as_ptr(), value) != 0 }
}

/// The requests scenes made since this was last asked, oldest first.
/// `tests::a_request_is_queued_and_its_callback_hears_the_answer`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn take_asks() -> Vec<Ask> {
    let mut asks = Vec::new();
    loop {
        let mut id = 0;
        let (mut monitor, mut action, mut data) =
            (std::ptr::null(), std::ptr::null(), std::ptr::null());
        // SAFETY: each pointer is to a local that outlives the call.
        let took =
            unsafe { ffi::solium_qml_take_ask(&mut id, &mut monitor, &mut action, &mut data) };
        if took == 0 {
            return asks;
        }
        let text = |from: *const c_char| {
            if from.is_null() {
                return String::new();
            }
            // SAFETY: the host's strings are NUL-terminated and valid until
            // the next take, and this copies them.
            unsafe { CStr::from_ptr(from) }
                .to_string_lossy()
                .into_owned()
        };
        let data = crate::json::Json::parse(&text(data));
        asks.push(Ask {
            id,
            monitor: text(monitor),
            action: text(action),
            data: data
                .as_ref()
                .and_then(|data| data.get("data"))
                .cloned()
                .unwrap_or(crate::json::Json::Null),
        });
    }
}

/// Answer a request with a value as JSON text, or with what went wrong.
/// `tests::a_request_is_queued_and_its_callback_hears_the_answer`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn answer(id: u64, outcome: Result<Option<&str>, &str>) {
    touched();
    let (value, error) = match outcome {
        Ok(value) => (value, None),
        Err(error) => (None, Some(error)),
    };
    let text = |text: Option<&str>| text.and_then(|text| CString::new(text).ok());
    let (value, error) = (text(value), text(error));
    let at = |text: &Option<CString>| text.as_ref().map_or(std::ptr::null(), |text| text.as_ptr());
    // SAFETY: both strings outlive the call, which copies what it keeps.
    unsafe { ffi::solium_qml_answer(id, at(&value), at(&error)) }
}

#[cfg(test)]
mod tests {
    use crate::qml::hosted::tests::hosted;
    use crate::qml::qt_test::on_the_qt_thread;

    /// **Only what reads a name hears it change**: a name published after a
    /// scene was built reaches the binding that read it, as the object or the
    /// list it is; a change of another name runs none of its bindings; and a
    /// name taken away reads undefined.
    #[test]
    fn only_what_reads_a_name_hears_it_change() {
        on_the_qt_thread(|| {
            let (directory, mut scene) = hosted(
                "solium-data-names",
                r#"import QtQuick
                import Solium
                Item {
                    property int heard: 0
                    property int listed: (Solium.data.testNets ?? []).filter(n => n.up).length
                    property int isList: Array.isArray(Solium.data.testNets) ? 1 : 0
                    property string first: Solium.data.testNets?.[0]?.ssid ?? "none"
                    onFirstChanged: heard += 1
                    property int others: { Solium.data.testOther; return ++runs.count }
                    QtObject { id: runs; property int count: 0 }
                }"#,
                "data-1",
            );
            let none = scene.get_string_for_test("first");
            let before = scene.get_int("heard");
            assert!(super::set(
                "testNets",
                Some(r#"[{"ssid":"a","up":true},{"ssid":"b","up":false}]"#)
            ));
            let read = (
                scene.get_string_for_test("first"),
                scene.get_int("listed"),
                scene.get_int("isList"),
                scene.get_int("heard") - before,
            );
            let other = scene.get_int("others");
            assert!(super::set("testNets", Some(r#"[{"ssid":"c","up":true}]"#)));
            let again = (scene.get_string_for_test("first"), scene.get_int("others"));
            assert!(super::set("testNets", None));
            let gone = scene.get_string_for_test("first");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!(none, "none");
            assert_eq!(read, ("a".to_owned(), 1, 1, 1));
            assert_eq!(again, ("c".to_owned(), other));
            assert_eq!(gone, "none");
        });
    }

    /// **A lock's scene reads no published value**, and asks no one: what the
    /// configuration says to the desktop is not for whoever finds the screen
    /// locked.
    #[test]
    fn a_lock_scene_reads_no_published_value() {
        on_the_qt_thread(|| {
            crate::qml::start().expect("Qt starts");
            let _ = super::take_asks();
            assert!(super::set("testSecret", Some("7")));
            let (directory, mut desktop) = hosted(
                "solium-data-lock",
                r#"import QtQuick
                import Solium
                Item {
                    property int read: Solium.data.testSecret ?? 0
                    property string said: ""
                    Component.onCompleted: Solium.request("a", 0, (_, error) => said = error)
                }"#,
                "data-3",
            );
            let scene = directory.join("Scene.qml");
            let mut lock = crate::qml::Scene::for_lock(&scene, None, 64, 32, None, "data-3")
                .expect("the scene builds");
            let read = (desktop.get_int("read"), lock.get_int("read"));
            let asked = super::take_asks().len();
            let said = lock.get_string_for_test("said");
            assert!(super::set("testSecret", None));
            drop((desktop, lock));
            let _ = std::fs::remove_dir_all(&directory);
            assert_eq!(read, (7, 0));
            assert_eq!(asked, 1, "the desktop's alone");
            assert!(!said.is_empty());
        });
    }

    /// **A request is queued, and its callback hears the answer**: the value
    /// it came to, or what went wrong, once; one whose item is gone hears
    /// nothing.
    #[test]
    fn a_request_is_queued_and_its_callback_hears_the_answer() {
        on_the_qt_thread(|| {
            let _ = super::take_asks();
            let (directory, scene) = hosted(
                "solium-data-asks",
                r#"import QtQuick
                import Solium
                Item {
                    id: root
                    property string said: ""
                    function ask(n) {
                        Solium.request("wifi.scan", { n: n }, (value, error) => {
                            root.said += error !== undefined ? "!" + error : value.found.join("+") })
                    }
                    Component.onCompleted: { ask(1); ask(2); Solium.request("told") }
                }"#,
                "data-2",
            );
            let asks = super::take_asks();
            let seen: Vec<_> = asks
                .iter()
                .map(|ask| {
                    (
                        ask.action.clone(),
                        ask.monitor.clone(),
                        ask.data.get("n").cloned(),
                    )
                })
                .collect();
            super::answer(asks[0].id, Ok(Some(r#"{"found":["x","y"]}"#)));
            super::answer(asks[0].id, Ok(Some(r#"{"found":["z"]}"#)));
            super::answer(asks[1].id, Err("no radio"));
            super::answer(asks[2].id, Ok(None));
            let said = scene.get_string_for_test("said");
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            let number = |n| Some(crate::json::Json::Number(n));
            assert_eq!(
                seen,
                [
                    ("wifi.scan".to_owned(), "data-2".to_owned(), number(1.0)),
                    ("wifi.scan".to_owned(), "data-2".to_owned(), number(2.0)),
                    ("told".to_owned(), "data-2".to_owned(), None),
                ]
            );
            assert_eq!(said, "x+y!no radio");
        });
    }
}
