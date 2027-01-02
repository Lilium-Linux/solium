//! A seat of its own for each person, and for a program (`crate::seats`,
//! `crate::programs`).

use smithay::backend::input::ButtonState;
use smithay::utils::{Logical, Point, Rectangle};

use super::held::{key, two_windows};
use super::*;
use crate::input::devices::DeviceMatch;
use crate::seats::{Asked, Declared};
use crate::synth::{self, Synthetic};

const SUPER: u32 = 133;
const J: u32 = 44;
/// `a`, as the kernel numbers it and as xkb does.
const A: u32 = 30;
const A_XKB: u32 = 38;
const BTN_LEFT: u32 = 0x110;

/// A binding that counts its runs.
const COUNTED: &str = r#"
    n = 0
    sol.bind("super+j", function() n = n + 1 end)
"#;

/// Somebody whose mouse and keyboard are the ones [`synth`] plays.
fn guest() -> Declared {
    Declared {
        name: "guest".to_owned(),
        devices: vec![DeviceMatch {
            name_contains: Some("synthetic".to_owned()),
            ..DeviceMatch::default()
        }],
        cursor: crate::cursor::theme::Configured::default(),
        bindings: true,
        programs: false,
    }
}

/// A seat for programs, with no device of its own.
fn agent() -> Declared {
    Declared {
        name: "agent".to_owned(),
        devices: Vec::new(),
        programs: true,
        ..guest()
    }
}

fn with(session: &mut Session, others: Vec<Declared>) {
    session.state.declare_seats(Asked {
        programs: false,
        others,
    });
}

/// An event of the played devices.
fn plays(session: &mut Session, event: smithay::backend::input::InputEvent<Synthetic>) {
    crate::input::handle(&mut session.state, Rectangle::default(), event);
}

/// What `said` reads on the other seat.
fn on<T>(session: &mut Session, name: &str, said: impl FnOnce(&mut Solium) -> T) -> T {
    let at = session.state.seats.named(name).expect("that seat");
    session.state.as_seat(at, said).expect("that seat")
}

fn middle(session: &Session, window: &Window) -> Point<f64, Logical> {
    let at = session.state.real_geometry(window).expect("it is mapped");
    at.to_f64().loc + at.to_f64().size.downscale(2.0).to_point()
}

/// The guest's pointer goes to the middle of `window`, and clicks.
fn clicks(session: &mut Session, window: &Window) {
    let to = middle(session, window);
    let from = on(session, "guest", |state| synth::current(state));
    plays(session, synth::motion(to - from, 1));
    plays(session, synth::button(BTN_LEFT, ButtonState::Pressed, 2));
    plays(session, synth::button(BTN_LEFT, ButtonState::Released, 3));
}

fn runs(session: &Session) -> String {
    session
        .state
        .scripts
        .as_ref()
        .map(|scripts| scripts.evaluate("return tostring(n)"))
        .unwrap_or_default()
}

fn activated(window: &Window) -> bool {
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
    window.toplevel().is_some_and(|toplevel| {
        toplevel.with_pending_state(|state| state.states.contains(State::Activated))
    })
}

/// Apart: two windows side by side, so that one's middle is not the other's.
fn apart(session: &mut Session, left: &Window, right: &Window) {
    for (window, x) in [(left, 100), (right, 900)] {
        session
            .state
            .map_stacked(window.clone(), Point::from((x, 100)), false);
    }
    // And drawn there, rather than on their way.
    session.state.sync_panes();
    session
        .state
        .clock
        .advance(std::time::Duration::from_secs(2));
    let now = session.state.clock.now();
    session.state.settle(now);
    assert!(
        session.state.surface_under(middle(session, left)).is_some(),
        "the premise: the window is under its own middle"
    );
}

/// **Two people, two pointers, two keyboards**: what the second points at,
/// clicks and types into is theirs, and the first's pointer and keyboard stay
/// where they were. Both windows draw themselves as the one being typed in.
#[test]
fn two_people_type_into_two_windows() {
    let (mut session, first, second) = two_windows("seats-two", COUNTED);
    apart(&mut session, &first, &second);
    with(&mut session, vec![guest()]);
    let was = synth::current(&session.state);

    clicks(&mut session, &first);
    assert_eq!(
        on(&mut session, "guest", |state| state.focused_window()),
        Some(first.clone()),
        "the window they clicked is not theirs to type into"
    );
    assert_eq!(
        session.state.focused_window(),
        Some(second.clone()),
        "and the first person's keyboard went with it"
    );
    assert_eq!(
        synth::current(&session.state),
        was,
        "the first person's pointer moved with the second's mouse"
    );
    session
        .state
        .settle_other_seats(std::time::Duration::from_secs(1));
    session.state.settle_activated();
    assert!(
        activated(&first) && activated(&second),
        "one of the two draws itself as a window in the background"
    );

    // A key held on one is not held on the other.
    plays(
        &mut session,
        synth::key_event(SUPER - 8, KeyState::Pressed, 4),
    );
    key(&mut session, J, true);
    key(&mut session, J, false);
    assert_eq!(runs(&session), "0", "one's Super and the other's J");
    plays(&mut session, synth::key_event(J - 8, KeyState::Pressed, 5));
    plays(&mut session, synth::key_event(J - 8, KeyState::Released, 6));
    plays(
        &mut session,
        synth::key_event(SUPER - 8, KeyState::Released, 7),
    );
    assert_eq!(runs(&session), "1", "the second's own binding did not run");
    assert!(
        session.state.first_seat_acts(),
        "and it is the first's again"
    );
}

/// **A seat with `bindings = false` runs none**: the keys are its window's.
#[test]
fn a_seat_without_bindings_runs_none() {
    let (mut session, first, second) = two_windows("seats-unbound", COUNTED);
    apart(&mut session, &first, &second);
    with(
        &mut session,
        vec![Declared {
            bindings: false,
            ..guest()
        }],
    );
    clicks(&mut session, &first);
    for (code, way) in [
        (SUPER, KeyState::Pressed),
        (J, KeyState::Pressed),
        (J, KeyState::Released),
        (SUPER, KeyState::Released),
    ] {
        plays(&mut session, synth::key_event(code - 8, way, 4));
    }
    assert_eq!(runs(&session), "0");
}

/// **A reload keeps the seat it still names**, with what it is on, and lets
/// the one it no longer names go.
#[test]
fn a_seat_is_kept_by_its_name() {
    let (mut session, first, second) = two_windows("seats-kept", COUNTED);
    apart(&mut session, &first, &second);
    with(&mut session, vec![guest(), agent()]);
    clicks(&mut session, &first);
    with(
        &mut session,
        vec![Declared {
            bindings: false,
            ..guest()
        }],
    );
    assert_eq!(
        on(&mut session, "guest", |state| state.focused_window()),
        Some(first),
        "the reload took the keyboard from them"
    );
    assert_eq!(session.state.seats.named("agent"), None);
    with(&mut session, Vec::new());
    assert!(session.state.seats.is_empty());
    plays(&mut session, synth::key_event(A, KeyState::Pressed, 9));
    assert!(
        session
            .state
            .seat
            .get_keyboard()
            .expect("the first's")
            .pressed_keys()
            .contains(&Keycode::new(A_XKB)),
        "a device nobody names is the first's again"
    );
}

/// **While the session is locked the other seats hold nothing**: no window has
/// their keyboard, and no pointer of theirs is drawn.
#[test]
fn another_seat_holds_nothing_under_the_lock() {
    let (mut session, first, second) = two_windows("seats-locked", COUNTED);
    apart(&mut session, &first, &second);
    with(&mut session, vec![guest()]);
    clicks(&mut session, &first);
    assert_eq!(session.state.pointers_of_others().len(), 1, "the premise");
    let _lock = session.lock();
    assert_eq!(
        on(&mut session, "guest", |state| state.focused_window()),
        None,
        "a window behind the lock still has somebody's keyboard"
    );
    assert_eq!(session.state.pointers_of_others(), Vec::<usize>::new());
}

/// **Any keyboard types at the lock**: a press there is the first seat's,
/// whoever's device it is.
#[test]
fn any_keyboard_types_at_the_lock() {
    let (mut session, ..) = two_windows("seats-password", COUNTED);
    with(&mut session, vec![guest()]);
    let _lock = session.lock();
    session.locker.client.keys.clear();
    plays(&mut session, synth::key_event(A, KeyState::Pressed, 1));
    plays(&mut session, synth::key_event(A, KeyState::Released, 2));
    session
        .locker
        .pump(&mut session.display, &mut session.state);
    assert!(
        !session.locker.client.keys.is_empty(),
        "the second keyboard cannot type the password"
    );
}

/// **A program moves the seat made for it**, whichever it names, and none
/// where no seat may be moved by one.
#[test]
fn a_program_is_given_the_seat_made_for_it() {
    let (mut session, first, second) = two_windows("seats-program", COUNTED);
    apart(&mut session, &first, &second);
    let mine = session.state.seat.clone();
    with(&mut session, vec![guest()]);
    assert_eq!(session.state.seats.for_programs(Some(&mine), &mine), None);
    with(&mut session, vec![guest(), agent()]);
    let whose = session.state.seats.for_programs(Some(&mine), &mine);
    assert_eq!(whose, Some(Some("agent".to_owned())));

    let was = synth::current(&session.state);
    let to = middle(&session, &first);
    session
        .state
        .program_event(&whose, synth::motion(to - was, 1));
    for way in [ButtonState::Pressed, ButtonState::Released] {
        session
            .state
            .program_event(&whose, synth::button(BTN_LEFT, way, 2));
    }
    assert_eq!(
        on(&mut session, "agent", |state| state.focused_window()),
        Some(first)
    );
    assert_eq!(session.state.focused_window(), Some(second));
    assert_eq!(synth::current(&session.state), was);

    session.state.declare_seats(Asked {
        programs: true,
        others: Vec::new(),
    });
    assert_eq!(
        session.state.seats.for_programs(None, &mine),
        Some(None),
        "`programs` at the top is the first person's own"
    );
}

/// **A program presses nothing under the lock**, on the first seat or its own.
#[test]
fn a_program_presses_nothing_under_the_lock() {
    use wayland_client::Proxy as _;
    let (mut session, ..) = two_windows("seats-sealed", COUNTED);
    session.state.declare_seats(Asked {
        programs: true,
        others: vec![agent()],
    });
    let typist = programs::Typist::connect(&mut session);
    typist.keyboard.key(0, A, 1);
    session.app.pump(&mut session.display, &mut session.state);
    typist.keyboard.key(0, A, 0);
    let _lock = session.lock();
    session.locker.client.keys.clear();
    typist.keyboard.key(0, A, 1);
    typist.keyboard.key(0, A, 0);
    let _ = typist.conn.flush();
    for _ in 0..3 {
        session
            .display
            .dispatch_clients(&mut session.state)
            .expect("dispatched");
    }
    session
        .locker
        .pump(&mut session.display, &mut session.state);
    assert!(typist.keyboard.is_alive());
    assert!(
        session.locker.client.keys.is_empty(),
        "a program typed at the lock screen"
    );
}

/// **What a person launches is given their keyboard**, and not the first's.
#[test]
fn a_window_a_person_launched_is_given_their_keyboard() {
    let (mut session, _first, second) = two_windows("seats-launch", COUNTED);
    with(&mut session, vec![guest()]);
    let source = crate::pane::loading_source(None);
    let pane = on(&mut session, "guest", |state| {
        state.open_loading("app", Some(std::process::id()), source, None)
    });
    let (arrived, ..) = session.app.open(&mut session.display, &mut session.state);
    assert_eq!(
        session.state.panes.id_of(&arrived),
        Some(pane),
        "the premise: it arrived in the window opened for it"
    );
    assert_eq!(
        on(&mut session, "guest", |state| state.focused_window()),
        Some(arrived)
    );
    assert_eq!(
        session.state.focused_window(),
        Some(second),
        "it took the first person's keyboard"
    );
}

/// **What an agent starts is its seat's**, known by the process that moves the
/// seat, and no longer once that has let go.
#[test]
fn a_window_a_program_started_is_its_seats() {
    let (mut session, _first, second) = two_windows("seats-started", COUNTED);
    with(&mut session, vec![agent()]);
    // Its own process is the windows' too, as a child's would lead to it.
    let typist = programs::Typist::connect(&mut session);
    let (started, ..) = session.app.open(&mut session.display, &mut session.state);
    assert_eq!(
        on(&mut session, "agent", |state| state.focused_window()),
        Some(started)
    );
    assert_eq!(
        session.state.focused_window(),
        Some(second),
        "it took the first person's keyboard"
    );

    typist.keyboard.destroy();
    let _ = typist.conn.flush();
    session
        .display
        .dispatch_clients(&mut session.state)
        .expect("dispatched");
    let (later, ..) = session.app.open(&mut session.display, &mut session.state);
    assert_eq!(session.state.focused_window(), Some(later));
}

/// **A window is activated for the seat that asks**, and the first person's
/// keyboard stays where it is.
#[test]
fn a_window_is_activated_for_the_seat_that_asks() {
    let (mut session, first, second) = two_windows("seats-activate", COUNTED);
    with(&mut session, vec![agent()]);
    let id = session.state.panes.id_of(&first).expect("a pane").get();
    let (mine, its) = (
        session.state.seat.clone(),
        on(&mut session, "agent", |state| state.seat.clone()),
    );
    assert!(!session.state.activated_by_another(&mine, id));
    assert!(session.state.activated_by_another(&its, id));
    assert_eq!(
        on(&mut session, "agent", |state| state.focused_window()),
        Some(first)
    );
    assert_eq!(session.state.focused_window(), Some(second));
}

/// A client of the virtual keyboard protocol.
mod programs {
    use super::Session;
    use wayland_client::{
        Connection, Dispatch, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{wl_registry, wl_seat},
    };
    use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
        zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    };

    pub(super) struct Typist {
        pub(super) conn: Connection,
        pub(super) keyboard: ZwpVirtualKeyboardV1,
    }

    struct Nobody;

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Nobody {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    delegate_noop!(Nobody: ignore wl_seat::WlSeat);
    delegate_noop!(Nobody: ignore ZwpVirtualKeyboardManagerV1);
    delegate_noop!(Nobody: ignore ZwpVirtualKeyboardV1);

    impl Typist {
        /// Connected and bound on a thread of its own, since binding waits for
        /// the compositor, which is this one.
        pub(super) fn connect(session: &mut Session) -> Self {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().expect("a socket");
            session
                .display
                .handle()
                .insert_client(
                    theirs,
                    std::sync::Arc::new(crate::state::ClientState::default()),
                )
                .expect("a client");
            let bound = std::thread::spawn(move || {
                let conn = Connection::from_socket(ours).expect("connected");
                let (globals, mut queue) =
                    registry_queue_init::<Nobody>(&conn).expect("the globals");
                let qh = queue.handle();
                let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=5, ()).expect("a seat");
                let manager: ZwpVirtualKeyboardManagerV1 =
                    globals.bind(&qh, 1..=1, ()).expect("it is offered");
                let keyboard = manager.create_virtual_keyboard(&seat, &qh, ());
                queue.roundtrip(&mut Nobody).expect("a round trip");
                Self { conn, keyboard }
            });
            while !bound.is_finished() {
                session
                    .display
                    .dispatch_clients(&mut session.state)
                    .expect("dispatched");
                session.display.flush_clients().expect("flushed");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            bound.join().expect("bound")
        }
    }
}
