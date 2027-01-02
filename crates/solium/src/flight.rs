//! A window on its way out of an item of a scene, or back into it: a player
//! that opens out of the bar's music widget, an application out of its icon.
//!
//! The two are one **body** from the first frame to the last: one rectangle
//! with its corners, whose place, size and corners go from the item's to the
//! window's, leaning a little as it goes. The pictures of both lie in it,
//! each at the body's width and its own proportions, and blend for a short
//! while near the item. What both name (`Solium.morph.part`) is one thing
//! that goes from its place in the one to its place in the other.
//!
//! What is here is the sums: where on its way a flight is, and where that
//! puts everything. What flies and when is `state::flights`, and the drawing
//! `crate::body`.

use std::time::Duration;

use smithay::utils::{Logical, Rectangle};
use solium_animation::Spring;

use crate::mat4::Mat4;
use crate::qml::flight::Fit;

/// `config.morph`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    /// How long the way out of the item takes, and the way back.
    pub(crate) open: Duration,
    pub(crate) back: Duration,
    /// Between which shares of the way the pictures blend, 0 at the item.
    pub(crate) blend: (f64, f64),
    /// Where between those two the item's is wholly there, over the window's:
    /// half way when it is not said.
    pub(crate) whole: Option<f64>,
    /// How far it leans half way, in degrees, and from how far it is seen.
    pub(crate) tilt: f64,
    pub(crate) perspective: f64,
    /// How far its height is ahead of its width on the way, 0 to 1.
    pub(crate) lead: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            open: Duration::from_millis(380),
            back: Duration::from_millis(280),
            blend: (0.12, 0.4),
            whole: None,
            tilt: 16.0,
            perspective: 1400.0,
            lead: 0.5,
        }
    }
}

/// How near its end, in pixels, and how slow, in pixels a second, a flight
/// is over: less than one step of one pixel's brightness.
const NEAR: f64 = 0.02;
const SLOW: f64 = 2.0;

/// Where on its way a body is: 0 at the item, 1 at the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Way {
    /// Whether it is on its way to the window.
    pub(crate) out: bool,
    /// How near its end it was when it set off, 0 to 1, and how fast it was
    /// going there, in ways a second.
    from: f64,
    thrown: f64,
    since: Duration,
    /// How long it takes, all but the last fiftieth.
    takes: Duration,
    /// Where it was last seen, as `from` and `thrown` are.
    at: f64,
    speed: f64,
}

impl Way {
    /// Setting off from one end to the other.
    pub(crate) const fn new(out: bool, takes: Duration, now: Duration) -> Self {
        Self {
            out,
            from: 0.0,
            thrown: 0.0,
            since: now,
            takes,
            at: 0.0,
            speed: 0.0,
        }
    }

    /// It set off `by` later than it did: time that was not seen.
    pub(crate) const fn delay(&mut self, by: Duration) {
        self.since = self.since.saturating_add(by);
    }

    /// Turned round, or not, where it is at `now`, at the speed it has.
    /// `tests::a_flight_turned_round_goes_on_from_where_it_is_at_its_speed`.
    pub(crate) fn turned(mut self, out: bool, takes: Duration, now: Duration) -> Self {
        self.step(now);
        if out == self.out {
            return self;
        }
        Self {
            out,
            from: 1.0 - self.at,
            thrown: -self.speed,
            since: now,
            takes,
            at: 1.0 - self.at,
            speed: -self.speed,
        }
    }

    /// A spring that neither passes its end nor lingers, as quick as
    /// `takes` says: what is left of the way is a fiftieth by then.
    fn spring(&self) -> Spring {
        let quick = 5.834 / self.takes.as_secs_f64().max(1e-3);
        Spring {
            stiffness: quick * quick,
            damping: 2.0 * quick,
            mass: 1.0,
            initial_velocity: 0.0,
            ..Spring::default()
        }
    }

    fn seen(&self, seconds: f64) -> (f64, f64) {
        crate::qml::along(&self.spring(), self.from, self.thrown, seconds)
    }

    /// Go on to `now`.
    pub(crate) fn step(&mut self, now: Duration) {
        (self.at, self.speed) = self.seen(now.saturating_sub(self.since).as_secs_f64());
    }

    /// How much of the way to the window it has behind it.
    pub(crate) fn way(&self) -> f64 {
        let at = self.at.clamp(0.0, 1.0);
        if self.out { at } else { 1.0 - at }
    }

    /// Whether it is as good as there, its way being `span` pixels long.
    pub(crate) fn over(&self, span: f64) -> bool {
        (1.0 - self.at).abs() * span < NEAR && self.speed.abs() * span < SLOW
    }

    /// How long from `now` until it is over.
    /// `tests::a_flight_is_over_when_it_said_it_would_be`.
    pub(crate) fn left(&self, span: f64, now: Duration) -> Duration {
        /// A flight's frames are finer than this.
        const STEP: Duration = Duration::from_millis(2);
        const MOST: Duration = Duration::from_secs(30);
        let mut ahead = *self;
        let mut at = now;
        while at < now + MOST {
            ahead.step(at);
            if ahead.over(span) {
                break;
            }
            at += STEP;
        }
        at.saturating_sub(now)
    }
}

pub(crate) fn mix(from: f64, to: f64, way: f64) -> f64 {
    from + (to - from) * way
}

/// 0 up to `from`, 1 from `to` on, and eased between them.
pub(crate) fn eased(from: f64, to: f64, at: f64) -> f64 {
    let share = ((at - from) / (to - from).max(1e-9)).clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// A rectangle part of the way from one to another, the upper and the lower
/// edge ahead of the other two by `lead`: what stands beside a picture in the
/// one and beneath it in the other is soon beneath it. What is inside both is
/// inside all between.
/// `tests::what_is_inside_both_ends_is_inside_all_between`.
pub(crate) fn between(
    from: Rectangle<f64, Logical>,
    to: Rectangle<f64, Logical>,
    way: f64,
    lead: f64,
) -> Rectangle<f64, Logical> {
    let down = way + lead * way * (1.0 - way);
    Rectangle::new(
        (
            mix(from.loc.x, to.loc.x, way),
            mix(from.loc.y, to.loc.y, down),
        )
            .into(),
        (
            mix(from.size.w, to.size.w, way).max(0.0),
            mix(from.size.h, to.size.h, down).max(0.0),
        )
            .into(),
    )
}

/// How far a flight moves anything, in pixels.
pub(crate) fn span(from: Rectangle<f64, Logical>, to: Rectangle<f64, Logical>) -> f64 {
    let far = |rect: Rectangle<f64, Logical>| (rect.loc.x + rect.size.w, rect.loc.y + rect.size.h);
    let (a, b) = (far(from), far(to));
    [
        to.loc.x - from.loc.x,
        to.loc.y - from.loc.y,
        b.0 - a.0,
        b.1 - a.1,
    ]
    .into_iter()
    .fold(1.0, |most, each| most.max(each.abs()))
}

/// How the body leans at `way`: its side nearer the item away from the
/// viewer, most half way, and not at all at either end.
/// `tests::it_leans_toward_the_item_and_is_flat_at_both_ends`.
#[expect(clippy::cast_possible_truncation, reason = "an angle, given to GL")]
pub(crate) fn lean(
    settings: &Settings,
    body: Rectangle<f64, Logical>,
    item: Rectangle<f64, Logical>,
    way: f64,
) -> Mat4 {
    let centre = |rect: Rectangle<f64, Logical>| {
        (
            rect.loc.x + rect.size.w / 2.0,
            rect.loc.y + rect.size.h / 2.0,
        )
    };
    let (at, to) = (centre(body), centre(item));
    let (x, y) = (to.0 - at.0, to.1 - at.1);
    let far = x.hypot(y);
    let angle = settings.tilt.to_radians() * 4.0 * way * (1.0 - way);
    if angle.abs() < 1e-6 || far < 1e-6 {
        return Mat4::IDENTITY;
    }
    Mat4::rotate_x((-angle * y / far) as f32)
        .then(Mat4::rotate_y((angle * x / far) as f32))
        .then(Mat4::perspective(settings.perspective as f32))
}

/// How much is drawn of the window's picture and of the item's at `way`: the
/// item's comes over the window's first and then the window's goes from under
/// it, so the body is never half of either over nothing.
/// `tests::the_pictures_blend_near_the_item_and_never_over_nothing`.
pub(crate) fn blend((from, to): (f64, f64), whole: Option<f64>, way: f64) -> (f64, f64) {
    let middle = whole.map_or(f64::midpoint(from, to), |whole| whole.clamp(from, to));
    (eased(from, middle, way), 1.0 - eased(middle, to, way))
}

/// Where a picture of `size` lies in a place: its corner, and how many times
/// its size it is drawn each way.
/// `tests::a_picture_lies_in_its_place_by_its_fit`.
pub(crate) fn lies(fit: Fit, size: (f64, f64), place: (f64, f64)) -> [f64; 4] {
    let (w, h) = (size.0.max(1e-3), size.1.max(1e-3));
    let (across, down) = (place.0 / w, place.1 / h);
    match fit {
        Fit::Stretch => [0.0, 0.0, across, down],
        Fit::Start => [0.0, 0.0, down, down],
        Fit::Cover => {
            let by = across.max(down);
            [(place.0 - w * by) / 2.0, (place.1 - h * by) / 2.0, by, by]
        }
    }
}

/// The item's picture in the body: to its width, from its top, or about its
/// middle when it is higher than the body.
pub(crate) fn item_lies(size: (f64, f64), body: (f64, f64)) -> [f64; 4] {
    let by = body.0 / size.0.max(1e-3);
    let over = (body.1 - size.1 * by).min(0.0);
    [0.0, over / 2.0, by, by]
}

/// An item's picture in the body of an application's window, which has none of
/// its parts: about the middle, and at no more than `GROWN` times its size, so
/// that it is sharp as it comes up over the window.
/// `tests::an_item_comes_up_in_the_middle_of_an_application`.
pub(crate) fn item_within(size: (f64, f64), body: (f64, f64), way: f64) -> [f64; 4] {
    const GROWN: f64 = 1.5;
    let by = mix(1.0, GROWN, way);
    [
        (body.0 - size.0 * by) / 2.0,
        (body.1 - size.1 * by) / 2.0,
        by,
        by,
    ]
}

/// The window's picture in the body: to its width from its top, cut by the
/// body at the bottom, and wider only where it would end above that.
pub(crate) fn window_lies(size: (f64, f64), body: (f64, f64)) -> [f64; 3] {
    let by = (body.0 / size.0.max(1e-3)).max(body.1 / size.1.max(1e-3));
    [(body.0 - size.0 * by) / 2.0, 0.0, by]
}

/// A part on the way from its place in the item to its place in the window:
/// its middle is ahead downwards as the body is ([`between`]), its size is
/// not, so that what is round or square at both ends is so all the way.
/// `tests::a_round_part_stays_round_and_inside`.
pub(crate) fn part_between(
    from: Rectangle<f64, Logical>,
    to: Rectangle<f64, Logical>,
    way: f64,
    lead: f64,
) -> Rectangle<f64, Logical> {
    let ahead = between(from, to, way, lead);
    let size = between(from, to, way, 0.0).size;
    let down = (ahead.size.h - size.h) / 2.0;
    Rectangle::new((ahead.loc.x, ahead.loc.y + down).into(), size)
}

/// A rectangle of a picture that lies `by` times its size with its corner at
/// `corner`.
pub(crate) fn lain(
    of: Rectangle<f64, Logical>,
    corner: (f64, f64),
    by: f64,
) -> Rectangle<f64, Logical> {
    Rectangle::new(
        (corner.0 + of.loc.x * by, corner.1 + of.loc.y * by).into(),
        (of.size.w * by, of.size.h * by).into(),
    )
}

/// How far a part is from its place in the item's picture to its place in the
/// window's, at `way`, where the pictures have blended at `seen`: there soon
/// after, and one sheet with the window the rest of the way.
pub(crate) fn settled(way: f64, seen: f64) -> f64 {
    eased(0.0, (seen * 1.5).clamp(0.05, 1.0), way)
}

/// How many pixels before its end a text whose box is `over` too short for it
/// fades: none where it fits, so that at rest nothing of it does.
pub(crate) fn fade(over: f64, scale: f64) -> f64 {
    over.clamp(0.0, 16.0 * scale)
}

/// The corners of a body, each `own` of the window and `item`'s at the ends:
/// never rounder in the window's picture, which lies in it `by` times its
/// size, than in the body, once any of that picture is seen (from `seen` on).
/// `tests::a_body_is_never_less_round_than_the_picture_in_it`.
pub(crate) fn corner((item, own): (f64, f64), by: f64, way: f64, seen: f64) -> f64 {
    let pictured = own * by.min(1.0) * eased(0.0, seen.max(1e-3), way);
    mix(item, own, way).max(pictured)
}

/// How much of the window's own rim, a line along its edge, a body has on
/// its edge at `way`: that of a frame, which is there only as the window's
/// picture reaches its end.
/// `tests::a_windows_rim_comes_last_and_goes_first`.
pub(crate) fn rim(way: f64) -> f64 {
    eased(0.6, 1.0, way)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use smithay::utils::Rectangle;

    use super::*;

    const OPEN: Duration = Duration::from_millis(380);
    const BACK: Duration = Duration::from_millis(280);

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn a_flight_turned_round_goes_on_from_where_it_is_at_its_speed() {
        let mut way = Way::new(true, OPEN, ms(1000));
        way.step(ms(1120));
        let (at, speed) = (way.way(), way.speed);
        assert!(at > 0.3 && at < 0.9 && speed > 1.0, "{at} {speed}");
        let mut back = way.turned(false, BACK, ms(1120));
        assert!((back.way() - at).abs() < 1e-9);
        // It still goes out for a moment, as far as its speed takes it.
        back.step(ms(1121));
        let carried = (back.way() - at) / 1e-3;
        assert!((carried - speed).abs() < speed * 0.1, "{carried} {speed}");
        back.step(ms(3000));
        assert!(back.way() < 1e-6);
        // Asked for the way it is going already, nothing changes.
        assert_eq!(way.turned(true, BACK, ms(1120)), way);
    }

    #[test]
    fn a_flight_is_over_when_it_said_it_would_be() {
        let way = Way::new(true, OPEN, ms(0));
        let left = way.left(1000.0, ms(0));
        assert!(left > OPEN && left < 3 * OPEN, "{left:?}");
        let mut there = way;
        there.step(left);
        assert!(there.over(1000.0));
        there.step(left.saturating_sub(ms(10)));
        assert!(!there.over(1000.0));
        // Most of the way is behind it in half its time.
        there.step(OPEN / 2);
        assert!(there.way() > 0.75, "{}", there.way());
    }

    #[test]
    fn it_leans_toward_the_item_and_is_flat_at_both_ends() {
        let settings = Settings::default();
        let body = Rectangle::new((1000.0, 400.0).into(), (600.0, 400.0).into());
        let item = Rectangle::new((100.0, 580.0).into(), (40.0, 40.0).into());
        assert!(lean(&settings, body, item, 0.0).is_identity());
        assert!(lean(&settings, body, item, 1.0).is_identity());
        // How high each side is drawn, the item to the left.
        let high = |matrix: &Mat4, x: f32| {
            let top = matrix.project(x, -200.0, 0.0).expect("in front").1;
            matrix.project(x, 200.0, 0.0).expect("in front").1 - top
        };
        let matrix = lean(&settings, body, item, 0.5);
        assert!(high(&matrix, -300.0) < high(&matrix, 300.0) * 0.95);
        // And the same up and down.
        let above = Rectangle::new((1280.0, 10.0).into(), (40.0, 40.0).into());
        let matrix = lean(&settings, body, above, 0.5);
        let wide = |y: f32| {
            let left = matrix.project(-300.0, y, 0.0).expect("in front").0;
            matrix.project(300.0, y, 0.0).expect("in front").0 - left
        };
        assert!(wide(-200.0) < wide(200.0) * 0.95);
        let flat = Settings {
            tilt: 0.0,
            ..settings
        };
        assert!(lean(&flat, body, item, 0.5).is_identity());
    }

    #[test]
    fn the_pictures_blend_near_the_item_and_never_over_nothing() {
        let between = Settings::default().blend;
        assert_eq!(blend(between, None, 0.0), (0.0, 1.0));
        assert_eq!(blend(between, None, between.0), (0.0, 1.0));
        assert_eq!(blend(between, None, between.1), (1.0, 0.0));
        assert_eq!(blend(between, None, 1.0), (1.0, 0.0));
        for step in 0..=100 {
            let (window, item) = blend(between, None, f64::from(step) / 100.0);
            assert!(window.max(item) > 0.999, "{step}");
        }
    }

    #[test]
    fn what_is_inside_both_ends_is_inside_all_between() {
        let rect = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
        let (item, window) = (
            rect(1089.0, 8.0, 86.0, 32.0),
            rect(560.0, 199.0, 300.0, 392.0),
        );
        let (small, large) = (
            rect(1123.0, 15.5, 37.0, 17.0),
            rect(655.0, 451.0, 110.0, 53.0),
        );
        for lead in [0.0, 0.5, 1.0] {
            let mut last = item;
            for step in 0..=200 {
                let way = f64::from(step) / 200.0;
                let body = between(item, window, way, lead);
                assert!(
                    body.contains_rect(between(small, large, way, lead)),
                    "{way}"
                );
                // And each edge goes one way only.
                assert!(
                    body.loc.y >= last.loc.y && body.size.h >= last.size.h,
                    "{way}"
                );
                last = body;
            }
        }
        assert_eq!(between(item, window, 0.0, 0.5), item);
        assert_eq!(between(item, window, 1.0, 0.5), window);
        // The height is ahead by what was asked for.
        let down = |lead| between(item, window, 0.5, lead).size.h;
        assert!(down(1.0) > down(0.5) && down(0.5) > down(0.0));
    }

    #[test]
    fn a_round_part_stays_round_and_inside() {
        let rect = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
        let (item, window) = (
            rect(1089.0, 8.0, 86.0, 32.0),
            rect(560.0, 199.0, 300.0, 392.0),
        );
        let (small, large) = (
            rect(1095.0, 14.0, 20.0, 20.0),
            rect(610.0, 231.0, 200.0, 200.0),
        );
        for step in 0..=200 {
            let way = f64::from(step) / 200.0;
            let dial = part_between(small, large, way, 0.5);
            assert!((dial.size.w - dial.size.h).abs() < 1e-9, "{way}");
            assert!(between(item, window, way, 0.5).contains_rect(dial), "{way}");
        }
        assert_eq!(part_between(small, large, 0.0, 0.5), small);
        assert_eq!(part_between(small, large, 1.0, 0.5), large);
    }

    #[test]
    fn a_part_is_soon_where_the_windows_picture_has_it() {
        let rect = |x, y, w, h| Rectangle::<f64, Logical>::new((x, y).into(), (w, h).into());
        let of = rect(150.0, 455.0, 22.0, 22.0);
        assert_eq!(lain(of, (0.0, 0.0), 1.0), of);
        assert_eq!(lain(of, (10.0, 0.0), 0.5), rect(85.0, 227.5, 11.0, 11.0));
        assert_eq!(settled(0.0, 0.4), 0.0);
        assert!(settled(0.3, 0.4) < 0.6);
        assert!((settled(0.6, 0.4) - 1.0).abs() < 1e-9);
        assert_eq!(settled(1.0, 1.0), 1.0);
        assert_eq!(fade(-3.0, 1.0), 0.0);
        assert_eq!(fade(90.0, 1.5), 24.0);
    }

    #[test]
    fn a_body_is_never_less_round_than_the_picture_in_it() {
        // Out of a square icon into a round window, and the other way about.
        for (item, own) in [(0.0, 16.0), (16.0, 16.0), (16.0, 0.0)] {
            assert!((corner((item, own), 0.1, 0.0, 0.12) - item).abs() < 1e-9);
            assert!((corner((item, own), 1.0, 1.0, 0.12) - own).abs() < 1e-9);
            for step in 12..=100 {
                let way = f64::from(step) / 100.0;
                let by = mix(0.3, 1.0, way);
                assert!(
                    corner((item, own), by, way, 0.12) >= own * by - 1e-9,
                    "{way}"
                );
            }
        }
    }

    #[test]
    fn a_windows_rim_comes_last_and_goes_first() {
        assert_eq!(rim(0.5), 0.0);
        assert!(rim(0.9) > 0.5);
        assert_eq!(rim(1.0), 1.0);
    }

    #[test]
    fn a_picture_lies_in_its_place_by_its_fit() {
        assert_eq!(
            lies(Fit::Cover, (10.0, 10.0), (40.0, 20.0)),
            [0.0, -10.0, 4.0, 4.0]
        );
        assert_eq!(
            lies(Fit::Start, (100.0, 10.0), (40.0, 20.0)),
            [0.0, 0.0, 2.0, 2.0]
        );
        assert_eq!(
            lies(Fit::Stretch, (10.0, 10.0), (40.0, 20.0)),
            [0.0, 0.0, 4.0, 2.0]
        );
        assert_eq!(window_lies((800.0, 600.0), (400.0, 100.0)), [0.0, 0.0, 0.5]);
        assert_eq!(
            window_lies((800.0, 400.0), (100.0, 100.0)),
            [-50.0, 0.0, 0.25]
        );
        assert_eq!(
            item_lies((200.0, 40.0), (400.0, 300.0)),
            [0.0, 0.0, 2.0, 2.0]
        );
        assert_eq!(
            item_lies((50.0, 50.0), (200.0, 100.0)),
            [0.0, -50.0, 4.0, 4.0]
        );
    }

    #[test]
    fn an_item_comes_up_in_the_middle_of_an_application() {
        assert_eq!(
            item_within((200.0, 40.0), (200.0, 40.0), 0.0),
            [0.0, 0.0, 1.0, 1.0]
        );
        assert_eq!(
            item_within((200.0, 40.0), (800.0, 600.0), 1.0),
            [250.0, 270.0, 1.5, 1.5]
        );
    }

    /// The item's picture comes up slowly from `to` down to `whole`, and the
    /// window's goes from under it only from there on.
    #[test]
    fn a_blend_may_be_whole_near_the_item() {
        let at = |way| blend((0.0, 1.0), Some(0.2), way);
        assert_eq!(at(1.0), (1.0, 0.0));
        let (window, item) = at(0.6);
        assert!(
            window >= 1.0 && (item - 0.5).abs() < 1e-9,
            "{window} {item}"
        );
        assert_eq!(at(0.2), (1.0, 1.0));
        assert!(at(0.1).0 < 1.0 && at(0.1).1 >= 1.0);
    }
}
