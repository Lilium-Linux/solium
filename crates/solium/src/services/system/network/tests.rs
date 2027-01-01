//! NetworkManager's part against a stand-in: no network is anywhere near.

use super::{super::bus::tests::*, *};
use crate::services::{
    notifications::server::lock,
    system::{bus::Follower, tree::Props},
};

const WLAN: &str = "/org/freedesktop/NetworkManager/Devices/2";
const CAFE: &str = "/org/freedesktop/NetworkManager/AccessPoint/1";
const HOME: &str = "/org/freedesktop/NetworkManager/AccessPoint/2";
const HOME_FAR: &str = "/org/freedesktop/NetworkManager/AccessPoint/3";
const SAVED_HOME: &str = "/org/freedesktop/NetworkManager/Settings/1";
const SAVED_VPN: &str = "/org/freedesktop/NetworkManager/Settings/2";
const SAVED_NEW: &str = "/org/freedesktop/NetworkManager/Settings/9";
const ACTIVE_NEW: &str = "/org/freedesktop/NetworkManager/ActiveConnection/9";

fn path(path: &'static str) -> Value<'static> {
    Value::ObjectPath(ObjectPath::from_static_str_unchecked(path))
}

fn paths(all: &[&'static str]) -> Value<'static> {
    Value::from(
        all.iter()
            .map(|path| ObjectPath::from_static_str_unchecked(path))
            .collect::<Vec<_>>(),
    )
}

fn point(ssid: &'static str, strength: u8, rsn: u32) -> Props {
    props([
        ("Ssid", Value::from(ssid.as_bytes().to_vec())),
        ("Strength", Value::from(strength)),
        ("RsnFlags", Value::from(rsn)),
        ("WpaFlags", Value::from(0u32)),
        ("Flags", Value::from(u32::from(rsn != 0))),
        ("Frequency", Value::from(5180u32)),
    ])
}

/// A laptop with a cable out, in reach of a café's network with a password
/// and of its own home's twice, which it has saved, with a VPN beside it.
fn desk() -> Stand {
    let stand = Stand::new(
        MANAGER,
        [
            (
                MANAGER_PATH,
                MANAGER,
                props([
                    ("State", Value::from(20u32)),
                    ("Connectivity", Value::from(0u32)),
                    ("PrimaryConnection", path("/")),
                    ("PrimaryConnectionType", Value::from("")),
                    ("WirelessEnabled", Value::from(true)),
                    ("WirelessHardwareEnabled", Value::from(true)),
                    ("WwanEnabled", Value::from(false)),
                ]),
            ),
            (
                WLAN,
                DEVICE,
                props([
                    ("Interface", Value::from("wlan0")),
                    ("DeviceType", Value::from(2u32)),
                    ("State", Value::from(30u32)),
                    ("StateReason", Value::from((0u32, 0u32))),
                    ("ActiveConnection", path("/")),
                    ("Ip4Config", path("/")),
                ]),
            ),
            (
                WLAN,
                WIRELESS,
                props([
                    ("AccessPoints", paths(&[CAFE, HOME, HOME_FAR])),
                    ("LastScan", Value::from(1_i64)),
                ]),
            ),
            (CAFE, POINT, point("Café", 41, 0x100)),
            (HOME, POINT, point("Home", 82, 0x100)),
            (HOME_FAR, POINT, point("Home", 30, 0x100)),
            (SAVED_HOME, SAVED, Props::new()),
            (SAVED_VPN, SAVED, Props::new()),
        ],
    );
    stand.answers("GetSettings", |_, _| Said::Values(vec![saved_home()]));
    stand
}

fn groups(all: &[(&str, &[(&str, Value<'static>)])]) -> Value<'static> {
    settings_value(
        all.iter()
            .map(|(name, values)| {
                let values = values
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), value.try_clone().expect("cloned")))
                    .collect();
                ((*name).to_owned(), values)
            })
            .collect(),
    )
    .expect("settings")
}

fn saved_home() -> Value<'static> {
    groups(&[
        (
            "connection",
            &[
                ("id", Value::from("Home")),
                ("type", Value::from("802-11-wireless")),
                ("uuid", Value::from("home-uuid")),
            ],
        ),
        (
            "802-11-wireless",
            &[("ssid", Value::from(b"Home".to_vec()))],
        ),
    ])
}

fn follow(stand: &Stand) -> Follower {
    let follower =
        Follower::start(Some(stand.address.clone()), Manager::default()).expect("followed");
    view(&follower, |view| !view.list("accessPoints").is_empty());
    follower
}

fn of<'r>(rows: &'r [Row], id: &str, key: &str) -> &'r Json {
    rows.iter()
        .find(|row| row["id"] == Json::Text(id.to_owned()))
        .and_then(|row| row.get(key))
        .unwrap_or(&Json::Null)
}

fn typed(password: &str) -> Ask {
    let mut secret = solium_auth::Secret::new();
    secret.push_str(password);
    Ask {
        secret: Some(secret),
        ..ask("network.answer", "{}")
    }
}

/// One network is one row however many access points it has, by the
/// strongest of them, and says whether it is saved and what it asks for.
#[test]
fn a_network_is_one_row_by_its_strongest_access_point() {
    let stand = desk();
    let follower =
        Follower::start(Some(stand.address.clone()), Manager::default()).expect("followed");
    let view = view(&follower, |view| view.available);
    let points = view.list("accessPoints");
    assert_eq!(points.len(), 2, "{points:?}");
    assert_eq!(points[0]["ssid"], Json::Text("Home".to_owned()));
    assert_eq!(points[0]["signal"], Json::Number(0.8));
    assert_eq!(points[0]["saved"], Json::Bool(true));
    assert_eq!(points[0]["band"], Json::Text("5".to_owned()));
    assert_eq!(of(points, "psk:Café", "saved"), &Json::Bool(false));
    assert_eq!(of(points, "psk:Café", "secured"), &Json::Bool(true));
    assert_eq!(view.values["state"], Json::Text("disconnected".to_owned()));
    assert_eq!(
        of(view.list("devices"), "wlan0", "state"),
        &Json::Text("disconnected".to_owned())
    );
}

#[test]
fn a_signal_that_wavers_changes_nothing_shown() {
    let stand = desk();
    let follower = follow(&stand);
    stand.change(HOME, POINT, props([("Strength", Value::from(81u8))]));
    stand.change(HOME, POINT, props([("Strength", Value::from(60u8))]));
    match follower.facts.recv_timeout(WITHIN) {
        Ok(super::super::bus::Fact::View(view)) => assert_eq!(
            of(view.list("accessPoints"), "psk:Home", "signal"),
            &Json::Number(0.6)
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_access_points_flags_say_what_it_asks_for() {
    for (flags, wpa, rsn, wanted) in [
        (0u32, 0u32, 0u32, Security::Open),
        (1, 0, 0, Security::Wep),
        (1, 0x100, 0, Security::Psk),
        (1, 0, 0x188, Security::Psk),
        (1, 0, 0x400, Security::Sae),
        // Both, as a router between the two has: the older, which the
        // password of either is given as.
        (1, 0, 0x500, Security::Psk),
        (1, 0, 0x200, Security::Enterprise),
        // Enhanced open: encrypted, and nothing to type.
        (0, 0, 0x800, Security::Open),
    ] {
        let held = props([
            ("Flags", Value::from(flags)),
            ("WpaFlags", Value::from(wpa)),
            ("RsnFlags", Value::from(rsn)),
        ]);
        assert_eq!(
            Security::of(At(Some(&held))),
            wanted,
            "{flags:x} {wpa:x} {rsn:x}"
        );
    }
}

#[test]
fn each_security_gives_its_password_its_own_way() {
    for (security, management, field) in [
        (Security::Psk, "wpa-psk", "psk"),
        (Security::Sae, "sae", "psk"),
        (Security::Wep, "none", "wep-key0"),
    ] {
        let group = security_group(security, "secret words");
        assert_eq!(as_str(&group["key-mgmt"]), management);
        assert_eq!(as_str(&group[field]), "secret words");
    }
}

/// A saved network is joined with what it was saved with, and nothing is
/// asked.
#[test]
fn a_saved_network_is_joined_without_a_question() {
    let stand = desk();
    stand.answers("ActivateConnection", |_, _| {
        Said::Values(vec![path(ACTIVE_NEW)])
    });
    let follower = follow(&stand);
    follower.ask(ask("network.connect", r#"{"id":"psk:Home"}"#));
    let (_, args) = stand.asked("ActivateConnection");
    let sent: Vec<&str> = args.iter().map(|arg| as_str(unwrap(arg))).collect();
    assert_eq!(sent, [SAVED_HOME, WLAN, HOME]);
}

/// **A new network's password is asked for, and a wrong one asked for
/// again**: the connection NetworkManager made with it is taken back, so the
/// network is no more saved than it was.
#[test]
fn a_wrong_password_is_asked_for_again_and_leaves_no_network_behind() {
    let stand = desk();
    stand.answers("AddAndActivateConnection", |_, _| {
        Said::Values(vec![path(SAVED_NEW), path(ACTIVE_NEW)])
    });
    stand.answers("Delete", |_, _| Said::Values(Vec::new()));
    let follower = follow(&stand);

    follower.ask(ask("network.connect", r#"{"id":"psk:Café"}"#));
    let asked = view(&follower, |view| view.values["asking"] != Json::Null);
    let asking = &asked.values["asking"];
    assert_eq!(asking.get("ssid"), Some(&Json::Text("Café".to_owned())));
    assert_eq!(asking.get("wrong"), Some(&Json::Bool(false)));
    assert!(
        !stand
            .heard()
            .contains(&"AddAndActivateConnection".to_owned())
    );

    // Too short for any such network: not even tried.
    follower.ask(typed("short"));
    assert_eq!(refusal(&follower).1, "bad-password");

    follower.ask(typed("a wrong password"));
    let (_, args) = stand.asked("AddAndActivateConnection");
    let sent = flattened(unwrap(&args[0]))
        .into_iter()
        .map(|(key, value)| (key, as_str(value).to_owned()))
        .collect::<Vec<_>>();
    assert!(
        sent.contains(&(
            "802-11-wireless-security.psk".to_owned(),
            "a wrong password".to_owned()
        )),
        "{sent:?}"
    );
    let trying = view(&follower, |view| {
        of(view.list("accessPoints"), "psk:Café", "connecting") == &Json::Bool(true)
    });
    assert_eq!(trying.values["asking"], Json::Null);

    // The supplicant ran out of time, as it does with a wrong password.
    stand.add(
        ACTIVE_NEW,
        ACTIVE,
        props([
            ("Connection", path(SAVED_NEW)),
            ("State", Value::from(1u32)),
            ("Uuid", Value::from("new-uuid")),
            ("SpecificObject", path(CAFE)),
        ]),
    );
    stand.change(
        WLAN,
        DEVICE,
        props([
            ("State", Value::from(DEVICE_FAILED)),
            ("StateReason", Value::from((DEVICE_FAILED, 7u32))),
        ]),
    );
    stand.change(
        ACTIVE_NEW,
        ACTIVE,
        props([("State", Value::from(DEACTIVATED))]),
    );
    let again = view(&follower, |view| view.values["asking"] != Json::Null);
    assert_eq!(again.values["asking"].get("wrong"), Some(&Json::Bool(true)));
    assert_eq!(stand.asked("Delete").0, SAVED_NEW);
}

/// A connection that came up is done: nothing is asked and nothing deleted.
#[test]
fn a_right_password_ends_the_question() {
    let stand = desk();
    stand.answers("AddAndActivateConnection", |_, _| {
        Said::Values(vec![path(SAVED_NEW), path(ACTIVE_NEW)])
    });
    let follower = follow(&stand);
    follower.ask(ask("network.connect", r#"{"id":"psk:Café"}"#));
    view(&follower, |view| view.values["asking"] != Json::Null);
    follower.ask(typed("the right password"));
    stand.asked("AddAndActivateConnection");
    stand.add(
        ACTIVE_NEW,
        ACTIVE,
        props([
            ("Connection", path(SAVED_NEW)),
            ("State", Value::from(ACTIVATED)),
            ("Id", Value::from("Café")),
            ("SpecificObject", path(CAFE)),
        ]),
    );
    let up = view(&follower, |view| {
        of(view.list("accessPoints"), "psk:Café", "active") == &Json::Bool(true)
            && of(view.list("accessPoints"), "psk:Café", "connecting") == &Json::Bool(false)
    });
    assert_eq!(up.values["asking"], Json::Null);
    assert!(!stand.heard().contains(&"Delete".to_owned()));
}

/// A company's network needs more than one field takes, and says so.
#[test]
fn an_enterprise_network_is_refused_by_name() {
    let stand = desk();
    lock(&stand.inner)
        .tree
        .put(CAFE, POINT, point("Office", 70, 0x200));
    let follower = follow(&stand);
    follower.ask(ask("network.connect", r#"{"id":"enterprise:Office"}"#));
    assert_eq!(
        refusal(&follower),
        ("network.connect".to_owned(), "enterprise".to_owned())
    );
}

/// A scan is asked of the device, and is over when NetworkManager says when
/// it last looked.
#[test]
fn a_scan_lasts_until_the_device_has_looked() {
    let stand = desk();
    stand.answers("RequestScan", |_, _| Said::Values(Vec::new()));
    let follower = follow(&stand);
    follower.ask(ask("network.scan", "{}"));
    view(&follower, |view| view.flag("scanning"));
    stand.change(WLAN, WIRELESS, props([("LastScan", Value::from(2_i64))]));
    view(&follower, |view| !view.flag("scanning"));
}

/// **Airplane mode turns off what was on, and puts back only that**; and
/// Wi-Fi turned on by anyone ends it.
#[test]
fn airplane_mode_puts_back_what_was_on() {
    let stand = desk();
    let apply = |inner: &mut Inner, args: &[Value<'_>]| {
        let name = as_str(unwrap(&args[1])).to_owned();
        let value = OwnedValue::try_from(unwrap(&args[2])).expect("owned");
        inner
            .tree
            .merge(MANAGER_PATH, MANAGER, Props::from([(name, value)]));
        Said::Values(Vec::new())
    };
    stand.answers("Set", apply);
    let follower = follow(&stand);
    let wifi = |on: bool| {
        stand.change(
            MANAGER_PATH,
            MANAGER,
            props([("WirelessEnabled", Value::from(on))]),
        );
    };
    follower.ask(ask("network.airplane", r#"{"value":true}"#));
    stand.asked("Set");
    wifi(false);
    let flying = view(&follower, |view| view.flag("airplane"));
    assert!(!flying.flag("wifi"));
    lock(&stand.inner).heard.clear();
    follower.ask(ask("network.airplane", r#"{"value":"toggle"}"#));
    let (_, args) = stand.asked("Set");
    assert_eq!(as_str(unwrap(&args[1])), "WirelessEnabled");
    wifi(true);
    view(&follower, |view| {
        view.flag("wifi") && !view.flag("airplane")
    });
    // The modem was off before, and stays off.
    assert_eq!(stand.heard(), ["Set"]);
}

/// A VPN is a row of its own, turned on by its own id.
#[test]
fn a_vpn_is_listed_and_switched() {
    let stand = desk();
    stand.answers("GetSettings", |_, _| {
        Said::Values(vec![groups(&[(
            "connection",
            &[
                ("id", Value::from("Work")),
                ("type", Value::from("wireguard")),
                ("uuid", Value::from("work-uuid")),
            ],
        )])])
    });
    stand.answers("ActivateConnection", |_, _| {
        Said::Values(vec![path(ACTIVE_NEW)])
    });
    let follower =
        Follower::start(Some(stand.address.clone()), Manager::default()).expect("followed");
    let seen = view(&follower, |view| view.available);
    assert_eq!(
        of(seen.list("vpns"), "work-uuid", "name"),
        &Json::Text("Work".to_owned())
    );
    follower.ask(ask("network.vpn", r#"{"id":"work-uuid","value":true}"#));
    stand.asked("ActivateConnection");
}

/// A saved network whose password has changed keeps everything else it was
/// given, and the new one is NetworkManager's to hold, not an agent's.
#[test]
fn a_new_password_keeps_the_rest_of_a_saved_network() {
    let before = groups(&[
        ("connection", &[("id", Value::from("Home"))]),
        (
            "802-11-wireless-security",
            &[
                ("key-mgmt", Value::from("wpa-psk")),
                ("psk-flags", Value::from(1u32)),
            ],
        ),
        ("ipv4", &[("method", Value::from("manual"))]),
    ]);
    let after = with_secret(&before, Security::Psk, "another one").expect("settings");
    let after = flattened(&after);
    let value = |key: &str| {
        after
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| *value)
            .expect("there")
    };
    assert_eq!(as_str(value("ipv4.method")), "manual");
    assert_eq!(as_str(value("802-11-wireless-security.psk")), "another one");
    assert_eq!(
        crate::services::system::tree::number(value("802-11-wireless-security.psk-flags")),
        Some(0.0)
    );
}
