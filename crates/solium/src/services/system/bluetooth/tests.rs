//! BlueZ's part against a stand-in: no radio is anywhere near.

use super::{super::bus::tests::*, *};
use crate::services::{
    notifications::server::lock,
    system::{bus::Follower, tree::Props},
};

const HCI: &str = "/org/bluez/hci0";
const BUDS: &str = "/org/bluez/hci0/dev_AA";
const KEYS: &str = "/org/bluez/hci0/dev_BB";
const AGENT: &str = "org.bluez.Agent1";

fn device(name: &'static str, address: &'static str, paired: bool, near: bool) -> Props {
    let mut held = props([
        ("Adapter", path(HCI)),
        ("Address", Value::from(address)),
        ("Alias", Value::from(name)),
        ("Icon", Value::from("audio-headset")),
        ("Paired", Value::from(paired)),
        ("Trusted", Value::from(paired)),
        ("Connected", Value::from(false)),
    ]);
    if near {
        held.extend(props([("RSSI", Value::from(-60_i16))]));
    }
    held
}

fn path(path: &'static str) -> Value<'static> {
    Value::ObjectPath(ObjectPath::from_static_str_unchecked(path))
}

fn desk() -> Stand {
    let stand = Stand::new(
        "org.bluez",
        [
            (
                HCI,
                ADAPTER,
                props([
                    ("Alias", Value::from("laptop")),
                    ("Powered", Value::from(true)),
                    ("Discovering", Value::from(false)),
                ]),
            ),
            (BUDS, DEVICE, device("Buds", "AA", true, false)),
            (BUDS, BATTERY, props([("Percentage", Value::from(70u8))])),
            (KEYS, DEVICE, device("Keys", "BB", false, true)),
        ],
    );
    for method in ["Set", "Connect", "RegisterAgent", "CancelPairing"] {
        stand.answers(method, |_, _| Said::Values(Vec::new()));
    }
    stand
}

fn follow(stand: &Stand) -> Follower {
    let follower =
        Follower::start(Some(stand.address.clone()), Bluez::default()).expect("followed");
    view(&follower, |view| view.available);
    follower
}

fn of<'r>(rows: &'r [Row], id: &str, key: &str) -> &'r Json {
    rows.iter()
        .find(|row| row["id"] == Json::Text(id.to_owned()))
        .and_then(|row| row.get(key))
        .unwrap_or(&Json::Null)
}

/// A machine with no adapter has no Bluetooth, whatever runs on it.
#[test]
fn a_machine_with_no_adapter_has_none() {
    let stand = desk();
    lock(&stand.inner).tree.objects.remove(HCI);
    let follower =
        Follower::start(Some(stand.address.clone()), Bluez::default()).expect("followed");
    assert!(!view(&follower, |_| true).available);
    stand.add(HCI, ADAPTER, props([("Powered", Value::from(false))]));
    let plugged = view(&follower, |view| view.available);
    assert!(!plugged.flag("powered"));
}

#[test]
fn known_devices_come_first_with_their_battery() {
    let stand = desk();
    let follower =
        Follower::start(Some(stand.address.clone()), Bluez::default()).expect("followed");
    let seen = view(&follower, |view| view.available);
    let devices = seen.list("devices");
    assert_eq!(devices[0]["name"], Json::Text("Buds".to_owned()));
    assert_eq!(devices[0]["battery"], Json::Number(0.7));
    assert_eq!(devices[1]["near"], Json::Bool(true));
    assert_eq!(devices[1]["battery"], Json::Null);
}

/// **A pairing waits for the user, and ends with the device trusted and
/// connected**: the agent is made known first, the question is put up, and
/// BlueZ is answered only once the user has said.
#[test]
fn a_pairing_asks_waits_and_ends_trusted_and_connected() {
    let stand = desk();
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    stand.answers("Pair", move |_, _| {
        // Not answered by the stand-in's one thread: the follower's other
        // calls would wait for it. What follows a `Pair` that came back is
        // `answered`'s, and played below.
        let _ = lock(&wait).try_recv();
        Said::Never
    });
    let follower = follow(&stand);
    follower.ask(ask("bluetooth.pair", r#"{"id":"BB"}"#));
    let (_, agent) = stand.asked("RegisterAgent");
    assert_eq!(as_str(unwrap(&agent[0])), AGENT_PATH);
    assert_eq!(stand.asked("Pair").0, KEYS);
    drop(done);

    let object = ObjectPath::from_static_str_unchecked(KEYS);
    let reply = stand.call_back(AGENT_PATH, AGENT, "RequestConfirmation", &(object, 42u32));
    let asked = view(&follower, |view| view.values["asking"] != Json::Null);
    let asking = &asked.values["asking"];
    assert_eq!(
        asking.get("question"),
        Some(&Json::Text("confirm".to_owned()))
    );
    assert_eq!(asking.get("code"), Some(&Json::Text("000042".to_owned())));
    assert_eq!(asking.get("name"), Some(&Json::Text("Keys".to_owned())));
    assert_eq!(
        of(asked.list("devices"), "BB", "busy"),
        &Json::Text("pairing".to_owned())
    );
    assert!(reply.try_recv().is_err(), "answered before the user did");

    follower.ask(ask("bluetooth.answer", r#"{"value":true}"#));
    assert!(reply.recv_timeout(WITHIN).expect("a reply").is_ok());
    view(&follower, |view| view.values["asking"] == Json::Null);
}

/// What follows a pairing that came back.
#[test]
fn a_device_paired_is_trusted_and_connected() {
    let mut tree = Tree::default();
    tree.put(HCI, ADAPTER, props([("Powered", Value::from(true))]));
    tree.put(KEYS, DEVICE, device("Keys", "BB", true, true));
    let mut bluez = Bluez::default();
    let calls = bluez.answered(&tree, &format!("paired {KEYS}"), Ok(Value::from(true)));
    let made: Vec<&str> = calls.iter().map(|call| call.method).collect();
    assert_eq!(made, ["Set", "Connect"]);
    assert_eq!(as_str(unwrap(&calls[0].args[1])), "Trusted");
    // And one refused is over, with nothing of it left showing.
    bluez.busy.insert(KEYS.to_owned(), "pairing");
    let calls = bluez.answered(
        &tree,
        &format!("paired {KEYS}"),
        Err("org.bluez.Error.AuthenticationFailed"),
    );
    assert!(calls.is_empty());
    assert!(bluez.busy.is_empty());
}

#[test]
fn every_question_bluez_has_is_put_and_answered_in_its_own_type() {
    let mut tree = Tree::default();
    tree.put(HCI, ADAPTER, props([("Powered", Value::from(true))]));
    let object = || path(KEYS);
    for (method, args, answer, reply) in [
        (
            "RequestPinCode",
            vec![object()],
            r#"{"value":"1234"}"#,
            Reply::Done(Some(Value::from("1234"))),
        ),
        (
            "RequestPasskey",
            vec![object()],
            r#"{"value":"001234"}"#,
            Reply::Done(Some(Value::U32(1234))),
        ),
        (
            "RequestConfirmation",
            vec![object(), Value::from(7u32)],
            r#"{"value":false}"#,
            Reply::Refused(REJECTED),
        ),
        (
            "RequestAuthorization",
            vec![object()],
            r#"{"value":true}"#,
            Reply::Done(None),
        ),
    ] {
        let mut bluez = Bluez::default();
        assert_eq!(bluez.called(&tree, method, &args), Reply::Later, "{method}");
        assert!(bluez.replies().is_none(), "{method}");
        bluez
            .ask(&tree, ask("bluetooth.answer", answer))
            .expect("answered");
        assert_eq!(bluez.replies(), Some(reply), "{method}");
    }
    // A code to type on the device has nothing to answer, and BlueZ goes on.
    let mut bluez = Bluez::default();
    let shown = [object(), Value::from(123_456u32), Value::from(0u16)];
    assert_eq!(
        bluez.called(&tree, "DisplayPasskey", &shown),
        Reply::Done(None)
    );
    assert_eq!(
        bluez.asking.as_ref().map(|it| it.code.as_str()),
        Some("123456")
    );
    assert!(
        bluez
            .ask(&tree, ask("bluetooth.answer", r#"{"value":true}"#))
            .is_err()
    );
    // Too long a PIN is not sent, and the question stays.
    let mut bluez = Bluez::default();
    bluez.called(&tree, "RequestPinCode", &[object()]);
    let long = ask("bluetooth.answer", r#"{"value":"12345678901234567"}"#);
    assert_eq!(bluez.ask(&tree, long).err(), Some("bad-data"));
    assert!(bluez.asking.is_some());
}

/// Nobody but BlueZ asks the agent anything.
#[test]
fn a_service_of_a_device_nobody_is_pairing_is_refused() {
    let mut bluez = Bluez::default();
    let args = [path(KEYS), Value::from("uuid")];
    let tree = Tree::default();
    assert_eq!(
        bluez.called(&tree, "AuthorizeService", &args),
        Reply::Refused(REJECTED)
    );
    bluez.busy.insert(KEYS.to_owned(), "pairing");
    assert_eq!(
        bluez.called(&tree, "AuthorizeService", &args),
        Reply::Done(None)
    );
}

/// Airplane mode turns it off, and on again only if it was on.
#[test]
fn grounded_it_comes_back_only_if_it_was_on() {
    for was in [true, false] {
        let mut tree = Tree::default();
        tree.put(HCI, ADAPTER, props([("Powered", Value::from(was))]));
        let mut bluez = Bluez::default();
        let down = bluez
            .ask(&tree, ask(super::super::GROUND, r#"{"value":true}"#))
            .expect("grounded");
        assert_eq!(down.len(), usize::from(was));
        tree.put(HCI, ADAPTER, props([("Powered", Value::from(false))]));
        // Airplane mode asked for again while it is on is no news, and what
        // was on is not forgotten for it.
        let again = bluez
            .ask(&tree, ask(super::super::GROUND, r#"{"value":true}"#))
            .expect("grounded already");
        assert!(again.is_empty(), "{again:?}");
        let up = bluez
            .ask(&tree, ask(super::super::GROUND, r#"{"value":false}"#))
            .expect("back");
        assert_eq!(up.len(), usize::from(was));
        if was {
            assert_eq!(unwrap(&down[0].args[2]), &Value::Bool(false));
            assert_eq!(unwrap(&up[0].args[2]), &Value::Bool(true));
        }
    }
}
