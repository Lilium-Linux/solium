//! UPower's batteries and lid, and power-profiles-daemon's profiles: two
//! services, one `Power`.

use zbus::zvariant::Value;

use super::{
    Row, View,
    bus::{Ask, Call, Listing, Logic, Spec},
    fraction, text,
    tree::{Tree, as_str, entries, unwrap},
};
use crate::json::Json;

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";

#[derive(Debug, Default)]
pub(crate) struct UPower;

/// What a battery is of.
const fn kind_of(code: u32) -> Option<&'static str> {
    Some(match code {
        // A line in, a monitor: nothing with a charge to show.
        0 | 1 | 4 => return None,
        2 => "battery",
        3 => "ups",
        5 => "mouse",
        6 => "keyboard",
        7 => "pda",
        8 => "phone",
        9 => "media-player",
        10 => "tablet",
        11 => "computer",
        12 => "gaming-input",
        13 => "pen",
        14 => "touchpad",
        17 => "headset",
        18 => "speakers",
        19 => "headphones",
        _ => "other",
    })
}

const fn state_of(code: u32) -> &'static str {
    match code {
        1 => "charging",
        2 => "discharging",
        3 => "empty",
        4 => "full",
        5 | 6 => "waiting",
        _ => "unknown",
    }
}

/// `tests::batteries_of_the_machine_come_first_and_add_up`.
fn batteries(tree: &Tree) -> Vec<Row> {
    let mut rows: Vec<(bool, Row)> = tree
        .with(DEVICE)
        .filter_map(|(path, device)| {
            let kind = kind_of(device.code("Type"))?;
            let machine = device.flag("PowerSupply");
            if machine && !device.flag("IsPresent") {
                return None;
            }
            // Some peripherals say only "low" or "full", and a percentage
            // made up to go with it.
            let coarse = device.code("BatteryLevel") > 1;
            let model = text(device.text("Model"));
            Some((
                !machine,
                Row::from([
                    (
                        "id",
                        Json::Text(path.rsplit('/').next().unwrap_or(path).to_owned()),
                    ),
                    ("kind", Json::Text(kind.to_owned())),
                    ("name", Json::Text(model)),
                    ("machine", Json::Bool(machine)),
                    (
                        "level",
                        fraction(device.number("Percentage").unwrap_or(0.0) / 100.0),
                    ),
                    ("coarse", Json::Bool(coarse)),
                    (
                        "state",
                        Json::Text(state_of(device.code("State")).to_owned()),
                    ),
                    ("charging", Json::Bool(device.code("State") == 1)),
                    ("timeToFull", seconds(device.number("TimeToFull"))),
                    ("timeToEmpty", seconds(device.number("TimeToEmpty"))),
                ]),
            ))
        })
        .collect();
    rows.sort_by_key(|row| row.0);
    rows.into_iter().map(|(_, row)| row).collect()
}

/// A time left, in whole minutes' seconds; `null` when it is not known,
/// which UPower says as 0.
fn seconds(time: Option<f64>) -> Json {
    match time {
        Some(time) if time > 0.0 => Json::Number((time / 60.0).ceil() * 60.0),
        _ => Json::Null,
    }
}

impl Logic for UPower {
    fn spec(&self) -> Spec {
        Spec {
            name: "power",
            service: UPOWER,
            start: true,
            manager: None,
            fixed: &[
                (UPOWER_PATH, UPOWER),
                ("/org/freedesktop/UPower/devices/DisplayDevice", DEVICE),
            ],
            interfaces: &[],
            listing: Some(Listing {
                path: UPOWER_PATH,
                interface: UPOWER,
                method: "EnumerateDevices",
                added: "DeviceAdded",
                removed: "DeviceRemoved",
                item: DEVICE,
            }),
            queries: &[],
        }
    }

    fn view(&self, tree: Option<&Tree>) -> View {
        let Some(tree) = tree else {
            return View::absent(&["batteries"]);
        };
        let daemon = tree.at(UPOWER_PATH, UPOWER);
        // UPower's own sum of the machine's batteries.
        let whole = tree.at("/org/freedesktop/UPower/devices/DisplayDevice", DEVICE);
        let battery = whole.code("Type") == 2 && whole.flag("IsPresent");
        let of = |value: Json| if battery { value } else { Json::Null };
        let mut rows = batteries(tree);
        rows.retain(|row| row.get("id") != Some(&Json::Text("DisplayDevice".to_owned())));
        View {
            available: true,
            values: Row::from([
                ("onBattery", Json::Bool(daemon.flag("OnBattery"))),
                ("hasBattery", Json::Bool(battery)),
                (
                    "level",
                    of(fraction(whole.number("Percentage").unwrap_or(0.0) / 100.0)),
                ),
                (
                    "state",
                    Json::Text(
                        if battery {
                            state_of(whole.code("State"))
                        } else {
                            ""
                        }
                        .to_owned(),
                    ),
                ),
                ("charging", Json::Bool(battery && whole.code("State") == 1)),
                ("timeToFull", of(seconds(whole.number("TimeToFull")))),
                ("timeToEmpty", of(seconds(whole.number("TimeToEmpty")))),
                ("hasLid", Json::Bool(daemon.flag("LidIsPresent"))),
                ("lidClosed", Json::Bool(daemon.flag("LidIsClosed"))),
            ]),
            lists: vec![("batteries", rows)],
        }
    }

    fn ask(&mut self, _tree: &Tree, _ask: Ask) -> Result<Vec<Call>, &'static str> {
        Err("unknown-action")
    }
}

/// power-profiles-daemon, by either of its names: the newer one, which
/// tuned's stand-in for it has too, and the one it had before 0.20.
#[derive(Debug)]
pub(crate) struct Profiles {
    pub(crate) old: bool,
}

const PROFILES: &str = "org.freedesktop.UPower.PowerProfiles";
const PROFILES_OLD: &str = "net.hadess.PowerProfiles";

impl Profiles {
    const fn at(&self) -> (&'static str, &'static str) {
        if self.old {
            ("/net/hadess/PowerProfiles", PROFILES_OLD)
        } else {
            ("/org/freedesktop/UPower/PowerProfiles", PROFILES)
        }
    }

    fn names(tree: &Tree, (path, interface): (&str, &str)) -> Vec<String> {
        match tree.at(path, interface).value("Profiles") {
            Some(Value::Array(all)) => all
                .iter()
                .filter_map(|each| {
                    entries(unwrap(each))
                        .into_iter()
                        .find(|(key, _)| *key == "Profile")
                        .map(|(_, name)| text(as_str(name)))
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl Logic for Profiles {
    fn spec(&self) -> Spec {
        Spec {
            name: if self.old { "profiles-old" } else { "profiles" },
            service: self.at().1,
            start: true,
            manager: None,
            fixed: if self.old {
                &[("/net/hadess/PowerProfiles", PROFILES_OLD)]
            } else {
                &[("/org/freedesktop/UPower/PowerProfiles", PROFILES)]
            },
            interfaces: &[],
            listing: None,
            queries: &[],
        }
    }

    fn view(&self, tree: Option<&Tree>) -> View {
        let Some(tree) = tree else {
            return View::absent(&[]);
        };
        let (path, interface) = self.at();
        let state = tree.at(path, interface);
        View {
            available: true,
            values: Row::from([
                ("profile", Json::Text(text(state.text("ActiveProfile")))),
                (
                    "profiles",
                    Json::List(
                        Self::names(tree, self.at())
                            .into_iter()
                            .map(Json::Text)
                            .collect(),
                    ),
                ),
                (
                    "degraded",
                    Json::Text(text(state.text("PerformanceDegraded"))),
                ),
            ]),
            lists: Vec::new(),
        }
    }

    fn ask(&mut self, tree: &Tree, ask: Ask) -> Result<Vec<Call>, &'static str> {
        let wanted = ask.text("value")?;
        if !Self::names(tree, self.at())
            .iter()
            .any(|name| name == wanted)
        {
            return Err("unknown-profile");
        }
        let (path, interface) = self.at();
        Ok(vec![Call::set(
            path,
            interface,
            "ActiveProfile",
            Value::from(wanted.to_owned()),
        )])
    }
}

#[cfg(test)]
mod tests;
