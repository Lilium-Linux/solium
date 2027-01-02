//! BlueZ: the adapter, the devices known and near, and pairing.
//!
//! **BlueZ asks, and a scene answers.** To pair, BlueZ calls an agent with a
//! question: does this number match, what is the code, show this one. Solium
//! is the agent of the pairings it starts itself, and of no others, so a
//! desktop's own agent beside it is never put aside. The question is a value
//! of the view (`asking`); BlueZ waits for `bluetooth.answer`, for as long as
//! it likes (`tests::a_pairing_asks_waits_and_ends_trusted_and_connected`).

use std::collections::BTreeMap;

use zbus::zvariant::{ObjectPath, Value};

use super::{
    Row, View,
    bus::{Ask, Call, Logic, Reply, Spec},
    fraction, text,
    tree::{Tree, as_str, number, unwrap},
};
use crate::{json::Json, services::notifications::icon_name};

const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const AGENTS: &str = "org.bluez.AgentManager1";
const AGENTS_PATH: &str = "/org/bluez";
const AGENT_PATH: &str = "/org/solium/agent";
const REJECTED: &str = "org.bluez.Error.Rejected";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Question {
    /// A PIN, letters and digits, up to 16.
    Pin,
    /// Six digits shown on the other device.
    Passkey,
    /// Is this the number the other device shows?
    Confirm,
    /// May it pair at all?
    Authorize,
    /// Nothing to answer: type this on the other device.
    Show,
}

impl Question {
    const fn name(self) -> &'static str {
        match self {
            Self::Pin => "pin",
            Self::Passkey => "passkey",
            Self::Confirm => "confirm",
            Self::Authorize => "authorize",
            Self::Show => "show",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Asking {
    device: String,
    question: Question,
    code: String,
}

#[derive(Debug, Default)]
pub(crate) struct Bluez {
    asking: Option<Asking>,
    reply: Option<Reply>,
    /// What each device is in the middle of, by its path.
    busy: BTreeMap<String, &'static str>,
    /// Airplane mode turned it off.
    grounded: bool,
    /// Registered since BlueZ appeared.
    agent: bool,
}

/// The adapter in use: the first that is on, else the first there is.
fn adapter(tree: &Tree) -> Option<&str> {
    tree.with(ADAPTER)
        .find(|(_, adapter)| adapter.flag("Powered"))
        .or_else(|| tree.with(ADAPTER).next())
        .map(|(path, _)| path)
}

impl Bluez {
    fn devices(&self, tree: &Tree) -> Vec<Row> {
        let here = adapter(tree).unwrap_or_default();
        let mut rows: Vec<(u8, String, Row)> = tree
            .with(DEVICE)
            .filter(|(_, device)| device.text("Adapter") == here)
            .filter_map(|(path, device)| {
                let known = device.flag("Paired") || device.flag("Trusted");
                let connected = device.flag("Connected");
                let near = device.number("RSSI").is_some() || connected;
                let busy = self.busy.get(path).copied();
                if !known && !near && busy.is_none() {
                    return None;
                }
                let name = text(device.text("Alias"));
                let level = tree.at(path, BATTERY).number("Percentage");
                let order = if connected {
                    0
                } else if known {
                    1
                } else {
                    2
                };
                Some((
                    order,
                    name.to_lowercase(),
                    Row::from([
                        ("id", Json::Text(text(device.text("Address")))),
                        ("name", Json::Text(name)),
                        (
                            "icon",
                            Json::Text(icon_name(device.text("Icon")).to_owned()),
                        ),
                        ("paired", Json::Bool(device.flag("Paired"))),
                        ("trusted", Json::Bool(device.flag("Trusted"))),
                        ("connected", Json::Bool(connected)),
                        ("near", Json::Bool(near)),
                        ("busy", Json::Text(busy.unwrap_or("").to_owned())),
                        (
                            "battery",
                            level.map_or(Json::Null, |level| fraction(level / 100.0)),
                        ),
                    ]),
                ))
            })
            .collect();
        rows.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        rows.into_iter().map(|(_, _, row)| row).collect()
    }

    fn find(tree: &Tree, ask: &Ask) -> Result<String, &'static str> {
        let id = ask.text("id")?;
        tree.with(DEVICE)
            .find(|(_, device)| device.text("Address") == id)
            .map(|(path, _)| path.to_owned())
            .ok_or("unknown-device")
    }

    /// Put a question up, refusing one that was.
    fn put(&mut self, device: &str, question: Question, code: String) -> Reply {
        self.asking = Some(Asking {
            device: device.to_owned(),
            question,
            code,
        });
        self.reply = None;
        if question == Question::Show {
            Reply::Done(None)
        } else {
            Reply::Later
        }
    }
}

impl Logic for Bluez {
    fn spec(&self) -> Spec {
        Spec {
            name: "bluetooth",
            service: "org.bluez",
            start: false,
            manager: Some("/"),
            fixed: &[],
            interfaces: &[ADAPTER, DEVICE, BATTERY],
            listing: None,
            queries: &[],
        }
    }

    fn view(&self, tree: Option<&Tree>) -> View {
        let Some((tree, path)) = tree.and_then(|tree| Some((tree, adapter(tree)?))) else {
            return View::absent(&["devices"]);
        };
        let adapter = tree.at(path, ADAPTER);
        let asking = self.asking.as_ref().map_or(Json::Null, |asking| {
            let device = tree.at(&asking.device, DEVICE);
            Json::Object(BTreeMap::from([
                ("id".to_owned(), Json::Text(text(device.text("Address")))),
                ("name".to_owned(), Json::Text(text(device.text("Alias")))),
                (
                    "question".to_owned(),
                    Json::Text(asking.question.name().to_owned()),
                ),
                ("code".to_owned(), Json::Text(asking.code.clone())),
            ]))
        });
        View {
            available: true,
            values: Row::from([
                ("name", Json::Text(text(adapter.text("Alias")))),
                ("powered", Json::Bool(adapter.flag("Powered"))),
                ("discovering", Json::Bool(adapter.flag("Discovering"))),
                ("discoverable", Json::Bool(adapter.flag("Discoverable"))),
                (
                    "connected",
                    Json::Number(
                        tree.with(DEVICE)
                            .filter(|(_, device)| device.flag("Connected"))
                            .count() as f64,
                    ),
                ),
                ("asking", asking),
            ]),
            lists: vec![("devices", self.devices(tree))],
        }
    }

    fn ask(&mut self, tree: &Tree, ask: Ask) -> Result<Vec<Call>, &'static str> {
        let path = adapter(tree).ok_or("no-adapter")?;
        let state = tree.at(path, ADAPTER);
        match ask.action.as_str() {
            "bluetooth.power" => {
                let on = ask.switch("value", state.flag("Powered"))?;
                // By hand, which is then what it is, airplane mode or not.
                self.grounded = false;
                Ok(vec![Call::set(path, ADAPTER, "Powered", Value::from(on))])
            }
            // Airplane mode (`super::GROUND`): off with the other radios, and
            // on again only if it was on. Asked for twice, it has not
            // forgotten that it was.
            // `tests::grounded_it_comes_back_only_if_it_was_on`.
            super::GROUND => {
                if ask.flag("value")? {
                    if !state.flag("Powered") {
                        return Ok(Vec::new());
                    }
                    self.grounded = true;
                } else if !std::mem::take(&mut self.grounded) {
                    return Ok(Vec::new());
                }
                let on = Value::from(!self.grounded);
                Ok(vec![Call::set(path, ADAPTER, "Powered", on)])
            }
            "bluetooth.discoverable" => {
                let on = ask.switch("value", state.flag("Discoverable"))?;
                Ok(vec![Call::set(
                    path,
                    ADAPTER,
                    "Discoverable",
                    Value::from(on),
                )])
            }
            "bluetooth.discover" => {
                let on = ask.switch("value", state.flag("Discovering"))?;
                let method = if on {
                    "StartDiscovery"
                } else {
                    "StopDiscovery"
                };
                Ok(vec![Call::new(path, ADAPTER, method)])
            }
            "bluetooth.connect" => {
                let device = Self::find(tree, &ask)?;
                self.busy.insert(device.clone(), "connecting");
                Ok(vec![
                    Call::new(&device, DEVICE, "Connect").tagged(format!("done {device}")),
                ])
            }
            "bluetooth.disconnect" => {
                let device = Self::find(tree, &ask)?;
                self.busy.insert(device.clone(), "disconnecting");
                Ok(vec![
                    Call::new(&device, DEVICE, "Disconnect").tagged(format!("done {device}")),
                ])
            }
            "bluetooth.trust" => {
                let device = Self::find(tree, &ask)?;
                let on = ask.switch("value", tree.at(&device, DEVICE).flag("Trusted"))?;
                Ok(vec![Call::set(&device, DEVICE, "Trusted", Value::from(on))])
            }
            "bluetooth.remove" => {
                let device = Self::find(tree, &ask)?;
                let object = ObjectPath::try_from(device).map_err(|_| "unknown-device")?;
                Ok(vec![
                    Call::new(path, ADAPTER, "RemoveDevice").with([Value::ObjectPath(object)]),
                ])
            }
            "bluetooth.pair" => {
                let device = Self::find(tree, &ask)?;
                self.busy.insert(device.clone(), "pairing");
                if self.agent {
                    return Ok(vec![pair(&device)]);
                }
                let agent = ObjectPath::from_static_str_unchecked(AGENT_PATH);
                Ok(vec![
                    Call::new(AGENTS_PATH, AGENTS, "RegisterAgent")
                        .with([Value::ObjectPath(agent), Value::from("KeyboardDisplay")])
                        .tagged(format!("agent {device}")),
                ])
            }
            "bluetooth.cancel" => {
                self.asking = None;
                self.reply = Some(Reply::Refused("org.bluez.Error.Canceled"));
                Ok(self
                    .busy
                    .iter()
                    .filter(|(_, what)| **what == "pairing")
                    .map(|(device, _)| Call::new(device, DEVICE, "CancelPairing"))
                    .collect())
            }
            "bluetooth.answer" => {
                let asking = self.asking.clone().ok_or("not-asked")?;
                let reply = match asking.question {
                    Question::Show => return Err("not-asked"),
                    Question::Confirm | Question::Authorize => {
                        if ask.flag("value")? {
                            Reply::Done(None)
                        } else {
                            Reply::Refused(REJECTED)
                        }
                    }
                    Question::Pin => {
                        let pin = ask.text("value")?;
                        if pin.is_empty() || pin.len() > 16 {
                            return Err("bad-data");
                        }
                        Reply::Done(Some(Value::from(pin.to_owned())))
                    }
                    Question::Passkey => {
                        let digits = ask.text("value")?;
                        let passkey = digits
                            .parse::<u32>()
                            .ok()
                            .filter(|n| *n <= 999_999)
                            .ok_or("bad-data")?;
                        Reply::Done(Some(Value::U32(passkey)))
                    }
                };
                self.asking = None;
                self.reply = Some(reply);
                Ok(Vec::new())
            }
            _ => Err("unknown-action"),
        }
    }

    fn answered(&mut self, tree: &Tree, tag: &str, reply: Result<Value<'_>, &str>) -> Vec<Call> {
        let Some((what, device)) = tag.split_once(' ') else {
            return Vec::new();
        };
        match (what, reply) {
            // Registered before, which is as good.
            ("agent", Ok(_) | Err("org.bluez.Error.AlreadyExists")) => {
                self.agent = true;
                return vec![pair(device)];
            }
            // Paired: trusted, so it comes back by itself the next time, and
            // connected, which is what it was paired for.
            ("paired", Ok(_)) => {
                self.asking = None;
                if tree.at(device, DEVICE).exists() {
                    self.busy.insert(device.to_owned(), "connecting");
                    return vec![
                        Call::set(device, DEVICE, "Trusted", Value::from(true)),
                        Call::new(device, DEVICE, "Connect").tagged(format!("done {device}")),
                    ];
                }
            }
            ("agent" | "paired", Err(_)) => {
                self.asking = None;
            }
            _ => {}
        }
        self.busy.remove(device);
        Vec::new()
    }

    fn serves(&self) -> Option<&'static str> {
        Some(AGENT_PATH)
    }

    /// `tests::every_question_bluez_has_is_put_and_answered_in_its_own_type`.
    fn called(&mut self, _tree: &Tree, method: &str, args: &[Value<'_>]) -> Reply {
        let device = args
            .first()
            .map(|arg| as_str(unwrap(arg)))
            .unwrap_or_default();
        let second = args.get(1).map(unwrap);
        let digits = || {
            second
                .and_then(number)
                .map(|n| format!("{:06}", n as u32))
                .unwrap_or_default()
        };
        match method {
            "RequestPinCode" => self.put(device, Question::Pin, String::new()),
            "RequestPasskey" => self.put(device, Question::Passkey, String::new()),
            "RequestConfirmation" => self.put(device, Question::Confirm, digits()),
            "RequestAuthorization" => self.put(device, Question::Authorize, String::new()),
            // Told again with each digit typed on the other side.
            "DisplayPasskey" => self.put(device, Question::Show, digits()),
            "DisplayPinCode" => {
                let code = text(second.map(as_str).unwrap_or_default());
                self.put(device, Question::Show, code)
            }
            // A service of a device this pairing is with.
            "AuthorizeService" if self.busy.contains_key(device) => Reply::Done(None),
            "AuthorizeService" => Reply::Refused(REJECTED),
            "Cancel" => {
                self.asking = None;
                self.reply = Some(Reply::Refused("org.bluez.Error.Canceled"));
                Reply::Done(None)
            }
            "Release" => {
                self.agent = false;
                self.asking = None;
                Reply::Done(None)
            }
            _ => Reply::Refused("org.freedesktop.DBus.Error.UnknownMethod"),
        }
    }

    fn replies(&mut self) -> Option<Reply> {
        self.reply.take()
    }

    fn gone(&mut self) {
        *self = Self::default();
    }
}

fn pair(device: &str) -> Call {
    Call::new(device, DEVICE, "Pair").tagged(format!("paired {device}"))
}

#[cfg(test)]
mod tests;
