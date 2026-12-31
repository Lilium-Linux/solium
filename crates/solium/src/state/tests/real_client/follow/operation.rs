//! **The pointer as a window manager has it**: buttons it binds, keys and
//! buttons let go, an operation it takes the pointer for, what an
//! application asks of its own window, and where the pointer is. A window
//! manager on a thread at the other end of the socket, a real client under
//! the pointer, and the mouse through the real input path.

use super::*;
use solium_wm_protocol::client::{Client as Wm, Heard as Said};
use solium_wm_protocol::{self as wire, Event, OperationPhase as Phase, Request};
use std::sync::{Arc, Mutex};

const RIGHT_BUTTON: u32 = 0x111;

/// What the window manager was told, in order.
#[derive(Clone, Default)]
struct Heard {
    events: Arc<Mutex<Vec<Event>>>,
    /// The window under the pointer, as each batch that said one had it.
    over: Arc<Mutex<Vec<Option<u64>>>>,
}

impl Heard {
    /// Everything told since the last look.
    fn take(&self) -> Vec<Event> {
        std::mem::take(&mut *self.events.lock().expect("the log"))
    }

    /// What was told of the operation since the last look.
    fn operation(&self) -> Vec<(Phase, (f64, f64))> {
        self.take()
            .into_iter()
            .filter_map(|event| match event {
                Event::Operation(told) => Some((told.phase, (told.dx, told.dy))),
                _ => None,
            })
            .collect()
    }
}

fn key(combo: &str) -> Event {
    Event::Key(combo.to_owned())
}

fn released(combo: &str) -> Event {
    Event::KeyReleased(combo.to_owned())
}

/// `operation-start` for as long as the button is held.
fn grip() -> wire::Command {
    wire::Command::OperationStart(wire::Operation {
        cursor: None,
        free: false,
    })
}

impl Desk {
    /// A window manager that binds `bound`, listens to every event but
    /// those of `deaf`, and answers each with `answer`.
    fn manage(
        &mut self,
        bound: &[&str],
        deaf: &[&str],
        answer: impl Fn(&Event) -> (bool, Vec<wire::Command>) + Send + 'static,
    ) -> Heard {
        let setup = vec![
            wire::Command::Declare(wire::Declarations {
                bindings: bound
                    .iter()
                    .map(|combo| wire::Binding {
                        combo: (*combo).to_owned(),
                        note: None,
                        repeating: false,
                        locked: false,
                        inhibited: false,
                    })
                    .collect(),
                unbound: Vec::new(),
                unknown: Vec::new(),
                notes: Vec::new(),
            }),
            wire::Command::Listen(
                wire::listen::listenable()
                    .filter(|event| !deaf.contains(event))
                    .map(str::to_owned)
                    .collect(),
            ),
        ];
        let heard = Heard::default();
        let log = heard.clone();
        let scripts = Scripts::played(move |stream| {
            let client = Wm::over(stream);
            client.hello().expect("a hello");
            client.ready(setup.clone(), None).expect("ready");
            while let Ok(said) = client.next() {
                let sent = match said {
                    Said::Batch(batch) => {
                        for change in batch.changes {
                            if let wire::Change::PointerWindow(over) = change {
                                log.over.lock().expect("the log").push(over);
                            }
                        }
                        let mut commands = Vec::new();
                        let mut handled = false;
                        for event in batch.events {
                            let (took, asked) = answer(&event);
                            handled |= took;
                            commands.extend(asked);
                            log.events.lock().expect("the log").push(event);
                        }
                        client.reply(batch.serial, handled, commands)
                    }
                    Said::Reload => client.reloaded(wire::Reloaded::Loaded(wire::Answer {
                        commands: setup.clone(),
                        ..wire::Answer::default()
                    })),
                    Said::Goodbye(_) => return,
                };
                if sent.is_err() {
                    return;
                }
            }
        })
        .expect("the window manager answers `hello`");
        self.state.start_scripts(Some(scripts));
        self.pump();
        heard.take();
        heard
    }

    /// A window 400 by 300 at (`x`, `y`), and the client's side of it.
    fn window_at(
        &mut self,
        x: i32,
        y: i32,
    ) -> (Window, xdg_toplevel::XdgToplevel, wl_surface::WlSurface) {
        let (window, toplevel, surface, _) = open_xdg(
            &mut self.display,
            &mut self.state,
            &self.conn,
            &self.client,
            &self.qh,
        );
        commit_buffer(&self.client, &self.qh, &surface, 400, 300);
        self.pump();
        self.state.space.map_element(window.clone(), (x, y), false);
        self.rest();
        (window, toplevel, surface)
    }

    fn press_button(&mut self, code: u32, pressed: bool) {
        self.time += 8_000;
        let region = self.region();
        let state = if pressed {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        };
        crate::synth::send_button(&mut self.state, region, code, state, self.time);
        self.pump();
    }

    fn key_goes(&mut self, code: u32, down: bool) {
        let state = if down {
            smithay::backend::input::KeyState::Pressed
        } else {
            smithay::backend::input::KeyState::Released
        };
        crate::input::key(&mut self.state, code.into(), state, 0);
        self.pump();
    }

    /// The end of a pass of the loop.
    fn end_pass(&mut self) {
        crate::input::operation::end_of_pass(&mut self.state);
        self.pump();
    }

    fn pointer_taken(&self) -> bool {
        self.state
            .seat
            .get_pointer()
            .is_some_and(|pointer| pointer.is_grabbed())
    }

    /// The serial of the client's last press.
    fn press_serial(&self) -> u32 {
        self.client.pressed_with.expect("the client was pressed")
    }

    fn lock(&mut self) {
        let locks = self.client.locks.clone().expect("a lock manager");
        let _lock = locks.lock(&self.qh, ());
        self.pump();
        assert!(self.state.lock.is_some(), "the session is locked");
    }
}

/// A desk with one window under the pointer, which has asked for the
/// pointer's events.
fn desk() -> (
    Desk,
    Window,
    xdg_toplevel::XdgToplevel,
    wl_surface::WlSurface,
) {
    let mut desk = Desk::new(1);
    let _pointer = desk.client.seat_pointer(&desk.qh);
    let (window, toplevel, surface) = desk.window_at(100, 100);
    desk.mouse_to((300.0, 200.0).into());
    desk.pump();
    assert!(
        desk.client.pointer_on.is_some(),
        "the window has the pointer"
    );
    (desk, window, toplevel, surface)
}

/// **A bound button is the window manager's, press and release**: the
/// window under it hears neither, however the modifiers were let go of, and
/// without the modifier the click is the window's.
#[test]
fn a_bound_button_is_no_clients_and_its_release_is_told() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["Super+Button-Left"], &["focused"], |_| {
        (false, Vec::new())
    });
    desk.key_goes(SUPER, true);
    desk.press_button(BUTTON, true);
    desk.key_goes(SUPER, false);
    assert_eq!(heard.take(), [key("Super+Button-Left")], "as it wrote it");
    assert!(!desk.pointer_taken(), "and nothing drags the window");
    desk.press_button(BUTTON, false);
    assert_eq!(heard.take(), [released("Super+Button-Left")]);
    assert_eq!(desk.client.buttons, [], "neither is the window's");

    desk.press_button(BUTTON, true);
    desk.press_button(BUTTON, false);
    assert_eq!(heard.take(), [], "not bound without its modifier");
    assert_eq!(desk.client.buttons, [(BUTTON, true), (BUTTON, false)]);
}

/// A window holding the compositor's shortcuts has the buttons bound too,
/// as it has the keys.
#[test]
fn a_window_holding_the_shortcuts_has_its_buttons() {
    let (mut desk, window, _toplevel, surface) = desk();
    desk.state
        .focus_window(&window, SERIAL_COUNTER.next_serial(), FocusSource::Script);
    desk.pump();
    let heard = desk.manage(&["button-right"], &["focused"], |_| (false, Vec::new()));
    let hold = desk
        .client
        .shortcuts
        .clone()
        .expect("the shortcuts' global");
    let seat = desk.client.seat.clone().expect("a seat");
    let inhibitor = hold.inhibit_shortcuts(&surface, &seat, &desk.qh, ());
    desk.client.shortcuts_request = Some((inhibitor, surface));
    desk.pump();
    desk.press_button(RIGHT_BUTTON, true);
    desk.press_button(RIGHT_BUTTON, false);
    assert_eq!(heard.take(), [], "none is the window manager's");
    assert_eq!(
        desk.client.buttons,
        [(RIGHT_BUTTON, true), (RIGHT_BUTTON, false)]
    );
}

/// **A binding is let go when its key is**, once, and by the name it was
/// pressed by, whatever modifiers are held by then.
#[test]
fn a_binding_is_told_released_by_its_key() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["super+t"], &[], |_| (true, Vec::new()));
    desk.key_goes(SUPER, true);
    desk.key_goes(T, true);
    desk.key_goes(SUPER, false);
    assert_eq!(heard.take(), [key("super+t")], "still down");
    desk.key_goes(T, false);
    assert_eq!(heard.take(), [released("super+t")]);
    desk.key_goes(T, true);
    desk.key_goes(T, false);
    assert_eq!(heard.take(), [], "and a plain key is nobody's to hear of");
}

/// **A window manager drags with the pointer**: told once a pass however
/// often the mouse reports, always the whole way since the press, and once
/// more as the button comes up. No application has the pointer meanwhile,
/// and the one under it has it back after.
#[test]
fn a_pass_tells_one_motion_with_the_whole_way() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["super+button-left"], &["focused"], |event| match event {
        Event::Key(_) => (true, vec![grip()]),
        _ => (false, Vec::new()),
    });
    desk.key_goes(SUPER, true);
    desk.press_button(BUTTON, true);
    desk.key_goes(SUPER, false);
    assert_eq!(heard.take(), [key("super+button-left")]);
    assert!(desk.pointer_taken());
    assert_eq!(desk.client.pointer_on, None, "no window has the pointer");

    for _ in 0..3 {
        desk.nudge((10.0, 5.0));
    }
    assert_eq!(heard.operation(), [], "a motion waits for the pass's end");
    desk.end_pass();
    assert_eq!(heard.operation(), [(Phase::Moved, (30.0, 15.0))]);
    desk.end_pass();
    assert_eq!(heard.operation(), [], "nothing moved, nothing is told");

    desk.nudge((-40.0, 0.0));
    desk.press_button(BUTTON, false);
    assert_eq!(
        heard.operation(),
        [
            (Phase::Moved, (-10.0, 15.0)),
            (Phase::Released, (-10.0, 15.0))
        ],
        "the last of the way before the end, and all of it from the press"
    );
    assert!(!desk.pointer_taken());
    assert!(desk.client.pointer_on.is_some(), "the window has it again");
    assert_eq!(desk.client.buttons, [], "and heard nothing of the click");
}

/// **A window manager that answers late loses none of the way**: the
/// operation begins where the button went down.
#[test]
fn a_late_start_is_told_the_way_gone_before_it() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["button-left"], &["focused"], |_| (true, Vec::new()));
    desk.press_button(BUTTON, true);
    desk.nudge((50.0, 0.0));
    heard.take();
    desk.apply(vec![Command::OperationStart {
        cursor: crate::input::grab::SHAPE,
        free: false,
    }]);
    desk.end_pass();
    assert_eq!(heard.operation(), [(Phase::Moved, (50.0, 0.0))]);
}

/// **A click over before the window manager answered leaves nothing stuck to
/// the pointer**: the operation is over at once, where the button came up.
#[test]
fn a_start_after_the_release_is_over_at_once() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["button-left"], &["focused"], |_| (true, Vec::new()));
    desk.press_button(BUTTON, true);
    desk.nudge((20.0, 0.0));
    desk.press_button(BUTTON, false);
    desk.nudge((300.0, 0.0));
    heard.take();
    desk.apply(vec![Command::OperationStart {
        cursor: crate::input::grab::SHAPE,
        free: false,
    }]);
    assert!(!desk.pointer_taken());
    desk.end_pass();
    assert_eq!(heard.operation(), [(Phase::Released, (20.0, 0.0))]);
}

/// A move begun by a key goes on with no button held, and is over when the
/// next click is; that click is no window's.
#[test]
fn a_free_one_goes_on_until_the_next_click_is_let_go() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["super+t"], &["focused"], |event| match event {
        Event::Key(_) => (
            true,
            vec![wire::Command::OperationStart(wire::Operation {
                cursor: Some("move".to_owned()),
                free: true,
            })],
        ),
        _ => (false, Vec::new()),
    });
    desk.keys(&[SUPER, T]);
    desk.nudge((10.0, 0.0));
    desk.end_pass();
    assert_eq!(heard.operation(), [(Phase::Moved, (10.0, 0.0))]);
    desk.press_button(BUTTON, true);
    assert_eq!(heard.operation(), [], "the press ends nothing");
    desk.press_button(BUTTON, false);
    assert_eq!(heard.operation(), [(Phase::Released, (10.0, 0.0))]);
    assert_eq!(desk.client.buttons, []);
}

/// Something else has the pointer, the compositor's own drag here: the
/// window manager is told it cannot have it, and the drag goes on.
#[test]
fn one_that_cannot_have_the_pointer_is_told_so() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&[], &["focused"], |_| (false, Vec::new()));
    desk.key_goes(SUPER, true);
    desk.press_button(BUTTON, true);
    assert_eq!(desk.state.moves.len(), 1, "super and the button drag it");
    desk.apply(vec![Command::OperationStart {
        cursor: crate::input::grab::SHAPE,
        free: false,
    }]);
    desk.end_pass();
    assert_eq!(heard.operation(), [(Phase::Cancelled, (0.0, 0.0))]);
    assert_eq!(desk.state.moves.len(), 1);
}

/// **Ended by the window manager with the button still down**, nothing more
/// of it is told, and the pointer is kept until the button is up, so the
/// window under it is not told of a release out of nowhere.
#[test]
fn one_ended_with_the_button_held_keeps_the_release_from_the_client() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["button-left"], &["focused"], |event| match event {
        Event::Key(_) => (true, vec![grip()]),
        _ => (false, Vec::new()),
    });
    desk.press_button(BUTTON, true);
    desk.nudge((10.0, 0.0));
    desk.apply(vec![Command::OperationEnd]);
    desk.nudge((10.0, 0.0));
    desk.end_pass();
    assert!(desk.pointer_taken(), "the button is still down");
    desk.press_button(BUTTON, false);
    assert_eq!(heard.operation(), []);
    assert!(!desk.pointer_taken());
    assert_eq!(desk.client.buttons, []);
}

/// **The lock takes the pointer back**: the operation is told as cancelled,
/// and the button's own release, at the lock, is nobody's.
#[test]
fn the_lock_cancels_one() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["button-left"], &["focused"], |event| match event {
        Event::Key(_) => (true, vec![grip()]),
        _ => (false, Vec::new()),
    });
    desk.press_button(BUTTON, true);
    desk.nudge((10.0, 0.0));
    desk.end_pass();
    heard.take();
    desk.lock();
    assert!(!desk.pointer_taken());
    desk.end_pass();
    assert_eq!(heard.operation(), [(Phase::Cancelled, (10.0, 0.0))]);
}

/// A bound button held as the session locks is told let go then, and not
/// again when it is.
#[test]
fn the_lock_tells_a_bound_button_released_once() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(
        &["button-left"],
        &["focused", "lock-changed", "pointer-over", "pointer-moved"],
        |_| (true, Vec::new()),
    );
    desk.press_button(BUTTON, true);
    heard.take();
    desk.lock();
    desk.end_pass();
    assert_eq!(heard.take(), [released("button-left")]);
    desk.press_button(BUTTON, false);
    desk.end_pass();
    assert_eq!(heard.take(), []);
}

/// **A window manager that goes leaves the pointer free**, and the next is
/// told nothing of what the last one started.
#[test]
fn a_window_manager_that_goes_leaves_the_pointer_free() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["button-left"], &["focused"], |event| match event {
        Event::Key(_) => (true, vec![grip()]),
        _ => (false, Vec::new()),
    });
    desk.press_button(BUTTON, true);
    desk.nudge((10.0, 0.0));
    heard.take();
    desk.state.reload();
    desk.pump();
    assert!(!desk.pointer_taken());
    desk.press_button(BUTTON, false);
    desk.end_pass();
    assert!(
        !heard
            .take()
            .iter()
            .any(|event| matches!(event, Event::Operation(_) | Event::KeyReleased(_))),
        "the new one started nothing and pressed nothing"
    );
    assert_eq!(desk.client.buttons, [], "nor is the release the window's");
}

/// **A window dragged by its own titlebar is the window manager's to move
/// when it takes the request**, begun where its application was pressed; and
/// the compositor drags it when it does not.
#[test]
fn a_request_is_the_window_managers_when_it_takes_it() {
    for takes in [true, false] {
        let (mut desk, window, toplevel, _surface) = desk();
        let id = desk.state.window_id(&window);
        let heard = desk.manage(&[], &["focused", "dragged"], move |event| match event {
            Event::Requested(asked) if takes && asked.what == Request::Move => (true, vec![grip()]),
            Event::Requested(_) => (takes, Vec::new()),
            _ => (false, Vec::new()),
        });
        desk.press_button(BUTTON, true);
        let seat = desk.client.seat.clone().expect("a seat");
        toplevel._move(&seat, desk.press_serial());
        desk.pump();
        let asked = Event::Requested(wire::ClientRequest {
            id,
            what: Request::Move,
        });
        assert!(heard.take().contains(&asked), "offered either way");
        assert_eq!(desk.state.moves.is_empty(), takes, "who drags it");
        desk.nudge((25.0, 0.0));
        desk.end_pass();
        let told: &[(Phase, (f64, f64))] = if takes {
            &[(Phase::Moved, (25.0, 0.0))]
        } else {
            &[]
        };
        assert_eq!(heard.operation(), told);
        desk.press_button(BUTTON, false);

        toplevel.set_maximized();
        toplevel.set_fullscreen(None);
        toplevel.set_minimized();
        desk.pump();
        let states = crate::state::window_states(&window);
        let minimized = desk.state.panes.of(&window).is_some_and(Pane::minimized);
        assert_eq!(
            (states.maximized, states.fullscreen, minimized),
            (!takes, !takes, !takes),
            "done by the compositor only when nobody took it"
        );
        let asked: Vec<Request> = heard
            .take()
            .into_iter()
            .filter_map(|event| match event {
                Event::Requested(asked) => Some(asked.what),
                _ => None,
            })
            .collect();
        assert_eq!(
            asked,
            [
                Request::Maximize,
                Request::Fullscreen(None),
                Request::Minimize
            ]
        );
    }
}

/// **An application that draws its own borders can be resized by them**:
/// `xdg_toplevel.resize`, which did nothing, drags the edge it names.
#[test]
fn a_client_resizes_itself_by_an_edge() {
    let (mut desk, window, toplevel, _surface) = desk();
    let id = desk.state.window_id(&window);
    desk.press_button(BUTTON, true);
    let seat = desk.client.seat.clone().expect("a seat");
    let edge = xdg_toplevel::ResizeEdge::BottomRight;
    toplevel.resize(&seat, desk.press_serial() + 1000, edge);
    desk.pump();
    assert!(desk.state.resizes.is_empty(), "not by a press it never had");

    toplevel.resize(&seat, desk.press_serial(), edge);
    desk.pump();
    assert_eq!(desk.state.resizes.len(), 1);
    desk.nudge((40.0, 30.0));
    desk.state.settle_resize();
    desk.pump();
    assert_eq!(last_configured(&desk.client, &toplevel), Some((440, 330)));
    desk.press_button(BUTTON, false);

    // And a window manager may take it, named as it names an edge.
    let heard = desk.manage(&[], &["focused"], |event| {
        (matches!(event, Event::Requested(_)), Vec::new())
    });
    desk.rest();
    desk.press_button(BUTTON, true);
    let held = desk.state.resizes.len();
    toplevel.resize(&seat, desk.press_serial(), edge);
    desk.pump();
    assert!(
        heard
            .take()
            .contains(&Event::Requested(wire::ClientRequest {
                id,
                what: Request::Resize("bottom_right".to_owned()),
            }))
    );
    assert_eq!(desk.state.resizes.len(), held, "the compositor starts none");
}

/// **`set-fullscreen` says what is to be, and turns nothing round**: said
/// twice it changes nothing, another monitor's name moves the window there,
/// and off is off.
#[test]
fn fullscreen_is_said_and_not_turned_round() {
    let mut desk = Desk::new(2);
    let (window, ..) = desk.window_at(100, 100);
    let id = desk.state.window_id(&window);
    let names: Vec<String> = desk
        .state
        .space
        .outputs()
        .map(smithay::output::Output::name)
        .collect();
    let mut said = |on, monitor: Option<&String>| {
        desk.apply(vec![Command::SetFullscreen {
            id,
            on,
            monitor: monitor.cloned(),
        }]);
        let covers = desk.state.real_geometry(&window).map(|real| real.loc.x);
        (crate::state::window_states(&window).fullscreen, covers)
    };
    assert_eq!(said(true, None), (true, Some(0)), "the one it is on");
    assert_eq!(said(true, None), (true, Some(0)), "and again is no change");
    let (first, second) = (names.first(), names.get(1));
    assert_eq!(said(true, second), (true, Some(1920)), "on the other");
    assert_eq!(said(true, first), (true, Some(0)), "and back");
    assert!(!said(false, None).0);
    assert!(!said(false, None).0, "off is off");
}

/// **Where the pointer is, once a pass**, and only to a window manager that
/// listens: the window it is over when that changes, a window moved from
/// under a still pointer included. Behind the lock, over none and nowhere.
#[test]
fn the_pointer_is_told_once_a_pass_and_only_to_one_that_listens() {
    let (mut desk, window, ..) = desk();
    let id = desk.state.window_id(&window);
    let heard = desk.manage(&[], &["focused", "lock-changed"], |_| (false, Vec::new()));
    desk.end_pass();
    let at = |x, y| Event::PointerMoved(wire::Point { x, y });
    assert_eq!(
        heard.take(),
        [Event::PointerOver(Some(id)), at(300.0, 200.0)],
        "a new window manager is told where it is"
    );
    for _ in 0..4 {
        desk.nudge((5.0, 0.0));
    }
    desk.end_pass();
    assert_eq!(heard.take(), [at(320.0, 200.0)]);
    desk.end_pass();
    assert_eq!(heard.take(), [], "nothing moved");

    desk.state
        .space
        .map_element(window.clone(), (900, 600), false);
    desk.state.sync_panes();
    desk.end_pass();
    assert_eq!(heard.take(), [Event::PointerOver(None)], "the window went");
    assert_eq!(
        heard.over.lock().expect("the log").last(),
        Some(&None),
        "and the batch's own picture of the desktop says so too"
    );

    desk.mouse_to((1000.0, 700.0).into());
    desk.end_pass();
    heard.take();
    desk.lock();
    desk.nudge((5.0, 0.0));
    desk.end_pass();
    assert_eq!(heard.take(), [Event::PointerOver(None)]);

    let deaf = desk.manage(&[], &["pointer-over", "pointer-moved"], |_| {
        (false, Vec::new())
    });
    desk.nudge((5.0, 0.0));
    desk.end_pass();
    assert_eq!(deaf.take(), []);
}

/// **An operation begins where the button that started it was pressed**, and
/// not where another that was down already had been.
#[test]
fn one_started_by_a_second_button_begins_at_its_press() {
    let (mut desk, ..) = desk();
    let heard = desk.manage(&["button-right"], &["focused"], |event| match event {
        Event::Key(_) => (true, vec![grip()]),
        _ => (false, Vec::new()),
    });
    desk.press_button(BUTTON, true);
    desk.nudge((40.0, 0.0));
    desk.end_pass();
    heard.take();
    desk.press_button(RIGHT_BUTTON, true);
    desk.nudge((7.0, 0.0));
    desk.end_pass();
    assert_eq!(heard.operation(), [(Phase::Moved, (7.0, 0.0))]);
}

/// **A button whose press an operation took is nobody's when it comes up**,
/// though the window manager that took it went first: the window it had
/// been pressed in was told the pointer left.
#[test]
fn a_button_held_as_its_window_manager_goes_is_no_clients() {
    let (mut desk, _window, toplevel, _surface) = desk();
    desk.manage(&[], &["focused"], |event| match event {
        Event::Requested(_) => (true, vec![grip()]),
        _ => (false, Vec::new()),
    });
    desk.press_button(BUTTON, true);
    let seat = desk.client.seat.clone().expect("a seat");
    toplevel._move(&seat, desk.press_serial());
    desk.pump();
    desk.end_pass();
    assert!(desk.pointer_taken(), "the premise");
    let heard = desk.client.buttons.len();
    desk.state.reload();
    desk.pump();
    assert!(!desk.pointer_taken());
    desk.press_button(BUTTON, false);
    assert_eq!(desk.client.buttons.len(), heard, "no release alone");
}

/// **The pointer goes back to what it is over**, which is not where the
/// window was when it last moved: it was moved from under it.
#[test]
fn the_pointer_goes_back_to_what_is_under_it_now() {
    let (mut desk, window, ..) = desk();
    desk.manage(&["button-left"], &["focused"], |event| match event {
        Event::Key(_) => (true, vec![grip()]),
        _ => (false, Vec::new()),
    });
    desk.press_button(BUTTON, true);
    desk.nudge((10.0, 0.0));
    desk.end_pass();
    desk.state.space.map_element(window, (900, 700), false);
    desk.rest();
    desk.press_button(BUTTON, false);
    assert!(!desk.pointer_taken());
    assert_eq!(desk.client.pointer_on, None, "the window is elsewhere");
}
