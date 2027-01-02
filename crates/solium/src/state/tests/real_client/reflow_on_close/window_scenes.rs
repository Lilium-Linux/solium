use super::*;
use crate::surface::ShellSurface;

/// A player: a colour all over, and what it is sent for a key and a press.
pub(super) const PLAYER: &str = r##"import QtQuick
import Solium
Rectangle { id: root; color: "#3050a0"
    property string title: "none"
    focus: true
    Keys.onPressed: event => { event.accepted = true; Solium.send("key", { text: event.text }); }
    MouseArea { anchors.fill: parent
        onClicked: mouse => Solium.send("press", { x: Math.round(mouse.x), title: root.title }) }
    Rectangle { x: 20; y: 20; width: 200; height: 200; radius: 12; color: "#e0a030"
        Solium.morph.part: "cover" }
}
"##;

/// A scene's file, in a folder of its own.
pub(super) fn scene(name: &str, qml: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let folder = std::env::temp_dir().join(format!(
        "solium-window-scenes-{}-{serial}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join(name);
    std::fs::write(&path, qml).expect("writing the scene");
    path
}

pub(super) fn declared(path: &std::path::Path, title: &str) -> crate::window_scene::Declared {
    crate::window_scene::Declared {
        name: "player".to_owned(),
        scene: path.to_owned(),
        title: "Player".to_owned(),
        app_id: "solium.player".to_owned(),
        size: (360, 300).into(),
        properties: [(
            "title".to_owned(),
            crate::json::Json::Text(title.to_owned()),
        )]
        .into_iter()
        .collect(),
        morph: None,
        keep: false,
        wait: false,
    }
}

/// Both ends of every connection heard, ours and the scenes' own.
pub(super) fn pump_scenes(desk: &mut Desk) {
    for _ in 0..8 {
        desk.pump();
        let names: Vec<String> = desk.state.windowed.open.keys().cloned().collect();
        for name in names {
            desk.state.pump_window_scene(&name);
        }
        desk.state.sync_panes();
    }
}

/// Writes down what every scene sends.
pub(super) const LISTENER: &str = r#"
told = {}
sol.on("surface", function(name, action, data)
told[#told + 1] = name .. " " .. action .. " " .. tostring(data.x) .. " " .. tostring(data.title)
    .. " " .. tostring(data.text)
end)
"#;

/// What it wrote, since it was last asked.
pub(super) fn told(desk: &mut Desk) -> Vec<String> {
    desk.state.settle_scenes();
    desk.state
        .scripts
        .as_ref()
        .map(|scripts| {
            scripts.evaluate("local all = table.concat(told, \",\"); told = {}; return all")
        })
        .unwrap_or_default()
        .split(',')
        .filter(|each| !each.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The pane of the window `player`, once it is there.
pub(super) fn player(desk: &Desk) -> crate::pane::PaneId {
    desk.state
        .windowed
        .open
        .get("player")
        .and_then(|window| window.pane)
        .expect("it has a pane")
}

/// **A scene is a window**: it has a pane and a client of the size it
/// asked for, is listed by its `app_id`, draws its scene and not its
/// client's one pixel, hears a press where it is, is given a property
/// that changed, and closes as any window does.
#[test]
fn a_scene_is_a_window() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let path = scene("Player.qml", PLAYER);
        let mut desk = Desk::new();
        desk.install(LISTENER);
        desk.state.open_window_scene(declared(&path, "one"));
        pump_scenes(&mut desk);
        let pane = player(&desk);
        let held = desk.state.panes.get(pane).expect("a pane");
        assert!(held.hosts() && held.has_scene());
        let window = held.client().cloned().expect("a client");
        assert_eq!(window.geometry().size, (360, 300).into());
        let row = desk
            .state
            .snapshot()
            .windows
            .into_iter()
            .find(|row| row.id == pane.get())
            .expect("it is listed");
        assert_eq!(row.app_id, "solium.player");
        assert_eq!(desk.focused(), pane);

        // Changed, and not opened again.
        desk.state.open_window_scene(declared(&path, "two"));
        pump_scenes(&mut desk);
        assert_eq!(desk.state.windowed.open.len(), 1);
        desk.state.clock.advance(Duration::from_secs(1));
        let now = desk.state.clock.now();
        desk.state.settle(now);
        let at = desk.state.real_geometry(&window).expect("mapped").loc;
        // As the first pass lays it out.
        let _ = desk
            .state
            .panes
            .get_mut(pane)
            .and_then(Pane::scene_mut)
            .expect("its scene")
            .lift(("", &[]), (360, 300).into(), 1.0);
        let _pointer = desk.client.seat_pointer(&desk.qh);
        press(
            &mut desk,
            (f64::from(at.x) + 300.0, f64::from(at.y) + 250.0),
            1000,
        );
        pump_scenes(&mut desk);
        assert_eq!(told(&mut desk), ["player press 300 two nil"]);

        desk.state.close_window_scene("player");
        leave(&mut desk);
        assert!(desk.state.windowed.open.is_empty());
        assert!(desk.state.panes.get(pane).is_none());
        let _ = std::fs::remove_dir_all(path.parent().expect("a folder"));
    });
}

/// **A scene that is kept is the one that opens again**: made ready first,
/// it is loaded and opens no window; the window that opens is that scene,
/// with the properties it is opened with; and closed, it waits again. One
/// that is not kept goes with its window.
#[test]
fn a_kept_scene_is_the_one_that_opens_again() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let path = scene("Kept.qml", PLAYER);
        let mut desk = Desk::new();
        desk.install(LISTENER);
        let kept = |title: &str, wait: bool| crate::window_scene::Declared {
            keep: true,
            wait,
            ..declared(&path, title)
        };
        desk.state.open_window_scene(kept("one", true));
        pump_scenes(&mut desk);
        assert!(desk.state.windowed.open.is_empty(), "nothing opened");
        assert!(!desk.state.first_frame_ready(), "it is waited for");
        let held = desk.state.windowed.kept.get_mut("player").expect("ready");
        held.fresh = false;
        let first = std::ptr::from_ref::<ShellSurface>(&held.scene);

        for title in ["two", "three"] {
            desk.state.open_window_scene(kept(title, false));
            pump_scenes(&mut desk);
            assert!(desk.state.windowed.kept.is_empty(), "it is in the window");
            let pane = player(&desk);
            let scene = desk.state.panes.get_mut(pane).and_then(Pane::scene_mut);
            let scene = scene.expect("its scene");
            assert_eq!(std::ptr::from_ref::<ShellSurface>(scene), first);
            assert!(scene.properties_for_test().contains(title));
            desk.state.close_window_scene("player");
            leave(&mut desk);
            assert!(desk.state.panes.get(pane).is_none());
            let held = desk.state.windowed.kept.get("player").expect("it waits");
            assert!(!held.fresh, "and is drawn already");
        }

        desk.state.open_window_scene(declared(&path, "four"));
        pump_scenes(&mut desk);
        desk.state.close_window_scene("player");
        leave(&mut desk);
        assert!(desk.state.windowed.kept.is_empty(), "nobody asked for it");
        let _ = std::fs::remove_dir_all(path.parent().expect("a folder"));
    });
}

/// A window that was closed, until nothing of it is left.
fn leave(desk: &mut Desk) {
    for _ in 0..8 {
        desk.state.clock.advance(Duration::from_millis(400));
        let now = crate::render::frame_tick(&mut desk.state);
        desk.state.settle(now);
        desk.state.settle_closing(now);
        pump_scenes(desk);
        desk.state.settle_leaving(now);
    }
    desk.state.space.refresh();
    desk.state.sync_panes();
}

/// **While it has the keyboard**, its focused item has the keys, as the
/// client of any window has, and as its layout says them: Russian here.
#[test]
fn a_focused_scene_window_has_the_keys() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        use smithay::backend::input::KeyState;
        use smithay::input::keyboard::Keycode;
        crate::qml::start().expect("Qt starts");
        let path = scene("Player.qml", PLAYER);
        let mut desk = Desk::new();
        desk.install(LISTENER);
        russian(&mut desk.state);
        desk.state.open_window_scene(declared(&path, "one"));
        pump_scenes(&mut desk);
        let pane = player(&desk);
        assert_eq!(desk.focused(), pane);
        assert_eq!(desk.state.focused_window_scene(), Some(pane));
        // The key of an `a`, which writes another letter here.
        let code = Keycode::new(38);
        for state in [KeyState::Pressed, KeyState::Released] {
            crate::input::key(&mut desk.state, code, state, 0);
        }
        pump_scenes(&mut desk);
        assert_eq!(told(&mut desk), ["player key nil nil \u{444}"]);
        let _ = std::fs::remove_dir_all(path.parent().expect("a folder"));
    });
}

/// A left click at `at`, through the real input path.
pub(super) fn press(desk: &mut Desk, at: (f64, f64), time: u64) {
    use smithay::backend::input::ButtonState;
    move_pointer(&mut desk.state, at, time);
    let region = crate::monitor::union(&desk.state.space).expect("a monitor");
    for (state, at) in [
        (ButtonState::Pressed, time + 1),
        (ButtonState::Released, time + 2),
    ] {
        crate::synth::send_button(&mut desk.state, region, 0x110, state, at);
    }
    desk.state.sync_panes();
    desk.pump();
}
