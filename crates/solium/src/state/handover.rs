//! One window changing its frame's style while it is open (#234): the frame
//! it had gives way to the new one, and the window's content goes with it.
//!
//! [`Decorations`](crate::decoration::Decorations) builds the new frame while
//! the old one goes on being drawn, and puts it in place once it is ready.
//! Here the two are then drawn one over the other ([`crate::handover`]) while
//! what they reserve, and the corners they cut the client to, go from the old
//! one's to the new one's:
//!
//! * **A floating window's client stays as it is**, where it is and the size
//!   it has, and the frame round it gets thicker or thinner. Only a titlebar
//!   that would end up above the work area pushes the window down.
//! * **A window held in a size**, in a layout's tile or maximised, keeps its
//!   pane, and its client gets what the frame leaves: held at its last
//!   picture on the way, and told its new size once, at the end, as for a
//!   frame that grows ([`Solium::follow_growth`]).

use std::time::Duration;

use smithay::{
    desktop::Window,
    utils::{Logical, Rectangle},
};
use solium_effects::fragment::Corners;

use crate::{
    decoration::{Decoration, Insets, Restyle, TITLEBAR_HEIGHT},
    effect::rules::Fade,
    handover::Handover,
    pane::{Frame, Pane, PaneId},
    state::{Solium, window_state},
};

/// Every window's outer rectangle from before a change of style:
/// [`Solium::outers_before_restyle`].
type Outers = Vec<(Window, Rectangle<i32, Logical>)>;

/// One number of two frames', `share` of the way from one's to the other's.
#[expect(clippy::cast_possible_truncation, reason = "between two i32s")]
fn between(from: i32, to: i32, share: f64) -> i32 {
    (f64::from(from) + f64::from(to - from) * share).round() as i32
}

fn insets_between(from: Insets, to: Insets, share: f64) -> Insets {
    Insets {
        top: between(from.top, to.top, share),
        right: between(from.right, to.right, share),
        bottom: between(from.bottom, to.bottom, share),
        left: between(from.left, to.left, share),
    }
}

/// In whole pixels, as a layer is told its radii.
fn corners_between(from: Corners, to: Corners, share: f64) -> Corners {
    let at = |from: f64, to: f64| (from + (to - from) * share).round();
    Corners {
        top_left: at(from.top_left, to.top_left),
        top_right: at(from.top_right, to.top_right),
        bottom_left: at(from.bottom_left, to.bottom_left),
        bottom_right: at(from.bottom_right, to.bottom_right),
    }
}

impl Solium {
    /// Frame one window in a style of its own, or, with no name, in the one
    /// every other window has: `window-decoration`.
    /// `tests::real_client::reflow_on_close::styles::one_window_is_framed_in_a_style_of_its_own_and_back`.
    pub(super) fn style_window(&mut self, id: u64, name: Option<String>, now: Duration) {
        // Asked what it already is, as every window is after a reload, it is
        // neither built nor are its rules bound again.
        let Some(pane) = self
            .panes
            .by_script_id(id)
            .filter(|pane| pane.own_style() != name.as_deref())
            .map(Pane::id)
        else {
            return;
        };
        let outers = self.outers_before_restyle();
        match self.decorations.set_own_style(&mut self.panes, pane, name) {
            Restyle::Swapped => self.restyled(outers, now),
            Restyle::Building => self.redraw = true,
            Restyle::Unchanged => self.frame_a_bare_window(pane, outers, now),
        }
        self.apply_style_rules();
    }

    /// A window `pane = "none"` left with no frame is framed once it has a
    /// style of its own: nothing else is coming to do it. Not one that is
    /// fullscreen, which is framed as it leaves, nor one standing in for a
    /// launch, nor one still waiting to be decided.
    /// `tests::real_client::reflow_on_close::styles::a_window_bare_under_none_is_framed_by_a_style_of_its_own`.
    fn frame_a_bare_window(&mut self, id: PaneId, outers: Outers, now: Duration) {
        let Some((pane, window)) = self
            .panes
            .get(id)
            .filter(|pane| pane.managed() && matches!(pane.frame(), Frame::None))
            .filter(|pane| pane.own_style().is_some())
            .and_then(|pane| Some((pane, pane.client()?.clone())))
        else {
            return;
        };
        // Smithay's name for a window whose own hints ask for no frame.
        let asks_for_none = window
            .x11_surface()
            .is_some_and(smithay::xwayland::X11Surface::is_decorated);
        if window_state::states(&window).fullscreen || asks_for_none {
            return;
        }
        let size = pane.slot().size;
        let size = if size.is_empty() {
            (TITLEBAR_HEIGHT * 20, TITLEBAR_HEIGHT * 15).into()
        } else {
            size
        };
        self.decorations.insert_drawn(
            &mut self.panes,
            id,
            size.w,
            size.h,
            window_state::draws_its_own_frame(&window),
        );
        let outers = outers.into_iter().filter(|(each, _)| *each == window);
        self.restyled_alone(id, outers.collect(), now);
    }

    /// Every window whose own style has just been put in place begins to be
    /// handed over from the frame it had, and is taken out of `outers`, which
    /// are the windows left to be put back into their rectangles at once.
    pub(super) fn hand_over(&mut self, outers: &mut Outers, now: Duration) {
        for id in self.decorations.take_handed() {
            let change = self.decorations.change();
            let was = self
                .panes
                .get(id)
                .and_then(Pane::client)
                .and_then(|window| outers.iter().position(|(each, _)| each == window))
                .map(|at| outers.remove(at));
            let floor = was
                .as_ref()
                .filter(|_| !self.panes.get(id).is_some_and(Self::held_in_a_size))
                .map(|(_, outer)| self.floor_for(*outer));
            let seen = self
                .panes
                .get(id)
                .and_then(Pane::spare)
                .is_some_and(Decoration::drawn);
            if seen && let Some(fade) = change {
                self.seed_slots(id, fade);
            }
            let Some(pane) = self.panes.get_mut(id) else {
                continue;
            };
            if let Some(handover) = pane.handover_mut() {
                // Back to the frame it was leaving, which is on its way out.
                handover.turn(now);
            } else if let Some(fade) = change.filter(|_| seen) {
                pane.set_handover(Some(Handover::new(fade, now, floor)));
                // It reserves what the old one does before anything asks where
                // the window stands, or a held window would be taken to have
                // shrunk to the new frame round its old client.
                let reserved = pane.spare().map(Decoration::insets);
                if let Some(frame) = pane.decoration_mut() {
                    // A grow the old frame was in the middle of is its own:
                    // what it came to is in what the two reserve on the way.
                    frame.set_grow(frame.wanted_grow());
                    if let Some(reserved) = reserved {
                        frame.set_lead(reserved);
                    }
                }
            } else {
                self.restyled_alone(id, was.into_iter().collect(), now);
                continue;
            }
            self.step_handover(id, now);
        }
    }

    /// The top edge a floating window's new frame may not go above: the work
    /// area's, or its own where it was already above that.
    fn floor_for(&self, outer: Rectangle<i32, Logical>) -> i32 {
        self.work_area_of(outer)
            .map_or(outer.loc.y, |area| area.loc.y.min(outer.loc.y))
    }

    /// One window's frame has changed what it reserves, at once: a window held
    /// in a size keeps its rectangle and its client is resized, and a floating
    /// one keeps its client as it is, pushed down only where the new frame
    /// would leave the work area.
    fn restyled_alone(&mut self, id: PaneId, was: Outers, now: Duration) {
        self.redraw = true;
        if self.panes.get(id).is_some_and(Self::held_in_a_size) {
            self.keep_outers(was, now);
        } else if let Some((_, outer)) = was.first() {
            self.keep_under(id, self.floor_for(*outer), now);
            self.aim_at_itself(id, now);
        }
    }

    /// Where a floating window's glide, if it is on one, arrives: the
    /// rectangle its frame gives it now.
    fn aim_at_itself(&self, id: PaneId, now: Duration) {
        if let Some(pane) = self.panes.get(id) {
            crate::present::reaim(pane, self.pane_outer(pane), now);
        }
    }

    /// Move a floating window down by what its frame stands above `floor`.
    fn keep_under(&mut self, id: PaneId, floor: i32, now: Duration) {
        let Some(top) = self.pane_outer_of(id).map(|outer| outer.loc.y) else {
            return;
        };
        if top < floor {
            self.shift_client(id, floor - top, now);
        }
    }

    /// What was in the slots round this window's parts goes on from there:
    /// the rule each shows is the one its next fades from, so an effect of
    /// the old style's, or a rule on `style`, goes out with its frame rather
    /// than before it.
    /// `tests::real_client::reflow_on_close::styles::a_styles_slot_goes_out_with_its_frame`.
    fn seed_slots(&mut self, id: PaneId, fade: Fade) {
        use crate::effect::{
            plan::{Owner, PaneSlot},
            rules::Slot,
        };
        for part in [
            PaneSlot::Pane,
            PaneSlot::Client,
            PaneSlot::Titlebar,
            PaneSlot::Popups,
        ] {
            let owner = Owner::Pane(id, part);
            for slot in [Slot::Behind, Slot::Front, Slot::Replace] {
                if let Some(rule) = self.store.get(&owner, slot).map(|state| state.rule) {
                    self.slot_fades.shows(&owner, slot, rule, fade);
                }
            }
        }
    }

    /// Every window part of the way from one style to another, once a frame,
    /// before anything is laid out or drawn (`render::frame_tick`). Asks for
    /// the next frame while there is one, and for none once there is not.
    /// `tests::real_client::reflow_on_close::styles::the_desktop_sleeps_again_once_the_new_frame_is_in_place`.
    pub(crate) fn follow_handovers(&mut self, now: Duration) {
        let changing: Vec<PaneId> = self
            .panes
            .iter()
            .filter(|pane| pane.handover().is_some())
            .map(Pane::id)
            .collect();
        for id in changing {
            self.redraw = true;
            self.step_handover(id, now);
            if self
                .panes
                .get(id)
                .and_then(Pane::handover)
                .is_some_and(|handover| handover.done(now))
            {
                self.end_handover(id, now);
            }
        }
    }

    /// Put one window where its two frames are at `now`: what they reserve,
    /// both the same, and the corners its client is cut to.
    fn step_handover(&mut self, id: PaneId, now: Duration) {
        let Some(pane) = self.panes.get(id) else {
            return;
        };
        let (Some(handover), Some(frame), Some(leaving)) =
            (pane.handover().copied(), pane.decoration(), pane.spare())
        else {
            return;
        };
        let share = handover.arrived(now);
        let insets = insets_between(leaving.own_insets(), frame.own_insets(), share);
        let corners = corners_between(leaving.own_corners(), frame.own_corners(), share);
        // Before the insets move: the rectangle a held window keeps.
        let outer = self.asked_outer(pane);
        let held = Self::held_in_a_size(pane);
        let window = pane.client().cloned();
        let Some(drawn) = self.panes.get_mut(id).and_then(Pane::frames_mut) else {
            return;
        };
        let moved = drawn.decoration.set_lead(insets);
        drawn.decoration.set_cut(Some(corners));
        if let Some((leaving, _)) = drawn.leaving {
            leaving.set_lead(insets);
            leaving.set_cut(Some(corners));
        }
        if !moved {
            return;
        }
        match window {
            Some(window) if held => self.fit_under_frame(id, &window, outer, now),
            _ => {
                if let Some(floor) = handover.floor {
                    self.keep_under(id, floor, now);
                }
                // A glide it is on was aimed at the rectangle the frame
                // reserved until now.
                // `tests::real_client::reflow_on_close::styles::a_window_that_changes_style_while_it_glides_is_aimed_where_it_will_be`.
                self.aim_at_itself(id, now);
            }
        }
    }

    /// The new frame is alone: both are as they are by themselves again, the
    /// client of a window held in a size is told its size, and the old
    /// style's effects are let go of.
    fn end_handover(&mut self, id: PaneId, now: Duration) {
        let Some(pane) = self.panes.get_mut(id) else {
            return;
        };
        let resized = pane
            .spare()
            .zip(pane.decoration())
            .is_some_and(|(was, is)| was.own_insets() != is.own_insets());
        if let Some(drawn) = pane.frames_mut() {
            for frame in
                std::iter::once(drawn.decoration).chain(drawn.leaving.map(|(leaving, _)| leaving))
            {
                frame.set_lead(frame.own_insets());
                frame.set_cut(None);
            }
        }
        pane.set_handover(None);
        if resized {
            self.configure_grown(id, now);
            self.trigger_relayout();
        }
        self.apply_style_rules();
    }
}
