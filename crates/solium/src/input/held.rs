//! A press or a finger held on a window whose picture is drawn in three
//! dimensions.
//!
//! A client is told where in its own surface the pointer is, and for as long
//! as a button is down it is the same surface, however far the pointer goes.
//! Smithay's click grab keeps the surface's corner where the press found it,
//! which is all there is to keep for a window drawn flat: ten pixels on the
//! screen are ten of the surface's. On a window that leans or is bent they
//! are not, and one that turns under a still pointer has another point of
//! itself there on every frame. So a press on one is held by a [`HeldGrab`],
//! which asks the picture again at every motion, past the picture's edge too,
//! and a pass that moved the picture under a still pointer says so
//! ([`Solium::follow_picture`]).
//!
//! Nothing here is in the way of a window drawn flat, whose press stays
//! smithay's own.

use smithay::{
    desktop::{PopupKind, Window, WindowSurfaceType, find_popup_root_surface},
    input::pointer::{
        AxisFrame, ButtonEvent, ClickGrab, Focus, GestureHoldBeginEvent, GestureHoldEndEvent,
        GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
        GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData,
        MotionEvent, PointerGrab, PointerHandle, PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, Rectangle},
    wayland::compositor::get_parent,
};

use crate::{
    pane::{Pane, PaneId},
    present::Frame,
    ray::Plane,
    state::Solium,
};

/// What a press or a finger is held on: a surface of a window's, and where it
/// lies in the window.
#[derive(Clone, Debug)]
pub(crate) struct Hold {
    pane: PaneId,
    surface: WlSurface,
    /// The surface's corner in its window's buffer.
    corner: Point<f64, Logical>,
    /// Whether it is one of the window's menus, which a bent window has on a
    /// mesh of their own.
    menu: bool,
}

/// The pointer held on a [`Hold`], from a press until the last button is up.
struct HeldGrab {
    start_data: GrabStartData<Solium>,
    hold: Hold,
}

impl Solium {
    /// Whether `pane` is drawn in three dimensions now, tilted, posed or bent.
    pub(crate) fn in_space(&self, pane: &Pane, drawn: &Frame) -> bool {
        self.presented.bent(pane.id()).is_some() || Plane::of(drawn).is_some()
    }

    /// The plane `window` is drawn in, its own tilt's and its group's pose's;
    /// `None` for one drawn flat.
    pub(super) fn drawn_plane(&self, window: &Window) -> Option<Plane> {
        let pane = self.panes.of(window)?;
        Plane::of(&self.drawn_at(pane, self.pane_outer(pane), self.clock.now()))
    }

    /// The plane its group alone poses `window` in, which stays where it is
    /// as the window moves over it; a tilt of its own is about itself, and
    /// goes with it.
    pub(super) fn posed_plane(&self, window: &Window) -> Option<Plane> {
        let pane = self.panes.of(window)?;
        let outer = self.pane_outer(pane);
        let shift = self.carried_at(pane, outer, self.clock.now());
        Plane::of(&shift.apply(Frame::real(outer)))
    }

    /// The pane `surface` is one of, its client's, a subsurface's or a menu's,
    /// and whether it is a menu's.
    pub(crate) fn pane_holding(&self, surface: &WlSurface) -> Option<(PaneId, bool)> {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if let Some(window) = self.window_for(&root) {
            return Some((self.panes.id_of(&window)?, false));
        }
        let popup: PopupKind = self.popups.find_popup(&root)?;
        let toplevel = find_popup_root_surface(&popup).ok()?;
        let window = self.window_for(&toplevel)?;
        Some((self.panes.id_of(&window)?, true))
    }

    /// What a press on `surface` at `at` holds, when its window is drawn in
    /// three dimensions; `None` for one drawn flat, and for everything that is
    /// no window's.
    pub(crate) fn hold_on(&self, surface: &WlSurface, at: Point<f64, Logical>) -> Option<Hold> {
        let (id, menu) = self.pane_holding(surface)?;
        let pane = self.panes.get(id)?;
        let outer = self.pane_outer(pane);
        let drawn = self.drawn_at(pane, outer, self.clock.now());
        let apart = menu
            && pane
                .client()
                .is_some_and(|window| self.bent_menu_at(window, at).is_some());
        if !apart && !self.in_space(pane, &drawn) {
            return None;
        }
        let in_buffer = self.held_in_buffer(pane, (&drawn, outer), menu, at)?;
        let kind = if menu {
            WindowSurfaceType::POPUP | WindowSurfaceType::SUBSURFACE
        } else {
            WindowSurfaceType::TOPLEVEL | WindowSurfaceType::SUBSURFACE
        };
        let (found, corner) = pane.client()?.surface_under(in_buffer, kind)?;
        (found == *surface).then(|| Hold {
            pane: id,
            surface: found,
            corner: corner.to_f64(),
            menu,
        })
    }

    /// The point of a held surface the pointer at `at` is on, on it or past
    /// its edge; `None` once its window has gone, or where the ray goes by it.
    /// `state::tests::real_client::reflow_on_close::scene3d::a_press_held_on_a_tilted_window_goes_on_being_heard_where_it_is`.
    pub(crate) fn held_at(
        &self,
        hold: &Hold,
        at: Point<f64, Logical>,
    ) -> Option<Point<f64, Logical>> {
        let pane = self.panes.get(hold.pane)?;
        let outer = self.pane_outer(pane);
        let drawn = self.drawn_at(pane, outer, self.clock.now());
        Some(self.held_in_buffer(pane, (&drawn, outer), hold.menu, at)? - hold.corner)
    }

    fn held_in_buffer(
        &self,
        pane: &Pane,
        (drawn, outer): (&Frame, Rectangle<i32, Logical>),
        menu: bool,
        at: Point<f64, Logical>,
    ) -> Option<Point<f64, Logical>> {
        if menu && let Some(on) = self.bent_menu_at(pane.client()?, at) {
            return Some(
                self.in_buffer((pane, pane.client()?), (drawn, outer), on?)
                    .0,
            );
        }
        let bent = self
            .presented
            .over(pane.id())
            .filter(|_| menu)
            .or_else(|| self.presented.bent(pane.id()));
        let flat = match bent {
            Some(bent) => {
                let (u, v) = bent.beside(at, f64::INFINITY)?.uv;
                let rect = drawn.rect;
                (rect.loc.x + u * rect.size.w, rect.loc.y + v * rect.size.h).into()
            }
            None => match Plane::of(drawn) {
                Some(plane) => plane.touched(at)?.at,
                None => at,
            },
        };
        Some(
            self.in_buffer((pane, pane.client()?), (drawn, outer), flat)
                .0,
        )
    }

    /// Hold the press the pointer has on a window drawn in three dimensions,
    /// where smithay's own grab holds it by a corner that does not stay.
    /// After every press, and at every motion, since a window may begin to
    /// lean with a button already down on it.
    pub(crate) fn hold_press(&mut self, pointer: &PointerHandle<Self>) {
        let click = pointer.with_grab(|serial, grab| {
            grab.is::<ClickGrab<Self>>().then(|| {
                let start = grab.start_data();
                let start_data = GrabStartData {
                    focus: start.focus.clone(),
                    button: start.button,
                    location: start.location,
                };
                (serial, start_data)
            })
        });
        let Some(Some((serial, start_data))) = click else {
            return;
        };
        let Some((surface, _)) = start_data.focus.as_ref() else {
            return;
        };
        let Some(hold) = self.hold_on(surface, pointer.current_location()) else {
            return;
        };
        pointer.set_grab(self, HeldGrab { start_data, hold }, serial, Focus::Keep);
    }

    /// Tell the client under a still pointer where on it the pointer is now,
    /// when the pass that was just shown moved its picture there: a window
    /// turning under the hand, held or not. Nothing with no window drawn in
    /// three dimensions, and nothing while the point stays the same.
    /// `state::tests::real_client::reflow_on_close::scene3d::a_window_turning_under_a_still_pointer_says_where_it_is_on_it`.
    pub(crate) fn follow_picture(&mut self) {
        let in_space = self.presented.in_space() || !self.parts.is_empty();
        if !in_space && self.followed.is_none() {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if self.lock.is_some()
            || super::warp::held_by_a_client(&pointer)
            || (pointer.is_grabbed() && !holds(&pointer) && !by_a_menu(&pointer))
        {
            return;
        }
        let at = pointer.current_location();
        let now = if let Some(hold) = held_by(&pointer) {
            self.held_at(&hold, at).map(|local| (hold.surface, local))
        } else {
            self.surface_under(at)
                .map(|(surface, origin)| (surface, at - origin))
        };
        let moved = match (&self.followed, &now) {
            (Some((was, from)), Some((surface, to))) => {
                was != surface || (from.x - to.x).abs() > 0.02 || (from.y - to.y).abs() > 0.02
            }
            (None, None) => false,
            _ => true,
        };
        // No longer anything in space: one last word, and it is forgotten.
        let over = !in_space;
        if moved {
            self.followed = now.clone();
            self.motion_in_place(now.map(|(surface, local)| (surface, at - local)));
        }
        if over {
            self.followed = None;
        }
    }
}

/// Whether the pointer is held by a [`HeldGrab`].
pub(super) fn holds(pointer: &PointerHandle<Solium>) -> bool {
    pointer
        .with_grab(|_, grab| grab.is::<HeldGrab>())
        .unwrap_or(false)
}

/// Whether the pointer is an open menu's, which hears it move as any client
/// does and may be turning under it (`crate::bend`).
fn by_a_menu(pointer: &PointerHandle<Solium>) -> bool {
    pointer
        .with_grab(|_, grab| grab.is::<smithay::desktop::PopupPointerGrab<Solium>>())
        .unwrap_or(false)
}

fn held_by(pointer: &PointerHandle<Solium>) -> Option<Hold> {
    pointer
        .with_grab(|_, grab| {
            grab.downcast_ref::<HeldGrab>()
                .map(|held| held.hold.clone())
        })
        .flatten()
}

impl PointerGrab<Solium> for HeldGrab {
    fn motion(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        if let Some(local) = data.held_at(&self.hold, event.location) {
            self.start_data.focus = Some((self.hold.surface.clone(), event.location - local));
        }
        handle.motion(data, self.start_data.focus.clone(), event);
    }

    fn relative_motion(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn button(
        &mut self,
        data: &mut Solium,
        handle: &mut PointerInnerHandle<'_, Solium>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        if handle.current_pressed().is_empty() {
            handle.unset_grab(self, data, event.serial, event.time, false);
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

    fn unset(&mut self, _data: &mut Solium) {}
}
