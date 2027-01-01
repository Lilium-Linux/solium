//! Which window owns a monitor, decided once (#244).
//!
//! A fullscreen window at rest in front of everything else its monitor shows
//! **owns** that monitor. Three things follow from it, and each used to be a
//! question of its own waiting to be answered slightly differently: the frame
//! is that window's surface and nothing else, so its buffer can go straight to
//! the display (#244); variable refresh follows its frames (#243); and its
//! frames may tear, when it asks (#37). They all read [`Solium::owner_on`],
//! and nothing else decides it.
//!
//! What is drawn *over* the window does not take the monitor from it: a
//! notification, the pointer or a launcher costs the frame its direct scanout
//! for as long as it is there ([`crate::direct`] says so), and switches no
//! refresh rate.
//!
//! What an owner gets is configuration, `fullscreen` in `config.lua`, and a
//! rule there may say otherwise for one application ([`Policy`]).

use std::time::Duration;

use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    desktop::Window,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Rectangle},
    wayland::seat::WaylandFocus as _,
};

use crate::{effect::rules::Glob, pane::PaneId, state::Solium};

/// What a window that owns its monitor gets: `fullscreen.scanout`,
/// `fullscreen.tearing` and `fullscreen.rules`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Policy {
    /// Nothing of Solium's is drawn on it or behind it, so its buffer can be
    /// scanned out as it is.
    pub(crate) scanout: bool,
    /// It may tear when it asks to. See `crate::tearing`.
    pub(crate) tearing: bool,
    /// What one application gets instead, in order: of two rules that match
    /// and say the same key, the later one wins.
    pub(crate) rules: Vec<Rule>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            scanout: true,
            tearing: true,
            rules: Vec::new(),
        }
    }
}

/// One `fullscreen.rules` entry. It matches a window that is everything it
/// names, and a key it leaves out is left as it was.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rule {
    pub(crate) app_id: Option<Glob>,
    /// `"game"`, `"video"`, `"photo"` or `"none"`: what its client says it
    /// shows (`wp_content_type_v1`, #71).
    pub(crate) content: Option<String>,
    pub(crate) scanout: Option<bool>,
    pub(crate) tearing: Option<bool>,
    pub(crate) vrr: Option<bool>,
}

/// What [`Policy::gives`] answers for one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Given {
    pub(crate) scanout: bool,
    pub(crate) tearing: bool,
    /// Whether a monitor whose `vrr` is `"fullscreen"` turns it on for this
    /// window.
    pub(crate) vrr: bool,
}

impl Policy {
    /// What the application `app_id`, showing `content`, gets.
    /// `tests::a_later_rule_wins_key_by_key_and_one_that_does_not_match_says_nothing`.
    pub(crate) fn gives(&self, app_id: &str, content: &str) -> Given {
        let mut given = Given {
            scanout: self.scanout,
            tearing: self.tearing,
            vrr: true,
        };
        for rule in &self.rules {
            if rule
                .app_id
                .as_ref()
                .is_some_and(|glob| !glob.matches(app_id))
                || rule.content.as_ref().is_some_and(|named| named != content)
            {
                continue;
            }
            given.scanout = rule.scanout.unwrap_or(given.scanout);
            given.tearing = rule.tearing.unwrap_or(given.tearing);
            given.vrr = rule.vrr.unwrap_or(given.vrr);
        }
        given
    }
}

/// The window that owns a monitor, and what it gets there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Owner {
    pub(crate) pane: PaneId,
    pub(crate) surface: WlSurface,
    /// The frame is this window's own surface, whatever is over it aside:
    /// no rule's effect or opacity on it, and nothing behind it drawn.
    ///
    /// Never for a window that is see-through ([`Self::see_through`]): what
    /// is behind it is part of its picture.
    pub(crate) scanout: bool,
    /// Its client left some of the monitor showing through it.
    pub(crate) see_through: bool,
    /// The configuration lets it tear, and it asked to.
    pub(crate) tearing: bool,
    /// The configuration lets variable refresh follow it.
    pub(crate) vrr: bool,
}

impl Solium {
    /// The window that owns the monitor at `screen` at `now`, if one does:
    /// the front window of the workspace it shows, fullscreen, with a picture
    /// of its own, drawn exactly over the whole monitor and not moving.
    ///
    /// Not while the session is locked or its lock is going up or down, when
    /// the frame is the lock's; and not through a glide into fullscreen or
    /// out of it, a workspace switch or anything else that poses the window,
    /// when the frame is a picture of the window rather than the window.
    /// `state::tests::real_client::reflow_on_close::stacking::a_fullscreen_window_at_rest_owns_its_monitor`.
    pub(crate) fn owner_on(&self, screen: Rectangle<i32, Logical>, now: Duration) -> Option<Owner> {
        if self.lock.is_some()
            || self.lock_scenes.exiting(now)
            || self.lock_scenes.peeking().is_some()
        {
            return None;
        }
        let pane = self.fullscreen_front(screen, crate::stack::Covers::Top)?;
        let held = self.panes.get(pane)?;
        let window = held.client()?;
        // `fullscreen_front` also answers one shrinking back out of it.
        if !crate::state::window_state::states(window).fullscreen
            || !self.client_ready(window)
            || self.pane_has_scene(pane)
        {
            return None;
        }
        let outer = self.pane_outer(held);
        let frame = self.drawn_id_at(pane, outer, now);
        let whole = screen.to_f64();
        if outer != screen
            || self.real_geometry(window) != Some(screen)
            || frame.rect != whole
            || frame.opacity < 1.0
            || frame.client_opacity < 1.0
            || !frame.matrix.is_identity()
            || frame.deform.is_some()
        {
            return None;
        }
        let surface = window.wl_surface()?.into_owned();
        let given = self.fullscreen.gives(
            &self.script_app_id(window),
            crate::state::snapshot::content_type_of(window),
        );
        let see_through = !opaque(window, &surface);
        Some(Owner {
            pane,
            scanout: given.scanout && !see_through,
            see_through,
            tearing: given.tearing && crate::tearing_control::asked(&surface),
            vrr: given.vrr,
            surface,
        })
    }

    /// The windows that own a monitor and keep everything of Solium's off it.
    /// Their rules want no slot (`render::build_slots`).
    /// `state::tests::real_client::a_fullscreen_window_is_drawn_without_its_effects_unless_asked`.
    pub(crate) fn left_alone(&self, now: Duration) -> Vec<PaneId> {
        self.screens()
            .into_iter()
            .filter_map(|screen| self.owner_on(screen, now))
            .filter(|owner| owner.scanout)
            .map(|owner| owner.pane)
            .collect()
    }
}

/// Whether the window's own surface hides everything behind it: its buffer
/// has no alpha, or its client said the whole of it is opaque.
fn opaque(window: &Window, surface: &WlSurface) -> bool {
    let whole = window.geometry();
    with_renderer_surface_state(surface, |state| {
        state.opaque_regions().is_some_and(|regions| {
            Rectangle::subtract_rects_many(vec![whole], regions.iter().copied()).is_empty()
        })
    })
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A rule answers only the keys it names, for the windows it names**,
    /// and of two that match the later one wins.
    #[test]
    fn a_later_rule_wins_key_by_key_and_one_that_does_not_match_says_nothing() {
        let policy = Policy {
            rules: vec![
                Rule {
                    app_id: Some(Glob::parse("steam_app_*")),
                    tearing: Some(false),
                    vrr: Some(false),
                    ..Rule::default()
                },
                Rule {
                    content: Some("game".to_owned()),
                    vrr: Some(true),
                    ..Rule::default()
                },
                Rule {
                    app_id: Some(Glob::parse("mpv")),
                    content: Some("video".to_owned()),
                    scanout: Some(false),
                    ..Rule::default()
                },
            ],
            ..Policy::default()
        };
        let given = |scanout, tearing, vrr| Given {
            scanout,
            tearing,
            vrr,
        };
        for (app_id, content, wanted) in [
            ("foot", "none", given(true, true, true)),
            ("steam_app_730", "none", given(true, false, false)),
            ("steam_app_730", "game", given(true, false, true)),
            ("mpv", "none", given(true, true, true)),
            ("mpv", "video", given(false, true, true)),
        ] {
            assert_eq!(policy.gives(app_id, content), wanted, "{app_id} {content}");
        }
    }
}
