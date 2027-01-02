//! A window opening: launching a program and the loading stand-in shown until it arrives, giving
//! a new client its pane or the one opened for its launch, placing and animating it the first
//! time it has something to show, whether it takes the keyboard then (`first_focus`), and the
//! scripts' `open` event.

use super::*;

/// A process and the processes that started it, up to a few generations.
///
/// The program the compositor spawns is not always the one that connects: a
/// flatpak, a shell wrapper or a launcher forks and the client is a
/// grandchild. Walking up from the client finds the launch that started it
/// anyway. Bounded because this runs when a window appears and `/proc` is not
/// free, and because a chain longer than this is not a launch we started.
///
/// And the same walk for an application's playback stream, whose process may
/// be a helper its window's process started (#416, `services::audio::pw`).
pub(crate) fn ancestry(pid: u32) -> Vec<u32> {
    const GENERATIONS: usize = 8;
    let mut family = Vec::with_capacity(GENERATIONS);
    let mut current = pid;
    for _ in 0..GENERATIONS {
        family.push(current);
        // Field 4 of /proc/<pid>/stat is the parent. The command name in
        // field 2 may contain spaces and parentheses, so the tail is taken
        // from the last ')' rather than by splitting the whole line.
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{current}/stat")) else {
            break;
        };
        let Some(tail) = stat.rsplit_once(')') else {
            break;
        };
        let Some(parent) = tail
            .1
            .split_whitespace()
            .nth(1)
            .and_then(|field| field.parse::<u32>().ok())
        else {
            break;
        };
        if parent <= 1 {
            break;
        }
        current = parent;
    }
    family
}

/// What a launch's token coming back on a window made of it, as
/// [`Solium::claim_into`] answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Claimed {
    /// The window is in the pane the token was minted for, now or already:
    /// the launch's arrival, and nothing else to do with the token.
    Arrived,
    /// The window was there before the launch (#177). An application that
    /// keeps one instance passed the launch on to the instance running, and
    /// that one brought forward the window it had. The launch's pane has
    /// dissolved; the window stays where it is, and the token is an
    /// activation, which the scripts hear as `activate(id, "launch")`.
    Relaunched,
    /// Neither: an ordinary request to be brought forward.
    Ordinary,
}

impl Claimed {
    /// The reason `activate` gives the scripts for a token that did not
    /// arrive anywhere. `relaunch::relaunching_an_application_tells_the_scripts_no_close_for_its_window`
    /// and `relaunch::a_genuine_activation_is_told_as_a_request_and_the_view_stays_where_it_is`.
    pub(super) const fn why(self) -> &'static str {
        match self {
            Self::Relaunched => "launch",
            Self::Arrived | Self::Ordinary => "request",
        }
    }
}

/// What the scripts did with a window opening, as [`Solium::trigger_open`]
/// reports it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Opened {
    /// A script answered with commands of its own, so the built-in open
    /// animation is not wanted.
    handled: bool,
    /// A script asked for the keyboard to go somewhere -- a `focus`
    /// among its commands. Where a new window's keyboard goes is then the
    /// script's decision and not [`Solium::offer_keyboard`]'s: see
    /// `a_script_that_moves_the_keyboard_at_open_has_the_last_word`.
    focused: bool,
}

/// What kind of client a window is. Named for [`first_focus`], which gives
/// both kinds the same answer, and on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientKind {
    /// An `xdg_toplevel`.
    Xdg,
    /// A managed XWayland window: Steam, a Wine game, anything X11.
    X11,
}

impl ClientKind {
    fn of(window: &Window) -> Option<Self> {
        Self::from_roles(window.toplevel().is_some(), window.x11_surface().is_some())
    }

    /// The kind a window with these roles is, apart from [`Self::of`] so it
    /// can be asked about an X11 window, which a test cannot make. `None` for a
    /// window with neither role, which smithay's `Window` cannot be today.
    /// `a_managed_x11_window_is_offered_the_keyboard_as_an_xdg_one_is`.
    pub(super) const fn from_roles(xdg: bool, x11: bool) -> Option<Self> {
        if xdg {
            Some(Self::Xdg)
        } else if x11 {
            Some(Self::X11)
        } else {
            None
        }
    }
}

/// How a window is given the keyboard as it is first shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FirstFocus {
    /// Through [`Solium::focus_window`], as a click or `focus` would be:
    /// raised, handed the keyboard through the gate, activated in X11's own
    /// terms, and announced to the scripts as `focus`.
    Focus,
    /// Not at all: the keyboard stays where it was.
    Stay,
}

/// The rule [`Solium::offer_keyboard`] applies, apart so that it can be asked
/// about an X11 window, which a test cannot make: an `X11Surface` needs a live
/// XWayland.
///
/// **Both kinds, and the same answer for both.** Until #134's review an X11
/// window got the keyboard as it opened only because `scrolling.lua` focused
/// every window but a dialog that opened, whether or not it was in charge.
/// Nobody had decided that; `new_toplevel`, which gave an xdg window the
/// keyboard, never sees an X11 one. When that stray call was stopped, Steam and
/// every Wine game opened with the keyboard left on the window before. Both kinds are named in the match so
/// that leaving one out again is an edit to this function and to
/// `a_managed_x11_window_is_offered_the_keyboard_as_an_xdg_one_is`, rather than
/// a line somewhere that forgets.
///
/// Only a managed window: an unmanaged one is a menu, a tooltip or a splash,
/// placed by its client (`xwayland.rs`'s `places_itself`). And only one headed
/// somewhere the user can see, which is [`Solium::on_stage`].
///
/// **The kind is an `Option`, so that the whole decision is here.**
/// `offer_keyboard` used to return early when [`ClientKind::of`] answered
/// nothing, and in #134's first round that early return was the line --
/// `toplevel().is_none()` -- that left every X11 window without the keyboard.
/// A kind nobody knows is `Stay` here instead, and `offer_keyboard` asks this
/// once with no return of its own:
/// `a_managed_x11_window_is_offered_the_keyboard_as_an_xdg_one_is` pins the
/// rule, [`ClientKind::from_roles`] and that shape.
pub(super) const fn first_focus(
    kind: Option<ClientKind>,
    managed: bool,
    on_stage: bool,
) -> FirstFocus {
    match kind {
        Some(ClientKind::Xdg | ClientKind::X11) => {
            if managed && on_stage {
                FirstFocus::Focus
            } else {
                FirstFocus::Stay
            }
        }
        None => FirstFocus::Stay,
    }
}

impl Solium {
    /// Give a newly mapped client a pane, and answer with its id.
    ///
    /// Where a window enters the compositor. `sync_panes` would notice it at
    /// the next refresh anyway; doing it here is what makes the id exist for
    /// the script that is about to be told the window opened.
    pub(crate) fn take_pane(&mut self, window: Window) -> u64 {
        let slot = self.real_geometry(&window).unwrap_or_default();
        self.panes.mapped(window, slot, self.clock.now()).get()
    }

    /// A pane for a surface that places itself: a menu, a tooltip, a drag icon.
    ///
    /// Unmanaged, so no layout ever sees it, and bare, so it never grows a
    /// titlebar. Both matter: without the first, dragging a text selection out
    /// of an application reflows the whole desktop to make room for the drag
    /// icon; without the second, a tooltip gets a title bar.
    pub(crate) fn take_unmanaged_pane(&mut self, window: Window) {
        let slot = self.real_geometry(&window).unwrap_or_default();
        let id = self.panes.mapped(window, slot, self.clock.now());
        if let Some(pane) = self.panes.get_mut(id) {
            pane.unmanage();
        }
        self.decorations.set_bare(&mut self.panes, id);
    }

    /// Which process a client belongs to, as the kernel reports it.
    ///
    /// The compositor's own view of who is on the other end of the socket, not
    /// anything the client said about itself.
    pub(crate) fn client_pid(&self, window: &Window) -> Option<u32> {
        let surface = window.wl_surface()?;
        let client = surface.client()?;
        let credentials = client.get_credentials(&self.display_handle).ok()?;
        u32::try_from(credentials.pid).ok()
    }

    /// Which process a window belongs to, as the `window` rows and the
    /// `Windows` model both say it: a Wayland window's connection, as the
    /// kernel reports it ([`Self::client_pid`]); an X11 window's own X
    /// connection, as Xwayland reports it, or failing that the
    /// `_NET_WM_PID` the window set -- and never its Wayland connection's,
    /// which is Xwayland itself for every X11 window. `None` when it cannot
    /// be told. `crate::models::windows::tests::an_x11_window_is_never_given_the_pid_of_its_connection`.
    pub(crate) fn window_pid(&self, window: &Window) -> Option<u32> {
        crate::models::windows::pid_of(
            window
                .x11_surface()
                .map(|x11| crate::xwayland::client_pid(x11).or_else(|| x11.pid())),
            || self.client_pid(window),
        )
    }

    /// Move a client into the window that was opened for its launch.
    ///
    /// The late half of adoption. `new_toplevel` matches on the process and
    /// gets it right for anything that stays as the process we spawned; a
    /// program whose launcher forks and exits breaks that chain and opens a
    /// window of its own. When it then activates with the token we gave it,
    /// this puts it where it belonged: the window it was already in is retired
    /// and its content moves to the one that has been waiting.
    ///
    /// Answers [`Claimed::Arrived`] when the token was this window's own -- it
    /// is in the window the token was minted for, now or already -- so that
    /// only a token that is not falls through to being a request for focus.
    ///
    /// **Already** is the ordinary case, and it is asked first. An application
    /// that is itself the process `spawn` started was adopted by its pid
    /// in `new_toplevel`, so by the time it activates with the token it was
    /// handed -- GTK, Qt and winit all do, alacritty among them -- its window
    /// is no longer loading. Asked after the loading test, as it was, this
    /// answer was never reached for any such window: the token fell through,
    /// `request_activation` focused the window wherever it was, and with
    /// `follow_overflow = false` that was a workspace nobody is looking at
    /// (#134 review). The keyboard for a launched window is
    /// [`Self::offer_keyboard`]'s to decide, at its first frame, and a token
    /// that only says "this is the window you opened for me" is not a second
    /// opinion. Nor a brief one: `request_activation` now takes the keyboard
    /// back off a window nobody can see, but a window focused on the way has
    /// still been told it had the keyboard and the clipboard, and the scripts
    /// that it was focused. `a_launched_window_parked_on_a_hidden_workspace_does_not_take_the_keyboard_by_its_own_token`
    /// sends the token before the first frame, as winit does, and after, and
    /// asserts both; `a_launched_window_on_screen_takes_the_keyboard_when_it_activates_with_its_own_token`
    /// is the other half.
    ///
    /// **A window older than the launch is never claimed** (#177), and the
    /// launch's pane dissolves instead: [`Claimed::Relaunched`]. See below.
    pub(super) fn claim_into(&mut self, pane: crate::pane::PaneId, surface: &WlSurface) -> Claimed {
        let Some(window) = self.window_for(surface) else {
            return Claimed::Ordinary;
        };
        let Some(wrong) = self.panes.id_of(&window) else {
            return Claimed::Ordinary;
        };
        if wrong == pane {
            return Claimed::Arrived;
        }
        // Still waiting, or already given up on.
        if !self.panes.get(pane).is_some_and(Pane::is_loading) {
            return Claimed::Ordinary;
        }
        // **A window that was there before the launch is not its arrival.**
        // An application that keeps one instance -- Firefox, Telegram, any
        // GTK or Qt one with the flag -- passes a second launch to the
        // instance running, and that instance brings forward the window it
        // already has, with this launch's token. Claimed, that window left its
        // workspace for the one in view and changed its id, and the scripts
        // heard it close (#177). A window that maps for the launch -- one per
        // activation, or a forking launcher's -- is newer than the launch's
        // pane, and is claimed below as it always was.
        //
        // **Older is one comparison**, because a pane's id is when it was
        // made: see `PaneId::next`. So the launch's pane goes as one whose
        // application never came does, fading where it stood while the
        // layout closes up, and the token is an activation like any other: the
        // window stays where it lives, with its id, and nothing tells the
        // scripts it closed.
        // `relaunch::relaunching_an_application_in_tiling_on_the_workspace_in_view_grows_its_window_back_into_its_own_tile`
        // and `relaunch::relaunching_an_application_tells_the_scripts_no_close_for_its_window`;
        // `relaunch::a_window_opened_for_a_relaunch_still_arrives_in_the_window_opened_for_the_launch`
        // is the other side.
        if wrong < pane {
            tracing::debug!(
                pane = pane.get(),
                window = wrong.get(),
                "an application already running answered its launch with a window it had, \
                 and the window opened for the launch dissolves"
            );
            self.depart(pane);
            self.redraw = true;
            return Claimed::Relaunched;
        }

        // **A window standing in for this launch that brings its token is
        // still standing in** (#295). The token is the launch's, so it has
        // arrived and asks for nothing more; but it says only that the window
        // is the application's, which a splash is too: Vesktop's splash
        // brings it, a second before the main window that fills the pane.
        // Claimed into the pane, it is the bug this fixed. See
        // `Self::stand_aside`.
        if self.panes.get(wrong).and_then(Pane::stands_for) == Some(pane) {
            return Claimed::Arrived;
        }

        let covered = self
            .real_geometry(&window)
            .and_then(|real| self.output_of(real));
        if let Some(held) = self.panes.get_mut(pane) {
            held.adopt(window.clone());
            // Claimed by its token: it is the application's whatever it is,
            // and has been shown already, in the window it opened in.
            held.arrived();
        }
        // The pane it opened in goes, and with it the frame and the id nothing
        // should have learned. Retired rather than left empty: `sync_panes`
        // would drop it anyway, and the layout is told now rather than a frame
        // late.
        //
        // **At once, with no fade, and removed before it is told** -- the one
        // way a window leaves that does not go through `Self::depart` (#126).
        // It is a merge, not a close: the client it held is still on screen,
        // in the pane above, and a fade here would draw a second copy of it
        // leaving. Removed first because for this one line both panes hold
        // the same `Window`, and `close`'s snapshot would list it twice.
        self.panes.remove(wrong);
        // Into the slot that was kept for it, as a window that arrives by its
        // process is put there (#136): left where it had opened, it was drawn
        // there, beside the room the layout had made for it.
        // `asking::a_window_claimed_by_its_token_takes_the_slot_kept_for_it`.
        // Its first frame has been drawn, so the hold's patience runs now.
        self.take_slot_as_it_is(pane, &window, covered);
        self.arrival_drawn(pane, self.clock.now());
        self.trigger_close(wrong);
        // The launch's window had no name until now, and has one: a window
        // rule is asked of it (#56), as where its application arrived by its
        // process and named itself after.
        // `rules::a_rule_reaches_a_launched_window_its_token_claims`.
        self.tell_renamed(&window);
        tracing::debug!(
            pane = pane.get(),
            was = wrong.get(),
            "an application arrived in its window, by token"
        );
        // **The window it arrived in may be one nobody can see**, and the
        // window that moved into it may already have the keyboard: it opened on
        // screen, as a window of its own, and was offered it there. The
        // keyboard does not follow it onto a hidden workspace; `hand_off_keyboard`
        // does nothing for a window that does not have it.
        // `a_focused_window_claimed_into_a_pane_on_a_hidden_workspace_gives_the_keyboard_up`.
        if !self.pane_on_stage(pane) {
            self.hand_off_keyboard(&window);
        }
        self.redraw = true;
        Claimed::Arrived
    }

    /// Tell the scripts a window asked to be brought forward, once the
    /// compositor has answered it, and why: see [`Claimed::why`], or `refused`
    /// for one the user's hand was not behind (#136). Fired from
    /// `request_activation` alone, for every token that did not arrive.
    pub(super) fn trigger_activate(&mut self, pane: crate::pane::PaneId, why: &'static str) {
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = scripts.activated(pane.get(), why, snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// Give a mapped client to the window that was opened for it, or open a
    /// new one.
    ///
    /// The whole point of the refactor arrives here. A client whose process is
    /// the one a window has been waiting for becomes that window's content:
    /// same id, same slot, same frame with the same animation still running in
    /// it. Nothing is created and nothing is replaced, so nothing downstream
    /// ever learns that the window used to be empty.
    ///
    /// Everything that can go wrong ends in an ordinary window. A client that
    /// re-execs or forks past the ancestor walk, one whose window was closed
    /// while it was still starting, one nobody asked for — each of them opens
    /// the old way. A missed adoption is a window that appears normally; it is
    /// never a window that is lost.
    ///
    /// Must happen where the window is mapped rather than later: `sync_panes`
    /// gives any client it finds without a pane one of its own, and by then
    /// there would be two windows for one application.
    pub(super) fn adopt_or_open(&mut self, window: Window) -> u64 {
        let waiting = match self.client_pid(&window) {
            Some(pid) => self.panes.awaiting(&ancestry(pid)),
            None => None,
        };
        let Some(id) = waiting else {
            return self.take_pane(window);
        };
        let Some(pane) = self.panes.get_mut(id) else {
            return self.take_pane(window);
        };
        pane.adopt(window);
        tracing::debug!(pane = id.get(), "an application arrived in its window");
        self.take_slot(id);
        id.get()
    }

    /// Put the window a pane has just adopted into the pane's slot.
    fn take_slot(&mut self, id: crate::pane::PaneId) {
        let Some(slot) = self.panes.get(id).map(Pane::slot) else {
            return;
        };

        // Told its size straight away, rather than on its first commit. A
        // client that learns its size only after it has drawn paints one frame
        // at a size it chose for itself, and that frame is visible -- so the
        // window that has been standing there at the right size all along
        // flickers to the wrong one and back at the exact moment it fills.
        // `new_toplevel` sends nothing before this, so this is the client's
        // first configure and not its second (#295).
        //
        // **And held at its slot until it answers** (#295), as a window a
        // fullscreen change has told a new size is (`hold_for_answer`). A
        // client may still draw once at a size of its own before it answers
        // -- one that acked nothing yet, or one that is slow -- and the pane
        // was drawn at that size, in the corner of its slot, for that frame.
        // The hold keeps the slot the pane's rectangle and the scene over it
        // until the client commits what it was asked for. Its patience runs
        // from the client's first frame (`show_if_new`), not from here: a
        // client may take a second to draw anything at all, and nothing of it
        // is on screen meanwhile.
        if let Some(window) = self.panes.get(id).and_then(Pane::client).cloned() {
            size_window(&window, slot);
            self.map_stacked(window.clone(), slot.loc, false);
            self.hold_arrival(id, &window, self.clock.now());
        }
    }

    /// [`Self::take_slot`], for a window that has been shown somewhere already
    /// and may have gone fullscreen there, on `covered`, or maximised: a game
    /// goes on covering its monitor, with the slot as its way back. A
    /// maximised one is let into a tile, as one its client asks for in a tile
    /// is, and is maximised again where there is none.
    /// `asking::a_window_claimed_while_it_covers_its_monitor_goes_on_covering_it`.
    fn take_slot_as_it_is(
        &mut self,
        id: crate::pane::PaneId,
        window: &Window,
        covered: Option<Output>,
    ) {
        let states = window_state::states(window);
        let Some((slot, tiled)) = self
            .panes
            .get(id)
            .map(|pane| (pane.slot(), pane.placed().is_some()))
        else {
            return;
        };
        if states.fullscreen {
            window_state::write_fullscreen(window, false);
            if let Some(pane) = self.panes.get_mut(id) {
                pane.set_restore(Some(slot));
            }
            self.map_stacked(window.clone(), slot.loc, false);
            self.fullscreen(window, covered);
            return;
        }
        if states.maximized {
            window_state::write_maximized(window, false);
        }
        self.take_slot(id);
        if states.maximized && !tiled {
            self.maximize_toggled(window, window_state::Asker::Client);
        }
    }

    /// Hand a window that arrived in a launch's pane back, if it cannot take
    /// the pane's slot, and show it on its own while the pane goes on waiting
    /// (#295). Asked at every commit until the window is first shown, after
    /// [`Self::notice_limits`] and before [`Self::show_if_new`]: the size
    /// limits that decide it are double-buffered, so they are known from the
    /// client's first commit and not at `new_toplevel`, where the window was
    /// adopted.
    ///
    /// **Which window that is: one that names one size and only one.** An
    /// `xdg_toplevel` whose minimum is its maximum, both set, and not the
    /// slot's size. That is what an application's splash says -- Vesktop's is
    /// 300x350 and maps a second or more before the main window, which is a
    /// second window of the same process -- and it is a window that can never
    /// be the slot's size whatever it is told, so putting it in the slot only
    /// draws the slot at its size. Adopted, the pane shrank to the splash,
    /// left with it, and the main window opened as a window of its own.
    /// Weighed and not used: a window that unmaps before another of the same
    /// application maps is the definition, but is known only afterwards, and
    /// the pane has been drawn at the splash's size by then; a parent is set
    /// by dialogs, not splashes, and before a main window there is nothing to
    /// be the parent of; X11's `_NET_WM_WINDOW_TYPE_SPLASH` is already
    /// unmanaged (`xwayland::places_itself`) and an X11 window is never
    /// adopted. A window with a minimum and no matching maximum, however
    /// large, is an application's window, and its launch's pane takes it as
    /// it always has (`a_launched_window_whose_minimum_does_not_fit_goes_where_overflow_says`).
    ///
    /// **Shown, without taking the slot**: an unmanaged pane of its own, so
    /// no layout makes room for it and nothing sizes it, bare, drawn at its
    /// own size over the middle of the launch's pane and just above it
    /// (`Panes::sync`), and not given the keyboard. The launch's pane goes on
    /// as it was before the window arrived -- same id, slot, frame, scene and
    /// patience -- and the next window of the application arrives in it, with
    /// the crossfade every launch has. If the window was the application's
    /// after all -- a calculator that cannot be resized -- it says so by still
    /// being there when the launch's patience runs out, and becomes an
    /// ordinary window then: [`Self::promote`]. Not by bringing the launch's
    /// activation token, which a splash brings too (Electron's does), so that
    /// is no evidence either way (`claim_into`). Until then it is on screen
    /// and takes the pointer, but not the keyboard.
    /// `launch_splash::a_splash_is_shown_over_the_launch_and_the_main_window_takes_the_slot`.
    pub(super) fn stand_aside(&mut self, window: &Window) {
        let Some(launch) = self.panes.id_of(window) else {
            return;
        };
        let Some(held) = self.panes.get(launch).filter(|held| held.arriving()) else {
            return;
        };
        let limits = crate::state::limits_of(window);
        if !limits.fixed() || limits.max == held.slot().size {
            return;
        }
        let Some(window) = self.panes.get_mut(launch).and_then(Pane::give_back_launch) else {
            return;
        };
        self.answering.retain(|held| held.pane != launch);
        // The launch's frame, as `open_loading` gave it: the client may have
        // asked to draw its own decorations, which took it away and grew the
        // slot into its room (`decorate`). The window keeps its shape: the
        // slot gives the room back.
        if let Some(outer) = self.pane_outer_of(launch) {
            self.decorations.unset_bare(&mut self.panes, launch);
            self.decorations
                .insert(&mut self.panes, launch, outer.size.w, outer.size.h);
            let slot = inner(outer, self.insets_of(launch));
            if let Some(held) = self.panes.get_mut(launch) {
                held.set_slot(slot);
            }
        }
        let now = self.clock.now();
        let size = window.geometry().size;
        let at = self.space.element_location(&window).unwrap_or_default();
        let stand_in = self
            .panes
            .mapped(window.clone(), Rectangle::new(at, size), now);
        if let Some(pane) = self.panes.get_mut(stand_in) {
            pane.unmanage();
            pane.stand_for(Some(launch));
        }
        self.decorations.set_bare(&mut self.panes, stand_in);
        // Told it may be the size it chose, which is what it was going to be.
        if let Some(toplevel) = window.toplevel() {
            toplevel.with_pending_state(|state| state.size = None);
            if toplevel.is_initial_configure_sent() {
                toplevel.send_pending_configure();
            }
        }
        tracing::debug!(
            pane = launch.get(),
            stand_in = stand_in.get(),
            "a window that cannot fill its launch's window is shown over it instead"
        );
        self.redraw = true;
    }

    /// A window that stood in for a launch is the application's window after
    /// all (#295): the launch's pane goes, as one whose application never came
    /// does, and the window becomes an ordinary one -- managed, framed as its
    /// client agreed, placed by the layouts through `open`, and offered the
    /// keyboard -- where it stands. Reached by the launch's patience running
    /// out while it is still there (`settle_loading`).
    /// `launch_splash::a_window_still_standing_in_when_the_launchs_patience_runs_out_becomes_the_window`.
    pub(super) fn promote(&mut self, stand_in: crate::pane::PaneId) {
        let Some(launch) = self.panes.get(stand_in).and_then(Pane::stands_for) else {
            return;
        };
        let Some(window) = self.panes.get(stand_in).and_then(Pane::client).cloned() else {
            return;
        };
        tracing::debug!(
            pane = launch.get(),
            window = stand_in.get(),
            "the window standing in for a launch is the application's, and the launch's \
             window dissolves"
        );
        if self.panes.get(launch).is_some_and(Pane::is_loading) {
            self.depart(launch);
        }
        if let Some(pane) = self.panes.get_mut(stand_in) {
            pane.manage();
            pane.stand_for(None);
        }
        self.decorations.unset_bare(&mut self.panes, stand_in);
        if let Some(toplevel) = window.toplevel()
            && let Some(mode) = toplevel.with_pending_state(|state| state.decoration_mode)
        {
            self.decorate(toplevel, mode);
        }
        self.introduce(&window, stand_in);
        self.redraw = true;
    }

    /// Start a program as a client of this compositor, from
    /// [`crate::launch::command`]: with the environment Solium was started
    /// with and no descriptor beyond stdio, and the session's own variables on
    /// top. `launch::tests::a_spawned_program_gets_the_environment_solium_started_with`
    /// and `launch::tests::a_spawned_program_holds_no_descriptor_beyond_stdio`.
    pub(crate) fn spawn(&mut self, program: &str, args: &[String]) {
        let mut process = self.client_process(program, args);

        // Before the fork, so the window is on screen and the other windows
        // have moved aside by the time the program has been asked to start.
        let pane = self.begin_loading(program, None);
        let entry = crate::apps::launched(&self.apps, program, args).map(|entry| entry.id.clone());
        if let Some(pane) = self.panes.get_mut(pane) {
            pane.set_launched_as(entry);
        }

        // And a token in the child's environment, naming the window we just
        // opened for it.
        //
        // This is what makes the window find its application whatever the
        // application does to its own processes. Matching on the pid works
        // right up until a launcher forks and exits -- Firefox does -- and then
        // the chain from the client runs into init and stops. A token does not
        // care: we made it, we handed it over, and whatever comes back holding
        // it is the thing we launched.
        let token = self.launch_token(pane);
        process.env("XDG_ACTIVATION_TOKEN", &token);
        // The older spelling, for programs that only look for that one.
        process.env("DESKTOP_STARTUP_ID", &token);

        match process.spawn() {
            Ok(child) => {
                tracing::info!(program, socket = self.socket_name, "spawned");
                // And it learns whose process to wait for here, because there
                // was no process to name a moment ago.
                if let Some(pane) = self.panes.get_mut(pane) {
                    pane.expect(child.id());
                }
                reap(child, program);
            }
            Err(err) => {
                // Nothing is coming, so the window goes now rather than
                // sitting there for the whole of `patience` promising
                // otherwise. The layout is told, and closes the gap, while the
                // window fades out of it. See `Self::depart`.
                self.depart(pane);
                self.redraw = true;
                tracing::warn!(?err, program, "could not spawn");
            }
        }
    }

    /// Start a program that shows no window (`run`, #319): the child
    /// [`Self::spawn`] starts, but with no loading window opened for it and no
    /// activation token, since nothing will come back to fill either.
    /// `tests::a_program_run_in_the_background_opens_no_window`.
    pub(crate) fn run(&mut self, program: &str, args: &[String]) {
        match self.client_process(program, args).spawn() {
            Ok(child) => {
                tracing::debug!(program, "ran");
                reap(child, program);
            }
            Err(err) => tracing::warn!(?err, program, "could not run"),
        }
    }

    /// Start a program whose output comes back (`run{}`, #472): the
    /// child [`Self::run`] starts, with its output piped to `crate::runs`
    /// and stdin on `/dev/null`.
    pub(crate) fn run_read(&mut self, request: crate::runs::Request) {
        let Some((program, args)) = request.argv.split_first() else {
            return;
        };
        let process = self.client_process(program, args);
        let now = self.clock.now();
        self.runs.start(request, process, now);
    }

    /// The child every program Solium starts is: from
    /// [`crate::launch::command`], with its arguments, stdin and stdout on
    /// `/dev/null`, stderr Solium's, and the session's own variables.
    fn client_process(&self, program: &str, args: &[String]) -> std::process::Command {
        use std::process::Stdio;

        let mut process = crate::launch::command(program);
        process
            .args(args)
            // Without this the child inherits the *host* display and opens its
            // window next to the compositor rather than inside it.
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // Errors are inherited, not discarded. A program that refuses to
            // start says why on stderr, and swallowing that leaves "the
            // binding does nothing" as the only symptom of a dozen different
            // causes.
            .stderr(Stdio::inherit());

        // Our own X server if we have one, and emphatically not the host's if
        // we do not. Inheriting DISPLAY is worse than it sounds: a Qt or GTK
        // program prefers X11 when it is set, connects to the *host's*
        // XWayland, and opens its window on the host desktop. The spawn logs
        // success, nothing errors, and no window ever appears here.
        match self.x11_display {
            Some(number) => process.env("DISPLAY", format!(":{number}")),
            None => process.env_remove("DISPLAY"),
        };
        // The desktop systemd and D-Bus activation were told, `Lilium` when
        // the session file named none, rather than none at all.
        // `session::tests::the_desktop_is_lilium_unless_the_session_said_otherwise`.
        process.env(
            "XDG_CURRENT_DESKTOP",
            crate::session::desktop(std::env::var("XDG_CURRENT_DESKTOP").ok()),
        );
        if std::env::var_os("XDG_SESSION_TYPE").is_none() {
            process.env("XDG_SESSION_TYPE", "wayland");
        }
        process
    }

    /// An activation token naming the window opened for a launch, for the
    /// launched program's environment. Apart from [`Self::spawn`] so that a
    /// test can hand its own client the token a launch would have.
    pub(super) fn launch_token(&mut self, pane: crate::pane::PaneId) -> String {
        let data = XdgActivationTokenData::default();
        data.user_data.insert_if_missing(|| LaunchedFor(pane));
        let (token, _) = self.activation_state.create_external_token(data);
        token.as_str().to_owned()
    }

    /// Put a stand-in on screen for an application that was just asked for.
    ///
    /// At the pointer, because that is where the asking happened and where the
    /// eye already is. It is not where the window will end up -- the layout
    /// decides that when the window exists -- but the window grows out of this
    /// rect when it arrives, so the movement is continuous either way.
    /// Open a window for an application that has been asked for.
    ///
    /// The window's life begins here rather than when the client connects: it
    /// takes a slot, the other windows move aside for it, and it can be closed
    /// while it waits. What arrives later maps *into* it.
    ///
    /// Its first slot is under the pointer, because that is where the asking
    /// happened and where the eye already is. The layout is told immediately
    /// and usually moves it somewhere better in the same breath — which is the
    /// point: the arrangement settles before the application has done
    /// anything at all.
    pub(crate) fn begin_loading(&mut self, program: &str, pid: Option<u32>) -> crate::pane::PaneId {
        let name = std::path::Path::new(program)
            .file_name()
            .map_or(program, |name| name.to_str().unwrap_or(program));
        // Resolved now, so reloading the configuration mid-wait does not
        // change what a window already on screen looks like halfway through.
        let source = crate::pane::loading_source(self.loading.scene.as_deref());
        // Built here rather than at the first draw: the scene is what the
        // window *is* until its application arrives, and a window that is
        // empty for its first frame is a window that flickers.
        let properties = format!(
            "{{\"program\":\"{}\",\"waited\":0}}",
            name.replace('"', "'")
        );
        let scene = match crate::surface::ShellSurface::new(source.clone(), &properties) {
            Ok(scene) => Some(scene),
            Err(err) => {
                // The window still opens. It takes its slot, it can be closed,
                // and its application will still arrive in it -- it just has
                // nothing to show meanwhile, which beats not opening.
                tracing::warn!(
                    ?err,
                    program = name,
                    "no scene for a window that is loading"
                );
                None
            }
        };
        self.open_loading(name, pid, source, scene)
    }

    /// The rest of [`Self::begin_loading`]: the window itself, once its scene
    /// has been built, or has failed to be and is `None`.
    ///
    /// Apart so that a test can open a window for an application without
    /// starting Qt, which a test process holding a raw libwayland connection
    /// does not survive -- see
    /// `changed_output_resends_fractional_scale_and_unchanged_output_does_not`.
    /// Everything a layout hears and does about the window is on this side of
    /// the cut, and `None` is the path a failed scene already takes.
    pub(super) fn open_loading(
        &mut self,
        name: &str,
        pid: Option<u32>,
        source: std::path::PathBuf,
        scene: Option<crate::surface::ShellSurface>,
    ) -> crate::pane::PaneId {
        // A window's worth of screen from the very first frame, before anyone
        // is asked where it should go. A layout usually moves it in the same
        // breath, but this is what it falls back to -- and the fallback has to
        // be the shape of the window that is coming, because for a floating
        // arrangement this *is* where the window ends up. Getting this wrong
        // is not subtle: the application arrives sized to whatever is here.
        let area = self.launch_slot();
        let id = self.panes.open(Pane::loading(
            name,
            pid,
            area,
            source,
            scene,
            self.clock.now(),
        ));

        // Built whether or not it will be drawn yet. The room it takes is
        // reserved from the first frame, so the window is the same shape
        // before and after its application arrives -- and it is the *same*
        // frame, keyed by pane, so whatever animation is running in it carries
        // straight through the handover instead of starting again.
        self.decorations
            .insert(&mut self.panes, id, area.size.w, area.size.h);
        // And the frame's share comes off the slot, exactly as it does for a
        // window the layout placed, so the client is sized to the same rect
        // either way.
        let client = inner(area, self.insets_of(id));
        if let Some(pane) = self.panes.get_mut(id) {
            pane.set_slot(client);
        }
        tracing::debug!(program = name, ?pid, "a window opened for an application");
        self.launched_by_seat(id);

        // Told as an *open*, not as a relayout. A layout keeps its own
        // arrangement and adds to it when it hears a window opened; a relayout
        // only re-runs what it already holds, so the new window would never
        // join. This is the whole of "the other windows move aside": the
        // window opened, and it opened before its application existed.
        //
        // Unless it was asked not to. `reserves_a_slot` has to gate the event
        // and not only the snapshot: a layout that has been told a window
        // opened keeps it in its own arrangement, and would go on placing it
        // however the snapshot were filtered afterwards.
        if self.loading.reserves_a_slot {
            self.trigger_open(id);
            if let Some(held) = self.panes.get_mut(id) {
                held.set_swap(None);
            }
        }
        // The window is on screen from here, its loading scene in it, so what
        // brings it in plays now and not again when its application arrives.
        // `tests::real_client::reflow_on_close::transitions::a_launched_window_opens_through_its_effect_once`.
        self.open_with_effect(id);
        self.redraw = true;
        id
    }

    /// Give up on applications that never arrived.
    ///
    /// A window that waits forever holds a slot forever. It goes exactly as if
    /// it had been closed, and the layout is told — so the arrangement heals
    /// rather than keeping a gap for something that is not coming.
    ///
    /// Returns whether anything went, so the backend redraws.
    pub(crate) fn settle_loading(&mut self, now: std::time::Duration) -> bool {
        let patience = self.loading.patience;
        let gone: Vec<(crate::pane::PaneId, String)> = self
            .panes
            .iter()
            // `is_loading` as well, because `expired` answers for a pane whose
            // client has gone too, and that one is `settle_leaving`'s to drop.
            // (`depart` would do nothing with it -- it has gone already -- but
            // the log line below would call it an application that never came.)
            .filter(|pane| pane.is_loading() && pane.expired(now, patience))
            .map(|pane| (pane.id(), pane.program().unwrap_or_default().to_owned()))
            .collect();
        if gone.is_empty() {
            return false;
        }
        for (id, program) in gone {
            // A window standing in for it is the application's after all
            // (#295): it is still there when the patience is out, which a
            // splash is not. It takes over, and the launch's window goes the
            // same way as below. See `Self::promote`.
            let standing = self
                .panes
                .iter()
                .find(|pane| pane.stands_for() == Some(id))
                .map(Pane::id);
            if let Some(stand_in) = standing {
                self.promote(stand_in);
                continue;
            }
            tracing::info!(program, "gave up on an application that never arrived");
            // The way every window goes: the layout is told while the pane is
            // still here, and it fades out of its place as the layout closes
            // up -- the scene that stood in for the application fading as a
            // closed window does. This used to remove the pane first so that
            // "a layout should not be laying out around a window that is
            // already gone", which `close`'s own snapshot now answers for every
            // route alike: the window is listed there as leaving, and in no
            // event after it. See `Self::depart`.
            self.depart(id);
        }
        self.redraw = true;
        true
    }

    /// Where a window goes when nothing else has an opinion about it.
    ///
    /// A window's worth of screen, inset from the work area. Used for a window
    /// opened for an application when no layout placed it — floating, or no
    /// scripts at all — so that what is on screen while the application starts
    /// is the shape and size of the window that is coming.
    fn launch_slot(&self) -> Rectangle<i32, Logical> {
        let area = self
            .work_area()
            .unwrap_or_else(|| Rectangle::new((0, 0).into(), (1280, 800).into()));
        let inset = 48;
        Rectangle::new(
            (area.loc.x + inset, area.loc.y + inset).into(),
            (
                (area.size.w - inset * 2).max(200),
                (area.size.h - inset * 2).max(150),
            )
                .into(),
        )
    }

    /// Place and animate a window the first time it has something to show.
    ///
    /// Both belong to this moment rather than to the map request: until the
    /// client has committed a buffer it has no size, and placing or animating
    /// a zero-sized window is placing nothing.
    pub(super) fn show_if_new(&mut self, window: &Window) {
        // A client's first commit is typically empty — it commits to receive
        // the initial configure, then draws. Claiming the first-show moment on
        // that commit places and animates a zero-sized window, which lands it
        // at half the output away from where it belongs.
        let size = window.geometry().size;
        if size.w <= 0 || size.h <= 0 {
            return;
        }

        let Some(pane) = self.panes.id_of(window) else {
            return;
        };
        if !self.panes.get(pane).is_some_and(present::mark_shown) {
            return;
        }

        // An unmanaged pane is already where it belongs, and everything below
        // this line sizes, places or animates -- all three wrong for it.
        //
        // Override-redirect is X11 for "do not manage me": a menu, a tooltip,
        // a drag icon. `mapped_override_redirect_window` has already mapped it
        // at the position its client chose, and `take_unmanaged_pane` marked
        // the pane so. Marking it shown above is still right -- it is on
        // screen -- but it is the last thing this function may do to it.
        //
        // Issue #100, from the reporter's log opening a Steam context menu:
        //
        //     WARN could not size an X11 window err=UnsupportedForOverrideRedirect
        //
        // That warning is the harmless half. `size_window` asks smithay to
        // configure an override-redirect surface and is refused, which costs a
        // line in the log and nothing else. The damage is the next statement:
        // `initial_placement` picks a location and `map_element` *succeeds* at
        // moving the menu there, so it opens away from the pointer and the
        // layout treats it as a window.
        //
        // Hence the guard here and not inside `size_window`: the failing call
        // is not the one doing the harm, and a guard there would have silenced
        // the warning while leaving the menu misplaced.
        //
        // This is the second leak of its kind -- see the comment in
        // `xwayland.rs`'s `mapped_override_redirect_window`, where unmanaged
        // windows reached the list a layout reads and dragging a text
        // selection reflowed the desktop. Both were one path forgetting to
        // ask; if a third appears, the question belongs inside whatever those
        // paths call rather than at a fourth call site.
        //
        // Asked here, ahead of both branches below -- one places from a
        // remembered slot, the other from a fresh fit -- rather than inside
        // whichever branch a bug happened to surface in.
        if !self.panes.get(pane).is_some_and(Pane::managed) {
            // Except a window standing in for a launch (#295), which nothing
            // else places: over the middle of the launch's window, at its own
            // size. See `Self::stand_aside`.
            if let Some(over) = self
                .panes
                .get(pane)
                .and_then(Pane::stands_for)
                .and_then(|launch| self.pane_outer_of(launch))
            {
                let area = self.work_area_of(over).unwrap_or(over);
                let centred = |start: i32, room: i32, side: i32, lo: i32, span: i32| {
                    (start + (room - side) / 2).clamp(lo, (lo + span - side).max(lo))
                };
                let at = Point::from((
                    centred(over.loc.x, over.size.w, size.w, area.loc.x, area.size.w),
                    centred(over.loc.y, over.size.h, size.h, area.loc.y, area.size.h),
                ));
                self.map_stacked(window.clone(), at, false);
            }
            return;
        }
        self.introduce(window, pane);
    }

    /// The managed half of [`Self::show_if_new`]: a window's frame, its size
    /// and place, its `open` and its keyboard, the first time it is shown --
    /// or when a window that stood in for a launch becomes an ordinary one
    /// ([`Self::promote`]).
    fn introduce(&mut self, window: &Window, pane: crate::pane::PaneId) {
        // A client that never negotiates is decided here, at its first frame.
        //
        // `Frame::Pending` reserves `TITLEBAR_HEIGHT` -- see `insets_for` --
        // on the understanding that a frame may be on its way, so a window
        // still pending at its first frame must be framed now, or it reserves
        // a titlebar for the life of its window and has none drawn (#103: 32
        // rows of unpainted space above Firefox).
        //
        // A Wayland client that never bound `xdg-decoration` draws its own
        // titlebar, by the protocol -- GTK4 and Firefox both -- so `frames`
        // decides from that answer and its `app_id` which frame it gets
        // (#462): under the default `prefer` the style's client-side one, its
        // border, shadow and corners around the application's own headerbar,
        // and under `force` the style's whole frame, bar and all. An X11
        // window cannot bind it, and is framed unless its Motif hints said
        // otherwise, which `xwayland.rs` has already acted on.
        //
        // `Pending` is the whole condition and it is exact: a negotiated
        // frame is already `Styled` (or `None` under `pane = "none"`), and
        // `insert_drawn` itself returns early on a frame of the kind asked.
        // What is left is only "nobody has decided", which is this.
        //
        // Ahead of the sizing below, because a frame changes the insets that
        // `fitted_size` and `initial_placement` both read.
        let pending = self
            .panes
            .get(pane)
            .is_some_and(|pane| matches!(pane.frame(), crate::pane::Frame::Pending));
        if pending {
            let client_side = window
                .toplevel()
                .is_some_and(|toplevel| !self.frames_window(toplevel));
            if client_side && let Some(toplevel) = window.toplevel() {
                // The agreed mode, which leaving fullscreen reads, says so too.
                toplevel.with_pending_state(|state| {
                    state.decoration_mode = Some(Mode::ClientSide);
                });
            }
            let real = self.real_geometry(window);
            let width = real.map_or(TITLEBAR_HEIGHT * 20, |real| real.size.w);
            let height = real.map_or(TITLEBAR_HEIGHT * 15, |real| real.size.h);
            self.decorations
                .insert_drawn(&mut self.panes, pane, width, height, client_side);
            // A window maximised before its first frame was fitted to the
            // room a frame on its way reserves; fitted again to this one.
            self.refit_maximised(window);
        }

        // A client that mapped into a window which was already open takes
        // that window's shape. The layout placed it before the application
        // existed and was told it opened then; doing either again would move a
        // window that is already where it belongs and announce it twice.
        if self.panes.get(pane).is_some_and(Pane::adopted) {
            let Some(slot) = self.panes.get(pane).map(Pane::slot) else {
                return;
            };
            // Sized again: adoption already asked for this, and a client that
            // negotiated its decorations in between has a different amount of
            // room than it was first told.
            size_window(window, slot);
            self.map_stacked(window.clone(), slot.loc, false);
            // Its first frame: the application has arrived for good, and the
            // hold `adopt_or_open` put on it starts its patience now.
            let now = self.clock.now();
            if let Some(held) = self.panes.get_mut(pane) {
                held.arrived();
            }
            self.arrival_drawn(pane, now);
            // Its place was decided at the launch, so the keyboard is decided
            // now: nothing was asked of a script on the way here.
            self.as_launcher(pane, |state| state.offer_keyboard(window, pane));
            return;
        }

        // Sized to fit before it is placed, because where a window goes
        // depends on how big it is.
        //
        // **Not a window that is fullscreen or maximised by now**: a player
        // started with `--fs`, which asks before its first commit, or an X11
        // game that mapped covering its monitor (#361). It has been told the
        // monitor and put there, and fitting it into the work area told it the
        // work area instead, still marked fullscreen, under the bar -- and an
        // X11 window was moved off its monitor's corner by the cascade too.
        // The layout hears it opened below, and leaves it where it is as it
        // leaves every such window (`pane_laid_out`).
        // `a_window_fullscreen_before_it_has_drawn_opens_over_the_bar_at_the_monitors_size`.
        if !placement::over_the_arrangement(window) {
            let size = self.fitted_size(window);
            let location = self.initial_placement(window, size);
            if size != window.geometry().size {
                size_window(window, Rectangle::new(location, size));
            }
            self.map_stacked(window.clone(), location, false);
        }

        // How a window appears is a script's decision — that is what makes the
        // dock-icon genie a script rather than a feature. The built-in is only
        // a fallback for when nothing has an opinion; a window popping into
        // existence with no animation at all is worse than a plain one.
        let opened = self.as_launcher(pane, |state| state.trigger_open(pane));
        // The size its layout just gave it is its first: nothing of it was on
        // screen at another.
        // `tests::real_client::reflow_on_close::transitions::a_window_that_has_just_opened_is_not_crossfaded`.
        if let Some(held) = self.panes.get_mut(pane) {
            held.set_swap(None);
        }
        if !self.open_with_effect(pane)
            && !opened.handled
            && let Some(outer) = self.outer_geometry(window)
            && let Some(pane) = self.panes.get(pane)
        {
            present::open(pane, outer, self.clock.now());
        }
        // After `open`, which is where the layout says where the window goes,
        // and only if no script said where the keyboard goes.
        if !opened.focused {
            self.as_launcher(pane, |state| state.offer_keyboard(window, pane));
        }
    }

    /// Give a window the keyboard as it is first shown, if it is headed
    /// somewhere the user can see.
    ///
    /// Focus follows the newest window; #12 turns this into a policy. It used
    /// to happen in `new_toplevel`, which is too early to know where the window
    /// is going: a window opened by its application is told to the layout only
    /// here, at its first frame, so every new toplevel took the keyboard before
    /// anything had placed it -- and one a layout then parked on a workspace
    /// nobody is looking at kept it. A window launched with `spawn` was
    /// placed before its application existed, and took the keyboard when the
    /// application arrived, wherever that was. With `follow_overflow = false`
    /// both are ordinary, and every key typed afterwards went to a window the
    /// user could not see (#134 review). So the grant waits for the window to
    /// have its place, and asks [`Self::on_stage`] -- the question the focus
    /// rules ask everywhere else -- first. Declined, the keyboard is left where
    /// it was. The two routes are
    /// `a_window_that_overflows_to_a_hidden_workspace_does_not_take_the_keyboard`
    /// and
    /// `a_launched_window_parked_on_a_hidden_workspace_does_not_take_the_keyboard_when_it_arrives`;
    /// a launched window that is on screen still takes it, in
    /// `a_launched_window_that_overflows_with_the_view_takes_the_keyboard_when_it_arrives`.
    ///
    /// **An xdg window and an X11 one alike, and through
    /// [`Self::focus_window`]**: the rule is [`first_focus`], which says why
    /// X11 windows are named in it. Through `focus_window` rather than a bare
    /// [`Self::give_keyboard`], because the grant is only part of focus. The
    /// scripts are told `focus`, as they are for every other way the keyboard
    /// moves, and X11 is told in its own terms (`xwayland::activate`, whose
    /// note says what an X11 window does when it is not). Before the second
    /// round of #134's review a new xdg window in floating or tiling got the
    /// bare grant and no `focus`, while in scrolling it got all of it through
    /// the strip's own `focus`; the three modes now take one path, which
    /// `a_window_opening_while_floating_takes_the_keyboard_as_a_focus` and its
    /// `tiling` and `scrolling` twins pin.
    ///
    /// Through the gate, which refuses it while locked: this is a client
    /// opening a window of its own accord, with nobody at the machine, and
    /// until the gate existed it was the shortest way to the password.
    /// `focus_window` asks the gate before it does anything, so a refused
    /// window is not raised or activated either
    /// (`a_window_that_opens_while_locked_does_not_take_the_keyboard`).
    fn offer_keyboard(&mut self, window: &Window, pane: crate::pane::PaneId) {
        let landed = self.settling();
        let screens = self.screens();
        // A rule's `focus = false` (#56): the window opens, and the keyboard
        // stays where it is until the user goes to it.
        let waits = self.by_hand.contains(&pane.get());
        let offer = self.panes.get(pane).map_or(FirstFocus::Stay, |held| {
            first_focus(
                ClientKind::of(window),
                held.managed() && !waits,
                self.on_stage(held, &screens, landed),
            )
        });
        match offer {
            FirstFocus::Focus => self.focus_window(
                window,
                SERIAL_COUNTER.next_serial(),
                crate::script::FocusSource::Open,
            ),
            FirstFocus::Stay => tracing::debug!(
                pane = pane.get(),
                "a window opened where nobody can see it, or waits for the hand, and the keyboard \
                 stayed put"
            ),
        }
    }

    pub(super) fn trigger_open(&mut self, pane: crate::pane::PaneId) -> Opened {
        let id = pane.get();
        // The size limits this open is about to tell the layouts, in the
        // window's row, recorded as told: a change after this is measured from
        // what the open carried (#115). For a window its application opened,
        // the commit that brought them has recorded them already, and the
        // `open` is the only thing the layouts hear. See
        // `Solium::notice_limits`, and
        // `real_client::client_sizes::a_window_that_opens_with_a_minimum_hears_it_once`.
        if let Some(held) = self.panes.get_mut(pane)
            && let Some(limits) = held.client().map(crate::state::limits_of)
        {
            held.set_limits(limits);
        }
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return Opened::default();
        };
        let outcome = scripts.opened(id, snapshot);
        self.scripts = Some(scripts);

        let opened = Opened {
            handled: outcome.handled && !outcome.commands.is_empty(),
            focused: outcome
                .commands
                .iter()
                .any(|command| matches!(command, Command::Focus { .. })),
        };
        self.apply(outcome);
        opened
    }

    /// Where a new window goes.
    ///
    /// Centred, then cascaded, so a second window is not hidden exactly behind
    /// the first. This is *not* a layout engine and is not trying to be one —
    /// E4 replaces it with floating, tiling and scrolling behind one interface.
    /// It exists because "every window at (0, 0)" is not a usable compositor.
    /// The size a window should open at, which is not always the one it asked
    /// for.
    ///
    /// A client picks its own first size and plenty pick one larger than the
    /// screen — Firefox and LibreOffice both do on a 1600x900 output. Nothing
    /// was bringing it down, and placement cannot help: a window wider than the
    /// display hangs off it wherever you put it. Firefox opened with its tab
    /// bar visible and everything below the fold past the bottom edge.
    ///
    /// A layout that claims the window overrides this a moment later. This is
    /// for the floating case, where nothing else has an opinion.
    pub(super) fn fitted_size(&self, window: &Window) -> Size<i32, Logical> {
        let size = window.geometry().size;
        // A window that already has a place is measured against its own
        // monitor; a brand new one against the active one, which is where it
        // is about to be put.
        let area = self
            .real_geometry(window)
            .and_then(|real| self.work_area_of(real))
            .or_else(|| self.work_area());
        let Some(area) = area else {
            return size;
        };
        let insets = self.frame_insets(window);
        (
            size.w.min((area.size.w - insets.horizontal()).max(1)),
            size.h.min((area.size.h - insets.vertical()).max(1)),
        )
            .into()
    }

    pub(super) fn initial_placement(
        &self,
        window: &Window,
        size: Size<i32, Logical>,
    ) -> Point<i32, Logical> {
        // The monitor under the pointer, or, for an X11 window the person
        // running it placed (`USPosition`), the one it was placed on (#427).
        // There, at the place asked for, kept whole on it.
        let user = crate::xwayland::user_placed_at(window);
        let asked = user
            .and_then(|at| crate::monitor::at(&self.space, at.to_f64()))
            .and_then(|output| self.work_area_on(&output));
        if let (Some(at), Some(area)) = (user, asked) {
            let top = area.loc.y + self.frame_insets(window).top;
            return (
                at.x.clamp(
                    area.loc.x,
                    (area.loc.x + area.size.w - size.w).max(area.loc.x),
                ),
                at.y.clamp(top, (area.loc.y + area.size.h - size.h).max(top)),
            )
                .into();
        }
        let Some(output) = self.work_area() else {
            return (0, 0).into();
        };

        const CASCADE: i32 = 44;
        const WRAP: usize = 6;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_possible_wrap,
            reason = "the index is taken modulo a small constant"
        )]
        let step = CASCADE * (self.panes.len() % WRAP) as i32;

        // The frame is above the client, so the client's own top edge starts
        // that far down: the pair has to fit in the work area, not just the
        // client.
        let insets = self.frame_insets(window);
        let outer_height = size.h + insets.vertical();
        let outer_width = size.w + insets.horizontal();

        let centred = |available: i32, window: i32| (available - window) / 2;
        let x = output.loc.x + centred(output.size.w, outer_width).max(0) + step + insets.left;
        let y = output.loc.y + centred(output.size.h, outer_height).max(0) + step + insets.top;

        // Kept on the output even if the cascade would walk a large window off
        // the bottom right.
        (
            x.min(output.loc.x + (output.size.w - size.w).max(0)),
            y.max(output.loc.y + insets.top)
                .min(output.loc.y + (output.size.h - outer_height).max(0) + insets.top),
        )
            .into()
    }
}

/// Wait on a started program, so it is reaped (a compositor that leaves
/// zombies eventually cannot fork at all) and an early exit is *reported*: a
/// program that starts and quits at once is otherwise indistinguishable from
/// one that never drew, and that is the hard version of this to debug.
fn reap(mut child: std::process::Child, program: &str) {
    let name = program.to_owned();
    std::thread::spawn(move || match child.wait() {
        Ok(status) if status.success() => {
            tracing::debug!(program = name, "a started program exited cleanly");
        }
        Ok(status) => tracing::warn!(program = name, %status, "a started program exited"),
        Err(err) => tracing::warn!(program = name, ?err, "could not wait for a child"),
    });
}
