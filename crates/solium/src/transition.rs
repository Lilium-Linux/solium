//! What a pane carries of the transitions `effects.on` plays on it that are
//! not its transform's: the lag of a window being moved ([`Sway`]) and the
//! picture of a window from before its size changed ([`Swap`]). An opening
//! and a closing are the pane's own transform, and live in `crate::present`.
//!
//! Each answers a [`Geometry`] for an instant, which is drawn by the same warp
//! a `present`'s is, and each is dropped the moment it is done, so a window at
//! rest is drawn and costs as it did before any of this was configured.

use std::time::Duration;

use solium_animation::Animation;

use crate::effect::transitions::Spring;
use crate::present::Geometry;

/// How long a window that was still is taken to have been moving for when it
/// is found somewhere else: about a frame. How long it had stood there says
/// nothing of how fast it left.
pub(crate) const FIRST: Duration = Duration::from_millis(8);

/// A lag this small, in logical pixels, at a speed this small, in logical
/// pixels a second, is none: a twentieth of a pixel is not drawn.
const STILL: (f64, f64) = (0.05, 2.0);

/// One axis of the spring what hangs from a held window follows it on: how
/// far behind it is, and how fast it itself moves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Lag {
    pub(crate) off: f64,
    pub(crate) speed: f64,
}

impl Lag {
    pub(crate) const NONE: Self = Self {
        off: 0.0,
        speed: 0.0,
    };

    /// This, `seconds` later, when what it follows moved at `speed` all the
    /// while: the exact solution and not a step of one, so two half steps are
    /// the whole one and a window lags the same at 60 Hz and at 260
    /// (`tests::a_lag_is_the_same_at_any_rate`).
    ///
    /// What follows is pulled by the spring and slowed by the air it moves
    /// through, so a window moved steadily drags it a steady way behind
    /// (`tests::a_steady_drag_lags_steadily_and_settles_to_nothing`).
    pub(crate) fn after(self, spring: Spring, speed: f64, seconds: f64) -> Self {
        let (k, c) = (spring.stiffness, spring.damping);
        // Where it would hang if this went on for ever, and how far it is
        // from there.
        let hangs = -c * speed / k;
        let (x, v) = (self.off - hangs, self.speed - speed);
        let half = c / 2.0;
        let apart = half * half - k;
        let (off, moving) = if apart.abs() <= 1e-9 * k {
            let fall = (-half * seconds).exp();
            let b = v + half * x;
            (
                (x + b * seconds) * fall,
                (b - half * (x + b * seconds)) * fall,
            )
        } else if apart < 0.0 {
            let turn = (-apart).sqrt();
            let fall = (-half * seconds).exp();
            let (sin, cos) = (turn * seconds).sin_cos();
            let b = (v + half * x) / turn;
            (
                (x * cos + b * sin) * fall,
                ((b * turn - half * x) * cos - (x * turn + half * b) * sin) * fall,
            )
        } else {
            let root = apart.sqrt();
            let (one, two) = (-half + root, -half - root);
            let b = (v - one * x) / (two - one);
            let a = x - b;
            let (first, second) = ((one * seconds).exp(), (two * seconds).exp());
            (a * first + b * second, a * one * first + b * two * second)
        };
        Self {
            off: off + hangs,
            speed: moving + speed,
        }
    }

    fn still(self) -> bool {
        self.off.abs() < STILL.0 && self.speed.abs() < STILL.1
    }
}

/// A window being moved, and how far what hangs from where it is held lags
/// behind it: `effects.on.move`'s.
#[derive(Clone, Debug)]
pub(crate) struct Sway {
    /// The effect, its lag to be filled in.
    play: Geometry,
    spring: Spring,
    /// Whether a layout's glide sways it too, or only a hand.
    pub(crate) glide: bool,
    /// Where it is held, in its unit square.
    grab: (f64, f64),
    lag: (Lag, Lag),
    /// Where the point it is held by was, and when.
    last: Option<(Duration, (f64, f64))>,
}

impl Sway {
    pub(crate) const fn new(play: Geometry, spring: Spring, glide: bool) -> Self {
        const NONE: Lag = Lag {
            off: 0.0,
            speed: 0.0,
        };
        Self {
            play,
            spring,
            glide,
            grab: (0.5, 0.5),
            lag: (NONE, NONE),
            last: None,
        }
    }

    pub(crate) const fn bleed(&self) -> f64 {
        self.play.bleed
    }

    /// Where it is held from now on, as shares of the window.
    pub(crate) const fn hold(&mut self, grab: (f64, f64)) {
        self.grab = grab;
    }

    pub(crate) const fn held_at(&self) -> (f64, f64) {
        self.grab
    }

    /// The point it is held by is at `at` now, in logical pixels: the lag
    /// moves on from the last time it was said, and whether anything of it is
    /// left. Once a pass, at the pass's instant.
    /// `tests::a_window_that_stood_leaves_at_the_speed_it_is_found_moving`.
    pub(crate) fn step(&mut self, now: Duration, at: (f64, f64)) -> bool {
        let Some((then, was)) = self.last.replace((now, at)) else {
            return false;
        };
        let moved = (at.0 - was.0, at.1 - was.1);
        let mut passed = now.saturating_sub(then);
        if self.still() {
            if moved == (0.0, 0.0) {
                self.lag = (Lag::default(), Lag::default());
                return false;
            }
            passed = passed.min(FIRST);
        }
        let seconds = passed.as_secs_f64();
        if seconds <= 0.0 {
            // No time for it to have moved in: made up in the next step.
            self.last = Some((then, was));
            return !self.still();
        }
        self.lag = (
            self.lag.0.after(self.spring, moved.0 / seconds, seconds),
            self.lag.1.after(self.spring, moved.1 / seconds, seconds),
        );
        !self.still() || moved != (0.0, 0.0)
    }

    fn still(&self) -> bool {
        self.lag.0.still() && self.lag.1.still()
    }

    /// What a window of `size` is drawn through, or `None` while it lags by
    /// nothing. Its progress is how far it lags against its own diagonal.
    /// `tests::a_still_window_is_drawn_through_nothing`.
    pub(crate) fn geometry(&self, (w, h): (f64, f64)) -> Option<Geometry> {
        if self.still() {
            return None;
        }
        let lag = (self.lag.0.off, self.lag.1.off);
        let progress = lag.0.hypot(lag.1) / w.hypot(h).max(1.0);
        (progress > 0.0).then_some(Geometry {
            progress,
            grab: self.grab,
            lag,
            ..self.play
        })
    }
}

/// A window whose size changed, and the picture of it from before:
/// `effects.on.resize`'s. Its progress is how much of what was is still
/// there, 1 as it changes and 0 once it is what it is now.
#[derive(Clone, Debug)]
pub(crate) struct Swap {
    play: Geometry,
    animation: Animation,
    /// The size it had, which its picture from before is taken at.
    was: smithay::utils::Size<i32, smithay::utils::Logical>,
    /// Whether that picture is still to be taken: on the first pass after the
    /// change, before its client can have drawn anything new.
    wanted: bool,
}

impl Swap {
    pub(crate) const fn new(
        play: Geometry,
        animation: Animation,
        was: smithay::utils::Size<i32, smithay::utils::Logical>,
    ) -> Self {
        Self {
            play,
            animation,
            was,
            wanted: true,
        }
    }

    pub(crate) const fn bleed(&self) -> f64 {
        self.play.bleed
    }

    pub(crate) const fn was(&self) -> smithay::utils::Size<i32, smithay::utils::Logical> {
        self.was
    }

    pub(crate) const fn wanted(&self) -> bool {
        self.wanted
    }

    pub(crate) const fn taken(&mut self) {
        self.wanted = false;
    }

    /// `tests::a_size_change_starts_as_it_was_and_ends_as_it_is`.
    pub(crate) fn geometry(&self, now: Duration) -> Option<Geometry> {
        (!self.animation.done(now)).then(|| Geometry {
            progress: 1.0 - self.animation.progress(now),
            ..self.play
        })
    }

    pub(crate) fn done(&self, now: Duration) -> bool {
        self.animation.done(now)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Lag, Spring, Swap, Sway};
    use crate::effect::settings::PresentFailed;
    use crate::present::Geometry;

    const CRITICAL: Spring = Spring {
        stiffness: 400.0,
        damping: 40.0,
    };

    fn sway() -> Sway {
        Sway::new(Geometry::for_test(PresentFailed::Flat), CRITICAL, false)
    }

    /// **A lag is the same at any rate**: a second of a window moved at one
    /// speed and then held still, in steps of 60 Hz, 260 Hz and 1 kHz, leaves
    /// it the same way behind, whatever the spring's damping.
    #[test]
    fn a_lag_is_the_same_at_any_rate() {
        for damping in [12.0, 40.0, 90.0] {
            let spring = Spring {
                stiffness: 400.0,
                damping,
            };
            let run = |rate: u32| {
                let step = 1.0 / f64::from(rate);
                let mut lag = Lag::default();
                for at in 0..rate {
                    let speed = if at < rate / 5 { 900.0 } else { 0.0 };
                    lag = lag.after(spring, speed, step);
                    if at == rate / 5 - 1 {
                        assert!(lag.off < -10.0, "it lags behind: {lag:?}");
                    }
                }
                lag
            };
            let (slow, fast, faster) = (run(60), run(260), run(1000));
            assert!((slow.off - fast.off).abs() < 1e-6, "{slow:?} {fast:?}");
            assert!((faster.off - fast.off).abs() < 1e-6);
        }
    }

    /// **A steady drag lags steadily, and let go of it settles to nothing**
    /// without swinging past, and then there is nothing left to draw.
    #[test]
    fn a_steady_drag_lags_steadily_and_settles_to_nothing() {
        let mut lag = Lag::default();
        for _ in 0..2000 {
            lag = lag.after(CRITICAL, 1000.0, 0.004);
        }
        assert!((lag.off + 100.0).abs() < 1e-3, "c v / k: {lag:?}");
        let mut least = lag.off;
        for _ in 0..1000 {
            lag = lag.after(CRITICAL, 0.0, 0.001);
            assert!(lag.off < 1e-9, "critically damped, it swung past: {lag:?}");
            least = least.max(lag.off);
        }
        assert!(lag.still(), "{lag:?}");
    }

    /// **A still window is drawn through nothing**, one being moved through
    /// its effect with the lag behind it and the point it is held by, and
    /// once it has settled through nothing again.
    #[test]
    fn a_still_window_is_drawn_through_nothing() {
        let ms = Duration::from_millis;
        let mut sway = sway();
        sway.hold((0.25, 0.1));
        assert!(!sway.step(ms(0), (100.0, 50.0)));
        assert!(!sway.step(ms(500), (100.0, 50.0)));
        assert!(sway.geometry((400.0, 300.0)).is_none());
        for at in 1..=20_u32 {
            assert!(sway.step(
                ms(500 + 4 * u64::from(at)),
                (100.0 + 4.0 * f64::from(at), 50.0)
            ));
        }
        let drawn = sway.geometry((400.0, 300.0)).expect("it lags");
        assert_eq!(drawn.grab, (0.25, 0.1));
        assert!(drawn.lag.0 < -10.0 && drawn.lag.1 == 0.0, "{drawn:?}");
        assert!((drawn.progress - -drawn.lag.0 / 500.0).abs() < 1e-9);
        let mut steps = 0;
        while sway.step(ms(580 + 4 * steps), (180.0, 50.0)) {
            steps += 1;
            assert!(steps < 250, "it does not settle within a second");
        }
        assert!(sway.geometry((400.0, 300.0)).is_none());
    }

    /// **A window that stood leaves at the speed it is found moving**, not
    /// spread over however long it stood.
    #[test]
    fn a_window_that_stood_leaves_at_the_speed_it_is_found_moving() {
        let after = |stood: u64| {
            let mut sway = sway();
            sway.step(Duration::ZERO, (0.0, 0.0));
            assert!(sway.step(Duration::from_millis(stood), (12.0, 0.0)));
            sway.geometry((400.0, 300.0)).expect("it lags").lag.0
        };
        assert!((after(5000) - after(8)).abs() < 1e-9);
        assert!(after(8) < -1.0);
    }

    /// **A size change starts as it was and ends as it is.**
    #[test]
    fn a_size_change_starts_as_it_was_and_ends_as_it_is() {
        let ms = Duration::from_millis;
        let mut swap = Swap::new(
            Geometry::for_test(PresentFailed::Flat),
            solium_animation::Animation::new(ms(100), ms(200), solium_animation::Curve::Linear),
            (400, 300).into(),
        );
        let progress = |at| swap.geometry(ms(at)).map(|drawn| drawn.progress);
        assert_eq!(progress(100), Some(1.0));
        assert!((progress(200).expect("under way") - 0.5).abs() < 1e-9);
        assert_eq!(progress(300), None);
        assert!(swap.done(ms(300)) && swap.wanted());
        swap.taken();
        assert!(!swap.wanted());
    }
}
