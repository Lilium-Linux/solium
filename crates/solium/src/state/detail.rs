//! `effects.detail`: how large a window drawn in three dimensions is captured,
//! and what scale its application is asked to draw at.
//!
//! A window far down a room covers a few hundred pixels and one the viewer
//! has walked up to covers more than it has. Captured at its own size, the
//! first is twenty times the work and glitters as it moves, drawn from a
//! picture with more in it than there are pixels to show; the second is soft.
//! So each is captured near the size it is seen at, in steps, and an
//! application whose window stays near is asked for a picture with that much
//! in it, as it would be on a monitor of a larger scale.

use std::time::Duration;

use smithay::utils::{Logical, Size};
use smithay::wayland::fractional_scale::with_fractional_scale;

use super::Solium;
use crate::pane::PaneId;
use crate::present::Frame;

/// The sizes a capture is taken at, as parts of the window's own.
const STEPS: [f64; 13] = [
    0.125, 0.1875, 0.25, 0.375, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0,
];
/// How far under a smaller step a window has to be before it is taken, so one
/// that hovers about a step is not captured again at each crossing.
const CLEAR: f64 = 0.9;
/// How long a window stays near before its application is asked: one flown
/// past draws nothing twice.
const SETTLED: Duration = Duration::from_millis(200);

/// What one window drawn in three dimensions is captured and asked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Detail {
    step: f64,
    /// What its application was last asked for, against its monitor's scale.
    asked: f64,
    /// When `step` became another.
    since: Duration,
    /// Whether the last pass drew it in three dimensions.
    seen: bool,
}

impl Detail {
    /// What its application should be asked for.
    const fn wanted(self) -> f64 {
        if self.seen { self.step.max(1.0) } else { 1.0 }
    }

    fn pending(self) -> bool {
        (self.wanted() - self.asked).abs() > f64::EPSILON
    }
}

/// The step for a window drawn `needed` times its own size, from the one it
/// `held`, and never more than `most`.
/// `tests::a_step_is_taken_up_at_once_and_down_when_clear_of_it`.
fn step(held: Option<f64>, needed: f64, most: f64) -> f64 {
    let of = |needed: f64| {
        STEPS
            .iter()
            .copied()
            .find(|step| *step >= needed.min(most) - 1e-3)
            .unwrap_or(1.0)
            .min(most)
    };
    let (up, down) = (of(needed), of(needed / CLEAR));
    match held {
        Some(held) if held > up => held.min(down),
        _ => up,
    }
}

impl Solium {
    /// What part of its own size `pane` is captured at this pass.
    /// `tests::real_client::reflow_on_close::scene3d::a_far_window_is_captured_small_and_a_near_one_asked_for_more`.
    pub(crate) fn captured_at(
        &mut self,
        pane: PaneId,
        frame: &Frame,
        grid: Option<&crate::warp::Grid>,
        outer: Size<i32, Logical>,
        now: Duration,
    ) -> f64 {
        let Some(most) = self.effect_settings.detail else {
            return crate::render::capture_fraction(frame, grid, outer);
        };
        let Some(held) = self.panes.get_mut(pane) else {
            return 1.0;
        };
        let needed = crate::render::magnified(frame, grid, outer);
        let was = held.detail();
        let taken = step(was.map(|was| was.step), needed, most);
        held.set_detail(Some(Detail {
            step: taken,
            asked: was.map_or(1.0, |was| was.asked),
            since: was
                .filter(|was| (was.step - taken).abs() < f64::EPSILON)
                .map_or(now, |was| was.since),
            seen: true,
        }));
        taken
    }

    /// Ask the applications of windows that have stayed near, or gone flat,
    /// for the scale they are seen at. Nothing without `effects.detail`, once
    /// what it asked for is taken back.
    /// `tests::real_client::reflow_on_close::scene3d::a_far_window_is_captured_small_and_a_near_one_asked_for_more`.
    pub(crate) fn detail(&mut self, now: Duration) {
        if self.effect_settings.detail.is_none()
            && !self.panes.iter().any(|pane| pane.detail().is_some())
        {
            return;
        }
        let mut told = Vec::new();
        for pane in self.panes.iter_mut() {
            let Some(mut detail) = pane.detail() else {
                continue;
            };
            let settled = now.saturating_sub(detail.since) >= SETTLED;
            if detail.pending() && (settled || !detail.seen) {
                detail.asked = detail.wanted();
                told.extend(pane.client().cloned());
            }
            let over = !detail.seen && !detail.pending();
            if !detail.seen {
                // Flat: it comes near anew when it is next seen so.
                detail.step = 1.0;
            }
            detail.seen = false;
            pane.set_detail((!over).then_some(detail));
        }
        for window in told {
            self.ask_detail(&window);
        }
    }

    /// Whether a window is about to be asked, and so needs another pass.
    pub(crate) fn detail_pending(&self) -> bool {
        self.panes
            .iter()
            .any(|pane| pane.detail().is_some_and(Detail::pending))
    }

    /// What `window`'s application draws at, against its monitor's scale.
    pub(crate) fn detail_of(&self, window: &smithay::desktop::Window) -> f64 {
        self.panes
            .of(window)
            .and_then(crate::pane::Pane::detail)
            .map_or(1.0, |detail| detail.asked)
    }

    fn ask_detail(&self, window: &smithay::desktop::Window) {
        let Some(output) = self
            .space
            .outputs_for_element(window)
            .first()
            .cloned()
            .or_else(|| self.active_output())
        else {
            return;
        };
        let scale = output.current_scale().fractional_scale() * self.detail_of(window);
        #[expect(clippy::cast_possible_truncation, reason = "a monitor's scale")]
        let whole = scale.ceil() as i32;
        let transform = output.current_transform();
        window.with_surfaces(|surface, states| {
            with_fractional_scale(states, |fractional| fractional.set_preferred_scale(scale));
            smithay::wayland::compositor::send_surface_state(surface, states, whole, transform);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    /// **A step is taken up at once, and down when clear of it**: a window
    /// hovering about one is captured at one size.
    #[test]
    fn a_step_is_taken_up_at_once_and_down_when_clear_of_it() {
        let at = |held, needed| step(held, needed, 2.0);
        assert_eq!(at(None, 0.3), 0.375);
        assert_eq!(at(Some(0.375), 0.38), 0.5);
        assert_eq!(at(Some(0.5), 0.37), 0.5, "not clear of it yet");
        assert_eq!(at(Some(0.5), 0.33), 0.375);
        assert_eq!(at(Some(0.5), 0.05), 0.125);
        assert_eq!(at(Some(1.0), 1.1), 1.25);
        assert_eq!(at(None, 9.0), 2.0, "no more than it may");
        assert_eq!(step(None, 9.0, 1.0), 1.0);
        assert_eq!(step(None, 1.1, 1.1), 1.1);
    }
}
