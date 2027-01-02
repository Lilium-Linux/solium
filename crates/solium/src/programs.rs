//! A program that moves a pointer and presses keys: `zwlr_virtual_pointer_v1`
//! and `zwp_virtual_keyboard_v1`, for an agent, a test, a remote desktop or an
//! on-screen keyboard.
//!
//! What it sends enters where a device's events do, on the seat it is for, so
//! a click of a program's focuses, drags and presses a scene as a hand's does.
//! It is a seat the configuration lets a program move (`crate::seats`), and no
//! other: a program that asks for one it may not have is given the first it
//! may, so a tool that knows of one seat works on the one made for it. With
//! none, neither protocol is offered.
//!
//! A program is not somebody at the machine. Nothing it does wakes a screen,
//! holds off the idle lock or is one of the escape hatches, and while the
//! session is locked it presses nothing
//! (`state::tests::real_client::lock_focus::seats::a_program_presses_nothing_under_the_lock`).

use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use smithay::backend::input::{Axis, AxisSource, ButtonState, InputEvent, KeyState};
use smithay::input::{
    Seat,
    keyboard::{KeyboardTarget, ModifiersState},
};
use smithay::output::Output;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
    backend::ClientId,
    protocol::{wl_keyboard, wl_pointer, wl_seat::WlSeat},
};
use smithay::utils::{Logical, Rectangle, SERIAL_COUNTER};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::server::{
    zwp_virtual_keyboard_manager_v1::{self as keyboard_manager, ZwpVirtualKeyboardManagerV1},
    zwp_virtual_keyboard_v1::{self as virtual_keyboard, ZwpVirtualKeyboardV1},
};
use wayland_protocols_wlr::virtual_pointer::v1::server::{
    zwlr_virtual_pointer_manager_v1::{self as pointer_manager, ZwlrVirtualPointerManagerV1},
    zwlr_virtual_pointer_v1::{self as virtual_pointer, ZwlrVirtualPointerV1},
};

use crate::state::Solium;
use crate::synth::{self, Synthetic};

/// A keymap longer than this is not one.
const KEYMAP_MAX: u32 = 4 << 20;

/// Whether the two are offered: some seat may be moved by a program.
#[derive(Clone, Debug, Default)]
pub(crate) struct Offered(Arc<AtomicBool>);

impl Offered {
    pub(crate) fn set(&self, offered: bool) {
        self.0.store(offered, Ordering::Relaxed);
    }

    fn on(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The two globals, seen only while they are offered.
pub(crate) fn offer(display: &DisplayHandle) -> Offered {
    let offered = Offered::default();
    display.create_global::<Solium, ZwlrVirtualPointerManagerV1, _>(2, offered.clone());
    display.create_global::<Solium, ZwpVirtualKeyboardManagerV1, _>(1, offered.clone());
    offered
}

/// Whose hands a program's are: a seat's name, and `None` for the first's.
/// Nothing at all when there is no seat it may move.
pub(crate) type Whose = Option<Option<String>>;

/// One virtual pointer.
#[derive(Debug)]
pub(crate) struct Pointer {
    whose: Whose,
    pid: Option<u32>,
    /// The monitor its absolute positions are of; none, all of them.
    output: Option<Output>,
    held: Mutex<PointerHeld>,
}

#[derive(Debug, Default)]
struct PointerHeld {
    buttons: Vec<u32>,
    scroll: Scroll,
}

/// What one frame scrolls by.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Scroll {
    amount: (f64, f64),
    v120: Option<(f64, f64)>,
    source: Option<AxisSource>,
    any: bool,
}

impl Scroll {
    fn add(&mut self, axis: Axis, amount: f64, steps: Option<i32>) {
        self.any = true;
        let on = |pair: &mut (f64, f64), by: f64| match axis {
            Axis::Horizontal => pair.0 += by,
            Axis::Vertical => pair.1 += by,
        };
        on(&mut self.amount, amount);
        if let Some(steps) = steps {
            on(
                self.v120.get_or_insert((0.0, 0.0)),
                f64::from(steps) * 120.0,
            );
        }
    }
}

/// One virtual keyboard.
#[derive(Debug)]
pub(crate) struct Keyboard {
    whose: Whose,
    pid: Option<u32>,
    held: Mutex<KeyboardHeld>,
}

#[derive(Debug, Default)]
struct KeyboardHeld {
    keys: Vec<u32>,
    /// Whether it gave the seat a keymap, which goes with it.
    keymap: bool,
    /// Whether what it holds was handed back by an input method, past the
    /// seat, and so is let go the same way.
    handed_back: bool,
}

fn lock<T>(held: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

fn axis(value: WEnum<wl_pointer::Axis>) -> Option<Axis> {
    match value.into_result().ok()? {
        wl_pointer::Axis::HorizontalScroll => Some(Axis::Horizontal),
        wl_pointer::Axis::VerticalScroll => Some(Axis::Vertical),
        _ => None,
    }
}

/// The modifiers of a mask, by the bits every keymap has them at.
fn modifiers(depressed: u32, locked: u32) -> ModifiersState {
    let all = depressed | locked;
    ModifiersState {
        shift: all & 1 != 0,
        caps_lock: locked & 2 != 0,
        ctrl: all & 4 != 0,
        alt: all & 8 != 0,
        num_lock: locked & 16 != 0,
        logo: all & 64 != 0,
        iso_level3_shift: all & 128 != 0,
        ..ModifiersState::default()
    }
}

impl Solium {
    /// Whose hands a program that names `seat` moves.
    /// `state::tests::real_client::lock_focus::seats::a_program_is_given_the_seat_made_for_it`.
    fn program_seat(&self, seat: Option<&WlSeat>) -> Whose {
        let named = seat.and_then(Seat::<Self>::from_resource);
        self.seats.for_programs(named.as_ref(), &self.seat)
    }

    /// The process of a client given a seat's pointer or keyboard, now a mover
    /// of that seat: what it starts is that seat's.
    fn program_of(&mut self, client: &Client, whose: &Whose) -> Option<u32> {
        let credentials = client.get_credentials(&self.display_handle).ok()?;
        let pid = u32::try_from(credentials.pid).ok()?;
        self.program_has(Some(pid), whose, true);
        Some(pid)
    }

    fn program_has(&mut self, pid: Option<u32>, whose: &Whose, on: bool) {
        if let (Some(pid), Some(Some(name))) = (pid, whose) {
            self.program_moves(pid, name, on);
        }
    }

    /// `run` with the program's seat acting, and nothing when it may not.
    fn as_program(&mut self, whose: &Whose, run: impl FnOnce(&mut Self)) {
        let Some(whose) = whose else {
            return;
        };
        if !self.seats.lets_programs(whose.as_deref()) {
            return;
        }
        self.seats.program = true;
        match whose {
            None => run(self),
            Some(name) => {
                if let Some(at) = self.seats.named(name) {
                    self.seat_moved(at);
                    self.as_seat(at, run);
                }
            }
        }
        self.seats.program = false;
    }

    pub(crate) fn program_event(&mut self, whose: &Whose, event: InputEvent<Synthetic>) {
        self.as_program(whose, |state| {
            crate::input::deliver(state, Rectangle::default(), event);
        });
    }

    /// The rectangle a virtual pointer's absolute positions are of.
    fn program_region(&self, output: Option<&Output>) -> Option<Rectangle<f64, Logical>> {
        let of = |output: &Output| self.space.output_geometry(output);
        match output {
            Some(output) => of(output),
            None => self.space.outputs().filter_map(of).reduce(Rectangle::merge),
        }
        .map(|region| region.to_f64())
    }
}

impl GlobalDispatch<ZwlrVirtualPointerManagerV1, Offered> for Solium {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrVirtualPointerManagerV1>,
        _offered: &Offered,
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(_client: Client, offered: &Offered) -> bool {
        offered.on()
    }
}

impl Dispatch<ZwlrVirtualPointerManagerV1, ()> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        _manager: &ZwlrVirtualPointerManagerV1,
        request: pointer_manager::Request,
        (): &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let (seat, output, id) = match request {
            pointer_manager::Request::CreateVirtualPointer { seat, id } => (seat, None, id),
            pointer_manager::Request::CreateVirtualPointerWithOutput { seat, output, id } => {
                (seat, output, id)
            }
            _ => return,
        };
        let whose = state.program_seat(seat.as_ref());
        data_init.init(
            id,
            Pointer {
                pid: state.program_of(client, &whose),
                whose,
                output: output.as_ref().and_then(Output::from_resource),
                held: Mutex::default(),
            },
        );
    }
}

impl Dispatch<ZwlrVirtualPointerV1, Pointer> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ZwlrVirtualPointerV1,
        request: virtual_pointer::Request,
        pointer: &Pointer,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        use virtual_pointer::Request;
        let locked = state.lock.is_some();
        match request {
            Request::Motion { time, dx, dy } if !locked => {
                state.program_event(&pointer.whose, synth::motion((dx, dy).into(), time));
            }
            Request::MotionAbsolute {
                time,
                x,
                y,
                x_extent,
                y_extent,
            } if !locked && x_extent > 0 && y_extent > 0 => {
                let Some(region) = state.program_region(pointer.output.as_ref()) else {
                    return;
                };
                let to = region.loc
                    + smithay::utils::Point::from((
                        region.size.w * f64::from(x) / f64::from(x_extent),
                        region.size.h * f64::from(y) / f64::from(y_extent),
                    ));
                state.as_program(&pointer.whose, |state| {
                    // Where it is, and not where a warp's picture has got to.
                    state.flight = None;
                    let delta = to - synth::current(state);
                    crate::input::deliver(state, Rectangle::default(), synth::motion(delta, time));
                });
            }
            Request::Button {
                time,
                button,
                state: way,
            } => {
                let pressed = way == WEnum::Value(wl_pointer::ButtonState::Pressed);
                {
                    let held = &mut lock(&pointer.held).buttons;
                    let was = held.contains(&button);
                    if pressed == was || (pressed && locked) {
                        return;
                    }
                    if pressed {
                        held.push(button);
                    } else {
                        held.retain(|each| *each != button);
                    }
                }
                let way = if pressed {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                };
                state.program_event(&pointer.whose, synth::button(button, way, time));
            }
            Request::Axis {
                axis: on, value, ..
            } => match axis(on) {
                Some(on) => lock(&pointer.held).scroll.add(on, value, None),
                None => resource.post_error(virtual_pointer::Error::InvalidAxis, "no such axis"),
            },
            Request::AxisDiscrete {
                axis: on,
                value,
                discrete,
                ..
            } => match axis(on) {
                Some(on) => lock(&pointer.held).scroll.add(on, value, Some(discrete)),
                None => resource.post_error(virtual_pointer::Error::InvalidAxis, "no such axis"),
            },
            Request::AxisStop { axis: on, .. } => {
                if let Some(on) = axis(on) {
                    lock(&pointer.held).scroll.add(on, 0.0, None);
                }
            }
            Request::AxisSource { axis_source } => {
                let source = match axis_source.into_result() {
                    Ok(wl_pointer::AxisSource::Wheel) => AxisSource::Wheel,
                    Ok(wl_pointer::AxisSource::Finger) => AxisSource::Finger,
                    Ok(wl_pointer::AxisSource::Continuous) => AxisSource::Continuous,
                    Ok(wl_pointer::AxisSource::WheelTilt) => AxisSource::WheelTilt,
                    _ => {
                        resource.post_error(
                            virtual_pointer::Error::InvalidAxisSource,
                            "no such axis source",
                        );
                        return;
                    }
                };
                lock(&pointer.held).scroll.source = Some(source);
            }
            Request::Frame => {
                let scroll = std::mem::take(&mut lock(&pointer.held).scroll);
                if scroll.any && !locked {
                    let source = scroll.source.unwrap_or(if scroll.v120.is_some() {
                        AxisSource::Wheel
                    } else {
                        AxisSource::Continuous
                    });
                    let time = u32::try_from(state.clock.now().as_millis()).unwrap_or(u32::MAX);
                    state.program_event(
                        &pointer.whose,
                        synth::scroll(scroll.amount, scroll.v120, source, time),
                    );
                }
            }
            _ => {}
        }
    }

    /// A button it held is let go with it: a program that dies in a drag does
    /// not leave the window on the pointer.
    fn destroyed(
        state: &mut Self,
        _client: ClientId,
        _resource: &ZwlrVirtualPointerV1,
        pointer: &Pointer,
    ) {
        state.program_has(pointer.pid, &pointer.whose, false);
        let held = std::mem::take(&mut lock(&pointer.held).buttons);
        let time = u32::try_from(state.clock.now().as_millis()).unwrap_or(u32::MAX);
        for button in held {
            state.program_event(
                &pointer.whose,
                synth::button(button, ButtonState::Released, time),
            );
        }
    }
}

impl GlobalDispatch<ZwpVirtualKeyboardManagerV1, Offered> for Solium {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpVirtualKeyboardManagerV1>,
        _offered: &Offered,
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(_client: Client, offered: &Offered) -> bool {
        offered.on()
    }
}

impl Dispatch<ZwpVirtualKeyboardManagerV1, ()> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        _manager: &ZwpVirtualKeyboardManagerV1,
        request: keyboard_manager::Request,
        (): &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let keyboard_manager::Request::CreateVirtualKeyboard { seat, id } = request {
            let whose = state.program_seat(Some(&seat));
            data_init.init(
                id,
                Keyboard {
                    pid: state.program_of(client, &whose),
                    whose,
                    held: Mutex::default(),
                },
            );
        }
    }
}

/// The keymap a client handed over, as text.
fn keymap_of(fd: OwnedFd, size: u32) -> Option<String> {
    use std::os::unix::fs::FileExt as _;
    if size == 0 || size > KEYMAP_MAX {
        return None;
    }
    // Read and never mapped: a client that cuts its file short under a mapping
    // takes the compositor with it.
    let file = std::fs::File::from(fd);
    // A pipe would be waited for; a file answers now.
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = vec![0; size as usize];
    file.read_exact_at(&mut text, 0).ok()?;
    let end = text
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(text.len());
    text.truncate(end);
    String::from_utf8(text).ok()
}

impl Dispatch<ZwpVirtualKeyboardV1, Keyboard> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &ZwpVirtualKeyboardV1,
        request: virtual_keyboard::Request,
        keyboard: &Keyboard,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        use virtual_keyboard::Request;
        let locked = state.lock.is_some();
        match request {
            // The seat's own while this keyboard is there: one that types what
            // no layout has sends the symbols as a keymap of its own.
            // Not an input method's that hands keys back: the keymap it sends
            // is the one it was given with them.
            Request::Keymap { format, fd, size } if !locked && !state.forwards_keys(resource) => {
                if format != wl_keyboard::KeymapFormat::XkbV1 as u32 {
                    return;
                }
                let Some(text) = keymap_of(fd, size) else {
                    tracing::warn!("a virtual keyboard's keymap could not be read");
                    return;
                };
                let mut taken = false;
                state.as_program(&keyboard.whose, |state| {
                    let Some(handle) = state.seat.get_keyboard() else {
                        return;
                    };
                    match handle.set_keymap_from_string(state, text) {
                        Ok(()) => taken = true,
                        Err(err) => tracing::warn!(?err, "a virtual keyboard's keymap"),
                    }
                });
                if taken {
                    lock(&keyboard.held).keymap = true;
                }
            }
            Request::Key {
                time,
                key,
                state: way,
            } => {
                let pressed = way == wl_keyboard::KeyState::Pressed as u32;
                {
                    let held = &mut lock(&keyboard.held).keys;
                    let was = held.contains(&key);
                    if pressed == was || (pressed && locked) {
                        return;
                    }
                    if pressed {
                        held.push(key);
                    } else {
                        held.retain(|each| *each != key);
                    }
                }
                // A key handed back goes to the application and no further:
                // not to the bindings, the seat's modifiers or the grab.
                // `input_method::tests::a_grab_takes_the_keys_and_what_it_hands_back_reaches_the_field_once`.
                if state.forwards_keys(resource) {
                    lock(&keyboard.held).handed_back = true;
                    let way = if pressed {
                        wl_keyboard::KeyState::Pressed
                    } else {
                        wl_keyboard::KeyState::Released
                    };
                    state.forward_key(key, way, time);
                    return;
                }
                let way = if pressed {
                    KeyState::Pressed
                } else {
                    KeyState::Released
                };
                state.program_event(&keyboard.whose, synth::key_event(key, way, time));
            }
            Request::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
            } if !locked => {
                if state.forwards_keys(resource) {
                    state.forward_modifiers(mods_depressed, mods_latched, mods_locked, group);
                    return;
                }
                state.as_program(&keyboard.whose, |state| {
                    let Some(handle) = state.seat.get_keyboard() else {
                        return;
                    };
                    let asked = modifiers(mods_depressed | mods_latched, mods_locked);
                    if handle.set_modifier_state(asked) == 0 {
                        return;
                    }
                    if let Some(focus) = handle.current_focus() {
                        KeyboardTarget::modifiers(
                            &focus,
                            &state.seat.clone(),
                            state,
                            handle.modifier_state(),
                            SERIAL_COUNTER.next_serial(),
                        );
                    }
                });
            }
            _ => {}
        }
    }

    /// The keys it held come up, and the seat has the session's keymap again.
    fn destroyed(
        state: &mut Self,
        _client: ClientId,
        _resource: &ZwpVirtualKeyboardV1,
        keyboard: &Keyboard,
    ) {
        state.program_has(keyboard.pid, &keyboard.whose, false);
        let (keys, keymap, handed_back) = {
            let mut held = lock(&keyboard.held);
            (
                std::mem::take(&mut held.keys),
                held.keymap,
                held.handed_back,
            )
        };
        let time = u32::try_from(state.clock.now().as_millis()).unwrap_or(u32::MAX);
        for key in keys {
            if handed_back {
                state.forward_key(key, wl_keyboard::KeyState::Released, time);
                continue;
            }
            state.program_event(
                &keyboard.whose,
                synth::key_event(key, KeyState::Released, time),
            );
        }
        if keymap {
            let session = state.keymap.clone().unwrap_or_default();
            state.as_program(&keyboard.whose, |state| {
                if let Some(handle) = state.seat.get_keyboard()
                    && let Err(err) = handle.set_xkb_config(state, session.config())
                {
                    tracing::warn!(?err, "the session's keymap again");
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frames_scroll_is_all_of_it_at_once() {
        let mut scroll = Scroll::default();
        scroll.add(Axis::Vertical, 15.0, Some(1));
        scroll.add(Axis::Vertical, 15.0, Some(1));
        scroll.add(Axis::Horizontal, -4.0, None);
        assert_eq!(scroll.amount, (-4.0, 30.0));
        assert_eq!(scroll.v120, Some((0.0, 240.0)));
    }

    #[test]
    fn a_keymap_is_read_to_its_end_and_a_pipe_is_not_waited_for() {
        use std::io::Write as _;
        let path = std::env::temp_dir().join(format!("solium-keymap-{}", std::process::id()));
        let mut file = std::fs::File::create(&path).expect("a file");
        file.write_all(b"xkb_keymap {}\0").expect("written");
        let open = || OwnedFd::from(std::fs::File::open(&path).expect("open"));
        assert_eq!(keymap_of(open(), 14).as_deref(), Some("xkb_keymap {}"));
        assert_eq!(keymap_of(open(), 15), None, "shorter than it says");
        let _ = std::fs::remove_file(&path);
        let (pipe, _writer) = std::io::pipe().expect("a pipe");
        assert_eq!(keymap_of(pipe.into(), 14), None);
    }
}
