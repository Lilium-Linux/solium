//! When a monitor's refresh rate follows what is drawn: `vrr`, `vrr_modeset`
//! and `vrr_cursor` on a `monitors` entry (#243).
//!
//! Always on is the wrong shape for a desktop. At a panel's full rate nothing
//! on it is waiting for a refresh, and with the rate following a caret or the
//! pointer many panels change brightness as it swings. A game's frames are
//! what it is for, so `"fullscreen"` turns it on while a window owns the
//! monitor ([`crate::owner`]) and off again after.

use crate::json::Json;

/// `vrr`: when it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum When {
    /// `false`.
    Never,
    /// `true`.
    Always,
    /// `"fullscreen"`: while a window owns the monitor.
    Fullscreen,
}

/// What one monitor asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Vrr {
    pub(crate) when: When,
    /// What `"fullscreen"` is where the display goes dark for a moment at
    /// every switch: on for good (`vrr_modeset = "on"`, the default), or off.
    pub(crate) fallback_on: bool,
    /// Under variable refresh, whether the pointer's move is a frame of its
    /// own (`vrr_cursor = "commit"`, the default) or goes with the window's
    /// next (`"frame"`).
    pub(crate) cursor_commits: bool,
}

impl Vrr {
    /// `when`, and the two other keys at their defaults.
    pub(crate) const fn new(when: When) -> Self {
        Self {
            when,
            fallback_on: true,
            cursor_commits: true,
        }
    }

    /// The keys of a `monitors` row that say this: what
    /// `output_management.rs` hands a window manager to write back.
    pub(crate) fn as_row(self) -> Vec<(String, Json)> {
        let mut row = vec![(
            "vrr".to_owned(),
            match self.when {
                When::Never => Json::Bool(false),
                When::Always => Json::Bool(true),
                When::Fullscreen => Json::Text("fullscreen".to_owned()),
            },
        )];
        if !self.fallback_on {
            row.push(("vrr_modeset".to_owned(), Json::Text("off".to_owned())));
        }
        if !self.cursor_commits {
            row.push(("vrr_cursor".to_owned(), Json::Text("frame".to_owned())));
        }
        row
    }

    /// Whether the display is to refresh with what is drawn, where the
    /// display offers it as `offer`. `owner` is the window that owns the
    /// monitor, as whether the configuration lets this follow it.
    /// `tests::fullscreen_is_on_while_a_window_owns_the_monitor`,
    /// `tests::a_display_that_goes_dark_to_switch_is_never_switched`.
    pub(crate) const fn on(self, offer: Offer, owner: Option<bool>) -> bool {
        match (offer, self.when) {
            (Offer::No, _) | (_, When::Never) => false,
            (_, When::Always) => true,
            (Offer::Modeset, When::Fullscreen) => self.fallback_on,
            (Offer::Yes, When::Fullscreen) => matches!(owner, Some(true)),
        }
    }
}

/// What the monitor, its cable and the driver offer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Offer {
    /// Nothing, or nobody has asked.
    #[default]
    No,
    /// On and off between two frames.
    Yes,
    /// On and off with a modeset, so the display goes dark at each.
    Modeset,
}

/// One monitor's variable refresh as it is now.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Live {
    /// What the configuration asks for; `None` leaves the display alone.
    pub(crate) asked: Option<Vrr>,
    pub(crate) offer: Offer,
    pub(crate) on: bool,
    /// A switch whose frame the display has not taken yet.
    switching: Option<Switching>,
}

/// A switch on its way.
#[derive(Clone, Copy, Debug)]
struct Switching {
    /// What the display had before it.
    from: bool,
    /// It was refused between two frames, and goes with a modeset now.
    modeset: bool,
}

/// What to do about a switch whose frame the display refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Retry {
    /// Once more, with a modeset.
    Modeset,
    /// Back to this, and no switching until the monitor is lit again.
    Back(bool),
}

impl Live {
    /// A monitor just lit, asked for `asked` and offering nothing yet.
    pub(crate) fn new(asked: Option<Vrr>) -> Self {
        Self {
            asked,
            ..Self::default()
        }
    }

    /// What to switch it to for a frame `owner` owns or nobody does, `None`
    /// when it is so already. Asked before every frame, so it is switched
    /// with the first frame of a window that has just covered the monitor.
    /// `tests::it_is_switched_once_as_a_window_comes_and_once_as_it_goes`.
    pub(crate) fn change(&self, owner: Option<bool>) -> Option<bool> {
        let on = self.asked?.on(self.offer, owner);
        (on != self.on).then_some(on)
    }

    /// It is being switched to `on`, with the next frame.
    pub(crate) fn switch(&mut self, on: bool) {
        self.switching = Some(Switching {
            from: self.switching.map_or(self.on, |switching| switching.from),
            modeset: false,
        });
        self.on = on;
    }

    /// Whether the next frame carries a switch.
    pub(crate) const fn switching(&self) -> bool {
        self.switching.is_some()
    }

    /// The display took a frame, and the switch it carried if it did.
    pub(crate) fn took(&mut self) {
        self.switching = None;
    }

    /// The display refused the frame: what to do, when it carried a switch.
    ///
    /// No question asked beforehand finds this out. Smithay's test of a switch
    /// is made with the value the display has already, so a driver that wants
    /// a modeset for it says so only to the frame, and would say it to every
    /// frame after: the monitor would stand still from the moment a game
    /// covered it. So it is switched with a modeset, once, and is from then on
    /// a display that goes dark at a switch ([`Offer::Modeset`]).
    /// `tests::a_refused_switch_is_made_with_a_modeset_and_not_made_again`.
    pub(crate) fn refused(&mut self) -> Option<Retry> {
        let switching = self.switching.take()?;
        if switching.modeset {
            self.on = switching.from;
            self.asked = None;
            return Some(Retry::Back(switching.from));
        }
        self.offer = Offer::Modeset;
        self.switching = Some(Switching {
            modeset: true,
            ..switching
        });
        Some(Retry::Modeset)
    }

    /// Whether a frame in which only the pointer moved waits for the window's
    /// next (`vrr_cursor = "frame"`): while the refresh follows a window.
    pub(crate) fn pointer_waits(&self, owned: bool) -> bool {
        self.on && owned && self.asked.is_some_and(|asked| !asked.cursor_commits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **`"fullscreen"` is on while a window owns the monitor and its rule
    /// allows it, and off otherwise**; the other two answer the same
    /// whatever owns it, and nothing turns on what is not offered.
    #[test]
    fn fullscreen_is_on_while_a_window_owns_the_monitor() {
        let owners = [None, Some(false), Some(true)];
        for (when, wanted) in [
            (When::Never, [false, false, false]),
            (When::Always, [true, true, true]),
            (When::Fullscreen, [false, false, true]),
        ] {
            assert_eq!(
                owners.map(|owner| Vrr::new(when).on(Offer::Yes, owner)),
                wanted,
                "{when:?}"
            );
            assert_eq!(
                owners.map(|owner| Vrr::new(when).on(Offer::No, owner)),
                [false; 3],
                "{when:?}, not offered"
            );
        }
    }

    /// **It is switched once as a window comes and once as it goes**, not at
    /// every frame between, and a monitor nobody configured is left alone.
    #[test]
    fn it_is_switched_once_as_a_window_comes_and_once_as_it_goes() {
        let mut live = Live {
            asked: Some(Vrr::new(When::Fullscreen)),
            offer: Offer::Yes,
            ..Live::default()
        };
        let changes = [None, Some(true), Some(true), None, None].map(|owner| {
            let change = live.change(owner);
            live.on = change.unwrap_or(live.on);
            change
        });
        assert_eq!(changes, [None, Some(true), None, Some(false), None]);
        live.asked = None;
        assert_eq!(live.change(Some(true)), None);
    }

    /// **The pointer waits for a game's next frame only where that was
    /// asked**, and only while the refresh follows the game.
    #[test]
    fn the_pointer_waits_only_where_asked_and_under_a_game() {
        let live = |cursor_commits, on| Live {
            asked: Some(Vrr {
                cursor_commits,
                ..Vrr::new(When::Always)
            }),
            offer: Offer::Yes,
            on,
            ..Live::default()
        };
        assert!(live(false, true).pointer_waits(true));
        assert!(!live(false, true).pointer_waits(false), "a desktop");
        assert!(!live(false, false).pointer_waits(true), "not on");
        assert!(!live(true, true).pointer_waits(true), "the default");
    }

    /// **A switch the display refuses is made once more with a modeset, and
    /// the display is not switched again after it**: it stays on, or goes back
    /// off under `vrr_modeset = "off"`. One refused even then is given up, and
    /// a refused frame that carried no switch is none of this.
    #[test]
    fn a_refused_switch_is_made_with_a_modeset_and_not_made_again() {
        let refused = |fallback_on| {
            let mut live = Live {
                asked: Some(Vrr {
                    fallback_on,
                    ..Vrr::new(When::Fullscreen)
                }),
                offer: Offer::Yes,
                ..Live::default()
            };
            assert_eq!(live.refused(), None, "no switch was on its way");
            assert_eq!(live.change(Some(true)), Some(true));
            live.switch(true);
            assert!(live.switching());
            assert_eq!(live.refused(), Some(Retry::Modeset));
            assert!(live.switching(), "still on its way");
            live
        };
        let mut live = refused(true);
        live.took();
        assert!(live.on && !live.switching());
        assert_eq!(live.change(None), None, "it stays on after the game");
        assert_eq!(live.change(Some(true)), None);

        let mut live = refused(true);
        assert_eq!(live.refused(), Some(Retry::Back(false)));
        assert!(!live.on);
        assert_eq!(live.change(Some(true)), None, "asked for again");

        let mut live = refused(false);
        assert_eq!(live.change(Some(true)), Some(false), "and goes back off");
        live.switch(false);
        live.took();
        assert_eq!(live.change(Some(true)), None);
        assert_eq!(live.change(None), None);
    }

    /// **A display that goes dark to switch is not switched as windows come
    /// and go**: it is left on, or off under `vrr_modeset = "off"`.
    #[test]
    fn a_display_that_goes_dark_to_switch_is_never_switched() {
        for fallback_on in [true, false] {
            let vrr = Vrr {
                fallback_on,
                ..Vrr::new(When::Fullscreen)
            };
            for owner in [None, Some(false), Some(true)] {
                assert_eq!(vrr.on(Offer::Modeset, owner), fallback_on, "{owner:?}");
            }
        }
    }
}
