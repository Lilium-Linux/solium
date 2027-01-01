//! Window rules (#56), `windows.rules`, with the shipped scripts and a real
//! client that names itself: where a window opens, as what, and what it is
//! not given.

use super::*;

const MODES: [&str; 3] = ["floating", "tiling", "scrolling"];

/// The shipped scripts that place a window, in `init.lua`'s order, with
/// `rules` for `windows.rules` and the `mode` named in charge.
fn desk_with(rules: &str, mode: &str) -> Desk {
    on(Desk::new(), rules, mode)
}

fn on(mut desk: Desk, rules: &str, mode: &str) -> Desk {
    desk.install(&format!(
        "local config = require(\"config\")\n\
         config.windows.rules = {{ {rules} }}\n\
         sol.frames(require(\"rules\").frames(config.frames))\n\
         for _, name in ipairs({{ \"modes\", \"follow\", \"rules\", \"open\", \"fullscreen\",\n\
                 \"workspaces\", \"tiling\", \"scrolling\", \"floating\", \"minimize\", \"opening\" }}) do\n\
             require(name)\n\
         end\n\
         {RECORDER}"
    ));
    let scripts = desk.state.scripts.take();
    desk.state.start_scripts(scripts);
    let key = match mode {
        "tiling" => Some("super+t"),
        "scrolling" => Some("super+s"),
        _ => None,
    };
    if let Some(key) = key {
        assert!(desk.state.trigger(key), "{key} was not handled");
    }
    desk
}

/// A window that says its name and its title before its first frame, as every
/// application does.
fn open(desk: &mut Desk, app_id: &str, title: &str) -> crate::pane::PaneId {
    open_asking(desk, app_id, title, |_| {})
}

/// [`open`], for an application that asks something of its window before its
/// first frame as well.
fn open_asking(
    desk: &mut Desk,
    app_id: &str,
    title: &str,
    asks: impl FnOnce(&xdg_toplevel::XdgToplevel),
) -> crate::pane::PaneId {
    let compositor = desk.client.compositor.clone().expect("wl_compositor bound");
    let wm_base = desk.client.wm_base.clone().expect("xdg_wm_base bound");
    let before: Vec<Window> = desk.state.space.elements().cloned().collect();
    let surface = compositor.create_surface(&desk.qh, ());
    let xdg = wm_base.get_xdg_surface(&surface, &desk.qh, ());
    let toplevel = xdg.get_toplevel(&desk.qh, ());
    toplevel.set_app_id(app_id.to_owned());
    toplevel.set_title(title.to_owned());
    asks(&toplevel);
    desk.client.leave_frame(&toplevel, &desk.qh);
    surface.commit();
    desk.pump();
    commit_buffer(&desk.client, &desk.qh, &surface, 300, 200);
    desk.pump();
    frame(desk);
    // It draws at the size it was asked for, if it was.
    if let Some((w, h)) = last_configured(&desk.client, &toplevel).filter(|(w, h)| *w > 0 && *h > 0)
    {
        commit_buffer(&desk.client, &desk.qh, &surface, w, h);
        desk.pump();
        frame(desk);
    }
    let window = desk
        .state
        .space
        .elements()
        .find(|window| !before.contains(window))
        .cloned()
        .expect("new_toplevel mapped a window");
    desk.state
        .panes
        .id_of(&window)
        .expect("a client in the space has a pane")
}

fn frame(desk: &mut Desk) {
    desk.state.sync_panes();
    desk.pump();
}

fn says(desk: &Desk, chunk: &str) -> String {
    desk.state
        .scripts
        .as_ref()
        .map(|scripts| scripts.evaluate(chunk))
        .unwrap_or_default()
}

/// A field of the window's row, as the scripts have it.
fn row(desk: &Desk, pane: crate::pane::PaneId, field: &str) -> String {
    says(
        desk,
        &format!(
            "for _, w in ipairs(sol.windows()) do \
             if w.id == {} then return tostring(w.{field}) end end",
            pane.get()
        ),
    )
}

fn workspace_of(desk: &Desk, pane: crate::pane::PaneId) -> String {
    says(
        desk,
        &format!(
            "return tostring(require(\"workspaces\").at({}))",
            pane.get()
        ),
    )
}

fn showing(desk: &Desk) -> String {
    says(
        desk,
        "return tostring(require(\"workspaces\").on(\"reflow-test\"))",
    )
}

fn focused(desk: &Desk) -> Option<crate::pane::PaneId> {
    desk.state
        .focused_window()
        .and_then(|window| desk.state.panes.id_of(&window))
}

/// **A rule opens a window on its workspace, and the view and the keyboard
/// stay where you are**, in every mode. One that matches nothing opens beside
/// you, as ever.
#[test]
fn a_rule_opens_a_window_on_its_workspace_and_leaves_the_view_and_the_keyboard() {
    for mode in MODES {
        let mut desk = desk_with("{ match = { app_id = 'chat*' }, workspace = 3 }", mode);
        let here = open(&mut desk, "editor", "notes");
        let chat = open(&mut desk, "chat.desktop", "Chat");
        assert_eq!(
            (workspace_of(&desk, here), workspace_of(&desk, chat)),
            ("1".to_owned(), "3".to_owned()),
            "{mode}"
        );
        assert_eq!(showing(&desk), "1", "{mode}: the view went with it");
        assert_eq!(
            focused(&desk),
            Some(here),
            "{mode}: the keyboard went to a desk nobody is looking at"
        );
        assert!(
            !desk.state.pane_on_stage(chat),
            "{mode}: the window is drawn on the desk in view"
        );
    }
}

/// **`focus = true` takes you there.**
#[test]
fn a_rule_with_focus_takes_the_view_to_the_windows_workspace() {
    for mode in MODES {
        let mut desk = desk_with(
            "{ match = { app_id = 'chat' }, workspace = 3, focus = true }",
            mode,
        );
        open(&mut desk, "editor", "notes");
        let chat = open(&mut desk, "chat", "Chat");
        assert_eq!(showing(&desk), "3", "{mode}");
        assert_eq!(focused(&desk), Some(chat), "{mode}");
    }
}

/// **`focus = false` opens a window without the keyboard**, and it is given it
/// by the user's hand as any other is.
#[test]
fn a_rule_opens_a_window_without_the_keyboard() {
    for mode in MODES {
        let mut desk = desk_with("{ match = { app_id = 'player' }, focus = false }", mode);
        let here = open(&mut desk, "editor", "notes");
        let player = open(&mut desk, "player", "Song");
        frame(&mut desk);
        assert_eq!(focused(&desk), Some(here), "{mode}: it took the keyboard");
        let window = desk
            .state
            .panes
            .get(player)
            .and_then(Pane::client)
            .cloned()
            .expect("its client");
        desk.state.focus_window(
            &window,
            SERIAL_COUNTER.next_serial(),
            crate::script::FocusSource::Binding,
        );
        assert_eq!(focused(&desk), Some(player), "{mode}: and never gets it");
    }
}

/// **And the column you are in stays the strip's.**
#[test]
fn a_rule_opens_a_column_without_the_keyboard() {
    let mut desk = desk_with(
        "{ match = { app_id = 'player' }, focus = false }",
        "scrolling",
    );
    let here = open(&mut desk, "editor", "notes");
    let player = open(&mut desk, "player", "Song");
    assert!(
        desk.placed(player).loc.x > desk.placed(here).loc.x,
        "the premise: it is a column of its own, after the one you are in"
    );
    assert_eq!(
        says(
            &desk,
            "local s = require(\"scrolling\")\n\
             for _, view in pairs(s.views) do return tostring(view:focused()) end"
        ),
        here.get().to_string(),
        "the strip went to the window that was not to be focused"
    );
}

/// **A window told to wait for the hand is urgent when it asks**, even with a
/// token that would do for another.
#[test]
fn a_window_told_to_wait_for_the_hand_does_not_take_the_keyboard() {
    let mut desk = desk_with(
        "{ match = { app_id = 'player' }, focus = false }",
        "floating",
    );
    let here = open(&mut desk, "editor", "notes");
    let player = open(&mut desk, "player", "Song");
    let (token, _) = desk
        .state
        .activation_state
        .create_external_token(XdgActivationTokenData::default());
    let token = token.as_str().to_owned();
    let window = desk
        .state
        .panes
        .get(player)
        .and_then(Pane::client)
        .cloned()
        .expect("its client");
    let surface = window.toplevel().expect("a toplevel").wl_surface().clone();
    let data = desk
        .state
        .activation_state
        .data_for_token(&token.clone().into())
        .cloned()
        .expect("the token just made");
    smithay::wayland::xdg_activation::XdgActivationHandler::request_activation(
        &mut desk.state,
        token.into(),
        data,
        surface,
    );
    frame(&mut desk);
    assert_eq!(focused(&desk), Some(here));
    assert!(desk.state.urgent.contains(&player.get()));
}

/// **A rule floats a window over a layout, at its size and in its place.**
#[test]
fn a_rule_floats_a_window_at_its_size_and_place() {
    for mode in MODES {
        let mut desk = desk_with(
            "{ match = { app_id = 'mixer' }, float = true,\n\
               size = { w = 640, h = 0.5 }, position = { x = -20, y = 30 } }",
            mode,
        );
        let here = open(&mut desk, "editor", "notes");
        let before = (mode != "floating").then(|| desk.placed(here));
        let mixer = open(&mut desk, "mixer", "Volume");
        let area = area_in(&desk, mode);
        let at = stands(&desk, mixer);
        assert_eq!(
            (at.loc.x, at.loc.y, at.size.w, at.size.h),
            (
                area.loc.x + area.size.w - 640 - 20,
                area.loc.y + 30,
                640,
                area.size.h / 2
            ),
            "{mode}"
        );
        if let Some(before) = before {
            assert_eq!(
                desk.placed(here),
                before,
                "{mode}: a window that floats took room from the layout"
            );
        }
    }
}

/// Where a window stands, frame included. Not [`Desk::placed`], which is a
/// tile's and which a floating window has none of.
fn stands(desk: &Desk, pane: crate::pane::PaneId) -> Rectangle<i32, Logical> {
    desk.state.panes.get(pane).expect("its pane").slot()
}

/// The area `mode` puts a window in: the work area, and in floating less the
/// Atrium's strip, where one is shown.
fn area_in(desk: &Desk, mode: &str) -> Rectangle<i32, Logical> {
    let area = says(
        desk,
        &format!(
            "local a = require(\"monitors\").named(\"reflow-test\")\n\
             if \"{mode}\" == \"floating\" then a = require(\"atrium\").stage_area(a) end\n\
             return string.format(\"%d %d %d %d\", a.x, a.y, a.w, a.h)"
        ),
    );
    let sides: Vec<i32> = area
        .split(' ')
        .map(|side| side.parse().expect("a number"))
        .collect();
    let [x, y, w, h] = sides[..] else {
        panic!("not a rectangle: {area}");
    };
    Rectangle::new((x, y).into(), (w, h).into())
}

/// **One sent to a hidden workspace is there at its size and place already.**
#[test]
fn a_rule_sends_a_floating_window_to_its_workspace_at_its_size() {
    for mode in MODES {
        let mut desk = desk_with(
            "{ match = { app_id = 'mixer' }, workspace = 2, float = true,\n\
               size = { w = 500, h = 400 }, position = 'center' }",
            mode,
        );
        open(&mut desk, "editor", "notes");
        let mixer = open(&mut desk, "mixer", "Volume");
        let area = area_in(&desk, mode);
        assert_eq!(workspace_of(&desk, mixer), "2", "{mode}");
        let at = stands(&desk, mixer);
        assert_eq!((at.size.w, at.size.h), (500, 400), "{mode}");
        assert_eq!(
            (at.loc.x, at.loc.y),
            (
                area.loc.x + (area.size.w - 500) / 2,
                area.loc.y + (area.size.h - 400) / 2
            ),
            "{mode}"
        );
    }
}

/// **A rule opens a window on a monitor by its name**, and one that is not
/// there changes nothing.
#[test]
fn a_rule_opens_a_window_on_its_monitor() {
    for mode in MODES {
        let named = {
            let desk = Desk::side_by_side();
            let mut names: Vec<String> = desk
                .state
                .space
                .outputs()
                .map(smithay::output::Output::name)
                .collect();
            names.retain(|name| name != "reflow-test");
            names.pop().expect("a second monitor")
        };
        let rules = format!(
            "{{ match = {{ app_id = 'video' }}, monitor = '{named}' }},\n\
             {{ match = {{ app_id = 'lost' }}, monitor = 'NOT-1' }}"
        );
        let mut desk = on(Desk::side_by_side(), &rules, mode);
        let here = open(&mut desk, "editor", "notes");
        let video = open(&mut desk, "video", "Film");
        let lost = open(&mut desk, "lost", "Lost");
        let home = row(&desk, here, "monitor");
        frame(&mut desk);
        assert_eq!(row(&desk, video, "monitor"), named, "{mode}");
        assert_ne!(home, named, "{mode}: the premise: you are on the other one");
        assert_eq!(row(&desk, lost, "monitor"), home, "{mode}");
    }
}

/// **Kept above, fullscreen and maximised as it opens.**
#[test]
fn a_rule_keeps_a_window_above_and_opens_it_fullscreen_or_maximised() {
    for mode in MODES {
        let mut desk = desk_with(
            "{ match = { title = 'Picture*' }, float = true, above = true },\n\
             { match = { app_id = 'game' }, fullscreen = true },\n\
             { match = { app_id = 'office' }, maximized = true }",
            mode,
        );
        let plain = open(&mut desk, "browser", "Page");
        let pip = open(&mut desk, "browser", "Picture-in-Picture");
        assert_eq!(
            (row(&desk, plain, "above"), row(&desk, pip, "above")),
            ("false".to_owned(), "true".to_owned()),
            "{mode}"
        );
        let office = open(&mut desk, "office", "Sheet");
        frame(&mut desk);
        assert_eq!(row(&desk, office, "maximized"), "true", "{mode}");
        let game = open(&mut desk, "game", "Game");
        frame(&mut desk);
        assert_eq!(row(&desk, game, "fullscreen"), "true", "{mode}");
        assert_eq!(row(&desk, plain, "fullscreen"), "false", "{mode}");
    }
}

/// **Every rule that matches counts, and for one key the last wins.**
#[test]
fn a_later_rule_wins_key_by_key() {
    let mut desk = desk_with(
        "{ match = '*', workspace = 2, above = true },\n\
         { match = { app_id = 'editor' }, workspace = 4 }",
        "tiling",
    );
    let editor = open(&mut desk, "editor", "notes");
    assert_eq!(workspace_of(&desk, editor), "4");
    assert!(desk.state.panes.get(editor).is_some_and(Pane::above));
}

/// What the window asks to be framed in, and one of its own values.
fn look(desk: &Desk, pane: crate::pane::PaneId, key: &str) -> (Option<String>, Option<String>) {
    let held = desk.state.panes.get(pane).expect("the pane");
    let crate::json::Json::Object(values) = held.frame_values().object() else {
        panic!("values that are no object");
    };
    (
        held.own_style().map(ToOwned::to_owned),
        values.get(key).map(|value| format!("{value:?}")),
    )
}

/// **A rule gives a window a pane style and values of its own** (#234): the
/// last style wins and every rule's values are merged by key; a window no
/// rule names follows the rest.
#[test]
fn a_rule_gives_a_window_a_pane_style_and_values_of_its_own() {
    let mut desk = desk_with(
        "{ match = { app_id = 'ed*' }, pane = 'top', values = { accent = 'red', line = 1 } },\n\
         { match = { app_id = 'editor' }, pane = 'none', values = { line = 2 } }",
        "floating",
    );
    let editor = open(&mut desk, "editor", "notes");
    let plain = open(&mut desk, "other", "other");
    assert_eq!(look(&desk, editor, "line").0.as_deref(), Some("none"));
    assert!(
        look(&desk, editor, "line")
            .1
            .is_some_and(|line| line.contains('2')),
        "the last rule's line"
    );
    assert!(
        look(&desk, editor, "accent")
            .1
            .is_some_and(|accent| accent.contains("red")),
        "beside the first one's accent"
    );
    assert_eq!(look(&desk, plain, "line"), (None, None));
}

/// **A reload asks the rules for every window's look again** (#234), so a
/// style and its parameters are worked on with the windows open: an edited
/// rule's are in place, and a window no rule names any more follows the rest.
#[test]
fn a_reload_asks_the_rules_for_every_windows_look_again() {
    let mut desk = desk_with(
        "{ match = { app_id = 'editor' }, pane = 'none', values = { line = 2 } }",
        "floating",
    );
    let editor = open(&mut desk, "editor", "notes");
    assert_eq!(look(&desk, editor, "line").0.as_deref(), Some("none"));
    let entry = desk
        .state
        .scripts
        .as_ref()
        .and_then(|scripts| scripts.source().map(ToOwned::to_owned))
        .expect("the configuration's file");
    let mut edit = |from: &str, to: &str| {
        let text = std::fs::read_to_string(&entry).expect("reading it");
        assert!(text.contains(from), "the premise: it says {from}");
        std::fs::write(&entry, text.replace(from, to)).expect("editing it");
        desk.state.reload_from(&entry);
        frame(&mut desk);
        look(&desk, editor, "line")
    };
    let (style, line) = edit("line = 2", "line = 5");
    assert_eq!(style.as_deref(), Some("none"));
    assert!(
        line.is_some_and(|line| line.contains('5')),
        "the edited rule's"
    );
    assert_eq!(
        edit("app_id = 'editor'", "app_id = 'other'"),
        (None, None),
        "no rule names it now"
    );
}

/// **A launched window has no name until its application arrives, and the
/// rules reach it then**, before its first frame.
#[test]
fn a_rule_reaches_a_launched_window_once_its_application_has_a_name() {
    for mode in MODES {
        let mut desk = desk_with("{ match = { app_id = 'chat' }, workspace = 3 }", mode);
        let here = open(&mut desk, "editor", "notes");
        let source = crate::pane::loading_source(None);
        let launched = desk
            .state
            .open_loading("chat", Some(std::process::id()), source, None);
        frame(&mut desk);
        assert_eq!(
            workspace_of(&desk, launched),
            "1",
            "{mode}: the premise: nothing has said what it is"
        );
        let arrived = open(&mut desk, "chat", "Chat");
        assert_eq!(
            arrived, launched,
            "{mode}: the premise: it arrived in its window"
        );
        assert_eq!(workspace_of(&desk, launched), "3", "{mode}");
        assert_eq!(showing(&desk), "1", "{mode}");
        frame(&mut desk);
        assert_eq!(focused(&desk), Some(here), "{mode}");
    }
}

/// A launched window, in the place a layout gave it, before its application
/// has come. `by_process` lets the next window of this process arrive in it.
fn launched(desk: &mut Desk, by_process: bool) -> crate::pane::PaneId {
    let source = crate::pane::loading_source(None);
    let pane = desk
        .state
        .open_loading("app", by_process.then(std::process::id), source, None);
    frame(desk);
    pane
}

/// **And with everything else a rule says**, as it reaches one that an
/// application opened itself.
#[test]
fn a_rule_says_the_same_of_a_launched_window() {
    for mode in MODES {
        let mut desk = desk_with(
            "{ match = { app_id = 'mixer' }, float = true, above = true, focus = false,\n\
               size = { w = 640, h = 480 }, position = { x = 30, y = 30 } },\n\
             { match = { title = 'Game' }, fullscreen = true },\n\
             { match = { app_id = 'office' }, maximized = true }",
            mode,
        );
        let here = open(&mut desk, "editor", "notes");

        let waiting = launched(&mut desk, true);
        let mixer = open(&mut desk, "mixer", "Volume");
        assert_eq!(mixer, waiting, "{mode}: the premise: it arrived");
        frame(&mut desk);
        let area = area_in(&desk, mode);
        assert_eq!(
            stands(&desk, mixer),
            Rectangle::new((area.loc.x + 30, area.loc.y + 30).into(), (640, 480).into()),
            "{mode}"
        );
        assert_eq!(row(&desk, mixer, "above"), "true", "{mode}");
        assert_eq!(focused(&desk), Some(here), "{mode}: it took the keyboard");

        for (app_id, title, state) in [
            ("office", "Sheet", "maximized"),
            ("steam_app_1", "Game", "fullscreen"),
        ] {
            let waiting = launched(&mut desk, true);
            let pane = open(&mut desk, app_id, title);
            assert_eq!(pane, waiting, "{mode}: the premise: it arrived");
            frame(&mut desk);
            assert_eq!(row(&desk, pane, state), "true", "{mode}: {state}");
        }
    }
}

/// **A launched window known only by its token is asked about as well**: one
/// that the session started for the application, so no process leads back to
/// the launch, and that brings the token once it has drawn.
#[test]
fn a_rule_reaches_a_launched_window_its_token_claims() {
    for mode in MODES {
        let mut desk = desk_with("{ match = { app_id = 'chat' }, workspace = 3 }", mode);
        let here = open(&mut desk, "editor", "notes");
        let waiting = launched(&mut desk, false);
        let token = desk.state.launch_token(waiting);
        let opened = open(&mut desk, "chat", "Chat");
        assert_ne!(opened, waiting, "{mode}: the premise: a window of its own");
        activate(&mut desk, opened, &token);
        assert!(
            desk.state.panes.get(opened).is_none(),
            "{mode}: the premise: the token put it in the launch's window"
        );
        assert_eq!(workspace_of(&desk, waiting), "3", "{mode}");
        assert!(!desk.state.pane_on_stage(waiting), "{mode}");
        assert_eq!(focused(&desk), Some(here), "{mode}");

        // What it did to the window of its own, it has done to this one once.
        for state in ["maximized", "fullscreen"] {
            let rules = format!("{{ match = {{ app_id = 'game' }}, {state} = true }}");
            let mut desk = desk_with(&rules, mode);
            open(&mut desk, "editor", "notes");
            let waiting = launched(&mut desk, false);
            let token = desk.state.launch_token(waiting);
            let opened = open(&mut desk, "game", "Game");
            activate(&mut desk, opened, &token);
            frame(&mut desk);
            assert_eq!(row(&desk, waiting, state), "true", "{mode}: {state}");
        }
    }
}

/// **A window that opens fullscreen or maximised by itself goes to its rule's
/// monitor as well**: a game, or a browser that was maximised when it closed.
#[test]
fn a_rule_sends_a_window_that_opens_fullscreen_or_maximised_to_its_monitor() {
    for mode in MODES {
        for fullscreen in [true, false] {
            let rules = format!("{{ match = {{ app_id = 'game' }}, monitor = '{RIGHT_SCREEN}' }}");
            let mut desk = on(Desk::side_by_side(), &rules, mode);
            open(&mut desk, "editor", "notes");
            let game = open_asking(&mut desk, "game", "Game", |toplevel| {
                if fullscreen {
                    toplevel.set_fullscreen(None);
                } else {
                    toplevel.set_maximized();
                }
            });
            frame(&mut desk);
            let screen = Rectangle::new((1920, 0).into(), (1920, 1080).into());
            let at = stands(&desk, game);
            assert!(
                screen.contains_rect(at),
                "{mode}, fullscreen: {fullscreen}: it opened at {at:?}"
            );
            if fullscreen {
                assert_eq!(at, screen, "{mode}: it does not cover the monitor");
            }
        }
    }
}

/// **And `monitor` with `fullscreen` is that, on that one.**
#[test]
fn a_rule_opens_a_window_fullscreen_on_its_monitor() {
    for mode in MODES {
        let rules = format!(
            "{{ match = {{ app_id = 'game' }}, monitor = '{RIGHT_SCREEN}', fullscreen = true }}"
        );
        let mut desk = on(Desk::side_by_side(), &rules, mode);
        open(&mut desk, "editor", "notes");
        let game = open(&mut desk, "game", "Game");
        frame(&mut desk);
        assert_eq!(
            stands(&desk, game),
            Rectangle::new((1920, 0).into(), (1920, 1080).into()),
            "{mode}"
        );
    }
}

/// **A window its application opens is asked about as it opens**, and not as it
/// says its name, when no layout has it yet.
#[test]
fn a_rule_is_asked_of_a_window_once_it_opens_and_not_before() {
    let mut desk = desk_with("{ match = '*', float = true }", "tiling");
    says(
        &desk,
        "local rules = require(\"rules\")\n\
         local tag = rules.tag\n\
         asked = 0\n\
         rules.tag = function(...) asked = asked + 1; return tag(...) end\n\
         return \"\"",
    );
    open(&mut desk, "chat", "Chat");
    assert_eq!(says(&desk, "return tostring(asked)"), "1");
}

/// **A rule has the last word on a window that asks for itself**, whichever
/// states it asked for before it drew, in a layout that tiles it as well.
#[test]
fn a_rule_has_the_last_word_on_a_window_that_asks_for_itself() {
    for mode in MODES {
        for (rule, asks, ends) in [
            ("maximized = true", "maximized", (false, true)),
            ("maximized = false", "maximized", (false, false)),
            ("fullscreen = false", "fullscreen", (false, false)),
            (
                "fullscreen = false, maximized = true",
                "fullscreen",
                (false, true),
            ),
            ("fullscreen = true, maximized = true", "", (true, true)),
            ("maximized = true", "fullscreen", (true, false)),
        ] {
            let rules = format!("{{ match = {{ app_id = 'app' }}, {rule} }}");
            let mut desk = desk_with(&rules, mode);
            open(&mut desk, "editor", "notes");
            let pane = open_asking(&mut desk, "app", "App", |toplevel| match asks {
                "fullscreen" => toplevel.set_fullscreen(None),
                "maximized" => toplevel.set_maximized(),
                _ => {}
            });
            frame(&mut desk);
            assert_eq!(
                (
                    row(&desk, pane, "fullscreen"),
                    row(&desk, pane, "maximized")
                ),
                (ends.0.to_string(), ends.1.to_string()),
                "{mode}: {rule}, of one that asked to be {asks:?}"
            );
        }
    }
}

/// **A monitor that goes while a window is on its way to it is nowhere to
/// go**: the window belongs where it is, or no layout would have it.
#[test]
fn a_window_on_its_way_to_a_monitor_that_went_belongs_where_it_is() {
    let mut desk = on(Desk::side_by_side(), "", "tiling");
    let asked = |desk: &Desk| {
        says(
            desk,
            "return require(\"monitors\").on({ id = 7, monitor = \"reflow-test\" })",
        )
    };
    says(
        &desk,
        &format!("require(\"monitors\").send(7, \"{RIGHT_SCREEN}\") return \"\""),
    );
    assert_eq!(asked(&desk), RIGHT_SCREEN, "the premise: it is on its way");
    let right = desk
        .state
        .space
        .outputs()
        .find(|output| output.name() == RIGHT_SCREEN)
        .cloned()
        .expect("the second monitor");
    desk.state.space.unmap_output(&right);
    desk.state.settle_monitors();
    assert_eq!(asked(&desk), "reflow-test");
}

/// **A window that waits for the hand is not given the keyboard for want of
/// another either**: not as the only one there, not when the window that had
/// it closes, and not by coming back to their workspace.
#[test]
fn a_window_told_to_wait_for_the_hand_is_not_settled_on() {
    for mode in MODES {
        let mut desk = desk_with("{ match = { app_id = 'player' }, focus = false }", mode);
        let player = open(&mut desk, "player", "Song");
        frame(&mut desk);
        assert_eq!(focused(&desk), None, "{mode}: alone, as it opened");

        let here = open(&mut desk, "editor", "notes");
        assert_eq!(focused(&desk), Some(here), "{mode}: the premise");
        for index in [2, 1] {
            assert!(desk.state.trigger(&format!("super+{index}")), "{mode}");
            frame(&mut desk);
        }
        assert_eq!(focused(&desk), Some(here), "{mode}: back on its workspace");

        desk.state.close_pane(here);
        for _ in 0..3 {
            desk.state.clock.advance(Duration::from_secs(1));
            let now = desk.state.clock.now();
            desk.state.settle(now);
            frame(&mut desk);
        }
        assert_ne!(
            focused(&desk),
            Some(player),
            "{mode}: a window closing handed it the keyboard"
        );
    }
}

/// `pane`'s window asks to be brought forward with `token`.
fn activate(desk: &mut Desk, pane: crate::pane::PaneId, token: &str) {
    let surface = desk
        .state
        .panes
        .get(pane)
        .and_then(Pane::client)
        .and_then(Window::toplevel)
        .expect("a toplevel")
        .wl_surface()
        .clone();
    let data = desk
        .state
        .activation_state
        .data_for_token(&token.to_owned().into())
        .cloned()
        .expect("a token Solium made");
    smithay::wayland::xdg_activation::XdgActivationHandler::request_activation(
        &mut desk.state,
        token.to_owned().into(),
        data,
        surface,
    );
    frame(desk);
}

/// **A window moved off its rule's workspace stays where it was put**: the
/// rule was for its opening.
#[test]
fn a_rule_is_asked_once() {
    let mut desk = desk_with(
        "{ match = { app_id = 'chat' }, workspace = 3, focus = true }",
        "tiling",
    );
    let chat = open(&mut desk, "chat", "Chat");
    assert!(desk.state.trigger("super+shift+1"));
    frame(&mut desk);
    frame(&mut desk);
    assert_eq!(workspace_of(&desk, chat), "1");
}

/// **`float = false` puts a dialog in the layout**, which floats one of its
/// own accord.
#[test]
fn a_rule_tiles_a_dialog() {
    for (rules, tiled) in [
        ("", false),
        ("{ match = { modal = true }, float = false }", true),
    ] {
        let mut desk = desk_with(rules, "tiling");
        let (_, parent, _) = desk.open();
        let dialog = desk.open_dialog_for(&parent);
        frame(&mut desk);
        assert_eq!(
            desk.state
                .panes
                .of(&dialog)
                .and_then(Pane::placed)
                .is_some(),
            tiled,
            "{rules:?}"
        );
        // And floated and put back by the key, as a tile is.
        if tiled {
            let id = desk.state.window_id(&dialog);
            for (floats, turn) in [("false", 0), ("true", 1), ("false", 2)] {
                if turn > 0 {
                    says(
                        &desk,
                        &format!("require(\"modes\").toggle_floating({id}) return \"\""),
                    );
                }
                assert_eq!(
                    says(
                        &desk,
                        &format!("return tostring(require(\"dialogs\").floating({id}))")
                    ),
                    floats,
                    "the key pressed {turn} times"
                );
            }
        }
    }
}

/// **`client_size = false` and `frame` reach the compositor** as the settings
/// they are short for would.
#[test]
fn a_rules_frame_is_handed_over_after_the_frames_own_rules() {
    let desk = desk_with(
        "{ match = { app_id = 'steam*' }, client_size = false, frame = 'force' }",
        "tiling",
    );
    assert_eq!(
        says(
            &desk,
            "local r = require(\"rules\")\n\
             local f = r.frames({ policy = 'allow', rules = { { match = { app_id = '*' }, policy = 'allow' } } })\n\
             return f.policy .. #f.rules .. f.rules[2].match.app_id .. f.rules[2].policy .. r.unbelieved()[1]"
        ),
        "allow2steam*forcesteam*"
    );
    assert!(!desk.state.client_sizes.believes("steamwebhelper"));
    assert!(desk.state.client_sizes.believes("editor"));
}

/// **A rule that cannot be read is left out, named, and the rest still
/// apply**: a mistake in one is not a session with no configuration.
#[test]
fn a_window_rule_that_cannot_be_read_is_named_and_the_rest_still_apply() {
    let mut desk = desk_with(
        "{ match = { app = 'chat' }, workspace = 2 },\n\
         { match = { app_id = 'chat' }, workspace = 3, floating = true, flaot = true, size = { w = 0 } },\n\
         { match = { title = 'Chat' }, frame = 'force' }",
        "tiling",
    );
    let chat = open(&mut desk, "chat", "Chat");
    assert_eq!(workspace_of(&desk, chat), "3", "the rule's good keys");
    let named: Vec<(String, Option<String>)> = desk
        .state
        .scripts
        .as_ref()
        .expect("the scripts")
        .unknown_settings()
        .into_iter()
        .map(|setting| (setting.key, setting.meant))
        .collect();
    assert_eq!(
        named,
        [
            ("windows.rules[1].match".to_owned(), None),
            (
                "windows.rules[2].flaot".to_owned(),
                Some("windows.rules[2].float".to_owned())
            ),
            (
                "windows.rules[2].floating".to_owned(),
                Some("windows.rules[2].float".to_owned())
            ),
            ("windows.rules[2].size".to_owned(), None),
            ("windows.rules[3].frame".to_owned(), None),
        ]
    );
}

/// **A rule keeps a window out of every scene's pictures** from the moment it
/// opens, and only the windows it names.
#[test]
fn a_rule_makes_a_window_private() {
    let mut desk = desk_with(
        r#"{ match = { app_id = "keepass" }, private = true }"#,
        "floating",
    );
    let secret = open(&mut desk, "keepass", "Passwords");
    let plain = open(&mut desk, "foot", "Terminal");
    assert!(desk.state.private.contains(&secret.get()));
    assert!(!desk.state.private.contains(&plain.get()));
}

/// **A private window stays private as it closes**: what is left of it is
/// still drawn, and the next window is given the keyboard while it is.
#[test]
fn a_private_window_stays_private_as_it_closes() {
    let mut desk = desk_with(
        r#"{ match = { app_id = "keepass" }, private = true }"#,
        "floating",
    );
    let plain = open(&mut desk, "foot", "Terminal");
    let mut toplevel = None;
    let secret = open_asking(&mut desk, "keepass", "Passwords", |asked| {
        toplevel = Some(asked.clone());
    });
    toplevel.expect("opened").destroy();
    desk.pump();
    let left = desk.state.panes.get(secret).map(crate::pane::Pane::ghost);
    let window = desk
        .state
        .panes
        .get(plain)
        .and_then(crate::pane::Pane::client)
        .cloned()
        .expect("it is open");
    desk.state.focus_window(
        &window,
        smithay::utils::SERIAL_COUNTER.next_serial(),
        crate::script::FocusSource::Settle,
    );
    assert_eq!(left, Some(true), "it is still drawn");
    assert!(desk.state.private.contains(&secret.get()));
}
