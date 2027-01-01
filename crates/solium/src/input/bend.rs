//! The wheel, a drag and two keys on what stands bent (`crate::bend`): each
//! goes to the part under the pointer that its `drive` gives it to, and
//! otherwise on to whoever had it before. Asked of nothing with no
//! `effects.bend`.

use smithay::{
    backend::input::{Axis, AxisSource, Device as _, InputBackend, PointerAxisEvent},
    input::{
        keyboard::{Keysym, ModifiersState},
        pointer::{
            AxisFrame, ButtonEvent, Focus, GestureHoldBeginEvent, GestureHoldEndEvent,
            GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
            GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData,
            MotionEvent, PointerGrab, PointerHandle, PointerInnerHandle, RelativeMotionEvent,
        },
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
};

use crate::{
    effect::bend::Held,
    state::{Solium, Turned},
};

/// A touchpad's pixels in one notch of a wheel, as libinput has them.
const NOTCH: f64 = 15.0;

const fn held(modifiers: &ModifiersState) -> Held {
    Held {
        logo: modifiers.logo,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        shift: modifiers.shift,
    }
}

fn held_now(state: &Solium) -> Held {
    state
        .seat
        .get_keyboard()
        .map(|keyboard| held(&keyboard.modifier_state()))
        .unwrap_or_default()
}

/// A wheel's turn, whole if it turned something.
pub(super) fn wheel<B: InputBackend>(
    state: &mut Solium,
    pointer: &PointerHandle<Solium>,
    event: &impl PointerAxisEvent<B>,
) -> bool {
    if !state.any_bend() || state.lock.is_some() || state.operation.is_some() {
        return false;
    }
    let way = if !state.input.handled(&event.device().id()) && state.profile.natural_scroll {
        -1.0
    } else {
        1.0
    };
    let continuous = matches!(event.source(), AxisSource::Finger | AxisSource::Continuous);
    let notches = match event.amount_v120(Axis::Vertical) {
        Some(amount) if !continuous => amount / 120.0,
        _ => event.amount(Axis::Vertical).unwrap_or_default() / NOTCH,
    } * way;
    let held = held_now(state);
    notches != 0.0 && state.bend_wheel(pointer.current_location(), held, notches)
}

/// A key on its own; one pressed with a modifier is a binding's or the
/// application's. Nor while a scene has the keyboard, or a frame a grab: a
/// launcher's arrows are the launcher's.
/// `state::tests::real_client::reflow_on_close::bends::a_menus_keys_turn_it`.
pub(super) fn key(state: &mut Solium, modifiers: &ModifiersState, key: Keysym) -> bool {
    state.any_bend()
        && !state.script_grab
        && state.hosted_keyboard.is_none()
        && state.decorations.holding.is_none()
        && held(modifiers) == Held::default()
        && state.bend_key(key)
}

/// A press of the left button; whether it began a turn.
pub(super) fn press(
    state: &mut Solium,
    pointer: &PointerHandle<Solium>,
    event: &ButtonEvent,
) -> bool {
    if !state.any_bend() || pointer.is_grabbed() {
        return false;
    }
    let location = pointer.current_location();
    let Some(turned) = state.bend_dragged(location, held_now(state)) else {
        return false;
    };
    pointer.set_grab(
        state,
        Turn {
            start_data: GrabStartData {
                focus: None,
                button: event.button,
                location,
            },
            turned,
            last: location,
        },
        event.serial,
        Focus::Clear,
    );
    // The grab's own count of what is down, and nobody's press.
    pointer.button(state, event);
    pointer.frame(state);
    true
}

/// A part in the hand, until the button is let go.
struct Turn {
    start_data: GrabStartData<Solium>,
    turned: Turned,
    last: Point<f64, Logical>,
}

impl PointerGrab<Solium> for Turn {
    fn motion(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        let way = event.location - self.last;
        self.last = event.location;
        let now = data.clock.now();
        if let Some(bending) = data.turned_mut(&self.turned) {
            bending.drag((way.x, way.y), now);
            data.redraw = true;
        }
        handle.motion(data, None, event);
    }

    fn relative_motion(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, None, event);
    }

    fn button(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        if handle.current_pressed().is_empty() {
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn axis(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        details: AxisFrame,
    ) {
        handle.axis(data, details);
    }

    fn frame(&mut self, data: &mut Solium, handle: &mut PointerInnerHandle<'_, Solium>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event);
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event);
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event);
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event);
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event);
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event);
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event);
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event);
    }

    fn start_data(&self) -> &GrabStartData<Solium> {
        &self.start_data
    }

    fn unset(&mut self, data: &mut Solium) {
        let now = data.clock.now();
        if let Some(bending) = data.turned_mut(&self.turned) {
            bending.let_go(now);
        }
        data.redraw = true;
    }
}
