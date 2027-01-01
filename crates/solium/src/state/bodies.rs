//! The bodies a window manager gave windows and groups, moved and told.
//!
//! [`Solium::tick_bodies`] runs once a pass, before anything of it is
//! published or drawn: every world goes on to the pass's instant, and each
//! window is put where its body is. It is the window's own place that moves,
//! as a drag moves it, so a layout, the hit test and a snapshot all agree
//! with what is drawn. `crate::bodies` holds which body is whose, and
//! `solium_bodies` is the arithmetic.

use std::time::Duration;

use smithay::desktop::Window;
use smithay::utils::{Logical, Point, Rectangle};
use smithay::wayland::pointer_constraints::with_pointer_constraint;
use solium_bodies::{State, Vector};

use super::snapshot::to_rect;
use super::{Solium, Standing, window_state};
use crate::bodies::{Declared, Hand, Lean, Look, Of};
use crate::group::Swing;
use crate::input::velocity::{Tracker, WINDOW_MS};
use crate::pane::Pane;
use crate::present;
use crate::script::{AnimationSpec, Rect};

/// How a body nobody takes on again comes to a stop.
const PUT_AWAY: AnimationSpec = AnimationSpec {
    duration: Duration::from_millis(300),
    easing: present::Curve::OutCubic,
};

fn size_of(outer: Rectangle<i32, Logical>) -> Vector {
    Vector::new(f64::from(outer.size.w), f64::from(outer.size.h))
}

fn middle_of(outer: Rectangle<i32, Logical>) -> Vector {
    let size = size_of(outer);
    Vector::new(
        f64::from(outer.loc.x) + size.x / 2.0,
        f64::from(outer.loc.y) + size.y / 2.0,
    )
}

fn micros(now: Duration) -> u64 {
    u64::try_from(now.as_micros()).unwrap_or(u64::MAX)
}

impl Solium {
    fn pointer_vector(&self) -> Vector {
        self.seat.get_pointer().map_or(Vector::ZERO, |pointer| {
            let at = pointer.current_location();
            Vector::new(at.x, at.y)
        })
    }

    /// Everything that has a body to this pass's instant, and each window
    /// where its body is. Nothing at all with no bodies.
    /// `tests::real_client::reflow_on_close::bodies::a_body_falls_to_the_floor_and_the_desktop_sleeps`.
    pub(crate) fn tick_bodies(&mut self, now: Duration) {
        if self.bodies.idle() {
            return;
        }
        let moving = self.bodies.advance(self.pointer_vector(), now);
        self.follow_windows(now);
        self.bodies.gather();
        for of in self.bodies.orphans(now) {
            self.end_body(&of, PUT_AWAY, true, now);
        }
        self.bodies.bury();
        self.move_windows(now);
        self.move_groups(now);
        if moving {
            self.point_again();
        }
        if self.bodies.told.is_empty() {
            self.bodies.told.shrink_to(64);
        } else if self.hears("bodies") {
            // Told at the end of the next pass.
            self.redraw = true;
        } else {
            self.bodies.told.clear();
        }
        if self.bodies.awake() {
            self.redraw = true;
        }
    }

    /// Tell the clients under a pointer that stays still what has come under
    /// it and where on that it is now, as a motion would: a press goes to
    /// whoever was told last, at the place it was told.
    /// `tests::real_client::reflow_on_close::bodies::a_press_goes_to_the_body_under_a_still_pointer`.
    fn point_again(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if self.lock.is_some() || self.scene_press.is_some() || pointer.is_grabbed() {
            return;
        }
        let on = pointer.current_focus();
        // One that has locked the pointer has it wherever its window goes.
        let locked = on.as_ref().is_some_and(|focus| {
            with_pointer_constraint(focus, &pointer, |constraint| {
                constraint.is_some_and(|constraint| constraint.is_active())
            })
        });
        let under = self.surface_under(pointer.current_location());
        if locked || (under == self.bodies.under && under.as_ref().map(|(it, _)| it) == on.as_ref())
        {
            return;
        }
        self.bodies.under = under;
        self.repoint_clients();
    }

    /// What became of the windows since the last pass: gone, covering a
    /// monitor, resized, moved by something else, in a hand or let go.
    fn follow_windows(&mut self, now: Duration) {
        let mut gone = Vec::new();
        for index in 0..self.bodies.entries.len() {
            let Some(entry) = self.bodies.entries.get(index) else {
                break;
            };
            let Of::Window(id) = entry.of else {
                continue;
            };
            let (key, inside, size, put) = (entry.key, entry.inside, entry.size, entry.put);
            let world = entry.declared.world.clone();
            let Some(pane) = self.panes.by_script_id(id) else {
                gone.push(entry.of.clone());
                continue;
            };
            // None for one whose application has not drawn yet: it moves all
            // the same.
            let client = pane.client().cloned();
            let id = pane.id();
            let outer = self.pane_outer(pane);
            let leaving = pane.leaving();
            let covering = pane.minimized()
                || client.as_ref().is_some_and(|client| {
                    let states = window_state::states(client);
                    states.fullscreen || states.maximized
                });
            if leaving || covering {
                // Going, it fades where and as it is; covering its monitor or
                // put away, it stands up on the way.
                if let Some(state) = inside
                    .then(|| self.bodies.leave(index, now))
                    .flatten()
                    .filter(|_| !leaving)
                {
                    self.stand_up(Of::Window(id.get()), &state, Vector::ZERO, PUT_AWAY, now);
                    self.bodies.entries[index].look = Look::default();
                }
                continue;
            }
            let (now_size, middle) = (size_of(outer), middle_of(outer));
            if !inside {
                let start = State {
                    at: middle,
                    angle: self.bodies.entries[index].look.angle,
                    ..State::default()
                };
                self.bodies.enter(index, now_size, start, now);
                self.bodies.entries[index].put = Some((outer.loc.x, outer.loc.y));
                continue;
            }
            if size != now_size {
                self.bodies.resized(index, now_size, now);
            }
            let corner = (outer.loc.x, outer.loc.y);
            let moved = put.is_some_and(|put| put != corner) || size != now_size;
            if moved {
                // Something else put it there, or it grew: it goes on from
                // where it is.
                self.bodies.world_mut(&world).move_to(key, middle, now);
                self.bodies.entries[index].put = Some(corner);
            }
            self.follow_hand(index, client.as_ref(), id, moved, now);
        }
        for of in gone {
            self.bodies.remove(&of, now);
        }
    }

    /// A drag of this window takes its body in the hand, and letting go of
    /// it throws it.
    /// `tests::real_client::reflow_on_close::bodies::a_window_let_go_of_goes_on_at_the_speed_of_the_hand`.
    fn follow_hand(
        &mut self,
        index: usize,
        client: Option<&Window>,
        pane: crate::pane::PaneId,
        moved: bool,
        now: Duration,
    ) {
        /// What has hold of it this pass.
        enum Now {
            Nobody,
            Still,
            At(Point<f64, Logical>),
        }
        let moving = self
            .moves
            .iter()
            .find(|moving| Some(moving.window()) == client);
        let hold = match moving {
            Some(moving) if moving.over() => Now::Nobody,
            Some(moving) if moving.stopped() => Now::Still,
            Some(moving) => Now::At(moving.along()),
            // By an edge, and not while it only waits for its client to draw
            // a size it was given: thrown, it flies on through that.
            // `tests::real_client::reflow_on_close::bodies::a_body_goes_on_while_its_client_draws`.
            None if self.held_hold(pane).is_some() => Now::Still,
            None => Now::Nobody,
        };
        let last = moving.map(|moving| moving.along());
        let entry = &mut self.bodies.entries[index];
        let (key, world) = (entry.key, entry.declared.world.clone());
        let had = entry.hand.take();
        let (hand, at, fresh) = match (hold, had) {
            (Now::Nobody, None) => return,
            (Now::Nobody, Some(had)) => {
                let speed = match (had, last) {
                    (Hand::Drag(mut track), Some(at)) => {
                        track.push(micros(now), at.x, at.y);
                        let (x, y) = track.velocity();
                        Vector::new(x, y)
                    }
                    (Hand::Drag(mut track), None) => {
                        track.at(micros(now));
                        let (x, y) = track.velocity();
                        Vector::new(x, y)
                    }
                    (Hand::Still, _) => Vector::ZERO,
                };
                self.bodies.world_mut(&world).let_go(key, speed, now);
                return;
            }
            (Now::At(at), Some(Hand::Drag(mut track))) => {
                track.push(micros(now), at.x, at.y);
                (Hand::Drag(track), Vector::new(at.x, at.y), false)
            }
            (Now::At(at), _) => (
                Hand::Drag(Tracker::new(micros(now), at.x, at.y, WINDOW_MS)),
                Vector::new(at.x, at.y),
                true,
            ),
            // Held where it is, once: it would follow itself otherwise.
            (Now::Still, Some(Hand::Still)) if !moved => {
                entry.hand = Some(Hand::Still);
                return;
            }
            (Now::Still, _) => {
                let Some(state) = self.bodies.world(&world).and_then(|world| world.state(key))
                else {
                    return;
                };
                (Hand::Still, state.at, true)
            }
        };
        self.bodies.entries[index].hand = Some(hand);
        let world = self.bodies.world_mut(&world);
        if fresh || moved {
            world.hold(key, at, now);
        } else {
            world.hold_to(key, at, now);
        }
    }

    /// Put each window where its body is, to the pixel, and keep the rest of
    /// it to be drawn with.
    fn move_windows(&mut self, now: Duration) {
        let mut moved: Vec<(Window, Point<i32, Logical>)> = Vec::new();
        for index in 0..self.bodies.entries.len() {
            let Some(entry) = self.bodies.entries.get(index) else {
                break;
            };
            let Of::Window(id) = entry.of else {
                continue;
            };
            let Some(state) = entry.inside.then(|| self.bodies.state(entry)).flatten() else {
                continue;
            };
            let half = entry.size * 0.5;
            let corner = Point::<f64, Logical>::from((state.at.x - half.x, state.at.y - half.y));
            let whole: Point<i32, Logical> = corner.to_i32_round();
            let Some(pane) = self.panes.by_script_id(id) else {
                continue;
            };
            let client = pane.client().cloned();
            let outer = self.pane_outer(pane);
            if outer.loc != whole {
                let by = whole - outer.loc;
                // An opening or a restore it is part of the way through goes
                // with it, as it does with a drag.
                present::carry(pane, by.to_f64());
                let location = client
                    .as_ref()
                    .and_then(|client| self.space.element_location(client));
                if let Some((client, location)) = client.clone().zip(location) {
                    moved.push((client, location + by));
                }
                // One whose application has not drawn yet is only its slot,
                // and one waited for is held at it.
                // `tests::real_client::reflow_on_close::bodies::one_still_loading_falls_as_well`.
                let id = pane.id();
                if let Some(pane) = self.panes.get_mut(id) {
                    let slot = pane.slot();
                    pane.set_slot(Rectangle::new(slot.loc + by, slot.size));
                }
            }
            let entry = &mut self.bodies.entries[index];
            entry.put = Some((whole.x, whole.y));
            entry.look = Look {
                dx: corner.x - f64::from(whole.x),
                dy: corner.y - f64::from(whole.y),
                angle: state.angle,
            };
            if state.resting {
                // Neither of them is a place to rest at, and the solver has
                // eased both out by now.
                entry.look.dx = 0.0;
                entry.look.dy = 0.0;
                if entry.look.angle.abs() < 1e-9 {
                    entry.look.angle = 0.0;
                }
            }
            if self
                .bodies
                .told
                .iter()
                .any(|(of, did)| *did == crate::bodies::Did::Rest && *of == Of::Window(id))
                && let Some(client) = &client
            {
                self.say_place(client);
            }
        }
        self.bodies.leans.retain(|lean| !lean.done(now));
        if !self.bodies.leans.is_empty() {
            self.redraw = true;
        }
        if moved.is_empty() {
            return;
        }
        // `map_element` puts what it maps on top: everything from the lowest
        // one that moved is mapped again, in the order it is in, so a body
        // restacks nothing.
        // `tests::real_client::reflow_on_close::bodies::bodies_keep_the_stack_as_it_is`.
        let stack: Vec<Window> = self
            .space
            .elements()
            .skip_while(|element| !moved.iter().any(|(window, _)| window == *element))
            .cloned()
            .collect();
        for window in stack {
            let to = moved
                .iter()
                .find(|(moving, _)| *moving == window)
                .map(|(_, to)| *to)
                .or_else(|| self.space.element_location(&window));
            if let Some(to) = to {
                self.space.map_element(window, to, false);
            }
        }
    }

    /// Tell an X11 window where it is, once it has stopped: its own menus go
    /// by it. A Wayland one never knows.
    fn say_place(&self, window: &Window) {
        if window.x11_surface().is_some()
            && let Some(geometry) = self.space.element_geometry(window)
        {
            super::size_window(window, geometry);
        }
    }

    fn move_groups(&mut self, now: Duration) {
        let mut gone = Vec::new();
        for entry in &self.bodies.entries {
            let Of::Group(name) = &entry.of else {
                continue;
            };
            let Some(state) = self.bodies.state(entry) else {
                continue;
            };
            let swing = Swing {
                middle: (entry.from.x, entry.from.y),
                by: (state.at.x - entry.from.x, state.at.y - entry.from.y),
                angle: state.angle,
            };
            if !self.groups.swing(name, Some(swing)) {
                gone.push(entry.of.clone());
            }
        }
        for lean in &self.bodies.leans {
            if let Of::Group(name) = &lean.of {
                let middle = lean.middle();
                let swing = (!lean.done(now)).then(|| Swing {
                    middle: (middle.x, middle.y),
                    by: (0.0, 0.0),
                    angle: lean.angle(now),
                });
                self.groups.swing(name, swing);
            }
        }
        for of in gone {
            self.bodies.remove(&of, now);
        }
    }

    /// Let what left its body at an angle stand up over `motion`.
    fn stand_up(
        &mut self,
        of: Of,
        state: &State,
        middle: Vector,
        motion: AnimationSpec,
        now: Duration,
    ) {
        if state.angle == 0.0 && state.spin == 0.0 {
            return;
        }
        // At once is a frame or two: an angle is not dropped between two.
        let duration = motion.duration.max(Duration::from_millis(80));
        self.bodies.leans.retain(|lean| lean.of != of);
        self.bodies.leans.push(Lean::new(
            of,
            (state.angle, state.spin),
            middle,
            now,
            duration,
        ));
        self.redraw = true;
    }

    /// Give something a body, or say anew what its body is: whether taking
    /// it out of its layout changed its `cramped`.
    pub(super) fn give_body(&mut self, declared: Declared, now: Duration) -> bool {
        self.bodies.advance(self.pointer_vector(), now);
        self.redraw = true;
        let mut changed = false;
        let (size, start) = match &declared.of {
            Of::Window(id) => {
                let Some(pane) = self.panes.by_script_id(*id).map(Pane::id) else {
                    tracing::warn!(id, "a body for a window there is not");
                    return changed;
                };
                let known = self.bodies.find(&declared.of).is_some();
                if !known {
                    // It is in no layout any more, as a window dragged out of
                    // one is not.
                    changed = self.unplace(*id);
                }
                let Some((at, speed, outer)) = self.taken_over(pane, known, now) else {
                    return changed;
                };
                let angle = self.bodies.angle_of(&declared.of, now);
                (
                    size_of(outer),
                    State {
                        at,
                        speed,
                        angle,
                        ..State::default()
                    },
                )
            }
            Of::Group(name) => {
                if !self.groups.holds(name) {
                    tracing::warn!(name, "a body for a group nothing has declared");
                    return changed;
                }
                let Some(rect) = declared.rect.or_else(|| {
                    self.bodies
                        .find(&declared.of)
                        .and_then(|entry| entry.declared.rect)
                }) else {
                    tracing::warn!(name, "a group's body needs a `rect`, for where it is");
                    return changed;
                };
                let size = Vector::new(rect.w, rect.h);
                (
                    size,
                    State {
                        at: Vector::new(rect.x, rect.y) + size * 0.5,
                        ..State::default()
                    },
                )
            }
        };
        self.bodies.declare(declared, size, start, now);
        changed
    }

    /// Where a window's body begins: its middle as it is drawn now, and its
    /// speed, a glide it is on ending here. One coming in, or presented
    /// somewhere by a mode, goes on with that, and its body begins where it
    /// lives.
    fn taken_over(
        &self,
        pane: crate::pane::PaneId,
        known: bool,
        now: Duration,
    ) -> Option<(Vector, Vector, Rectangle<i32, Logical>)> {
        let pane = self.panes.get(pane)?;
        let outer = self.pane_outer(pane);
        let glide = (!known)
            .then(|| present::taken_over(pane, outer, now))
            .flatten();
        let (at, speed) = glide.map_or_else(
            || (middle_of(outer), Vector::ZERO),
            |((x, y), (dx, dy))| (Vector::new(x, y), Vector::new(dx, dy)),
        );
        Some((at, speed, outer))
    }

    /// Something else is to have a window: what its body had it doing is
    /// handed to a glide, so a placement that follows goes on from where it
    /// is drawn at the speed it has.
    /// `tests::real_client::reflow_on_close::bodies::a_placed_window_leaves_its_body_with_its_speed`.
    pub(super) fn leave_body(&mut self, id: u64, motion: AnimationSpec, now: Duration) {
        let of = Of::Window(id);
        if self.bodies.find(&of).is_none() {
            return;
        }
        self.bodies.advance(self.pointer_vector(), now);
        let Some((entry, state)) = self.bodies.remove(&of, now) else {
            return;
        };
        let angle = State {
            angle: entry.look.angle,
            ..State::default()
        };
        if let Some(pane) = self.panes.by_script_id(id) {
            if let Some(state) = &state {
                let outer = self.pane_outer(pane);
                let corner = state.at - entry.size * 0.5;
                let by = (
                    corner.x - f64::from(outer.loc.x),
                    corner.y - f64::from(outer.loc.y),
                );
                present::handed(pane, outer, by, (state.speed.x, state.speed.y), motion, now);
            }
            let client = pane.client().cloned();
            if let Some(client) = client {
                crate::input::grab::regrip(self, &client);
            }
        }
        self.stand_up(of, &state.unwrap_or(angle), Vector::ZERO, motion, now);
        self.redraw = true;
    }

    /// Take a body away: what it was the body of goes on as far as its speed
    /// takes it in the motion's time, and stops there upright. One whose
    /// window manager has gone stops on a monitor.
    /// `tests::real_client::reflow_on_close::bodies::a_body_taken_away_coasts_to_a_stop`.
    pub(super) fn end_body(&mut self, of: &Of, motion: AnimationSpec, kept: bool, now: Duration) {
        self.bodies.advance(self.pointer_vector(), now);
        self.redraw = true;
        let Some(entry) = self.bodies.find(of) else {
            return;
        };
        let state = entry.inside.then(|| self.bodies.state(entry)).flatten();
        let walls = self.bodies.walls(entry);
        let (size, from) = (entry.size, entry.from);
        match of {
            Of::Window(id) => {
                let Some(state) = state else {
                    self.leave_body(*id, motion, now);
                    return;
                };
                let corner = state.at + crate::bodies::coasts(state.speed, motion) - size * 0.5;
                let mut rect = Rect {
                    x: corner.x.round(),
                    y: corner.y.round(),
                    w: size.x,
                    h: size.y,
                };
                if let Some(walls) = walls {
                    rect.x = rect.x.min(walls.right - rect.w).max(walls.left);
                    rect.y = rect.y.min(walls.bottom - rect.h).max(walls.top);
                }
                if kept {
                    rect = self.on_a_monitor(rect);
                }
                self.place(*id, rect, motion, now, Standing::Free);
                // Placed where it already was, it was left by no placement.
                self.leave_body(*id, motion, now);
            }
            Of::Group(name) => {
                self.bodies.remove(of, now);
                self.groups.swing(name, None);
                let Some(state) = state else {
                    return;
                };
                let by = state.at - from;
                self.groups.land(
                    name,
                    (by.x, by.y),
                    (state.speed.x, state.speed.y),
                    crate::bodies::coasts(state.speed, motion),
                    motion,
                    now,
                );
                self.stand_up(of.clone(), &state, from, motion, now);
            }
        }
    }

    /// The same rectangle with its middle on the work area nearest to it.
    fn on_a_monitor(&self, rect: Rect) -> Rect {
        let middle = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        let off = |(x, y): (f64, f64)| (x - middle.0).hypot(y - middle.1);
        self.space
            .outputs()
            .filter_map(|output| self.work_area_on(output))
            .map(to_rect)
            .map(|area| {
                (
                    middle.0.clamp(area.x, area.x + area.w.max(0.0)),
                    middle.1.clamp(area.y, area.y + area.h.max(0.0)),
                )
            })
            .min_by(|a, b| off(*a).total_cmp(&off(*b)))
            .map_or(rect, |(x, y)| Rect {
                x: (rect.x + x - middle.0).round(),
                y: (rect.y + y - middle.1).round(),
                ..rect
            })
    }

    /// Add to a body's speed.
    pub(super) fn push_body(&mut self, of: &Of, speed: Vector, spin: f64, now: Duration) {
        self.bodies.advance(self.pointer_vector(), now);
        let Some((key, world)) = self
            .bodies
            .find(of)
            .filter(|entry| entry.inside)
            .map(|entry| (entry.key, entry.declared.world.clone()))
        else {
            return;
        };
        self.bodies.world_mut(&world).push(key, speed, spin, now);
        self.redraw = true;
    }

    /// Tell a window manager that listens what the bodies did since it was
    /// last told, all of it at once: once a pass.
    pub(crate) fn tell_bodies(&mut self) {
        if self.bodies.told.is_empty() {
            return;
        }
        let told = std::mem::take(&mut self.bodies.told);
        if !self.hears("bodies") {
            return;
        }
        let rest = |of: &Of| match of {
            Of::Window(id) => self
                .panes
                .by_script_id(*id)
                .map(|pane| to_rect(self.pane_outer(pane))),
            Of::Group(_) => self.bodies.find(of).and_then(|entry| {
                let at = self.bodies.state(entry)?.at - entry.size * 0.5;
                Some(Rect {
                    x: at.x,
                    y: at.y,
                    w: entry.size.x,
                    h: entry.size.y,
                })
            }),
        };
        let rows: Vec<_> = told
            .into_iter()
            .filter_map(|(of, did)| {
                let place = rest(&of)?;
                Some((of, did, place))
            })
            .collect();
        let snapshot = self.snapshot();
        let Some(scripts) = self.scripts.as_mut() else {
            return;
        };
        let outcome = scripts.bodies(rows, snapshot);
        self.apply(outcome);
    }
}
