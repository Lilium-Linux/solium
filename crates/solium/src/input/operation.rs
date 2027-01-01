//! The pointer, taken by the window manager for an operation of its own: a
//! window it moves or resizes itself (`operation-start`).
//!
//! The compositor does nothing to any window here. It holds the pointer, so
//! no application has it meanwhile, shows the cursor asked for, and tells
//! the way the pointer went; the window manager answers with a `place`, as
//! it answers anything. The compositor's own drags are [`super::grab`]'s and
//! [`super::resize`]'s.
//!
//! **It ends by itself.** The operation is over when the last button comes
//! up, whatever the window manager is doing: one that is slow, stopped or
//! gone never keeps the pointer. And what is told is the whole way since it
//! began, not the way since the last time, so a motion left out while the
//! window manager was behind loses nothing.
//!
//! What a grab learns is recorded and told once the grab has returned
//! ([`settle`]), for [`super::grab::settle_drags`]'s reason. The keys and
//! buttons let go are told the same way, so a release and the operation it
//! ends come in the order they happened.

use smithay::{
    input::pointer::{
        AxisFrame, ButtonEvent, ClickGrab, CursorIcon, Focus, GestureHoldBeginEvent,
        GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
        GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData,
        MotionEvent, PointerGrab, PointerHandle, PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, SERIAL_COUNTER},
};
use solium_wm_protocol::OperationPhase as Phase;

use crate::state::Solium;

/// The press an operation started now would belong to: where it began, for a
/// window manager that answers after the pointer has moved on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Press {
    pub(crate) button: u32,
    pub(crate) from: Point<f64, Logical>,
    /// Where the button came up, once it has.
    pub(crate) released: Option<Point<f64, Logical>>,
}

/// The operation under way.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Operation {
    /// Where it began.
    from: Point<f64, Logical>,
    /// The window manager ended it with a button still held: nothing more of
    /// it is told, and the pointer stays taken until the button is up, so no
    /// application hears a release whose press it did not.
    over: bool,
}

/// Something to be told once the grab it was learnt in has returned.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Told {
    /// A key or a button whose press was a binding's came up: the binding.
    Released(String),
    /// The operation: what it did, where the pointer is, and how far that
    /// is from where it began.
    Operation {
        phase: Phase,
        at: Point<f64, Logical>,
        by: Point<f64, Logical>,
    },
}

/// Record what the operation begun at `from` did. A motion takes the place
/// of the one before it, not told yet.
fn tell(state: &mut Solium, phase: Phase, from: Point<f64, Logical>, at: Point<f64, Logical>) {
    let told = Told::Operation {
        phase,
        at,
        by: at - from,
    };
    if phase == Phase::Moved
        && let Some(last) = state.pointer_told.last_mut()
        && is_motion(last)
    {
        *last = told;
        return;
    }
    state.pointer_told.push(told);
}

const fn is_motion(told: &Told) -> bool {
    matches!(
        told,
        Told::Operation {
            phase: Phase::Moved,
            ..
        }
    )
}

/// Tell the window manager what was recorded. After each input event,
/// `edges`: everything up to the last release or end, so those are told at
/// once and a motion waits; once a pass, all of it, one motion at most.
/// `state::tests::real_client::follow::operation::a_pass_tells_one_motion_with_the_whole_way`.
pub(crate) fn settle(state: &mut Solium, edges: bool) {
    let upto = if edges {
        match state.pointer_told.iter().rposition(|told| !is_motion(told)) {
            Some(last) => last + 1,
            None => return,
        }
    } else {
        state.pointer_told.len()
    };
    for told in state.pointer_told.drain(..upto).collect::<Vec<_>>() {
        state.tell_pointer_did(told);
    }
}

/// The end of a pass, before its frame is decided: the drags' last motion
/// told, the operation's, and where the pointer is, each once however many
/// times the mouse reported it.
pub(crate) fn end_of_pass(state: &mut Solium) {
    super::grab::settle_drags(state, false);
    settle(state, false);
    state.tell_pointer();
    state.tell_drag();
    state.tell_bodies();
}

/// A button went down or came up at `at`: kept for an operation that may be
/// started from it. Before anything interprets it, the lock included.
pub(crate) fn button(state: &mut Solium, button: u32, pressed: bool, at: Point<f64, Logical>) {
    if pressed {
        // The first of several held together is where the gesture began.
        if state.buttons_down.is_empty() {
            state.last_press = Some(Press {
                button,
                from: at,
                released: None,
            });
        }
        state.buttons_down.insert(button);
        return;
    }
    state.buttons_down.remove(&button);
    if let Some(press) = &mut state.last_press
        && press.button == button
    {
        press.released = Some(at);
    }
}

/// The press now is a binding's: what it starts begins here, whatever else
/// was down already.
/// `state::tests::real_client::follow::operation::one_started_by_a_second_button_begins_at_its_press`.
pub(crate) fn bound(state: &mut Solium, button: u32, at: Point<f64, Logical>) {
    state.last_press = Some(Press {
        button,
        from: at,
        released: None,
    });
}

/// Whether nothing has the pointer but an application's own click, which an
/// operation may take over.
pub(crate) fn may_take(state: &Solium, pointer: &PointerHandle<Solium>) -> bool {
    state.scene_press.is_none()
        && state.hosted_grab.is_none()
        && state.decorations.pressed.is_none()
        && (super::held::holds(pointer)
            || pointer
                .with_grab(|_, grab| grab.is::<ClickGrab<Solium>>())
                .unwrap_or(true))
}

/// `operation-start`: take the pointer, showing `cursor`, until the last
/// button is up, or with `free` the next click's release.
///
/// Begun where the press it answers was, however late the answer: the way
/// the pointer went meanwhile is in what is told first. Not `free` and with
/// no button held any more, the click was over before the window manager
/// answered, and it is told so at once rather than left with a window stuck
/// to the pointer.
/// `state::tests::real_client::follow::operation::a_late_start_is_told_the_way_gone_before_it`,
/// `state::tests::real_client::follow::operation::a_start_after_the_release_is_over_at_once`.
pub(crate) fn start(state: &mut Solium, cursor: CursorIcon, free: bool) {
    let Some(pointer) = state.seat.get_pointer() else {
        return;
    };
    let running = state.operation;
    if running.is_some_and(|operation| !operation.over) {
        return;
    }
    let at = pointer.current_location();
    let press = state.last_press.take().filter(|_| !free);
    let from = press.map_or(at, |press| press.from);
    // One the window manager ended still has the pointer: this goes on in it.
    let taken = running.is_some();
    if state.lock.is_some() || !(taken || may_take(state, &pointer)) {
        tell(state, Phase::Cancelled, from, at);
        return;
    }
    if !free && state.buttons_down.is_empty() {
        let at = press.and_then(|press| press.released).unwrap_or(at);
        tell(state, Phase::Released, from, at);
        return;
    }
    if state.pointer.assert(Some(cursor)) {
        state.redraw = true;
    }
    if !taken {
        let start_data = GrabStartData {
            focus: None,
            button: press.map_or(0, |press| press.button),
            location: from,
        };
        pointer.set_grab(
            state,
            OperationGrab { start_data },
            SERIAL_COUNTER.next_serial(),
            Focus::Clear,
        );
    }
    // After the grab, whose taking ends the one before.
    state.operation = Some(Operation { from, over: false });
    if at != from {
        tell(state, Phase::Moved, from, at);
    }
}

/// `operation-end`: nothing more of it is told, and the pointer goes back
/// once no button is held.
/// `state::tests::real_client::follow::operation::one_ended_with_the_button_held_keeps_the_release_from_the_client`.
pub(crate) fn end(state: &mut Solium) {
    if state.buttons_down.is_empty() {
        let_pointer_go(state);
    } else if let Some(operation) = &mut state.operation {
        operation.over = true;
    }
    state.pointer_told.retain(|told| !is_motion(told));
}

/// The last button came up: the operation is over, and the pointer whoever's
/// it is over.
pub(crate) fn finish(state: &mut Solium) {
    let at = pointer_at(state);
    if let Some(operation) = let_pointer_go(state)
        && !operation.over
    {
        tell(state, Phase::Released, operation.from, at);
    }
}

/// The operation is over because something else has the pointer now: the
/// lock, or nobody, when another VT is shown.
/// `state::tests::real_client::follow::operation::the_lock_cancels_one`.
pub(crate) fn cancel(state: &mut Solium) {
    let at = pointer_at(state);
    if let Some(operation) = let_pointer_go(state)
        && !operation.over
    {
        tell(state, Phase::Cancelled, operation.from, at);
    }
}

/// The keys and buttons down will come up where nobody hears them: what was
/// theirs is over, and is told so.
/// `state::tests::real_client::follow::operation::the_lock_tells_a_bound_button_released_once`.
pub(crate) fn let_go(state: &mut Solium) {
    let mut held: Vec<String> = state
        .buttons_bound
        .iter()
        .chain(&state.keys_bound)
        .map(|(_, combo)| combo.clone())
        .collect();
    held.sort_unstable();
    state
        .pointer_told
        .extend(held.into_iter().map(Told::Released));
    state.keys_bound.clear();
    // Its release, when it is heard after all, is still no application's.
    state
        .swallowed
        .extend(state.buttons_bound.drain().map(|(button, _)| button));
    // Nor is that of a press an operation took over: its application was
    // told the pointer left.
    // `state::tests::real_client::follow::operation::a_button_held_as_its_window_manager_goes_is_no_clients`.
    if state.operation.is_some() {
        state.swallowed.extend(state.buttons_down.iter().copied());
    }
    state.last_press = None;
    cancel(state);
}

/// Another window manager has taken over, or none: nothing the last one
/// started or was told of is this one's.
/// `state::tests::real_client::follow::operation::a_window_manager_that_goes_leaves_the_pointer_free`.
pub(crate) fn forget(state: &mut Solium) {
    let_go(state);
    state.pointer_told.clear();
    state.pointer_seen = Seen::default();
}

/// Take the pointer back: the operation it was taken for, if one was.
///
/// The state is taken before the grab is, which would otherwise find it
/// there as it goes and tell of its end itself. What has the pointer then is
/// what is under it now, and not what was as it last moved: the operation
/// moved windows.
/// `state::tests::real_client::follow::operation::the_pointer_goes_back_to_what_is_under_it_now`.
fn let_pointer_go(state: &mut Solium) -> Option<Operation> {
    let operation = state.operation.take()?;
    if let Some(pointer) = state.seat.get_pointer() {
        let time = u32::try_from(state.clock.now().as_millis()).unwrap_or(u32::MAX);
        pointer.unset_grab(state, SERIAL_COUNTER.next_serial(), time);
        pointer.frame(state);
        if state.lock.is_none() {
            state.repoint_clients();
        }
    }
    Some(operation)
}

fn pointer_at(state: &Solium) -> Point<f64, Logical> {
    state
        .seat
        .get_pointer()
        .map(|pointer| pointer.current_location())
        .unwrap_or_default()
}

/// Where the pointer was when the window manager was last told of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Seen {
    /// The window it was over.
    pub(crate) over: Option<u64>,
    pub(crate) at: Point<f64, Logical>,
}

/// The pointer while an operation has it: no application does, and where it
/// goes is recorded.
struct OperationGrab {
    start_data: GrabStartData<Solium>,
}

type Under = Option<(WlSurface, Point<f64, Logical>)>;

impl PointerGrab<Solium> for OperationGrab {
    fn motion(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        _focus: Under,
        event: &MotionEvent,
    ) {
        handle.motion(data, None, event);
        if let Some(operation) = data.operation
            && !operation.over
        {
            tell(data, Phase::Moved, operation.from, event.location);
        }
    }

    fn relative_motion(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        _focus: Under,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, None, event);
    }

    /// Not where it ends: the button of a binding never came to smithay, so
    /// what is held is `Solium::buttons_down`'s to say, and
    /// `pointer_button_event` asks it.
    fn button(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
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

    /// Over; or another grab took the pointer, and then the operation is
    /// still there to be told of as cancelled. The next frame asks again
    /// what cursor is shown.
    fn unset(&mut self, data: &mut Solium) {
        if let Some(operation) = data.operation.take()
            && !operation.over
        {
            // Where it was last heard to be: the seat is held here, and
            // cannot be asked.
            let at = data
                .pointer_told
                .iter()
                .rev()
                .find_map(|told| match told {
                    Told::Operation { at, .. } => Some(*at),
                    Told::Released(_) => None,
                })
                .unwrap_or(operation.from);
            tell(data, Phase::Cancelled, operation.from, at);
        }
        data.redraw = true;
    }
}
