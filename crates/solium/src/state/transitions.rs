//! What `effects.on` plays on a window (#197): an opening and a closing in
//! place of the plain ones, the lag of a window being moved, and the
//! crossfade of one whose size changes. What is played is the
//! configuration's (`crate::effect::transitions`); when, and what happens
//! when it cannot be, is here.

use std::time::Duration;

use smithay::utils::{Logical, Rectangle};
use solium_animation::{Animation, AnimationSpec, Curve};

use super::*;
use crate::effect::rules::Keys;
use crate::effect::transitions::{Event, Play};
use crate::pane::PaneId;
use crate::present::{Deform, Geometry, Plays};
use crate::transition::{Swap, Sway};

/// How long an effect plays when neither its link nor its folder says.
const DURATION: Duration = Duration::from_millis(250);

impl Solium {
    /// What `effects.on` says to play on `pane` at `event`, judged by what a
    /// rule's `match` would read of it now. A window whose application has
    /// not arrived is known by the program it was launched as.
    /// `tests::real_client::reflow_on_close::transitions::an_event_is_matched_per_window`.
    fn configured_play(&self, pane: PaneId, event: Event) -> Option<Play> {
        if !self.effect_settings.on.any(event) {
            return None;
        }
        self.with_facts(pane, |facts| {
            self.effect_settings.on.play(event, facts).cloned()
        })?
    }

    /// `ask`, of what a rule's `match` would read of `pane` now. A window
    /// whose application has not arrived is known by the program it was
    /// launched as.
    pub(super) fn with_facts<T>(
        &self,
        pane: PaneId,
        ask: impl FnOnce(&crate::effect::rules::Facts<'_>) -> T,
    ) -> Option<T> {
        let facts = self.window_facts(
            pane,
            Keys {
                app_id: false,
                title: true,
                monitor: true,
            },
        );
        let held = self.panes.get(pane)?;
        let mut app_id = self.pane_app_id(pane);
        if app_id.is_empty() {
            app_id = held.program().unwrap_or_default().to_owned();
        }
        let values = held.frame_values();
        Some(ask(&crate::effect::rules::Facts {
            app_id: &app_id,
            title: &facts.title,
            focused: facts.focused,
            fullscreen: facts.fullscreen,
            maximized: facts.maximized,
            monitor: &facts.monitor,
            style: &facts.style,
            client_side: facts.client_side,
            values: Some(values.fields()),
            ..crate::effect::rules::Facts::default()
        }))
    }

    /// `play`, bound to be drawn: its effect as a window's deform at
    /// progress 0, and how long and how eased it plays. None when its folder
    /// is not there, draws nothing on a window, or its params do not bind,
    /// which the overlay has said since the configuration was read
    /// (`Self::apply_transitions`); the plain motion is played.
    /// `tests::real_client::reflow_on_close::transitions::an_effect_that_is_not_there_plays_the_plain_fade`.
    fn through(&self, play: &Play, event: Event) -> Option<(Deform, Duration, Curve)> {
        let name = play.effect.as_str();
        let effect = self.effects.upcoming(name)?;
        if !self.effects.plays(name) {
            return None;
        }
        let (_, bound) = self.bound_to_play(name, &play.params)?;
        let bound = bound.ok()?;
        let spec = self.effects.latest(name)?.spec();
        let duration = play.duration.unwrap_or_else(|| {
            spec.duration.map_or(DURATION, |ms| {
                Duration::from_secs_f64((ms / 1000.0).clamp(0.0, 10.0))
            })
        });
        let easing = play
            .easing
            .or_else(|| spec.easing.as_deref().and_then(Curve::from_name))
            .unwrap_or(Curve::InOutCubic);
        let (plays, direction) = match event {
            Event::Open => (Plays::Open, 1.0),
            Event::Close => (Plays::Close, -1.0),
            Event::Resize => (Plays::Resize, 0.0),
            Event::Move => (Plays::Move, 0.0),
        };
        // Of its own, so two windows closed together do not burn alike: the
        // golden ratio's fraction of a number that does not repeat.
        #[expect(clippy::cast_precision_loss, reason = "a seed")]
        let seed = ((self.clock.now().as_micros() % 1_000_000) as f64 * 0.618_033_988_75).fract();
        Some((
            Deform {
                effect: Geometry {
                    effect,
                    progress: 0.0,
                    params: bound.params,
                    pixels: bound.pixels,
                    axis: play.axis.unwrap_or_default(),
                    seed,
                    failed: crate::effect::settings::PresentFailed::Flat,
                    on_reload: crate::effect::settings::PresentReload::Flat,
                    plays,
                    direction,
                    lens: play.perspective.unwrap_or(self.effect_settings.perspective),
                    bleed: play.bleed.unwrap_or(bound.bleed),
                    grab: (0.5, 0.5),
                    lag: (0.0, 0.0),
                    back: present::Back::Mirrored,
                },
                anchor: present::Anchor::Own,
            },
            duration,
            easing,
        ))
    }

    /// Bring `pane` in through its `effects.on.open`, over whatever the
    /// `open` listeners presented. Whether there was one; with none, they
    /// stand.
    /// `tests::real_client::reflow_on_close::transitions::an_opening_plays_from_all_of_its_effect_to_none`.
    pub(super) fn open_with_effect(&mut self, pane: PaneId) -> bool {
        if self.fly_out(pane, self.clock.now()) {
            return true;
        }
        let Some((deform, duration, easing)) = self
            .configured_play(pane, Event::Open)
            .and_then(|play| self.through(&play, Event::Open))
        else {
            return false;
        };
        let (Some(outer), now) = (self.pane_outer_of(pane), self.clock.now()) else {
            return false;
        };
        if let Some(held) = self.panes.get_mut(pane) {
            held.meshes_mut().begin();
            present::open_through(held, outer, now, deform, (duration, easing));
            self.redraw = true;
        }
        true
    }

    /// Start `pane`'s closing: through its `effects.on.close` if it has one
    /// that can play, and the plain fade if not. How long it plays from now.
    /// `tests::real_client::reflow_on_close::transitions::a_close_plays_its_effect_and_asks_when_the_plain_one_would`.
    pub(super) fn close_with_effect(
        &mut self,
        pane: PaneId,
        outer: Rectangle<i32, Logical>,
        now: Duration,
    ) -> Option<Duration> {
        if let Some(took) = self.fly_back(pane, now) {
            self.panes.get_mut(pane)?.let_go_of_transitions();
            return Some(took);
        }
        // One that stands bent goes as it stands: one effect is drawn at a
        // time, and another would have it flat at once.
        let bent = self
            .panes
            .get(pane)
            .and_then(Pane::bending)
            .is_some_and(|bending| bending.geometry().is_some());
        let through = self
            .configured_play(pane, Event::Close)
            .filter(|_| !bent)
            .and_then(|play| self.through(&play, Event::Close));
        let held = self.panes.get_mut(pane)?;
        held.let_go_of_transitions();
        let took = through.and_then(|(deform, duration, easing)| {
            held.meshes_mut().begin();
            present::close_through(held, outer, now, deform, (duration, easing))
        });
        if took.is_none() {
            present::close(held, outer, now);
        }
        took
    }

    /// An opening's or a closing's effect that cannot be drawn after all --
    /// its shader failed, its mesh was refused, its folder changed under it:
    /// the plain fade goes on from where it was, and the deadlines go with
    /// it. Whether there was one to give up.
    /// `tests::real_client::reflow_on_close::transitions::a_close_whose_shader_fails_plays_the_plain_fade`.
    pub(crate) fn give_up_transition(&mut self, pane: PaneId, now: Duration) -> bool {
        let Some(outer) = self.pane_outer_of(pane) else {
            return false;
        };
        let Some(held) = self.panes.get_mut(pane) else {
            return false;
        };
        let leaving = held.leaving();
        let Some(left) = present::give_up(held, outer, now, leaving) else {
            return false;
        };
        if leaving {
            held.land_by(now + left);
        }
        self.redraw = true;
        true
    }

    /// Crossfade `pane`, whose rectangle goes from `was` to `to` on a glide
    /// of `motion`, through its `effects.on.resize`, when that changes its
    /// size. A drag on an edge is not one: the window is under a hand, and
    /// each step of it is its own. Nor is one of a window that lags behind a
    /// hand: one effect is drawn at a time, and it would be flat at once.
    /// `tests::real_client::reflow_on_close::transitions::a_size_change_crossfades_and_waits_for_no_commit`,
    /// `tests::real_client::reflow_on_close::transitions::a_lag_and_a_size_change_never_cut_to_each_other`.
    pub(super) fn crossfade_size(
        &mut self,
        pane: PaneId,
        (was, to): (Size<i32, Logical>, Size<i32, Logical>),
        motion: AnimationSpec,
    ) {
        let lags = |held: &Pane| {
            held.sway()
                .is_some_and(|sway| sway.geometry((1.0, 1.0)).is_some())
        };
        if was == to || self.resize_gesture.is_some() || self.panes.get(pane).is_some_and(lags) {
            return;
        }
        let Some(play) = self.configured_play(pane, Event::Resize) else {
            return;
        };
        let Some((deform, _, _)) = self.through(&play, Event::Resize) else {
            return;
        };
        let animation = Animation::new(
            self.clock.now(),
            play.duration.unwrap_or(motion.duration),
            play.easing.unwrap_or(motion.easing),
        );
        let now = self.clock.now();
        if let Some(held) = self.panes.get_mut(pane) {
            held.meshes_mut().begin();
            let mut from = was;
            if let Some(swap) = held.swap() {
                let (size, wanted) = (swap.was(), swap.wanted());
                let share = swap.geometry(now).map(|drawn| drawn.progress);
                if wanted {
                    // Changed twice before a pass drew it: what was on screen
                    // is still what it was before the first.
                    from = size;
                } else if let Some(share) = share {
                    #[expect(clippy::cast_possible_truncation, reason = "a share")]
                    held.captures_mut().caught(share as f32, size);
                }
            }
            held.set_swap(Some(Swap::new(deform.effect, animation, from)));
            held.set_sway(None);
        }
    }

    /// Move every window's lag on to `now`, the pass's instant: what a hand
    /// holds and, where its `effects.on.move` says so, what glides. Before
    /// the pass's plans are made, so the lag drawn is this pass's. Costs
    /// nothing with no `effects.on.move`.
    /// `tests::real_client::reflow_on_close::transitions::a_dragged_window_lags_about_the_pointer_and_settles`.
    pub(crate) fn sway(&mut self, now: Duration) {
        if !self.effect_settings.on.any(Event::Move)
            && !self.panes.iter().any(|pane| pane.sway().is_some())
        {
            return;
        }
        let held: Vec<(PaneId, smithay::utils::Point<f64, Logical>)> = self
            .moves
            .iter()
            .filter(|moving| !moving.over())
            .filter_map(|moving| Some((self.panes.id_of(moving.window())?, moving.at())))
            .collect();
        let panes: Vec<PaneId> = self
            .panes
            .iter()
            .filter(|pane| !pane.leaving())
            .map(Pane::id)
            .collect();
        for pane in panes {
            let hand = held.iter().find(|(id, _)| *id == pane).map(|(_, at)| *at);
            self.sway_one(pane, hand, now);
        }
    }

    fn sway_one(
        &mut self,
        pane: PaneId,
        hand: Option<smithay::utils::Point<f64, Logical>>,
        now: Duration,
    ) {
        let Some(held) = self.panes.get(pane) else {
            return;
        };
        let gliding = present::gliding(held, now);
        if held.sway().is_none() && hand.is_none() && !gliding {
            return;
        }
        if held.sway().is_none() {
            // It begins to lag, from nothing, once what it is drawn through
            // now has played: one effect is drawn at a time, and a lag grown
            // behind another's back would be there at once when that ends.
            // `tests::real_client::reflow_on_close::transitions::a_lag_and_a_size_change_never_cut_to_each_other`.
            if self
                .drawn_at(held, self.pane_outer(held), now)
                .deform
                .is_some_and(|deform| !deform.effect.is_at_rest())
            {
                return;
            }
            let Some(play) = self.configured_play(pane, Event::Move) else {
                return;
            };
            if hand.is_none() && !play.glide {
                return;
            }
            let Some((deform, _, _)) = self.through(&play, Event::Move) else {
                return;
            };
            if let Some(held) = self.panes.get_mut(pane) {
                held.meshes_mut().begin();
                held.set_sway(Some(Sway::new(deform.effect, play.spring, play.glide)));
            }
        }
        let Some(held) = self.panes.get(pane) else {
            return;
        };
        let rect = self.drawn_at(held, self.pane_outer(held), now).rect;
        let Some(sway) = self.panes.get_mut(pane).and_then(Pane::sway_mut) else {
            return;
        };
        // Held under the pointer, wherever on the window that is now: a
        // window restored by its drag shrinks about it.
        if let Some(at) = hand {
            let share = |at: f64, from: f64, size: f64| {
                if size > 0.0 {
                    ((at - from) / size).clamp(0.0, 1.0)
                } else {
                    0.5
                }
            };
            sway.hold((
                share(at.x, rect.loc.x, rect.size.w),
                share(at.y, rect.loc.y, rect.size.h),
            ));
        }
        let (u, v) = sway.held_at();
        let at = match hand {
            // The pointer's own place and not the window's whole pixel of it.
            Some(at) if rect.contains(at) => (at.x, at.y),
            _ => (rect.loc.x + rect.size.w * u, rect.loc.y + rect.size.h * v),
        };
        let glides = sway.glide && gliding;
        let lags = sway.step(now, at);
        if !lags && hand.is_none() && !glides {
            // Settled and let go of: nothing of it is kept.
            if let Some(held) = self.panes.get_mut(pane) {
                held.set_sway(None);
            }
        }
    }

    /// Retire what has played out, and whether anything still asks for
    /// frames: a lag not settled, a size change not done. A window held and
    /// not moved asks for none.
    /// `tests::real_client::reflow_on_close::transitions::a_dragged_window_lags_about_the_pointer_and_settles`.
    pub(super) fn settle_transitions(&mut self, now: Duration) -> bool {
        let mut playing = false;
        let mut done = Vec::new();
        for pane in self.panes.iter() {
            if let Some(swap) = pane.swap() {
                if swap.done(now) {
                    done.push(pane.id());
                }
                playing = true;
            }
            playing |= pane
                .sway()
                .is_some_and(|sway| sway.geometry((1.0, 1.0)).is_some());
        }
        for pane in done {
            if let Some(held) = self.panes.get_mut(pane) {
                held.set_swap(None);
            }
        }
        playing
    }

    /// The effects `effects.on` names, wanted from now on so they are
    /// compiled before the first is played, and each bound once to say on
    /// the overlay what is wrong with it: under `on`, naming the event.
    /// `tests::real_client::reflow_on_close::transitions::an_effect_that_is_not_there_plays_the_plain_fade`.
    pub(super) fn apply_transitions(&mut self) {
        use crate::effect::host::Problem;
        let on = self.effect_settings.on.clone();
        self.effects
            .want("on", on.plays().map(|(_, play)| play.effect.clone()));
        self.effects.clear_problems_of("on");
        let file = self.wm_file();
        let limit = self.effect_settings.limits.params;
        for wrong in unplayable(&self.effects, limit, &on) {
            self.effects
                .push_problem(Problem::error("on", &file, None, wrong));
        }
    }
}

/// What is wrong with each effect `on` names, as the overlay and `--check`
/// say it: its params do not bind, or it has nothing to draw a window with.
/// One nobody has is its own problem already.
/// `tests::real_client::reflow_on_close::transitions::an_effect_that_is_not_there_plays_the_plain_fade`,
/// `check::tests::what_effects_on_names_is_checked`.
pub(crate) fn unplayable(
    effects: &crate::effect::host::Host,
    limit: usize,
    on: &crate::effect::transitions::Transitions,
) -> Vec<String> {
    on.plays()
        .filter_map(|(event, play)| {
            let name = play.effect.as_str();
            let (_, bound) = super::commands::bind_to_play(effects, limit, name, &play.params)?;
            let wrong = match bound {
                Err(message) => message,
                Ok(_) if !effects.plays(name) => {
                    "it has neither a `mesh` nor a `frag` the warp can draw a window with"
                        .to_owned()
                }
                Ok(_) => return None,
            };
            Some(format!("effects.on.{event}, `{name}`: {wrong}"))
        })
        .collect()
}
