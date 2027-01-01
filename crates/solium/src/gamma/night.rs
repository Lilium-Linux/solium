//! Solium's own night light: how warm the screens are now, by a schedule of
//! hours or by hand, as a pure model. Time is passed in, and what sets the
//! warmth on a display is not its business.
//!
//! Warmth is kept in mireds, a million over the colour temperature, in which
//! equal steps look equal: 6500 K to 6000 K is a thing one sees, 3000 K to
//! 2500 K is twice that, and a slow ease in kelvins would race at its end.

use std::time::Duration;

/// The white of a screen nobody has warmed, 6500 K.
pub(crate) const NEUTRAL: f64 = 1e6 / 6500.0;

/// The smallest difference worth setting a table for: a fifth of what an eye
/// can tell, side by side.
const STEP: f64 = 1.0;

/// How near is there.
const THERE: f64 = 0.05;

/// How soon a change by hand is looked at again when nothing else wakes the
/// loop first. What does is each refresh of the screen it is shown on, and a
/// step is made at every wake.
const SOON: Duration = Duration::from_millis(2);

const DAY: u32 = 24 * 60 * 60;

/// `night_light`, as the configuration has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    pub(crate) enabled: bool,
    /// Kelvins, at night and by day.
    pub(crate) temperature: f64,
    pub(crate) day: f64,
    /// Seconds after midnight, local time, of night's start and end. `None`
    /// is night for as long as it is on.
    pub(crate) hours: Option<(u32, u32)>,
    /// How long dusk and dawn take, from the hour they start at.
    pub(crate) ease: Duration,
    /// How long it takes when it is turned on or off by hand.
    pub(crate) switch: Duration,
    /// How long a step of a slow ease waits for a refresh in which a screen
    /// has nothing to draw (`tty/gamma.rs`).
    pub(crate) patience: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            temperature: 4000.0,
            day: 6500.0,
            hours: None,
            ease: Duration::from_secs(30 * 60),
            switch: Duration::from_millis(1000),
            patience: Duration::from_secs(60),
        }
    }
}

/// A change by hand, which stands until the schedule's next change.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ByHand {
    on: Option<bool>,
    temperature: Option<f64>,
}

#[derive(Debug, Default)]
pub(crate) struct Night {
    settings: Settings,
    hand: ByHand,
    /// Whether the schedule had it night when it was last looked at.
    was_night: Option<bool>,
    /// The warmth now and how fast it changes, in mireds and mireds a second.
    /// `None` before the first look.
    now: Option<(f64, f64)>,
    at: Duration,
    /// Under way by hand, rather than following the hours.
    moving: bool,
    target: f64,
}

/// How far into the night `wall` is, 0 by day and 1 at night, with dusk from
/// `from` and dawn from `to`, each `ease` long; and how long until that
/// changes.
/// `tests::dusk_and_dawn_ease_and_a_night_goes_over_midnight`.
fn depth(wall: u32, (from, to): (u32, u32), ease: u32) -> (f64, u32) {
    let since = |start: u32| (wall + DAY - start) % DAY;
    let night = (to + DAY - from) % DAY;
    let into = since(from);
    if into < night {
        // No dusk longer than its night, or it would end in a jump.
        let ease = ease.min(night).max(1);
        if into < ease {
            (f64::from(into) / f64::from(ease), 0)
        } else {
            (1.0, night - into)
        }
    } else {
        let ease = ease.min(DAY - night).max(1);
        let past = since(to);
        if past < ease {
            (1.0 - f64::from(past) / f64::from(ease), 0)
        } else {
            (0.0, DAY - into)
        }
    }
}

/// Slow to start and slow to end.
fn eased(part: f64) -> f64 {
    part * part * (3.0 - 2.0 * part)
}

impl Night {
    pub(crate) fn settings(&self) -> &Settings {
        &self.settings
    }

    pub(crate) fn configure(&mut self, settings: Settings) {
        if settings != self.settings {
            self.settings = settings;
            self.hand = ByHand::default();
            self.was_night = None;
            self.moving = self.now.is_some();
        }
    }

    /// Turned on or off by hand (`None` gives it back to the schedule), and
    /// how warm.
    pub(crate) fn set(&mut self, on: Option<Option<bool>>, temperature: Option<f64>) {
        if let Some(on) = on {
            self.hand.on = on;
        }
        if let Some(temperature) = temperature {
            self.hand.temperature = Some(temperature);
        }
        self.moving = true;
    }

    /// The screens as they are with nothing of this asked for: the first look
    /// at a night light that is not on, which whatever turns it on later
    /// eases from.
    /// `tests::a_night_light_used_for_the_first_time_eases_from_where_the_screen_is`.
    pub(crate) fn rest(&mut self) {
        if self.now.is_none() {
            self.now = Some((NEUTRAL, 0.0));
            self.target = NEUTRAL;
        }
    }

    /// The warmth of a screen by day: with no schedule, of one left as it is.
    /// `tests::turned_off_with_no_schedule_the_screen_is_as_it_was`.
    fn daylight(&self) -> f64 {
        if self.settings.enabled {
            1e6 / self.settings.day
        } else {
            NEUTRAL
        }
    }

    /// Whether the screens are warm, or on the way there. What a hand asked
    /// for is so at once, before the next look at it.
    pub(crate) fn on(&self) -> bool {
        self.hand
            .on
            .unwrap_or_else(|| self.now.is_some() && (self.target - self.daylight()).abs() > THERE)
    }

    pub(crate) fn by_hand(&self) -> bool {
        self.hand.on.is_some()
    }

    /// The colour temperature asked for at night.
    pub(crate) fn temperature(&self) -> f64 {
        self.hand.temperature.unwrap_or(self.settings.temperature)
    }

    /// The colour temperature now.
    pub(crate) fn kelvins(&self) -> f64 {
        1e6 / self.now.map_or(NEUTRAL, |(mireds, _)| mireds)
    }

    /// The warmth now, in hundredths of a mired; `None` for a screen left as
    /// it is.
    pub(crate) fn mireds(&self) -> Option<u32> {
        let (mireds, _) = self.now?;
        ((mireds - NEUTRAL).abs() > THERE).then(|| (mireds * 100.0).round() as u32)
    }

    /// Whether there is anything to work out at all: with nothing asked for
    /// and the screens as they are, a desktop never looks at the hour.
    /// `tests::a_night_light_nobody_asked_for_is_never_looked_at`.
    pub(crate) fn idle(&self) -> bool {
        !self.settings.enabled && self.hand.on.is_none() && !self.moving && self.mireds().is_none()
    }

    /// Whether a change by hand is on its way, which a screen shows at the
    /// next refresh it can rather than when it has nothing else to do.
    pub(crate) fn moving(&self) -> bool {
        self.moving
    }

    /// Where the hours have it at `wall`, whether that is on its way
    /// somewhere, and how long it holds.
    fn aim(&mut self, wall: u32) -> (f64, bool, Option<u32>) {
        let settings = self.settings;
        let day = self.daylight();
        let night = 1e6 / self.temperature();
        let ease = u32::try_from(settings.ease.as_secs()).unwrap_or(DAY);
        let (depth, holds) = match settings.hours {
            Some((from, to)) => {
                let (depth, holds) = depth(wall, (from, to), ease);
                let is = (wall + DAY - from) % DAY < (to + DAY - from) % DAY;
                // The schedule's own change takes over from a hand's.
                if self.was_night.is_some_and(|was| was != is) {
                    self.hand.on = None;
                }
                self.was_night = Some(is);
                // Under a hand's choice, until the schedule changes at the
                // latest: its next hour, whichever that is.
                let edge = if is {
                    (to + DAY - wall) % DAY
                } else {
                    (from + DAY - wall) % DAY
                };
                match self.hand.on {
                    Some(on) => (f64::from(u8::from(on)), Some(edge.max(1))),
                    None => (depth, Some(holds)),
                }
            }
            None => (f64::from(u8::from(self.hand.on.unwrap_or(true))), None),
        };
        if self.hand.on.is_none() && !settings.enabled {
            return (day, false, None);
        }
        let easing = holds == Some(0);
        let holds = holds.map(|holds| {
            if easing {
                // Until it is a step further on, which at its steepest is one
                // and a half times an even ease.
                let steps = ((night - day).abs() * 1.5 / STEP).max(1.0);
                (f64::from(ease) / steps).floor().max(1.0) as u32
            } else {
                holds
            }
        });
        (day + (night - day) * eased(depth), easing, holds)
    }

    /// Bring it to `now`, on the compositor's clock, and `wall`, seconds
    /// after midnight. How long until it has to be brought along again;
    /// `None` when only somebody's asking changes anything.
    /// `tests::turned_on_by_hand_it_eases_and_turned_back_it_goes_on_from_where_it_is`.
    pub(crate) fn settle(&mut self, now: Duration, wall: u32) -> Option<Duration> {
        let (aim, easing, holds) = self.aim(wall);
        let passed = now.saturating_sub(self.at).as_secs_f64();
        self.at = now;
        self.target = aim;
        let holds = holds.map(|holds| Duration::from_secs(u64::from(holds)));
        let Some((mireds, speed)) = self.now else {
            // The first look: a session that starts at night starts warm.
            self.now = Some((aim, 0.0));
            self.moving = false;
            return holds;
        };
        if !self.moving {
            let off = (aim - mireds).abs();
            // Hours from where it was, as after a sleep: eased, not jumped.
            if off > STEP * 4.0 {
                self.moving = true;
                return Some(SOON);
            }
            if off >= STEP || !easing {
                self.now = Some((aim, 0.0));
            }
            return holds;
        }
        // A spring that never overshoots, so an aim that changes on the way
        // is gone to from here and at this speed.
        let rate = 7.0 / self.settings.switch.as_secs_f64().max(0.001);
        // No more than a frame or two at once: a loop that slept until it was
        // asked starts from where it is.
        let passed = passed.min(0.05);
        let off = mireds - aim;
        let push = speed + rate * off;
        let fade = (-rate * passed).exp();
        let next = aim + (off + push * passed) * fade;
        let speed = (push - rate * (off + push * passed)) * fade;
        if (next - aim).abs() < THERE && speed.abs() < 1.0 {
            self.now = Some((aim, 0.0));
            self.moving = false;
            return holds;
        }
        self.now = Some((next, speed));
        Some(SOON)
    }
}

/// Seconds after midnight, local time.
#[expect(unsafe_code, reason = "calling libc")]
pub(crate) fn wall() -> u32 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let now = libc::time_t::try_from(now).unwrap_or(0);
    let mut local = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: both point at values of this call's own, and `tm` is valid all
    // zeroes, which is what it is when `localtime_r` refuses. `tzset` is
    // what has it read a time zone changed since the last call.
    let local = unsafe {
        tzset();
        libc::localtime_r(&raw const now, local.as_mut_ptr());
        local.assume_init()
    };
    let part = |value: libc::c_int| u32::try_from(value).unwrap_or(0);
    (part(local.tm_hour) * 3600 + part(local.tm_min) * 60 + part(local.tm_sec)).min(DAY - 1)
}

#[expect(
    unsafe_code,
    reason = "POSIX's, which the libc crate has not for glibc"
)]
unsafe extern "C" {
    fn tzset();
}

#[cfg(test)]
mod tests;
