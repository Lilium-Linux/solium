//! logind's part against a stand-in: nothing here can suspend anything.

use super::{super::bus::tests::*, *};
use crate::services::system::bus::Follower;

fn inhibitor(who: &'static str, mode: &'static str) -> Value<'static> {
    Value::from(vec![("sleep:shutdown", who, "busy", mode, 1000u32, 77u32)])
}

fn seat(held: impl Fn() -> Value<'static> + Send + Sync + 'static) -> Stand {
    let stand = Stand::new(
        "org.freedesktop.login1",
        [(PATH, MANAGER, props([("BlockInhibited", Value::from(""))]))],
    );
    for (method, answer) in [
        ("CanSuspend", "yes"),
        ("CanHibernate", "na"),
        ("CanReboot", "challenge"),
        ("CanPowerOff", "no"),
    ] {
        stand.answers(method, move |_, _| Said::Values(vec![Value::from(answer)]));
    }
    stand.answers("ListInhibitors", move |_, _| Said::Values(vec![held()]));
    stand.answers("Suspend", |_, _| Said::Values(Vec::new()));
    stand
}

#[test]
fn what_is_allowed_is_what_logind_answers() {
    let stand = seat(|| inhibitor("Backup", "block"));
    let follower = Follower::start(Some(stand.address.clone()), Login).expect("followed");
    let seen = view(&follower, |view| view.available);
    assert!(seen.flag("canSuspend") && seen.flag("canRestart"));
    assert!(!seen.flag("canHibernate") && !seen.flag("canPowerOff"));
    let row = &seen.list("inhibitors")[0];
    assert_eq!(row["who"], Json::Text("Backup".to_owned()));
    assert_eq!(row["blocks"], Json::Bool(true));
    assert_eq!(row["pid"], Json::Number(77.0));

    // What it says no to is not even asked for.
    follower.ask(ask("session.power_off", "{}"));
    assert_eq!(
        refusal(&follower),
        ("session.power_off".to_owned(), "not-allowed".to_owned())
    );
    follower.ask(ask("session.suspend", "{}"));
    stand.asked("Suspend");
    assert!(!stand.heard().contains(&"PowerOff".to_owned()));
}

/// An inhibitor that comes is heard of, with nothing asking in between.
#[test]
fn an_inhibitor_that_comes_is_listed() {
    let count = std::sync::atomic::AtomicUsize::new(0);
    let stand = seat(move || {
        let first = count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
        inhibitor(if first { "Backup" } else { "Player" }, "delay")
    });
    let follower = Follower::start(Some(stand.address.clone()), Login).expect("followed");
    view(&follower, |view| view.available);
    stand.change(
        PATH,
        MANAGER,
        props([("BlockInhibited", Value::from("sleep"))]),
    );
    let seen = view(&follower, |view| {
        view.list("inhibitors")
            .first()
            .is_some_and(|row| row["who"] == Json::Text("Player".to_owned()))
    });
    assert_eq!(seen.list("inhibitors")[0]["blocks"], Json::Bool(false));
}
