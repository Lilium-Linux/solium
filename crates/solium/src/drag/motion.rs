//! How what a drag carries moves: where it is held, how it follows the hand,
//! how it comes, leans and goes. Pure: a time and the hand's place in, a
//! [`Pose`] out, so every rule here is a test's.
//!
//! **Nothing configured is nothing moved**: the pose is the hand's own place,
//! at full size and opaque, flat, at every instant, and never asks for a
//! frame (`tests::with_nothing_configured_the_icon_is_exactly_at_the_hand`).
//!
//! Every motion carries on from where the one before it had got to, with its
//! speed (`tests::a_drop_half_way_through_the_pick_up_carries_on_from_there`),
//! and is solved in closed form over the time between two frames, so it is
//! the same at 60 Hz and at 260
//! (`tests::following_is_the_same_at_any_frame_rate`).

use std::time::Duration;

use smithay::utils::{Logical, Point, Rectangle};
use solium_animation::{Animation, Coast, Curve, lerp};

use crate::mat4::Mat4;

/// Which point of what is carried sits on the hand.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Anchor {
    /// Where the application put it, with `wl_surface.offset` (#110).
    #[default]
    Client,
    /// Its top-left corner, whatever the application said.
    Pointer,
    /// Its middle.
    Centre,
    /// A point of it, as a share of its width and height.
    At(f64, f64),
}

impl Anchor {
    /// From the hand to the top-left corner of `bounds`, the picture's own
    /// box round its surface's corner, which the application has moved by
    /// `offset`. `tests::each_anchor_puts_its_own_point_on_the_hand`.
    pub(crate) fn to_corner(
        self,
        bounds: Rectangle<i32, Logical>,
        offset: Point<i32, Logical>,
    ) -> Point<f64, Logical> {
        let size = bounds.size.to_f64();
        match self {
            Self::Client => (bounds.loc + offset).to_f64(),
            Self::Pointer => Point::default(),
            Self::Centre => (-size.w / 2.0, -size.h / 2.0).into(),
            Self::At(x, y) => (-size.w * x, -size.h * y).into(),
        }
    }
}

/// How it comes or goes: the size and the opacity it comes from, or goes to,
/// as shares of its own, and over how long.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Moment {
    pub(crate) scale: f64,
    pub(crate) opacity: f64,
    pub(crate) duration: Duration,
    pub(crate) curve: Curve,
}

/// A refused drag's end: a [`Moment`], and whether it flies back to where it
/// was picked up as it goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Refused {
    pub(crate) moment: Moment,
    pub(crate) back: bool,
}

/// The spring it follows the hand on, its mass 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Follow {
    pub(crate) stiffness: f64,
    pub(crate) damping: f64,
}

/// How its speed leans it: degrees at `speed` logical pixels a second and
/// past it, on a spring of its own so a jolt of the hand is not a jolt of the
/// picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tilt {
    /// Out of the screen: about the vertical axis for a sideways speed, about
    /// the horizontal one for an up or down one.
    pub(crate) turn: f64,
    /// In the screen's plane, with the sideways speed.
    pub(crate) lean: f64,
    pub(crate) speed: f64,
    /// How far the eye is, in logical pixels: nearer is a wider lens.
    pub(crate) perspective: f64,
    pub(crate) stiffness: f64,
    pub(crate) damping: f64,
}

/// Everything about how it moves, as the configuration's `drag` table says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Motions {
    pub(crate) anchor: Anchor,
    pub(crate) scale: f64,
    pub(crate) opacity: f64,
    pub(crate) pick_up: Option<Moment>,
    pub(crate) follow: Option<Follow>,
    pub(crate) tilt: Option<Tilt>,
    pub(crate) drop: Option<Moment>,
    pub(crate) refused: Option<Refused>,
}

impl Default for Motions {
    fn default() -> Self {
        Self {
            anchor: Anchor::Client,
            scale: 1.0,
            opacity: 1.0,
            pick_up: None,
            follow: None,
            tilt: None,
            drop: None,
            refused: None,
        }
    }
}

impl Motions {
    /// Whether anything of it ever moves by itself.
    fn still(&self) -> bool {
        self.pick_up.is_none()
            && self.follow.is_none()
            && self.tilt.is_none()
            && self.drop.is_none()
            && self.refused.is_none()
    }
}

/// How it is drawn at one instant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    /// Where the anchored point is, in the global space.
    pub(crate) at: Point<f64, Logical>,
    pub(crate) scale: f64,
    pub(crate) opacity: f64,
    /// Turned about the anchored point; the identity while it is flat.
    pub(crate) matrix: Mat4,
}

impl Pose {
    /// Exactly the hand's, as a drag with nothing configured is drawn.
    fn plain(at: Point<f64, Logical>) -> Self {
        Self {
            at,
            scale: 1.0,
            opacity: 1.0,
            matrix: Mat4::IDENTITY,
        }
    }

    #[cfg(test)]
    pub(crate) fn flat(&self) -> bool {
        self.matrix == Mat4::IDENTITY
    }
}

/// A number on a spring: where it is, and how fast it goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sprung {
    value: f64,
    velocity: f64,
}

impl Sprung {
    /// `dt` seconds on, pulled to `target` by a spring of unit mass, solved
    /// rather than stepped so a long frame is as right as a short one.
    /// `tests::following_is_the_same_at_any_frame_rate`.
    fn toward(self, target: f64, stiffness: f64, damping: f64, dt: f64) -> Self {
        let (x, v) = (self.value - target, self.velocity);
        let half = damping / 2.0;
        let apart = half * half - stiffness;
        let (x, v) = if apart.abs() < 1e-6 {
            let swing = v + half * x;
            let decay = (-half * dt).exp();
            (decay * (x + swing * dt), decay * (v - half * swing * dt))
        } else if apart < 0.0 {
            let rate = (-apart).sqrt();
            let (sin, cos) = (rate * dt).sin_cos();
            let decay = (-half * dt).exp();
            (
                decay * (x * cos + (v + half * x) / rate * sin),
                decay * (v * cos - (half * v + stiffness * x) / rate * sin),
            )
        } else {
            let root = apart.sqrt();
            let (slow, fast) = (-half + root, -half - root);
            let a = (v - fast * x) / (slow - fast);
            let b = x - a;
            let (slowly, quickly) = ((slow * dt).exp(), (fast * dt).exp());
            (
                a * slowly + b * quickly,
                a * slow * slowly + b * fast * quickly,
            )
        };
        Self {
            value: target + x,
            velocity: v,
        }
    }

    /// At `target` and still, to within `near` of it and a second's worth of
    /// it: then it is there exactly, and nothing is asked for on its account.
    fn rested(&mut self, target: f64, near: f64) -> bool {
        let rested = (self.value - target).abs() < near && self.velocity.abs() < near * 20.0;
        if rested {
            *self = Self {
                value: target,
                velocity: 0.0,
            };
        }
        rested
    }
}

/// A number on its way from one value to another, with what it carried of the
/// speed it had: an [`Animation`] and its [`Coast`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct Glide {
    from: f64,
    to: f64,
    /// The speed it had that the curve's own start does not.
    carried: f64,
    animation: Animation,
    coast: Coast,
}

/// The step a speed is measured over.
const INSTANT: Duration = Duration::from_micros(500);

impl Glide {
    fn new(
        from: f64,
        to: f64,
        speed: f64,
        (duration, curve): (Duration, Curve),
        now: Duration,
    ) -> Self {
        let animation = Animation::new(now, duration, curve);
        let own = (to - from) * animation.progress(now + INSTANT) / INSTANT.as_secs_f64();
        // What the curve already starts with is not added twice; a speed the
        // other way is carried whole, so it turns round rather than stops.
        let carried = if own * speed > 0.0 {
            speed.signum() * (speed.abs() - own.abs()).max(0.0)
        } else {
            speed
        };
        Self {
            from,
            to,
            carried,
            animation,
            coast: Coast::new(now, duration, curve),
        }
    }

    fn resting(at: f64, now: Duration) -> Self {
        Self::new(at, at, 0.0, (Duration::ZERO, Curve::Linear), now)
    }

    fn at(&self, now: Duration) -> f64 {
        lerp(self.from, self.to, self.animation.progress(now)) + self.carried * self.coast.at(now)
    }

    /// How fast it goes at `now`, a second.
    fn speed(&self, now: Duration) -> f64 {
        if self.done(now) {
            return 0.0;
        }
        (self.at(now + INSTANT) - self.at(now)) / INSTANT.as_secs_f64()
    }

    fn done(&self, now: Duration) -> bool {
        self.animation.done(now) && (self.carried == 0.0 || self.coast.done(now))
    }

    /// The same glide, on to somewhere else from where it has got to.
    fn on_to(self, to: f64, over: (Duration, Curve), now: Duration) -> Self {
        Self::new(self.at(now), to, self.speed(now), over, now)
    }
}

/// How a drag ended, for what plays then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Dropped,
    Refused,
}

/// One drag's motion, from its pick-up to the end of its going.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Motion {
    motions: Motions,
    picked_at: Point<f64, Logical>,
    /// When it was last stepped, and where it was drawn then.
    last: Duration,
    at: [Sprung; 2],
    /// When and where the hand was last measured, which its speed is read
    /// from with no spring: no two frames closer together than [`APART`]
    /// make a speed.
    measured: (Duration, [f64; 2]),
    /// Flying back, where refused says so: the two glides home.
    home: Option<[Glide; 2]>,
    scale: Glide,
    opacity: Glide,
    /// Degrees about x, y and z.
    lean: [Sprung; 3],
    /// When what plays now began, and when it is over.
    began: Duration,
    until: Duration,
    ended: Option<End>,
    moving: bool,
    watched: bool,
}

/// The least time a speed is measured over: two instants a few microseconds
/// apart, a frame's and the drop's, would make any step of the hand a throw.
/// `tests::a_drop_after_the_hand_stood_still_is_not_thrown`.
const APART: Duration = Duration::from_millis(2);

/// Nearer than this to where it is going, in logical pixels, is there.
const THERE: f64 = 0.05;
/// And in degrees.
const LEVEL: f64 = 0.02;

impl Motion {
    /// Picked up at `hand`.
    pub(crate) fn new(motions: Motions, hand: Point<f64, Logical>, now: Duration) -> Self {
        let held = |value| Sprung {
            value,
            velocity: 0.0,
        };
        let (scale, opacity) = match motions.pick_up {
            Some(from) => {
                let over = (from.duration, from.curve);
                (
                    Glide::new(motions.scale * from.scale, motions.scale, 0.0, over, now),
                    Glide::new(
                        motions.opacity * from.opacity,
                        motions.opacity,
                        0.0,
                        over,
                        now,
                    ),
                )
            }
            None => (
                Glide::resting(motions.scale, now),
                Glide::resting(motions.opacity, now),
            ),
        };
        Self {
            motions,
            picked_at: hand,
            last: now,
            at: [held(hand.x), held(hand.y)],
            measured: (now, [hand.x, hand.y]),
            home: None,
            scale,
            opacity,
            lean: [Sprung::default(); 3],
            began: now,
            until: now + scale.animation.duration(),
            ended: None,
            moving: motions.pick_up.is_some(),
            watched: false,
        }
    }

    /// It is first drawn now, `hand` having carried it a while unseen: it
    /// comes from here and in full, and goes back to where it was picked up.
    /// `tests::a_drag_first_drawn_late_still_comes_in_whole`.
    pub(crate) fn show(&mut self, hand: Point<f64, Logical>, now: Duration) {
        *self = Self {
            picked_at: self.picked_at,
            watched: self.watched,
            ..Self::new(self.motions, hand, now)
        };
    }

    pub(crate) fn motions(&self) -> &Motions {
        &self.motions
    }

    /// Whether a scene is told how fast it goes, and so is to be told that it
    /// stopped. `tests::a_watched_hand_is_heard_to_stop`.
    pub(crate) fn watch(&mut self, watched: bool) {
        self.watched = watched;
    }

    /// Whether the hand's own place is the picture's, to the pixel: nothing
    /// of it is configured to move, so there is nothing to step.
    pub(crate) fn still(&self) -> bool {
        self.motions.still()
    }

    /// The drag is over. What plays for that, or `false` when nothing is
    /// configured to, and it is gone at once. Stepped to `now` first, since
    /// no frame is drawn while a hand stands still, and the speed of the last
    /// one that was is an old one
    /// (`tests::a_drop_after_the_hand_stood_still_is_not_thrown`).
    /// `tests::a_refused_drag_flies_back_to_where_it_was_picked_up`.
    pub(crate) fn end(&mut self, end: End, hand: Point<f64, Logical>, now: Duration) -> bool {
        let (moment, back) = match end {
            End::Dropped => (self.motions.drop, false),
            End::Refused => (
                self.motions.refused.map(|refused| refused.moment),
                self.motions.refused.is_some_and(|refused| refused.back),
            ),
        };
        let Some(moment) = moment else {
            return false;
        };
        self.step(hand, now);
        let over = (moment.duration, moment.curve);
        self.scale = self
            .scale
            .on_to(self.motions.scale * moment.scale, over, now);
        self.opacity = self
            .opacity
            .on_to(self.motions.opacity * moment.opacity, over, now);
        if back {
            let home = [self.picked_at.x, self.picked_at.y];
            let glide = |index: usize| {
                let held = self.at.get(index).copied().unwrap_or_default();
                let to = home.get(index).copied().unwrap_or_default();
                Glide::new(held.value, to, held.velocity, over, now)
            };
            self.home = Some([glide(0), glide(1)]);
        }
        self.began = now;
        self.until = now + self.scale.animation.duration();
        self.ended = Some(end);
        self.moving = true;
        true
    }

    /// Step to `now`, the hand at `hand`.
    pub(crate) fn step(&mut self, hand: Point<f64, Logical>, now: Duration) {
        let dt = now.saturating_sub(self.last).as_secs_f64();
        self.last = now;
        let hand = [hand.x, hand.y];
        let (since, before) = self.measured;
        let apart = now.saturating_sub(since);
        let measures = apart >= APART;
        if measures {
            self.measured = (now, hand);
        }
        let mut moving = !self.scale.done(now) || !self.opacity.done(now);
        for (index, ((at, hand), before)) in self.at.iter_mut().zip(hand).zip(before).enumerate() {
            let home = self.home.as_ref().and_then(|home| home.get(index));
            if let Some(home) = home {
                *at = Sprung {
                    value: home.at(now),
                    velocity: home.speed(now),
                };
                moving |= !home.done(now);
            } else if let Some(follow) = self.motions.follow {
                *at = at.toward(hand, follow.stiffness, follow.damping, dt);
                moving |= !at.rested(hand, THERE);
            } else {
                if measures {
                    at.velocity = (hand - before) / apart.as_secs_f64();
                }
                at.value = hand;
                // It asks for the frame that finds it standing still, which
                // its lean goes back to level from.
                moving |= (self.motions.tilt.is_some() || self.watched) && at.velocity != 0.0;
            }
        }
        if let Some(tilt) = self.motions.tilt {
            let share = |speed: f64| (speed / tilt.speed).clamp(-1.0, 1.0);
            let [x, y] = self.at.map(|at| share(at.velocity));
            let targets = [-y * tilt.turn, x * tilt.turn, x * tilt.lean];
            for (lean, target) in self.lean.iter_mut().zip(targets) {
                *lean = lean.toward(target, tilt.stiffness, tilt.damping, dt);
                moving |= !lean.rested(target, LEVEL) || target != 0.0;
            }
        }
        // What plays at the end is over with it, whatever still swings.
        self.moving = if self.ended.is_some() {
            !self.over(now)
        } else {
            moving
        };
    }

    /// Whether the next frame differs with nothing else happening: what keeps
    /// the desktop drawing, and lets it sleep again
    /// (`tests::once_it_has_settled_no_frame_is_asked_for`).
    pub(crate) fn moving(&self) -> bool {
        self.moving
    }

    /// Whether the end has played out, and nothing of it is drawn any more.
    pub(crate) fn over(&self, now: Duration) -> bool {
        self.ended.is_some()
            && self.scale.done(now)
            && self.opacity.done(now)
            && self
                .home
                .is_none_or(|home| home.iter().all(|glide| glide.done(now)))
    }

    /// How far what plays now has got, 0 to 1: the pick-up, and then the end.
    pub(crate) fn progress(&self, now: Duration) -> f64 {
        let whole = self.until.saturating_sub(self.began).as_secs_f64();
        if whole <= 0.0 {
            return 1.0;
        }
        (now.saturating_sub(self.began).as_secs_f64() / whole).clamp(0.0, 1.0)
    }

    /// How fast what is carried goes, in logical pixels a second.
    pub(crate) fn velocity(&self) -> Point<f64, Logical> {
        let [x, y] = self.at.map(|at| at.velocity);
        (x, y).into()
    }

    /// How it is drawn, the hand at `hand`.
    pub(crate) fn pose(&self, hand: Point<f64, Logical>) -> Pose {
        if self.still() {
            return Pose {
                scale: self.motions.scale,
                opacity: self.motions.opacity,
                ..Pose::plain(hand)
            };
        }
        let [x, y] = self.at.map(|at| at.value);
        Pose {
            at: (x, y).into(),
            scale: self.scale.at(self.last).max(0.0),
            opacity: self.opacity.at(self.last).clamp(0.0, 1.0),
            matrix: self.matrix(),
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "a matrix is f32, and these are degrees and a distance"
    )]
    fn matrix(&self) -> Mat4 {
        let Some(tilt) = self.motions.tilt else {
            return Mat4::IDENTITY;
        };
        let [x, y, z] = self.lean.map(|lean| lean.value.to_radians() as f32);
        if x == 0.0 && y == 0.0 && z == 0.0 {
            return Mat4::IDENTITY;
        }
        Mat4::rotate_x(x)
            .then(Mat4::rotate_y(y))
            .then(Mat4::rotate_z(z))
            .then(Mat4::perspective(tilt.perspective as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn at(x: f64, y: f64) -> Point<f64, Logical> {
        (x, y).into()
    }

    #[test]
    fn a_drag_first_drawn_late_still_comes_in_whole() {
        let motions = Motions {
            pick_up: Some(moment(0.5, 0.0, 100)),
            follow: Some(Follow {
                stiffness: 400.0,
                damping: 40.0,
            }),
            refused: Some(Refused {
                moment: moment(1.0, 0.0, 100),
                back: true,
            }),
            ..Motions::default()
        };
        let mut motion = Motion::new(motions, at(10.0, 10.0), Duration::ZERO);
        motion.step(at(40.0, 10.0), 30 * MS);
        motion.show(at(40.0, 10.0), 30 * MS);
        motion.step(at(40.0, 10.0), 30 * MS);
        let pose = motion.pose(at(40.0, 10.0));
        assert_eq!((pose.at.x, pose.scale, pose.opacity), (40.0, 0.5, 0.0));
        assert!(motion.end(End::Refused, at(40.0, 10.0), 200 * MS));
        motion.step(at(40.0, 10.0), 299 * MS);
        assert!(
            motion.pose(at(40.0, 10.0)).at.x < 11.0,
            "home is where it was picked up"
        );
    }

    fn moment(scale: f64, opacity: f64, ms: u64) -> Moment {
        Moment {
            scale,
            opacity,
            duration: Duration::from_millis(ms),
            curve: Curve::OutCubic,
        }
    }

    const SPRING: Follow = Follow {
        stiffness: 420.0,
        damping: 38.0,
    };

    const TILT: Tilt = Tilt {
        turn: 20.0,
        lean: 6.0,
        speed: 1000.0,
        perspective: 800.0,
        stiffness: 180.0,
        damping: 26.0,
    };

    /// **Nothing configured is nothing moved**: the pose is the hand's place
    /// at every step, whatever the clock did, and no frame is asked for.
    #[test]
    fn with_nothing_configured_the_icon_is_exactly_at_the_hand() {
        let mut motion = Motion::new(Motions::default(), at(10.0, 10.0), Duration::ZERO);
        for step in 1..50_u32 {
            let hand = at(10.0 + 37.3 * f64::from(step), 10.0);
            motion.step(hand, MS * step * 4);
            assert_eq!(motion.pose(hand), Pose::plain(hand), "step {step}");
            assert!(!motion.moving(), "step {step} asked for a frame");
        }
        assert!(
            !motion.end(End::Refused, at(0.0, 0.0), MS * 400),
            "with no motion for the end, it is gone at once"
        );
    }

    #[test]
    fn each_anchor_puts_its_own_point_on_the_hand() {
        let bounds = Rectangle::new((2, 3).into(), (40, 20).into());
        let corner = |anchor: Anchor| {
            let at = anchor.to_corner(bounds, (-12, -8).into());
            (at.x, at.y)
        };
        assert_eq!(corner(Anchor::Client), (-10.0, -5.0));
        assert_eq!(corner(Anchor::Pointer), (0.0, 0.0));
        assert_eq!(corner(Anchor::Centre), (-20.0, -10.0));
        assert_eq!(corner(Anchor::At(1.0, 0.25)), (-40.0, -5.0));
    }

    /// Stepped at 60, at 260 and in one long frame, a spring pulling to a
    /// standing hand is at the same place.
    #[test]
    fn following_is_the_same_at_any_frame_rate() {
        for (stiffness, damping) in [(420.0, 38.0), (400.0, 40.0), (300.0, 60.0)] {
            let end = |steps: u32| {
                let dt = 0.12 / f64::from(steps);
                let mut held = Sprung {
                    value: 0.0,
                    velocity: 900.0,
                };
                for _ in 0..steps {
                    held = held.toward(500.0, stiffness, damping, dt);
                }
                held
            };
            let (one, slow, fast) = (end(1), end(7), end(31));
            for other in [slow, fast] {
                assert!(
                    (one.value - other.value).abs() < 1e-6
                        && (one.velocity - other.velocity).abs() < 1e-4,
                    "{stiffness}/{damping}: {one:?} and {other:?}"
                );
            }
        }
    }

    /// It follows behind a moving hand, and is at it once the hand stands.
    #[test]
    fn once_it_has_settled_no_frame_is_asked_for() {
        let motions = Motions {
            follow: Some(SPRING),
            tilt: Some(TILT),
            ..Motions::default()
        };
        let mut motion = Motion::new(motions, at(0.0, 0.0), Duration::ZERO);
        let mut now = Duration::ZERO;
        for step in 1..=30_u32 {
            now += MS * 4;
            motion.step(at(10.0 * f64::from(step), 0.0), now);
        }
        let pose = motion.pose(at(300.0, 0.0));
        assert!(
            pose.at.x > 0.0 && pose.at.x < 300.0,
            "behind the hand: {pose:?}"
        );
        assert!(motion.moving() && !pose.flat(), "and leaning: {pose:?}");
        let mut frames = 0;
        while motion.moving() {
            now += MS * 4;
            motion.step(at(300.0, 0.0), now);
            frames += 1;
            assert!(frames < 1000, "never settled: {motion:?}");
        }
        assert_eq!(
            motion.pose(at(300.0, 0.0)),
            Pose::plain(at(300.0, 0.0)),
            "settled, it is flat and exactly at the hand"
        );
    }

    /// With no spring it is under the hand at every step, and leans with the
    /// hand's own speed and back.
    #[test]
    fn a_tilt_leans_with_the_speed_and_comes_back_level() {
        let motions = Motions {
            tilt: Some(TILT),
            ..Motions::default()
        };
        let mut motion = Motion::new(motions, at(0.0, 0.0), Duration::ZERO);
        let mut now = Duration::ZERO;
        for step in 1..=250_u32 {
            now += MS * 4;
            let hand = at(8.0 * f64::from(step), 0.0);
            motion.step(hand, now);
            assert_eq!(motion.pose(hand).at, hand);
        }
        let [x, y, z] = motion.lean.map(|lean| lean.value);
        assert!(
            x.abs() < 1e-9 && (y - 20.0).abs() < 0.2 && (z - 6.0).abs() < 0.1,
            "at 2000 px/s, past `speed`, it leans all the way: {x} {y} {z}"
        );
        while motion.moving() {
            now += MS * 4;
            motion.step(at(2000.0, 0.0), now);
            assert!(now < Duration::from_secs(5), "never level");
        }
        assert!(motion.pose(at(2000.0, 0.0)).flat());
    }

    #[test]
    fn a_pick_up_comes_from_its_size_and_opacity() {
        let motions = Motions {
            scale: 2.0,
            opacity: 0.8,
            pick_up: Some(moment(0.5, 0.0, 100)),
            ..Motions::default()
        };
        let mut motion = Motion::new(motions, at(0.0, 0.0), Duration::ZERO);
        let first = motion.pose(at(0.0, 0.0));
        assert_eq!((first.scale, first.opacity), (1.0, 0.0));
        assert!(motion.moving());
        motion.step(at(0.0, 0.0), MS * 50);
        assert!((motion.progress(MS * 50) - 0.5).abs() < 1e-9);
        motion.step(at(0.0, 0.0), MS * 100);
        let last = motion.pose(at(0.0, 0.0));
        assert!((last.scale - 2.0).abs() < 1e-9 && (last.opacity - 0.8).abs() < 1e-9);
        assert!(!motion.moving());
    }

    /// Ended half way through its pick-up, it goes on from the size it had,
    /// and at the speed it had: no frame jumps.
    #[test]
    fn a_drop_half_way_through_the_pick_up_carries_on_from_there() {
        let motions = Motions {
            pick_up: Some(moment(0.0, 0.0, 200)),
            drop: Some(moment(0.5, 0.0, 200)),
            ..Motions::default()
        };
        let hand = at(0.0, 0.0);
        let mut motion = Motion::new(motions, hand, Duration::ZERO);
        motion.step(hand, MS * 49);
        let before = motion.pose(hand).scale;
        motion.step(hand, MS * 50);
        let at_end = motion.pose(hand).scale;
        assert!(motion.end(End::Dropped, hand, MS * 50));
        assert!((motion.pose(hand).scale - at_end).abs() < 1e-9);
        motion.step(hand, MS * 51);
        let after = motion.pose(hand).scale;
        let (had, has) = (at_end - before, after - at_end);
        assert!(
            had > 0.0 && (had - has).abs() < had * 0.2,
            "it grew {had} in the last millisecond and {has} in the next"
        );
        motion.step(hand, MS * 250);
        assert!(motion.over(MS * 250) && !motion.moving());
    }

    #[test]
    fn a_refused_drag_flies_back_to_where_it_was_picked_up() {
        let motions = Motions {
            refused: Some(Refused {
                moment: moment(1.0, 0.0, 300),
                back: true,
            }),
            ..Motions::default()
        };
        let (home, away) = (at(100.0, 100.0), at(700.0, 400.0));
        let mut motion = Motion::new(motions, home, Duration::ZERO);
        motion.step(away, MS * 500);
        assert!(motion.end(End::Refused, away, MS * 504));
        assert_eq!(motion.pose(away).at, away, "it sets off from where it was");
        motion.step(away, MS * 600);
        let on_its_way = motion.pose(away).at;
        assert!(on_its_way.x < 700.0 && on_its_way.x > 100.0);
        assert!(motion.moving() && !motion.over(MS * 600));
        motion.step(away, MS * 804);
        let back = motion.pose(away).at;
        assert!((back.x - 100.0).abs() < 1e-6 && (back.y - 100.0).abs() < 1e-6);
        assert!(motion.over(MS * 804) && !motion.moving());
    }
    /// Dragged fast, held still with no frame drawn, and then let go: the
    /// speed it had a second ago is gone. Let go a few microseconds after a
    /// frame, a pixel further on, is no throw either.
    #[test]
    fn a_drop_after_the_hand_stood_still_is_not_thrown() {
        let motions = Motions {
            refused: Some(Refused {
                moment: moment(1.0, 0.0, 300),
                back: true,
            }),
            ..Motions::default()
        };
        let hand = at(400.0, 0.0);
        let mut motion = Motion::new(motions, at(0.0, 0.0), Duration::ZERO);
        motion.step(at(390.0, 0.0), MS * 40);
        motion.step(hand, MS * 44);
        assert!(motion.velocity().x > 2000.0);
        let mut held = motion;
        assert!(held.end(End::Refused, hand, MS * 1044));
        assert!(held.velocity().x.abs() < 1e-9, "{:?}", held.velocity());

        let soon = MS * 44 + Duration::from_micros(20);
        assert!(motion.end(End::Refused, at(401.0, 0.0), soon));
        assert!(motion.velocity().x < 3000.0, "{:?}", motion.velocity());
    }

    /// A scene that reads the speed hears it stop, with one frame more and
    /// then none; nobody reading it, no frame is asked for.
    #[test]
    fn a_watched_hand_is_heard_to_stop() {
        for watched in [false, true] {
            let mut motion = Motion::new(Motions::default(), at(0.0, 0.0), Duration::ZERO);
            motion.watch(watched);
            motion.step(at(40.0, 0.0), MS * 4);
            assert_eq!(motion.moving(), watched);
            motion.step(at(40.0, 0.0), MS * 8);
            assert!(!motion.moving() && motion.velocity().x == 0.0);
        }
    }
}
