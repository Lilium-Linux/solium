//! One service of the system bus, followed from threads of its own, and the
//! calls an action makes on it.
//!
//! Every service here is read the same way, so the reading is written once.
//! A [`Logic`] says which objects it wants ([`Spec`]), makes a [`View`] of
//! what they say, and turns an action into [`Call`]s. It never sees the bus,
//! which is what its tests use; this module never knows what a service
//! means.
//!
//! * **The worker** owns the [`Tree`] of what the service said, and is the
//!   only thread that runs the logic. It reads everything when the service
//!   appears and drops everything when it goes, so a service that starts,
//!   stops or restarts under the session is followed
//!   (`tests::a_service_that_restarts_is_read_again`).
//! * **The listener** hands it every signal the service sent. Nothing is
//!   polled: with nothing changing, every thread here sleeps.
//! * **Each call an action makes** is a thread of its own for as long as it
//!   takes: pairing waits for the user, and nothing else may wait with it
//!   (`tests::a_call_that_takes_long_holds_back_nothing`).
//!
//! The event loop is rung only when the view is not what it was
//! (`tests::a_change_that_shows_nowhere_does_not_wake_the_loop`): an access
//! point is heard of every few seconds, and a desktop showing none sleeps
//! through it.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

use zbus::{
    message::{Message, Type},
    zvariant::{OwnedObjectPath, OwnedValue, StructureBuilder, Value},
};

use super::{
    View,
    tree::{Props, Tree, as_str, entries, unwrap},
};
use crate::{json::Json, services::notifications::server::lock, stillness::Ringing as _};

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECTS: &str = "org.freedesktop.DBus.ObjectManager";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";

/// How long a call may take. Pairing waits for a person to read six digits
/// off another screen, so it is long; only the call's own thread waits.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(120);

/// What a service's logic reads of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spec {
    /// For thread names and the log.
    pub(crate) name: &'static str,
    /// Its name on the bus.
    pub(crate) service: &'static str,
    /// Whether to ask the bus to start it when it is not running, as
    /// UPower's own clients do.
    pub(crate) start: bool,
    /// The object that lists the others, for a service with one.
    pub(crate) manager: Option<&'static str>,
    /// Objects read by name.
    pub(crate) fixed: &'static [(&'static str, &'static str)],
    /// The interfaces kept of the objects `manager` or `listing` names.
    pub(crate) interfaces: &'static [&'static str],
    /// For a service that lists its objects by a method of its own.
    pub(crate) listing: Option<Listing>,
    /// Methods whose answer is kept as if it were a property.
    pub(crate) queries: &'static [Query],
}

/// A method that answers the paths of a service's objects, all of one
/// interface, and the signals that say one came or went.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Listing {
    pub(crate) path: &'static str,
    pub(crate) interface: &'static str,
    pub(crate) method: &'static str,
    pub(crate) added: &'static str,
    pub(crate) removed: &'static str,
    pub(crate) item: &'static str,
}

/// `method` of every object with `interface`, its answer kept as that
/// object's property of the method's name: asked when the object is read,
/// and again when it says `signal`, or that any property of the interface
/// changed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Query {
    pub(crate) interface: &'static str,
    pub(crate) method: &'static str,
    pub(crate) signal: &'static str,
}

/// An action from a scene or a script, on its way to the worker.
pub(crate) struct Ask {
    pub(crate) action: String,
    pub(crate) data: Json,
    /// What was typed into a `SecretField`, for the one action that takes it.
    pub(crate) secret: Option<solium_auth::Secret>,
}

impl Ask {
    pub(crate) fn text(&self, key: &str) -> Result<&str, &'static str> {
        self.data.get(key).and_then(Json::as_str).ok_or("bad-data")
    }

    pub(crate) fn flag(&self, key: &str) -> Result<bool, &'static str> {
        match self.data.get(key) {
            Some(Json::Bool(on)) => Ok(*on),
            _ => Err("bad-data"),
        }
    }

    /// `true`, `false`, or `"toggle"` for the other of what is `now`.
    pub(crate) fn switch(&self, key: &str, now: bool) -> Result<bool, &'static str> {
        match self.data.get(key) {
            Some(Json::Text(word)) if word == "toggle" => Ok(!now),
            _ => self.flag(key),
        }
    }
}

/// The action's name and nothing typed.
impl std::fmt::Debug for Ask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ask({})", self.action)
    }
}

/// One method call on the service.
pub(crate) struct Call {
    pub(crate) path: String,
    pub(crate) interface: &'static str,
    pub(crate) method: &'static str,
    pub(crate) args: Vec<Value<'static>>,
    /// What [`Logic::answered`] is told it was; empty for a call whose only
    /// news is that it failed.
    pub(crate) tag: String,
    /// Its arguments hold a password, and are never printed.
    pub(crate) secret: bool,
}

impl Call {
    pub(crate) fn new(path: &str, interface: &'static str, method: &'static str) -> Self {
        Self {
            path: path.to_owned(),
            interface,
            method,
            args: Vec::new(),
            tag: String::new(),
            secret: false,
        }
    }

    pub(crate) fn set(
        path: &str,
        interface: &'static str,
        name: &'static str,
        value: Value<'static>,
    ) -> Self {
        Self::new(path, PROPERTIES, "Set").with([
            Value::from(interface),
            Value::from(name),
            Value::Value(Box::new(value)),
        ])
    }

    pub(crate) fn with(mut self, args: impl IntoIterator<Item = Value<'static>>) -> Self {
        self.args.extend(args);
        self
    }

    pub(crate) fn tagged(mut self, tag: impl Into<String>) -> Self {
        self.tag = tag.into();
        self
    }
}

/// `tests::a_call_with_a_password_never_prints_it`.
impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}.{}", self.path, self.interface, self.method)?;
        if self.secret {
            f.write_str("(..)")
        } else {
            f.debug_list().entries(&self.args).finish()
        }
    }
}

/// What a service means: its objects as a view, and an action as calls.
/// Runs on the worker, and never touches the bus.
pub(crate) trait Logic: Send + 'static {
    fn spec(&self) -> Spec;
    /// What scenes and scripts read. `None` while the service is not there.
    fn view(&self, tree: Option<&Tree>) -> View;
    fn ask(&mut self, tree: &Tree, ask: Ask) -> Result<Vec<Call>, &'static str>;
    /// Something the service said was taken into `tree`: what follows from
    /// it, if anything.
    fn looked(&mut self, _tree: &Tree) -> Vec<Call> {
        Vec::new()
    }
    /// A tagged call came back: its first value, or the error's name.
    fn answered(&mut self, _tree: &Tree, _tag: &str, _reply: Result<Value<'_>, &str>) -> Vec<Call> {
        Vec::new()
    }
    /// The service called one of ours ([`Logic::serves`]): the answer, now
    /// or later by [`Logic::replies`].
    fn called(&mut self, _tree: &Tree, _method: &str, _args: &[Value<'_>]) -> Reply {
        Reply::Refused("org.freedesktop.DBus.Error.UnknownMethod")
    }
    /// The object path this logic answers at, for a service that asks back.
    fn serves(&self) -> Option<&'static str> {
        None
    }
    /// The answer to the call [`Reply::Later`] put off, once there is one.
    fn replies(&mut self) -> Option<Reply> {
        None
    }
    /// The service went, and whatever was under way with it.
    fn gone(&mut self) {}
}

/// What a call from the service is answered.
#[derive(Debug, PartialEq)]
pub(crate) enum Reply {
    Done(Option<Value<'static>>),
    Refused(&'static str),
    /// Once the user has said. One at a time: a second call put off refuses
    /// the first.
    Later,
}

/// What the event loop hears.
#[derive(Debug)]
pub(crate) enum Fact {
    View(Box<View>),
    /// An action's call came back refused: the action, and the service's
    /// error name.
    Failed {
        action: String,
        error: String,
    },
}

enum Heard {
    Bus(Message),
    Ask(Ask),
    Answered {
        tag: String,
        action: String,
        reply: Result<Message, String>,
    },
    /// The connection ended.
    Closed,
    Stop,
}

/// A service, followed until this is dropped.
#[derive(Debug)]
pub(crate) struct Follower {
    pub(crate) facts: mpsc::Receiver<Fact>,
    say: mpsc::Sender<Heard>,
    ended: Arc<AtomicBool>,
    link: Arc<Mutex<Option<zbus::blocking::Connection>>>,
}

impl Follower {
    /// Follow what `logic` describes on `address`, or on the system bus for
    /// `None` (never in a test). `None` when no thread could be made.
    pub(crate) fn start(address: Option<String>, logic: impl Logic) -> Option<Self> {
        let spec = logic.spec();
        let (facts_out, facts) = mpsc::channel();
        let (say, hear) = mpsc::channel();
        let ended = Arc::new(AtomicBool::new(false));
        let link = Arc::new(Mutex::new(None));
        let worker = Worker {
            logic,
            spec,
            tree: Tree::default(),
            owner: None,
            shown: None,
            facts: facts_out,
            say: say.clone(),
            put_off: None,
        };
        let spawned = std::thread::Builder::new()
            .name(format!("solium-{}", spec.name))
            .spawn({
                let ended = ended.clone();
                let link = link.clone();
                move || worker.run(address.as_deref(), &hear, &ended, &link)
            });
        match spawned {
            Ok(_) => Some(Self {
                facts,
                say,
                ended,
                link,
            }),
            Err(err) => {
                tracing::warn!(?err, service = spec.service, "no thread to follow it");
                None
            }
        }
    }

    pub(crate) fn ask(&self, ask: Ask) {
        let _ = self.say.send(Heard::Ask(ask));
    }
}

impl Drop for Follower {
    /// The connection is closed, which ends the listener, from a thread of
    /// its own, so letting go never waits on the bus.
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Release);
        let _ = self.say.send(Heard::Stop);
        if let Some(connection) = lock(&self.link).take() {
            let closing = std::thread::Builder::new()
                .name("solium-system-close".to_owned())
                .spawn(move || connection.close());
            if let Err(err) = closing {
                tracing::warn!(?err, "no thread to close a system bus connection");
            }
        }
    }
}

/// A connection to `bus`, or to the system bus for `None`.
/// `tests::tests_never_reach_the_system_bus`.
pub(crate) fn connect(bus: Option<&str>) -> zbus::Result<zbus::blocking::Connection> {
    let builder = match bus {
        Some(address) => zbus::blocking::connection::Builder::address(address)?,
        #[cfg(test)]
        None => {
            return Err(zbus::Error::Address(
                "tests never use the system bus".to_owned(),
            ));
        }
        #[cfg(not(test))]
        None => zbus::blocking::connection::Builder::system()?,
    };
    builder.method_timeout(PATIENCE).build()
}

struct Worker<L> {
    logic: L,
    spec: Spec,
    tree: Tree,
    /// The service's unique name while it runs: what it says comes from
    /// here, and calls go here, so a call never starts it by accident.
    owner: Option<String>,
    shown: Option<View>,
    facts: mpsc::Sender<Fact>,
    say: mpsc::Sender<Heard>,
    /// The call [`Reply::Later`] put off.
    put_off: Option<Message>,
}

impl<L: Logic> Worker<L> {
    fn run(
        mut self,
        address: Option<&str>,
        hear: &mpsc::Receiver<Heard>,
        ended: &AtomicBool,
        link: &Mutex<Option<zbus::blocking::Connection>>,
    ) {
        let connection = match connect(address) {
            Ok(connection) => connection,
            Err(err) => {
                tracing::warn!(?err, service = self.spec.service, "no system bus");
                self.show();
                return;
            }
        };
        *lock(link) = Some(connection.clone());
        if ended.load(Ordering::Acquire) {
            let _ = connection.close();
            return;
        }
        if let Err(err) = self.listen(&connection) {
            tracing::warn!(
                ?err,
                service = self.spec.service,
                "the system bus refused this"
            );
            self.show();
            return;
        }
        if self.spec.start {
            // Refused where there is nothing to start: then there is no such
            // service, which is what the view says.
            let _ = connection.call_method(
                Some(DBUS),
                DBUS_PATH,
                Some(DBUS),
                "StartServiceByName",
                &(self.spec.service, 0u32),
            );
        }
        self.owner = owner_of(&connection, self.spec.service);
        self.read_all(&connection);
        let calls = self.logic.looked(&self.tree);
        self.make(&connection, "", calls);
        self.show();
        while let Ok(first) = hear.recv() {
            // Everything that is waiting is taken before anything is shown,
            // so a service saying a hundred things at once is one change.
            let mut next = Some(first);
            while let Some(heard) = next {
                if !self.take(&connection, heard) {
                    return;
                }
                next = hear.try_recv().ok();
            }
            self.show();
        }
    }

    /// The listener, hearing from before the first read, so no change is
    /// missed between the two.
    fn listen(&self, connection: &zbus::blocking::Connection) -> zbus::Result<()> {
        let messages = zbus::blocking::MessageIterator::from(connection);
        let say = self.say.clone();
        std::thread::Builder::new()
            .name(format!("solium-{}-hear", self.spec.name))
            .spawn(move || {
                for message in messages.flatten() {
                    let wanted = matches!(message.message_type(), Type::Signal | Type::MethodCall);
                    if wanted && say.send(Heard::Bus(message)).is_err() {
                        return;
                    }
                }
                let _ = say.send(Heard::Closed);
            })
            .map_err(|err| zbus::Error::Failure(format!("no listening thread: {err}")))?;
        let dbus = zbus::blocking::fdo::DBusProxy::new(connection)?;
        let signal = || zbus::MatchRule::builder().msg_type(Type::Signal);
        dbus.add_match_rule(
            signal()
                .sender(DBUS)?
                .interface(DBUS)?
                .member("NameOwnerChanged")?
                .arg(0, self.spec.service)?
                .build(),
        )?;
        for interface in self.followed() {
            dbus.add_match_rule(
                signal()
                    .sender(self.spec.service)?
                    .interface(PROPERTIES)?
                    .member("PropertiesChanged")?
                    .arg(0, interface)?
                    .build(),
            )?;
        }
        if self.spec.manager.is_some() {
            dbus.add_match_rule(
                signal()
                    .sender(self.spec.service)?
                    .interface(OBJECTS)?
                    .build(),
            )?;
        }
        if let Some(listing) = self.spec.listing {
            for member in [listing.added, listing.removed] {
                dbus.add_match_rule(
                    signal()
                        .sender(self.spec.service)?
                        .interface(listing.interface)?
                        .member(member)?
                        .build(),
                )?;
            }
        }
        for query in self
            .spec
            .queries
            .iter()
            .filter(|query| !query.signal.is_empty())
        {
            dbus.add_match_rule(
                signal()
                    .sender(self.spec.service)?
                    .interface(query.interface)?
                    .member(query.signal)?
                    .build(),
            )?;
        }
        Ok(())
    }

    /// Every interface whose properties are followed, each once.
    fn followed(&self) -> Vec<&'static str> {
        let mut all: Vec<&'static str> = self.spec.interfaces.to_vec();
        all.extend(self.spec.fixed.iter().map(|(_, interface)| *interface));
        all.extend(self.spec.listing.map(|listing| listing.item));
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Everything the service has, read whole.
    fn read_all(&mut self, connection: &zbus::blocking::Connection) {
        self.tree = Tree::default();
        let Some(owner) = self.owner.clone() else {
            return;
        };
        if let Some(manager) = self.spec.manager {
            type Objects = std::collections::HashMap<
                OwnedObjectPath,
                std::collections::HashMap<String, Props>,
            >;
            let objects = connection
                .call_method(
                    Some(owner.as_str()),
                    manager,
                    Some(OBJECTS),
                    "GetManagedObjects",
                    &(),
                )
                .and_then(|reply| reply.body().deserialize::<Objects>());
            match objects {
                Ok(objects) => {
                    for (path, interfaces) in objects {
                        for (interface, props) in interfaces {
                            if self.spec.interfaces.contains(&interface.as_str()) {
                                self.tree.put(path.as_str(), &interface, props);
                            }
                        }
                    }
                }
                Err(err) => tracing::warn!(?err, service = self.spec.service, "its objects"),
            }
        }
        for (path, interface) in self.spec.fixed {
            self.read(connection, &owner, path, interface);
        }
        if let Some(listing) = self.spec.listing {
            let paths = connection
                .call_method(
                    Some(owner.as_str()),
                    listing.path,
                    Some(listing.interface),
                    listing.method,
                    &(),
                )
                .and_then(|reply| reply.body().deserialize::<Vec<OwnedObjectPath>>());
            for path in paths.unwrap_or_default() {
                self.read(connection, &owner, path.as_str(), listing.item);
            }
        }
        let asked: Vec<(String, Query)> = self
            .spec
            .queries
            .iter()
            .flat_map(|query| {
                self.tree
                    .with(query.interface)
                    .map(|(path, _)| (path.to_owned(), *query))
                    .collect::<Vec<_>>()
            })
            .collect();
        for (path, query) in asked {
            self.query(connection, &owner, &path, query);
        }
    }

    /// One interface of one object, whole.
    fn read(
        &mut self,
        connection: &zbus::blocking::Connection,
        owner: &str,
        path: &str,
        interface: &str,
    ) {
        let props = connection
            .call_method(Some(owner), path, Some(PROPERTIES), "GetAll", &interface)
            .and_then(|reply| reply.body().deserialize::<Props>());
        match props {
            Ok(props) => self.tree.put(path, interface, props),
            Err(err) => tracing::debug!(?err, path, interface, "a system service's object"),
        }
    }

    fn query(
        &mut self,
        connection: &zbus::blocking::Connection,
        owner: &str,
        path: &str,
        query: Query,
    ) {
        let answer = connection
            .call_method(Some(owner), path, Some(query.interface), query.method, &())
            .ok()
            .and_then(|reply| first_value(&reply));
        let Some(answer) = answer else {
            return;
        };
        self.tree.merge(
            path,
            query.interface,
            Props::from([(query.method.to_owned(), answer)]),
        );
    }

    /// One thing heard. False when there is nobody left to hear for.
    fn take(&mut self, connection: &zbus::blocking::Connection, heard: Heard) -> bool {
        match heard {
            Heard::Stop => return false,
            Heard::Closed => {
                self.left();
                self.show();
                return false;
            }
            Heard::Ask(ask) => {
                let action = ask.action.clone();
                let calls = if self.owner.is_some() {
                    self.logic.ask(&self.tree, ask)
                } else {
                    Err("unavailable")
                };
                match calls {
                    Ok(calls) => self.make(connection, &action, calls),
                    Err(why) => self.failed(action, why),
                }
                self.answer_back(connection);
            }
            Heard::Answered { tag, action, reply } => {
                if let Err(error) = &reply {
                    self.failed(action.clone(), error);
                }
                if !tag.is_empty() {
                    let value = reply.as_ref().ok().and_then(first_value);
                    let calls = self.logic.answered(
                        &self.tree,
                        &tag,
                        match &reply {
                            Ok(_) => Ok(value.map_or(Value::Bool(true), Value::from)),
                            Err(error) => Err(error.as_str()),
                        },
                    );
                    self.make(connection, &action, calls);
                }
            }
            Heard::Bus(message) if message.message_type() == Type::MethodCall => {
                self.serve(connection, message);
            }
            Heard::Bus(message) => {
                if self.signal(connection, &message) {
                    let calls = self.logic.looked(&self.tree);
                    self.make(connection, "", calls);
                }
            }
        }
        true
    }

    /// A signal taken into the tree. Whether it changed anything held.
    fn signal(&mut self, connection: &zbus::blocking::Connection, message: &Message) -> bool {
        let header = message.header();
        let sender = header
            .sender()
            .map(|name| name.as_str())
            .unwrap_or_default();
        let path = header.path().map(|path| path.as_str()).unwrap_or_default();
        let member = header
            .member()
            .map(|name| name.as_str())
            .unwrap_or_default();
        let interface = header
            .interface()
            .map(|name| name.as_str())
            .unwrap_or_default();
        if sender == DBUS {
            if member == "NameOwnerChanged"
                && let Ok((name, _, owner)) =
                    message.body().deserialize::<(String, String, String)>()
                && name == self.spec.service
            {
                self.left();
                self.owner = (!owner.is_empty()).then_some(owner);
                self.read_all(connection);
                return true;
            }
            return false;
        }
        // Only from the service itself: a signal may be sent to one
        // connection by anybody.
        let Some(owner) = self.owner.clone().filter(|owner| owner == sender) else {
            return false;
        };
        match (interface, member) {
            (PROPERTIES, "PropertiesChanged") => {
                let Ok((of, changed, invalidated)) =
                    message.body().deserialize::<(String, Props, Vec<String>)>()
                else {
                    return false;
                };
                if !self.tree.at(path, &of).exists() {
                    return false;
                }
                self.tree.merge(path, &of, changed);
                if !invalidated.is_empty() {
                    self.read(connection, &owner, path, &of);
                }
                self.ask_again(connection, &owner, path, |query| query.interface == of);
                true
            }
            (OBJECTS, "InterfacesAdded") => {
                type Added = (OwnedObjectPath, std::collections::HashMap<String, Props>);
                let Ok((path, interfaces)) = message.body().deserialize::<Added>() else {
                    return false;
                };
                let mut added = Vec::new();
                for (interface, props) in interfaces {
                    if self.spec.interfaces.contains(&interface.as_str()) {
                        self.tree.put(path.as_str(), &interface, props);
                        added.push(interface);
                    }
                }
                self.ask_again(connection, &owner, path.as_str(), |query| {
                    added.iter().any(|interface| interface == query.interface)
                });
                !added.is_empty()
            }
            (OBJECTS, "InterfacesRemoved") => {
                let Ok((path, interfaces)) = message
                    .body()
                    .deserialize::<(OwnedObjectPath, Vec<String>)>()
                else {
                    return false;
                };
                for interface in interfaces {
                    self.tree.drop_interface(path.as_str(), &interface);
                }
                true
            }
            _ => {
                if let Some(listing) = self.spec.listing
                    && interface == listing.interface
                    && let Ok(item) = message.body().deserialize::<OwnedObjectPath>()
                {
                    if member == listing.added {
                        self.read(connection, &owner, item.as_str(), listing.item);
                    } else if member == listing.removed {
                        self.tree.drop_interface(item.as_str(), listing.item);
                    }
                    return true;
                }
                self.ask_again(connection, &owner, path, |query| {
                    query.interface == interface && query.signal == member
                });
                true
            }
        }
    }

    fn ask_again(
        &mut self,
        connection: &zbus::blocking::Connection,
        owner: &str,
        path: &str,
        which: impl Fn(&Query) -> bool,
    ) {
        for query in self.spec.queries.iter().filter(|query| which(query)) {
            self.query(connection, owner, path, *query);
        }
    }

    /// The service went: nothing it said holds.
    fn left(&mut self) {
        self.owner = None;
        self.tree = Tree::default();
        self.put_off = None;
        self.logic.gone();
    }

    /// Make each call on a thread of its own.
    fn make(&mut self, connection: &zbus::blocking::Connection, action: &str, calls: Vec<Call>) {
        let Some(owner) = self.owner.clone() else {
            return;
        };
        for call in calls {
            let connection = connection.clone();
            let owner = owner.clone();
            let say = self.say.clone();
            let action = action.to_owned();
            let name = format!("solium-{}-call", self.spec.name);
            let spawned = std::thread::Builder::new().name(name).spawn(move || {
                tracing::debug!(?call, "a call on a system service");
                let (tag, secret) = (call.tag.clone(), call.secret);
                let reply = send(&connection, &owner, call).map_err(|err| match err {
                    zbus::Error::MethodError(name, why, _) => {
                        tracing::info!(error = name.as_str(), why, action, "refused");
                        name.as_str().to_owned()
                    }
                    // Not with what was sent, which may be a password.
                    _ if secret => "failed".to_owned(),
                    err => {
                        tracing::info!(?err, action, "a call on a system service failed");
                        "failed".to_owned()
                    }
                });
                let _ = say.send(Heard::Answered { tag, action, reply });
            });
            if let Err(err) = spawned {
                tracing::warn!(?err, "no thread for a call on a system service");
            }
        }
    }

    /// The service calls back, as BlueZ does with a pairing's questions.
    fn serve(&mut self, connection: &zbus::blocking::Connection, message: Message) {
        let header = message.header();
        let ours = header.path().map(|path| path.as_str()) == self.logic.serves()
            && self.logic.serves().is_some();
        let from = header.sender().map(|name| name.as_str().to_owned());
        if !ours || from.is_none() || from != self.owner {
            drop(header);
            refuse(
                connection,
                &message,
                "org.freedesktop.DBus.Error.AccessDenied",
            );
            return;
        }
        let method = header
            .member()
            .map(|name| name.as_str().to_owned())
            .unwrap_or_default();
        drop(header);
        let body = message.body();
        let args: Vec<Value<'_>> = body
            .deserialize::<zbus::zvariant::Structure<'_>>()
            .map(|args| args.into_fields())
            .unwrap_or_default();
        let reply = self.logic.called(&self.tree, &method, &args);
        drop(args);
        drop(body);
        if reply == Reply::Later {
            if let Some(before) = self.put_off.replace(message) {
                refuse(connection, &before, "org.bluez.Error.Canceled");
            }
        } else {
            answer(connection, &message, reply);
            self.answer_back(connection);
        }
    }

    fn answer_back(&mut self, connection: &zbus::blocking::Connection) {
        if let Some(reply) = self.logic.replies()
            && let Some(message) = self.put_off.take()
        {
            answer(connection, &message, reply);
        }
    }

    fn failed(&self, action: String, error: &str) {
        if action.is_empty() {
            return;
        }
        let _ = self.facts.send_and_ring(Fact::Failed {
            action,
            error: error.to_owned(),
        });
    }

    /// Tell the loop, if there is anything to tell.
    fn show(&mut self) {
        let view = self.logic.view(self.owner.is_some().then_some(&self.tree));
        if self.shown.as_ref() != Some(&view) {
            self.shown = Some(view.clone());
            let _ = self.facts.send_and_ring(Fact::View(Box::new(view)));
        }
    }
}

fn owner_of(connection: &zbus::blocking::Connection, service: &str) -> Option<String> {
    connection
        .call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "GetNameOwner", &service)
        .and_then(|reply| reply.body().deserialize::<String>())
        .ok()
        .filter(|owner| !owner.is_empty())
}

fn send(connection: &zbus::blocking::Connection, owner: &str, call: Call) -> zbus::Result<Message> {
    let (path, interface) = (call.path.as_str(), Some(call.interface));
    if call.args.is_empty() {
        return connection.call_method(Some(owner), path, interface, call.method, &());
    }
    let mut body = StructureBuilder::new();
    for value in call.args {
        body = body.append_field(value);
    }
    let body = body.build()?;
    connection.call_method(Some(owner), path, interface, call.method, &body)
}

fn answer(connection: &zbus::blocking::Connection, message: &Message, reply: Reply) {
    let header = message.header();
    let sent = match reply {
        Reply::Done(None) => connection.reply(&header, &()),
        Reply::Done(Some(Value::Str(text))) => connection.reply(&header, &text.as_str()),
        Reply::Done(Some(Value::U32(number))) => connection.reply(&header, &number),
        Reply::Done(Some(value)) => connection.reply(&header, &value),
        Reply::Refused(name) => return refuse(connection, message, name),
        Reply::Later => return,
    };
    if let Err(err) = sent {
        tracing::debug!(?err, "a system service was not answered");
    }
}

fn refuse(connection: &zbus::blocking::Connection, message: &Message, name: &'static str) {
    let Ok(name) = zbus::names::ErrorName::try_from(name) else {
        return;
    };
    if let Err(err) = connection.reply_error(&message.header(), name, &"refused") {
        tracing::debug!(?err, "a system service was not answered");
    }
}

/// A reply's first value, whatever its type; `None` for one with none.
fn first_value(reply: &Message) -> Option<OwnedValue> {
    let body = reply.body();
    let args: zbus::zvariant::Structure<'_> = body.deserialize().ok()?;
    args.into_fields()
        .into_iter()
        .next()
        .and_then(|value| OwnedValue::try_from(value).ok())
}

/// A dictionary of dictionaries, as NetworkManager's settings are, as one:
/// `connection.id`, `802-11-wireless.ssid`.
pub(crate) fn flattened<'v>(value: &'v Value<'_>) -> Vec<(String, &'v Value<'v>)> {
    entries(value)
        .into_iter()
        .flat_map(|(group, values)| {
            entries(values)
                .into_iter()
                .map(move |(key, value)| (format!("{group}.{key}"), value))
        })
        .collect()
}

/// A reply that is a path.
pub(crate) fn path_of(value: &Value<'_>) -> String {
    as_str(unwrap(value)).to_owned()
}

#[cfg(test)]
pub(crate) mod tests;
