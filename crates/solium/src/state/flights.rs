//! Which windows are on their way out of an item of a scene or back into it
//! (`crate::flight`), and what becomes of them: an opening that sets one
//! off, a closing or a minimizing that sends it back, each turned round where
//! it is, and the item and the window gone under it.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use smithay::backend::renderer::{element::Id, gles::GlesRenderer, utils::CommitCounter};
use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle};

use super::Solium;
use super::hit_test::Above;
use crate::body::{Body, Piece, Sheet};
use crate::flight::{Settings, Way, between, corner, lean, span};
use crate::pane::{Pane, PaneId};
use crate::qml::flight::{Lifted, window_end};
use crate::scripted::SurfaceId;

/// How long an item that is not found is waited for: a configuration loading
/// again builds its scenes anew, with the item where it was.
const MISSING: Duration = Duration::from_millis(250);

/// How many of an opening's first passes may have been waited for: those its
/// scenes, its capture and their buffers are made in, each of which can take
/// many frames.
const MAKING: u8 = 4;

/// The longest frame a monitor that does not say its rate is taken to have.
const FRAME: Duration = Duration::from_micros(16_667);

/// Everything there is of windows and the items they are.
#[derive(Debug, Default)]
pub(crate) struct Flights {
    pub(crate) settings: Settings,
    /// The thing each window is an end of (`window-morph`).
    names: BTreeMap<PaneId, String>,
    flying: BTreeMap<PaneId, Flight>,
    /// The windows that stand out of their item, which is not drawn
    /// meanwhile: its monitor, and its name.
    out: BTreeMap<PaneId, (String, String)>,
    /// The windows back in their item that are not gone yet: nothing of them
    /// is drawn.
    home: BTreeSet<PaneId>,
}

/// One window on its way.
#[derive(Debug)]
struct Flight {
    name: String,
    monitor: String,
    way: Way,
    /// The passes left in which no more than a `frame` of its monitor is
    /// counted however long one took, and when the last one was.
    making: u8,
    last: Duration,
    frame: Duration,
    /// How far its height is ahead (`Settings::lead`), as it set off.
    lead: f64,
    /// The scene the item is in and its area, when it was last found.
    scene: Option<(SurfaceId, Rectangle<i32, Logical>, f64)>,
    /// Where the item is, its corners, top-left first and clockwise, and how
    /// far they ease into its sides (`Solium.smoothing`).
    item: (Rectangle<f64, Logical>, [f64; 4], f64),
    found: Duration,
    /// Where the window rests, and how far from there it was drawn when that
    /// last changed: eased away, so that it never jumps.
    rests: Rectangle<f64, Logical>,
    slip: ([f64; 4], Duration),
    small: Vec<Lifted>,
    large: Vec<Lifted>,
    id: Id,
    commit: CommitCounter,
}

impl Flight {
    /// How far the window still is from where it rests, at `now`.
    fn slip(&self, now: Duration) -> [f64; 4] {
        let (slip, since) = self.slip;
        let left = (-now.saturating_sub(since).as_secs_f64() * 14.0).exp();
        slip.map(|each| {
            if (each * left).abs() < 0.01 {
                0.0
            } else {
                each * left
            }
        })
    }

    fn window(&self, now: Duration) -> Rectangle<f64, Logical> {
        let slip = self.slip(now);
        Rectangle::new(
            (self.rests.loc.x + slip[0], self.rests.loc.y + slip[1]).into(),
            (self.rests.size.w + slip[2], self.rests.size.h + slip[3]).into(),
        )
    }

    /// The window rests at `rect` from now on, and is drawn where it was.
    fn rest_at(&mut self, rect: Rectangle<f64, Logical>, now: Duration) {
        if rect == self.rests {
            return;
        }
        let was = self.window(now);
        self.rests = rect;
        self.slip = (
            [
                was.loc.x - rect.loc.x,
                was.loc.y - rect.loc.y,
                was.size.w - rect.size.w,
                was.size.h - rect.size.h,
            ],
            now,
        );
    }

    fn body(&self, now: Duration) -> Rectangle<f64, Logical> {
        between(self.item.0, self.window(now), self.way.way(), self.lead)
    }

    /// Go on to `now`. An opening's first passes make its pictures, and the
    /// time they take is not part of its way: it would be half way there in
    /// the first frame anybody sees.
    /// `tests::real_client::reflow_on_close::flights::a_slow_first_pass_takes_nothing_off_the_way`.
    fn step(&mut self, now: Duration) {
        if self.making > 0 {
            self.making -= 1;
            let late = now.saturating_sub(self.last).saturating_sub(self.frame);
            self.way.delay(late);
        }
        self.last = now;
        self.way.step(now);
    }

    /// Turned to go out, or back, from where it is. Every pass counts whole
    /// from here on: a close is timed by how long the way back takes.
    /// `tests::real_client::reflow_on_close::flights::one_turned_as_it_sets_off_is_back_when_it_said`.
    fn turn(&mut self, out: bool, takes: Duration, now: Duration) {
        self.step(now);
        self.making = 0;
        self.way = self.way.turned(out, takes, now);
    }

    /// Its corners at the window's `own`: top-left, top-right, bottom-left
    /// and bottom-right, in and out.
    fn radii(&self, own: [f64; 4], seen: f64, now: Duration) -> [f64; 4] {
        let way = self.way.way();
        let [tl, tr, br, bl] = self.item.1;
        let size = self.body(now).size;
        let whole = self.window(now).size;
        let [.., by] = crate::flight::window_lies((whole.w, whole.h), (size.w, size.h));
        let least = size.w.min(size.h) / 2.0;
        let at = |item, own| corner((item, own), by, way, seen).min(least);
        [
            at(tl, own[0]),
            at(tr, own[1]),
            at(bl, own[2]),
            at(br, own[3]),
        ]
    }

    /// How far its corners ease into its sides: the item's way out of it,
    /// and the window's arcs at the window.
    fn smoothing(&self) -> f64 {
        self.item.2 * (1.0 - self.way.way())
    }

    fn part<'a>(lifted: &'a [Lifted], name: &str) -> Option<&'a Lifted> {
        lifted.iter().find(|each| each.part == name)
    }
}

/// How long `output` shows a frame.
fn frame_on(output: &Output) -> Duration {
    output
        .current_mode()
        .and_then(|mode| u32::try_from(mode.refresh).ok())
        .filter(|rate| *rate > 0)
        .map_or(FRAME, |rate| {
            Duration::from_secs_f64(1e3 / f64::from(rate)).min(FRAME)
        })
}

impl Flights {
    /// `pane` is an end of the thing `name`.
    pub(super) fn name(&mut self, pane: PaneId, name: String) {
        self.names.insert(pane, name);
    }
}

impl Solium {
    /// `window-morph`: `id` is an end of the thing `name`, or of none.
    /// `tests::real_client::reflow_on_close::flights::a_window_comes_out_of_its_item_and_goes_back`.
    pub(crate) fn name_flight(&mut self, id: u64, name: Option<String>) {
        let Some(pane) = self.panes.by_script_id(id).map(Pane::id) else {
            return;
        };
        let name = name.filter(|name| !name.is_empty());
        // Out of one it is no longer an end of, which is then whole again.
        // `tests::real_client::reflow_on_close::flights::a_window_that_is_no_end_any_more_leaves_the_item_whole`.
        if let Some((monitor, held)) = self.flights.out.get(&pane).cloned()
            && name.as_ref() != Some(&held)
        {
            self.flights.out.remove(&pane);
            window_end(&monitor, &held, None, self.clock.now());
            self.redraw = true;
        }
        match name {
            Some(name) => {
                self.flights.names.insert(pane, name);
            }
            None => {
                self.flights.names.remove(&pane);
            }
        }
    }

    /// Where the item is the thing `name` is at on `output`: its scene, and
    /// the parts in it. The topmost scene that has one.
    fn flight_end(
        &mut self,
        name: &str,
        output: &Output,
    ) -> Option<(SurfaceId, Rectangle<i32, Logical>, Vec<String>)> {
        if !crate::scripted::builds_here() {
            return None;
        }
        let geometry = self.space.output_geometry(output)?;
        let primary = self.primary_output();
        self.surfaces.iter_mut().find_map(|surface| {
            let area = surface.area_on(output, geometry, primary.as_ref())?;
            let parts = surface.instance_mut(output)?.flight_parts(name)?;
            Some((surface.id(), area, parts))
        })
    }

    /// `pane` comes out of the item it is an end of, from where it is when it
    /// is on its way back. Whether it does: not with no such item on its
    /// monitor, or when another window is out of it.
    /// `tests::real_client::reflow_on_close::flights::a_window_comes_out_of_its_item_and_goes_back`,
    /// `tests::real_client::reflow_on_close::flights::a_flight_is_turned_round_where_it_is`.
    pub(super) fn fly_out(&mut self, pane: PaneId, now: Duration) -> bool {
        let takes = self.flights.settings.open;
        if let Some(flight) = self.flights.flying.get_mut(&pane) {
            flight.turn(true, takes, now);
            self.redraw = true;
            return true;
        }
        let Some(name) = self.flights.names.get(&pane).cloned() else {
            return false;
        };
        // One of the same name still on its way back, its client gone: this
        // one goes on from where it is.
        // `tests::real_client::reflow_on_close::flights::one_opened_again_goes_on_from_where_the_last_is`.
        let last = self
            .flights
            .flying
            .iter()
            .find(|(each, flight)| {
                flight.name == name && self.panes.get(**each).is_some_and(Pane::ghost)
            })
            .map(|(each, _)| *each);
        if let Some(last) = last
            && let Some(mut flight) = self.flights.flying.remove(&last)
        {
            self.put_back(last, &flight);
            self.panes.remove(last);
            flight.turn(true, takes, now);
            if let Some(rests) = self.pane_outer_of(pane) {
                flight.rest_at(rests.to_f64(), now);
            }
            self.flights.flying.insert(pane, flight);
            self.flights.home.remove(&pane);
            self.redraw = true;
            return true;
        }
        self.set_off(pane, name, Way::new(true, takes, now), now)
    }

    /// `pane` goes back into its item, from where it is. How long that takes;
    /// `None` when it cannot, and goes as any other window does.
    /// `tests::real_client::reflow_on_close::flights::a_window_comes_out_of_its_item_and_goes_back`.
    pub(super) fn fly_back(&mut self, pane: PaneId, now: Duration) -> Option<Duration> {
        let takes = self.flights.settings.back;
        if let Some(flight) = self.flights.flying.get_mut(&pane) {
            flight.turn(false, takes, now);
        } else {
            let name = self.flights.names.get(&pane)?.clone();
            // One that is not to be seen has nowhere to go back from.
            let held = self.panes.get(pane)?;
            let drawn = self.drawn_at(held, self.pane_outer(held), now);
            if !drawn.shows()
                || !self
                    .screens()
                    .iter()
                    .any(|screen| screen.to_f64().overlaps(drawn.rect))
                || !self.set_off(pane, name, Way::new(false, takes, now), now)
            {
                return None;
            }
            // From where it is drawn, which mid-glide is not where it rests.
            if let Some(flight) = self.flights.flying.get_mut(&pane) {
                let rests = flight.rests;
                flight.rests = drawn.rect;
                flight.rest_at(rests, now);
            }
        }
        self.redraw = true;
        let flight = self.flights.flying.get(&pane)?;
        Some(flight.way.left(span(flight.item.0, flight.rests), now))
    }

    fn set_off(&mut self, pane: PaneId, name: String, way: Way, now: Duration) -> bool {
        if self.programs.body_refused() || self.programs.warp_refused() {
            return false;
        }
        let Some(rests) = self.pane_outer_of(pane) else {
            return false;
        };
        // One that stands in space, or bent, is not where the body lands: it
        // would jump there.
        // `tests::real_client::reflow_on_close::flights::a_window_that_stands_in_space_opens_as_any_other`.
        if self.panes.get(pane).is_none_or(|held| {
            self.carried_at(held, rests, now).bends()
                || held
                    .bending()
                    .is_some_and(|bending| bending.geometry().is_some())
        }) {
            return false;
        }
        let Some(output) = self.output_of(rests) else {
            return false;
        };
        let monitor = output.name();
        let taken = self
            .flights
            .out
            .iter()
            .any(|(each, (on, held))| *each != pane && *on == monitor && *held == name)
            || self
                .flights
                .flying
                .values()
                .any(|each| each.monitor == monitor && each.name == name);
        if taken {
            return false;
        }
        let Some((surface, area, _)) = self.flight_end(&name, &output) else {
            return false;
        };
        tracing::debug!(
            pane = pane.get(),
            thing = name,
            out = way.out,
            "a window and an item of a scene are one body from here"
        );
        let scale = output.current_scale().fractional_scale();
        self.flights.out.remove(&pane);
        self.flights.home.remove(&pane);
        let lead = self.flights.settings.lead;
        self.flights.flying.insert(
            pane,
            Flight {
                name,
                monitor,
                way,
                // The way back is from a window that is there already.
                making: if way.out { MAKING } else { 0 },
                last: now,
                frame: frame_on(&output),
                lead,
                scene: Some((surface, area, scale)),
                item: (Rectangle::default(), [0.0; 4], 0.0),
                found: now,
                rests: rests.to_f64(),
                slip: ([0.0; 4], now),
                small: Vec::new(),
                large: Vec::new(),
                id: Id::new(),
                commit: CommitCounter::default(),
            },
        );
        self.place_flight(pane, now);
        self.redraw = true;
        true
    }

    /// Where both ends of one flight are now, each lifted out of its scene.
    fn place_flight(&mut self, pane: PaneId, now: Duration) {
        let Some(mut flight) = self.flights.flying.remove(&pane) else {
            return;
        };
        if let Some(rests) = self.pane_outer_of(pane) {
            // What a hand or its body moves, it is taken along with, and not
            // eased after: that is a movement already.
            // `tests::real_client::reflow_on_close::flights::a_window_that_falls_as_it_comes_out_is_followed`.
            if self.led(pane) {
                flight.rests = rests.to_f64();
            } else {
                flight.rest_at(rests.to_f64(), now);
            }
        }
        let way = flight.way.way();
        window_end(&flight.monitor, &flight.name, Some((way, true)), now);
        let output = self
            .space
            .outputs()
            .find(|output| output.name() == flight.monitor)
            .cloned();
        let small = output
            .as_ref()
            .and_then(|output| self.flight_end(&flight.name, output));
        let hosts = self.panes.get(pane).is_some_and(Pane::hosts);
        let scene = self
            .panes
            .get_mut(pane)
            .filter(|_| hosts)
            .and_then(Pane::scene_mut);
        let mut parts = Vec::new();
        if let Some(scene) = scene {
            scene.set_way(way, true);
            if let (Some((.., small)), Some(large)) = (&small, scene.flight_parts("")) {
                parts.extend(small.iter().filter(|part| large.contains(part)).cloned());
            }
        }
        if let (Some((surface, area, _)), Some(output)) = (small, &output) {
            let scale = output.current_scale().fractional_scale();
            flight.scene = Some((surface, area, scale));
            let lifted = self
                .surfaces
                .get_mut(surface)
                .and_then(|surface| surface.instance_mut(output))
                .map(|scene| scene.lift((&flight.name, &parts), area.size, scale))
                .unwrap_or_default();
            if let Some(item) = Flight::part(&lifted, "") {
                let corner = area.loc.to_f64() + item.rect.loc;
                flight.item = (
                    Rectangle::new(corner, item.rect.size),
                    item.radii,
                    item.smoothing,
                );
                flight.found = now;
            }
            flight.small = lifted;
        } else {
            flight.scene = None;
            flight.small.clear();
        }
        if hosts
            && let Some(part) = crate::render::hosted_part(self, pane)
            && let Some(outer) = self.pane_outer_of(pane)
        {
            let scale = self.scale_of(outer);
            flight.large = self
                .panes
                .get_mut(pane)
                .and_then(Pane::scene_mut)
                .map(|scene| scene.lift(("", &parts), part.size, scale))
                .unwrap_or_default();
        }
        flight.commit.increment();
        self.flights.flying.insert(pane, flight);
    }

    /// Whether `pane` moves by itself, or in a hand.
    fn led(&self, pane: PaneId) -> bool {
        self.bodies.drags(pane.get())
            || self.panes.get(pane).is_some_and(|held| {
                self.moves
                    .iter()
                    .any(|moving| held.client() == Some(moving.window()) && !moving.over())
            })
    }

    /// Both ends of a flight that is over in their own places.
    fn put_back(&mut self, pane: PaneId, flight: &Flight) {
        let output = self
            .space
            .outputs()
            .find(|output| output.name() == flight.monitor)
            .cloned();
        if let (Some((surface, ..)), Some(output)) = (flight.scene, output)
            && let Some(scene) = self
                .surfaces
                .get_mut(surface)
                .and_then(|surface| surface.instance_mut(&output))
        {
            scene.put_back();
        }
        if let Some(scene) = self
            .panes
            .get_mut(pane)
            .filter(|held| held.hosts())
            .and_then(Pane::scene_mut)
        {
            scene.put_back();
            scene.set_way(if flight.way.out { 1.0 } else { 0.0 }, false);
        }
    }

    /// Every flight on to `now`, the pass's instant, once the tick has moved
    /// the items. With no window an end of anything this is one comparison.
    /// `tests::real_client::reflow_on_close::flights::a_window_comes_out_of_its_item_and_goes_back`.
    pub(crate) fn fly(&mut self, now: Duration) {
        let gone: Vec<PaneId> = self
            .flights
            .names
            .keys()
            .chain(self.flights.out.keys())
            .chain(&self.flights.home)
            .filter(|pane| self.panes.get(**pane).is_none())
            .copied()
            .collect();
        for pane in gone {
            self.flights.names.remove(&pane);
            self.flights.home.remove(&pane);
            if let Some((monitor, name)) = self.flights.out.remove(&pane) {
                window_end(&monitor, &name, None, now);
            }
        }
        let flying: Vec<PaneId> = self.flights.flying.keys().copied().collect();
        for pane in flying {
            self.redraw = true;
            let there = self.panes.get(pane).is_some();
            if there {
                if let Some(flight) = self.flights.flying.get_mut(&pane) {
                    flight.step(now);
                }
                self.place_flight(pane, now);
            }
            let over = self.flights.flying.get(&pane).is_some_and(|flight| {
                let whole = flight.way.over(span(flight.item.0, flight.window(now)));
                let settled = !flight.way.out || flight.slip(now) == [0.0; 4];
                // With the monitor gone there is nowhere to fly.
                let nowhere = !self
                    .space
                    .outputs()
                    .any(|output| output.name() == flight.monitor);
                nowhere || (whole && settled)
            });
            if there && !over {
                continue;
            }
            let Some(flight) = self.flights.flying.remove(&pane) else {
                continue;
            };
            self.put_back(pane, &flight);
            tracing::debug!(
                pane = pane.get(),
                thing = flight.name,
                out = flight.way.out,
                there,
                "a window has come to the end of its way"
            );
            let (monitor, name) = (flight.monitor, flight.name);
            if there && flight.way.out {
                window_end(&monitor, &name, Some((1.0, false)), now);
                self.flights.out.insert(pane, (monitor, name));
            } else {
                window_end(&monitor, &name, None, now);
                if there {
                    self.flights.home.insert(pane);
                }
            }
        }
    }

    /// Whether `pane` is drawn as a body this frame.
    pub(crate) fn flies(&self, pane: PaneId) -> bool {
        self.flights.flying.contains_key(&pane)
    }

    /// Whether `pane` is on its way into its item to be put away there.
    pub(super) fn goes_home(&self, pane: PaneId) -> bool {
        self.flights
            .flying
            .get(&pane)
            .is_some_and(|flight| !flight.way.out)
            && self.panes.get(pane).is_some_and(Pane::minimized)
    }

    /// Whether `pane` is back in its item, and nothing of it is drawn.
    pub(crate) fn is_home(&self, pane: PaneId) -> bool {
        self.flights.home.contains(&pane)
    }

    /// It is to be drawn again, by an ordinary way back.
    pub(super) fn leave_home(&mut self, pane: PaneId) {
        self.flights.home.remove(&pane);
    }

    /// The frame `pane`'s body is drawn with, for as long as it flies.
    pub(crate) fn flight_frame(
        &self,
        pane: PaneId,
        now: Duration,
    ) -> Option<crate::present::Frame> {
        let flight = self.flights.flying.get(&pane)?;
        // Asked where it is going, one on its way out is the window it is
        // about to be: the pointer a key takes along goes there, and not to
        // the item the window has only just left.
        // `tests::real_client::reflow_on_close::flights::a_window_on_its_way_out_is_headed_for_its_place`.
        let ahead = now.saturating_sub(flight.last);
        if flight.way.out && ahead >= super::workspaces::SETTLED / 2 {
            return None;
        }
        let body = flight.body(now);
        let mut frame = crate::present::Frame::real(Rectangle::default());
        frame.rect = body;
        frame.matrix = lean(
            &self.flights.settings,
            body,
            flight.item.0,
            flight.way.way(),
        );
        // As far as its body has turned where it is whole, and upright as the
        // item is.
        // `tests::real_client::reflow_on_close::flights::a_window_that_falls_as_it_comes_out_is_followed`.
        let turned = self.bodies.turn_of(pane.get(), now) * flight.way.way();
        if turned != 0.0 {
            #[expect(clippy::cast_possible_truncation, reason = "an angle, given to GL")]
            let turned = crate::mat4::Mat4::rotate_z(turned as f32);
            frame.matrix = frame.matrix.then(turned);
        }
        // The item gone for good, and nothing to go back into: it fades
        // where it is.
        // `tests::real_client::reflow_on_close::flights::with_the_item_gone_the_window_fades_on_its_way_back`.
        if !flight.way.out && now.saturating_sub(flight.found) > MISSING {
            #[expect(clippy::cast_possible_truncation, reason = "an opacity")]
            let opacity = crate::flight::eased(0.0, 0.5, flight.way.way()) as f32;
            frame.opacity = opacity;
        }
        Some(frame)
    }

    /// The corners `pane`'s body has, in the order a mask takes them.
    pub(crate) fn flight_radii(&self, pane: PaneId, now: Duration) -> Option<[f64; 4]> {
        let flight = self.flights.flying.get(&pane)?;
        let seen = self.flights.settings.blend.0;
        Some(flight.radii(crate::render::pane_radii(self, pane), seen, now))
    }

    /// How far those corners ease into the sides.
    /// `tests::real_client::reflow_on_close::flights::a_window_comes_out_of_its_item_and_goes_back`.
    #[cfg(test)]
    pub(crate) fn flight_smoothing(&self, pane: PaneId) -> Option<f64> {
        self.flights.flying.get(&pane).map(Flight::smoothing)
    }

    /// Every body this pass draws, from what its window was captured as.
    /// Between frames, since a scene may be drawn for it.
    pub(crate) fn bodies(
        &mut self,
        renderer: &mut GlesRenderer,
        now: Duration,
        mut captured: impl FnMut(
            PaneId,
        ) -> Option<(
            smithay::backend::renderer::gles::GlesTexture,
            crate::warp::UnitRect,
            Vec<crate::effect::beneath::Under>,
        )>,
    ) -> Vec<(PaneId, Body)> {
        if self.flights.flying.is_empty() {
            return Vec::new();
        }
        let Some(program) = self.programs.body(renderer) else {
            return Vec::new();
        };
        let panes: Vec<PaneId> = self.flights.flying.keys().copied().collect();
        let mut bodies = Vec::new();
        for pane in panes {
            let (Some(frame), Some(radii), Some(outer)) = (
                self.flight_frame(pane, now),
                self.flight_radii(pane, now),
                self.pane_outer_of(pane),
            ) else {
                continue;
            };
            let pane_radii = crate::render::pane_radii(self, pane);
            let hosted = crate::render::hosted_part(self, pane);
            let scale = self.scale_of(outer);
            let Some(flight) = self.flights.flying.get(&pane) else {
                continue;
            };
            let (scene, monitor) = (flight.scene, flight.monitor.clone());
            let output = self
                .space
                .outputs()
                .find(|output| output.name() == monitor)
                .cloned();
            let small = scene.zip(output).and_then(|((surface, area, at), output)| {
                let scene = self.surfaces.get_mut(surface)?.instance_mut(&output)?;
                let (texture, size) = scene.picture(renderer, area.size, at)?;
                Some((
                    Sheet {
                        texture,
                        size,
                        scale: at,
                    },
                    area,
                ))
            });
            let large = hosted.and_then(|part| {
                let scene = self.panes.get_mut(pane)?.scene_mut()?;
                let (texture, size) = scene.picture(renderer, part.size, scale)?;
                Some((
                    Sheet {
                        texture,
                        size,
                        scale,
                    },
                    part,
                ))
            });
            let Some(flight) = self.flights.flying.get(&pane) else {
                continue;
            };
            let corner =
                Flight::part(&flight.small, "").map_or_else(Point::default, |item| item.rect.loc);
            let parts = match (&small, &large) {
                (Some((small, _)), Some((large, part))) => flight
                    .small
                    .iter()
                    .filter(|each| !each.part.is_empty())
                    .filter_map(|from| {
                        let to = Flight::part(&flight.large, &from.part)?;
                        let piece = |lifted: &Lifted, at: Point<f64, Logical>| Piece {
                            at: Rectangle::new(lifted.rect.loc + at, lifted.rect.size),
                            lifted: lifted.clone(),
                        };
                        Some((
                            piece(from, Point::default() - corner),
                            small.clone(),
                            piece(to, part.loc.to_f64()),
                            large.clone(),
                        ))
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let item = small
                .and_then(|(sheet, _)| Some((sheet, Flight::part(&flight.small, "")?.clone())));
            bodies.push((
                pane,
                Body {
                    id: flight.id.clone(),
                    commit: flight.commit,
                    program,
                    way: flight.way.way(),
                    blend: self.flights.settings.blend,
                    whole: self.flights.settings.whole,
                    lead: flight.lead,
                    rect: frame.rect,
                    radii,
                    smoothing: flight.smoothing(),
                    matrix: frame.matrix,
                    opacity: frame.opacity,
                    pane: (f64::from(outer.size.w), f64::from(outer.size.h)),
                    pane_radii,
                    capture: captured(pane),
                    item,
                    hosts: self.panes.get(pane).is_some_and(Pane::hosts),
                    parts,
                },
            ));
        }
        bodies
    }

    /// Where a point on the screen is on a window that flies, in `drawn`'s
    /// rectangle as [`Self::touched`] answers, `None` off the body or
    /// while it is nearer its item; the outer `None` when it does not fly.
    /// `tests::real_client::reflow_on_close::flights::a_press_in_flight_lands_on_the_nearer_end`.
    pub(super) fn through_flight(
        &self,
        pane: PaneId,
        drawn: &crate::present::Frame,
        location: Point<f64, Logical>,
    ) -> Option<Option<Point<f64, Logical>>> {
        let flight = self.flights.flying.get(&pane)?;
        let on_it = || {
            if flight.way.way() < 0.5 {
                return None;
            }
            let (u, v) = on_body(drawn, location)?;
            let outer = self.pane_outer_of(pane)?.size.to_f64();
            let size = drawn.rect.size;
            let [x, y, by] = crate::flight::window_lies((outer.w, outer.h), (size.w, size.h));
            Some(
                (
                    drawn.rect.loc.x + (u * size.w - x) / by / outer.w.max(1.0) * size.w,
                    drawn.rect.loc.y + (v * size.h - y) / by / outer.h.max(1.0) * size.h,
                )
                    .into(),
            )
        };
        Some(on_it())
    }

    /// The item a body at `location` is nearer to than to its window: its
    /// scene, with its area moved so that the point is the item's middle.
    /// `tests::real_client::reflow_on_close::flights::a_press_in_flight_lands_on_the_nearer_end`.
    pub(super) fn item_flying_at(
        &self,
        output: &Output,
        location: Point<f64, Logical>,
        now: Duration,
    ) -> Option<Above> {
        self.flights.flying.iter().find_map(|(pane, flight)| {
            let (surface, area, _) = flight.scene?;
            if flight.monitor != output.name() || flight.way.way() >= 0.5 {
                return None;
            }
            on_body(&self.flight_frame(*pane, now)?, location)?;
            let item = flight.item.0;
            let middle = item.loc + item.size.to_point().downscale(2.0);
            let moved = (location - middle).to_i32_round();
            Some(Above::Script(
                output.clone(),
                surface,
                Rectangle::new(area.loc + moved, area.size),
            ))
        })
    }
}

/// Where on a body, 0 to 1 each way, the point drawn at `location` is.
fn on_body(frame: &crate::present::Frame, location: Point<f64, Logical>) -> Option<(f64, f64)> {
    crate::warp::mesh_part(
        frame.rect,
        crate::warp::UnitRect::WHOLE,
        frame.matrix,
        frame.pivot,
        1.0,
    )?
    .touched((location.x, location.y))
    .map(|on| on.uv)
}
