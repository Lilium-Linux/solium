//! A scene's `Solium.request` and the configuration's `sol.answer` (#474),
//! from the one end to the other.

use crate::{json::Json, qml::data::Ask, state::Solium};

fn session(name: &str, script: &str) -> Solium {
    let (scripts, _) = super::calls::scripted(name, script);
    let display = smithay::reexports::wayland_server::Display::<Solium>::new().expect("a display");
    let mut state = Solium::new(display.handle());
    state.scripts = Some(scripts);
    state
}

fn asked(state: &mut Solium, id: u64, action: &str) -> Vec<String> {
    state.ask(Ask {
        id,
        monitor: String::new(),
        action: action.to_owned(),
        data: Json::Null,
    });
    let told = std::cell::RefCell::new(Vec::new());
    state.data.tell(
        |_, _| true,
        |id, outcome| told.borrow_mut().push(format!("{id}:{outcome:?}")),
    );
    told.into_inner()
}

/// **A request nothing answers is refused**, at once and by name, in a
/// configuration with no `sol.answer` at all as in one with another.
#[test]
fn a_request_nothing_answers_is_refused() {
    for (name, script) in [
        ("scene-none", "sol.status('')"),
        ("scene-other", "sol.answer('b', function() return 1 end)"),
    ] {
        let mut state = session(name, script);
        assert_eq!(
            asked(&mut state, 1, "a"),
            [r#"1:Err("nothing in the configuration answers a")"#]
        );
    }
    let mut state = session("scene-one", "sol.answer('a', function() return 1 end)");
    assert_eq!(asked(&mut state, 1, "a"), [r#"1:Ok(Some("1"))"#]);
}
