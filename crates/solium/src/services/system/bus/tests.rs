//! The follower against a stand-in system bus at a socket of the test's own:
//! no bus, real or private, is anywhere near. [`Stand`] is every service's
//! tests' too.

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use super::*;

pub(crate) const WITHIN: Duration = Duration::from_secs(10);
const OWNER: &str = ":1.7";

/// What a method of the stand-in's answers.
pub(crate) enum Said {
    Values(Vec<Value<'static>>),
    Refused(&'static str),
    /// Nothing, for as long as the test runs.
    Never,
}

type Answer = Box<dyn Fn(&mut Inner, &[Value<'_>]) -> Said + Send + Sync>;

/// A service as its clients know it: its objects, and what it was asked.
pub(crate) struct Inner {
    pub(crate) up: bool,
    pub(crate) tree: Tree,
    pub(crate) heard: Vec<(String, String, Vec<OwnedValue>)>,
    answers: HashMap<&'static str, Arc<Answer>>,
    service: &'static str,
}

pub(crate) struct Stand {
    directory: PathBuf,
    pub(crate) address: String,
    pub(crate) inner: Arc<Mutex<Inner>>,
    peers: Arc<Mutex<Vec<zbus::blocking::Connection>>>,
}

pub(crate) fn props(values: impl IntoIterator<Item = (&'static str, Value<'static>)>) -> Props {
    values
        .into_iter()
        .map(|(name, value)| {
            let value = OwnedValue::try_from(value).expect("an owned value");
            (name.to_owned(), value)
        })
        .collect()
}

fn body(values: Vec<Value<'static>>) -> Option<zbus::zvariant::Structure<'static>> {
    if values.is_empty() {
        return None;
    }
    let mut body = StructureBuilder::new();
    for value in values {
        body = body.append_field(value);
    }
    Some(body.build().expect("a body"))
}

/// The driver's part, and the objects': everything but a service's own
/// methods.
fn usual(inner: &mut Inner, path: &str, interface: &str, member: &str, args: &[Value<'_>]) -> Said {
    let word = |at: usize| args.get(at).map(|arg| as_str(unwrap(arg)).to_owned());
    match (interface, member) {
        (DBUS, "Hello") => Said::Values(vec![Value::from(":1.1")]),
        (DBUS, "GetNameOwner") => {
            if inner.up && word(0).as_deref() == Some(inner.service) {
                Said::Values(vec![Value::from(OWNER)])
            } else {
                Said::Refused("org.freedesktop.DBus.Error.NameHasNoOwner")
            }
        }
        (DBUS, "StartServiceByName") => {
            inner
                .heard
                .push(("start".to_owned(), word(0).unwrap_or_default(), Vec::new()));
            Said::Values(vec![Value::from(1u32)])
        }
        (DBUS, _) => Said::Values(Vec::new()),
        (PROPERTIES, "GetAll") => {
            let interface = word(0).unwrap_or_default();
            match inner.tree.at(path, &interface).0 {
                Some(props) => Said::Values(vec![Value::from(copy(props))]),
                None => Said::Refused("org.freedesktop.DBus.Error.UnknownObject"),
            }
        }
        (OBJECTS, "GetManagedObjects") => {
            let all: HashMap<
                zbus::zvariant::ObjectPath<'static>,
                HashMap<String, HashMap<String, Value<'static>>>,
            > = inner
                .tree
                .objects
                .iter()
                .map(|(path, interfaces)| {
                    let path = zbus::zvariant::ObjectPath::try_from(path.clone()).expect("a path");
                    let interfaces = interfaces
                        .iter()
                        .map(|(name, props)| (name.clone(), copy(props)))
                        .collect();
                    (path, interfaces)
                })
                .collect();
            Said::Values(vec![Value::from(all)])
        }
        _ => Said::Refused("org.freedesktop.DBus.Error.UnknownMethod"),
    }
}

fn copy(props: &Props) -> HashMap<String, Value<'static>> {
    props
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                Value::from(value.try_clone().expect("cloned")),
            )
        })
        .collect()
}

impl Stand {
    /// `service` at a socket of its own, up, with `objects`.
    pub(crate) fn new(
        service: &'static str,
        objects: impl IntoIterator<Item = (&'static str, &'static str, Props)>,
    ) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let directory = std::env::temp_dir().join(format!(
            "solium-system-bus-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a directory");
        let path = directory.join("bus");
        let listener = std::os::unix::net::UnixListener::bind(&path).expect("binding the socket");
        let mut tree = Tree::default();
        for (path, interface, props) in objects {
            tree.put(path, interface, props);
        }
        let inner = Arc::new(Mutex::new(Inner {
            up: true,
            tree,
            heard: Vec::new(),
            answers: HashMap::new(),
            service,
        }));
        let peers = Arc::new(Mutex::new(Vec::new()));
        std::thread::spawn({
            let (inner, peers) = (inner.clone(), peers.clone());
            move || {
                while let Ok((stream, _)) = listener.accept() {
                    // With its messages from the first: a client's `Hello`
                    // comes on the heels of the handshake.
                    let Ok(messages) =
                        zbus::blocking::connection::Builder::async_io_unix_stream(stream)
                            .server(zbus::Guid::generate())
                            .expect("a server guid")
                            .p2p()
                            .build_message_iterator()
                    else {
                        continue;
                    };
                    lock(&peers).push(zbus::blocking::Connection::from(&messages));
                    let inner = inner.clone();
                    std::thread::spawn(move || serve(messages, &inner));
                }
            }
        });
        Self {
            address: format!("unix:path={}", path.display()),
            directory,
            inner,
            peers,
        }
    }

    /// `method` of any object answers this from now on.
    pub(crate) fn answers(
        &self,
        method: &'static str,
        answer: impl Fn(&mut Inner, &[Value<'_>]) -> Said + Send + Sync + 'static,
    ) {
        lock(&self.inner)
            .answers
            .insert(method, Arc::new(Box::new(answer)));
    }

    pub(crate) fn signal<B>(&self, from: &str, path: &str, interface: &str, member: &str, body: &B)
    where
        B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType,
    {
        let signal = Message::signal(path, interface, member)
            .and_then(|b| b.sender(from))
            .and_then(|b| b.build(body))
            .expect("a signal");
        for peer in lock(&self.peers).iter() {
            let _ = peer.send(&signal);
        }
    }

    /// The service changed these, and says so.
    pub(crate) fn change(&self, path: &str, interface: &str, changed: Props) {
        let said = copy(&changed);
        lock(&self.inner).tree.merge(path, interface, changed);
        self.signal(
            OWNER,
            path,
            PROPERTIES,
            "PropertiesChanged",
            &(interface, said, Vec::<String>::new()),
        );
    }

    /// An object appeared.
    pub(crate) fn add(&self, path: &'static str, interface: &'static str, props: Props) {
        let said = HashMap::from([(interface, copy(&props))]);
        lock(&self.inner).tree.put(path, interface, props);
        let object = zbus::zvariant::ObjectPath::from_static_str(path).expect("a path");
        self.signal(OWNER, "/", OBJECTS, "InterfacesAdded", &(object, said));
    }

    /// The service itself comes or goes.
    pub(crate) fn turn(&self, up: bool) {
        let service = {
            let mut inner = lock(&self.inner);
            inner.up = up;
            inner.service
        };
        let (old, new) = if up { ("", OWNER) } else { (OWNER, "") };
        self.signal(
            DBUS,
            DBUS_PATH,
            DBUS,
            "NameOwnerChanged",
            &(service, old, new),
        );
    }

    /// Call a method of Solium's own, as the service does, and its reply.
    pub(crate) fn call_back<B>(
        &self,
        path: &str,
        interface: &str,
        member: &str,
        body: &B,
    ) -> mpsc::Receiver<Result<Message, String>>
    where
        B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType,
    {
        let peer = lock(&self.peers)
            .first()
            .cloned()
            .expect("Solium connected");
        let call = Message::method_call(path, member)
            .and_then(|b| b.interface(interface))
            .and_then(|b| b.sender(OWNER))
            .and_then(|b| b.build(body))
            .expect("a call");
        let serial = call.primary_header().serial_num();
        let (out, answer) = mpsc::channel();
        let replies = zbus::blocking::MessageIterator::from(&peer);
        peer.send(&call).expect("sent");
        std::thread::spawn(move || {
            for message in replies.flatten() {
                if message.header().reply_serial() != Some(serial) {
                    continue;
                }
                let said = match message.message_type() {
                    Type::Error => Err(message
                        .header()
                        .error_name()
                        .map(|name| name.as_str().to_owned())
                        .unwrap_or_default()),
                    _ => Ok(message),
                };
                let _ = out.send(said);
                return;
            }
        });
        answer
    }

    /// Every method of the service's own it was asked, by name.
    pub(crate) fn heard(&self) -> Vec<String> {
        lock(&self.inner)
            .heard
            .iter()
            .filter(|(method, ..)| method != "start")
            .map(|(method, ..)| method.clone())
            .collect()
    }

    /// The arguments of the last call of `method`, once it was made.
    pub(crate) fn asked(&self, method: &str) -> (String, Vec<OwnedValue>) {
        let deadline = Instant::now() + WITHIN;
        loop {
            let found = lock(&self.inner)
                .heard
                .iter()
                .rev()
                .find(|(each, ..)| each == method)
                .map(|(_, path, args)| {
                    (
                        path.clone(),
                        args.iter()
                            .map(|arg| arg.try_clone().expect("cloned"))
                            .collect(),
                    )
                });
            if let Some(found) = found {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "{method} was never called, only {:?}",
                self.heard()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Stand {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn serve(messages: zbus::blocking::MessageIterator, inner: &Arc<Mutex<Inner>>) {
    let connection = zbus::blocking::Connection::from(&messages);
    for message in messages.flatten() {
        if message.message_type() != Type::MethodCall {
            continue;
        }
        let header = message.header();
        let path = header.path().map(|it| it.to_string()).unwrap_or_default();
        let interface = header
            .interface()
            .map(|it| it.to_string())
            .unwrap_or_default();
        let member = header.member().map(|it| it.to_string()).unwrap_or_default();
        let sent = message.body();
        let args: Vec<Value<'_>> = sent
            .deserialize::<zbus::zvariant::Structure<'_>>()
            .map(|args| args.into_fields())
            .unwrap_or_default();
        let own = lock(inner)
            .answers
            .iter()
            .find(|(name, _)| **name == member)
            .map(|(_, answer)| answer.clone());
        let said = {
            let mut inner = lock(inner);
            if interface != DBUS && !matches!(member.as_str(), "GetAll" | "GetManagedObjects") {
                let args = args
                    .iter()
                    .map(|arg| OwnedValue::try_from(arg).expect("owned"))
                    .collect();
                inner.heard.push((member.clone(), path.clone(), args));
            }
            match own {
                Some(answer) => answer(&mut inner, &args),
                None => usual(&mut inner, &path, &interface, &member, &args),
            }
        };
        let _ = match said {
            Said::Values(values) => match body(values) {
                Some(values) => connection.reply(&header, &values),
                None => connection.reply(&header, &()),
            },
            Said::Refused(name) => connection.reply_error(
                &header,
                zbus::names::ErrorName::try_from(name).expect("an error's name"),
                &"no",
            ),
            Said::Never => continue,
        };
    }
}

/// The follower's next view that `wanted` likes.
pub(crate) fn view(follower: &Follower, wanted: impl Fn(&View) -> bool) -> View {
    let deadline = Instant::now() + WITHIN;
    let mut last = None;
    while let Ok(fact) = follower
        .facts
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        match fact {
            Fact::View(view) if wanted(&view) => return *view,
            fact => last = Some(fact),
        }
    }
    panic!("no such view; the last thing heard was {last:?}");
}

/// The follower's next refusal.
pub(crate) fn refusal(follower: &Follower) -> (String, String) {
    let deadline = Instant::now() + WITHIN;
    while let Ok(fact) = follower
        .facts
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        if let Fact::Failed { action, error } = fact {
            return (action, error);
        }
    }
    panic!("nothing was refused");
}

pub(crate) fn ask(action: &str, data: &str) -> Ask {
    Ask {
        action: action.to_owned(),
        data: Json::parse(data).expect("JSON"),
        secret: None,
    }
}

const THING: &str = "org.example.Thing";

/// One object with a `Level` and a `Noise`, and a method that may take for
/// ever.
struct Demo;

impl Logic for Demo {
    fn spec(&self) -> Spec {
        Spec {
            name: "demo",
            service: "org.example",
            start: false,
            manager: Some("/"),
            fixed: &[],
            interfaces: &[THING],
            listing: None,
            queries: &[],
        }
    }

    fn view(&self, tree: Option<&Tree>) -> View {
        let Some(tree) = tree else {
            return View::absent(&[]);
        };
        let level = tree.at("/thing", THING).number("Level").unwrap_or(-1.0);
        View {
            available: true,
            values: [("level", Json::Number(level))].into(),
            lists: Vec::new(),
        }
    }

    fn ask(&mut self, _tree: &Tree, ask: Ask) -> Result<Vec<Call>, &'static str> {
        match ask.action.as_str() {
            "wait" => Ok(vec![Call::new("/thing", THING, "Wait")]),
            "set" => Ok(vec![Call::set("/thing", THING, "Level", Value::from(3u32))]),
            _ => Err("unknown-action"),
        }
    }
}

fn demo(level: u32) -> Stand {
    Stand::new(
        "org.example",
        [("/thing", THING, props([("Level", Value::from(level))]))],
    )
}

fn level(wanted: f64) -> impl Fn(&View) -> bool {
    move |view| view.values.get("level") == Some(&Json::Number(wanted))
}

/// **A service that stops is gone, and one that starts again is read
/// whole**: what it said before it went is not what it says now.
#[test]
fn a_service_that_restarts_is_read_again() {
    let stand = demo(1);
    let follower = Follower::start(Some(stand.address.clone()), Demo).expect("followed");
    view(&follower, level(1.0));
    stand.turn(false);
    assert!(!view(&follower, |view| !view.available).available);
    lock(&stand.inner)
        .tree
        .put("/thing", THING, props([("Level", Value::from(5u32))]));
    stand.turn(true);
    assert!(view(&follower, level(5.0)).available);
    // And it is heard again, not only read.
    stand.change("/thing", THING, props([("Level", Value::from(6u32))]));
    view(&follower, level(6.0));
}

/// A call the service takes its time over, as a pairing does, holds back
/// neither what else it says nor the next action.
#[test]
fn a_call_that_takes_long_holds_back_nothing() {
    let stand = demo(1);
    stand.answers("Wait", |_, _| Said::Never);
    stand.answers("Set", |_, _| Said::Values(Vec::new()));
    let follower = Follower::start(Some(stand.address.clone()), Demo).expect("followed");
    view(&follower, level(1.0));
    follower.ask(ask("wait", "{}"));
    stand.asked("Wait");
    follower.ask(ask("set", "{}"));
    stand.asked("Set");
    stand.change("/thing", THING, props([("Level", Value::from(2u32))]));
    view(&follower, level(2.0));
}

/// **What shows nowhere wakes nobody**: an access point's clock, a signal
/// one part in a hundred stronger.
#[test]
fn a_change_that_shows_nowhere_does_not_wake_the_loop() {
    let stand = demo(1);
    let follower = Follower::start(Some(stand.address.clone()), Demo).expect("followed");
    view(&follower, level(1.0));
    stand.change("/thing", THING, props([("Noise", Value::from(1u32))]));
    stand.change("/thing", THING, props([("Level", Value::from(1u32))]));
    stand.change("/thing", THING, props([("Level", Value::from(9u32))]));
    // The very next thing heard is the one that shows.
    match follower.facts.recv_timeout(WITHIN) {
        Ok(Fact::View(view)) => assert!(level(9.0)(&view), "{view:?}"),
        other => panic!("{other:?}"),
    }
}

/// Another program on the bus that speaks as the service is not heard.
#[test]
fn only_the_service_itself_is_heard() {
    let stand = demo(1);
    let follower = Follower::start(Some(stand.address.clone()), Demo).expect("followed");
    view(&follower, level(1.0));
    let lie = HashMap::from([("Level", Value::from(66u32))]);
    stand.signal(
        ":1.66",
        "/thing",
        PROPERTIES,
        "PropertiesChanged",
        &(THING, lie, Vec::<String>::new()),
    );
    stand.change("/thing", THING, props([("Level", Value::from(2u32))]));
    match follower.facts.recv_timeout(WITHIN) {
        Ok(Fact::View(view)) => assert!(level(2.0)(&view), "{view:?}"),
        other => panic!("{other:?}"),
    }
}

/// **An action on a service that is not there says so.**
#[test]
fn an_action_on_a_service_that_is_not_there_is_refused() {
    let stand = demo(1);
    lock(&stand.inner).up = false;
    let follower = Follower::start(Some(stand.address.clone()), Demo).expect("followed");
    assert!(!view(&follower, |_| true).available);
    follower.ask(ask("set", "{}"));
    assert_eq!(
        refusal(&follower),
        ("set".to_owned(), "unavailable".to_owned())
    );
    assert!(stand.heard().is_empty());
}

#[test]
fn a_call_with_a_password_never_prints_it() {
    let mut call = Call::new("/", "a.b", "Join").with([Value::from("hunter2")]);
    assert!(format!("{call:?}").contains("hunter2"));
    call.secret = true;
    assert_eq!(format!("{call:?}"), "/ a.b.Join(..)");
    let mut asked = ask("network.answer", "{}");
    let mut secret = solium_auth::Secret::new();
    secret.push_str("hunter2");
    asked.secret = Some(secret);
    assert_eq!(format!("{asked:?}"), "Ask(network.answer)");
}

/// The real system bus is not reached from a test, whatever asks for it.
#[test]
fn tests_never_reach_the_system_bus() {
    assert!(connect(None).is_err());
}
