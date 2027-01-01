//! One part of a step: what acts on the bodies, where they meet, and the
//! pushes that keep them apart.

use crate::{
    Body, End, FASTEST, FASTEST_SPIN, HAND, Hold, Met, STEP_S, Side, Told, Vector, With, World,
    touch::{self, Shape, Touch},
    vector::Turn,
};

/// How many times the pushes are gone over, each time with the others known
/// better.
const ROUNDS: usize = 12;
/// Slower than this, two that meet stay together whatever they are made of.
const BOUNCES_FROM: f64 = 60.0;
/// How deep two may be in each other and left so, in pixels: nothing is seen
/// of it, and a stack is not for ever being put right.
const SLOP: f64 = 0.25;
/// How much of the rest is put right in one part of a step, and how fast at
/// the most, in pixels a second.
const RIGHTED: f64 = 0.2;
const RIGHTING: f64 = 3000.0;

/// One spot of a meeting, and the pushes there.
#[derive(Clone, Copy, Debug, Default)]
struct Spot {
    key: u32,
    gap: f64,
    /// From each one's middle.
    on_a: Vector,
    on_b: Vector,
    /// What a push of 1 gives, turned round.
    heft: f64,
    heft_aside: f64,
    /// The speed they are to part at.
    wanted: f64,
    push: f64,
    aside: f64,
    righting: f64,
}

/// Two that touch: a body, and what it touches.
#[derive(Clone, Debug)]
pub(crate) struct Meeting {
    a: usize,
    b: Option<usize>,
    pair: (u64, With),
    normal: Vector,
    friction: f64,
    /// They come apart again at once.
    bounces: bool,
    /// How fast they came together.
    met_at: f64,
    spots: [Spot; 2],
    count: usize,
}

/// What the two of a meeting, or of a spring, do for a push.
#[derive(Clone, Copy, Debug, Default)]
struct Moving {
    speed: Vector,
    spin: f64,
    light: f64,
    ease: f64,
}

impl Moving {
    fn of(body: Option<&Body>) -> Self {
        body.map_or_else(Self::default, |body| Self {
            speed: body.speed,
            spin: body.spin,
            light: body.lightness(),
            ease: body.ease(),
        })
    }

    fn at(&self, on: Vector) -> Vector {
        self.speed + on.turning(self.spin)
    }

    fn push(&mut self, on: Vector, push: Vector) {
        self.speed += push * self.light;
        self.spin += on.cross(push) * self.ease;
    }

    fn give(self, body: Option<&mut Body>) {
        if let Some(body) = body
            && body.free()
        {
            body.speed = self.speed;
            body.spin = self.spin;
        }
    }
}

/// A spring, ready to pull for one part of a step.
struct Pull {
    a: usize,
    b: Option<usize>,
    on_a: Vector,
    on_b: Vector,
    /// How far it is from where it pulls at nothing.
    off: Vector,
    /// The speed of its far end, when that is no body's.
    end: Vector,
    /// Along one line only: a spring with a length pulls along itself.
    along: Option<Vector>,
    soft: f64,
    bias: f64,
    /// What has been pulled so far.
    pulled: Vector,
}

/// A turn back to an angle, for one part of a step: for a body of any weight
/// and size, so it has neither.
struct Righting {
    a: usize,
    off: f64,
    soft: f64,
    turned: f64,
}

/// An angle the short way round.
fn short(angle: f64) -> f64 {
    let turn = std::f64::consts::TAU;
    angle - (angle / turn).round() * turn
}

/// The edges of a room, each with the way out through it and how far along
/// that way it is.
const SIDES: [(Side, Vector); 4] = [
    (Side::Top, Vector::new(0.0, -1.0)),
    (Side::Right, Vector::new(1.0, 0.0)),
    (Side::Bottom, Vector::new(0.0, 1.0)),
    (Side::Left, Vector::new(-1.0, 0.0)),
];

impl World {
    /// Go on by `time` seconds, the part `part` of `parts` of a step.
    pub(crate) fn solve(&mut self, time: f64, part: u32, parts: u32) {
        let before = std::mem::take(&mut self.meetings);
        self.act(time, part, parts);
        self.meet(time, &before);
        let mut pulls = self.pulls(time);
        let mut rightings = self.rightings(time);
        let mut meetings = std::mem::take(&mut self.meetings);
        // What meets by itself, with no spring and no hand adding to it, has
        // no more after than before.
        let alone = !meetings.is_empty()
            && pulls.is_empty()
            && rightings.is_empty()
            && self.bodies.iter().all(|body| body.hold.is_none());
        let had = if alone { self.live(&meetings) } else { 0.0 };
        for meeting in &meetings {
            self.warm(meeting);
        }
        let mut braked = Vec::new();
        if self.bodies.iter().any(|body| body.stuff.brake > 0.0) {
            braked.resize(self.bodies.len(), (Vector::ZERO, 0.0));
        }
        for _ in 0..ROUNDS {
            for righting in &mut rightings {
                self.right_up(righting);
            }
            for pull in &mut pulls {
                self.pull(pull);
            }
            self.brake(time, &mut braked);
            for meeting in &mut meetings {
                self.push_apart(meeting);
            }
        }
        if alone {
            self.keep_to(had, &meetings);
        }
        for body in &mut self.bodies {
            body.borne = false;
        }
        for meeting in &meetings {
            let pushed = meeting.spots[..meeting.count]
                .iter()
                .any(|spot| spot.push > 0.0);
            if pushed && !meeting.bounces {
                if let Some(body) = self.bodies.get_mut(meeting.a) {
                    body.borne = true;
                }
                if let Some(body) = meeting.b.and_then(|b| self.bodies.get_mut(b)) {
                    body.borne = true;
                }
            }
        }
        self.go(time);
        self.put_right(time, &mut meetings);
        self.tell(&meetings);
        self.meetings = meetings;
    }

    /// Whether a body is one of those that meet.
    fn meets(index: usize, meetings: &[Meeting]) -> bool {
        meetings
            .iter()
            .any(|meeting| meeting.a == index || meeting.b == Some(index))
    }

    /// What the bodies that meet have of speed and of spin.
    fn live(&self, meetings: &[Meeting]) -> f64 {
        self.bodies
            .iter()
            .enumerate()
            .filter(|(index, body)| body.free() && Self::meets(*index, meetings))
            .map(|(_, body)| {
                let spin = body.breadth() * body.spin * body.spin;
                0.5 * body.stuff.mass * (body.speed.dot(body.speed) + spin)
            })
            .sum()
    }

    /// The pushes are gone over a few times and not for ever, so among many
    /// that meet at once they may come to a hundred thousandth too much. It
    /// is taken off again, so that it never adds up.
    fn keep_to(&mut self, had: f64, meetings: &[Meeting]) {
        let has = self.live(meetings);
        if has <= had {
            return;
        }
        let less = (had / has).sqrt();
        for (index, body) in self.bodies.iter_mut().enumerate() {
            if body.free() && Self::meets(index, meetings) {
                body.speed = body.speed * less;
                body.spin *= less;
            }
        }
    }

    /// What acts on every body whatever it meets: gravity, drag, the hand.
    fn act(&mut self, time: f64, part: u32, parts: u32) {
        let gravity = self.space.gravity;
        for body in self.bodies.iter_mut().filter(|body| !body.parked) {
            body.fell = Vector::ZERO;
            if let Some(hold) = body.hold.filter(|_| body.stuff.grip.is_none()) {
                swing(body, hold, gravity, time, part, parts);
                continue;
            }
            if let Some(hold) = &mut body.hold
                && part == 0
            {
                follow(hold);
            }
            if body.stuff.fixed {
                body.speed = Vector::ZERO;
                body.spin = 0.0;
                continue;
            }
            body.fell = gravity * time;
            body.speed += body.fell;
            body.speed = body.speed * (1.0 / (1.0 + body.stuff.drag * time));
            body.spin /= 1.0 + body.stuff.spin_drag * time;
        }
    }

    /// Find every place two touch, and take the pushes of those that were
    /// touching a moment ago as where to begin.
    fn meet(&mut self, time: f64, before: &[Meeting]) {
        let shapes: Vec<Shape> = self.bodies.iter().map(Body::shape).collect();
        for (a, (body, shape)) in self.bodies.iter().zip(&shapes).enumerate() {
            if body.parked {
                continue;
            }
            if let Some(room) = self.space.walls
                && body.lightness() > 0.0
            {
                let limits = [-room.top, room.right, room.bottom, -room.left];
                let (reach, gravity) = (shape.reach(), self.space.gravity);
                let fits = (
                    reach.x * 2.0 <= room.right - room.left,
                    reach.y * 2.0 <= room.bottom - room.top,
                );
                for (((side, out), limit), there) in
                    SIDES.into_iter().zip(limits).zip(self.space.sides)
                {
                    // One larger than the room is kept by the side it falls
                    // to, or the top left ones, and not pushed from both.
                    let (fits, fall) = if out.x == 0.0 {
                        (fits.1, out.y * gravity.y)
                    } else {
                        (fits.0, out.x * gravity.x)
                    };
                    let kept = fall > 0.0 || (fall == 0.0 && out.x + out.y < 0.0);
                    if there
                        && (fits || kept)
                        && let Some(touch) = touch::wall(shape, out, limit)
                    {
                        let with = With::Wall(side);
                        let meeting = self.meeting(a, None, with, &touch, time, before);
                        self.meetings.push(meeting);
                    }
                }
            }
            if !body.stuff.collides {
                continue;
            }
            let reach = shape.reach();
            if body.lightness() > 0.0 {
                for (index, block) in self.space.blocks.iter().enumerate() {
                    let half = Vector::new(
                        (block.right - block.left) / 2.0,
                        (block.bottom - block.top) / 2.0,
                    );
                    let still = Shape {
                        at: Vector::new(block.left + half.x, block.top + half.y),
                        half,
                        turn: Turn::by(0.0),
                    };
                    if near(shape, reach, &still)
                        && let Some(touch) = touch::boxes(shape, &still)
                    {
                        let with = With::Block(index);
                        let meeting = self.meeting(a, None, with, &touch, time, before);
                        self.meetings.push(meeting);
                    }
                }
            }
            for (b, (other, second)) in self.bodies.iter().zip(&shapes).enumerate().skip(a + 1) {
                if other.parked
                    || !other.stuff.collides
                    || body.lightness() + other.lightness() == 0.0
                    || !near(shape, reach, second)
                {
                    continue;
                }
                if let Some(touch) = touch::boxes(shape, second) {
                    let with = With::Body(other.id);
                    let meeting = self.meeting(a, Some(b), with, &touch, time, before);
                    self.meetings.push(meeting);
                }
            }
        }
    }

    /// A meeting, ready to be solved.
    fn meeting(
        &self,
        a: usize,
        b: Option<usize>,
        with: With,
        touch: &Touch,
        time: f64,
        before: &[Meeting],
    ) -> Meeting {
        let first = self.bodies.get(a);
        let second = b.and_then(|b| self.bodies.get(b));
        let pair = (first.map_or(0, |body| body.id), with);
        let friction = first.map_or(0.0, |body| body.stuff.friction);
        let given = first.map_or(0.0, |body| body.stuff.restitution);
        let friction = second.map_or(friction, |body| (friction * body.stuff.friction).sqrt());
        let given = second.map_or(given, |body| given.max(body.stuff.restitution));
        let known = before.iter().find(|known| known.pair == pair);
        let (one, two) = (Moving::of(first), Moving::of(second));
        let fell = |body: Option<&Body>| body.map_or(Vector::ZERO, |body| body.fell);
        let fell = (fell(second) - fell(first)).dot(touch.normal);
        let normal = touch.normal;
        let aside = normal.aside();
        let mut meeting = Meeting {
            a,
            b,
            pair,
            normal,
            friction,
            bounces: false,
            met_at: 0.0,
            spots: [Spot::default(); 2],
            count: 0,
        };
        for spot in &touch.spots[..touch.count] {
            let on_a = first.map_or(Vector::ZERO, |body| spot.at - body.at);
            let on_b = second.map_or(Vector::ZERO, |body| spot.at - body.at);
            let heft = |way: Vector| {
                let (x, y) = (on_a.cross(way), on_b.cross(way));
                let light = one.light + two.light + x * x * one.ease + y * y * two.ease;
                if light > 0.0 { 1.0 / light } else { 0.0 }
            };
            // The speed they met at, without what gravity has just added:
            // what is given back is a part of that, and gravity goes on from
            // there, so one dropped comes back no higher than it was.
            let meeting_at = (two.at(on_b) - one.at(on_a)).dot(normal) - fell;
            meeting.met_at = meeting.met_at.max(-meeting_at);
            let bounces = given > 0.0 && meeting_at < -BOUNCES_FROM;
            if spot.gap > 0.0 && bounces {
                // Not there yet: it has all its speed when it is.
                continue;
            }
            let wanted = if bounces {
                -given * meeting_at + fell.min(0.0)
            } else {
                -(spot.gap.max(0.0)) / time
            };
            meeting.bounces |= bounces;
            let was = known
                .and_then(|known| {
                    known.spots[..known.count]
                        .iter()
                        .find(|known| known.key == spot.key)
                })
                .filter(|_| !bounces);
            if let Some(free) = meeting.spots.get_mut(meeting.count) {
                *free = Spot {
                    key: spot.key,
                    gap: spot.gap,
                    on_a,
                    on_b,
                    heft: heft(normal),
                    heft_aside: heft(aside),
                    wanted,
                    push: was.map_or(0.0, |was| was.push),
                    aside: was.map_or(0.0, |was| was.aside),
                    righting: 0.0,
                };
                meeting.count += 1;
            }
        }
        meeting
    }

    fn pair(&self, a: usize, b: Option<usize>) -> (Moving, Moving) {
        (
            Moving::of(self.bodies.get(a)),
            Moving::of(b.and_then(|b| self.bodies.get(b))),
        )
    }

    fn give(&mut self, a: usize, b: Option<usize>, (one, two): (Moving, Moving)) {
        one.give(self.bodies.get_mut(a));
        two.give(b.and_then(|b| self.bodies.get_mut(b)));
    }

    /// Begin with the pushes of a moment ago.
    fn warm(&mut self, meeting: &Meeting) {
        let (mut one, mut two) = self.pair(meeting.a, meeting.b);
        let aside = meeting.normal.aside();
        for spot in &meeting.spots[..meeting.count] {
            let push = meeting.normal * spot.push + aside * spot.aside;
            one.push(spot.on_a, -push);
            two.push(spot.on_b, push);
        }
        self.give(meeting.a, meeting.b, (one, two));
    }

    fn push_apart(&mut self, meeting: &mut Meeting) {
        let (mut one, mut two) = self.pair(meeting.a, meeting.b);
        let normal = meeting.normal;
        let aside = normal.aside();
        for spot in &mut meeting.spots[..meeting.count] {
            let sliding = (two.at(spot.on_b) - one.at(spot.on_a)).dot(aside);
            let most = meeting.friction * spot.push;
            let held = (spot.aside - spot.heft_aside * sliding).clamp(-most, most);
            let push = aside * (held - spot.aside);
            spot.aside = held;
            one.push(spot.on_a, -push);
            two.push(spot.on_b, push);
        }
        for spot in &mut meeting.spots[..meeting.count] {
            let parting = (two.at(spot.on_b) - one.at(spot.on_a)).dot(normal);
            let held = (spot.push + spot.heft * (spot.wanted - parting)).max(0.0);
            let push = normal * (held - spot.push);
            spot.push = held;
            one.push(spot.on_a, -push);
            two.push(spot.on_b, push);
        }
        self.give(meeting.a, meeting.b, (one, two));
    }

    /// What is to turn bodies back to their angles, for this part of a step.
    fn rightings(&self, time: f64) -> Vec<Righting> {
        self.bodies
            .iter()
            .enumerate()
            .filter(|(_, body)| body.ease() > 0.0)
            .filter_map(|(a, body)| {
                let upright = body.stuff.upright?;
                let firm = upright.damping + time * upright.stiffness;
                (firm > 0.0).then(|| Righting {
                    a,
                    off: short(body.angle - upright.angle) * upright.stiffness / firm,
                    soft: 1.0 / (time * firm),
                    turned: 0.0,
                })
            })
            .collect()
    }

    /// Turn one back, solved for where it will be: as stiff as asked, it
    /// never swings harder than it began.
    fn right_up(&mut self, righting: &mut Righting) {
        if let Some(body) = self.bodies.get_mut(righting.a) {
            let wrong = body.spin + righting.off + righting.turned * righting.soft;
            let turned = -wrong / (1.0 + righting.soft);
            righting.turned += turned;
            body.spin += turned;
        }
    }

    /// The springs as they are at the beginning of this part of a step.
    fn pulls(&self, time: f64) -> Vec<Pull> {
        let mut pulls = Vec::new();
        for (a, body) in self.bodies.iter().enumerate() {
            if body.parked {
                continue;
            }
            let turn = Turn::by(body.angle);
            let hand = body.hold.zip(body.stuff.grip).map(|(hold, (k, c))| {
                (hold.on, hold.at, hold.speed, None, Vector::ZERO, k, c, 0.0)
            });
            let tied = body.stuff.tethers.iter().filter_map(|tether| {
                let (at, speed, b, on_b) = match tether.to {
                    End::Point(at) => (at, Vector::ZERO, None, Vector::ZERO),
                    End::Pointer => (self.pointer, self.pointer_speed, None, Vector::ZERO),
                    End::Body(id, from) => {
                        let b = self.bodies.iter().position(|other| other.id == id)?;
                        let other = self.bodies.get(b).filter(|other| !other.parked)?;
                        let on = Turn::by(other.angle).of(from);
                        (other.at + on, Vector::ZERO, Some(b), on)
                    }
                };
                Some((
                    tether.from,
                    at,
                    speed,
                    b,
                    on_b,
                    tether.stiffness,
                    tether.damping,
                    tether.length,
                ))
            });
            // A body held exactly is moved by nothing else.
            let tied = tied.filter(|_| body.hold.is_none() || body.stuff.grip.is_some());
            for (from, to, end, b, on_b, stiffness, damping, length) in hand.into_iter().chain(tied)
            {
                let firm = damping + time * stiffness;
                if b == Some(a) || firm <= 0.0 {
                    continue;
                }
                let on_a = turn.of(from);
                let mut off = body.at + on_a - to;
                let mut along = None;
                if length > 0.0 {
                    let far = off.length();
                    let way = if far > 1e-6 {
                        off * (1.0 / far)
                    } else {
                        Vector::new(0.0, 1.0)
                    };
                    off = way * (far - length);
                    along = Some(way);
                }
                pulls.push(Pull {
                    a,
                    b,
                    on_a,
                    on_b,
                    off,
                    end,
                    along,
                    soft: 1.0 / (time * firm),
                    bias: stiffness / firm,
                    pulled: Vector::ZERO,
                });
            }
        }
        pulls
    }

    fn pull(&mut self, pull: &mut Pull) {
        let (mut one, mut two) = self.pair(pull.a, pull.b);
        let parting = one.at(pull.on_a) - two.at(pull.on_b) - pull.end;
        let wrong = parting + pull.off * pull.bias + pull.pulled * pull.soft;
        let light = one.light + two.light + pull.soft;
        let (p, q) = (pull.on_a, pull.on_b);
        let push = if let Some(way) = pull.along {
            let (x, y) = (p.cross(way), q.cross(way));
            let light = light + x * x * one.ease + y * y * two.ease;
            way * (-wrong.dot(way) / light)
        } else {
            // What a push gives, both ways at once: turned by a lever, one
            // along x moves it along y as well.
            let xx = light + p.y * p.y * one.ease + q.y * q.y * two.ease;
            let yy = light + p.x * p.x * one.ease + q.x * q.x * two.ease;
            let xy = -(p.x * p.y * one.ease + q.x * q.y * two.ease);
            let whole = xx * yy - xy * xy;
            Vector::new(
                (xy * wrong.y - yy * wrong.x) / whole,
                (xy * wrong.x - xx * wrong.y) / whole,
            )
        };
        pull.pulled += push;
        one.push(pull.on_a, push);
        two.push(pull.on_b, -push);
        self.give(pull.a, pull.b, (one, two));
    }

    /// Those lying on a table, slowed by it: no harder than it holds.
    fn brake(&mut self, time: f64, braked: &mut [(Vector, f64)]) {
        for (body, (held, turned)) in self.bodies.iter_mut().zip(braked) {
            if body.stuff.brake <= 0.0 || !body.free() {
                continue;
            }
            // For each of its mass, so its weight is no part of it.
            let most = body.stuff.brake * time;
            let mut wanted = *held - body.speed;
            let hard = wanted.length();
            if hard > most {
                wanted = wanted * (most / hard);
            }
            body.speed += wanted - *held;
            *held = wanted;
            // One that stands up again is not held leaning by what it lies on.
            if body.stuff.turns && body.stuff.upright.is_none() {
                // A table holds a turning thing by the whole of it, so as
                // hard as it would a third of the way out.
                let most = most * body.half.length() * 0.35 / body.breadth();
                let wanted = (*turned - body.spin).clamp(-most, most);
                body.spin += wanted - *turned;
                *turned = wanted;
            }
        }
    }

    /// Move everything at the speeds come to.
    fn go(&mut self, time: f64) {
        for body in self.bodies.iter_mut().filter(|body| !body.parked) {
            if body.hold.is_some() && body.stuff.grip.is_none() {
                continue;
            }
            if body.stuff.fixed {
                continue;
            }
            let most = body.stuff.max_speed.min(FASTEST);
            let fast = body.speed.length();
            if fast > most {
                body.speed = body.speed * (most / fast);
            }
            let fall = if body.borne {
                Vector::ZERO
            } else {
                // Falling freely, by the speed half way through.
                body.fell * 0.5
            };
            body.at += (body.speed - fall) * time;
            turn(body, time);
        }
    }

    /// Put those apart that are in each other, without their going any
    /// faster for it.
    fn put_right(&mut self, time: f64, meetings: &mut [Meeting]) {
        let deep = meetings.iter().any(|meeting| {
            !meeting.bounces
                && meeting.spots[..meeting.count]
                    .iter()
                    .any(|spot| spot.gap < -SLOP)
        });
        if !deep {
            return;
        }
        let mut moved: Vec<(Vector, f64)> = vec![(Vector::ZERO, 0.0); self.bodies.len()];
        for _ in 0..ROUNDS {
            for meeting in meetings.iter_mut().filter(|meeting| !meeting.bounces) {
                let (mut one, mut two) = self.pair(meeting.a, meeting.b);
                (one.speed, one.spin) = moved.get(meeting.a).copied().unwrap_or_default();
                (two.speed, two.spin) = meeting
                    .b
                    .and_then(|b| moved.get(b).copied())
                    .unwrap_or_default();
                for spot in &mut meeting.spots[..meeting.count] {
                    let wanted = ((-spot.gap - SLOP).max(0.0) * RIGHTED / time).min(RIGHTING);
                    let parting = (two.at(spot.on_b) - one.at(spot.on_a)).dot(meeting.normal);
                    let held = (spot.righting + spot.heft * (wanted - parting)).max(0.0);
                    let push = meeting.normal * (held - spot.righting);
                    spot.righting = held;
                    one.push(spot.on_a, -push);
                    two.push(spot.on_b, push);
                }
                if let Some(moved) = moved.get_mut(meeting.a) {
                    *moved = (one.speed, one.spin);
                }
                if let Some(moved) = meeting.b.and_then(|b| moved.get_mut(b)) {
                    *moved = (two.speed, two.spin);
                }
            }
        }
        for (body, (by, turned)) in self.bodies.iter_mut().zip(moved) {
            body.at += by * time;
            body.angle += turned * time;
        }
    }

    /// Say who has met whom, once for as long as they stay together.
    fn tell(&mut self, meetings: &[Meeting]) {
        for meeting in meetings {
            let Some(hardest) = meeting.spots[..meeting.count]
                .iter()
                .max_by(|a, b| a.push.total_cmp(&b.push))
                .filter(|spot| spot.push > 0.0)
            else {
                continue;
            };
            let (a, with) = meeting.pair;
            let steps = self.steps;
            if let Some(met) = self
                .met
                .iter_mut()
                .find(|met| met.a == a && met.with == with)
            {
                met.last = steps;
                continue;
            }
            self.met.push(Met {
                a,
                with,
                last: steps,
            });
            if meeting.met_at >= self.space.tell_hits_from {
                let at = self
                    .bodies
                    .get(meeting.a)
                    .map_or(Vector::ZERO, |body| body.at + hardest.on_a);
                self.told.push(Told::Hit {
                    body: a,
                    with,
                    speed: meeting.met_at,
                    at,
                });
            }
        }
    }
}

fn near(shape: &Shape, reach: Vector, other: &Shape) -> bool {
    let (apart, second) = (other.at - shape.at, other.reach());
    apart.x.abs() <= reach.x + second.x + touch::MARGIN
        && apart.y.abs() <= reach.y + second.y + touch::MARGIN
}

/// The hand's own speed, a step on: followed and not taken from the last two
/// reports of a mouse, which come when they come.
fn follow(hold: &mut Hold) {
    let moved = (hold.at - hold.was) * (1.0 / STEP_S);
    hold.speed += (moved - hold.speed) * (STEP_S / HAND);
}

/// A body held exactly: where the hand is, and hanging from it when it
/// turns, so it leans into the way it is moved and swings as it stops.
fn swing(body: &mut Body, mut hold: Hold, gravity: Vector, time: f64, part: u32, parts: u32) {
    if part == 0 {
        follow(&mut hold);
        body.hold = Some(hold);
    }
    // How hard the hand pulls, a second each second.
    let pulled = ((hold.at - hold.was) * (1.0 / STEP_S) - hold.speed) * (1.0 / HAND);
    if body.stuff.turns {
        let out = Turn::by(body.angle).of(-hold.on);
        // As hard to turn about the hand as about its middle, and further out.
        let breadth = body.breadth() + out.dot(out);
        let acting = gravity - pulled;
        let mut turned = out.cross(acting) / breadth;
        if let Some(upright) = body.stuff.upright {
            // Solved for where it will be.
            let firm = 1.0 + time * (upright.damping + time * upright.stiffness);
            turned -= upright.stiffness * short(body.angle - upright.angle);
            body.spin = (body.spin + turned * time) / firm;
        } else {
            body.spin += turned * time;
        }
        body.spin /= 1.0 + body.stuff.spin_drag * time;
        turn(body, time);
    }
    let gone = f64::from(part + 1) / f64::from(parts);
    let hand = hold.was + (hold.at - hold.was) * gone;
    let out = Turn::by(body.angle).of(-hold.on);
    body.at = hand + out;
    body.speed = hold.speed + out.turning(body.spin);
}

/// Turn a body at its spin, no faster and no further than it may.
fn turn(body: &mut Body, time: f64) {
    let most = body.stuff.max_spin.min(FASTEST_SPIN);
    body.spin = body.spin.clamp(-most, most);
    body.angle += body.spin * time;
    if let Some(most) = body.stuff.max_angle {
        let about = body.stuff.upright.map_or(0.0, |upright| upright.angle);
        let off = short(body.angle - about);
        if off.abs() > most {
            body.angle -= off - off.clamp(-most, most);
            if body.spin * off > 0.0 {
                body.spin = 0.0;
            }
        }
    }
}
