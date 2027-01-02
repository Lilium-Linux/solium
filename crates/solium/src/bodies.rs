//! What a window manager gave a body (`body`, `world`, `push`), and the
//! worlds they are in.
//!
//! The arithmetic is `solium_bodies`'s, which knows boxes and no windows;
//! this knows which box is which window or group, and how each of them is
//! off the whole pixel its window lives at. What moves the windows by it,
//! once a pass and before anything of the pass is drawn, is
//! `Solium::tick_bodies` (`state/bodies.rs`).
//!
//! A window lives where its body is, to the nearest pixel, so a layout, a
//! hit test and a snapshot read its rectangle as they do any other's; the
//! rest of a pixel and the turn are put on as it is drawn ([`Bodies::carry`]),
//! and there is none of either once it is at rest and upright.
//!
//! With nobody's body in it this is four empty lists, and a pass asks whether
//! they are.

use std::time::Duration;

use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point};
use solium_animation::AnimationSpec;
use solium_bodies as solver;
use solver::{Area, Side, State, Stuff, Vector, World};

use crate::mat4::Mat4;
use crate::present::Frame;
use crate::script::Rect;

/// How long the bodies of a window manager that has gone go on by
/// themselves, at the most: until it, or the one in its place, has said anew
/// what they are.
const ORPHANED: Duration = Duration::from_secs(5);

/// What has a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Of {
    /// A window, by the id a window manager holds it as.
    Window(u64),
    Group(String),
}

/// What the far end of a spring is, as it was declared.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum End {
    Point(Vector),
    Pointer,
    /// A place on another body, in shares of its size.
    Body(Of, Vector),
}

/// A spring as it was declared: its places in shares of a size, so they stay
/// where they are on a window that is resized.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Spring {
    pub(crate) at: Vector,
    pub(crate) to: End,
    pub(crate) stiffness: f64,
    pub(crate) damping: f64,
    pub(crate) length: f64,
}

/// A body as it was declared.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Declared {
    pub(crate) of: Of,
    pub(crate) world: String,
    /// Everything but the springs to hold it by, which are `springs`.
    pub(crate) stuff: Stuff,
    pub(crate) springs: Vec<Spring>,
    /// Where a group is as its body is made.
    pub(crate) rect: Option<Rect>,
}

/// How what a body carries is drawn off the place it lives at.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Look {
    pub(crate) dx: f64,
    pub(crate) dy: f64,
    /// Radians, clockwise.
    pub(crate) angle: f64,
}

/// What has hold of a body.
#[derive(Debug)]
pub(crate) enum Hand {
    /// The pointer or a finger, and how fast it has been.
    Drag(crate::input::velocity::Tracker),
    /// Nothing that moves it: a resize, or a drag its window manager holds
    /// still.
    Still,
}

/// A body, and what it is the body of.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) of: Of,
    /// What the solver knows it as.
    pub(crate) key: u64,
    pub(crate) declared: Declared,
    pub(crate) size: Vector,
    /// Whether it is in its world now: a window fullscreen, maximised,
    /// minimized or going is not.
    pub(crate) inside: bool,
    pub(crate) look: Look,
    pub(crate) hand: Option<Hand>,
    /// The corner its window was last put at, so a window something else
    /// moved is seen to have been.
    pub(crate) put: Option<(i32, i32)>,
    /// The middle a group's body began at, which its shift is counted from.
    pub(crate) from: Vector,
    /// Nobody has said what it is since the window manager that did went.
    pub(crate) orphan: bool,
}

/// What a window that has left its body at an angle stands up by: a turn
/// that begins at the angle and the spin it had and ends upright and still.
#[derive(Clone, Debug)]
pub(crate) struct Lean {
    pub(crate) of: Of,
    angle: f64,
    spin: f64,
    /// The middle a group turns about.
    middle: Vector,
    start: Duration,
    duration: Duration,
}

impl Lean {
    pub(crate) fn new(
        of: Of,
        (angle, spin): (f64, f64),
        middle: Vector,
        start: Duration,
        duration: Duration,
    ) -> Self {
        let turn = std::f64::consts::TAU;
        Self {
            of,
            // The short way up.
            angle: angle - (angle / turn).round() * turn,
            spin,
            middle,
            start,
            duration,
        }
    }

    pub(crate) fn done(&self, now: Duration) -> bool {
        now.saturating_sub(self.start) >= self.duration
    }

    /// `tests::a_lean_begins_as_it_was_turning_and_ends_upright_and_still`.
    pub(crate) fn angle(&self, now: Duration) -> f64 {
        if self.done(now) {
            return 0.0;
        }
        let whole = self.duration.as_secs_f64();
        let t = now.saturating_sub(self.start).as_secs_f64() / whole;
        let left = 1.0 - t;
        left * left * (self.angle * (1.0 + 2.0 * t) + self.spin * whole * t)
    }

    pub(crate) const fn middle(&self) -> Vector {
        self.middle
    }
}

/// A world by its name.
#[derive(Debug)]
struct Room {
    name: String,
    world: World,
    orphan: bool,
}

/// What a body did, as a window manager is told it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Did {
    Hit { with: Met, speed: f64, at: Vector },
    Rest,
    Left,
    Back,
}

/// What a body met.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Met {
    Body(Of),
    Wall(&'static str),
    Block(usize),
}

/// A body as a window manager reads it back.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Seen {
    pub(crate) of: Of,
    pub(crate) state: State,
    pub(crate) held: bool,
}

/// Every body there is.
#[derive(Debug, Default)]
pub(crate) struct Bodies {
    rooms: Vec<Room>,
    pub(crate) entries: Vec<Entry>,
    pub(crate) leans: Vec<Lean>,
    /// What each body is known as by the solver, from the first time it is
    /// named: a spring may be fastened to one that is not there yet.
    named: Vec<(Of, u64)>,
    /// What happened and is not told yet.
    pub(crate) told: Vec<(Of, Did)>,
    /// When what is left of a window manager that has gone is put away.
    until: Option<Duration>,
    /// What the pointer was last told a body had brought under it, and where.
    pub(crate) under: Option<(WlSurface, Point<f64, Logical>)>,
}

impl Bodies {
    /// Whether there is nothing here to do anything about.
    pub(crate) const fn idle(&self) -> bool {
        self.entries.is_empty() && self.leans.is_empty() && self.rooms.is_empty()
    }

    fn key(&mut self, of: &Of) -> u64 {
        if let Some((_, key)) = self.named.iter().find(|(named, _)| named == of) {
            return *key;
        }
        let key = self.named.last().map_or(1, |(_, last)| last + 1);
        self.named.push((of.clone(), key));
        key
    }

    pub(crate) fn of_key(&self, key: u64) -> Option<&Of> {
        self.named
            .iter()
            .find(|(_, named)| *named == key)
            .map(|(of, _)| of)
    }

    pub(crate) fn find(&self, of: &Of) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.of == *of)
    }

    fn window(&self, id: u64) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|entry| matches!(entry.of, Of::Window(window) if window == id))
    }

    /// Whether a drag of this window is its body's to follow, and not the
    /// grab's.
    pub(crate) fn drags(&self, id: u64) -> bool {
        self.window(id).is_some_and(|entry| entry.inside)
    }

    pub(crate) fn world(&self, name: &str) -> Option<&World> {
        self.rooms
            .iter()
            .find(|room| room.name == name)
            .map(|room| &room.world)
    }

    /// A world by its name, made with neither gravity nor walls when nobody
    /// has described it.
    pub(crate) fn world_mut(&mut self, name: &str) -> &mut World {
        let index = self
            .rooms
            .iter()
            .position(|room| room.name == name)
            .unwrap_or_else(|| {
                self.rooms.push(Room {
                    name: name.to_owned(),
                    world: World::default(),
                    orphan: false,
                });
                self.rooms.len() - 1
            });
        &mut self.rooms[index].world
    }

    /// Describe a world, or describe it again.
    pub(crate) fn describe(&mut self, name: &str, space: solver::Space, now: Duration) {
        let world = self.world_mut(name);
        world.advance(now);
        world.set_space(space, now);
        if let Some(room) = self.rooms.iter_mut().find(|room| room.name == name) {
            room.orphan = false;
        }
    }

    /// Forget a world: its bodies go on in one with nothing in it.
    pub(crate) fn forget(&mut self, name: &str, now: Duration) {
        if self
            .entries
            .iter()
            .any(|entry| entry.declared.world == name)
        {
            self.describe(name, solver::Space::default(), now);
        } else {
            self.rooms.retain(|room| room.name != name);
        }
    }

    /// Everything to `now`, the pointer being at `pointer`: whether anything
    /// moves. Before anything is done to a body at `now`, too.
    pub(crate) fn advance(&mut self, pointer: Vector, now: Duration) -> bool {
        let mut moving = false;
        for room in &mut self.rooms {
            room.world.set_pointer(pointer, now);
            moving |= room.world.advance(now);
        }
        moving
    }

    pub(crate) fn awake(&self) -> bool {
        self.rooms.iter().any(|room| room.world.is_awake())
    }

    /// Keep what the worlds say happened, by what the bodies are of.
    pub(crate) fn gather(&mut self) {
        for index in 0..self.rooms.len() {
            for told in self.rooms[index].world.take_told() {
                let (key, did) = match told {
                    solver::Told::Hit {
                        body,
                        with,
                        speed,
                        at,
                    } => {
                        let with = match with {
                            solver::With::Body(other) => match self.of_key(other) {
                                Some(other) => Met::Body(other.clone()),
                                None => continue,
                            },
                            solver::With::Wall(side) => Met::Wall(match side {
                                Side::Top => "top",
                                Side::Right => "right",
                                Side::Bottom => "bottom",
                                Side::Left => "left",
                            }),
                            solver::With::Block(index) => Met::Block(index),
                        };
                        (body, Did::Hit { with, speed, at })
                    }
                    solver::Told::Rest(body) => (body, Did::Rest),
                    solver::Told::Left(body) => (body, Did::Left),
                    solver::Told::Back(body) => (body, Did::Back),
                };
                if let Some(of) = self.of_key(key).cloned() {
                    self.told.push((of, did));
                }
            }
        }
    }

    /// What a declared body is made of for the solver, at the sizes the
    /// bodies have now.
    fn stuff(&mut self, declared: &Declared, size: Vector) -> Stuff {
        let on = |share: Vector, size: Vector| {
            Vector::new((share.x - 0.5) * size.x, (share.y - 0.5) * size.y)
        };
        let mut stuff = declared.stuff.clone();
        for spring in &declared.springs {
            let to = match &spring.to {
                End::Point(at) => solver::End::Point(*at),
                End::Pointer => solver::End::Pointer,
                End::Body(other, share) => {
                    let far = self.find(other).map_or(Vector::ZERO, |entry| entry.size);
                    solver::End::Body(self.key(other), on(*share, far))
                }
            };
            stuff.tethers.push(solver::Tether {
                from: on(spring.at, size),
                to,
                stiffness: spring.stiffness,
                damping: spring.damping,
                length: spring.length,
            });
        }
        stuff
    }

    /// Give something a body, or say anew what its body is. `start` is where
    /// a new one begins and how it moves.
    pub(crate) fn declare(
        &mut self,
        declared: Declared,
        size: Vector,
        start: State,
        now: Duration,
    ) {
        let key = self.key(&declared.of);
        let stuff = self.stuff(&declared, size);
        let known = self
            .entries
            .iter()
            .position(|entry| entry.of == declared.of);
        match known {
            Some(index) => {
                let (was, inside) = {
                    let entry = &self.entries[index];
                    (entry.declared.world.clone(), entry.inside)
                };
                // Into another world as it is going, and in the hand that has
                // it: `tests::real_client::reflow_on_close::bodies::a_body_in_the_hand_stays_in_it_into_another_world`.
                let (mut state, mut hand) = (start, None);
                if was != declared.world {
                    let world = self.world_mut(&was);
                    hand = world.hand(key);
                    state = world.take(key, now).unwrap_or(start);
                }
                if inside {
                    let world = self.world_mut(&declared.world);
                    world.advance(now);
                    world.put(key, size, stuff, state, now);
                    if let Some(hand) = hand {
                        world.hold(key, hand, now);
                    }
                }
                let entry = &mut self.entries[index];
                entry.size = size;
                entry.orphan = false;
                entry.declared = declared;
            }
            None => {
                self.world_mut(&declared.world)
                    .put(key, size, stuff, start, now);
                self.leans.retain(|lean| lean.of != declared.of);
                self.entries.push(Entry {
                    of: declared.of.clone(),
                    key,
                    size,
                    inside: true,
                    look: Look {
                        angle: start.angle,
                        ..Look::default()
                    },
                    hand: None,
                    put: None,
                    from: start.at,
                    orphan: false,
                    declared,
                });
            }
        }
        self.resprung(now);
    }

    /// Say anew what every body with a spring to another is, whose size may
    /// have changed.
    fn resprung(&mut self, now: Duration) {
        for index in 0..self.entries.len() {
            let entry = &self.entries[index];
            let tied = entry
                .declared
                .springs
                .iter()
                .any(|spring| matches!(spring.to, End::Body(..)));
            if tied && entry.inside {
                self.remade(index, now);
            }
        }
    }

    /// Say a body anew to its world, after its size changed.
    fn remade(&mut self, index: usize, now: Duration) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        let (key, size, declared) = (entry.key, entry.size, entry.declared.clone());
        let stuff = self.stuff(&declared, size);
        self.world_mut(&declared.world)
            .put(key, size, stuff, State::default(), now);
    }

    /// A body's size changed.
    pub(crate) fn resized(&mut self, index: usize, size: Vector, now: Duration) {
        if let Some(entry) = self.entries.get_mut(index) {
            entry.size = size;
            self.remade(index, now);
            self.resprung(now);
        }
    }

    /// Take a body out of its world for now, as its window goes fullscreen
    /// or out of sight: how it was moving.
    pub(crate) fn leave(&mut self, index: usize, now: Duration) -> Option<State> {
        let entry = self.entries.get_mut(index)?;
        entry.inside = false;
        entry.hand = None;
        entry.put = None;
        let (key, world) = (entry.key, entry.declared.world.clone());
        self.world_mut(&world).take(key, now)
    }

    /// And have it back, where its window is now.
    pub(crate) fn enter(&mut self, index: usize, size: Vector, start: State, now: Duration) {
        let Some(entry) = self.entries.get_mut(index) else {
            return;
        };
        entry.inside = true;
        entry.size = size;
        let (key, declared) = (entry.key, entry.declared.clone());
        let stuff = self.stuff(&declared, size);
        self.world_mut(&declared.world)
            .put(key, size, stuff, start, now);
    }

    /// Take a body away: how it was moving, when it was in its world.
    pub(crate) fn remove(&mut self, of: &Of, now: Duration) -> Option<(Entry, Option<State>)> {
        let index = self.entries.iter().position(|entry| entry.of == *of)?;
        let inside = self.entries[index].inside;
        let state = if inside { self.leave(index, now) } else { None };
        let entry = self.entries.remove(index);
        self.named.retain(|(named, _)| {
            named != of
                || self.entries.iter().any(|entry| {
                    entry
                        .declared
                        .springs
                        .iter()
                        .any(|spring| matches!(&spring.to, End::Body(other, _) if other == of))
                })
        });
        if self.entries.is_empty() {
            self.rooms
                .retain(|room| room.world.space() != &solver::Space::default());
        }
        Some((entry, state))
    }

    /// Where a body is, for one that asks.
    pub(crate) fn state(&self, entry: &Entry) -> Option<State> {
        self.world(&entry.declared.world)?.state(entry.key)
    }

    /// Every body, for a window manager that asks for one. Allocates nothing
    /// with none.
    pub(crate) fn seen(&self) -> Vec<Seen> {
        self.entries
            .iter()
            .filter_map(|entry| {
                Some(Seen {
                    of: entry.of.clone(),
                    state: self.state(entry)?,
                    held: entry.hand.is_some(),
                })
            })
            .collect()
    }

    /// The window manager that gave these went. They go on as they are for
    /// a while ([`ORPHANED`]), and those the next one gives again are its
    /// own, at the speed they have.
    pub(crate) fn orphan(&mut self, now: Duration) {
        if self.idle() {
            return;
        }
        for entry in &mut self.entries {
            entry.orphan = true;
        }
        for room in &mut self.rooms {
            room.orphan = true;
        }
        self.told.clear();
        self.until = Some(now + ORPHANED);
    }

    /// The bodies nobody has taken on again, once they are at rest, or have
    /// had long enough. Once they are taken away, [`Self::bury`].
    pub(crate) fn orphans(&self, now: Duration) -> Vec<Of> {
        let Some(until) = self.until else {
            return Vec::new();
        };
        let over = now >= until;
        self.entries
            .iter()
            .filter(|entry| entry.orphan)
            .filter(|entry| {
                over || self
                    .world(&entry.declared.world)
                    .is_none_or(|world| !world.is_awake())
            })
            .map(|entry| entry.of.clone())
            .collect()
    }

    /// With none of what was left behind moving any more, forget the worlds
    /// nobody has described again and nobody's body is in.
    /// `tests::real_client::reflow_on_close::bodies::a_body_nobody_has_is_not_lost`.
    pub(crate) fn bury(&mut self) {
        if self.until.is_none() || self.entries.iter().any(|entry| entry.orphan) {
            return;
        }
        let (rooms, entries) = (&mut self.rooms, &self.entries);
        rooms.retain(|room| {
            !room.orphan
                || entries
                    .iter()
                    .any(|entry| entry.declared.world == room.name)
        });
        self.until = None;
    }

    /// The walls a body is kept in, if there are any.
    pub(crate) fn walls(&self, entry: &Entry) -> Option<Area> {
        self.world(&entry.declared.world)?.space().walls
    }

    fn look(&self, id: u64) -> Look {
        self.window(id).map(|entry| entry.look).unwrap_or_default()
    }

    /// What angle a window is drawn at now: its body's, and what is left of
    /// that of a body it had.
    pub(crate) fn turn_of(&self, id: u64, now: Duration) -> f64 {
        let lean: f64 = self
            .leans
            .iter()
            .filter(|lean| matches!(lean.of, Of::Window(window) if window == id))
            .map(|lean| lean.angle(now))
            .sum();
        self.look(id).angle + lean
    }

    /// Put what its body adds on a window's frame: the part of a pixel it is
    /// off, and its turn. One with no body is its argument.
    pub(crate) fn carry(&self, id: u64, now: Duration, frame: Frame) -> Frame {
        let look = self.look(id);
        let angle = self.turn_of(id, now);
        if look.dx == 0.0 && look.dy == 0.0 && angle == 0.0 {
            return frame;
        }
        let mut frame = frame.shifted(look.dx, look.dy);
        if angle != 0.0 {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "an angle, which a matrix of f32 is made of"
            )]
            let turn = Mat4::rotate_z(angle as f32);
            frame.matrix = frame.matrix.then(turn);
        }
        frame
    }

    /// What angle a window is drawn at now, and no longer leans by itself: a
    /// new body of it begins there.
    pub(crate) fn angle_of(&self, of: &Of, now: Duration) -> f64 {
        self.leans
            .iter()
            .filter(|lean| lean.of == *of)
            .map(|lean| lean.angle(now))
            .sum()
    }
}

/// How far a thing at `speed` goes while it comes to a stop over a motion:
/// as an `outCubic` of that length does, which starts at three times its mean
/// speed.
pub(crate) fn coasts(speed: Vector, motion: AnimationSpec) -> Vector {
    speed * (motion.duration.as_secs_f64() / 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn declared(id: u64, springs: Vec<Spring>) -> Declared {
        Declared {
            of: Of::Window(id),
            world: "w".to_owned(),
            stuff: Stuff::default(),
            springs,
            rect: None,
        }
    }

    fn at(x: f64, y: f64) -> State {
        State {
            at: Vector::new(x, y),
            ..State::default()
        }
    }

    #[test]
    fn a_lean_begins_as_it_was_turning_and_ends_upright_and_still() {
        let lean = Lean::new(
            Of::Window(1),
            (std::f64::consts::TAU + 0.5, 2.0),
            Vector::ZERO,
            ms(100),
            ms(400),
        );
        assert!((lean.angle(ms(100)) - 0.5).abs() < 1e-9, "the short way up");
        let spin = (lean.angle(Duration::from_micros(100_100)) - 0.5) / 1e-4;
        assert!((spin - 2.0).abs() < 0.01, "it began turning at {spin}");
        let last = lean.angle(Duration::from_micros(499_000));
        assert!(last.abs() < 1e-4, "and stopped short at {last}");
        assert!(lean.done(ms(500)) && lean.angle(ms(500)) == 0.0);
    }

    /// A spring to a window that has no body yet pulls once it has one, and
    /// its places stay where they are on a window that is resized.
    #[test]
    fn a_spring_may_name_a_body_before_it_is_there() {
        let mut bodies = Bodies::default();
        let to = |id| Spring {
            at: Vector::new(0.5, 0.5),
            to: End::Body(Of::Window(id), Vector::new(1.0, 0.5)),
            stiffness: 200.0,
            damping: 20.0,
            length: 0.0,
        };
        let size = Vector::new(100.0, 100.0);
        let mut tied = declared(1, vec![to(2)]);
        tied.stuff.collides = false;
        bodies.declare(tied, size, at(0.0, 0.0), ms(0));
        bodies.advance(Vector::ZERO, ms(1000));
        assert!(!bodies.awake(), "nothing to pull it yet");
        let mut post = declared(2, Vec::new());
        post.stuff.fixed = true;
        bodies.declare(post, size, at(500.0, 0.0), ms(1000));
        for now in 1000..4000 {
            bodies.advance(Vector::ZERO, ms(now));
        }
        let x = bodies.seen()[0].state.at.x;
        assert!((x - 550.0).abs() < 1.0, "at the other's right edge: {x}");
        bodies.resized(1, Vector::new(300.0, 100.0), ms(4000));
        for now in 4000..8000 {
            bodies.advance(Vector::ZERO, ms(now));
        }
        let x = bodies.seen()[0].state.at.x;
        assert!((x - 650.0).abs() < 1.0, "which is further out now: {x}");
    }

    /// What a window manager that went leaves goes on, and is the next
    /// one's when it says so, at the speed it has; what nobody takes on goes
    /// once it is at rest, and its world with it.
    #[test]
    fn orphans_go_on_until_they_rest_or_are_taken_on() {
        let mut bodies = Bodies::default();
        let size = Vector::new(100.0, 100.0);
        for id in [1, 2] {
            let mut body = declared(id, Vec::new());
            body.stuff.drag = 4.0;
            #[expect(clippy::cast_precision_loss, reason = "a small id")]
            bodies.declare(body, size, at(300.0 * id as f64, 0.0), ms(0));
        }
        let one = bodies.entries[0].key;
        bodies
            .world_mut("w")
            .push(one, Vector::new(0.0, 900.0), 0.0, ms(0));
        bodies.orphan(ms(0));
        bodies.advance(Vector::ZERO, ms(100));
        assert!(bodies.orphans(ms(100)).is_empty(), "one is moving still");
        let speed = bodies.seen()[0].state.speed.y;
        assert!(speed > 300.0);
        let mut body = declared(1, Vec::new());
        body.stuff.drag = 4.0;
        bodies.declare(body, size, State::default(), ms(100));
        let after = bodies.seen()[0].state.speed.y;
        assert!((after - speed).abs() < 1e-9, "taken on at {after}");
        for now in 100..6000 {
            bodies.advance(Vector::ZERO, ms(now));
        }
        assert_eq!(bodies.orphans(ms(6000)), [Of::Window(2)]);
        bodies.remove(&Of::Window(2), ms(6000));
        bodies.bury();
        assert!(bodies.orphans(ms(9000)).is_empty());
        assert!(bodies.world("w").is_some(), "the one taken on is in it");
    }

    #[test]
    fn a_window_with_no_body_is_drawn_as_it_was() {
        let mut bodies = Bodies::default();
        let frame = Frame::real(smithay::utils::Rectangle::new(
            (10, 20).into(),
            (300, 200).into(),
        ));
        assert!(bodies.idle());
        assert_eq!(bodies.carry(1, ms(0), frame), frame);
        bodies.declare(
            declared(1, Vec::new()),
            Vector::new(300.0, 200.0),
            at(160.0, 120.0),
            ms(0),
        );
        assert_eq!(bodies.carry(1, ms(0), frame), frame, "nor one at rest");
        bodies.entries[0].look = Look {
            dx: 0.25,
            dy: 0.0,
            angle: 0.1,
        };
        let drawn = bodies.carry(1, ms(0), frame);
        assert!((drawn.rect.loc.x - 10.25).abs() < 1e-9);
        assert!(!drawn.matrix.is_identity());
        assert!(bodies.remove(&Of::Window(1), ms(0)).is_some());
        assert!(bodies.idle(), "and nothing is left of it");
    }
}
