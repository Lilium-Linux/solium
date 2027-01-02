//! The machine's own services, for scenes and scripts (#167): the network
//! (NetworkManager), Bluetooth (BlueZ), batteries and power profiles
//! (UPower, power-profiles-daemon), the panel's backlight and the session
//! (logind), the sensors of how it is held (iio-sensor-proxy and the kernel),
//! and the night light, which is Solium's own (`crate::gamma`).
//!
//! **Each starts when it is first asked for**: a scene reading a property of
//! its singleton, or a script calling its function or listening to its event
//! ([`Service::want`]). Until then it has no thread, no connection and no
//! cost, and its view says `available = false`
//! (`tests::nothing_is_followed_until_it_is_asked_for`).
//!
//! **Never another desktop's machine.** As the session the real system bus is
//! used; a nested run or a manual `--tty` reaches only the bus
//! `SOLIUM_SYSTEM_BUS` names and the folders `SOLIUM_BACKLIGHT` and `SOLIUM_IIO`
//! name, and with none these services are not there
//! (`tests::a_nested_run_reaches_no_system_bus_unless_it_is_given_one`).
//!
//! Every view is the same shape, values and lists of rows ([`View`]), made on
//! the service's own thread and handed to the loop whole, only when it is not
//! what it was. An action is checked here for what can be told at once and
//! done there; what the service then refuses comes back as an event, `what =
//! "failed"`.

pub(crate) mod bluetooth;
pub(crate) mod brightness;
pub(crate) mod bus;
pub(crate) mod login;
pub(crate) mod network;
pub(crate) mod power;
pub(crate) mod sensors;
pub(crate) mod tree;
pub(crate) mod typed;

use std::{collections::BTreeMap, path::PathBuf, rc::Rc};

use crate::{gamma::Gamma, json::Json, session::Place, state::Solium};

use bus::{Ask, Fact, Follower};

/// One row of a list, or a service's own values.
pub(crate) type Row = BTreeMap<&'static str, Json>;

/// A service as scenes and scripts read it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct View {
    pub(crate) available: bool,
    pub(crate) values: Row,
    /// Every list it has, empty ones too: each row with an `id`.
    pub(crate) lists: Vec<(&'static str, Vec<Row>)>,
}

impl View {
    /// A service that is not there, with the lists it would have.
    pub(crate) fn absent(lists: &[&'static str]) -> Self {
        Self {
            available: false,
            values: Row::new(),
            lists: lists.iter().map(|name| (*name, Vec::new())).collect(),
        }
    }

    pub(crate) fn list(&self, name: &str) -> &[Row] {
        self.lists
            .iter()
            .find(|(each, _)| *each == name)
            .map_or(&[], |(_, rows)| rows.as_slice())
    }

    pub(crate) fn flag(&self, name: &str) -> bool {
        self.values.get(name) == Some(&Json::Bool(true))
    }

    /// `available` and its own values, without the lists.
    pub(crate) fn state_json(&self) -> Json {
        let mut state = object(&self.values);
        state.insert("available".to_owned(), Json::Bool(self.available));
        Json::Object(state)
    }

    pub(crate) fn to_json(&self) -> Json {
        let mut whole = object(&self.values);
        whole.insert("available".to_owned(), Json::Bool(self.available));
        for (name, rows) in &self.lists {
            let rows = rows.iter().map(|row| Json::Object(object(row))).collect();
            whole.insert((*name).to_owned(), Json::List(rows));
        }
        Json::Object(whole)
    }

    /// The names of what is not as it was in `before`, or is there no more:
    /// UPower gone leaves the power profile, and no battery.
    /// `tests::a_change_names_what_changed_and_a_question_is_asked_once`.
    fn changed_from(&self, before: &Self) -> Vec<Json> {
        let mut names: Vec<&str> = Vec::new();
        if self.available != before.available {
            names.push("available");
        }
        names.extend(
            self.values
                .iter()
                .filter(|(name, value)| before.values.get(*name) != Some(value))
                .map(|(name, _)| *name),
        );
        names.extend(
            before
                .values
                .keys()
                .filter(|name| !self.values.contains_key(*name)),
        );
        names.extend(
            self.lists
                .iter()
                .filter(|(name, rows)| before.list(name) != rows.as_slice())
                .map(|(name, _)| *name),
        );
        names
            .into_iter()
            .map(|name| Json::Text(name.to_owned()))
            .collect()
    }
}

fn object(row: &Row) -> BTreeMap<String, Json> {
    row.iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

/// A share of a whole, held to 0 to 1 and to thousandths.
pub(crate) fn fraction(value: f64) -> Json {
    Json::Number((value.clamp(0.0, 1.0) * 1000.0).round() / 1000.0)
}

/// Text from outside, as plain text: an access point names itself whatever
/// its owner likes.
pub(crate) fn text(sent: &str) -> String {
    crate::services::media::content::text(sent)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    Network,
    Bluetooth,
    Power,
    Brightness,
    Session,
    NightLight,
    Sensors,
}

impl Which {
    pub(crate) const ALL: [Self; 7] = [
        Self::Network,
        Self::Bluetooth,
        Self::Power,
        Self::Brightness,
        Self::Session,
        Self::NightLight,
        Self::Sensors,
    ];

    /// Its name in Lua, in an event, and before the dot of its actions.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Bluetooth => "bluetooth",
            Self::Power => "power",
            Self::Brightness => "brightness",
            Self::Session => "session",
            Self::NightLight => "night_light",
            Self::Sensors => "sensors",
        }
    }

    /// Whose action `action` is.
    pub(crate) fn of(action: &str) -> Option<Self> {
        let (name, _) = action.split_once('.')?;
        Self::ALL.into_iter().find(|which| which.name() == name)
    }

    /// Its lists, and the actions it takes.
    const fn lists(self) -> &'static [&'static str] {
        match self {
            Self::Network => &["devices", "accessPoints", "vpns"],
            Self::Bluetooth => &["devices"],
            Self::Power => &["batteries"],
            Self::Brightness => &["panels"],
            Self::Session => &["inhibitors"],
            Self::NightLight | Self::Sensors => &[],
        }
    }

    const fn actions(self) -> &'static [&'static str] {
        match self {
            Self::Network => &[
                "scan",
                "connect",
                "answer",
                "cancel",
                "disconnect",
                "forget",
                "wifi",
                "airplane",
                "vpn",
            ],
            Self::Bluetooth => &[
                "power",
                "discoverable",
                "discover",
                "connect",
                "disconnect",
                "pair",
                "cancel",
                "answer",
                "trust",
                "remove",
            ],
            Self::Power => &["profile"],
            Self::Brightness => &["set"],
            Self::Session => &["suspend", "hibernate", "restart", "power_off", "log_out"],
            Self::NightLight => &["set"],
            Self::Sensors => &[],
        }
    }
}

/// Every service's view: what a snapshot carries, cheap to copy.
#[derive(Clone, Debug)]
pub(crate) struct Views([Rc<View>; Which::ALL.len()]);

impl Default for Views {
    fn default() -> Self {
        Self(Which::ALL.map(|which| Rc::new(View::absent(which.lists()))))
    }
}

impl Views {
    pub(crate) fn get(&self, which: Which) -> &Rc<View> {
        &self.0[which as usize]
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (Which, &Rc<View>)> {
        Which::ALL.into_iter().zip(&self.0)
    }
}

/// What the services may reach. Nothing, until the backend has said.
#[derive(Clone, Debug, Default)]
struct Reach {
    /// The bus's address, or the system bus for `Some(None)`.
    bus: Option<Option<String>>,
    backlight: Option<PathBuf>,
    /// A backlight folder of the kernel's own, which udev speaks of.
    real: bool,
    /// Where the accelerometer is.
    iio: Option<PathBuf>,
}

/// The followers and what they last said. `Solium`'s own, in
/// `services.system`.
#[derive(Debug, Default)]
pub(crate) struct Service {
    reach: Option<Reach>,
    wanted: Vec<Which>,
    network: Option<Follower>,
    bluetooth: Option<Follower>,
    upower: Option<Follower>,
    profiles: [Option<Follower>; 2],
    login: Option<Follower>,
    backlight: Option<brightness::Backlight>,
    held: Option<Follower>,
    motion: Option<sensors::Motion>,
    sensing: sensors::Settings,
    /// UPower's view and the profiles' two, which `power` is made of.
    parts: [View; 3],
    /// The proxy's view and the lean's, which `sensors` is made of.
    felt: [View; 2],
    views: Views,
    /// For the service's event, in order, drained each settle.
    events: Vec<(Which, Json)>,
    /// The services whose view changed since the last settle, as bits.
    moved: i32,
    pub(crate) typed: typed::Typed,
}

/// How many views and failures of one service a settle takes.
const FACTS_PER_SETTLE: usize = 64;

impl Service {
    /// The backend has started: what it may reach.
    pub(crate) fn permit(
        &mut self,
        place: Place,
        bus: Option<String>,
        backlight: Option<PathBuf>,
        iio: Option<PathBuf>,
    ) {
        let session = place == Place::Session;
        self.reach = Some(Reach {
            bus: crate::session::speaks(place, bus.as_deref()).then_some(bus),
            real: session && backlight.is_none(),
            backlight: backlight.or_else(|| session.then(|| PathBuf::from("/sys/class/backlight"))),
            iio: iio.or_else(|| session.then(|| PathBuf::from("/sys/bus/iio/devices"))),
        });
        for which in std::mem::take(&mut self.wanted) {
            self.want(which);
        }
    }

    pub(crate) fn views(&self) -> Views {
        self.views.clone()
    }

    /// Somebody reads this service: followed from now on.
    pub(crate) fn want(&mut self, which: Which) {
        if self.wanted.contains(&which) {
            return;
        }
        self.wanted.push(which);
        let Some(reach) = self.reach.clone() else {
            return;
        };
        if which == Which::Brightness {
            self.backlight = reach.backlight.and_then(|folder| {
                brightness::Backlight::start(reach.bus.clone(), folder, reach.real)
            });
            return;
        }
        if which == Which::Sensors {
            self.move_with(reach.iio.as_deref());
        }
        let Some(bus) = reach.bus else {
            return;
        };
        match which {
            Which::Network => {
                self.network = Follower::start(bus, network::Manager::default());
            }
            Which::Bluetooth => {
                self.bluetooth = Follower::start(bus, bluetooth::Bluez::default());
            }
            Which::Power => {
                self.upower = Follower::start(bus.clone(), power::UPower);
                self.profiles =
                    [false, true].map(|old| Follower::start(bus.clone(), power::Profiles { old }));
            }
            Which::Session => self.login = Follower::start(bus, login::Login),
            Which::Sensors => self.held = Follower::start(bus, sensors::Proxy::default()),
            Which::Brightness | Which::NightLight => {}
        }
    }

    /// The lean, read at the configuration's rate from now on.
    fn move_with(&mut self, folder: Option<&std::path::Path>) {
        self.motion = folder.and_then(|folder| sensors::Motion::start(folder, self.sensing));
        if self.motion.is_none() {
            self.felt[1] = View::default();
        }
    }

    /// `sensors`, of the configuration. One that says the same again leaves
    /// what runs as it is.
    /// `tests::the_lean_starts_and_stops_with_the_configuration`.
    pub(crate) fn sense(&mut self, settings: sensors::Settings) {
        if std::mem::replace(&mut self.sensing, settings) == settings {
            return;
        }
        if self.wanted.contains(&Which::Sensors)
            && let Some(reach) = self.reach.clone()
        {
            self.move_with(reach.iio.as_deref());
            let view = self.sensed();
            self.show(Which::Sensors, view);
        }
    }

    /// `sensors`, of the proxy and of the lean.
    fn sensed(&self) -> View {
        let [held, lean] = &self.felt;
        let mut view = held.clone();
        view.available |= lean.available;
        view.values.extend(lean.values.clone());
        view
    }

    fn facts(&mut self) -> Vec<(Which, Option<usize>, Fact)> {
        let mut facts = Vec::new();
        let followers = [
            (Which::Network, None, &self.network),
            (Which::Bluetooth, None, &self.bluetooth),
            (Which::Session, None, &self.login),
            (Which::Power, Some(0), &self.upower),
            (Which::Power, Some(1), &self.profiles[0]),
            (Which::Power, Some(2), &self.profiles[1]),
            (Which::Sensors, Some(0), &self.held),
        ];
        for (which, part, follower) in followers {
            if let Some(follower) = follower {
                facts.extend(
                    follower
                        .facts
                        .try_iter()
                        .take(FACTS_PER_SETTLE)
                        .map(|fact| (which, part, fact)),
                );
            }
        }
        if let Some(backlight) = &self.backlight {
            facts.extend(
                backlight
                    .facts
                    .try_iter()
                    .take(FACTS_PER_SETTLE)
                    .map(|fact| (Which::Brightness, None, fact)),
            );
        }
        if let Some(motion) = &self.motion {
            // Only the newest: where it was between two frames is nobody's.
            facts.extend(
                motion
                    .facts
                    .try_iter()
                    .last()
                    .map(|fact| (Which::Sensors, Some(1), fact)),
            );
        }
        facts
    }

    fn settle(&mut self) {
        for (which, part, fact) in self.facts() {
            match fact {
                Fact::View(view) => {
                    let view = match part {
                        Some(part) if which == Which::Sensors => {
                            self.felt[part] = *view;
                            self.sensed()
                        }
                        Some(part) => {
                            self.parts[part] = *view;
                            self.power()
                        }
                        None => *view,
                    };
                    self.show(which, view);
                }
                // Airplane mode's word to Bluetooth, where there is none.
                Fact::Failed { action, .. } if action == GROUND => {}
                Fact::Failed { action, error } => {
                    crate::qml::hosted::service_failed(which as u8, &action, &error);
                    self.failed(which, action, error);
                }
            }
        }
    }

    fn failed(&mut self, which: Which, action: String, error: String) {
        self.events.push((
            which,
            Json::Object(BTreeMap::from([
                ("what".to_owned(), Json::Text("failed".to_owned())),
                ("action".to_owned(), Json::Text(action)),
                ("error".to_owned(), Json::Text(error)),
            ])),
        ));
    }

    /// `power`, of UPower and of whichever name the profiles have.
    /// `tests::power_is_two_services_and_either_is_enough`.
    fn power(&self) -> View {
        let [upower, new, old] = &self.parts;
        let mut view = upower.clone();
        let profiles = if new.available { new } else { old };
        view.available |= profiles.available;
        view.values.extend(
            profiles
                .values
                .iter()
                .map(|(name, value)| (*name, value.clone())),
        );
        if view.lists.is_empty() {
            view.lists = View::absent(Which::Power.lists()).lists;
        }
        view
    }

    /// A service's view now, and its event if it is not what it was.
    pub(crate) fn show(&mut self, which: Which, view: View) {
        let before = self.views.get(which).clone();
        if *before == view {
            return;
        }
        let mut changed = view.changed_from(&before);
        // A hand never holds still: a scene reads how it leans, and no event
        // wakes the configuration for it.
        changed.retain(|name| {
            which != Which::Sensors
                || !name
                    .as_str()
                    .is_some_and(|name| sensors::MOVING.contains(&name))
        });
        let question = |view: &View| {
            view.values
                .get("asking")
                .filter(|asking| **asking != Json::Null)
                .cloned()
        };
        let asked = question(&view).filter(|asking| Some(asking) != question(&before).as_ref());
        if which == Which::Network {
            self.typed.ask(question(&view).is_some(), asked.is_some());
        }
        self.views.0[which as usize] = Rc::new(view);
        self.moved |= 1 << which as i32;
        if !changed.is_empty() {
            self.events.push((
                which,
                Json::Object(BTreeMap::from([
                    ("what".to_owned(), Json::Text("changed".to_owned())),
                    ("changed".to_owned(), Json::List(changed)),
                ])),
            ));
        }
        if let Some(asking) = asked {
            self.events.push((
                which,
                Json::Object(BTreeMap::from([
                    ("what".to_owned(), Json::Text("asked".to_owned())),
                    ("asking".to_owned(), asking),
                ])),
            ));
        }
    }

    /// An action of any of them but the night light's and `log_out`.
    fn act(&mut self, which: Which, action: &str, data: &Json) -> Result<(), &'static str> {
        self.want(which);
        // A service that has just been asked for has yet to say it is there;
        // one that has said it is not, is not.
        let ask = |secret| Ask {
            action: action.to_owned(),
            data: data.clone(),
            secret,
        };
        let follower = match which {
            Which::Network => &self.network,
            Which::Bluetooth => &self.bluetooth,
            Which::Session => &self.login,
            Which::Power => {
                let old = self.parts[2].available && !self.parts[1].available;
                &self.profiles[usize::from(old)]
            }
            Which::Brightness => {
                let backlight = self.backlight.as_ref().ok_or("unavailable")?;
                return backlight.set(data);
            }
            Which::NightLight | Which::Sensors => return Err("unknown-action"),
        };
        let follower = follower.as_ref().ok_or("unavailable")?;
        let secret = (action == "network.answer").then(|| self.typed.take());
        follower.ask(ask(secret));
        if action == "network.airplane" {
            // Bluetooth is a radio too. What it was is Bluetooth's to
            // remember (`bluetooth::Bluez`).
            let flying = self.views.get(Which::Network).flag("airplane");
            let on = match data.get("value") {
                Some(Json::Bool(on)) => *on,
                Some(Json::Text(word)) if word == "toggle" => !flying,
                _ => return Ok(()),
            };
            self.want(Which::Bluetooth);
            if let Some(bluetooth) = &self.bluetooth {
                bluetooth.ask(Ask {
                    action: GROUND.to_owned(),
                    data: Json::Object(BTreeMap::from([("value".to_owned(), Json::Bool(on))])),
                    secret: None,
                });
            }
        }
        Ok(())
    }
}

/// What airplane mode asks of Bluetooth; not an action of a scene's.
pub(crate) const GROUND: &str = "bluetooth.ground";

/// The night light as scenes and scripts read it.
/// `tests::the_night_light_says_whether_anything_can_show_it`.
fn night_view(gamma: &Gamma) -> View {
    let night = &gamma.night;
    let settings = night.settings();
    let hour = |at: u32| Json::Text(format!("{:02}:{:02}", at / 3600, at / 60 % 60));
    View {
        available: gamma.any(),
        values: Row::from([
            ("on", Json::Bool(night.on())),
            ("byHand", Json::Bool(night.by_hand())),
            ("scheduled", Json::Bool(settings.enabled)),
            ("temperature", Json::Number(night.temperature().round())),
            ("day", Json::Number(settings.day.round())),
            // In tens, which is as fine as anybody reads it, so a dusk is
            // not a view for every step.
            ("now", Json::Number((night.kelvins() / 10.0).round() * 10.0)),
            (
                "from",
                settings.hours.map_or(Json::Null, |(from, _)| hour(from)),
            ),
            ("to", settings.hours.map_or(Json::Null, |(_, to)| hour(to))),
            (
                "others",
                Json::List(
                    gamma
                        .held()
                        .map(|name| Json::Text(name.to_owned()))
                        .collect(),
                ),
            ),
        ]),
        lists: Vec::new(),
    }
}

/// Once a loop: what the services said, and their events for Lua.
pub(crate) fn settle(state: &mut Solium) {
    let wanted = crate::qml::hosted::system_wanted();
    for which in Which::ALL {
        if wanted & (1 << which as u32) != 0 {
            state.services.system.want(which);
        }
    }
    state.services.system.settle();
    state
        .gamma
        .settle(state.clock.now(), crate::gamma::night::wall);
    if state.services.system.wanted.contains(&Which::NightLight) {
        let view = night_view(&state.gamma);
        state.services.system.show(Which::NightLight, view);
    }
    // A scene that reads what changed is drawn again; with none reading it,
    // a battery counting down costs a still desktop no frame.
    // `tests::a_change_draws_only_for_a_scene_that_reads_it`.
    if std::mem::take(&mut state.services.system.moved) & wanted != 0 {
        state.redraw = true;
    }
    let events = std::mem::take(&mut state.services.system.events);
    for (which, json) in events {
        let snapshot = state.snapshot();
        let Some(mut scripts) = state.scripts.take() else {
            break;
        };
        let outcome = scripts.service_event(which.name(), &json, snapshot);
        state.scripts = Some(scripts);
        state.apply(outcome);
    }
}

/// One key typed for the password the network asks for; Return sends it.
pub(crate) fn typed(state: &mut Solium, edit: &crate::lock_auth::Edit) {
    if state.services.system.typed.edit(edit)
        && let Err(why) = act(state, Which::Network, "network.answer", &Json::Null)
    {
        tracing::debug!(why, "a password had nowhere to go");
    }
    state.redraw = true;
}

/// An action from Lua or a scene: `network.connect`, `session.suspend`.
pub(crate) fn act(
    state: &mut Solium,
    which: Which,
    action: &str,
    data: &Json,
) -> Result<(), &'static str> {
    let Some((_, verb)) = action.split_once('.') else {
        return Err("unknown-action");
    };
    if !which.actions().contains(&verb) {
        return Err("unknown-action");
    }
    // Nobody at the lock joins a network, pairs a keyboard or ends the
    // session with what is open in it. Sleeping, restarting, turning off and
    // the lights are what a lock screen offers.
    // `tests::at_the_lock_only_the_machine_itself_is_reached`.
    let locked = state.lock.is_some();
    if locked && (matches!(which, Which::Network | Which::Bluetooth) || verb == "log_out") {
        return Err("locked");
    }
    match which {
        Which::NightLight => {
            state.services.system.want(which);
            act_night(state, data)
        }
        Which::Session if verb == "log_out" => {
            state.log_out();
            Ok(())
        }
        _ => state.services.system.act(which, action, data),
    }
}

/// `night_light.set{ on, temperature }`: on or off until the schedule's next
/// change, `on = "auto"` for the schedule again, and how warm it is at night
/// until the configuration is next read.
fn act_night(state: &mut Solium, data: &Json) -> Result<(), &'static str> {
    if !state.gamma.any() {
        return Err("unavailable");
    }
    let on = match data.get("on") {
        None | Some(Json::Null) => None,
        Some(Json::Bool(on)) => Some(Some(*on)),
        Some(Json::Text(word)) if word == "toggle" => Some(Some(!state.gamma.night.on())),
        Some(Json::Text(word)) if word == "auto" => Some(None),
        Some(_) => return Err("bad-data"),
    };
    let temperature = match data.get("temperature") {
        None | Some(Json::Null) => None,
        Some(Json::Number(kelvins)) if (1000.0..=10_000.0).contains(kelvins) => Some(*kelvins),
        Some(_) => return Err("bad-data"),
    };
    if on.is_none() && temperature.is_none() {
        return Err("bad-data");
    }
    state.gamma.night.set(on, temperature);
    state.gamma.touch();
    Ok(())
}

#[cfg(test)]
mod tests;
