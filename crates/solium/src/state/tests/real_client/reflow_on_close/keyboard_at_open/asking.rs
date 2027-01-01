//! A client asking for the keyboard with nothing of the user's behind it
//! (#136), and which window is told it is activated.

use super::*;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State as Said;

/// A second client, with one window on the desk.
struct Other {
    conn: Connection,
    queue: wayland_client::EventQueue<Client>,
    client: Client,
    window: Window,
}

impl Other {
    fn on(desk: &mut Desk) -> Self {
        let (conn, mut queue, mut client) = connect(&mut desk.display, &mut desk.state);
        let qh = queue.handle();
        let (window, _toplevel, _surface, _xdg) =
            open_xdg(&mut desk.display, &mut desk.state, &conn, &client, &qh);
        desk.state.sync_panes();
        for _ in 0..3 {
            pump(
                &mut desk.display,
                &mut desk.state,
                &conn,
                &qh,
                &mut queue,
                &mut client,
            );
        }
        Self {
            conn,
            queue,
            client,
            window,
        }
    }

    fn pump(&mut self, desk: &mut Desk) {
        let qh = self.queue.handle();
        pump(
            &mut desk.display,
            &mut desk.state,
            &self.conn,
            &qh,
            &mut self.queue,
            &mut self.client,
        );
    }
}

/// A key through the key filter, as a keyboard sends one, down and up.
fn presses(desk: &mut Desk, evdev: u32) {
    for state in [
        smithay::backend::input::KeyState::Pressed,
        smithay::backend::input::KeyState::Released,
    ] {
        crate::input::key(
            &mut desk.state,
            smithay::input::keyboard::Keycode::new(evdev + 8),
            state,
            0,
        );
    }
    desk.pump();
}

/// The client asks for a token, with the serial of an event it was given.
fn minted(desk: &mut Desk, serial: Option<u32>) -> String {
    let activation = desk
        .client
        .activation
        .clone()
        .expect("xdg_activation_v1 bound");
    let token = activation.get_activation_token(&desk.qh, ());
    if let Some(serial) = serial {
        let seat = desk.client.seat.clone().expect("wl_seat bound");
        token.set_serial(serial, &seat);
    }
    token.commit();
    frame(desk);
    desk.client
        .tokens
        .last()
        .cloned()
        .expect("the compositor handed the client the token it asked for")
}

fn goes_to(desk: &mut Desk, window: &Window, source: crate::script::FocusSource) {
    desk.state
        .focus_window(window, SERIAL_COUNTER.next_serial(), source);
    frame(desk);
}

/// Two windows of one client, the keyboard on the first.
fn two_windows() -> (Desk, Window, Opened) {
    let (mut desk, working) = working_in(SHIPPED_HEARING_FOCUS, None);
    let asking = desk.open_surface();
    goes_to(&mut desk, &working, crate::script::FocusSource::Script);
    (desk, working, asking)
}

fn urgent(desk: &Desk, opened: &Opened) -> bool {
    desk.state.urgent.contains(&opened.pane.get())
}

/// **Any client can make itself a token, and it is worth nothing**: no
/// serial, or one of no press, such as a keyboard's `enter`. The keyboard
/// stays, and the window is urgent.
#[test]
fn a_token_a_client_mints_itself_does_not_take_the_keyboard() {
    for with_enter in [false, true] {
        let (mut desk, working, asking) = two_windows();
        let serial = with_enter.then_some(desk.client.serial);
        let token = minted(&mut desk, serial);
        activates(&mut desk, &asking.surface, &token);
        assert_eq!(
            desk.state.focused_window(),
            Some(working.clone()),
            "an `enter` serial: {with_enter}: a token the client made for itself took \
             the keyboard"
        );
        assert!(
            urgent(&desk, &asking),
            "an `enter` serial: {with_enter}: the window asked for you and is not urgent"
        );
        typed_into(&mut desk, &working, "a key typed after it went elsewhere");
    }
}

/// **A token with the serial of a key just typed takes the keyboard**, as a
/// link opened from a window does, whichever layout the key was typed under.
#[test]
fn a_token_with_the_serial_of_a_key_just_typed_takes_the_keyboard() {
    for in_russian in [false, true] {
        let (mut desk, _working, asking) = two_windows();
        if in_russian {
            russian(&mut desk.state);
        }
        presses(&mut desk, KEY_A);
        let serial = desk.client.key_serial;
        assert!(serial.is_some(), "the premise: the client was given a key");
        let token = minted(&mut desk, serial);
        activates(&mut desk, &asking.surface, &token);
        assert_eq!(
            desk.state.focused_window(),
            Some(window_of(&desk, asking.pane)),
            "in Russian: {in_russian}: the user's own press did not bring the window forward"
        );
        assert!(
            !urgent(&desk, &asking),
            "it has the keyboard, and is urgent"
        );
    }
}

/// **`focus.activation_timeout` is how long the press is good for**, and `0`
/// is never.
#[test]
fn a_serial_too_old_for_activation_timeout_does_not_take_the_keyboard() {
    for (timeout, waited, takes) in [(2000, 1900, true), (2000, 2100, false), (0, 1, false)] {
        let (mut desk, working, asking) = two_windows();
        desk.state.activation_timeout = Duration::from_millis(timeout);
        presses(&mut desk, KEY_A);
        desk.state.clock.advance(Duration::from_millis(waited));
        let serial = desk.client.key_serial;
        let token = minted(&mut desk, serial);
        activates(&mut desk, &asking.surface, &token);
        let expected = if takes {
            window_of(&desk, asking.pane)
        } else {
            working
        };
        assert_eq!(
            desk.state.focused_window(),
            Some(expected),
            "{waited} ms after the press, with {timeout} ms allowed"
        );
        assert_eq!(urgent(&desk, &asking), !takes, "{waited} of {timeout} ms");
    }
}

/// **Once the user has gone to another client, the first one's press is
/// spent**: by a key there, or by a binding that took them there. A focus
/// nobody asked for, such as the one after a launcher closes, spends nothing.
#[test]
fn a_serial_is_worth_nothing_once_the_user_has_gone_to_another_client() {
    use crate::script::FocusSource;
    for (source, types_there, takes) in [
        (FocusSource::Script, true, false),
        (FocusSource::Binding, false, false),
        (FocusSource::Settle, false, true),
    ] {
        let (mut desk, working, asking) = two_windows();
        let mut other = Other::on(&mut desk);
        goes_to(&mut desk, &working, FocusSource::Script);
        presses(&mut desk, KEY_A);
        let serial = desk.client.key_serial;
        goes_to(&mut desk, &other.window, source);
        if types_there {
            presses(&mut desk, KEY_A);
        }
        other.pump(&mut desk);
        let token = minted(&mut desk, serial);
        activates(&mut desk, &asking.surface, &token);
        let expected = if takes {
            window_of(&desk, asking.pane)
        } else {
            other.window.clone()
        };
        assert_eq!(
            desk.state.focused_window(),
            Some(expected),
            "{source:?}, typing there: {types_there}"
        );
    }
}

/// **A token Solium made needs no serial, and is good as long**: a
/// notification's, or a tray item's.
#[test]
fn a_token_solium_made_takes_the_keyboard_without_a_serial() {
    let (mut desk, _working, asking) = two_windows();
    let token = genuine_token(&mut desk);
    activates(&mut desk, &asking.surface, &token);
    assert_eq!(
        desk.state.focused_window(),
        Some(window_of(&desk, asking.pane))
    );

    let (mut desk, working, asking) = two_windows();
    desk.state.activation_timeout = Duration::ZERO;
    let token = genuine_token(&mut desk);
    std::thread::sleep(Duration::from_millis(2));
    activates(&mut desk, &asking.surface, &token);
    assert_eq!(
        desk.state.focused_window(),
        Some(working),
        "a token older than `activation_timeout` was honoured"
    );
}

/// **A menu of a window without the keyboard does not take it** by a grab: it
/// is dismissed. One of the window that has it opens as it always did.
#[test]
fn a_popup_of_a_window_without_the_keyboard_does_not_grab_it() {
    for focused in [false, true] {
        let (mut desk, working, asking) = two_windows();
        if focused {
            let window = window_of(&desk, asking.pane);
            goes_to(&mut desk, &window, crate::script::FocusSource::Script);
        }
        let compositor = desk.client.compositor.clone().expect("wl_compositor bound");
        let wm_base = desk.client.wm_base.clone().expect("xdg_wm_base bound");
        let seat = desk.client.seat.clone().expect("wl_seat bound");
        let surface = compositor.create_surface(&desk.qh, ());
        let xdg = wm_base.get_xdg_surface(&surface, &desk.qh, ());
        let positioner = wm_base.create_positioner(&desk.qh, ());
        positioner.set_size(32, 32);
        positioner.set_anchor_rect(0, 0, 1, 1);
        let popup = xdg.get_popup(Some(&asking.xdg), &positioner, &desk.qh, ());
        popup.grab(&seat, desk.client.serial);
        surface.commit();
        desk.pump();
        commit_buffer(&desk.client, &desk.qh, &surface, 32, 32);
        frame(&mut desk);
        let on = desk
            .state
            .seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus())
            .map(|surface| surface.id().protocol_id());
        if focused {
            assert_eq!(
                on,
                Some(wayland_client::Proxy::id(&surface).protocol_id()),
                "the focused window's menu did not get the keyboard"
            );
        } else {
            assert_eq!(
                on,
                Some(surface_id(&working)),
                "a menu opened by a window in the background took the keyboard"
            );
        }
    }
}

/// **The window with the keyboard is the one told it is activated**, and the
/// one that lost it is told so.
#[test]
fn the_activated_state_follows_the_keyboard() {
    let (mut desk, working, other) = two_windows();
    let other = window_of(&desk, other.pane);
    let told = |desk: &Desk| {
        assert_eq!(
            desk.state.focused_window().as_ref() == Some(&working),
            in_state(&working, Said::Activated)
        );
        (
            in_state(&working, Said::Activated),
            in_state(&other, Said::Activated),
        )
    };
    assert_eq!(told(&desk), (true, false));
    goes_to(&mut desk, &other, crate::script::FocusSource::Script);
    assert_eq!(told(&desk), (false, true));
    // What the clients were sent, and not only what is pending for them.
    let last = desk
        .client
        .configure_states
        .iter()
        .rev()
        .take(2)
        .map(|(_, states)| states.contains(&(xdg_toplevel::State::Activated as u32)))
        .collect::<Vec<_>>();
    assert!(
        last.contains(&true) && last.contains(&false),
        "the two windows were not both told of the change: {last:?}"
    );
}

/// **A window that opens without the keyboard ends up told it is not
/// activated**, though its first configure, sent before anyone could know,
/// said it was.
#[test]
fn a_window_that_opens_without_the_keyboard_is_not_told_it_is_activated() {
    let (mut desk, working) = working_in_one(false);
    let (parked, _, _) = desk.open();
    frame(&mut desk);
    assert_eq!(
        desk.state.focused_window(),
        Some(working.clone()),
        "the premise: the new window went to a desk nobody is looking at"
    );
    let working_id = working
        .toplevel()
        .map(|toplevel| toplevel.xdg_toplevel().id().protocol_id());
    assert!(
        desk.client
            .configure_states
            .iter()
            .filter(|(id, _)| Some(id.protocol_id()) == working_id)
            .all(|(_, states)| states.contains(&(xdg_toplevel::State::Activated as u32))),
        "the window being typed in was told it is not activated, for a moment"
    );
    assert!(in_state(&working, Said::Activated));
    assert!(
        !in_state(&parked, Said::Activated),
        "a window without the keyboard draws itself as the one you are typing in"
    );
}

/// **A window claimed by its launch's token goes into the slot kept for it**,
/// as one that arrives by its process does, and is not left where it opened
/// beside a hole. In floating, where no layout places it again.
#[test]
fn a_window_claimed_by_its_token_takes_the_slot_kept_for_it() {
    for (key, mode) in [(None, "floating"), (Some("super+t"), "tiling")] {
        let (mut desk, _working) = working_in(SHIPPED_HEARING_FOCUS, key);
        let source = crate::pane::loading_source(None);
        let launched = desk.state.open_loading("app", None, source, None);
        let kept = desk.state.panes.get(launched).expect("its pane").slot();
        let token = desk.state.launch_token(launched);
        let arrived = arrives_activating(&mut desk, &token, Sends::AfterItsFirstFrame);
        assert_eq!(
            desk.state.panes.id_of(&arrived),
            Some(launched),
            "{mode}: the premise: the token claimed the window for its launch"
        );
        desk.state.clock.advance(Duration::from_secs(2));
        let now = desk.state.clock.now();
        desk.state.settle(now);
        frame(&mut desk);
        let client = inner(kept, desk.state.insets_of(launched));
        assert_eq!(
            desk.state.space.element_location(&arrived),
            Some(client.loc),
            "{mode}: the window is drawn somewhere else than the slot {kept:?} kept for it"
        );
        assert_eq!(
            arrived
                .toplevel()
                .and_then(|toplevel| toplevel.with_pending_state(|state| state.size)),
            Some(client.size),
            "{mode}: and was not asked for the slot's size"
        );
    }
}
