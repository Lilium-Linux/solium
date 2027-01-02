//! The compositor's end of the socket to the window manager.
//!
//! Messages go out whole and come back whole, and that is all this is: who
//! waits for which answer, and for how long, is [`crate::wm::Scripts`]'s. A
//! question the window manager asks, a `query`, is answered here as it is
//! read, from whoever the reader says answers.
//!
//! The window manager is a program of its own, the socket its standard
//! input: the shipped `solium-lua`, or the command the user's `wm.toml`
//! names ([`crate::wm::Chosen`]). The compositor hands it nothing else, and
//! names none of its files: a window manager finds its own configuration,
//! and says in `hello-answer` where that is. A test runs it on a thread of
//! its own instead, over a socket pair all the same, so every test of the
//! configuration crosses the protocol.

use std::cell::RefCell;
use std::io::Read as _;
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use smithay::reexports::rustix;
use solium_wm_protocol::frame;
use solium_wm_protocol::{self as wire, Message};

use solium_wm_protocol::Ask;

use crate::wm::{Chosen, Which};

/// The compositor's Wayland socket, which a window manager written for
/// river connects to: set once, when the socket is made.
static WAYLAND_SOCKET: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();

/// Say which socket a river window manager is to connect to.
pub(crate) fn set_wayland_socket(name: &std::ffi::OsStr) {
    let _ = WAYLAND_SOCKET.set(name.to_owned());
}

/// The most that waits to be written to a window manager that is not
/// reading, in bytes. Its socket's buffer holds hundreds of batches, and
/// [`crate::wm::Scripts::stalled`] gives up on one that says nothing long
/// before this much has come after them.
const UNREAD: usize = 2 * frame::DEFAULT_MAX;

/// The most that is read from the window manager at one go when nothing is
/// waited for, in bytes. One that writes without a pause is read a part at a
/// time, with what it asked for applied and the screen drawn in between:
/// the socket wakes the loop again for the rest.
const AT_ONCE: usize = 1 << 20;

/// The connection, and the window manager at its other end. The socket is
/// never waited on for a write: what it will not take now goes out as the
/// connection is next read ([`Self::fill`]), so a window manager that is
/// not reading holds nothing up.
pub(crate) struct Link {
    /// Non-blocking.
    stream: UnixStream,
    reader: RefCell<frame::Reader>,
    writer: RefCell<frame::Writer>,
    /// What is left of [`AT_ONCE`] since [`Self::begin`].
    room: std::cell::Cell<usize>,
    peer: Peer,
    /// The connection failed: the window manager is stopped without a
    /// goodbye it would not read.
    abandoned: std::cell::Cell<bool>,
    /// When the window manager last wrote anything.
    heard: std::cell::Cell<Instant>,
}

enum Peer {
    #[cfg_attr(
        test,
        expect(dead_code, reason = "a test runs the window manager on a thread")
    )]
    Process(RefCell<std::process::Child>),
    /// A window manager written for river: its process, a Wayland client
    /// of the compositor's (none for a test's, run on a thread), and the
    /// bridge at the other end of this socket, which speaks for it.
    River {
        child: Option<RefCell<std::process::Child>>,
        bridge: std::rc::Rc<RefCell<crate::river::Bridge>>,
    },
    #[cfg(test)]
    Thread {
        control: Option<std::sync::mpsc::Sender<tests::Control>>,
        thread: Option<std::thread::JoinHandle<()>>,
    },
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.peer {
            Peer::Process(child) => write!(f, "Link(process {})", child.borrow().id()),
            Peer::River { bridge, .. } => write!(f, "Link(river {})", bridge.borrow().pid()),
            #[cfg(test)]
            Peer::Thread { .. } => f.write_str("Link(thread)"),
        }
    }
}

impl Link {
    /// Start the window manager `which` says, and wait `within` for its
    /// `hello-answer`: what its configuration asked for as it loaded, and
    /// where that configuration is. Its questions while it loads go to
    /// `answers`. Started safe it is the shipped window manager whatever
    /// `chosen`, the user's `wm.toml`, names, and `hello` tells it so.
    /// `keeps` is what the window manager it takes the place of kept,
    /// handed to it in `hello`: nothing, for the first.
    pub(crate) fn start(
        which: &Which,
        chosen: &Chosen,
        keeps: Vec<(String, wire::Doc)>,
        answers: &dyn Ask,
        within: Duration,
    ) -> Result<(Self, wire::HelloAnswer)> {
        Self::open(which, chosen)?.greeted(which.safe(), keeps, answers, within)
    }

    /// Say `hello` to the window manager at the other end, and wait
    /// `within` for its `hello-answer`: the link, and the answer. One that
    /// speaks another version of the protocol, says goodbye, or says
    /// nothing in that time is the error.
    fn greeted(
        self,
        safe: bool,
        keeps: Vec<(String, wire::Doc)>,
        answers: &dyn Ask,
        within: Duration,
    ) -> Result<(Self, wire::HelloAnswer)> {
        let link = self;
        // One that does not get as far as an answer is stopped, not said
        // goodbye to and waited for: the next is waiting to start.
        link.abandon();
        // What goes wrong on the socket is said as what the window manager
        // did, for whoever reports it to put a name to.
        let named = |err: anyhow::Error| anyhow!("the window manager {err:#}");
        link.send(&Message::Hello(wire::Hello {
            version: wire::VERSION.to_owned(),
            debug: crate::dev::debug_mode(),
            keeps: keeps
                .into_iter()
                .map(|(name, document)| wire::Kept { name, document })
                .collect(),
            safe,
        }))
        .map_err(named)?;
        let answered = link
            .next(Some(Instant::now() + within), answers)
            .map_err(named)?;
        match answered {
            Some(Message::HelloAnswer(answer)) => {
                if !wire::compatible(wire::VERSION, &answer.version) {
                    bail!(
                        "the window manager speaks the protocol {}, the compositor {}",
                        answer.version,
                        wire::VERSION
                    );
                }
                link.abandoned.set(false);
                Ok((link, answer))
            }
            Some(Message::Goodbye(why)) => Err(anyhow!(why)),
            Some(other) => bail!("the window manager answered `hello` with {other:?}"),
            None => bail!("the window manager did not answer `hello` within {within:?}"),
        }
    }

    /// Write `message` to the window manager, whole. An error here, and
    /// from [`Self::next`], says what the window manager did: it follows
    /// "the window manager" wherever it is reported.
    ///
    /// Nothing here waits: what the socket has no room for is kept, and
    /// written when there is
    /// (`script::tests::waits::a_window_manager_that_does_not_read_holds_nothing_up`).
    pub(crate) fn send(&self, message: &Message) -> Result<()> {
        self.write(message)?;
        if !matches!(message, Message::Hello(_)) {
            self.wake();
        }
        Ok(())
    }

    fn write(&self, message: &Message) -> Result<()> {
        self.writer.borrow_mut().push(message);
        self.push_out()?;
        if self.writer.borrow().waiting() > UNREAD {
            bail!("has read nothing of what it was sent");
        }
        Ok(())
    }

    /// Write what is waiting, as far as the socket takes it.
    fn push_out(&self) -> Result<()> {
        loop {
            let waiting = {
                let mut writer = self.writer.borrow_mut();
                writer
                    .flush(&mut &self.stream)
                    .context("could not be written to")?;
                writer.waiting()
            };
            // The bridge reads on this thread, and answers as it reads: the
            // answer is there before anyone waits for it, and its reading
            // is what makes room for the rest.
            let Peer::River { bridge, .. } = &self.peer else {
                return Ok(());
            };
            bridge.borrow_mut().pump();
            if waiting == 0 {
                return Ok(());
            }
        }
    }

    /// Before what has come is read without waiting: the most that is taken
    /// before the caller has its turn is [`AT_ONCE`] from here.
    pub(crate) fn begin(&self) {
        self.room.set(AT_ONCE);
    }

    /// The window manager's next message, its questions answered from
    /// `answers` on the way. Waited for until `until`; with none, only read
    /// if it has already come. `None` when nothing came.
    pub(crate) fn next(
        &self,
        until: Option<Instant>,
        answers: &dyn Ask,
    ) -> Result<Option<Message>> {
        loop {
            let (read, unknown) = {
                let mut reader = self.reader.borrow_mut();
                (reader.next_message(), reader.unknown())
            };
            if unknown > 0 {
                // A window manager built for a newer protocol: what this
                // compositor has no word for is left out, and said.
                tracing::warn!(
                    left_out = unknown,
                    "the window manager sent what this version of the protocol does not have; \
                     left out"
                );
            }
            match read {
                Ok(Some(Message::Query(wire::Asked { serial, query }))) => {
                    let reply = answers
                        .ask(query.clone())
                        .unwrap_or_else(|| unanswered(&query));
                    self.write(&Message::Reply(wire::Replied { serial, reply }))?;
                }
                Ok(Some(other)) => return Ok(Some(other)),
                Ok(None) => {
                    if !self.fill(until)? {
                        return Ok(None);
                    }
                }
                Err(err) => bail!("sent what is not a message: {err}"),
            }
        }
    }

    /// Read more of what the window manager wrote: `false` when nothing
    /// came by `until`, or, with none, when nothing is there to read.
    fn fill(&self, until: Option<Instant>) -> Result<bool> {
        // What the bridge had no room to write is written as this reads.
        if let Peer::River { bridge, .. } = &self.peer {
            bridge.borrow_mut().pump();
        }
        // What an earlier write left, now that there may be room.
        if self.writer.borrow().waiting() > 0 {
            self.push_out()?;
        }
        if until.is_none() && self.room.get() == 0 {
            return Ok(false);
        }
        if let Some(until) = until
            && !self.wait(until)?
        {
            return Ok(false);
        }
        let mut chunk = [0u8; 64 * 1024];
        match (&self.stream).read(&mut chunk) {
            Ok(0) => match self.exited(LEAVING) {
                Some(status) => bail!("closed its connection ({status})"),
                None => bail!("closed its connection"),
            },
            Ok(count) => {
                self.heard.set(Instant::now());
                self.room.set(self.room.get().saturating_sub(count));
                self.reader
                    .borrow_mut()
                    .push(chunk.get(..count).unwrap_or_default());
                Ok(true)
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                // Its end of the socket may be held open by a program it
                // started and gave its own standard input, and river's is
                // the bridge's, which outlives it. With nothing left to
                // read, its process says whether it has gone: after what it
                // said last, which may be to end the session
                // (`tests::a_river_window_manager_that_goes_is_heard_out`).
                if let Some(status) = self.exited(Duration::ZERO) {
                    bail!("exited: {status}");
                }
                // Waited for, and woken with only room to write.
                Ok(until.is_some())
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => Ok(true),
            Err(err) => bail!("could not be read from: {err}"),
        }
    }

    /// Wait for the window manager to write, or to make room for what
    /// waits to be written to it: `false` when neither came by `until`.
    fn wait(&self, until: Instant) -> Result<bool> {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        let wanted = if self.writer.borrow().waiting() > 0 {
            PollFlags::IN | PollFlags::OUT
        } else {
            PollFlags::IN
        };
        let left = Timespec {
            tv_sec: left.as_secs().try_into().unwrap_or(i64::MAX),
            tv_nsec: left.subsec_nanos().into(),
        };
        match poll(
            &mut [PollFd::from_borrowed_fd(self.stream.as_fd(), wanted)],
            Some(&left),
        ) {
            Ok(ready) => Ok(ready > 0),
            Err(rustix::io::Errno::INTR) => Ok(true),
            Err(err) => bail!("could not be waited for: {err}"),
        }
    }

    /// How the window manager's process ended, if it has within `patience`.
    fn exited(&self, patience: Duration) -> Option<std::process::ExitStatus> {
        match &self.peer {
            Peer::Process(child)
            | Peer::River {
                child: Some(child), ..
            } => ended(&mut child.borrow_mut(), patience),
            _ => None,
        }
    }

    /// The socket, for the event loop to wake on what the window manager
    /// writes.
    pub(crate) fn socket(&self) -> std::io::Result<std::os::fd::OwnedFd> {
        self.stream.try_clone().map(std::os::fd::OwnedFd::from)
    }

    /// The window manager's process, its standard input the socket: the
    /// command `chosen` names, as it is written, or the shipped
    /// `solium-lua`, with no arguments.
    #[cfg(not(test))]
    fn open(which: &Which, chosen: &Chosen) -> Result<Self> {
        if chosen.speaks == crate::wm::Speaks::River
            && !which.safe()
            && let Some([program, arguments @ ..]) = chosen.command.as_deref()
        {
            return Self::open_river(program, arguments);
        }
        let (ours, theirs) = UnixStream::pair().context("making the window manager's socket")?;
        // Started as every program the compositor starts is
        // (`launch::command`): with the environment Solium was started
        // with, holding no descriptor of the compositor's but its three,
        // and leading a session of its own. So a signal to the
        // compositor's group (a logout, `timeout`) does not end it before
        // the compositor has asked for its stores one last time: it goes
        // when the compositor says goodbye, or when the socket closes with
        // it.
        let (program, mut command) = match chosen.command.as_deref() {
            Some([program, arguments @ ..]) if !which.safe() => {
                let mut command = crate::launch::command(program);
                command.args(arguments);
                (std::path::PathBuf::from(program), command)
            }
            _ => {
                let program = program().map_err(|why| anyhow!(why))?;
                let command = crate::launch::command(&program);
                (program, command)
            }
        };
        let child = command
            .stdin(std::process::Stdio::from(std::os::fd::OwnedFd::from(
                theirs,
            )))
            .spawn()
            .with_context(|| format!("starting {}", program.display()))?;
        tracing::info!(
            pid = child.id(),
            program = %program.display(),
            "window manager started"
        );
        Self::connected(ours, Peer::Process(RefCell::new(child)))
    }

    /// A window manager written for river: `program`, started as a Wayland
    /// client of the compositor's, and the bridge that speaks for it.
    #[cfg_attr(
        test,
        expect(dead_code, reason = "a test runs its river client on a thread")
    )]
    fn open_river(program: &str, arguments: &[String]) -> Result<Self> {
        let (ours, theirs) = UnixStream::pair().context("making the window manager's socket")?;
        let mut command = crate::launch::command(program);
        command.args(arguments).stdin(std::process::Stdio::null());
        if let Some(socket) = WAYLAND_SOCKET.get() {
            command.env("WAYLAND_DISPLAY", socket);
        }
        let child = command
            .spawn()
            .with_context(|| format!("starting {program}"))?;
        tracing::info!(
            pid = child.id(),
            program,
            "window manager started, speaking river's protocol"
        );
        let bridge =
            crate::river::Bridge::new(theirs, child.id()).context("making the river bridge")?;
        Self::connected(
            ours,
            Peer::River {
                child: Some(RefCell::new(child)),
                bridge: std::rc::Rc::new(RefCell::new(bridge)),
            },
        )
    }

    /// The bridge, when the window manager is one written for river.
    pub(crate) fn river(&self) -> Option<std::rc::Rc<RefCell<crate::river::Bridge>>> {
        match &self.peer {
            Peer::River { bridge, .. } => Some(std::rc::Rc::clone(bridge)),
            _ => None,
        }
    }

    /// The compositor's end of `stream`, with `peer` at the other.
    fn connected(stream: UnixStream, peer: Peer) -> Result<Self> {
        stream
            .set_nonblocking(true)
            .context("never waiting on the window manager's socket")?;
        Ok(Self {
            stream,
            reader: RefCell::new(frame::Reader::default()),
            writer: RefCell::new(frame::Writer::default()),
            room: std::cell::Cell::new(AT_ONCE),
            peer,
            abandoned: std::cell::Cell::new(false),
            heard: std::cell::Cell::new(Instant::now()),
        })
    }

    /// The window manager's process, when it is one.
    pub(crate) fn pid(&self) -> Option<u32> {
        match &self.peer {
            Peer::Process(child) => Some(child.borrow().id()),
            Peer::River { bridge, .. } => Some(bridge.borrow().pid()),
            #[cfg(test)]
            Peer::Thread { .. } => None,
        }
    }

    /// When the window manager last wrote anything: an answer, a question,
    /// or part of either.
    pub(crate) fn heard(&self) -> Instant {
        self.heard.get()
    }

    /// The connection has failed: when this is dropped the window manager
    /// is stopped at once, not said goodbye to and waited for.
    pub(crate) fn abandon(&self) {
        self.abandoned.set(true);
    }

    /// Tell a window manager on a thread that a message is waiting.
    fn wake(&self) {
        #[cfg(test)]
        if let Peer::Thread {
            control: Some(control),
            ..
        } = &self.peer
        {
            let _ = control.send(tests::Control::Wake(tracing::dispatcher::get_default(
                Clone::clone,
            )));
        }
    }
}

impl Drop for Link {
    /// Say goodbye, and wait a moment for the window manager to go: one that
    /// does not is stopped.
    fn drop(&mut self) {
        if matches!(self.peer, Peer::Process(_)) && !self.abandoned.get() {
            let _ = self.send(&Message::Goodbye("the compositor is closing".to_owned()));
        }
        match &mut self.peer {
            Peer::Process(child) => {
                let child = child.get_mut();
                if self.abandoned.get() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                let until = Instant::now() + Duration::from_secs(1);
                while Instant::now() < until {
                    if let Ok(Some(_)) = child.try_wait() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                tracing::warn!(pid = child.id(), "the window manager did not go; stopped");
                let _ = child.kill();
                let _ = child.wait();
            }
            Peer::River { child, bridge } => {
                // River's way to say goodbye, and then the process goes: it
                // has nothing of its own to keep.
                bridge.borrow_mut().finish();
                if let Some(child) = child {
                    let child = child.get_mut();
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
            #[cfg(test)]
            Peer::Thread { control, thread } => {
                // Its loop ends with the last message it will be told of,
                // or, for one that reads the socket itself, with the socket.
                control.take();
                let _ = self.stream.shutdown(std::net::Shutdown::Both);
                if let Some(thread) = thread.take() {
                    let _ = thread.join();
                }
            }
        }
    }
}

/// How long a process whose socket has closed is given to be seen to have
/// ended, so what stopped it can be said. It is on its way out.
const LEAVING: Duration = Duration::from_millis(20);

/// How `child` ended, if it has within `patience`.
fn ended(child: &mut std::process::Child, patience: Duration) -> Option<std::process::ExitStatus> {
    let until = Instant::now() + patience;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The window manager this compositor starts: the `solium-lua` an install
/// put in `<prefix>/libexec`, or the one beside the binary in a build tree.
/// Never one from `PATH`, which may be another install's.
pub(crate) fn program() -> Result<std::path::PathBuf, String> {
    crate::assets::helper("solium-lua").map_err(|why| format!("{why}, so no window manager"))
}

/// The answer to a question nobody here can answer: no window, no store,
/// no styles.
fn unanswered(query: &wire::Query) -> wire::Reply {
    match query {
        wire::Query::WindowAt(_) => wire::Reply::Window(None),
        wire::Query::Store(_) => wire::Reply::Store(None),
        wire::Query::Styles => wire::Reply::Styles(Vec::new()),
        wire::Query::Body(_) => wire::Reply::Body(None),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result};
    use solium_wm_protocol::{self as wire, Message, frame};

    use super::{Link, Peer};
    use crate::wm::{Chosen, Which};
    use solium_wm_protocol::Ask;

    /// **What a river window manager said last is heard**, though it has
    /// gone by the time anyone looks: `exit_session` and then its own exit
    /// ends the session, and does not start it again.
    #[test]
    fn a_river_window_manager_that_goes_is_heard_out() {
        let (ours, theirs) = UnixStream::pair().expect("a socketpair");
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("starting `true`");
        let pid = child.id();
        child.wait().expect("it ends");
        let bridge = crate::river::Bridge::new(theirs, pid).expect("the bridge");
        let bridge = std::rc::Rc::new(std::cell::RefCell::new(bridge));
        let link = Link::connected(
            ours,
            Peer::River {
                child: Some(std::cell::RefCell::new(child)),
                bridge: std::rc::Rc::clone(&bridge),
            },
        )
        .expect("a link");
        bridge.borrow_mut().now(vec![wire::Command::Quit]);
        struct Nobody;
        impl Ask for Nobody {
            fn ask(&self, _: wire::Query) -> Option<wire::Reply> {
                None
            }
        }
        let said = link.next(None, &Nobody).expect("its last word");
        assert_eq!(said, Some(Message::Submit(vec![wire::Command::Quit])));
        assert!(link.next(None, &Nobody).is_err(), "and then it is gone");
    }

    /// Something for the window manager's thread to run with it, and where
    /// its result goes.
    pub(crate) type Job = Box<dyn FnOnce(&mut solium_lua::Wm) -> String + Send>;

    /// What the compositor's side tells the window manager's thread.
    pub(crate) enum Control {
        /// A message is waiting on the socket. What the window manager logs
        /// answering it goes to the log the test is reading then.
        Wake(tracing::Dispatch),
        /// Run this, outside the protocol: a test looking into the Lua.
        Run(Job, tracing::Dispatch, mpsc::Sender<String>),
    }

    impl Link {
        /// The window manager on a thread of its own, over a socket pair:
        /// the Lua one, whatever `wm.toml` names, on the file `which` names
        /// or the one it finds itself.
        pub(super) fn open(which: &Which, _chosen: &Chosen) -> Result<Self> {
            let (ours, theirs) =
                UnixStream::pair().context("making the window manager's socket")?;
            let (control, heard) = mpsc::channel::<Control>();
            let named = match which {
                Which::Lua(config) => Some(config.clone()),
                Which::Chosen | Which::Safe => None,
            };
            let files = move |safe: bool| match named {
                Some(config) => solium_lua::Files {
                    config,
                    shipped: solium_lua::shipped().to_path_buf(),
                    user: solium_paths::user_config_dir(),
                },
                None => solium_lua::Files::find(safe),
            };
            // What it logs as it loads goes to the log the test is reading.
            let log = tracing::dispatcher::get_default(Clone::clone);
            let thread = std::thread::Builder::new()
                .name("window manager".to_owned())
                .spawn(move || {
                    let started = tracing::dispatcher::with_default(&log, || {
                        solium_lua::Wm::start(theirs, files)
                    });
                    let Ok(mut wm) = started else {
                        return;
                    };
                    while let Ok(control) = heard.recv() {
                        match control {
                            Control::Wake(log) => {
                                match tracing::dispatcher::with_default(&log, || wm.step()) {
                                    Ok(true) => {}
                                    Ok(false) => break,
                                    Err(err) => {
                                        tracing::error!("{err:#}");
                                        break;
                                    }
                                }
                            }
                            Control::Run(job, log, back) => {
                                let said = tracing::dispatcher::with_default(&log, || job(&mut wm));
                                let _ = back.send(said);
                            }
                        }
                    }
                })
                .context("starting the window manager's thread")?;
            Self::connected(
                ours,
                Peer::Thread {
                    control: Some(control),
                    thread: Some(thread),
                },
            )
        }

        /// The compositor's end of `stream`, whose other end a test holds
        /// and answers by hand.
        fn over(stream: UnixStream) -> Self {
            Self::connected(
                stream,
                Peer::Thread {
                    control: None,
                    thread: None,
                },
            )
            .expect("a socket")
        }

        /// A window manager written for river, whose Wayland client a test
        /// connects itself: the bridge, as a river window manager's link has
        /// it, for a process that is this one.
        pub(crate) fn river_here(answers: &dyn Ask) -> Result<(Self, wire::HelloAnswer)> {
            let (ours, theirs) =
                UnixStream::pair().context("making the window manager's socket")?;
            let bridge = crate::river::Bridge::new(theirs, std::process::id())
                .context("making the river bridge")?;
            Self::connected(
                ours,
                Peer::River {
                    child: None,
                    bridge: std::rc::Rc::new(std::cell::RefCell::new(bridge)),
                },
            )?
            .greeted(false, Vec::new(), answers, Duration::from_secs(10))
        }

        /// A window manager that is not the Lua one, run by `run` on a
        /// thread of its own with the other end of the socket: it reads and
        /// answers for itself, as a program started for it would, and is
        /// greeted as one is.
        pub(crate) fn played(
            run: impl FnOnce(UnixStream) + Send + 'static,
            answers: &dyn Ask,
        ) -> Result<(Self, wire::HelloAnswer)> {
            let (ours, theirs) =
                UnixStream::pair().context("making the window manager's socket")?;
            let thread = std::thread::Builder::new()
                .name("window manager".to_owned())
                .spawn(move || run(theirs))
                .context("starting the window manager's thread")?;
            Self::connected(
                ours,
                Peer::Thread {
                    control: None,
                    thread: Some(thread),
                },
            )?
            .greeted(false, Vec::new(), answers, Duration::from_secs(10))
        }

        /// End the window manager on its thread, as one that crashed ends:
        /// its end of the socket closes, and it says nothing first.
        pub(crate) fn end_peer(&mut self) {
            if let Peer::Thread { control, thread } = &mut self.peer {
                control.take();
                if let Some(thread) = thread.take() {
                    let _ = thread.join();
                }
            }
        }

        /// Run `job` on the window manager's thread and hand back what it
        /// says, answering the questions it asks on the way from `answers`.
        pub(crate) fn run(&self, job: Job, answers: &dyn Ask) -> String {
            let Peer::Thread {
                control: Some(control),
                ..
            } = &self.peer
            else {
                return "error: no window manager on a thread".to_owned();
            };
            let (back, result) = mpsc::channel();
            let log = tracing::dispatcher::get_default(Clone::clone);
            if control.send(Control::Run(job, log, back)).is_err() {
                return "error: the window manager has gone".to_owned();
            }
            loop {
                match result.try_recv() {
                    Ok(said) => return said,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        return "error: the window manager has gone".to_owned();
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
                match self.next(Some(Instant::now() + Duration::from_millis(1)), answers) {
                    Ok(None) => {}
                    Ok(Some(other)) => {
                        panic!("the window manager sent {other:?} outside a request")
                    }
                    Err(err) => return format!("error: {err:#}"),
                }
            }
        }
    }

    /// A window manager played by hand: the test holds its end of the
    /// socket, and answers what it chooses, when it chooses, so what is in
    /// time and what is late is the test's to say.
    pub(crate) struct Hand {
        stream: UnixStream,
        reader: frame::Reader,
    }

    impl Hand {
        /// The compositor's side of a window manager that answered `hello`
        /// with `commands`, and its other end. It keeps the session's time:
        /// an answer is waited for as long as `wm` says, and no longer. It
        /// listens to every event there is, unless `commands` say what it
        /// listens to.
        pub(crate) fn with(mut commands: Vec<wire::Command>) -> (crate::wm::Scripts, Self) {
            if !commands
                .iter()
                .any(|command| matches!(command, wire::Command::Listen(_)))
            {
                commands.push(wire::Command::Listen(
                    wire::listen::listenable().map(str::to_owned).collect(),
                ));
            }
            let (ours, theirs) = UnixStream::pair().expect("a socket pair");
            theirs
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("a timeout");
            let mut scripts = crate::wm::Scripts::over(
                Link::over(ours),
                wire::HelloAnswer {
                    version: wire::VERSION.to_owned(),
                    commands,
                    source: Some("/played/by/hand.lua".to_owned()),
                },
                std::rc::Rc::default(),
                Which::Chosen,
            );
            scripts.patient = false;
            (
                scripts,
                Self {
                    stream: theirs,
                    reader: frame::Reader::default(),
                },
            )
        }

        /// The next thing the compositor sent.
        pub(crate) fn read(&mut self) -> Message {
            self.reader
                .read_blocking(&mut &self.stream)
                .expect("a message from the compositor")
        }

        /// The serial of the next batch the compositor sent.
        pub(crate) fn batch(&mut self) -> u64 {
            match self.read() {
                Message::Batch(batch) => batch.serial,
                other => panic!("not a batch: {other:?}"),
            }
        }

        pub(crate) fn write(&mut self, message: &Message) {
            frame::write(&mut &self.stream, message).expect("written to the compositor");
        }

        /// Answer batch `serial` with `commands`.
        pub(crate) fn answer(&mut self, serial: u64, handled: bool, commands: Vec<wire::Command>) {
            self.write(&Message::Answer(wire::Answer {
                serial,
                handled,
                commands,
                motion: None,
                decision: None,
            }));
        }
    }
}
