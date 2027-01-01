//! logind, as `Session`: what may be done to the machine and the session,
//! and who is holding it off. Locking before sleep is `crate::logind`'s.

use zbus::zvariant::Value;

use super::{
    Row, View,
    bus::{Ask, Call, Logic, Query, Spec},
    text,
    tree::{Tree, as_str, number, unwrap},
};
use crate::json::Json;

const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

const fn query(method: &'static str) -> Query {
    Query {
        interface: MANAGER,
        method,
        signal: "PrepareForSleep",
    }
}

const QUERIES: [Query; 5] = [
    query("CanSuspend"),
    query("CanHibernate"),
    query("CanReboot"),
    query("CanPowerOff"),
    query("ListInhibitors"),
];

#[derive(Debug, Default)]
pub(crate) struct Login;

/// `tests::what_is_allowed_is_what_logind_answers`.
fn allowed(tree: &Tree, method: &str) -> bool {
    // "challenge" is yes, once polkit has asked for a password.
    matches!(tree.at(PATH, MANAGER).text(method), "yes" | "challenge")
}

fn inhibitors(tree: &Tree) -> Vec<Row> {
    let Some(Value::Array(all)) = tree.at(PATH, MANAGER).value("ListInhibitors") else {
        return Vec::new();
    };
    all.iter()
        .filter_map(|each| {
            let Value::Structure(each) = unwrap(each) else {
                return None;
            };
            let [what, who, why, mode, _user, pid] = each.fields() else {
                return None;
            };
            let word = |value: &Value<'_>| text(as_str(unwrap(value)));
            let pid = number(unwrap(pid)).unwrap_or(0.0);
            let (what, who, mode) = (word(what), word(who), word(mode));
            Some(Row::from([
                ("id", Json::Text(format!("{pid}:{who}:{what}:{mode}"))),
                (
                    "what",
                    Json::List(
                        what.split(':')
                            .map(|each| Json::Text(each.to_owned()))
                            .collect(),
                    ),
                ),
                ("who", Json::Text(who)),
                ("why", Json::Text(word(why))),
                // One that blocks is why nothing happens; one that delays
                // only has something to finish first.
                ("blocks", Json::Bool(mode != "delay")),
                ("pid", Json::Number(pid)),
            ]))
        })
        .fold(Vec::new(), |mut rows: Vec<Row>, row| {
            // One program may hold the same thing twice; a row's id is its
            // own.
            if !rows.iter().any(|each| each.get("id") == row.get("id")) {
                rows.push(row);
            }
            rows
        })
}

impl Logic for Login {
    fn spec(&self) -> Spec {
        Spec {
            name: "session",
            service: "org.freedesktop.login1",
            start: false,
            manager: None,
            fixed: &[(PATH, MANAGER)],
            interfaces: &[],
            listing: None,
            // Asked again whenever logind says an inhibitor came or went,
            // which changes `BlockInhibited` or `DelayInhibited`, and on
            // waking.
            queries: &QUERIES,
        }
    }

    fn view(&self, tree: Option<&Tree>) -> View {
        let Some(tree) = tree else {
            return View::absent(&["inhibitors"]);
        };
        let can = |method| Json::Bool(allowed(tree, method));
        View {
            available: true,
            values: Row::from([
                ("canSuspend", can("CanSuspend")),
                ("canHibernate", can("CanHibernate")),
                ("canRestart", can("CanReboot")),
                ("canPowerOff", can("CanPowerOff")),
            ]),
            lists: vec![("inhibitors", inhibitors(tree))],
        }
    }

    fn ask(&mut self, tree: &Tree, ask: Ask) -> Result<Vec<Call>, &'static str> {
        let (question, method) = match ask.action.as_str() {
            "session.suspend" => ("CanSuspend", "Suspend"),
            "session.hibernate" => ("CanHibernate", "Hibernate"),
            "session.restart" => ("CanReboot", "Reboot"),
            "session.power_off" => ("CanPowerOff", "PowerOff"),
            _ => return Err("unknown-action"),
        };
        if !allowed(tree, question) {
            return Err("not-allowed");
        }
        // Interactive: polkit may ask for a password, where it must.
        Ok(vec![
            Call::new(PATH, MANAGER, method).with([Value::from(true)]),
        ])
    }
}

#[cfg(test)]
mod tests;
