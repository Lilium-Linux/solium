//! Synthetic input, for exercising the input path without a hand on a mouse.
//!
//! `input::handle` is generic over `InputBackend` precisely so that libinput
//! and winit cannot drift apart. This is a third implementation of that trait
//! whose events come from a script rather than from hardware — so a drag can
//! be *run*, through the real grab, the real hit-testing and the real layout
//! scripts, on a machine with nobody sitting at it.
//!
//! This exists because it was missing. Two bugs shipped in the drag path in
//! three commits, and the second one deadlocked a compositor holding the
//! screen. Neither could be reproduced without a physical mouse, and a path
//! that can only be tested by a person is a path that will be tested rarely
//! and late.
//!
//! Deliberately not a general robot: it drives the pointer, because that is
//! what could not be reached, and keys by name for `SOLIUM_KEY_AT`, because
//! `SOLIUM_TRIGGER_AT` runs a binding and a key that xkb itself acts on --
//! Caps Lock, a layout switch -- is not one.
//! `tests::a_scripted_key_is_pressed_through_the_real_input_path_with_russian_active`.

use smithay::{
    backend::input::{
        ButtonState, Device, DeviceCapability, Event, InputBackend, InputEvent, KeyState,
        KeyboardKeyEvent, Keycode, PointerButtonEvent, PointerMotionEvent, UnusedEvent,
    },
    input::keyboard::xkb,
    utils::{Logical, Point, Rectangle},
};

use std::time::Duration;

use solium_animation::Curve;

use crate::state::Solium;

/// A backend that no hardware is behind.
#[derive(Debug)]
pub(crate) struct Synthetic;

#[derive(Debug, PartialEq, Eq, Hash)]
pub(crate) struct SynthDevice;

impl Device for SynthDevice {
    fn id(&self) -> String {
        "synthetic".to_owned()
    }
    fn name(&self) -> String {
        "synthetic pointer".to_owned()
    }
    fn has_capability(&self, capability: DeviceCapability) -> bool {
        capability == DeviceCapability::Pointer
    }
    fn usb_id(&self) -> Option<(u32, u32)> {
        None
    }
    fn syspath(&self) -> Option<std::path::PathBuf> {
        None
    }
}

/// A relative motion, the shape a real mouse reports.
#[derive(Debug)]
pub(crate) struct Motion {
    delta: Point<f64, Logical>,
    time: u64,
}

impl Event<Synthetic> for Motion {
    fn time(&self) -> u64 {
        self.time
    }
    fn device(&self) -> SynthDevice {
        SynthDevice
    }
}

impl PointerMotionEvent<Synthetic> for Motion {
    fn delta_x(&self) -> f64 {
        self.delta.x
    }
    fn delta_y(&self) -> f64 {
        self.delta.y
    }
    fn delta_x_unaccel(&self) -> f64 {
        self.delta.x
    }
    fn delta_y_unaccel(&self) -> f64 {
        self.delta.y
    }
}

#[derive(Debug)]
pub(crate) struct Button {
    button: u32,
    state: ButtonState,
    time: u64,
}

impl Event<Synthetic> for Button {
    fn time(&self) -> u64 {
        self.time
    }
    fn device(&self) -> SynthDevice {
        SynthDevice
    }
}

impl PointerButtonEvent<Synthetic> for Button {
    fn button_code(&self) -> u32 {
        self.button
    }
    fn state(&self) -> ButtonState {
        self.state
    }
}

/// A mouse moved and a button pressed, for the test of which events ask for a
/// frame: `crate::tty::tests::a_mouses_movement_asks_for_its_own_frame_and_no_other_event_does`.
#[cfg(test)]
pub(crate) fn events_for_test() -> [InputEvent<Synthetic>; 2] {
    [
        InputEvent::PointerMotion {
            event: Motion {
                delta: (1.0, 0.0).into(),
                time: 0,
            },
        },
        InputEvent::PointerButton {
            event: Button {
                button: 0x110,
                state: ButtonState::Pressed,
                time: 0,
            },
        },
    ]
}

/// One key going down or up, by xkb keycode, the shape both real backends
/// report.
#[derive(Debug)]
pub(crate) struct Key {
    code: Keycode,
    state: KeyState,
    time: u64,
}

impl Event<Synthetic> for Key {
    fn time(&self) -> u64 {
        self.time
    }
    fn device(&self) -> SynthDevice {
        SynthDevice
    }
}

impl KeyboardKeyEvent<Synthetic> for Key {
    fn key_code(&self) -> Keycode {
        self.code
    }
    fn state(&self) -> KeyState {
        self.state
    }
    fn count(&self) -> u32 {
        u32::from(self.state == KeyState::Pressed)
    }
}

/// One scroll: a wheel's turn, in v120 steps on each axis, or a touchpad's,
/// which has no steps.
#[derive(Debug)]
pub(crate) struct Axis {
    /// The steps on each axis, from a wheel; a touchpad sends none.
    v120: Option<(f64, f64)>,
    /// How far it scrolled on each axis, in Wayland's units.
    amount: (f64, f64),
    source: smithay::backend::input::AxisSource,
    time: u64,
}

impl Event<Synthetic> for Axis {
    fn time(&self) -> u64 {
        self.time
    }
    fn device(&self) -> SynthDevice {
        SynthDevice
    }
}

impl smithay::backend::input::PointerAxisEvent<Synthetic> for Axis {
    fn amount(&self, axis: smithay::backend::input::Axis) -> Option<f64> {
        Some(match axis {
            smithay::backend::input::Axis::Horizontal => self.amount.0,
            smithay::backend::input::Axis::Vertical => self.amount.1,
        })
    }
    fn amount_v120(&self, axis: smithay::backend::input::Axis) -> Option<f64> {
        self.v120.map(|(horizontal, vertical)| match axis {
            smithay::backend::input::Axis::Horizontal => horizontal,
            smithay::backend::input::Axis::Vertical => vertical,
        })
    }
    fn source(&self) -> smithay::backend::input::AxisSource {
        self.source
    }
    fn relative_direction(
        &self,
        _axis: smithay::backend::input::Axis,
    ) -> smithay::backend::input::AxisRelativeDirection {
        smithay::backend::input::AxisRelativeDirection::Identical
    }
}

/// One finger on a touchscreen, at a point of the region it is glued to.
#[derive(Debug)]
pub(crate) struct Touch {
    at: Point<f64, Logical>,
    time: u64,
    slot: u32,
}

impl Event<Synthetic> for Touch {
    fn time(&self) -> u64 {
        self.time
    }
    fn device(&self) -> SynthDevice {
        SynthDevice
    }
}

impl smithay::backend::input::TouchEvent<Synthetic> for Touch {
    fn slot(&self) -> smithay::backend::input::TouchSlot {
        Some(self.slot).into()
    }
}

impl smithay::backend::input::AbsolutePositionEvent<Synthetic> for Touch {
    fn x(&self) -> f64 {
        self.at.x
    }
    fn y(&self) -> f64 {
        self.at.y
    }
    fn x_transformed(&self, _width: i32) -> f64 {
        self.at.x
    }
    fn y_transformed(&self, _height: i32) -> f64 {
        self.at.y
    }
}

impl smithay::backend::input::TouchDownEvent<Synthetic> for Touch {}

impl smithay::backend::input::TouchUpEvent<Synthetic> for Touch {}

impl smithay::backend::input::TouchMotionEvent<Synthetic> for Touch {}

impl smithay::backend::input::TouchFrameEvent<Synthetic> for Touch {}

impl smithay::backend::input::TouchCancelEvent<Synthetic> for Touch {}

impl InputBackend for Synthetic {
    type Device = SynthDevice;
    type KeyboardKeyEvent = Key;
    type PointerAxisEvent = Axis;
    type PointerButtonEvent = Button;
    type PointerMotionEvent = Motion;
    type PointerMotionAbsoluteEvent = UnusedEvent;
    type GestureSwipeBeginEvent = UnusedEvent;
    type GestureSwipeUpdateEvent = UnusedEvent;
    type GestureSwipeEndEvent = UnusedEvent;
    type GesturePinchBeginEvent = UnusedEvent;
    type GesturePinchUpdateEvent = UnusedEvent;
    type GesturePinchEndEvent = UnusedEvent;
    type GestureHoldBeginEvent = UnusedEvent;
    type GestureHoldEndEvent = UnusedEvent;
    type TouchDownEvent = Touch;
    type TouchUpEvent = Touch;
    type TouchMotionEvent = Touch;
    type TouchCancelEvent = Touch;
    type TouchFrameEvent = Touch;
    type TabletToolAxisEvent = UnusedEvent;
    type TabletToolProximityEvent = UnusedEvent;
    type TabletToolTipEvent = UnusedEvent;
    type TabletToolButtonEvent = UnusedEvent;
    type SwitchToggleEvent = UnusedEvent;
    type SpecialEvent = UnusedEvent;
}

/// A program's motion, button, scroll and key (`crate::programs`), its times
/// in the milliseconds the protocols count in.
pub(crate) fn motion(delta: Point<f64, Logical>, ms: u32) -> InputEvent<Synthetic> {
    InputEvent::PointerMotion {
        event: Motion {
            delta,
            time: u64::from(ms) * 1000,
        },
    }
}

pub(crate) fn button(button: u32, state: ButtonState, ms: u32) -> InputEvent<Synthetic> {
    InputEvent::PointerButton {
        event: Button {
            button,
            state,
            time: u64::from(ms) * 1000,
        },
    }
}

pub(crate) fn scroll(
    amount: (f64, f64),
    v120: Option<(f64, f64)>,
    source: smithay::backend::input::AxisSource,
    ms: u32,
) -> InputEvent<Synthetic> {
    InputEvent::PointerAxis {
        event: Axis {
            v120,
            amount,
            source,
            time: u64::from(ms) * 1000,
        },
    }
}

/// `code` is evdev's, as the protocol has it.
pub(crate) fn key_event(code: u32, state: KeyState, ms: u32) -> InputEvent<Synthetic> {
    InputEvent::Keyboard {
        event: Key {
            code: code.saturating_add(8).into(),
            state,
            time: u64::from(ms) * 1000,
        },
    }
}

/// A drag, run through the real input path from press to release.
///
/// Motion is delivered in steps rather than as one jump, because that is what
/// a mouse does and because a grab that only works for a single large delta is
/// not a working grab.
pub(crate) fn drag(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    from: Option<Point<f64, Logical>>,
    to: Point<f64, Logical>,
    steps: u32,
    button: u32,
) {
    let steps = steps.max(1);
    let mut time = 0_u64;
    let tick = |time: &mut u64| {
        *time += 8_000;
        *time
    };

    // Put the pointer on the target first. Relative motion has no absolute
    // form, so getting somewhere means moving there from wherever it is.
    // With no start, the drag starts wherever that is.
    let start = current(state);
    let from = from.unwrap_or(start);
    send_motion(state, region, from - start, tick(&mut time));

    send_button(state, region, button, ButtonState::Pressed, tick(&mut time));

    let span = to - from;
    for step in 1..=steps {
        let progress = f64::from(step) / f64::from(steps);
        let previous = f64::from(step - 1) / f64::from(steps);
        let delta = (
            span.x * (progress - previous),
            span.y * (progress - previous),
        );
        send_motion(state, region, delta.into(), tick(&mut time));
    }

    send_button(
        state,
        region,
        button,
        ButtonState::Released,
        tick(&mut time),
    );
}

/// [`drag`] of `route`, with the keys it holds (as [`key`] takes them,
/// `super` for the drag modifier) down for the whole of it: pressed before the
/// button and let go after it, as a hand does. Empty holds nothing.
pub(crate) fn drag_holding(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    route: &crate::dev::Route,
    steps: u32,
) {
    let held = route.held.as_str();
    let codes = codes(state, held);
    let mut at = 0_u64;
    let mut send = |state: &mut Solium, code: Keycode, key_state: KeyState| {
        at += 4_000;
        crate::input::handle::<Synthetic>(
            state,
            region,
            InputEvent::Keyboard {
                event: Key {
                    code,
                    state: key_state,
                    time: at,
                },
            },
        );
    };
    for &code in codes.iter().flatten() {
        send(state, code, KeyState::Pressed);
    }
    let from = route.from.map(Point::from);
    drag(
        state,
        region,
        from,
        route.to.into(),
        steps,
        route.button.code(),
    );
    for &code in codes.iter().flatten().rev() {
        send(state, code, KeyState::Released);
    }
    // Where it ended, which is not `to` when something held the pointer: a
    // locked one stays put (#427).
    tracing::info!(at = ?current(state), "scripted drag ended");
}

/// A drag or a pointer move spread over time (#498): the pointer travels
/// from its start to its end on an `inOutCubic` path, sent to where the path
/// is each time it is told the time -- once a frame -- as a hand moves a
/// mouse, rather than all at once. A drag presses its button at the start and
/// lets go at the end, with the keys it holds down around that; a
/// move presses no button. `SOLIUM_DRAG_AT` and `SOLIUM_MOVE_AT` with a `~`.
/// `tests::a_paced_drag_travels_its_path_a_step_a_frame_and_lets_go_at_its_end`.
#[derive(Debug)]
pub(crate) struct Journey {
    start: Duration,
    over: Duration,
    from: Point<f64, Logical>,
    to: Point<f64, Logical>,
    button: Option<u32>,
    held: Vec<Keycode>,
}

impl Journey {
    /// One begun at `now`, from `route`: the keys it holds down, the pointer
    /// put on its start (left where it is when it has none), and for a drag
    /// (`press`) its button down.
    pub(crate) fn begin(
        state: &mut Solium,
        region: Rectangle<i32, Logical>,
        now: Duration,
        route: &crate::dev::Route,
        press: bool,
    ) -> Self {
        let time = micros(now);
        let held = codes(state, &route.held).unwrap_or_default();
        for &code in &held {
            send_key(state, region, code, KeyState::Pressed, time);
        }
        let at = current(state);
        let from = route.from.map_or(at, Point::from);
        if from != at {
            send_motion(state, region, from - at, time);
        }
        let button = press.then(|| route.button.code());
        if let Some(button) = button {
            send_button(state, region, button, ButtonState::Pressed, time);
        }
        Self {
            start: now,
            over: route.over,
            from,
            to: route.to.into(),
            button,
            held,
        }
    }

    /// The pointer sent to where the path is at `now`, and whether the
    /// journey is over. At its end the pointer is on `to` exactly, and the
    /// button and then the keys come up.
    pub(crate) fn step(
        &self,
        state: &mut Solium,
        region: Rectangle<i32, Logical>,
        now: Duration,
    ) -> bool {
        let progress = if self.over.is_zero() {
            1.0
        } else {
            (now.saturating_sub(self.start).as_secs_f64() / self.over.as_secs_f64()).min(1.0)
        };
        let along = Curve::InOutCubic.at(progress);
        let target = self.from + (self.to - self.from).upscale(along);
        let time = micros(now);
        let delta = target - current(state);
        if delta != Point::default() {
            send_motion(state, region, delta, time);
        }
        if progress < 1.0 {
            return false;
        }
        if let Some(button) = self.button {
            send_button(state, region, button, ButtonState::Released, time);
        }
        for &code in self.held.iter().rev() {
            send_key(state, region, code, KeyState::Released, time);
        }
        // Where it ended, which is not `to` when something held the pointer.
        tracing::info!(at = ?current(state), "scripted journey ended");
        true
    }
}

/// A moment on the compositor's clock, in the microseconds an event carries.
fn micros(at: Duration) -> u64 {
    u64::try_from(at.as_micros()).unwrap_or(u64::MAX)
}

/// One key down or up, through the real input path.
fn send_key(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    code: Keycode,
    key_state: KeyState,
    time: u64,
) {
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::Keyboard {
            event: Key {
                code,
                state: key_state,
                time,
            },
        },
    );
}

/// The keycodes of a combination, as [`key`] finds them, or `None` when the
/// keymap has no key for one of its names (and says so).
fn codes(state: &mut Solium, combo: &str) -> Option<Vec<Keycode>> {
    let mut codes = Vec::new();
    for name in combo
        .split('+')
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        let name = match name.to_ascii_lowercase().as_str() {
            "shift" => "Shift_L".to_owned(),
            "ctrl" | "control" => "Control_L".to_owned(),
            "alt" => "Alt_L".to_owned(),
            "super" | "logo" => "Super_L".to_owned(),
            _ => name.to_owned(),
        };
        let keysym = xkb::keysym_from_name(&name, xkb::KEYSYM_CASE_INSENSITIVE);
        let Some(code) = (keysym.raw() != 0)
            .then(|| crate::keymap::keycode_of(state, keysym))
            .flatten()
        else {
            tracing::warn!(
                combo,
                key = name,
                "no key in this keymap types that, so nothing was pressed"
            );
            return None;
        };
        codes.push(code);
    }
    Some(codes)
}

/// Press a key combination and let it go, through the real input path:
/// each key down in the order written, then up in reverse, as fingers do.
/// `combo` is keysym names joined by `+`, as `SOLIUM_KEY_AT` takes them:
/// `caps_lock`, `shift+alt_l`, `super+return`; `shift`, `ctrl`, `alt` and
/// `super` are the left-hand keys. Each name is found in the live keymap, in
/// any of its layouts, so the key is the one a person would press whichever
/// layout is live. A name the keymap has no key for presses nothing, and
/// says so. `time` is the moment, in milliseconds, of the first press.
/// `tests::a_scripted_key_is_pressed_through_the_real_input_path_with_russian_active`.
pub(crate) fn key(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    combo: &str,
    time: u64,
) -> bool {
    let Some(codes) = codes(state, combo) else {
        return false;
    };
    let mut at = time * 1000;
    let mut send = |state: &mut Solium, code: Keycode, key_state: KeyState| {
        at += 8_000;
        crate::input::handle::<Synthetic>(
            state,
            region,
            InputEvent::Keyboard {
                event: Key {
                    code,
                    state: key_state,
                    time: at,
                },
            },
        );
    };
    for &code in &codes {
        send(state, code, KeyState::Pressed);
    }
    for &code in codes.iter().rev() {
        send(state, code, KeyState::Released);
    }
    true
}

pub(crate) fn current(state: &Solium) -> Point<f64, Logical> {
    state
        .seat
        .get_pointer()
        .map(|pointer| pointer.current_location())
        .unwrap_or_default()
}

/// One relative motion, through the real input path.
pub(crate) fn send_motion(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    delta: Point<f64, Logical>,
    time: u64,
) {
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::PointerMotion {
            event: Motion { delta, time },
        },
    );
}

/// One button press or release, through the real input path.
pub(crate) fn send_button(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    button: u32,
    button_state: ButtonState,
    time: u64,
) {
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::PointerButton {
            event: Button {
                button,
                state: button_state,
                time,
            },
        },
    );
}

/// One wheel turn, through the real input path, in v120 steps.
/// `state::tests::real_client::reflow_on_close::hosted::the_wheel_over_a_scene_reaches_it`.
#[cfg(test)]
pub(crate) fn send_axis(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    v120: (f64, f64),
    time: u64,
) {
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::PointerAxis {
            event: Axis {
                v120: Some(v120),
                amount: (v120.0 / 8.0, v120.1 / 8.0),
                source: smithay::backend::input::AxisSource::Wheel,
                time,
            },
        },
    );
}

/// One touchpad scroll, through the real input path: `amount` on each axis,
/// in Wayland's units, with no steps, as libinput reports two fingers moving.
/// The fingers lifting are a scroll of `(0.0, 0.0)`.
/// `state::tests::real_client::reflow_on_close::hosted::a_touchpad_scroll_reaches_a_scene_in_pixels_and_its_end_does_not`.
#[cfg(test)]
pub(crate) fn send_finger_scroll(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    amount: (f64, f64),
    time: u64,
) {
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::PointerAxis {
            event: Axis {
                v120: None,
                amount,
                source: smithay::backend::input::AxisSource::Finger,
                time,
            },
        },
    );
}

/// A tap on a touchscreen at `at`, a point in the global space: the finger
/// down, then up, through the real input path.
/// `state::tests::real_client::reflow_on_close::hosted::a_touch_on_a_shell_button_neither_reaches_nor_focuses_the_window_under_it`.
#[cfg(test)]
pub(crate) fn send_touch(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    at: (f64, f64),
    time: u64,
) {
    touch_down(state, region, 0, at, time);
    touch_frame(state, region);
    touch_up(state, region, 0, time + 1);
    touch_frame(state, region);
}

pub(crate) fn touch_down(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    slot: u32,
    at: (f64, f64),
    time: u64,
) {
    let at = Point::from(at) - region.loc.to_f64();
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::TouchDown {
            event: Touch { at, time, slot },
        },
    );
}

pub(crate) fn touch_motion(
    state: &mut Solium,
    region: Rectangle<i32, Logical>,
    slot: u32,
    at: (f64, f64),
    time: u64,
) {
    let at = Point::from(at) - region.loc.to_f64();
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::TouchMotion {
            event: Touch { at, time, slot },
        },
    );
}

pub(crate) fn touch_up(state: &mut Solium, region: Rectangle<i32, Logical>, slot: u32, time: u64) {
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::TouchUp {
            event: Touch {
                at: (0.0, 0.0).into(),
                time,
                slot,
            },
        },
    );
}

pub(crate) fn touch_frame(state: &mut Solium, region: Rectangle<i32, Logical>) {
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::TouchFrame {
            event: Touch {
                at: (0.0, 0.0).into(),
                time: 0,
                slot: 0,
            },
        },
    );
}

pub(crate) fn touch_cancel(state: &mut Solium, region: Rectangle<i32, Logical>) {
    crate::input::handle::<Synthetic>(
        state,
        region,
        InputEvent::TouchCancel {
            event: Touch {
                at: (0.0, 0.0).into(),
                time: 0,
                slot: 0,
            },
        },
    );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
    use smithay::utils::{Logical, Point, Rectangle};
    use solium_animation::Curve;

    use crate::dev::Route;
    use crate::keymap::live;
    use crate::keymap::tests::us_ru;
    use crate::state::Solium;

    /// One 1920x1080 monitor at the origin, so the pointer has somewhere to be.
    fn monitor(state: &mut Solium) -> Rectangle<i32, Logical> {
        let output = Output::new(
            "synth-journey".to_owned(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "solium".to_owned(),
                model: "synth-journey".to_owned(),
            },
        );
        output.change_current_state(
            Some(Mode {
                size: (1920, 1080).into(),
                refresh: 60_000,
            }),
            None,
            Some(Scale::Fractional(1.0)),
            Some((0, 0).into()),
        );
        state.space.map_output(&output, (0, 0));
        Rectangle::from_size((1920, 1080).into())
    }

    /// Whether the left button holds the pointer, and whether Super is down.
    fn held(state: &Solium) -> (bool, bool) {
        let grabbed = state
            .seat
            .get_pointer()
            .is_some_and(|pointer| pointer.is_grabbed());
        let logo = state
            .seat
            .get_keyboard()
            .is_some_and(|keyboard| keyboard.modifier_state().logo);
        (grabbed, logo)
    }

    /// One step of a journey as `travel` saw it: when, where the pointer
    /// was, and whether the button and Super were held.
    type Seen = (Duration, Point<f64, Logical>, (bool, bool));

    /// `journey` stepped every 16 ms from `start` until it says it is over:
    /// where the pointer was after each step, and what was held then.
    fn travel(
        state: &mut Solium,
        region: Rectangle<i32, Logical>,
        journey: &super::Journey,
        start: Duration,
    ) -> Vec<Seen> {
        let mut seen = Vec::new();
        for frame in 1..=200 {
            let now = start + Duration::from_millis(16 * frame);
            let over = journey.step(state, region, now);
            seen.push((now, super::current(state), held(state)));
            if over {
                return seen;
            }
        }
        panic!("a 600 ms journey still going after 200 frames");
    }

    /// **A paced drag travels its path a step a frame, and lets go at its
    /// end** (#498): the button and Super go down at the start; each pass puts
    /// the pointer where the `inOutCubic` path is at that moment, so it moves
    /// a little every frame and never jumps; it lands on the end exactly, and
    /// only then do the button and the key come up.
    #[test]
    fn a_paced_drag_travels_its_path_a_step_a_frame_and_lets_go_at_its_end() {
        let (_display, mut state) = us_ru(0);
        let region = monitor(&mut state);
        let start = Duration::from_secs(1);
        let route = Route {
            at: start,
            from: Some((100.0, 100.0)),
            to: (700.0, 400.0),
            over: Duration::from_millis(600),
            held: "super".to_owned(),
            button: crate::dev::Button::Left,
        };
        let journey = super::Journey::begin(&mut state, region, start, &route, true);
        assert_eq!(
            (super::current(&state), held(&state)),
            ((100.0, 100.0).into(), (true, true)),
            "on its start, the button and Super down"
        );

        let seen = travel(&mut state, region, &journey, start);
        assert_eq!(seen.len(), 38, "a step a frame: 600 ms is 38 frames of 16");
        let (from, to) = (Point::from((100.0, 100.0)), Point::from((700.0, 400.0)));
        for &(now, at, _) in &seen {
            let progress = ((now - start).as_secs_f64() / 0.6).min(1.0);
            let path = from + (to - from).upscale(Curve::InOutCubic.at(progress));
            assert!(
                (at.x - path.x).abs() < 1e-6 && (at.y - path.y).abs() < 1e-6,
                "at {now:?} the pointer is at {at:?}, the path at {path:?}"
            );
        }
        let (_, last, after) = seen[seen.len() - 1];
        assert_eq!(last, to, "it lands on the end exactly");
        assert_eq!(after, (false, false), "and lets go of the button and Super");
        assert!(
            seen[..seen.len() - 1]
                .iter()
                .all(|&(_, _, held)| held == (true, true)),
            "held for the whole way"
        );
    }

    /// **A paced move presses nothing, and starts where the pointer is**
    /// (#498): with no start the journey begins wherever the pointer already
    /// is, travels to its end, and no button is down at any step.
    #[test]
    fn a_paced_move_presses_nothing_and_starts_where_the_pointer_is() {
        let (_display, mut state) = us_ru(0);
        let region = monitor(&mut state);
        let to_start = Point::from((50.0, 60.0)) - super::current(&state);
        super::send_motion(&mut state, region, to_start, 0);
        let start = Duration::from_secs(2);
        let route = Route {
            at: start,
            from: None,
            to: (900.0, 320.0),
            over: Duration::from_millis(600),
            held: String::new(),
            button: crate::dev::Button::Left,
        };
        let journey = super::Journey::begin(&mut state, region, start, &route, false);
        assert_eq!(
            super::current(&state),
            (50.0, 60.0).into(),
            "it starts where it is"
        );

        let seen = travel(&mut state, region, &journey, start);
        assert!(
            seen.iter().all(|&(_, _, held)| held == (false, false)),
            "nothing pressed at any step"
        );
        assert!(
            seen.windows(2).all(|pair| pair[1].1.x >= pair[0].1.x),
            "always on its way"
        );
        assert_eq!(seen[seen.len() - 1].1, (900.0, 320.0).into(), "and arrives");
    }

    /// **A scripted key is pressed through the real input path, with
    /// `us,ru` and Russian active**: Caps Lock by name locks Caps, Shift and
    /// the left Alt switch the layout through the keymap's own option, and a
    /// combination a binding claims runs the binding -- the filter, xkb and
    /// all, as a key on the keyboard would. A name no key types presses
    /// nothing.
    #[test]
    fn a_scripted_key_is_pressed_through_the_real_input_path_with_russian_active() {
        let (_display, mut state) = us_ru(1);
        let directory = std::env::temp_dir().join("solium-synth-key");
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a temporary directory");
        let config = directory.join("init.lua");
        std::fs::write(
            &config,
            r#"pressed = 0
            sol.bind("super+k", function() pressed = pressed + 1 end)"#,
        )
        .expect("writing the script");
        let scripts = crate::script::Scripts::load(&config).expect("loading the script");
        state.start_scripts(Some(scripts));
        let _ = std::fs::remove_dir_all(&directory);
        let region = Rectangle::from_size((1920, 1080).into());

        assert!(super::key(&mut state, region, "caps_lock", 0));
        assert_eq!(live(&mut state), (2, true, false), "Caps on, Russian kept");
        assert!(super::key(&mut state, region, "shift+alt_l", 10));
        assert_eq!(live(&mut state), (1, true, false), "the layout switched");
        assert!(super::key(&mut state, region, "super+k", 20));
        let pressed = state
            .scripts
            .as_ref()
            .map(|scripts| scripts.evaluate("return tostring(pressed)"));
        assert_eq!(pressed.as_deref(), Some("1"), "the binding ran");
        assert!(!super::key(&mut state, region, "no_such_key", 30));
        assert_eq!(live(&mut state), (1, true, false), "and pressed nothing");
    }
}
