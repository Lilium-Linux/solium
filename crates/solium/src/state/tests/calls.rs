//! `solium msg` from the program's end to the configuration's and back
//! (#476), through the session's own socket and the Lua window manager.

use std::path::{Path, PathBuf};

use crate::{
    calls::{
        Request,
        tests::{asked, served},
    },
    json::Json,
    state::Solium,
};

/// `script` loaded, and where the socket of a session running it goes.
pub(super) fn scripted(name: &str, script: &str) -> (crate::script::Scripts, PathBuf) {
    let dir = std::env::temp_dir().join(format!("solium-calls-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let config = dir.join("init.lua");
    std::fs::write(&config, script).expect("writing the test script");
    let scripts = crate::script::Scripts::load(&config).expect("the script loads");
    (scripts, dir.join("solium.sock"))
}

/// A session running `script`, and where its socket goes.
fn session(name: &str, script: &str) -> (Solium, PathBuf) {
    let (scripts, path) = scripted(name, script);
    let display = smithay::reexports::wayland_server::Display::<Solium>::new().expect("a display");
    let mut state = Solium::new(display.handle());
    state.scripts = Some(scripts);
    (state, path)
}

/// Ask the session, as `solium msg` does.
pub(super) fn msg(state: &mut Solium, path: &Path, words: &[&str]) -> Result<Json, String> {
    let request = match words {
        ["--list"] => Request::List,
        [name, args @ ..] => Request::Call {
            name: (*name).to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        },
        [] => panic!("nothing asked"),
    };
    let at = path.to_owned();
    served(state, path, move || asked(&at, &request))
}

#[test]
fn a_program_is_handed_what_the_function_returned() {
    let (mut state, path) = session(
        "returned",
        r#"
        sol.ipc("echo", function(...) return { said = { ... } } end)
        sol.ipc("quiet", function() end)
        sol.ipc("broken", function() error("not today", 0) end)
        sol.ipc("gone", function() end)
        sol.ipc("gone", nil)
        "#,
    );
    let heard = msg(&mut state, &path, &["echo", "a b", "--c"]).expect("echo answers");
    assert_eq!(heard.render(), r#"{"said":["a b","--c"]}"#);
    assert_eq!(msg(&mut state, &path, &["quiet"]), Ok(Json::Null));
    assert_eq!(
        msg(&mut state, &path, &["broken"]),
        Err("not today".to_owned())
    );
    let unknown = msg(&mut state, &path, &["gone"]).expect_err("taken out");
    assert!(unknown.contains("--list"), "{unknown}");
    let names = msg(&mut state, &path, &["--list"]).expect("the names");
    assert_eq!(names.render(), r#"["broken","echo","quiet"]"#);
}

/// A configuration with no `sol.ipc` is not sent the call, and the program is
/// told at once rather than left waiting.
#[test]
fn a_configuration_that_answers_nothing_says_so() {
    let (mut state, path) = session("nothing", "");
    let refused = msg(&mut state, &path, &["echo"]).expect_err("nothing answers");
    assert!(
        refused.contains("nothing in the configuration"),
        "{refused}"
    );
    assert_eq!(
        msg(&mut state, &path, &["--list"]),
        Ok(Json::List(Vec::new()))
    );
}

/// A window manager that goes, or loads again, without answering takes the
/// wait with it.
#[test]
fn a_call_the_window_manager_never_answers_ends_with_it() {
    let (mut state, path) = session("unanswered", r#"sol.ipc("echo", function() end)"#);
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
    state.calls.wait_for_test(7, ours);
    state.reload_from(&path.with_file_name("init.lua"));
    // So a wait that outlived it ends here, unanswered, and not never.
    drop(state);
    let mut heard = String::new();
    std::io::Read::read_to_string(&mut &theirs, &mut heard).expect("a reply, then the end");
    assert!(
        heard.contains("has gone") && heard.ends_with("\"ok\":false}\n"),
        "{heard}"
    );
}
