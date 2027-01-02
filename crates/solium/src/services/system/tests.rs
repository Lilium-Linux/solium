//! The services together: who is followed, over what, and what an action
//! may do. Every bus here is a stand-in at a socket of the test's own.

use smithay::reexports::wayland_server::Display;

use super::{bus::tests::*, *};
use crate::gamma::Hardware;

fn json(text: &str) -> Json {
    Json::parse(text).expect("JSON")
}

fn stage() -> (Display<Solium>, Solium) {
    let display = Display::<Solium>::new().expect("a display");
    let state = Solium::new(display.handle());
    (display, state)
}

/// A machine whose logind lets it sleep.
fn logind() -> Stand {
    let stand = Stand::new(
        "org.freedesktop.login1",
        [(
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            props([]),
        )],
    );
    for can in ["CanSuspend", "CanHibernate", "CanReboot", "CanPowerOff"] {
        stand.answers(can, |_, _| {
            Said::Values(vec![zbus::zvariant::Value::from("yes")])
        });
    }
    stand.answers("Suspend", |_, _| Said::Values(Vec::new()));
    stand
}

fn until(service: &mut Service, mut done: impl FnMut(&Service) -> bool) {
    let deadline = std::time::Instant::now() + WITHIN;
    loop {
        service.settle();
        if done(service) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "it never came: {:?}",
            service.views
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// **A session that reads none of them opens no connection, runs no thread
/// and wakes for nothing**; one that reads one of them follows that one.
#[test]
fn nothing_is_followed_until_it_is_asked_for() {
    let stand = logind();
    let mut service = Service::default();
    service.permit(Place::Nested, Some(stand.address.clone()), None, None);
    assert!(service.login.is_none() && service.network.is_none());
    assert!(service.upower.is_none() && service.bluetooth.is_none());
    service.want(Which::Session);
    assert!(service.login.is_some() && service.network.is_none());
    until(&mut service, |service| {
        service.views.get(Which::Session).available
    });
    assert!(service.views.get(Which::Session).flag("canSuspend"));
    // Asked for before the backend had said what may be reached: followed
    // when it has.
    let mut early = Service::default();
    early.want(Which::Session);
    assert!(early.login.is_none());
    early.permit(Place::Nested, Some(stand.address.clone()), None, None);
    assert!(early.login.is_some());
}

/// **A nested run, or `--tty` by hand, touches nothing of the machine it
/// runs on**: no system bus and no backlight, unless it is given ones.
#[test]
fn a_nested_run_reaches_no_system_bus_unless_it_is_given_one() {
    for place in [Place::Nested, Place::Console] {
        let mut service = Service::default();
        service.permit(place, None, None, None);
        for which in Which::ALL {
            service.want(which);
        }
        assert!(service.network.is_none() && service.bluetooth.is_none());
        assert!(service.upower.is_none() && service.login.is_none());
        assert!(service.backlight.is_none());
        assert_eq!(
            service.act(Which::Session, "session.suspend", &Json::Null),
            Err("unavailable")
        );
        assert_eq!(
            service.act(Which::Brightness, "brightness.set", &json(r#"{"value":1}"#)),
            Err("unavailable")
        );
    }
}

#[test]
fn power_is_two_services_and_either_is_enough() {
    let mut service = Service::default();
    assert!(!service.power().available);
    assert_eq!(service.power().list("batteries").len(), 0);
    let upower = View {
        available: true,
        values: [("level", Json::Number(0.5))].into(),
        lists: vec![(
            "batteries",
            vec![[("id", Json::Text("b".to_owned()))].into()],
        )],
    };
    let profiles = |available, profile: &str| View {
        available,
        values: [("profile", Json::Text(profile.to_owned()))].into(),
        lists: Vec::new(),
    };
    service.parts = [
        View::absent(&[]),
        View::absent(&[]),
        profiles(true, "balanced"),
    ];
    let only_profiles = service.power();
    assert!(only_profiles.available);
    assert_eq!(
        only_profiles.values["profile"],
        Json::Text("balanced".to_owned())
    );
    service.parts[0] = upower;
    service.parts[1] = profiles(true, "power-saver");
    let both = service.power();
    // The daemon's newer name before its older one.
    assert_eq!(both.values["profile"], Json::Text("power-saver".to_owned()));
    assert_eq!(both.values["level"], Json::Number(0.5));
    assert_eq!(both.list("batteries").len(), 1);
}

#[test]
fn the_night_light_says_whether_anything_can_show_it() {
    let (_display, mut state) = stage();
    let on = json(r#"{"on":true,"temperature":3000}"#);
    assert!(!night_view(&state.gamma).available);
    assert_eq!(
        act(&mut state, Which::NightLight, "night_light.set", &on),
        Err("unavailable")
    );
    state.gamma.lit(
        "DP-1",
        Some(Hardware {
            size: 256,
            hdr: None,
        }),
    );
    assert!(night_view(&state.gamma).available);
    assert_eq!(
        act(&mut state, Which::NightLight, "night_light.set", &on),
        Ok(())
    );
    settle(&mut state);
    let seen = state.services.system.views();
    let seen = seen.get(Which::NightLight);
    assert!(seen.flag("on") && seen.flag("byHand") && !seen.flag("scheduled"));
    assert_eq!(seen.values["temperature"], Json::Number(3000.0));
    for wrong in ["{}", r#"{"on":1}"#, r#"{"temperature":12}"#] {
        assert_eq!(
            act(
                &mut state,
                Which::NightLight,
                "night_light.set",
                &json(wrong)
            ),
            Err("bad-data"),
            "{wrong}"
        );
    }
}

/// A toggle on a desktop that never had a night light turns it on, and the
/// one after it off, however soon.
#[test]
fn the_first_toggle_of_the_night_light_turns_it_on() {
    let (_display, mut state) = stage();
    state.gamma.lit(
        "DP-1",
        Some(Hardware {
            size: 256,
            hdr: None,
        }),
    );
    settle(&mut state);
    assert!(!night_view(&state.gamma).flag("on"));
    let toggle = json(r#"{"on":"toggle"}"#);
    for on in [true, false] {
        assert_eq!(
            act(&mut state, Which::NightLight, "night_light.set", &toggle),
            Ok(())
        );
        assert_eq!(state.gamma.night.on(), on);
    }
}

/// **Nobody at the lock joins a network, pairs a device or ends the
/// session.** Sleeping is the machine's, and a lock screen's to offer.
#[test]
fn at_the_lock_only_the_machine_itself_is_reached() {
    let stand = logind();
    let (_display, mut state) = stage();
    state
        .services
        .system
        .permit(Place::Nested, Some(stand.address.clone()), None, None);
    state.lock_natively();
    for (which, action) in [
        (Which::Network, "network.connect"),
        (Which::Network, "network.answer"),
        (Which::Bluetooth, "bluetooth.pair"),
        (Which::Session, "session.log_out"),
    ] {
        assert_eq!(
            act(&mut state, which, action, &json(r#"{"id":"x"}"#)),
            Err("locked"),
            "{action}"
        );
    }
    assert!(state.request.is_none());
    state.services.system.want(Which::Session);
    until(&mut state.services.system, |service| {
        service.views.get(Which::Session).available
    });
    assert_eq!(
        act(&mut state, Which::Session, "session.suspend", &Json::Null),
        Ok(())
    );
    stand.asked("Suspend");
}

/// An action nobody has is refused before anything is followed for it.
#[test]
fn an_unknown_action_is_refused() {
    let (_display, mut state) = stage();
    for action in ["session.explode", "session", "session."] {
        assert_eq!(
            act(&mut state, Which::Session, action, &Json::Null),
            Err("unknown-action"),
            "{action}"
        );
    }
    assert!(state.services.system.wanted.is_empty());
}

/// **A battery that counts down costs a still desktop no frame** while
/// nothing on the screen shows it.
#[test]
fn a_change_draws_only_for_a_scene_that_reads_it() {
    let (_display, mut state) = stage();
    let view = |level: f64| View {
        available: true,
        values: [("level", Json::Number(level))].into(),
        lists: Vec::new(),
    };
    state.redraw = false;
    state.services.system.show(Which::Power, view(0.5));
    settle(&mut state);
    if crate::qml::hosted::system_wanted() & (1 << Which::Power as u32) == 0 {
        assert!(!state.redraw, "drawn for a battery nothing shows");
    }
    // The same again is not a change at all.
    let held = state.services.system.views();
    state.services.system.show(Which::Power, view(0.5));
    assert!(Rc::ptr_eq(
        held.get(Which::Power),
        state.services.system.views.get(Which::Power)
    ));
    assert!(state.services.system.events.is_empty());
}

#[test]
fn logging_out_is_solium_ending() {
    let (_display, mut state) = stage();
    assert!(state.request.is_none());
    assert_eq!(
        act(&mut state, Which::Session, "session.log_out", &Json::Null),
        Ok(())
    );
    assert!(matches!(state.request, Some(crate::state::Request::Quit)));
}

/// What Lua hears of a view: what changed, by name, and a question of its
/// own event, once.
#[test]
fn a_change_names_what_changed_and_a_question_is_asked_once() {
    let mut service = Service::default();
    let asking = json(r#"{"ssid":"Café","wrong":false}"#);
    let view = |asking: &Json, signal: f64| View {
        available: true,
        values: [("asking", asking.clone()), ("signal", Json::Number(signal))].into(),
        lists: Vec::new(),
    };
    service.show(Which::Network, view(&Json::Null, 0.5));
    service.events.clear();
    service.show(Which::Network, view(&asking, 0.5));
    let said: Vec<Json> = service.events.drain(..).map(|(_, json)| json).collect();
    assert_eq!(
        said,
        [
            json(r#"{"what":"changed","changed":["asking"]}"#),
            json(r#"{"what":"asked","asking":{"ssid":"Café","wrong":false}}"#)
        ]
    );
    assert!(service.typed.asked());
    service.show(Which::Network, view(&asking, 0.6));
    assert_eq!(service.events.len(), 1, "{:?}", service.events);
    service.show(Which::Network, view(&Json::Null, 0.6));
    assert!(!service.typed.asked());
    // What is not there any more has changed as well.
    service.events.clear();
    service.show(
        Which::Network,
        View {
            available: true,
            ..View::default()
        },
    );
    assert_eq!(
        service.events.first().map(|(_, json)| json.clone()),
        Some(json(r#"{"what":"changed","changed":["asking","signal"]}"#))
    );
}

/// A rate given to a running session starts the lean, and a rate of 0 ends
/// it and leaves nothing of it behind.
#[test]
fn the_lean_starts_and_stops_with_the_configuration() {
    let folder = std::env::temp_dir().join(format!("solium-iio-set-{}", std::process::id()));
    let device = folder.join("iio:device0");
    std::fs::create_dir_all(&device).expect("a device");
    for (file, value) in [("x", "0"), ("y", "-981"), ("z", "0")] {
        std::fs::write(device.join(format!("in_accel_{file}_raw")), value).expect("written");
    }
    let mut service = Service::default();
    service.permit(Place::Nested, None, None, Some(folder.clone()));
    service.want(Which::Sensors);
    service.settle();
    assert!(!service.views.get(Which::Sensors).available);
    let rate = |rate| sensors::Settings {
        rate,
        ..Default::default()
    };
    service.sense(rate(250.0));
    until(&mut service, |service| {
        service.views.get(Which::Sensors).values.get("tiltY") == Some(&Json::Number(1.0))
    });
    let told: Vec<Json> = service.events.drain(..).map(|(_, json)| json).collect();
    assert_eq!(
        told,
        [json(r#"{"what":"changed","changed":["available"]}"#)],
        "and no word of each movement"
    );
    service.sense(rate(0.0));
    assert!(service.motion.is_none());
    assert_eq!(*service.views.get(Which::Sensors).as_ref(), View::default());
    let _ = std::fs::remove_dir_all(&folder);
}
