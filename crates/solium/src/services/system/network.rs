//! NetworkManager: the machine's devices, the Wi-Fi networks in reach, the
//! VPNs, and what an action on them asks of it.
//!
//! **A password is typed into Rust.** Connecting to a network nobody has
//! joined before puts a question up ([`Asking`]); what is typed for it goes
//! into a `Secret` that no scene and no script sees (`super::secret`), and
//! from there into one D-Bus message. A wrong one is asked for again, and
//! the connection NetworkManager made for it is taken back, so no dead
//! network is left behind
//! (`tests::a_wrong_password_is_asked_for_again_and_leaves_no_network_behind`).

use std::collections::BTreeMap;

use zbus::zvariant::{Dict, ObjectPath, OwnedValue, Signature, Value};

use super::{
    Row, View,
    bus::{Ask, Call, Logic, Query, Spec, flattened, path_of},
    fraction, text,
    tree::{At, Tree, as_str, bytes, entries, unwrap},
};
use crate::json::Json;

const MANAGER_PATH: &str = "/org/freedesktop/NetworkManager";
const MANAGER: &str = "org.freedesktop.NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRED: &str = "org.freedesktop.NetworkManager.Device.Wired";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const IP4: &str = "org.freedesktop.NetworkManager.IP4Config";
const SAVED: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const SETTINGS: &str = "GetSettings";

/// NetworkManager's own numbers, by what this reads them for.
const ACTIVATED: u32 = 2;
const DEACTIVATED: u32 = 4;
const DEVICE_ACTIVATED: u32 = 100;
const DEVICE_FAILED: u32 = 120;
/// Why a device gave up on a network when its password was wrong or
/// missing: no secrets, and the supplicant disconnecting, refusing its
/// configuration, failing or running out of time.
const REFUSED: std::ops::RangeInclusive<u32> = 7..=11;

/// What a network asks of whoever joins it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Security {
    Open,
    Wep,
    Psk,
    Sae,
    Enterprise,
}

impl Security {
    /// From an access point's flags.
    /// `tests::an_access_points_flags_say_what_it_asks_for`.
    fn of(point: At<'_>) -> Self {
        let keys = point.code("WpaFlags") | point.code("RsnFlags");
        if keys & (0x200 | 0x2000) != 0 {
            Self::Enterprise
        } else if keys & 0x100 != 0 {
            Self::Psk
        } else if keys & 0x400 != 0 {
            Self::Sae
        } else if keys & (0x800 | 0x1000) == 0 && point.code("Flags") & 1 != 0 {
            Self::Wep
        } else {
            Self::Open
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Wep => "wep",
            Self::Psk => "psk",
            Self::Sae => "sae",
            Self::Enterprise => "enterprise",
        }
    }
}

/// A network in reach: every access point with its name and its security, as
/// one, by the strongest.
#[derive(Clone, Debug)]
struct Network {
    id: String,
    ssid: Vec<u8>,
    security: Security,
    strength: f64,
    frequency: f64,
    point: String,
    device: String,
}

/// The password that is asked for, and where it goes.
#[derive(Clone, Debug)]
struct Asking {
    network: Network,
    hidden: bool,
    wrong: bool,
}

/// A connection under way.
#[derive(Clone, Debug)]
struct Trying {
    asked: Asking,
    /// Its saved connection and its active one, once NetworkManager said.
    connection: String,
    active: String,
    /// Made for this try, so taken back if the password was wrong.
    fresh: bool,
    refused: bool,
}

/// What airplane mode turned off, to turn on again.
#[derive(Clone, Copy, Debug)]
struct Grounded {
    wifi: bool,
    wwan: bool,
    /// Wi-Fi has been seen off since, so seen on again is somebody ending it.
    down: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Manager {
    asking: Option<Asking>,
    trying: Option<Trying>,
    /// `LastScan` of every device as it was when a scan was asked for.
    scanning: Option<Vec<f64>>,
    grounded: Option<Grounded>,
}

fn readable(ssid: &[u8]) -> String {
    text(&String::from_utf8_lossy(ssid))
}

/// The networks in reach, strongest first.
fn networks(tree: &Tree) -> Vec<Network> {
    let mut found: BTreeMap<String, Network> = BTreeMap::new();
    for (device, wireless) in tree.with(WIRELESS) {
        for path in wireless.list("AccessPoints") {
            let point = tree.at(path, POINT);
            let ssid = point.bytes("Ssid");
            if ssid.iter().all(|byte| *byte == 0) {
                continue;
            }
            let security = Security::of(point);
            let network = Network {
                id: format!("{}:{}", security.name(), readable(&ssid)),
                ssid,
                security,
                strength: point.number("Strength").unwrap_or(0.0),
                frequency: point.number("Frequency").unwrap_or(0.0),
                point: path.to_owned(),
                device: device.to_owned(),
            };
            match found.get(&network.id) {
                Some(held) if held.strength >= network.strength => {}
                _ => {
                    found.insert(network.id.clone(), network);
                }
            }
        }
    }
    let mut all: Vec<Network> = found.into_values().collect();
    all.sort_by(|a, b| shown(b.strength).total_cmp(&shown(a.strength)));
    all
}

/// A strength as it is shown, 0.0 to 1.0 in twentieths: it is never still,
/// and a bar that redraws for one part in a hundred would never be either.
/// `tests::a_signal_that_wavers_changes_nothing_shown`.
fn shown(strength: f64) -> f64 {
    (strength / 5.0).round() / 20.0
}

/// The saved connection for a network, by the name it broadcasts.
fn saved_for<'t>(tree: &'t Tree, ssid: &[u8]) -> Option<&'t str> {
    tree.with(SAVED)
        .find(|(_, saved)| {
            saved.value(SETTINGS).is_some_and(|settings| {
                flattened(settings)
                    .iter()
                    .any(|(key, value)| key == "802-11-wireless.ssid" && bytes(value) == ssid)
            })
        })
        .map(|(path, _)| path)
}

/// One value of a saved connection.
fn setting(saved: At<'_>, key: &str) -> String {
    saved
        .value(SETTINGS)
        .and_then(|settings| {
            flattened(settings)
                .into_iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| as_str(value).to_owned())
        })
        .unwrap_or_default()
}

/// The strength of the access point a connection is through.
fn point_of(tree: &Tree, active: At<'_>) -> Option<f64> {
    let path = active.text("SpecificObject");
    tree.at(path, POINT).number("Strength")
}

fn kind_of(code: u32) -> Option<&'static str> {
    Some(match code {
        1 => "ethernet",
        2 => "wifi",
        5 => "bluetooth",
        8 => "modem",
        _ => return None,
    })
}

/// A device's state, as few words as a shell has use for.
const fn state_of(code: u32) -> &'static str {
    match code {
        DEVICE_ACTIVATED => "connected",
        40..=90 => "connecting",
        110 => "disconnecting",
        30 | DEVICE_FAILED => "disconnected",
        _ => "unavailable",
    }
}

fn is_vpn(kind: &str) -> bool {
    matches!(kind, "vpn" | "wireguard")
}

impl Manager {
    fn devices(tree: &Tree) -> Vec<Row> {
        let mut rows: Vec<Row> = tree
            .with(DEVICE)
            .filter_map(|(path, device)| {
                let kind = kind_of(device.code("DeviceType"))?;
                let active = tree.at(device.text("ActiveConnection"), ACTIVE);
                let address = tree
                    .at(device.text("Ip4Config"), IP4)
                    .value("AddressData")
                    .and_then(|all| match all {
                        Value::Array(all) => all.iter().next().and_then(|first| {
                            entries(unwrap(first))
                                .into_iter()
                                .find(|(key, _)| *key == "address")
                                .map(|(_, value)| as_str(value).to_owned())
                        }),
                        _ => None,
                    })
                    .unwrap_or_default();
                Some(Row::from([
                    ("id", Json::Text(text(device.text("Interface")))),
                    ("kind", Json::Text(kind.to_owned())),
                    (
                        "state",
                        Json::Text(state_of(device.code("State")).to_owned()),
                    ),
                    ("connection", Json::Text(text(active.text("Id")))),
                    ("address", Json::Text(text(&address))),
                    (
                        "carrier",
                        Json::Bool(kind != "ethernet" || tree.at(path, WIRED).flag("Carrier")),
                    ),
                ]))
            })
            .collect();
        rows.sort_by_key(|row| row.get("id").and_then(Json::as_str).map(str::to_owned));
        rows
    }

    fn points(&self, tree: &Tree) -> Vec<Row> {
        let joined: Vec<(Vec<u8>, bool)> = tree
            .with(ACTIVE)
            .filter(|(_, active)| active.code("State") <= ACTIVATED)
            .map(|(_, active)| {
                (
                    tree.at(active.text("SpecificObject"), POINT).bytes("Ssid"),
                    active.code("State") == ACTIVATED,
                )
            })
            .filter(|(ssid, _)| !ssid.is_empty())
            .collect();
        networks(tree)
            .into_iter()
            .map(|network| {
                let now = joined.iter().find(|(ssid, _)| *ssid == network.ssid);
                Row::from([
                    ("id", Json::Text(network.id.clone())),
                    ("ssid", Json::Text(readable(&network.ssid))),
                    ("signal", fraction(shown(network.strength))),
                    ("security", Json::Text(network.security.name().to_owned())),
                    ("secured", Json::Bool(network.security != Security::Open)),
                    (
                        "band",
                        Json::Text(
                            match network.frequency {
                                f if f >= 5925.0 => "6",
                                f if f >= 4900.0 => "5",
                                _ => "2.4",
                            }
                            .to_owned(),
                        ),
                    ),
                    (
                        "saved",
                        Json::Bool(saved_for(tree, &network.ssid).is_some()),
                    ),
                    ("active", Json::Bool(now.is_some_and(|(_, up)| *up))),
                    (
                        "connecting",
                        Json::Bool(
                            now.is_some_and(|(_, up)| !*up)
                                || self
                                    .trying
                                    .as_ref()
                                    .is_some_and(|trying| trying.asked.network.id == network.id),
                        ),
                    ),
                ])
            })
            .collect()
    }

    fn vpns(tree: &Tree) -> Vec<Row> {
        let mut rows: Vec<Row> = tree
            .with(SAVED)
            .filter_map(|(_, saved)| {
                let kind = setting(saved, "connection.type");
                if !is_vpn(&kind) {
                    return None;
                }
                let uuid = setting(saved, "connection.uuid");
                let state = active_of(tree, &uuid).map(|(_, active)| active.code("State"));
                Some(Row::from([
                    ("id", Json::Text(uuid)),
                    ("name", Json::Text(text(&setting(saved, "connection.id")))),
                    ("kind", Json::Text(kind)),
                    ("active", Json::Bool(state == Some(ACTIVATED))),
                    (
                        "connecting",
                        Json::Bool(state.is_some_and(|state| state < ACTIVATED)),
                    ),
                ]))
            })
            .collect();
        rows.sort_by_key(|row| row.get("name").and_then(Json::as_str).map(str::to_owned));
        rows
    }

    /// Join `asked`, whose password is `secret` if it has one.
    fn join(
        &mut self,
        tree: &Tree,
        asked: Asking,
        secret: Option<&str>,
    ) -> Result<Vec<Call>, &'static str> {
        let device = path_value(&asked.network.device).ok_or("no-device")?;
        let point = path_value(&asked.network.point).ok_or("unknown-network")?;
        let saved = saved_for(tree, &asked.network.ssid).map(str::to_owned);
        let mut trying = Trying {
            asked,
            connection: saved.clone().unwrap_or_default(),
            active: String::new(),
            fresh: false,
            refused: false,
        };
        let call = match (saved, secret) {
            (Some(saved), None) => activate(&saved, device, point).tagged("activated"),
            // The password it was saved with is wrong: the same connection
            // with another, so whatever else it was given stays.
            (Some(saved), Some(secret)) => {
                let settings = tree
                    .at(&saved, SAVED)
                    .value(SETTINGS)
                    .and_then(|settings| {
                        with_secret(settings, trying.asked.network.security, secret)
                    })
                    .ok_or("failed")?;
                let mut call = Call::new(&saved, SAVED, "Update")
                    .with([settings])
                    .tagged("updated");
                call.secret = true;
                call
            }
            (None, secret) => {
                trying.fresh = true;
                let settings = new_settings(&trying.asked, secret).ok_or("failed")?;
                let mut call = Call::new(MANAGER_PATH, MANAGER, "AddAndActivateConnection")
                    .with([settings, device, point])
                    .tagged("added");
                call.secret = true;
                call
            }
        };
        self.trying = Some(trying);
        Ok(vec![call])
    }

    fn find(tree: &Tree, id: &str) -> Result<Network, &'static str> {
        networks(tree)
            .into_iter()
            .find(|network| network.id == id)
            .ok_or("unknown-network")
    }
}

fn active_of<'t>(tree: &'t Tree, uuid: &str) -> Option<(&'t str, At<'t>)> {
    tree.with(ACTIVE)
        .find(|(_, active)| active.text("Uuid") == uuid && active.code("State") != DEACTIVATED)
}

fn path_value(path: &str) -> Option<Value<'static>> {
    ObjectPath::try_from(path)
        .ok()
        .map(|path| Value::ObjectPath(path.into_owned()))
}

fn activate(connection: &str, device: Value<'static>, point: Value<'static>) -> Call {
    let connection = path_value(connection).unwrap_or(Value::ObjectPath(ObjectPath::default()));
    Call::new(MANAGER_PATH, MANAGER, "ActivateConnection").with([connection, device, point])
}

/// A connection's settings, `a{sa{sv}}`, from groups of values.
type Groups = BTreeMap<String, BTreeMap<String, Value<'static>>>;

fn settings_value(groups: Groups) -> Option<Value<'static>> {
    let mut all = Dict::new(&Signature::Str, &Signature::try_from("a{sv}").ok()?);
    for (name, values) in groups {
        let mut group = Dict::new(&Signature::Str, &Signature::Variant);
        for (key, value) in values {
            group
                .append(Value::from(key), Value::Value(Box::new(value)))
                .ok()?;
        }
        all.append(Value::from(name), Value::Dict(group)).ok()?;
    }
    Some(Value::Dict(all))
}

/// How a password is given, by what the network asks for.
/// `tests::each_security_gives_its_password_its_own_way`.
fn security_group(security: Security, secret: &str) -> BTreeMap<String, Value<'static>> {
    let (management, field, flags) = match security {
        Security::Wep => ("none", "wep-key0", "wep-key-flags"),
        Security::Sae => ("sae", "psk", "psk-flags"),
        _ => ("wpa-psk", "psk", "psk-flags"),
    };
    BTreeMap::from([
        ("key-mgmt".to_owned(), Value::from(management)),
        (field.to_owned(), Value::from(secret.to_owned())),
        // Held by NetworkManager itself, in files only root reads. A network
        // another desktop saved may say its password is in that desktop's
        // wallet, where nobody would be asked for it here.
        // `tests::a_new_password_keeps_the_rest_of_a_saved_network`.
        (flags.to_owned(), Value::from(0u32)),
    ])
}

/// What NetworkManager is given of a network nobody has joined: the
/// password, and for one that hides, its name. The rest it takes from the
/// access point.
fn new_settings(asked: &Asking, secret: Option<&str>) -> Option<Value<'static>> {
    let mut groups = Groups::new();
    if let Some(secret) = secret {
        groups.insert(
            "802-11-wireless-security".to_owned(),
            security_group(asked.network.security, secret),
        );
    }
    if asked.hidden {
        groups.insert(
            "802-11-wireless".to_owned(),
            BTreeMap::from([
                ("ssid".to_owned(), Value::from(asked.network.ssid.clone())),
                ("hidden".to_owned(), Value::from(true)),
            ]),
        );
    }
    settings_value(groups)
}

/// A saved connection's settings with another password in them.
fn with_secret(settings: &Value<'_>, security: Security, secret: &str) -> Option<Value<'static>> {
    let mut groups = Groups::new();
    for (name, values) in entries(settings) {
        let mut group = BTreeMap::new();
        for (key, value) in entries(values) {
            let value: Value<'static> = OwnedValue::try_from(value).ok()?.into();
            group.insert(key.to_owned(), value);
        }
        groups.insert(name.to_owned(), group);
    }
    groups
        .entry("802-11-wireless-security".to_owned())
        .or_default()
        .extend(security_group(security, secret));
    settings_value(groups)
}

impl Logic for Manager {
    fn spec(&self) -> Spec {
        Spec {
            name: "network",
            service: MANAGER,
            start: false,
            manager: Some("/org/freedesktop"),
            fixed: &[],
            interfaces: &[MANAGER, DEVICE, WIRED, WIRELESS, POINT, ACTIVE, IP4, SAVED],
            listing: None,
            queries: &[Query {
                interface: SAVED,
                method: SETTINGS,
                signal: "Updated",
            }],
        }
    }

    fn view(&self, tree: Option<&Tree>) -> View {
        let Some(tree) = tree else {
            return View::absent(&["devices", "accessPoints", "vpns"]);
        };
        let manager = tree.at(MANAGER_PATH, MANAGER);
        let primary = tree.at(manager.text("PrimaryConnection"), ACTIVE);
        let state = match manager.code("State") {
            40 => "connecting",
            50..=70 => "connected",
            _ => "disconnected",
        };
        let connectivity = match manager.code("Connectivity") {
            1 => "none",
            2 => "portal",
            3 => "limited",
            4 => "full",
            _ => "unknown",
        };
        // Connected, and not known to reach less than everything: most
        // machines have the check off, which reads as unknown.
        let online =
            manager.code("State") == 70 && !matches!(connectivity, "none" | "portal" | "limited");
        let kind = match manager.text("PrimaryConnectionType") {
            "802-11-wireless" => "wifi",
            "802-3-ethernet" => "ethernet",
            "gsm" | "cdma" => "modem",
            kind if is_vpn(kind) => "vpn",
            "" => "",
            _ => "other",
        };
        let wifi = manager.flag("WirelessEnabled") && manager.flag("WirelessHardwareEnabled");
        let asking = self.asking.as_ref().map_or(Json::Null, |asking| {
            Json::Object(BTreeMap::from([
                ("id".to_owned(), Json::Text(asking.network.id.clone())),
                (
                    "ssid".to_owned(),
                    Json::Text(readable(&asking.network.ssid)),
                ),
                (
                    "security".to_owned(),
                    Json::Text(asking.network.security.name().to_owned()),
                ),
                ("wrong".to_owned(), Json::Bool(asking.wrong)),
            ]))
        });
        let has = |kind: u32| {
            tree.with(DEVICE)
                .any(|(_, device)| device.code("DeviceType") == kind)
        };
        View {
            available: true,
            values: Row::from([
                ("state", Json::Text(state.to_owned())),
                ("online", Json::Bool(online)),
                ("connectivity", Json::Text(connectivity.to_owned())),
                ("kind", Json::Text(kind.to_owned())),
                ("name", Json::Text(text(primary.text("Id")))),
                (
                    "signal",
                    fraction(shown(point_of(tree, primary).unwrap_or(0.0))),
                ),
                ("hasWifi", Json::Bool(has(2))),
                ("wifi", Json::Bool(wifi)),
                (
                    "wifiBlocked",
                    Json::Bool(!manager.flag("WirelessHardwareEnabled")),
                ),
                (
                    "wired",
                    Json::Bool(tree.with(WIRED).any(|(_, wired)| wired.flag("Carrier"))),
                ),
                (
                    "airplane",
                    Json::Bool(self.grounded.is_some() && !manager.flag("WirelessEnabled")),
                ),
                ("scanning", Json::Bool(self.scanning.is_some())),
                ("asking", asking),
            ]),
            lists: vec![
                ("devices", Self::devices(tree)),
                ("accessPoints", self.points(tree)),
                ("vpns", Self::vpns(tree)),
            ],
        }
    }

    fn ask(&mut self, tree: &Tree, ask: Ask) -> Result<Vec<Call>, &'static str> {
        let manager = tree.at(MANAGER_PATH, MANAGER);
        let radio =
            |name: &'static str, on: bool| Call::set(MANAGER_PATH, MANAGER, name, Value::from(on));
        match ask.action.as_str() {
            "network.scan" => {
                let devices: Vec<(&str, f64)> = tree
                    .with(WIRELESS)
                    .map(|(path, device)| (path, device.number("LastScan").unwrap_or(0.0)))
                    .collect();
                if devices.is_empty() {
                    return Err("no-device");
                }
                self.scanning = Some(devices.iter().map(|(_, at)| *at).collect());
                let none = Dict::new(&Signature::Str, &Signature::Variant);
                Ok(devices
                    .iter()
                    .map(|(path, _)| {
                        Call::new(path, WIRELESS, "RequestScan")
                            .with([Value::Dict(none.try_clone().unwrap_or_else(|_| {
                                Dict::new(&Signature::Str, &Signature::Variant)
                            }))])
                            .tagged("scanned")
                    })
                    .collect())
            }
            "network.connect" => {
                let asked = if ask.data.get("id").is_some() {
                    Asking {
                        network: Self::find(tree, ask.text("id")?)?,
                        hidden: false,
                        wrong: false,
                    }
                } else {
                    let ssid = ask.text("ssid")?;
                    let secured = ask
                        .data
                        .get("secured")
                        .is_none_or(|on| *on == Json::Bool(true));
                    let device = tree
                        .with(WIRELESS)
                        .next()
                        .map(|(path, _)| path.to_owned())
                        .ok_or("no-device")?;
                    if ssid.is_empty() || ssid.len() > 32 {
                        return Err("bad-data");
                    }
                    Asking {
                        network: Network {
                            id: format!("hidden:{ssid}"),
                            ssid: ssid.as_bytes().to_vec(),
                            security: if secured {
                                Security::Psk
                            } else {
                                Security::Open
                            },
                            strength: 0.0,
                            frequency: 0.0,
                            point: "/".to_owned(),
                            device,
                        },
                        hidden: true,
                        wrong: false,
                    }
                };
                self.asking = None;
                if saved_for(tree, &asked.network.ssid).is_some()
                    || asked.network.security == Security::Open
                {
                    return self.join(tree, asked, None);
                }
                // A company's network wants a name, a certificate or both,
                // which one field cannot take.
                if asked.network.security == Security::Enterprise {
                    return Err("enterprise");
                }
                self.asking = Some(asked);
                Ok(Vec::new())
            }
            "network.answer" => {
                let asked = self.asking.take().ok_or("not-asked")?;
                let typed = ask
                    .secret
                    .as_ref()
                    .and_then(|secret| std::str::from_utf8(secret.expose()).ok())
                    .unwrap_or_default();
                let fits = match asked.network.security {
                    Security::Psk => (8..=64).contains(&typed.len()),
                    _ => !typed.is_empty(),
                };
                if !fits {
                    self.asking = Some(Asking {
                        wrong: true,
                        ..asked
                    });
                    return Err("bad-password");
                }
                self.join(tree, asked, Some(typed))
            }
            "network.cancel" => {
                self.asking = None;
                Ok(Vec::new())
            }
            "network.disconnect" => {
                let wanted = ask.data.get("id").and_then(Json::as_str);
                let calls: Vec<Call> = tree
                    .with(DEVICE)
                    .filter(|(_, device)| match wanted {
                        Some(name) => device.text("Interface") == name,
                        None => device.code("DeviceType") == 2,
                    })
                    .filter(|(_, device)| (40..=DEVICE_ACTIVATED).contains(&device.code("State")))
                    .map(|(path, _)| Call::new(path, DEVICE, "Disconnect"))
                    .collect();
                if calls.is_empty() {
                    return Err("not-connected");
                }
                self.trying = None;
                Ok(calls)
            }
            "network.forget" => {
                let network = Self::find(tree, ask.text("id")?)?;
                let saved = saved_for(tree, &network.ssid).ok_or("not-saved")?;
                Ok(vec![Call::new(saved, SAVED, "Delete")])
            }
            "network.wifi" => {
                let on = ask.switch("value", manager.flag("WirelessEnabled"))?;
                if on {
                    self.grounded = None;
                }
                Ok(vec![radio("WirelessEnabled", on)])
            }
            "network.airplane" => {
                let flying = self.grounded.is_some() && !manager.flag("WirelessEnabled");
                let on = ask.switch("value", flying)?;
                if on == flying {
                    return Ok(Vec::new());
                }
                if on {
                    self.grounded = Some(Grounded {
                        wifi: manager.flag("WirelessEnabled"),
                        wwan: manager.flag("WwanEnabled"),
                        down: false,
                    });
                    return Ok(vec![
                        radio("WirelessEnabled", false),
                        radio("WwanEnabled", false),
                    ]);
                }
                let was = self.grounded.take().unwrap_or(Grounded {
                    wifi: true,
                    wwan: false,
                    down: true,
                });
                Ok([("WirelessEnabled", was.wifi), ("WwanEnabled", was.wwan)]
                    .into_iter()
                    .filter(|(_, was)| *was)
                    .map(|(name, _)| radio(name, true))
                    .collect())
            }
            "network.vpn" => {
                let id = ask.text("id")?;
                let saved = tree
                    .with(SAVED)
                    .find(|(_, saved)| {
                        setting(*saved, "connection.uuid") == id
                            && is_vpn(&setting(*saved, "connection.type"))
                    })
                    .map(|(path, _)| path)
                    .ok_or("unknown-vpn")?;
                let active = active_of(tree, id);
                let on = ask.switch("value", active.is_some())?;
                let none = || Value::ObjectPath(ObjectPath::default());
                Ok(match (on, active) {
                    (true, None) => vec![activate(saved, none(), none())],
                    (false, Some((path, _))) => vec![
                        Call::new(MANAGER_PATH, MANAGER, "DeactivateConnection")
                            .with(path_value(path)),
                    ],
                    _ => Vec::new(),
                })
            }
            _ => Err("unknown-action"),
        }
    }

    fn answered(&mut self, tree: &Tree, tag: &str, reply: Result<Value<'_>, &str>) -> Vec<Call> {
        if tag == "scanned" {
            if reply.is_err() {
                self.scanning = None;
            }
            return Vec::new();
        }
        let Some(trying) = self.trying.as_mut() else {
            return Vec::new();
        };
        let Ok(reply) = reply else {
            self.trying = None;
            return Vec::new();
        };
        match tag {
            "updated" => {
                let (Some(device), Some(point)) = (
                    path_value(&trying.asked.network.device),
                    path_value(&trying.asked.network.point),
                ) else {
                    return Vec::new();
                };
                return vec![activate(&trying.connection, device, point).tagged("activated")];
            }
            // The active connection's path, which is all `first_value` keeps
            // of an activation's answer.
            "activated" => trying.active = path_of(&reply),
            // And the new connection's of an addition's: what is active is
            // found by it.
            "added" => trying.connection = path_of(&reply),
            _ => {}
        }
        self.looked(tree)
    }

    fn looked(&mut self, tree: &Tree) -> Vec<Call> {
        if let Some(before) = &self.scanning {
            let now: Vec<f64> = tree
                .with(WIRELESS)
                .map(|(_, device)| device.number("LastScan").unwrap_or(0.0))
                .collect();
            if now != *before {
                self.scanning = None;
            }
        }
        if let Some(grounded) = self.grounded.as_mut() {
            let on = tree.at(MANAGER_PATH, MANAGER).flag("WirelessEnabled");
            if on && grounded.down {
                self.grounded = None;
            } else {
                grounded.down |= !on;
            }
        }
        let Some(trying) = self.trying.as_mut() else {
            return Vec::new();
        };
        let device = tree.at(&trying.asked.network.device, DEVICE);
        if let Some(Value::Structure(why)) = device.value("StateReason")
            && let [_, reason] = why.fields()
            && let Value::U32(reason) = unwrap(reason)
            && REFUSED.contains(reason)
            && device.code("State") != DEVICE_ACTIVATED
        {
            trying.refused = true;
        }
        if trying.connection.is_empty() {
            return Vec::new();
        }
        let found = tree
            .with(ACTIVE)
            .find(|(path, active)| {
                *path == trying.active || active.text("Connection") == trying.connection
            })
            .map(|(path, active)| (path.to_owned(), active.code("State")));
        match found {
            Some((_, ACTIVATED)) => {
                self.trying = None;
                Vec::new()
            }
            Some((path, state)) if state != DEACTIVATED => {
                trying.active = path;
                Vec::new()
            }
            // Not there yet, rather than gone.
            None if trying.active.is_empty() && !trying.refused => Vec::new(),
            _ => self.gave_up(),
        }
    }

    fn gone(&mut self) {
        *self = Self::default();
    }
}

impl Manager {
    /// A connection that did not come up. With its password refused it is
    /// asked for again; anything else is NetworkManager's to try again.
    fn gave_up(&mut self) -> Vec<Call> {
        let Some(trying) = self.trying.take() else {
            return Vec::new();
        };
        if !trying.refused || trying.asked.network.security == Security::Open {
            return Vec::new();
        }
        self.asking = Some(Asking {
            wrong: true,
            ..trying.asked
        });
        if trying.fresh {
            vec![Call::new(&trying.connection, SAVED, "Delete")]
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests;
