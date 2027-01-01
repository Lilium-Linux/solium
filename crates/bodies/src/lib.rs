//! Solium's bodies: rectangles with weight.
//!
//! A [`World`] holds boxes that fall, slide, swing on springs, push each
//! other and come to rest. The compositor gives one to a window, so a window
//! manager says once how heavy it is and what pulls it, and every frame of
//! what follows is the compositor's, at the monitor's own rate.
//!
//! **In steps of its own.** Time goes by [`STEP`]s whatever the monitor's
//! rate is, and what is drawn is between the last two, so the same things
//! done at the same moments come out the same on a 60 Hz monitor and on a
//! 260 Hz one (`tests::sixty_frames_and_two_hundred_and_sixty_end_alike`).
//! Whatever changes the world is done at a moment: [`World::advance`] to it
//! first.
//!
//! **Nothing is made of nothing.** Springs are solved for where they will
//! be and not for where they were, a collision never gives back more than it
//! took, and putting two boxes apart moves them without speeding them up
//! (`tests::what_collides_never_gains_speed_from_it`).
//!
//! **Nothing goes through.** A step is cut into as many as it takes for no
//! box to cross more than a part of the thinnest one in it
//! (`tests::nothing_goes_through_however_fast`), and each corner is held
//! inside the walls by itself.
//!
//! **Still is asleep.** Once every body has been still for
//! [`Space::sleep_after`] the world stops: [`World::advance`] then returns at
//! once, and the desktop sleeps. A hand that holds one still is still too
//! (`tests::a_hand_that_holds_still_lets_the_world_sleep`), and what falls is
//! not, however slowly (`tests::what_falls_slowly_does_not_stop_in_the_air`).
//!
//! Lengths are logical pixels, speeds pixels a second, angles radians,
//! clockwise, and a mass of 1 is what a motion's spring has, so the same
//! stiffness and damping feel the same in both.

#![cfg_attr(test, allow(clippy::expect_used, clippy::panic, clippy::unwrap_used))]

mod solve;
mod touch;
mod vector;

use std::time::Duration;

use vector::Turn;
pub use vector::Vector;

/// How much time each step is: 500 of them a second.
pub const STEP: Duration = Duration::from_millis(2);
/// The same in seconds.
const STEP_S: f64 = 0.002;
/// The most steps one advance makes up for: after a stop longer than that,
/// a monitor that was off or a machine that slept, the time is let go of.
const MOST_STEPS: u64 = 125;
/// The most parts one step is cut into, for a body that is fast and thin.
const MOST_PARTS: u32 = 64;
/// No speed, and no spin, is past this whatever is asked: what the parts
/// above can follow.
const FASTEST: f64 = 60_000.0;
const FASTEST_SPIN: f64 = 60.0;
/// Slower than this, a body that is still goes on being still.
const STILL: f64 = 4.0;
/// How many steps the last fraction of a pixel is let go of over.
const SETTLING: f64 = 50.0;
/// The most a body at rest is from upright and is stood up, radians.
const NEARLY_UPRIGHT: f64 = 0.012;
/// Two bodies that come apart for less than this many steps have not parted.
const PARTED: u64 = 50;
/// How quickly the speed of a hand is followed, in seconds: shorter is
/// nearer to what the mouse reported, one jump at a time.
const HAND: f64 = 0.02;

/// A rectangle by its edges.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Area {
    fn holds(&self, at: Vector) -> bool {
        (self.left..=self.right).contains(&at.x) && (self.top..=self.bottom).contains(&at.y)
    }
}

/// A side of the walls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

/// What bodies are in: the same for all of a world's.
#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    /// What everything falls by, pixels a second each second.
    pub gravity: Vector,
    /// The room they are kept in.
    pub walls: Option<Area>,
    /// Which of its sides are there: top, right, bottom and left.
    pub sides: [bool; 4],
    /// Boxes that never move.
    pub blocks: Vec<Area>,
    /// The slowest meeting that is told.
    pub tell_hits_from: f64,
    /// How long everything is still before the world sleeps.
    pub sleep_after: Duration,
}

impl Default for Space {
    fn default() -> Self {
        Self {
            gravity: Vector::ZERO,
            walls: None,
            sides: [true; 4],
            blocks: Vec::new(),
            tell_hits_from: 60.0,
            sleep_after: Duration::from_millis(250),
        }
    }
}

/// What a spring's far end is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    Point(Vector),
    /// Wherever the pointer is.
    Pointer,
    /// A place on another body, from its middle.
    Body(u64, Vector),
}

/// A spring from a place on a body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tether {
    /// Where it is fastened, from the body's middle.
    pub from: Vector,
    pub to: End,
    pub stiffness: f64,
    pub damping: f64,
    /// How long it is when it pulls at nothing.
    pub length: f64,
}

/// What turns a body back to an angle: as a turn of its own, whatever its
/// weight and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Upright {
    pub angle: f64,
    pub stiffness: f64,
    pub damping: f64,
}

/// What a body is made of, and what acts on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Stuff {
    pub mass: f64,
    /// Never moved by anything but a hand: others meet it as they do a wall.
    pub fixed: bool,
    /// How hard its edges are to slide along.
    pub friction: f64,
    /// How much of the speed of a meeting is given back, from 0 to 1.
    pub restitution: f64,
    /// How much of its speed it loses, a second.
    pub drag: f64,
    pub spin_drag: f64,
    /// How much it slows whatever its speed, pixels a second each second: as
    /// a thing lying on a table does, and comes to a stop.
    pub brake: f64,
    /// Whether it turns at all.
    pub turns: bool,
    /// Whether it meets the others. The walls it always does.
    pub collides: bool,
    pub upright: Option<Upright>,
    pub tethers: Vec<Tether>,
    pub max_speed: f64,
    pub max_spin: f64,
    /// How far from upright it may turn.
    pub max_angle: Option<f64>,
    /// Told when its middle leaves this, and when it comes back.
    pub area: Option<Area>,
    /// Held by a spring while a hand has it, and not exactly under it.
    pub grip: Option<(f64, f64)>,
}

impl Default for Stuff {
    fn default() -> Self {
        Self {
            mass: 1.0,
            fixed: false,
            friction: 0.4,
            restitution: 0.0,
            drag: 0.0,
            spin_drag: 0.0,
            brake: 0.0,
            turns: false,
            collides: true,
            upright: None,
            tethers: Vec::new(),
            max_speed: FASTEST,
            max_spin: FASTEST_SPIN,
            max_angle: None,
            area: None,
            grip: None,
        }
    }
}

/// Where a body is and how it moves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    /// Its middle.
    pub at: Vector,
    pub angle: f64,
    pub speed: Vector,
    pub spin: f64,
    /// It has come to rest.
    pub resting: bool,
}

/// What a body met.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum With {
    Body(u64),
    Wall(Side),
    /// One of the world's blocks, by its place in the list.
    Block(usize),
}

/// What happened in a world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Told {
    /// It met something, at this speed, here. Once for as long as they stay
    /// together.
    Hit {
        body: u64,
        with: With,
        speed: f64,
        at: Vector,
    },
    /// It came to rest.
    Rest(u64),
    /// Its middle left its area.
    Left(u64),
    /// And came back.
    Back(u64),
}

/// A hand on a body.
#[derive(Clone, Copy, Debug)]
struct Hold {
    /// Where on it, from its middle, as it lies upright.
    on: Vector,
    /// Where the hand is, and where it was a step ago.
    at: Vector,
    was: Vector,
    speed: Vector,
}

#[derive(Clone, Debug)]
struct Body {
    id: u64,
    stuff: Stuff,
    half: Vector,
    at: Vector,
    angle: f64,
    speed: Vector,
    spin: f64,
    /// Where it was a step ago.
    was: (Vector, f64),
    hold: Option<Hold>,
    /// Somewhere else for now: neither moved nor met.
    parked: bool,
    /// How many steps it has been still.
    still: u32,
    resting: bool,
    /// How much of the fraction of a pixel it rests at is let go of.
    settled: f64,
    /// Outside its area.
    out: bool,
    /// What gravity added to its speed in this part of a step.
    fell: Vector,
    /// Whether it bears on something, so it did not fall freely.
    borne: bool,
}

impl Body {
    /// Moved by what it meets.
    fn free(&self) -> bool {
        !self.stuff.fixed && !self.parked && (self.hold.is_none() || self.stuff.grip.is_some())
    }

    fn lightness(&self) -> f64 {
        if self.free() {
            1.0 / self.stuff.mass
        } else {
            0.0
        }
    }

    /// How hard it is to turn, for each of its mass.
    fn breadth(&self) -> f64 {
        (self.half.x * self.half.x + self.half.y * self.half.y) / 3.0
    }

    fn ease(&self) -> f64 {
        if self.free() && self.stuff.turns {
            1.0 / (self.stuff.mass * self.breadth())
        } else {
            0.0
        }
    }

    fn shape(&self) -> touch::Shape {
        touch::Shape {
            at: self.at,
            half: self.half,
            turn: Turn::by(self.angle),
        }
    }

    /// Be drawn at `at` and `angle` now, `part` of the way through a step,
    /// and go on from there at the speed it has: a step behind and a step
    /// ahead, so what is drawn goes on without a stop.
    fn stand(&mut self, at: Vector, angle: f64, part: f64) {
        self.was = (
            at - self.speed * (STEP_S * part),
            angle - self.spin * STEP_S * part,
        );
        self.at = self.was.0 + self.speed * STEP_S;
        self.angle = self.was.1 + self.spin * STEP_S;
        self.settled = 0.0;
    }

    fn stirred(&mut self) {
        self.still = 0;
        self.resting = false;
    }
}

/// Two things that have met, and when they last did.
#[derive(Clone, Copy, Debug)]
struct Met {
    a: u64,
    with: With,
    last: u64,
}

/// Bodies, and what they are in.
#[derive(Debug, Default)]
pub struct World {
    space: Space,
    bodies: Vec<Body>,
    /// Where the pointer is, and its speed as it is followed.
    pointer: Vector,
    pointer_was: Vector,
    pointer_speed: Vector,
    /// When the steps are counted from, and how many there have been since.
    since: Duration,
    done: u64,
    /// How far into the next step what is drawn is.
    part: f64,
    awake: bool,
    steps: u64,
    meetings: Vec<solve::Meeting>,
    met: Vec<Met>,
    told: Vec<Told>,
}

impl World {
    #[must_use]
    pub fn new(space: Space) -> Self {
        Self {
            space,
            ..Self::default()
        }
    }

    #[must_use]
    pub const fn space(&self) -> &Space {
        &self.space
    }

    #[must_use]
    pub const fn is_awake(&self) -> bool {
        self.awake
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    /// The bodies, in the order they were put in.
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.bodies.iter().map(|body| body.id)
    }

    fn find(&self, id: u64) -> Option<&Body> {
        self.bodies.iter().find(|body| body.id == id)
    }

    /// The body, woken at `now`: whatever is done to one may move the rest.
    fn woken(&mut self, id: u64, now: Duration) -> Option<&mut Body> {
        let index = self.bodies.iter().position(|body| body.id == id)?;
        self.wake(now);
        let body = self.bodies.get_mut(index)?;
        body.stirred();
        Some(body)
    }

    /// Count the steps from `now`, if they are not being counted already.
    fn wake(&mut self, now: Duration) {
        if !self.awake {
            self.awake = true;
            self.since = now;
            self.done = 0;
            self.part = 0.0;
            for body in &mut self.bodies {
                body.was = (body.at, body.angle);
            }
        }
    }

    /// What the bodies are in, from now on.
    pub fn set_space(&mut self, space: Space, now: Duration) {
        if self.space != space {
            self.space = space;
            self.wake(now);
            self.bodies.iter_mut().for_each(Body::stirred);
        }
    }

    /// Put a body of this size in, moving as `start` says, or say anew what
    /// one that is in is made of: then it goes on from where it is, at the
    /// speed it has.
    pub fn put(&mut self, id: u64, size: Vector, stuff: Stuff, start: State, now: Duration) {
        let half = Vector::new((size.x / 2.0).max(0.5), (size.y / 2.0).max(0.5));
        if let Some(body) = self.find(id) {
            if body.stuff != stuff || body.half != half {
                let inside = stuff.area.is_none_or(|area| area.holds(body.at));
                if let Some(body) = self.woken(id, now) {
                    if !stuff.turns {
                        body.spin = 0.0;
                    }
                    body.stuff = stuff;
                    body.half = half;
                    body.out = body.out && !inside;
                }
            }
            return;
        }
        self.wake(now);
        let out = stuff.area.is_some_and(|area| !area.holds(start.at));
        let mut body = Body {
            id,
            half,
            at: start.at,
            angle: start.angle,
            speed: start.speed,
            spin: if stuff.turns { start.spin } else { 0.0 },
            was: (start.at, start.angle),
            stuff,
            hold: None,
            parked: false,
            still: 0,
            resting: false,
            settled: 0.0,
            out,
            fell: Vector::ZERO,
            borne: false,
        };
        body.stand(start.at, start.angle, self.part);
        self.bodies.push(body);
    }

    /// Take a body out, and say how it was moving.
    pub fn take(&mut self, id: u64, now: Duration) -> Option<State> {
        let state = self.state(id)?;
        self.bodies.retain(|body| body.id != id);
        self.met
            .retain(|met| met.a != id && met.with != With::Body(id));
        self.meetings.clear();
        self.wake(now);
        // What lay on it, or was tied to it, is not at rest any more.
        self.bodies.iter_mut().for_each(Body::stirred);
        Some(state)
    }

    /// Where a body is drawn now, and how it moves.
    #[must_use]
    pub fn state(&self, id: u64) -> Option<State> {
        let body = self.find(id)?;
        let part = if self.awake { self.part } else { 1.0 };
        let (was, turned) = body.was;
        let mut angle = turned + (body.angle - turned) * part;
        let mut at = was + (body.at - was) * part;
        // Under a hand it is where the hand is now and not where it was at
        // the last step.
        if let Some(hold) = body.hold.filter(|_| body.stuff.grip.is_none()) {
            at = hold.at - Turn::by(angle).of(hold.on);
        }
        if body.settled > 0.0 {
            // Eased, so letting the fraction go has no start and no end.
            let gone = body.settled * body.settled * (3.0 - 2.0 * body.settled);
            let turn = std::f64::consts::TAU;
            let upright = (angle / turn).round() * turn;
            if (angle - upright).abs() < NEARLY_UPRIGHT {
                angle += (upright - angle) * gone;
            }
            let corner = at - body.half;
            at += (Vector::new(corner.x.round(), corner.y.round()) - corner) * gone;
        }
        Some(State {
            at,
            angle,
            speed: body.hold.map_or(body.speed, |hold| {
                if body.stuff.grip.is_some() {
                    body.speed
                } else {
                    hold.speed
                }
            }),
            spin: body.spin,
            resting: body.resting,
        })
    }

    /// A body's size changed, about its middle.
    pub fn resize(&mut self, id: u64, size: Vector, now: Duration) {
        let half = Vector::new((size.x / 2.0).max(0.5), (size.y / 2.0).max(0.5));
        if self.find(id).is_some_and(|body| body.half != half)
            && let Some(body) = self.woken(id, now)
        {
            body.half = half;
        }
    }

    /// A body was put somewhere else by another hand: it goes on from there,
    /// at the speed it has.
    pub fn move_to(&mut self, id: u64, at: Vector, now: Duration) {
        let Some(angle) = self.state(id).map(|state| state.angle) else {
            return;
        };
        self.wake(now);
        let part = self.part;
        if let Some(body) = self.woken(id, now) {
            body.stand(at, angle, part);
        }
    }

    /// Add to a body's speed and to its spin.
    pub fn push(&mut self, id: u64, speed: Vector, spin: f64, now: Duration) {
        if let Some(body) = self.woken(id, now) {
            body.speed += speed;
            if body.stuff.turns {
                body.spin += spin;
            }
        }
    }

    /// Leave a body out for now, neither moved nor met, or have it back.
    pub fn park(&mut self, id: u64, parked: bool, now: Duration) {
        if self.find(id).is_some_and(|body| body.parked != parked)
            && let Some(body) = self.woken(id, now)
        {
            body.parked = parked;
            if parked {
                body.speed = Vector::ZERO;
                body.spin = 0.0;
                body.hold = None;
            }
        }
    }

    /// A hand takes a body at a point of the screen.
    pub fn hold(&mut self, id: u64, hand: Vector, now: Duration) {
        let Some(drawn) = self.state(id) else {
            return;
        };
        if let Some(body) = self.woken(id, now) {
            // From what is drawn, so nothing moves under the hand.
            (body.at, body.angle) = (drawn.at, drawn.angle);
            body.was = (drawn.at, drawn.angle);
            body.settled = 0.0;
            body.hold = Some(Hold {
                on: Turn::by(drawn.angle).back(hand - drawn.at),
                at: hand,
                was: hand,
                speed: Vector::ZERO,
            });
        }
    }

    /// The hand holding a body is here now: where it was, it stirs nothing.
    pub fn hold_to(&mut self, id: u64, hand: Vector, now: Duration) {
        let moved = |hold: Hold| hold.at != hand;
        if self
            .find(id)
            .is_some_and(|body| body.hold.is_some_and(moved))
            && let Some(hold) = self.woken(id, now).and_then(|body| body.hold.as_mut())
        {
            hold.at = hand;
        }
    }

    /// Where the hand holding a body is, if one is.
    #[must_use]
    pub fn hand(&self, id: u64) -> Option<Vector> {
        self.find(id)?.hold.map(|hold| hold.at)
    }

    /// The hand lets go, moving at `speed`: the body has it, where it was
    /// held, and goes on turning as it was. One held by a spring goes on as
    /// that had it moving.
    pub fn let_go(&mut self, id: u64, speed: Vector, now: Duration) {
        let (drawn, part) = (self.state(id), self.part);
        if let Some(body) = self.woken(id, now)
            && let Some(hold) = body.hold.take()
            && let Some(drawn) = drawn
            && body.stuff.grip.is_none()
        {
            // Its middle swings about the hand.
            body.speed = speed + Turn::by(drawn.angle).of(-hold.on).turning(body.spin);
            body.stand(drawn.at, drawn.angle, part);
        }
    }

    /// Where the pointer is now: only springs tied to it mind.
    pub fn set_pointer(&mut self, at: Vector, now: Duration) {
        if self.pointer == at {
            return;
        }
        let tied = self.bodies.iter().any(|body| {
            body.stuff
                .tethers
                .iter()
                .any(|tether| tether.to == End::Pointer)
        });
        if !tied || !self.awake {
            // Not followed while nothing was tied to it: it starts here.
            self.pointer_was = at;
            self.pointer_speed = Vector::ZERO;
        }
        self.pointer = at;
        if tied {
            self.wake(now);
        }
    }

    /// What happened since this was last asked.
    pub fn take_told(&mut self) -> Vec<Told> {
        std::mem::take(&mut self.told)
    }

    /// Go on to `now`: whether anything may have moved.
    pub fn advance(&mut self, now: Duration) -> bool {
        if !self.awake {
            return false;
        }
        let gone = now.saturating_sub(self.since);
        let due = u64::try_from(gone.as_nanos() / STEP.as_nanos()).unwrap_or(u64::MAX);
        if due.saturating_sub(self.done) > MOST_STEPS {
            let lost = due - self.done - MOST_STEPS;
            self.since += Duration::from_nanos(lost.saturating_mul(STEP.as_nanos() as u64));
            return self.advance(now);
        }
        while self.done < due {
            self.step();
            self.done += 1;
            if self.sleeps() {
                self.awake = false;
                self.part = 1.0;
                return true;
            }
        }
        let whole = STEP.as_nanos() * u128::from(self.done);
        #[expect(clippy::cast_precision_loss, reason = "less than a step's nanoseconds")]
        let over = gone.as_nanos().saturating_sub(whole) as f64;
        self.part = (over / 1e9 / STEP_S).clamp(0.0, 1.0);
        true
    }

    /// Whether everything has been still for long enough, and has let go of
    /// its fraction of a pixel, which one in a hand keeps.
    fn sleeps(&self) -> bool {
        self.bodies
            .iter()
            .all(|body| {
                body.parked
                    || (body.resting && body.settled >= 1.0)
                    || (body.hold.is_some() && body.still >= self.stillness())
            })
    }

    /// How many steps in a row a body is still before it is at rest.
    fn stillness(&self) -> u32 {
        u32::try_from(self.space.sleep_after.as_nanos() / STEP.as_nanos())
            .unwrap_or(u32::MAX)
            .max(1)
    }

    fn step(&mut self) {
        self.steps += 1;
        let follow = STEP_S / HAND;
        let moved = (self.pointer - self.pointer_was) * (1.0 / STEP_S);
        self.pointer_speed += (moved - self.pointer_speed) * follow;
        self.pointer_was = self.pointer;
        for body in &mut self.bodies {
            body.was = (body.at, body.angle);
        }
        let parts = self.parts();
        let time = STEP_S / f64::from(parts);
        for part in 0..parts {
            self.solve(time, part, parts);
        }
        for body in &mut self.bodies {
            if let Some(hold) = &mut body.hold {
                hold.was = hold.at;
            }
        }
        self.settle();
    }

    /// How many parts this step is cut into, so nothing crosses more than a
    /// third of the thinnest body at once.
    fn parts(&self) -> u32 {
        let mut fastest: f64 = 0.0;
        let mut thinnest = f64::INFINITY;
        for body in self.bodies.iter().filter(|body| !body.parked) {
            let speed = body.speed.length() + body.spin.abs() * body.half.length();
            // The whole way a hand has gone since the last step is this one's:
            // `tests::a_body_in_a_fast_hand_goes_through_nothing`.
            let hand = body
                .hold
                .map_or(0.0, |hold| (hold.at - hold.was).length() / STEP_S);
            fastest = fastest.max(speed.min(FASTEST)).max(hand);
            if body.stuff.collides {
                thinnest = thinnest.min(body.half.x.min(body.half.y));
            }
        }
        // Two may be coming at each other.
        let crossed = 2.0 * fastest * STEP_S;
        let room = (thinnest * 2.0 / 3.0).max(1.0);
        if !crossed.is_finite() || crossed <= room {
            return 1;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "more than 1 and held to the most parts"
        )]
        let parts = (crossed / room).ceil().min(f64::from(MOST_PARTS)) as u32;
        parts.max(1)
    }

    /// Who has come to rest, and who has left where it was to be.
    fn settle(&mut self) {
        let after = self.stillness();
        for body in self.bodies.iter_mut().filter(|body| !body.parked) {
            let moved = (body.at - body.was.0).length() / STEP_S;
            let turned = (body.angle - body.was.1).abs() * body.half.length() / STEP_S;
            // At the top of a throw, or just let go of: slow, and on its way.
            let falls = body.fell != Vector::ZERO
                && !body.borne
                && body.hold.is_none()
                && body.stuff.tethers.is_empty();
            if moved < STILL && turned < STILL && !falls {
                body.still = body.still.saturating_add(1);
            } else {
                body.stirred();
            }
            // A third of the way to sleep it begins to let its fraction of a
            // pixel go, and has it back as slowly when it is stirred.
            let held = body.hold.is_some();
            let to = if !held && body.still.saturating_mul(3) > after {
                1.0
            } else {
                -1.0
            };
            body.settled = (body.settled + to / SETTLING).clamp(0.0, 1.0);
            if body.still >= after && !body.resting && !held {
                body.resting = true;
                body.speed = Vector::ZERO;
                body.spin = 0.0;
                self.told.push(Told::Rest(body.id));
            }
            if let Some(area) = body.stuff.area
                && area.holds(body.at) == body.out
            {
                body.out = !body.out;
                self.told.push(if body.out {
                    Told::Left(body.id)
                } else {
                    Told::Back(body.id)
                });
            }
        }
        let steps = self.steps;
        self.met.retain(|met| steps - met.last < PARTED);
    }
}

#[cfg(test)]
mod tests;
