//! Who may ask for the keyboard (#136), and which window is told it has it.
//!
//! `xdg-activation` lets a client bring a window forward with a token, and
//! anyone can make one. A client that took the keyboard with it at a moment of
//! its choosing would be given what was being typed for another window, so a
//! client's token counts only while the user's hand is on that client: made
//! with the serial of a key, a press or a touch of theirs it was given, no
//! older than `focus.activation_timeout`, and with nothing pressed anywhere
//! else since. [`Hand`] is what is remembered for that, and
//! [`Solium::asked_by_hand`] the question. A token that does not count leaves
//! the keyboard where it is and the window urgent.
//! `state::tests::real_client::reflow_on_close::keyboard_at_open::asking::a_token_a_client_mints_itself_does_not_take_the_keyboard`.
//!
//! The tokens Solium makes itself, for a program it starts, a notification's
//! action and a tray item's, name no client, and need no serial: the user's
//! hand is why they were made. They go stale as well, but not for a short
//! `activation_timeout`, which is about applications asking by themselves:
//! with `0`, a click on a notification still brings its window forward.
//!
//! A popup's grab is the keyboard as well, so one from a window without the
//! keyboard is held to the same question ([`Solium::grab_by_hand`]), but for
//! that setting: a bar's menu is opened by a press in a surface that never has
//! the keyboard.

use std::collections::VecDeque;
use std::time::Duration;

use smithay::desktop::find_popup_root_surface;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::Serial;
use smithay::wayland::shell::xdg::ToplevelSurface;
use smithay::wayland::xdg_activation::XdgActivationTokenData;

use super::Solium;
use crate::script::FocusSource;

/// How long after a key or a press a client's token still takes the keyboard,
/// where the configuration does not say: `focus.activation_timeout`. Long
/// enough for a cold application to answer a link clicked in another.
pub(crate) const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(10);

/// The client the user last pressed something in, and the serials it was
/// given while they stayed.
///
/// One client's and no more: a press in another is the user gone elsewhere,
/// and nothing the first was given counts from then on.
#[derive(Debug, Default)]
pub(crate) struct Hand {
    client: Option<ClientId>,
    serials: VecDeque<(Serial, Duration)>,
}

impl Hand {
    /// A key, a button or a finger went down, and `client` was given it;
    /// `None` when no client was.
    fn pressed(&mut self, client: Option<ClientId>, serial: Serial, now: Duration) {
        if client.is_none() || self.client != client {
            self.serials.clear();
            self.client = client;
        }
        if self.client.is_some() {
            self.serials.push_back((serial, now));
        }
    }

    /// The same let go. It counts for the client it was pressed in, and says
    /// nothing of any other: a launcher closes at the press of Enter, and the
    /// window the keyboard goes back to is given only the release.
    /// `tests::a_release_in_another_client_takes_the_hand_from_nobody`.
    fn released(&mut self, client: Option<&ClientId>, serial: Serial, now: Duration) {
        if client.is_some() && self.client.as_ref() == client {
            self.serials.push_back((serial, now));
        }
    }

    /// The user went to a window of `client`'s by some other way than a press
    /// in it: a key binding, a bar's window chip.
    fn went_to(&mut self, client: Option<&ClientId>) {
        if self.client.as_ref() != client {
            *self = Self::default();
        }
    }

    /// Whether `client` was given `serial` within `timeout` of `now`, with the
    /// user still there.
    fn holds(&self, client: &ClientId, serial: Serial, now: Duration, timeout: Duration) -> bool {
        self.client.as_ref() == Some(client)
            && self
                .serials
                .iter()
                .any(|(given, at)| *given == serial && now.saturating_sub(*at) <= timeout)
    }

    /// Forget what is too old to count.
    fn forget(&mut self, now: Duration, timeout: Duration) {
        while self
            .serials
            .front()
            .is_some_and(|(_, at)| now.saturating_sub(*at) > timeout)
        {
            self.serials.pop_front();
        }
    }
}

/// The toplevels told they are activated.
#[derive(Debug, Default)]
pub(crate) struct Activated {
    /// The one with the keyboard, as it was last told.
    told: Option<ToplevelSurface>,
    /// The ones not shown yet, whose first configure said they will have it:
    /// a new window is given the keyboard at its first frame, and told so
    /// only then it would draw that frame as one in the background. What they
    /// were told is settled once they are shown.
    /// `state::tests::real_client::reflow_on_close::keyboard_at_open::asking::a_window_that_opens_without_the_keyboard_is_not_told_it_is_activated`.
    opening: Vec<ToplevelSurface>,
}

impl Activated {
    /// Whether `toplevel` is the one with the keyboard.
    pub(crate) fn is(&self, toplevel: &ToplevelSurface) -> bool {
        self.told.as_ref() == Some(toplevel)
    }
}

fn client_of(surface: Option<&WlSurface>) -> Option<ClientId> {
    surface.and_then(|surface| surface.client().map(|client| client.id()))
}

fn tell(toplevel: &ToplevelSurface, activated: bool) {
    if !toplevel.alive() {
        return;
    }
    toplevel.with_pending_state(|state| {
        if activated {
            state.states.set(State::Activated);
        } else {
            state.states.unset(State::Activated);
        }
    });
    // Before the first configure the state waits for it.
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

impl Solium {
    /// A key, a button or a finger went down or up, and `surface`'s client was
    /// given it under `serial`.
    pub(crate) fn note_hand(&mut self, surface: Option<&WlSurface>, serial: Serial, down: bool) {
        let now = self.clock.now();
        let client = client_of(surface);
        if down {
            self.hand.pressed(client, serial, now);
        } else {
            self.hand.released(client.as_ref(), serial, now);
        }
        self.hand.forget(now, self.patience());
    }

    /// How long what the user did is good for where no application is asking to
    /// be brought forward: `activation_timeout`, and no less than its default.
    fn patience(&self) -> Duration {
        self.activation_timeout.max(ACTIVATION_TIMEOUT)
    }

    /// The keyboard goes to `surface`, and `source` is why. Only what the user
    /// did is the user going somewhere: the keyboard finding a window after a
    /// launcher closed is not, or the launcher's token would be worth nothing.
    /// `state::tests::real_client::reflow_on_close::keyboard_at_open::asking::a_serial_is_worth_nothing_once_the_user_has_gone_to_another_client`.
    pub(crate) fn note_went_to(&mut self, surface: Option<&WlSurface>, source: FocusSource) {
        match source {
            FocusSource::Binding
            | FocusSource::Direction
            | FocusSource::Move
            | FocusSource::Click
            | FocusSource::Scroll
            | FocusSource::Drop
            | FocusSource::Touch
            | FocusSource::Surface => self.hand.went_to(client_of(surface).as_ref()),
            FocusSource::Hover
            | FocusSource::Open
            | FocusSource::Activate
            | FocusSource::Settle
            | FocusSource::Script => {}
        }
    }

    /// Whether the user's hand is behind a token: see the module.
    pub(super) fn asked_by_hand(&self, data: &XdgActivationTokenData) -> bool {
        match (&data.client_id, &data.serial) {
            // Solium's own. It is as old as the press it was made for, and one
            // a program never used is left to its children, who get to bring
            // nothing forward with it an hour later.
            (None, _) => data.timestamp.elapsed() <= self.patience(),
            // And not while a scene holds the keyboard, which is being typed
            // into whatever client was pressed in before it.
            (Some(client), Some((serial, _))) => {
                self.hosted_keyboard.is_none()
                    && self
                        .hand
                        .holds(client, *serial, self.clock.now(), self.activation_timeout)
            }
            (Some(_), None) => false,
        }
    }

    /// Whether a popup rooted at `root` may grab the keyboard with `serial`:
    /// the window it belongs to has it already, or the user has just pressed
    /// something in that client.
    /// `state::tests::real_client::reflow_on_close::keyboard_at_open::asking::a_popup_of_a_window_without_the_keyboard_does_not_grab_it`.
    pub(super) fn grab_by_hand(&self, root: &WlSurface, serial: Serial) -> bool {
        let focus = self
            .seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus());
        let focused = focus.map(|surface| {
            self.popups
                .find_popup(&surface)
                .and_then(|popup| find_popup_root_surface(&popup).ok())
                .unwrap_or(surface)
        });
        focused.as_ref() == Some(root)
            || client_of(Some(root)).is_some_and(|client| {
                self.hand
                    .holds(&client, serial, self.clock.now(), self.patience())
            })
    }

    /// A toplevel was made, and its first configure will say it is activated.
    pub(super) fn opens_activated(&mut self, toplevel: &ToplevelSurface) {
        tell(toplevel, true);
        self.activated.opening.push(toplevel.clone());
    }

    /// Tell the window that has the keyboard it is activated, and every other
    /// that it is not: as it is focused, and once a pass of the loop, and only
    /// what changed.
    ///
    /// Left alone while locked, and until the key that unlocked is let go:
    /// nobody can see a window, and the one that had the keyboard gets it back.
    /// `state::tests::real_client::a_lock_and_an_unlock_leave_every_tiled_window_as_it_was`.
    /// `state::tests::real_client::reflow_on_close::keyboard_at_open::asking::the_activated_state_follows_the_keyboard`.
    pub(crate) fn settle_activated(&mut self) {
        if self.lock.is_some() || self.refocus_on_release {
            return;
        }
        let now = self
            .focused_window()
            .and_then(|window| window.toplevel().cloned());
        if self.activated.told != now {
            // Another person's window stays activated as this one leaves it.
            if let Some(left) = self.activated.told.take()
                && !self.seats.also_on(&left)
            {
                tell(&left, false);
            }
            if let Some(toplevel) = &now {
                tell(toplevel, true);
            }
            self.activated.told.clone_from(&now);
        }
        if self.activated.opening.is_empty() {
            return;
        }
        let opening = std::mem::take(&mut self.activated.opening);
        for toplevel in opening {
            if !toplevel.alive() {
                continue;
            }
            let shown = self
                .window_for(toplevel.wl_surface())
                .and_then(|window| self.panes.id_of(&window))
                .and_then(|pane| self.panes.get(pane))
                .is_some_and(crate::present::was_shown);
            if !shown {
                self.activated.opening.push(toplevel);
            } else if now.as_ref() != Some(&toplevel) {
                tell(&toplevel, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::wayland_server::Display;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    /// Two clients' ids, which only a display gives out.
    fn two() -> (ClientId, ClientId) {
        let display = Display::<Solium>::new().expect("a display");
        let client = || {
            let (ours, _theirs) = UnixStream::pair().expect("a socket pair");
            display
                .handle()
                .insert_client(ours, Arc::new(crate::state::ClientState::default()))
                .expect("a client")
                .id()
        };
        (client(), client())
    }

    const TIMEOUT: Duration = Duration::from_secs(10);
    const fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn a_serial_counts_for_the_client_given_it_until_it_is_too_old() {
        let (one, other) = two();
        let mut hand = Hand::default();
        hand.pressed(Some(one.clone()), Serial::from(7), at(1));
        assert!(hand.holds(&one, Serial::from(7), at(11), TIMEOUT));
        assert!(!hand.holds(&one, Serial::from(7), at(12), TIMEOUT));
        assert!(!hand.holds(&one, Serial::from(8), at(1), TIMEOUT));
        assert!(!hand.holds(&other, Serial::from(7), at(1), TIMEOUT));
    }

    #[test]
    fn a_press_in_another_client_takes_the_hand_from_the_first() {
        let (one, other) = two();
        let mut hand = Hand::default();
        hand.pressed(Some(one.clone()), Serial::from(7), at(1));
        hand.pressed(Some(other.clone()), Serial::from(8), at(1));
        assert!(!hand.holds(&one, Serial::from(7), at(1), TIMEOUT));
        assert!(hand.holds(&other, Serial::from(8), at(1), TIMEOUT));
        // And one nobody was given, on the empty desktop, from both.
        hand.pressed(None, Serial::from(9), at(1));
        assert!(!hand.holds(&other, Serial::from(8), at(1), TIMEOUT));
    }

    #[test]
    fn a_release_in_another_client_takes_the_hand_from_nobody() {
        let (one, other) = two();
        let mut hand = Hand::default();
        hand.pressed(Some(one.clone()), Serial::from(7), at(1));
        hand.released(Some(&other), Serial::from(8), at(1));
        assert!(hand.holds(&one, Serial::from(7), at(1), TIMEOUT));
        assert!(!hand.holds(&other, Serial::from(8), at(1), TIMEOUT));
        hand.released(Some(&one), Serial::from(9), at(1));
        assert!(hand.holds(&one, Serial::from(9), at(1), TIMEOUT));
    }
}
