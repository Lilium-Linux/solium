//! A window kept above the others (#424), `keep-above`, the order a window
//! manager gives the windows, `stack`, and the one place the stack is put in
//! order for both.
//!
//! The stack is the space's order, which `sync_panes` hands to the panes and
//! so to both the renderer and every hit test. Kept-above windows are moved
//! over the rest there, once, before it is read: so what is drawn on top is
//! what is clicked, and a click or the keyboard raising a window -- which
//! raises it to the very top of the space -- raises it only among its own
//! kind. A window manager's order is held the same way: whatever raises a
//! window it listed, it is back in its place before anything reads the
//! stack. Fullscreen, the bars and the lock are bands of their own
//! (`crate::stack`) and are not touched.

use crate::script::Parentage;

use super::*;

/// Where a window stands in the stack: the windows of each band are over
/// every window of the bands below it, and in their usual order among
/// themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Band {
    /// Every ordinary window.
    Ordinary,
    /// A window kept above, and the windows that belong to it -- its dialogs
    /// -- so a kept window's dialog is not put under it.
    Kept,
    /// The focused window, while it is fullscreen, and its modal dialogs: it covers a kept-above
    /// window as it covers everything else of the workspace, as in KWin.
    FocusedFullscreen,
}

/// Where the window manager's list has a window within its [`Band`], and how
/// many dialogs deep over that place it is.
type Rank = (usize, usize);

/// A window the list does not have: over every one it has, in the usual
/// order among themselves.
const UNLISTED: Rank = (usize::MAX, 0);

impl Solium {
    /// Have the windows stacked in `order`, the lowest first, from now on.
    /// `tests::real_client::reflow_on_close::above::a_listed_window_stays_where_the_list_has_it_whatever_raises_it`.
    pub(crate) fn stack(&mut self, order: Vec<u64>) {
        if self.stacking == order {
            return;
        }
        self.stacking = order;
        self.stack_in_order();
        self.redraw = true;
    }

    /// Let go of what a window manager held over the windows' looks: the
    /// order it gave them, which leaves each where it is, and the borders it
    /// drew round them.
    /// `tests::real_client::reflow_on_close::above::a_reload_forgets_the_order_and_the_borders`.
    pub(crate) fn forget_stack_and_borders(&mut self) {
        self.stacking.clear();
        for pane in self.panes.iter_mut() {
            if pane.set_border(crate::decoration::Insets::NONE, [0.0; 4]) {
                self.redraw = true;
            }
        }
    }

    /// Keep `pane`'s window above every window that is not, or stop; `None`
    /// toggles it. The space's stack is put in order at once, and the
    /// frame's layers are told `keptAbove` at their next draw.
    /// `tests::real_client::reflow_on_close::above::a_kept_above_window_stays_over_a_window_focused_after_it_and_takes_its_click`,
    /// `tests::real_client::reflow_on_close::above::toggled_off_a_window_is_stacked_as_any_other`.
    pub(crate) fn keep_above(&mut self, pane: crate::pane::PaneId, on: Option<bool>) {
        let Some(held) = self.panes.get_mut(pane) else {
            return;
        };
        let above = on.unwrap_or(!held.above());
        if held.above() == above {
            return;
        }
        held.set_above(above);
        // Turned on, it goes over the others in the space now, and the panes
        // take that order at the frame this asks for, as they take any
        // raise. Turned off, it stays where it is in the stack, which is over
        // them, until something else is raised over it, as a window clicked
        // last would.
        self.stack_in_order();
        self.redraw = true;
    }

    /// Put the space's stack in order: every window of a higher [`Band`] over
    /// every window of a lower one, each band in the window manager's order
    /// ([`Rank`]), and otherwise in the order it had. Nothing at all when no
    /// window is kept above and no order was given, which is every desktop
    /// that never asks. Called by `sync_panes` before it reads the stack.
    /// `tests::real_client::reflow_on_close::above::a_focused_fullscreen_window_covers_one_kept_above`.
    pub(crate) fn stack_in_order(&mut self) {
        if self.stacking.is_empty() && !self.panes.iter().any(Pane::above) {
            return;
        }
        // Bottom to top, as the space has them.
        let deep = self.panes.iter().count();
        let stack: Vec<((Band, Rank), Window)> = self
            .space
            .elements()
            .map(|window| {
                let place = (self.band_of(window), self.rank_of(window, deep));
                (place, window.clone())
            })
            .collect();
        if stack.windows(2).all(|pair| pair[0].0 <= pair[1].0) {
            return;
        }
        let mut ordered = stack;
        // Stable, so windows of one place keep the order they had.
        ordered.sort_by_key(|(place, _)| *place);
        for (_, window) in &ordered {
            self.space.raise_element(window, false);
        }
    }

    /// Where the window manager's order has `window`. A modal dialog is
    /// never under the window it belongs to, whatever the list says, up its
    /// chain of parents and no further than `deep`, so a cycle of them ends.
    /// A window on its way out, or shrinking back from fullscreen or
    /// maximised, is over the listed ones until it has: they are what it is
    /// uncovering.
    /// `tests::real_client::reflow_on_close::above::a_listed_dialog_is_never_under_its_window`.
    fn rank_of(&self, window: &Window, deep: usize) -> Rank {
        let Some(pane) = self.panes.of(window) else {
            return UNLISTED;
        };
        if pane.leaving() || pane.shrinking().is_some() {
            return UNLISTED;
        }
        let Some(own) = self
            .stacking
            .iter()
            .position(|listed| *listed == pane.id().get())
        else {
            return UNLISTED;
        };
        if deep == 0 || !self.is_modal(window) {
            return (own, 0);
        }
        let Parentage::Window(parent) = self.parent_of(window) else {
            return (own, 0);
        };
        let Some(parent) = self.panes.by_script_id(parent).and_then(Pane::client) else {
            return (own, 0);
        };
        match self.rank_of(parent, deep - 1) {
            UNLISTED => UNLISTED,
            (under, depth) => (own, 0).max((under, depth + 1)),
        }
    }

    /// Which band `window` is in. A modal dialog of the focused fullscreen
    /// window is in that one with it: under it, nobody could answer what the
    /// application waits for.
    fn band_of(&self, window: &Window) -> Band {
        let mut at = window.clone();
        for _ in 0..=self.panes.iter().count() {
            if workspaces::fullscreen(&at) && self.is_focused(&at) {
                return Band::FocusedFullscreen;
            }
            if !self.is_modal(&at) {
                break;
            }
            let Parentage::Window(parent) = self.parent_of(&at) else {
                break;
            };
            let Some(next) = self.panes.by_script_id(parent).and_then(Pane::client) else {
                break;
            };
            at = next.clone();
        }
        if self.kept_or_belongs_to_kept(window) {
            return Band::Kept;
        }
        Band::Ordinary
    }

    /// Whether `window` is kept above, or is the dialog of one that is, up
    /// its chain of parents. Bounded by the number of panes, so a cycle of
    /// parents, which neither protocol forbids, ends.
    fn kept_or_belongs_to_kept(&self, window: &Window) -> bool {
        let mut at = window.clone();
        for _ in 0..=self.panes.iter().count() {
            if self.panes.of(&at).is_some_and(Pane::above) {
                return true;
            }
            let Parentage::Window(parent) = self.parent_of(&at) else {
                return false;
            };
            let Some(next) = self.panes.by_script_id(parent).and_then(Pane::client) else {
                return false;
            };
            at = next.clone();
        }
        false
    }
}
