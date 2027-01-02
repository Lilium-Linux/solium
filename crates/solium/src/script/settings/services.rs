//! `notifications`, `tray`, `media` and `audio`: the session services
//! Solium serves, and how; and `night_light` with the machine's own services
//! (#167).

use std::time::Duration;

use super::read;
use crate::script::doc::{Doc, describe};

/// `notifications`: whether Solium is the notification server, how long
/// banners last by urgency (0 is never), and how much history is kept.
pub(crate) fn notifications(options: &Doc) -> crate::services::notifications::Config {
    let mut config = crate::services::notifications::Config::default();
    match options.get("serve") {
        Doc::Bool(on) => config.serve = *on,
        Doc::Nil => {}
        other => tracing::warn!(
            value = describe(other),
            "notifications.serve: true or false; keeping the default, false"
        ),
    }
    let millis = |table: &Doc, key: &str| -> Option<Option<Duration>> {
        let value = table.get(key);
        if value.is_nil() {
            return None;
        }
        match value.number().filter(|amount| *amount >= 0.0) {
            Some(0.0) => Some(None),
            Some(amount) => Duration::try_from_secs_f64(amount / 1000.0).ok().map(Some),
            None => {
                tracing::warn!(
                    key,
                    value = describe(value),
                    "notifications.timeouts: milliseconds of zero or more; keeping the default"
                );
                None
            }
        }
    };
    if let timeouts @ Doc::Table(_) = options.get("timeouts") {
        let defaults = &mut config.settings.timeouts;
        if let Some(low) = millis(timeouts, "low") {
            defaults.low = low;
        }
        if let Some(normal) = millis(timeouts, "normal") {
            defaults.normal = normal;
        }
        if let Some(critical) = millis(timeouts, "critical") {
            defaults.critical = critical;
        }
    }
    if let history @ Doc::Table(_) = options.get("history") {
        match history.get("max") {
            Doc::Nil => {}
            value => match value.number().filter(|n| *n >= 0.0 && *n <= 100_000.0) {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "checked to be from 0 to 100000"
                )]
                Some(max) => config.settings.history_max = max as usize,
                None => tracing::warn!(
                    value = describe(value),
                    "notifications.history.max: a count from 0 to 100000; keeping 200"
                ),
            },
        }
    }
    config
}

/// `tray`: whether Solium is the session's StatusNotifierWatcher.
pub(crate) fn tray(options: &Doc) -> crate::services::tray::Config {
    let mut config = crate::services::tray::Config::default();
    match options.get("serve") {
        Doc::Bool(on) => config.serve = *on,
        Doc::Nil => {}
        other => tracing::warn!(
            value = describe(other),
            "tray.serve: true or false; keeping the default, false"
        ),
    }
    config
}

/// `media`: whether the session's MPRIS players are watched, which are
/// ignored, and how often a playing one's position is asked.
pub(crate) fn media(options: &Doc) -> crate::services::media::Config {
    let mut config = crate::services::media::Config::default();
    match options.get("watch") {
        Doc::Bool(on) => config.watch = *on,
        Doc::Nil => {}
        other => tracing::warn!(
            value = describe(other),
            "media.watch: true or false; keeping the default, false"
        ),
    }
    match options.get("ignore") {
        names @ Doc::Table(_) => {
            config.ignore = names
                .list()
                .iter()
                .filter_map(|name| read::text_of(name).ok().flatten())
                .take(64)
                .collect();
        }
        Doc::Nil => {}
        other => tracing::warn!(
            value = describe(other),
            "media.ignore: a list of player names; keeping the default"
        ),
    }
    match options.get("position_interval_ms") {
        Doc::Int(ms) => {
            config.position_interval_ms = u32::try_from((*ms).clamp(0, 60_000)).unwrap_or(0);
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 0 to 60000 first"
        )]
        Doc::Num(ms) if ms.is_finite() => {
            config.position_interval_ms = ms.clamp(0.0, 60_000.0) as u32;
        }
        Doc::Nil => {}
        other => tracing::warn!(
            value = describe(other),
            "media.position_interval_ms: milliseconds, 0 to 60000; keeping the default"
        ),
    }
    config
}

/// Which of the machine's own services is read from here on.
pub(crate) fn follow(options: &Doc) -> Result<crate::services::system::Which, String> {
    use crate::services::system::Which;
    let name = read::text_of(options).ok().flatten().unwrap_or_default();
    Which::ALL
        .into_iter()
        .find(|which| which.name() == name)
        .ok_or_else(|| format!("no service called `{name}`"))
}

/// `sensors`: how often the lean is read and how it is steadied.
/// `tests::sol_sensors_reads_its_rate_and_keeps_the_default_of_a_wrong_one`.
pub(crate) fn sensors(options: &Doc) -> crate::services::system::sensors::Settings {
    let mut settings = crate::services::system::sensors::Settings::default();
    let read = |key: &str, most: f64| match options.get(key) {
        Doc::Nil => None,
        value => {
            let number = value
                .number()
                .filter(|number| (0.0..=most).contains(number));
            if number.is_none() {
                tracing::warn!(
                    key,
                    value = describe(value),
                    most,
                    "sensors: a number from 0 to the most; keeping the default"
                );
            }
            number
        }
    };
    if let Some(rate) = read("motion_hz", 1000.0) {
        settings.rate = rate;
    }
    if let Some(smooth) = read("smooth_ms", 10_000.0) {
        settings.smooth = Duration::from_secs_f64(smooth / 1000.0);
    }
    if let Some(still) = read("still", 1.0) {
        settings.still = still;
    }
    settings
}

/// `night_light`: how warm the screens are, when, and how slowly they get
/// there (#69). `tests::sol_night_light_reads_its_hours_and_names_a_wrong_one`.
pub(crate) fn night_light(options: &Doc) -> crate::gamma::night::Settings {
    let mut settings = crate::gamma::night::Settings::default();
    match options.get("enabled") {
        Doc::Bool(on) => settings.enabled = *on,
        Doc::Nil => {}
        other => tracing::warn!(
            value = describe(other),
            "night_light.enabled: true or false; keeping the default, false"
        ),
    }
    for (key, held) in [
        ("temperature", &mut settings.temperature),
        ("day", &mut settings.day),
    ] {
        match options.get(key) {
            Doc::Nil => {}
            value => match value.number().filter(|k| (1000.0..=10_000.0).contains(k)) {
                Some(kelvins) => *held = kelvins,
                None => tracing::warn!(
                    key,
                    value = describe(value),
                    "night_light: a colour temperature is 1000 to 10000 kelvins; \
                     keeping the default"
                ),
            },
        }
    }
    let hour = |key: &str| -> Option<u32> {
        let value = options.get(key);
        let read = read::text_of(value).ok().flatten().and_then(|text| {
            let (hours, minutes) = text.split_once(':')?;
            let (hours, minutes) = (hours.parse::<u32>().ok()?, minutes.parse::<u32>().ok()?);
            (hours < 24 && minutes < 60).then_some(hours * 3600 + minutes * 60)
        });
        if read.is_none() && !value.is_nil() {
            tracing::warn!(
                key,
                value = describe(value),
                "night_light: an hour is written \"21:30\"; the night light stays off"
            );
        }
        read
    };
    settings.hours = match (hour("from"), hour("to")) {
        (Some(from), Some(to)) if from != to => Some((from, to)),
        (None, None) => None,
        _ => {
            tracing::warn!(
                "night_light: `from` and `to` are two hours, and not the same one; \
                 the night light stays off"
            );
            // Rather than orange all day for a mistyped hour.
            settings.enabled = false;
            None
        }
    };
    for (key, held) in [
        ("ease_ms", &mut settings.ease),
        ("switch_ms", &mut settings.switch),
        ("patience_ms", &mut settings.patience),
    ] {
        match options.get(key) {
            Doc::Nil => {}
            value => match value
                .number()
                .filter(|ms| (0.0..=43_200_000.0).contains(ms))
                .and_then(|ms| Duration::try_from_secs_f64(ms / 1000.0).ok())
            {
                Some(time) => *held = time,
                None => tracing::warn!(
                    key,
                    value = describe(value),
                    "night_light: milliseconds, 0 to 12 hours of them; keeping the default"
                ),
            },
        }
    }
    settings
}

/// `audio`: the volume keys' ceiling and step.
pub(crate) fn audio(options: &Doc) -> crate::services::audio::model::Settings {
    let mut settings = crate::services::audio::model::Settings::default();
    for (key, slot, top) in [
        ("max", &mut settings.max, 1.5),
        ("step", &mut settings.step, 0.5),
    ] {
        match options.get(key) {
            Doc::Nil => {}
            value => match value.number().filter(|n| *n > 0.0 && *n <= top) {
                Some(n) => *slot = n,
                None => tracing::warn!(
                    key,
                    value = describe(value),
                    "audio: a number above 0 and at most {top}; keeping the default"
                ),
            },
        }
    }
    settings
}
