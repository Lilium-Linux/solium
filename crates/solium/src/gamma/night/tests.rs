//! The night light's hours and its motion, on clocks passed in.

use super::*;

const fn at(hour: u32, minute: u32) -> u32 {
    hour * 3600 + minute * 60
}

const fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

fn scheduled() -> Night {
    let mut night = Night::default();
    night.configure(Settings {
        enabled: true,
        temperature: 3000.0,
        hours: Some((at(21, 0), at(6, 0))),
        ease: secs(3600),
        ..Settings::default()
    });
    night
}

/// Run from `from` at 250 looks a second until it says it is still, and what
/// it was on the way.
fn run(night: &mut Night, from: Duration, wall: u32) -> Vec<f64> {
    let mut seen = Vec::new();
    for step in 0..5000 {
        night.settle(from + Duration::from_millis(step * 4), wall);
        seen.push(1e6 / night.kelvins());
        if !night.moving() {
            return seen;
        }
    }
    panic!("it never came to rest");
}

#[test]
fn dusk_and_dawn_ease_and_a_night_goes_over_midnight() {
    let hours = (at(21, 0), at(6, 0));
    let hour = 3600;
    for (wall, wanted, holds) in [
        (at(12, 0), 0.0, 9 * 3600),
        (at(21, 30), 0.5, 0),
        (at(22, 0), 1.0, 8 * 3600),
        (at(1, 0), 1.0, 5 * 3600),
        (at(6, 15), 0.75, 0),
        (at(7, 0), 0.0, 14 * 3600),
    ] {
        assert_eq!(depth(wall, hours, hour), (wanted, holds), "{wall}");
    }
    // A night shorter than its dusk ends where it got to, not in a jump.
    let (end, _) = depth(at(0, 59), (at(0, 0), at(1, 0)), 7200);
    assert!((end - 59.0 / 60.0).abs() < 1e-9, "{end}");
}

/// **A dusk is steps too small to see, and the desktop sleeps between
/// them.**
#[test]
fn a_dusk_is_small_steps_far_apart() {
    let mut night = scheduled();
    let mut now = Duration::ZERO;
    let mut wall = at(20, 59);
    let mut before = None;
    let mut steps = 0;
    while wall < at(22, 1) {
        let wait = night
            .settle(now, wall)
            .expect("the hours go on")
            .min(secs(600));
        assert!(wait >= secs(1), "woken {wait:?} later");
        assert!(!night.moving(), "a dusk is not run frame by frame");
        let mireds = 1e6 / night.kelvins();
        if let Some(before) = before {
            let step: f64 = mireds - before;
            assert!((0.0..4.0).contains(&step), "{step} mireds at {wall}");
            steps += i32::from(step > 0.0);
        }
        before = Some(mireds);
        now += wait;
        wall += u32::try_from(wait.as_secs()).expect("seconds");
    }
    assert!(
        (night.kelvins() - 3000.0).abs() < 1.0,
        "{}",
        night.kelvins()
    );
    assert!((40..400).contains(&steps), "{steps} steps");
}

#[test]
fn turned_on_by_hand_it_eases_and_turned_back_it_goes_on_from_where_it_is() {
    let mut night = Night::default();
    assert_eq!(night.settle(Duration::ZERO, 0), None);
    night.set(Some(Some(true)), None);
    assert!(night.settle(secs(1), 0).is_some());
    let on = {
        // Halfway there, and turned back.
        for step in 1..50 {
            night.settle(secs(1) + Duration::from_millis(step * 4), 0);
        }
        1e6 / night.kelvins()
    };
    assert!(on > NEUTRAL + 10.0, "{on}");
    night.set(Some(Some(false)), None);
    let back = run(&mut night, Duration::from_millis(1200), 0);
    // No jump where it turned: it was still getting warmer, and goes on so
    // for a moment.
    assert!((back[0] - on).abs() < 3.0, "{on} then {}", back[0]);
    assert!(back[1] > back[0], "{back:?}");
    for pair in back.windows(2) {
        assert!((pair[1] - pair[0]).abs() < 5.0, "{pair:?}");
    }
    assert!(back.iter().all(|mireds| *mireds > NEUTRAL - 0.1));
    assert_eq!(night.mireds(), None, "neutral is no table at all");
    assert_eq!(night.settle(secs(60), 0), None, "and nothing to wake for");
}

/// A change by hand stands until the schedule's own next change, which takes
/// over.
#[test]
fn a_hand_holds_until_the_next_of_the_hours() {
    let mut night = scheduled();
    night.settle(Duration::ZERO, at(23, 0));
    assert!(night.on());
    night.set(Some(Some(false)), None);
    run(&mut night, secs(1), at(23, 0));
    assert!(!night.on() && night.by_hand());
    // Seven hours on, woken at the latest when the hours change.
    let wait = night.settle(secs(100), at(23, 0)).expect("the hours go on");
    assert_eq!(wait, secs(7 * 3600));
    night.settle(secs(200), at(6, 0));
    assert!(!night.by_hand());
    // Given back before that, it is night again.
    night.set(Some(Some(false)), None);
    night.set(Some(None), None);
    run(&mut night, secs(300), at(23, 0));
    assert!(night.on());
}

/// A session that starts at night starts warm, rather than blue for a
/// moment first; a machine that slept through the hour eases.
#[test]
fn a_session_starts_warm_and_a_sleep_is_eased_over() {
    let mut night = scheduled();
    night.settle(Duration::ZERO, at(23, 0));
    assert!((night.kelvins() - 3000.0).abs() < 1.0);
    night.settle(secs(1), at(12, 0));
    assert!(night.moving());
    assert!((night.kelvins() - 3000.0).abs() < 1.0);
    run(&mut night, secs(1), at(12, 0));
    assert!((night.kelvins() - 6500.0).abs() < 1.0);
}

#[test]
fn a_night_light_nobody_asked_for_is_never_looked_at() {
    let mut gamma = crate::gamma::Gamma::default();
    gamma.lit(
        "DP-1",
        Some(crate::gamma::Hardware {
            size: 256,
            hdr: None,
        }),
    );
    gamma.settle(secs(1), || panic!("the hour was looked at"));
    assert_eq!(gamma.next_due(), None);
    // Nor one that is on, with no monitor that could show it.
    gamma.lit("DP-1", None);
    gamma.night.set(Some(Some(true)), None);
    gamma.settle(secs(2), || panic!("the hour was looked at"));
    assert_eq!(gamma.next_due(), None);
}

fn lit() -> crate::gamma::Gamma {
    let mut gamma = crate::gamma::Gamma::default();
    gamma.lit(
        "DP-1",
        Some(crate::gamma::Hardware {
            size: 256,
            hdr: None,
        }),
    );
    gamma
}

/// **The first switch of all eases too**, by hand and by a reload that turns
/// it on, on a desktop whose night light was idle until then and so was
/// never looked at. Until it, the night light is off.
#[test]
fn a_night_light_used_for_the_first_time_eases_from_where_the_screen_is() {
    type Switch = fn(&mut Night);
    let by_hand: Switch = |night| night.set(Some(Some(true)), None);
    let by_reload: Switch = |night| {
        night.configure(Settings {
            enabled: true,
            ..Settings::default()
        });
    };
    for switch in [by_hand, by_reload] {
        let mut gamma = lit();
        assert!(!gamma.night.on(), "on before anybody asked");
        gamma.settle(secs(1), || panic!("the hour was looked at"));
        assert!(!gamma.night.on());
        switch(&mut gamma.night);
        gamma.touch();
        gamma.settle(secs(2), || 0);
        assert!(gamma.night.on() && gamma.night.moving());
        assert!(gamma.night.kelvins() > 6000.0, "{}", gamma.night.kelvins());
        let seen = run(&mut gamma.night, secs(2), 0);
        assert!(seen.len() > 50, "there in {} looks", seen.len());
        for pair in seen.windows(2) {
            assert!((pair[1] - pair[0]).abs() < 5.0, "{pair:?}");
        }
        assert!((gamma.night.kelvins() - 4000.0).abs() < 1.0);
    }
}

/// With the schedule not enabled, off is a screen as it is, whatever `day`
/// says, and a desktop that never looks at the hour again.
#[test]
fn turned_off_with_no_schedule_the_screen_is_as_it_was() {
    let mut gamma = lit();
    gamma.night.configure(Settings {
        day: 5500.0,
        ..Settings::default()
    });
    gamma.settle(secs(1), || 0);
    for back in [Some(false), None] {
        gamma.night.set(Some(Some(true)), None);
        run(&mut gamma.night, secs(2), 0);
        gamma.night.set(Some(back), None);
        run(&mut gamma.night, secs(4), 0);
        assert_eq!(gamma.night.mireds(), None, "{back:?}");
        assert!(!gamma.night.on());
    }
    assert!(gamma.night.idle());
}

/// A monitor is lit warm at night, the first of a session and one plugged in
/// later: its table is known before its first frame, not a pass after it.
#[test]
fn a_monitor_lit_at_night_is_warm_from_its_first_frame() {
    let hardware = Some(crate::gamma::Hardware {
        size: 256,
        hdr: None,
    });
    let mut gamma = crate::gamma::Gamma::default();
    gamma.night.configure(*scheduled().settings());
    gamma.touch();
    for monitor in ["DP-1", "DP-2"] {
        let table = gamma.light(monitor, hardware, secs(1), || at(23, 0));
        let crate::gamma::Table::Warm { mireds, .. } = table else {
            panic!("{monitor} is lit cold: {table:?}");
        };
        assert_eq!(mireds, 33_333);
    }
}

#[test]
fn the_hour_is_one_of_a_day() {
    assert!(wall() < DAY);
}
