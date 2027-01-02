//! What a configuration tells every scene and answers it (#474):
//! `sol.publish` and `sol.answer`, through the Lua window manager.

use super::*;
use crate::qml::data::Ask;

fn ask(id: u64, action: &str, data: &str) -> Ask {
    Ask {
        id,
        monitor: "DP-1".to_owned(),
        action: action.to_owned(),
        data: crate::json::Json::parse(data).expect("JSON"),
    }
}

/// What an outcome's commands publish and answer, as text.
fn said(outcome: &Outcome) -> Vec<String> {
    outcome
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::Publish { name, value } => Some(format!(
                "{name}={}",
                value
                    .as_ref()
                    .map_or_else(|| "-".to_owned(), crate::json::Json::render)
            )),
            Command::AnswerScene { id, outcome } => Some(format!("{id}:{outcome:?}")),
            _ => None,
        })
        .collect()
}

/// **A published value goes to the compositor as JSON**: a table as the
/// object or the list it is, an empty one that says it is a list as one, and
/// nil as nothing; a name that is none, or a value JSON cannot hold, is an
/// error that names it, and nothing is published.
#[test]
fn a_published_value_goes_to_the_compositor_as_json() {
    let (directory, mut scripts) = loaded(
        "solium-script-test-publish",
        r#"sol.on("surface", function(_, action)
            if action == "good" then
                sol.publish("wifi", { on = true, networks = { { ssid = "a" } }, seen = sol.list() })
                sol.publish("gone", nil)
            else
                local _, a = pcall(sol.publish, "no-dash", 1)
                local _, b = pcall(sol.publish, "deep", { one = { print } })
                sol.status(tostring(a) .. tostring(b))
            end
        end)"#,
    );
    let none = crate::json::Json::Null;
    let good = scripts.surface_action("shell", "good", &none, one_screen(&[]));
    assert_eq!(
        said(&good),
        [
            r#"wifi={"networks":[{"ssid":"a"}],"on":true,"seen":[]}"#,
            "gone=-"
        ]
    );
    let bad = scripts.surface_action("shell", "bad", &none, one_screen(&[]));
    assert!(said(&bad).is_empty());
    let status = bad.status.unwrap_or_default();
    assert!(status.contains("no-dash"), "{status}");
    assert!(status.contains("deep.one.1 is function"), "{status}");
    let _ = std::fs::remove_dir_all(&directory);
}

/// **A scene's request is answered now or later**: with what the function
/// returned, with why it failed, or by the `reply` it kept; and one nothing
/// answers is told so.
#[test]
fn a_scenes_request_is_answered_now_or_later() {
    let (directory, mut scripts) = loaded(
        "solium-script-test-answer",
        r#"local kept
        sol.answer("add", function(data, _, from) return { sum = data.a + data.b, on = from.monitor } end)
        sol.answer("fails", function() error("no radio") end)
        sol.answer("later", function(_, reply) kept = reply end)
        sol.on("surface", function() kept({ 1, 2 }) end)"#,
    );
    let mut asked =
        |id, action, data| said(&scripts.scene_asked(ask(id, action, data), one_screen(&[])));
    assert_eq!(
        asked(1, "add", r#"{"a":2,"b":3}"#),
        [r#"1:Ok(Some("{\"on\":\"DP-1\",\"sum\":5}"))"#]
    );
    let failed = asked(2, "fails", "null");
    assert!(failed[0].contains("no radio"), "{failed:?}");
    assert_eq!(asked(3, "later", "null"), Vec::<String>::new());
    let none = asked(4, "nothing", "null");
    assert!(
        none[0].contains("nothing in the configuration answers nothing"),
        "{none:?}"
    );
    let later = scripts.surface_action("shell", "go", &crate::json::Json::Null, one_screen(&[]));
    assert_eq!(said(&later), [r#"3:Ok(Some("[1,2]"))"#]);
    let _ = std::fs::remove_dir_all(&directory);
}

/// **A scene is opened as a window**: named by what opens it, with a size, a
/// title and an `app_id` of its own where it says none, and the thing it is
/// an end of; `false` closes it.
/// `state::tests::real_client::reflow_on_close::window_scenes::a_scene_is_a_window`
/// is what comes of it.
#[test]
fn a_scene_is_opened_as_a_window() {
    let (directory, mut scripts) = loaded(
        "solium-script-test-window",
        r#"sol.on("surface", function(_, action)
            if action == "gone" then return sol.window("player", false) end
            sol.window("player", { scene = "/nonexistent/Player.qml", morph = "player", keep = true, w = 420,
                properties = { title = "one" } })
        end)"#,
    );
    let none = crate::json::Json::Null;
    let opened = scripts.surface_action("bar", "open", &none, one_screen(&[]));
    let window = opened
        .commands
        .iter()
        .find_map(|command| match command {
            Command::SceneWindow(window) => Some(window),
            _ => None,
        })
        .expect("a window");
    assert_eq!(window.name, "player");
    assert_eq!(window.title, "player");
    assert_eq!(window.app_id, "solium.player");
    assert_eq!(window.size, (420, 480).into());
    assert_eq!(window.morph.as_deref(), Some("player"));
    assert!(window.keep && !window.wait);
    assert_eq!(
        crate::json::Json::Object(window.properties.clone()).render(),
        r#"{"title":"one"}"#
    );
    let gone = scripts.surface_action("bar", "gone", &none, one_screen(&[]));
    assert!(
        gone.commands
            .iter()
            .any(|command| matches!(command, Command::SceneWindowGone(name) if name == "player"))
    );
    let _ = std::fs::remove_dir_all(directory);
}

/// **A window is named an end of a thing** by its id, and of none with no
/// name; a table is how every such window comes and goes.
#[test]
fn a_window_is_named_an_end_of_a_thing() {
    let (directory, mut scripts) = loaded(
        "solium-script-test-morph",
        r#"sol.on("surface", function()
            sol.morph(7, "player")
            sol.morph(8)
            sol.morph({ open = 500, tilt = 0 })
        end)"#,
    );
    let said = scripts.surface_action("bar", "go", &crate::json::Json::Null, one_screen(&[]));
    let named: Vec<(u64, Option<&str>)> = said
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::WindowMorph { id, name } => Some((*id, name.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(named, [(7, Some("player")), (8, None)]);
    let settings = said
        .commands
        .iter()
        .find_map(|command| match command {
            Command::Morph(settings) => Some(*settings),
            _ => None,
        })
        .expect("settings");
    assert_eq!(settings.open, std::time::Duration::from_millis(500));
    assert!(settings.tilt.abs() < 1e-9);
    assert_eq!(settings.back, crate::flight::Settings::default().back);
    let _ = std::fs::remove_dir_all(directory);
}
