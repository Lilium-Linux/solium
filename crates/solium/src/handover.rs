//! One window's frame giving way to another style's (#234): how far it has
//! got, and how opaque each of the two frames is on the way.
//!
//! **Neither frame is ever the only one and see-through.** Two pictures each
//! at half opacity show what is behind the window through both, so a plain
//! crossfade of two titlebars dims in the middle. Here the new frame fades in
//! beneath the old one, which is whole until it has; then the old one fades
//! out over it. What both frames cover stays covered the whole way.
//! `tests::one_of_the_two_frames_is_always_whole`.
//!
//! The insets and the client's corners go from the one frame's to the other's
//! by the same number, so the window's content moves with the picture of the
//! frame round it (`state::handover`). Pure: the clock is handed in.

use std::time::Duration;

use solium_animation::Coast;

use crate::effect::rules::Fade;

/// How a window's frame gives way to another style's when the configuration
/// says nothing: `config.lua`'s own default for `pane_change`.
pub(crate) const CHANGE: Fade = Fade {
    duration: Duration::from_millis(200),
    curve: solium_animation::Curve::OutCubic,
};

/// One frame giving way to another. The two are drawn one over the other and
/// stay in that order, whichever is the one the window now has: turned round
/// part of the way, it runs back the way it came rather than changing which is
/// on top.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Handover {
    /// The share at `since`, and where it is going: 1 is the frame beneath
    /// alone, 0 the one on top.
    from: f64,
    to: f64,
    since: Duration,
    fade: Fade,
    /// The speed it was turned round at, in shares a second, over what its
    /// own start already has.
    carried: f64,
    /// The top edge a floating window's frame is not pushed above, in the
    /// space's coordinates; `None` for a window held in its place.
    pub(crate) floor: Option<i32>,
}

impl Handover {
    /// From the frame on top, the one the window had, to the one beneath.
    pub(crate) fn new(fade: Fade, now: Duration, floor: Option<i32>) -> Self {
        Self {
            from: 0.0,
            to: 1.0,
            since: now,
            fade,
            carried: 0.0,
            floor,
        }
    }

    /// The frame it was leaving is the one the window has again: back from
    /// where it is, with the speed it has.
    /// `tests::turned_round_it_goes_back_from_where_it_is_at_the_speed_it_had`.
    pub(crate) fn turn(&mut self, now: Duration) {
        let speed = self.speed(now);
        self.from = self.share(now);
        self.to = 1.0 - self.to;
        self.since = now;
        self.carried = 0.0;
        self.carried = speed - self.speed(now);
    }

    /// How far from the frame on top, 0, to the one beneath, 1.
    pub(crate) fn share(&self, now: Duration) -> f64 {
        let duration = self.fade.duration;
        let gone = now.saturating_sub(self.since);
        let progress = if gone >= duration {
            1.0
        } else {
            self.fade
                .curve
                .at(gone.as_secs_f64() / duration.as_secs_f64())
        };
        let coasted = Coast::new(self.since, duration, self.fade.curve).at(now) * self.carried;
        (self.from + (self.to - self.from) * progress + coasted).clamp(0.0, 1.0)
    }

    /// In shares a second, over the next millisecond: no curve says its own.
    fn speed(&self, now: Duration) -> f64 {
        const STEP: Duration = Duration::from_millis(1);
        (self.share(now + STEP) - self.share(now)) / STEP.as_secs_f64()
    }

    pub(crate) fn done(&self, now: Duration) -> bool {
        now.saturating_sub(self.since) >= self.fade.duration
    }

    /// The fade it runs on, which the slots of the two styles' rules take
    /// when they have none of their own.
    pub(crate) const fn fade(&self) -> Fade {
        self.fade
    }

    /// Whether the frame the window now has is the one drawn on top.
    pub(crate) fn on_top(&self) -> bool {
        self.to < 0.5
    }

    /// How opaque the frame the window now has is, and the one it is leaving.
    /// `tests::one_of_the_two_frames_is_always_whole`.
    pub(crate) fn opacities(&self, now: Duration) -> (f32, f32) {
        let share = self.share(now);
        #[expect(clippy::cast_possible_truncation, reason = "an opacity, in 0..1")]
        let of = |way: f64| (way * 2.0).clamp(0.0, 1.0) as f32;
        let (beneath, over) = (of(share), of(1.0 - share));
        if self.on_top() {
            (over, beneath)
        } else {
            (beneath, over)
        }
    }

    /// The share of the frame the window now has, 1 once it is alone: what
    /// its insets and its corners are mixed by.
    pub(crate) fn arrived(&self, now: Duration) -> f64 {
        let share = self.share(now);
        if self.on_top() { 1.0 - share } else { share }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Handover;
    use crate::effect::rules::Fade;

    fn ms(ms: u64) -> Duration {
        Duration::from_secs(50) + Duration::from_millis(ms)
    }

    fn over(duration: u64, curve: solium_animation::Curve) -> Handover {
        Handover::new(
            Fade {
                duration: Duration::from_millis(duration),
                curve,
            },
            ms(0),
            None,
        )
    }

    /// Nothing behind the window shows through the middle of a change of
    /// style: whatever the instant, one of the frames is at its full opacity.
    #[test]
    fn one_of_the_two_frames_is_always_whole() {
        let mut handover = over(200, solium_animation::Curve::OutCubic);
        for at in 0..200 {
            if at == 120 {
                handover.turn(ms(at));
            }
            let (now, leaving) = handover.opacities(ms(at));
            assert!(
                (now - 1.0).abs() < f32::EPSILON || (leaving - 1.0).abs() < f32::EPSILON,
                "{now} and {leaving} at {at} ms"
            );
        }
        let handover = over(200, solium_animation::Curve::Linear);
        assert_eq!(handover.opacities(ms(0)), (0.0, 1.0));
        assert_eq!(handover.opacities(ms(200)), (1.0, 0.0));
        assert!(!handover.done(ms(199)) && handover.done(ms(200)));
    }

    /// Changed back part of the way, neither frame's opacity steps, and the
    /// share goes on the way it was going before it turns.
    #[test]
    fn turned_round_it_goes_back_from_where_it_is_at_the_speed_it_had() {
        let mut handover = over(200, solium_animation::Curve::Linear);
        let (was, leaving) = handover.opacities(ms(60));
        let share = handover.share(ms(60));
        handover.turn(ms(60));
        let (back, left) = handover.opacities(ms(60));
        assert!((back - leaving).abs() < 1e-5 && (left - was).abs() < 1e-5);
        assert!((handover.share(ms(60)) - share).abs() < 1e-9);
        // 5 shares a second in the way it was going, and not at once the other.
        let next = handover.share(ms(61)) - share;
        assert!((next - 0.005).abs() < 5e-4, "moved {next} in a millisecond");
        assert!(handover.share(ms(220)) < share, "and then back");
        assert!(handover.share(ms(260)).abs() < 1e-9 && handover.done(ms(260)));
        assert!((handover.arrived(ms(260)) - 1.0).abs() < 1e-9);
    }
}
