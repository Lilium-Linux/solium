//! UPower's part against a stand-in: no battery is anywhere near.

use zbus::zvariant::ObjectPath;

use super::{super::bus::tests::*, *};
use crate::services::{
    notifications::server::lock,
    system::{bus::Follower, tree::Props},
};

const DISPLAY: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const BAT: &str = "/org/freedesktop/UPower/devices/battery_BAT0";
const MOUSE: &str = "/org/freedesktop/UPower/devices/mouse_1";

fn battery(kind: u32, level: f64, state: u32, machine: bool) -> Props {
    props([
        ("Type", Value::from(kind)),
        ("PowerSupply", Value::from(machine)),
        ("IsPresent", Value::from(true)),
        ("Percentage", Value::from(level)),
        ("State", Value::from(state)),
        ("TimeToEmpty", Value::from(5000_i64)),
        ("TimeToFull", Value::from(0_i64)),
        ("Model", Value::from("M\n1")),
    ])
}

fn laptop() -> Stand {
    let stand = Stand::new(
        UPOWER,
        [
            (
                UPOWER_PATH,
                UPOWER,
                props([
                    ("OnBattery", Value::from(true)),
                    ("LidIsPresent", Value::from(true)),
                    ("LidIsClosed", Value::from(false)),
                ]),
            ),
            (DISPLAY, DEVICE, battery(2, 64.0, 2, true)),
            (BAT, DEVICE, battery(2, 64.0, 2, true)),
            (MOUSE, DEVICE, battery(5, 20.0, 2, false)),
        ],
    );
    stand.answers("EnumerateDevices", |_, _| {
        Said::Values(vec![Value::from(
            [MOUSE, BAT]
                .map(ObjectPath::from_static_str_unchecked)
                .to_vec(),
        )])
    });
    stand
}

#[test]
fn batteries_of_the_machine_come_first_and_add_up() {
    let stand = laptop();
    let follower = Follower::start(Some(stand.address.clone()), UPower).expect("followed");
    let seen = view(&follower, |view| view.available);
    assert!(seen.flag("onBattery") && seen.flag("hasBattery") && seen.flag("hasLid"));
    assert_eq!(seen.values["level"], Json::Number(0.64));
    // In whole minutes, so a second less is not a change.
    assert_eq!(seen.values["timeToEmpty"], Json::Number(5040.0));
    assert_eq!(seen.values["timeToFull"], Json::Null);
    let kinds: Vec<&str> = seen
        .list("batteries")
        .iter()
        .filter_map(|row| row["kind"].as_str())
        .collect();
    assert_eq!(kinds, ["battery", "mouse"]);
    // A device's own text, without what it slipped into it.
    assert_eq!(
        seen.list("batteries")[0]["name"],
        Json::Text("M 1".to_owned())
    );

    stand.change(
        DISPLAY,
        DEVICE,
        props([
            ("State", Value::from(1u32)),
            ("Percentage", Value::from(65.0)),
        ]),
    );
    let charging = view(&follower, |view| view.flag("charging"));
    assert_eq!(charging.values["level"], Json::Number(0.65));
}

/// A peripheral turned on is a row, and one turned off is not.
#[test]
fn a_peripheral_comes_and_goes() {
    let stand = laptop();
    let follower = Follower::start(Some(stand.address.clone()), UPower).expect("followed");
    view(&follower, |view| view.list("batteries").len() == 2);
    let mouse = ObjectPath::from_static_str_unchecked(MOUSE);
    stand.signal(":1.7", UPOWER_PATH, UPOWER, "DeviceRemoved", &mouse);
    view(&follower, |view| view.list("batteries").len() == 1);
    stand.signal(":1.7", UPOWER_PATH, UPOWER, "DeviceAdded", &mouse);
    view(&follower, |view| view.list("batteries").len() == 2);
}

/// A desktop machine: UPower is there, and there is no battery to speak of.
#[test]
fn a_machine_with_no_battery_says_so() {
    let stand = laptop();
    lock(&stand.inner)
        .tree
        .merge(DISPLAY, DEVICE, props([("Type", Value::from(0u32))]));
    let follower = Follower::start(Some(stand.address.clone()), UPower).expect("followed");
    let seen = view(&follower, |view| view.available);
    assert!(!seen.flag("hasBattery"));
    assert_eq!(seen.values["level"], Json::Null);
}

/// The profiles by either of the daemon's names, and only one it has.
#[test]
fn a_profile_is_set_by_either_name() {
    for old in [false, true] {
        let logic = Profiles { old };
        let (path, interface) = logic.at();
        let profile =
            |name: &'static str| std::collections::HashMap::from([("Profile", Value::from(name))]);
        let stand = Stand::new(
            interface,
            [(
                path,
                interface,
                props([
                    ("ActiveProfile", Value::from("balanced")),
                    ("PerformanceDegraded", Value::from("")),
                    (
                        "Profiles",
                        Value::from(vec![profile("power-saver"), profile("balanced")]),
                    ),
                ]),
            )],
        );
        stand.answers("Set", |_, _| Said::Values(Vec::new()));
        let follower = Follower::start(Some(stand.address.clone()), logic).expect("followed");
        let seen = view(&follower, |view| view.available);
        assert_eq!(
            seen.values["profiles"],
            Json::List(vec![
                Json::Text("power-saver".to_owned()),
                Json::Text("balanced".to_owned())
            ])
        );
        follower.ask(ask("power.profile", r#"{"value":"warp"}"#));
        assert_eq!(refusal(&follower).1, "unknown-profile");
        follower.ask(ask("power.profile", r#"{"value":"power-saver"}"#));
        let (_, args) = stand.asked("Set");
        assert_eq!(as_str(unwrap(&args[2])), "power-saver");
    }
}
