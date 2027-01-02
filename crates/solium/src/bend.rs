//! What stands bent: a window as a ball, a menu as a drum, a panel curled at
//! an edge, for as long as the configuration says (`effects.bend`,
//! `crate::effect::bend`) and not only while something plays.
//!
//! A [`Bending`] is one part's: the geometry it is drawn through, and every
//! number of it on a spring of its own. How far it is bent goes from flat to
//! all of it and back, so nothing bends or unbends at once, and a number that
//! is given somewhere else to be, by the configuration, the wheel, a drag or
//! the pointer, is pulled there from where it is with the speed it has
//! (`tests::a_number_sent_elsewhere_keeps_its_place_and_its_speed`).
//! What is drawn from it is a mesh run again on the GPU and nothing else: the
//! picture on it is captured again only when its application draws.
//!
//! A window's is on its pane. Every other part's is here, in [`Parts`], with
//! the grid it was last drawn through. `crate::state::bends` says which part
//! has one, and hears what moves them; nothing is held and nothing asked with
//! no `effects.bend`.

pub(crate) mod draw;

use std::time::Duration;

use smithay::{
    backend::renderer::{gles::GlesTexture, utils::CommitCounter},
    reexports::wayland_server::backend::ObjectId,
};

use crate::{
    effect::{
        bend::{Bend, By, Drive},
        geometry::{Meshes, Params},
        host::EffectId,
        transitions::Spring,
    },
    present::Geometry,
    transition::{FIRST, Lag},
};

/// One number on its spring.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sprung {
    /// Where it is going, and how far off that it is.
    goal: f64,
    lag: Lag,
    /// How little of it is nothing: a thousandth of the way it was last sent.
    grain: f64,
}

impl Sprung {
    const fn at(goal: f64) -> Self {
        Self {
            goal,
            lag: Lag::NONE,
            grain: 1e-4,
        }
    }

    fn now(self) -> f64 {
        self.goal + self.lag.off
    }

    /// Send it to `goal`, from where it is and at the speed it has.
    fn send(&mut self, goal: f64) {
        if goal.to_bits() == self.goal.to_bits() {
            return;
        }
        self.lag.off = self.now() - goal;
        self.goal = goal;
        self.grain = (self.lag.off.abs() * 1e-3).max(1e-6);
    }

    /// Put it at `at`, moving at `speed`: under a hand.
    fn carry(&mut self, at: f64, speed: f64) {
        self.goal = at;
        self.lag = Lag { off: 0.0, speed };
        self.grain = self.grain.max(at.abs() * 1e-4);
    }

    /// `seconds` on; whether it still moves.
    fn step(&mut self, spring: Spring, seconds: f64) -> bool {
        if self.lag == Lag::NONE {
            return false;
        }
        self.lag = self.lag.after(spring, 0.0, seconds);
        let still = self.lag.off.abs() < self.grain
            && self.lag.speed.abs() < self.grain * spring.stiffness.sqrt();
        if still {
            self.lag = Lag::NONE;
        }
        !still
    }
}

/// A param something moves: which of the packed numbers, and by what.
#[derive(Clone, Debug)]
struct Driven {
    at: usize,
    /// What the configuration has it at, which it goes back to.
    base: f64,
    drive: Drive,
    /// What the wheel asked for past the `step` it rests at: a touchpad's
    /// pixels come to a whole one.
    /// `tests::a_touchpads_pixels_come_to_a_step`.
    left: f64,
}

impl Driven {
    fn within(&self, value: f64, size: (f64, f64)) -> f64 {
        let value = self
            .drive
            .least
            .map_or(value, |least| value.max(least.of(size)));
        self.drive
            .most
            .map_or(value, |most| value.min(most.of(size)))
    }

    /// Where it comes to rest when it is let go of at `value`.
    fn rests(&self, value: f64, size: (f64, f64)) -> f64 {
        let stepped = self
            .drive
            .step
            .map_or(value, |step| (value / step).round() * step);
        self.within(stepped, size)
    }
}

/// What a bend is made of besides its entry: its effect as bound.
#[derive(Clone, Debug)]
pub(crate) struct Made {
    /// At progress 1 and its params as configured.
    pub(crate) geometry: Geometry,
    /// The names of the packed numbers, in their order; a colour's are one
    /// name four times.
    pub(crate) names: Vec<String>,
    /// Whether its pixels read its own params, as a folder's own `frag` does.
    pub(crate) own_pixels: bool,
    /// The effect whose pixels its back is drawn through, and their params.
    pub(crate) back: Option<(EffectId, Params)>,
}

/// One part standing bent.
#[derive(Clone, Debug)]
pub(crate) struct Bending {
    bend: Bend,
    geometry: Geometry,
    own_pixels: bool,
    back: Option<(EffectId, Params)>,
    progress: Sprung,
    numbers: Vec<Sprung>,
    driven: Vec<Driven>,
    last: Option<Duration>,
    /// What the part's own size is, for a range that ends at it.
    size: (f64, f64),
    /// The hand that holds what of `driven` a hand moves.
    held: Option<Hand>,
    /// Whether the last step left all of it still.
    rested: bool,
}

/// How long a hand's way is measured over before it is a speed: a mouse of
/// eight thousand reports a second, or a burst of them read at once, has no
/// speed from one to the next.
const STROKE: Duration = Duration::from_millis(4);

/// A hand on a part: when it last moved, and how fast, in logical pixels a
/// second.
#[derive(Clone, Copy, Debug)]
struct Hand {
    last: Duration,
    speed: (f64, f64),
    /// How far it went since `from`, which is no speed yet.
    way: (f64, f64),
    from: Duration,
}

impl Hand {
    /// It went `way` by `now`.
    /// `tests::a_hands_speed_is_the_same_at_any_rate_it_reports`.
    fn moved(&mut self, way: (f64, f64), now: Duration) {
        self.last = now;
        self.way = (self.way.0 + way.0, self.way.1 + way.1);
        let passed = now.saturating_sub(self.from);
        if passed >= STROKE {
            // Half of what it was: one stroke is not the whole throw.
            let over = passed.as_secs_f64();
            self.speed = (
                (self.speed.0 + self.way.0 / over) / 2.0,
                (self.speed.1 + self.way.1 / over) / 2.0,
            );
            self.way = (0.0, 0.0);
            self.from = now;
        }
    }
}

impl Bending {
    pub(crate) fn new(bend: Bend, made: Made) -> Self {
        let mut progress = Sprung::at(1.0);
        if !bend.at_once {
            progress = Sprung::at(0.0);
            progress.send(1.0);
        }
        let mut new = Self {
            geometry: made.geometry,
            own_pixels: made.own_pixels,
            back: made.back,
            progress,
            numbers: made
                .geometry
                .params
                .as_slice()
                .iter()
                .map(|number| Sprung::at(f64::from(*number)))
                .collect(),
            driven: Vec::new(),
            last: None,
            size: (0.0, 0.0),
            held: None,
            rested: false,
            bend,
        };
        new.driven = new.drives(&made.names);
        new
    }

    fn drives(&self, names: &[String]) -> Vec<Driven> {
        self.bend
            .drives
            .iter()
            .filter_map(|drive| {
                let at = names.iter().position(|name| *name == drive.param)?;
                Some(Driven {
                    at,
                    base: f64::from(*self.geometry.params.as_slice().get(at)?),
                    drive: drive.clone(),
                    left: 0.0,
                })
            })
            .collect()
    }

    pub(crate) const fn bend(&self) -> &Bend {
        &self.bend
    }

    /// Whether `geometry`, of the effect of the same name, has as many
    /// numbers, so this one's can go to the other's: its folder may have been
    /// read again since.
    pub(crate) fn as_many(&self, geometry: &Geometry) -> bool {
        self.numbers.len() == geometry.params.as_slice().len()
    }

    pub(crate) const fn effect(&self) -> EffectId {
        self.geometry.effect
    }

    /// What its back is drawn through, when it is another effect's pixels.
    pub(crate) fn back(&self) -> Option<Geometry> {
        let (effect, pixels) = self.back?;
        self.geometry().map(|geometry| Geometry {
            effect,
            params: pixels,
            pixels,
            ..geometry
        })
    }

    /// Bent after all, if it was on its way back to flat.
    pub(crate) fn resume(&mut self) {
        self.progress.send(1.0);
    }

    /// The configuration's as it is now: every number nothing else moves is
    /// sent to what it says, and one it did not change stays where it was
    /// turned to.
    /// `tests::a_number_sent_elsewhere_keeps_its_place_and_its_speed`.
    pub(crate) fn configure(&mut self, bend: &Bend, made: Made) {
        self.progress.send(1.0);
        if *bend == self.bend && made.geometry == self.geometry {
            return;
        }
        let was: Vec<(usize, f64)> = self
            .driven
            .iter()
            .map(|driven| (driven.at, driven.base))
            .collect();
        self.bend = bend.clone();
        self.geometry = made.geometry;
        self.own_pixels = made.own_pixels;
        self.back = made.back;
        self.driven = self.drives(&made.names);
        let configured: Vec<f64> = made
            .geometry
            .params
            .as_slice()
            .iter()
            .map(|number| f64::from(*number))
            .collect();
        for (at, (sprung, to)) in self.numbers.iter_mut().zip(configured).enumerate() {
            let turned = self.driven.iter().any(|driven| driven.at == at)
                && was
                    .iter()
                    .any(|(each, base)| *each == at && base.to_bits() == to.to_bits());
            if !turned {
                sprung.send(to);
            }
        }
    }

    /// Nothing bends it any more: back to flat.
    pub(crate) fn unbend(&mut self) {
        self.progress.send(0.0);
    }

    /// Whether it has come back to flat, and nothing of it is left.
    pub(crate) fn over(&self) -> bool {
        self.progress.goal <= 0.0 && self.progress.lag == Lag::NONE
    }

    /// Move everything on to `now`, a pass's instant, for a part of `size`;
    /// whether anything still moves. Exact, so it is at the same place at
    /// 60 Hz and at 260. `tests::a_turn_is_the_same_at_any_rate`,
    /// `tests::a_turn_after_a_rest_begins_where_it_stood`.
    pub(crate) fn step(&mut self, now: Duration, size: (f64, f64)) -> bool {
        self.size = size;
        let moving = self.moves();
        let Some(last) = self.last.replace(now) else {
            return moving;
        };
        if !moving {
            self.rested = true;
            return false;
        }
        // Found still, it has been moving for about a frame, however long
        // ago the desktop last drew.
        let most = if self.rested { FIRST } else { FIRST * 12 };
        let seconds = now.saturating_sub(last).min(most).as_secs_f64();
        if seconds <= 0.0 {
            self.last = Some(last);
            return true;
        }
        let spring = self.bend.spring;
        let mut moves = self.progress.step(spring, seconds);
        let (held, driven) = (self.held.is_some(), &self.driven);
        for (at, number) in self.numbers.iter_mut().enumerate() {
            if !(held && in_hand(driven, at)) {
                moves |= number.step(spring, seconds);
            }
        }
        self.rested = !moves;
        moves
    }

    /// Whether anything of it is on its way. What a hand holds still is not,
    /// and the rest of it goes on while it does.
    /// `tests::a_part_at_rest_asks_for_nothing`,
    /// `tests::what_no_hand_holds_goes_on_under_one`.
    pub(crate) fn moves(&self) -> bool {
        self.progress.lag != Lag::NONE
            || self.numbers.iter().enumerate().any(|(at, number)| {
                number.lag != Lag::NONE && !(self.held.is_some() && in_hand(&self.driven, at))
            })
    }

    pub(crate) const fn bleed(&self) -> f64 {
        self.geometry.bleed
    }

    /// What it is drawn through now, or nothing while it is flat.
    pub(crate) fn geometry(&self) -> Option<Geometry> {
        let progress = self.progress.now();
        if progress <= 0.0 {
            return None;
        }
        let mut params = self.geometry.params;
        params.set(self.numbers.iter().map(|number| number.now()));
        Some(Geometry {
            progress,
            params,
            pixels: if self.own_pixels {
                params
            } else {
                self.geometry.pixels
            },
            ..self.geometry
        })
    }

    /// Turn what `by` turns with `held` held by `much` of its own measure, a
    /// notch or a pixel. Whether anything was. Past what `held` asks is no
    /// turn, so a plain wheel goes on to the application of a part turned
    /// with one modifier.
    pub(crate) fn turn(&mut self, by: By, held: crate::effect::bend::Held, much: f64) -> bool {
        let (numbers, size) = (&mut self.numbers, self.size);
        let mut turned = false;
        for driven in &mut self.driven {
            if driven.drive.by == by
                && driven.drive.with == held
                && let Some(number) = numbers.get_mut(driven.at)
            {
                let asked =
                    driven.within(number.goal + driven.left + much * driven.drive.per, size);
                let goal = driven.rests(asked, size);
                driven.left = asked - goal;
                number.send(goal);
                turned = true;
            }
        }
        turned
    }

    /// The step a key makes, back or on; whether it is a key of its own.
    pub(crate) fn key(&mut self, key: smithay::input::keyboard::Keysym) -> bool {
        let named = crate::effect::bend::key_named;
        let (numbers, size) = (&mut self.numbers, self.size);
        let mut turned = false;
        for driven in &self.driven {
            let Some((back, on)) = &driven.drive.keys else {
                continue;
            };
            let way = if named(back) == Some(key) {
                -1.0
            } else if named(on) == Some(key) {
                1.0
            } else {
                continue;
            };
            if let Some(number) = numbers.get_mut(driven.at) {
                number.send(driven.rests(number.goal + way * driven.drive.per, size));
                turned = true;
            }
        }
        turned
    }

    /// Whether a drag with `held` held turns it.
    pub(crate) fn dragged_with(&self, held: crate::effect::bend::Held) -> bool {
        self.driven
            .iter()
            .any(|driven| by_hand(driven.drive.by) && driven.drive.with == held)
    }

    /// A hand moved it by `way` logical pixels at `now`: it is there, and
    /// has the hand's speed for when it is let go of.
    /// `tests::a_throw_goes_on_at_the_hands_speed_and_lands_on_a_step`.
    pub(crate) fn drag(&mut self, way: (f64, f64), now: Duration) {
        let hand = self.held.get_or_insert_with(|| Hand {
            last: now,
            speed: (0.0, 0.0),
            way: (0.0, 0.0),
            from: now.saturating_sub(FIRST),
        });
        hand.moved(way, now);
        for driven in &self.driven {
            let (way, speed) = match driven.drive.by {
                By::DragX => (way.0, hand.speed.0),
                By::DragY => (way.1, hand.speed.1),
                _ => continue,
            };
            if let Some(number) = self.numbers.get_mut(driven.at) {
                let to = number.now() + way * driven.drive.per;
                let at = driven.within(to, self.size);
                // Against its end it goes nowhere, however the hand does.
                let free = (at - to).abs() < f64::EPSILON;
                number.carry(at, if free { speed * driven.drive.per } else { 0.0 });
            }
        }
    }

    /// Let go of it: it goes on at the speed it has, as far as its spring
    /// stops it without turning back, and rests there or at its `step`, and
    /// at its end if that is nearer, which it does not go past.
    /// `tests::a_throw_at_an_end_stops_there`.
    pub(crate) fn let_go(&mut self, now: Duration) {
        let Some(hand) = self.held.take() else {
            return;
        };
        let still = now.saturating_sub(hand.last) > Duration::from_millis(60);
        let glide = 2.0 / self.bend.spring.damping.max(1e-6);
        for driven in &self.driven {
            if by_hand(driven.drive.by)
                && let Some(number) = self.numbers.get_mut(driven.at)
            {
                if still {
                    number.lag.speed = 0.0;
                }
                let (at, speed) = (number.now(), number.lag.speed);
                let on = at + speed * glide;
                let rests = driven.rests(on, self.size);
                let speed = if (driven.within(on, self.size) - on).abs() > 0.0 {
                    (rests - at) / glide
                } else {
                    speed
                };
                number.send(rests);
                number.lag.speed = speed;
                number.grain = number.grain.max(speed.abs() * glide * 1e-3);
            }
        }
    }

    /// The pointer is at `at`, as shares of the part, or off it: what follows
    /// it is sent there, or back to what it is configured at.
    pub(crate) fn pointer(&mut self, at: Option<(f64, f64)>) {
        for driven in &self.driven {
            let share = match driven.drive.by {
                By::PointerX => at.map(|at| at.0),
                By::PointerY => at.map(|at| at.1),
                _ => continue,
            };
            let goal = match (share, driven.drive.least, driven.drive.most) {
                (Some(share), Some(least), Some(most)) => {
                    let (least, most) = (least.of(self.size), most.of(self.size));
                    least + (most - least) * share.clamp(0.0, 1.0)
                }
                _ => driven.base,
            };
            if let Some(number) = self.numbers.get_mut(driven.at) {
                number.send(goal);
            }
        }
    }

    /// Whether the pointer's place moves it.
    pub(crate) fn follows_pointer(&self) -> bool {
        self.driven
            .iter()
            .any(|driven| matches!(driven.drive.by, By::PointerX | By::PointerY))
    }
}

const fn by_hand(by: By) -> bool {
    matches!(by, By::DragX | By::DragY)
}

/// Whether the number at `at` is one a hand moves.
fn in_hand(driven: &[Driven], at: usize) -> bool {
    driven
        .iter()
        .any(|driven| driven.at == at && by_hand(driven.drive.by))
}

/// A part that is no window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    /// One menu, by its surface.
    Popup(ObjectId),
    /// A scripted surface's instance, by its monitor's name.
    Surface(crate::scripted::SurfaceId, String),
    LayerShell(ObjectId),
    Drag,
}

/// One of them, bent, and what it was last drawn through.
#[derive(Debug)]
pub(crate) struct Part {
    pub(crate) key: Key,
    pub(crate) bending: Bending,
    pub(crate) meshes: Meshes,
    /// A menu's or a layer surface's capture; the others have their own.
    pub(crate) scene: crate::keyed::Scene<GlesTexture>,
    /// Where it was drawn the last pass, for what the pointer is over.
    pub(crate) bent: Option<crate::ray::Bent>,
}

/// Every part that stands bent and is no window. Empty with none.
#[derive(Debug, Default)]
pub(crate) struct Parts(Vec<Part>);

impl Parts {
    pub(crate) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn get(&self, key: &Key) -> Option<&Part> {
        self.0.iter().find(|part| part.key == *key)
    }

    pub(crate) fn get_mut(&mut self, key: &Key) -> Option<&mut Part> {
        self.0.iter_mut().find(|part| part.key == *key)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Part> {
        self.0.iter()
    }

    pub(crate) fn begin(&mut self, key: Key, bending: Bending) {
        self.0.push(Part {
            key,
            bending,
            meshes: Meshes::default(),
            scene: crate::keyed::Scene::default(),
            bent: None,
        });
    }

    /// Keep those `wanted` says, and give back what the others held.
    pub(crate) fn keep(
        &mut self,
        mut wanted: impl FnMut(&Part) -> bool,
        pool: &mut crate::pool::Pool<GlesTexture>,
    ) {
        self.0.retain_mut(|part| {
            let kept = wanted(part);
            if !kept {
                part.scene.capture.release(pool);
            }
            kept
        });
    }

    pub(crate) fn capture_mut(
        &mut self,
        key: &Key,
    ) -> Option<&mut crate::keyed::Capture<crate::pool::Target<GlesTexture>>> {
        self.get_mut(key).map(|part| &mut part.scene.capture)
    }

    pub(crate) fn warp_commit(
        &mut self,
        key: &Key,
        shape: crate::render::Shape,
        redrawn: bool,
    ) -> CommitCounter {
        self.get_mut(key)
            .map(|part| part.scene.warp_commit(shape, redrawn))
            .unwrap_or_default()
    }
}

/// Every packed number's name, by `defaults`, an effect's params in the order
/// they are packed in.
pub(crate) fn names(defaults: &[(String, solium_effects::spec::Value)]) -> Vec<String> {
    use solium_effects::spec::Value;
    defaults
        .iter()
        .flat_map(|(name, value)| {
            let times = match value {
                Value::Number(_) | Value::Int(_) | Value::Bool(_) => 1,
                Value::Vec4(_) => 4,
                Value::Word(_) => 0,
            };
            std::iter::repeat_n(name.clone(), times)
        })
        .collect()
}

impl Params {
    /// The same number of numbers, each as `numbers` has it.
    fn set(&mut self, numbers: impl Iterator<Item = f64>) {
        #[expect(clippy::cast_possible_truncation, reason = "a shader's numbers")]
        for (held, number) in self.as_mut_slice().iter_mut().zip(numbers) {
            *held = number as f32;
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "a test fails loudly")]
mod tests {
    use std::time::Duration;

    use super::{Bending, Made};
    use crate::effect::{
        bend::{Bends, By, Held},
        geometry::Params,
        rules::{Facts, PartRef},
        settings::PresentFailed,
    };
    use crate::present::Geometry;

    /// Two params, `tilt` at 0 and `turn` at 10, `turn` driven as `lua` says.
    fn bending(lua: &str) -> Bending {
        let (bend, made) = of(lua, 10.0);
        Bending::new(bend, made)
    }

    fn of(lua: &str, turn: f32) -> (crate::effect::bend::Bend, Made) {
        let doc = crate::script::doc::tests::doc(&format!(
            r#"{{ {{ effect = "ball", at_once = true, spring = {{ stiffness = 100 }}, {lua} }} }}"#
        ));
        let bends = Bends::parse(&doc).expect("read");
        let bend = bends
            .of(PartRef::Pane, &Facts::default())
            .expect("bent")
            .clone();
        let made = Made {
            geometry: Geometry {
                progress: 1.0,
                params: Params::pack(&[0.0, turn], 32).expect("two"),
                ..Geometry::for_test(PresentFailed::Flat)
            },
            names: vec!["tilt".to_owned(), "turn".to_owned()],
            own_pixels: true,
            back: None,
        };
        (bend, made)
    }

    fn turn(bending: &Bending) -> f64 {
        f64::from(bending.geometry().expect("bent").params.as_slice()[1])
    }

    fn run(bending: &mut Bending, from: u64, to: u64, hz: u64) -> bool {
        let mut moves = false;
        for frame in 0..=((to - from) * hz / 1000) {
            moves = bending.step(
                Duration::from_millis(from) + Duration::from_micros(frame * 1_000_000 / hz),
                (800.0, 600.0),
            );
        }
        moves
    }

    #[test]
    fn a_part_at_rest_asks_for_nothing() {
        let mut bending = bending("");
        assert!(!run(&mut bending, 0, 100, 260) && !bending.moves());
        let drawn = bending.geometry();
        run(&mut bending, 100, 200, 260);
        assert_eq!(drawn, bending.geometry(), "and its mesh is the one it had");
    }

    #[test]
    fn a_part_bends_from_flat_and_back() {
        let (mut bend, made) = of("", 10.0);
        bend.at_once = false;
        let mut bending = Bending::new(bend, made);
        assert!(bending.geometry().is_none(), "flat as it begins");
        assert!(run(&mut bending, 0, 50, 260));
        let part_way = bending.geometry().expect("bending").progress;
        assert!(part_way > 0.0 && part_way < 1.0, "{part_way}");
        bending.unbend();
        bending.step(Duration::from_millis(50), (800.0, 600.0));
        let on = bending.geometry().expect("still bent").progress;
        assert!((on - part_way).abs() < 0.05, "{on} after {part_way}");
        assert!(!run(&mut bending, 50, 3000, 260) && bending.over());
        assert!(bending.geometry().is_none());
    }

    #[test]
    fn a_turn_is_the_same_at_any_rate() {
        let at = |hz| {
            let mut bending = bending(r#"drive = { turn = { by = "wheel", per = 30 } }"#);
            bending.step(Duration::ZERO, (800.0, 600.0));
            assert!(bending.turn(By::Wheel, Held::default(), 2.0));
            run(&mut bending, 0, 200, hz);
            turn(&bending)
        };
        let (slow, fast) = (at(50), at(250));
        assert!((slow - fast).abs() < 0.01, "{slow} {fast}");
        assert!(slow > 15.0 && slow < 70.0, "{slow} on the way to 70");
    }

    /// **Interrupted, it goes on from where it is at the speed it has**, and
    /// what was turned by hand is not turned back by a configuration that
    /// says the same of it.
    #[test]
    fn a_number_sent_elsewhere_keeps_its_place_and_its_speed() {
        let drive = r#"drive = { turn = { by = "wheel", per = 30 } }"#;
        let mut bending = bending(drive);
        bending.step(Duration::ZERO, (800.0, 600.0));
        bending.turn(By::Wheel, Held::default(), 1.0);
        run(&mut bending, 0, 80, 250);
        let (before, speed) = (turn(&bending), bending.numbers[1].lag.speed);
        bending.turn(By::Wheel, Held::default(), -2.0);
        assert!((turn(&bending) - before).abs() < 1e-4);
        assert!((bending.numbers[1].lag.speed - speed).abs() < 1e-9 && speed > 0.0);
        run(&mut bending, 80, 4000, 250);
        assert!((turn(&bending) + 20.0).abs() < 1e-3, "{}", turn(&bending));
        // The same said again: where it was turned to. Something else: there.
        let (bend, made) = of(drive, 10.0);
        bending.configure(&bend, made);
        assert!(!bending.moves());
        let (bend, made) = of(drive, 40.0);
        bending.configure(&bend, made);
        run(&mut bending, 4000, 8000, 250);
        assert!((turn(&bending) - 40.0).abs() < 1e-3, "{}", turn(&bending));
    }

    #[test]
    fn a_wheel_turns_between_its_ends_by_whole_steps_and_only_with_its_modifiers() {
        let mut bending = bending(
            r#"drive = { turn = { by = "wheel", with = "super", per = 7, step = 5, min = 0, max = "height" } }"#,
        );
        let logo = Held {
            logo: true,
            ..Held::default()
        };
        run(&mut bending, 0, 10, 250);
        assert!(!bending.turn(By::Wheel, Held::default(), 1.0));
        assert!(bending.turn(By::Wheel, logo, 1.0));
        assert!((bending.numbers[1].goal - 15.0).abs() < 1e-9);
        bending.turn(By::Wheel, logo, 1000.0);
        assert!((bending.numbers[1].goal - 600.0).abs() < 1e-9);
        bending.turn(By::Wheel, logo, -1000.0);
        assert!(bending.numbers[1].goal.abs() < 1e-9);
    }

    #[test]
    fn a_throw_goes_on_at_the_hands_speed_and_lands_on_a_step() {
        let mut bending = bending(r#"drive = { turn = { by = "drag_x", per = 0.5, step = 45 } }"#);
        run(&mut bending, 0, 10, 250);
        let mut at = 10;
        for _ in 0..20 {
            at += 4;
            bending.drag((8.0, 3.0), Duration::from_millis(at));
            bending.step(Duration::from_millis(at), (800.0, 600.0));
        }
        // Under the hand it is where the hand has it.
        assert!((turn(&bending) - 90.0).abs() < 1e-3, "{}", turn(&bending));
        bending.let_go(Duration::from_millis(at));
        let speed = bending.numbers[1].lag.speed;
        assert!((speed - 1000.0).abs() < 50.0, "{speed}");
        let mut last = turn(&bending);
        for frame in 1..=500 {
            bending.step(Duration::from_millis(at + frame * 4), (800.0, 600.0));
            let now = turn(&bending);
            assert!(now + 2.0 > last, "never thrown back: {last} then {now}");
            last = now;
        }
        assert!(
            last > 100.0 && (last / 45.0 - (last / 45.0).round()).abs() < 1e-3,
            "{last}"
        );
        assert!(!bending.moves());
    }

    /// **A throw at its end stops there**, and does not swing past it and
    /// back; nor does one begun against it go anywhere.
    #[test]
    fn a_throw_at_an_end_stops_there() {
        let mut bending =
            bending(r#"drive = { turn = { by = "drag_x", per = 1, min = -50, max = 50 } }"#);
        run(&mut bending, 0, 10, 250);
        for frame in 1..=10 {
            bending.drag((3.0, 0.0), Duration::from_millis(10 + frame * 4));
        }
        bending.let_go(Duration::from_millis(50));
        assert!(bending.numbers[1].lag.speed > 0.0, "it goes on");
        for frame in 1..=500 {
            bending.step(Duration::from_millis(50 + frame * 4), (800.0, 600.0));
            assert!(turn(&bending) <= 50.0 + 1e-3, "{}", turn(&bending));
        }
        assert!((turn(&bending) - 50.0).abs() < 1e-3 && !bending.moves());
        for frame in 1..=10 {
            bending.drag((9.0, 0.0), Duration::from_millis(3000 + frame * 4));
        }
        bending.let_go(Duration::from_millis(3040));
        assert!(!bending.moves(), "it is at its end");
    }

    /// **A hand's speed is the same at any rate it reports**, a thousand
    /// times a second or eight, one at a time or a frame's worth at once.
    #[test]
    fn a_hands_speed_is_the_same_at_any_rate_it_reports() {
        // A pixel a millisecond, for 40 ms.
        let thrown = |reports: u32, at_once: u32| {
            let mut bending = bending(r#"drive = { turn = { by = "drag_x", per = 1 } }"#);
            run(&mut bending, 0, 10, 250);
            for report in 1..=40 * reports {
                let read = report.div_ceil(at_once) * at_once;
                let now = Duration::from_millis(10) + Duration::from_millis(1) * read / reports;
                bending.drag((1.0 / f64::from(reports), 0.0), now);
            }
            bending.numbers[1].lag.speed
        };
        for (reports, at_once) in [(1, 1), (8, 1), (1, 4), (8, 32)] {
            let speed = thrown(reports, at_once);
            assert!(
                (speed - 1000.0).abs() < 30.0,
                "{reports} {at_once}: {speed}"
            );
        }
    }

    /// **A turn after a rest begins where it stood**: how long the desktop
    /// slept is no part of the way.
    #[test]
    fn a_turn_after_a_rest_begins_where_it_stood() {
        let mut bending = bending(r#"drive = { turn = { by = "wheel", per = 100 } }"#);
        run(&mut bending, 0, 20, 250);
        bending.turn(By::Wheel, Held::default(), 1.0);
        bending.step(Duration::from_secs(5), (800.0, 600.0));
        let first = turn(&bending) - 10.0;
        assert!(first > 0.0 && first < 1.0, "{first} of a hundred");
    }

    /// **A touchpad's pixels come to a step**, where each alone is less than
    /// half of one.
    #[test]
    fn a_touchpads_pixels_come_to_a_step() {
        let mut bending = bending(r#"drive = { turn = { by = "wheel", per = 30, step = 30 } }"#);
        for _ in 0..40 {
            bending.turn(By::Wheel, Held::default(), 0.1);
        }
        assert!((bending.numbers[1].goal - 120.0).abs() < 1e-9);
    }

    /// **What no hand holds goes on under one**: the pointer's own number is
    /// still pulled while the other is held.
    #[test]
    fn what_no_hand_holds_goes_on_under_one() {
        let mut bending = bending(
            r#"drive = { turn = { by = "drag_x", per = 1 }, tilt = { by = "wheel", per = 20 } }"#,
        );
        run(&mut bending, 0, 10, 250);
        bending.drag((5.0, 0.0), Duration::from_millis(12));
        assert!(!bending.moves(), "held still");
        bending.turn(By::Wheel, Held::default(), 1.0);
        assert!(bending.moves() && run(&mut bending, 12, 40, 250));
        run(&mut bending, 40, 3000, 250);
        assert!((bending.numbers[0].now() - 20.0).abs() < 1e-3 && !bending.moves());
    }

    #[test]
    fn the_pointers_place_is_followed_and_left() {
        let mut bending =
            bending(r#"drive = { turn = { by = "pointer_x", min = -20, max = 20 } }"#);
        assert!(bending.follows_pointer());
        run(&mut bending, 0, 10, 250);
        bending.pointer(Some((0.75, 0.0)));
        run(&mut bending, 10, 4000, 250);
        assert!((turn(&bending) - 10.0).abs() < 1e-3);
        bending.pointer(Some((0.0, 0.0)));
        run(&mut bending, 4000, 8000, 250);
        assert!((turn(&bending) + 20.0).abs() < 1e-3);
        bending.pointer(None);
        run(&mut bending, 8000, 12000, 250);
        assert!((turn(&bending) - 10.0).abs() < 1e-3);
    }
}
