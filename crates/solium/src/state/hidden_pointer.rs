//! A pointer hidden while touch is what is being used (`cursor.hide_on_touch`):
//! what happens to what it is over, and how it comes back. Whether it is
//! hidden is `cursor::Pointer::hidden`'s to say.
//!
//! **A hidden pointer is on nothing**, so that nothing keeps a hover look
//! under it: a window frame and a scene hear it leave, and the client it was
//! on gets `wl_pointer.leave`, which a compositor may send at any time. It
//! gets an `enter` again before the next button, scroll or motion. What holds
//! the pointer keeps it, hidden: a button held, a drag, a popup's grab, a
//! client's locked or confined pointer, a scene's press or grab.
//! `tests::real_client::follow::touch`.

use super::*;

impl Solium {
    /// A finger went down: the acting seat's pointer is hidden.
    pub(crate) fn finger_down(&mut self) {
        self.pointer.touched();
        if self.pointer.hidden() {
            self.redraw = true;
            self.unhover_pointer();
        }
    }

    /// A pointer device of the acting seat moved, clicked or scrolled: its
    /// pointer is shown where it is, on what is under it.
    pub(crate) fn pointer_used(&mut self) {
        let was = self.pointer.hidden();
        self.pointer.used();
        if !was {
            return;
        }
        self.redraw = true;
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if !pointer.is_grabbed() {
            crate::input::warp::place(self, &pointer, pointer.current_location());
        }
        self.pointer.returned(pointer.current_focus().as_ref());
    }

    /// The pointer devices or the touchscreens changed.
    pub(crate) fn pointer_devices_changed(&mut self) {
        let (touch, pointer) = self
            .input
            .touch_and_pointer(|info| self.seats.owner(info).is_none());
        self.pointer.devices(touch, pointer);
        if self.pointer.hidden() {
            self.unhover_pointer();
        }
        self.redraw = true;
    }

    /// Take the pointer off everything that does not hold it.
    pub(crate) fn unhover_pointer(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if self.decorations.pressed.is_none()
            && let Some(id) = self.hovered_frame.take()
            && let Some(decoration) = self.panes.get_mut(id).and_then(Pane::decoration_mut)
        {
            decoration.pointer_left();
        }
        // The scene hovered hears the pointer leave, unless one holds a press.
        self.scene_hover_seen = None;
        self.finish_scene_motion();
        if self.lock_scenes.pointer.held.is_none()
            && let Some(on) = self.lock_scenes.pointer.on.take()
        {
            self.lock_scenes.leave(&on);
            self.lock_scenes.pointer.hidden = false;
        }
        if pointer.is_grabbed() || crate::input::warp::held_by_a_client(&pointer) {
            return;
        }
        if let Some(focus) = pointer.current_focus() {
            self.pointer.leaving(focus);
            self.motion_in_place(None);
        }
    }
}
