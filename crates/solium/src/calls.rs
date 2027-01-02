//! `solium msg`: a program outside the session calls into the window manager
//! by name, and is handed what it answers (#476).
//!
//! The compositor's half is a socket and nothing else: it knows no name there
//! is. Each connection is one request, a line of JSON, and one reply:
//!
//! ```text
//! {"call":"name","args":["a","b"]}    {"ok":true,"value":...}
//! {"list":true}                       {"ok":false,"error":"why"}
//! ```
//!
//! The request goes to the window manager as the `called` event, and its
//! `answer-call` is the reply, whenever it comes. Nothing waits on either
//! side of the loop: a window manager that is slow to answer holds the
//! program that asked and no frame.
//!
//! **Who may ask.** The socket is `solium-<WAYLAND_DISPLAY>.sock` in
//! `XDG_RUNTIME_DIR`, which only its user can enter, readable and writable
//! by its owner alone, and a peer with another uid is hung up on. So it is
//! open to the programs that could edit the configuration anyway, and not to
//! a sandboxed application, which is handed the Wayland socket and not this.

use std::{
    collections::BTreeMap,
    io::{Read as _, Write as _},
    os::unix::{
        fs::PermissionsExt as _,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
};

use smithay::reexports::{
    calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic},
    rustix,
};

use crate::{json::Json, state::Solium};

/// The longest request read and the longest reply sent, in bytes: part of
/// the format, so a reply always fits the socket's own buffer and is written
/// whole without waiting for the program to read it.
/// `tests::a_request_with_no_end_is_hung_up_on`.
const LONGEST: usize = 64 * 1024;

/// The programs waiting for an answer.
#[derive(Debug, Default)]
pub(crate) struct Calls {
    waiting: BTreeMap<u64, UnixStream>,
    last: u64,
    /// The socket, removed when the session ends.
    path: Option<PathBuf>,
}

impl Drop for Calls {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// What a program asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    /// The names there are.
    List,
    /// To call one of them.
    Call { name: String, args: Vec<String> },
}

impl Request {
    /// The line that asks for it, without its newline.
    pub(crate) fn render(&self) -> String {
        let mut fields = BTreeMap::new();
        match self {
            Self::List => {
                fields.insert("list".to_owned(), Json::Bool(true));
            }
            Self::Call { name, args } => {
                fields.insert("call".to_owned(), Json::Text(name.clone()));
                fields.insert(
                    "args".to_owned(),
                    Json::List(args.iter().cloned().map(Json::Text).collect()),
                );
            }
        }
        Json::Object(fields).render()
    }

    /// A line read, or what is wrong with it.
    /// `tests::a_malformed_request_says_what_is_wrong`.
    fn read(line: &str) -> Result<Self, String> {
        let asked = Json::parse(line).ok_or("the request is not JSON")?;
        if asked.get("list") == Some(&Json::Bool(true)) {
            return Ok(Self::List);
        }
        let name = asked
            .get("call")
            .and_then(Json::as_str)
            .ok_or("the request names nothing to call")?
            .to_owned();
        let args = match asked.get("args") {
            None => Vec::new(),
            Some(Json::List(args)) => args
                .iter()
                .map(|arg| arg.as_str().map(str::to_owned))
                .collect::<Option<_>>()
                .ok_or("an argument is not a string")?,
            Some(_) => return Err("`args` is not a list".to_owned()),
        };
        Ok(Self::Call { name, args })
    }
}

/// A reply's line, without its newline.
fn reply(outcome: Result<Option<&str>, &str>) -> String {
    let mut fields = BTreeMap::new();
    match outcome {
        Ok(value) => {
            fields.insert("ok".to_owned(), Json::Bool(true));
            fields.insert(
                "value".to_owned(),
                value.and_then(Json::parse).unwrap_or(Json::Null),
            );
        }
        Err(why) => {
            fields.insert("ok".to_owned(), Json::Bool(false));
            fields.insert("error".to_owned(), Json::Text(why.to_owned()));
        }
    }
    Json::Object(fields).render()
}

/// Write `outcome` to the program on `stream`. One that has gone is not
/// waited for and not an error.
fn tell(stream: &mut UnixStream, outcome: Result<Option<&str>, &str>) {
    let mut line = reply(outcome);
    if line.len() >= LONGEST {
        line = reply(Err("the answer is too long to send"));
    }
    line.push('\n');
    if let Err(err) = stream.write_all(line.as_bytes()) {
        tracing::debug!(%err, "a program that called did not wait for its answer");
    }
}

impl Calls {
    /// The answer to call `id`, handed to the program that made it. One
    /// answered already, or never made, is nobody's.
    pub(crate) fn answer(&mut self, id: u64, outcome: Result<Option<&str>, &str>) {
        match self.waiting.remove(&id) {
            Some(mut stream) => tell(&mut stream, outcome),
            None => tracing::debug!(id, "an answer to a call nobody is waiting on"),
        }
    }

    /// A call as if a program had made it.
    #[cfg(test)]
    pub(crate) fn wait_for_test(&mut self, id: u64, stream: UnixStream) {
        self.waiting.insert(id, stream);
    }

    /// Nobody is left to answer what was asked: the window manager it was
    /// asked of has gone, or has loaded again.
    /// `state::tests::calls::a_call_the_window_manager_never_answers_ends_with_it`.
    pub(crate) fn refuse_all(&mut self, why: &str) {
        for (_, mut stream) in std::mem::take(&mut self.waiting) {
            tell(&mut stream, Err(why));
        }
    }
}

/// Where the socket of the session on `display` is, or why there is none.
pub(crate) fn socket_path(display: &str) -> Result<PathBuf, String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .ok_or("XDG_RUNTIME_DIR is not set")?;
    Ok(path_in(Path::new(&runtime), display))
}

/// [`socket_path`] under `runtime`. `WAYLAND_DISPLAY` may be a path, whose
/// last part is the display's name.
fn path_in(runtime: &Path, display: &str) -> PathBuf {
    let name = Path::new(display)
        .file_name()
        .map_or_else(|| display.to_owned(), |name| name.to_string_lossy().into());
    runtime.join(format!("solium-{name}.sock"))
}

/// Listen on the session's socket. A session with none goes on without it:
/// only `solium msg` is lost.
pub(crate) fn listen<S: 'static>(
    handle: &LoopHandle<'static, S>,
    state: &mut S,
    solium: fn(&mut S) -> &mut Solium,
) {
    let listening = socket_path(&solium(state).socket_name)
        .map_err(anyhow::Error::msg)
        .and_then(|path| listen_at(&path, handle, state, solium).map(|()| path));
    match listening {
        Ok(path) => tracing::debug!(path = %path.display(), "listening for solium msg"),
        Err(err) => tracing::warn!(%err, "no socket for `solium msg`"),
    }
}

pub(crate) fn listen_at<S: 'static>(
    path: &Path,
    handle: &LoopHandle<'static, S>,
    state: &mut S,
    solium: fn(&mut S) -> &mut Solium,
) -> anyhow::Result<()> {
    // The Wayland socket of this name is this session's, and held by a lock,
    // so one already here is a session's that did not end well.
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    let listener = UnixListener::bind(path)?;
    solium(state).calls.path = Some(path.to_owned());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let nested = handle.downgrade();
    handle
        .insert_source(
            Generic::new(listener, Interest::READ, Mode::Level),
            move |_, listener, _| {
                while let Ok((stream, _)) = listener.accept() {
                    let Some(nested) = nested.upgrade() else {
                        return Ok(PostAction::Remove);
                    };
                    if let Err(err) = hear(&nested, stream, solium) {
                        tracing::warn!(%err, "a program that called was hung up on");
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|err| anyhow::anyhow!("watching the socket: {err}"))?;
    Ok(())
}

/// Read one program's request, as it arrives.
fn hear<S: 'static>(
    handle: &LoopHandle<'static, S>,
    stream: UnixStream,
    solium: fn(&mut S) -> &mut Solium,
) -> anyhow::Result<()> {
    let peer = rustix::net::sockopt::socket_peercred(&stream)?;
    anyhow::ensure!(
        peer.uid == rustix::process::geteuid(),
        "it belongs to another user"
    );
    stream.set_nonblocking(true)?;
    let mut heard = Vec::new();
    handle
        .insert_source(
            Generic::new(stream, Interest::READ, Mode::Level),
            move |_, stream, state| {
                let mut chunk = [0_u8; 4096];
                loop {
                    match (&**stream).read(&mut chunk) {
                        // Hung up before it had asked anything.
                        Ok(0) => return Ok(PostAction::Remove),
                        Ok(read) => heard.extend_from_slice(chunk.get(..read).unwrap_or_default()),
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => return Ok(PostAction::Remove),
                    }
                    if heard.len() > LONGEST {
                        break;
                    }
                }
                let end = heard.iter().position(|byte| *byte == b'\n');
                if end.is_none() && heard.len() <= LONGEST {
                    return Ok(PostAction::Continue);
                }
                // The source owns its stream until it is removed, below.
                let Ok(mut stream) = stream.try_clone() else {
                    return Ok(PostAction::Remove);
                };
                let line = end.and_then(|end| heard.get(..end)).unwrap_or_default();
                let request = match end {
                    Some(_) => Request::read(&String::from_utf8_lossy(line)),
                    None => Err("the request is too long".to_owned()),
                };
                match request {
                    Ok(request) => solium(state).called(request, stream),
                    Err(why) => tell(&mut stream, Err(&why)),
                }
                Ok(PostAction::Remove)
            },
        )
        .map_err(|err| anyhow::anyhow!("watching a program's request: {err}"))?;
    Ok(())
}

impl Solium {
    /// A program asked `request`, and is answered on `stream`.
    pub(crate) fn called(&mut self, request: Request, mut stream: UnixStream) {
        let listens = self
            .scripts
            .as_ref()
            .is_some_and(|scripts| !scripts.down() && scripts.listens_to("called"));
        if !listens {
            match request {
                Request::List => tell(&mut stream, Ok(Some("[]"))),
                Request::Call { .. } => tell(
                    &mut stream,
                    Err("nothing in the configuration answers `solium msg`"),
                ),
            }
            return;
        }
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        self.calls.last += 1;
        let id = self.calls.last;
        self.calls.waiting.insert(id, stream);
        let (name, args) = match request {
            Request::List => (None, Vec::new()),
            Request::Call { name, args } => (Some(name), args),
        };
        let outcome = scripts.called(id, name, args, snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }
}

/// `solium msg`, from a terminal or a script: ask the session in
/// `WAYLAND_DISPLAY`, print what it answers, and exit with 1 when it refuses.
/// `tests/cli.rs`'s `msg_with_no_session_says_so_and_fails`.
pub(crate) fn run(request: &Request) -> std::process::ExitCode {
    match ask(request) {
        Ok(value) => {
            let text = match (request, value) {
                (_, Json::Null) => return std::process::ExitCode::SUCCESS,
                (_, Json::Text(text)) => text,
                // One name a line.
                (Request::List, Json::List(names)) => {
                    let names: Vec<&str> = names.iter().filter_map(Json::as_str).collect();
                    if names.is_empty() {
                        return std::process::ExitCode::SUCCESS;
                    }
                    names.join("\n")
                }
                (_, value) => value.render(),
            };
            println!("{text}");
            std::process::ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("solium msg: {why}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn ask(request: &Request) -> Result<Json, String> {
    let display = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|display| !display.is_empty())
        .ok_or("WAYLAND_DISPLAY is not set, so there is no session to ask")?;
    let path = socket_path(&display)?;
    let stream = UnixStream::connect(&path)
        .map_err(|err| format!("no Solium session answers at {}: {err}", path.display()))?;
    exchange(stream, request)
}

/// Ask `request` on `stream` and wait for the reply, however long the window
/// manager takes: `timeout` bounds it for a script that will not wait.
fn exchange(mut stream: UnixStream, request: &Request) -> Result<Json, String> {
    let mut line = request.render();
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|err| format!("asking: {err}"))?;
    let mut heard = String::new();
    stream
        .read_to_string(&mut heard)
        .map_err(|err| format!("waiting for the answer: {err}"))?;
    let reply = Json::parse(heard.trim_end()).ok_or("the session hung up without an answer")?;
    if reply.get("ok") == Some(&Json::Bool(true)) {
        Ok(reply.get("value").cloned().unwrap_or(Json::Null))
    } else {
        Err(reply
            .get("error")
            .and_then(Json::as_str)
            .unwrap_or("refused, and it does not say why")
            .to_owned())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_request_reads_back_as_itself() {
        for request in [
            Request::List,
            Request::Call {
                name: "monitor.add".to_owned(),
                args: vec!["a \"quoted\" one".to_owned(), String::new()],
            },
        ] {
            assert_eq!(Request::read(&request.render()), Ok(request));
        }
    }

    #[test]
    fn a_malformed_request_says_what_is_wrong() {
        for (line, why) in [
            ("monitor.add", "not JSON"),
            ("{}", "names nothing"),
            (r#"{"call":"x","args":"y"}"#, "not a list"),
            (r#"{"call":"x","args":[1]}"#, "not a string"),
        ] {
            let refused = Request::read(line).expect_err(line);
            assert!(refused.contains(why), "{line}: {refused}");
        }
    }

    #[test]
    fn the_socket_is_named_for_the_display_whether_it_is_a_name_or_a_path() {
        let runtime = Path::new("/run/user/7");
        let wanted = Path::new("/run/user/7/solium-wayland-3.sock");
        assert_eq!(path_in(runtime, "wayland-3"), wanted);
        assert_eq!(path_in(runtime, "/run/user/7/wayland-3"), wanted);
    }

    /// A session's socket at `path`, with `state` behind it, served while
    /// `asked` runs on a thread of its own.
    pub(crate) fn served<T: Send + 'static>(
        state: &mut Solium,
        path: &Path,
        asked: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let mut events = smithay::reexports::calloop::EventLoop::<Solium>::try_new().expect("loop");
        listen_at(path, &events.handle(), state, |state| state).expect("listening");
        let asking = std::thread::spawn(asked);
        while !asking.is_finished() {
            events
                .dispatch(Some(std::time::Duration::from_millis(5)), state)
                .expect("dispatch");
        }
        asking.join().expect("the program that asked")
    }

    /// Ask the session at `path`.
    pub(crate) fn asked(path: &Path, request: &Request) -> Result<Json, String> {
        exchange(UnixStream::connect(path).expect("connects"), request)
    }

    #[test]
    fn a_request_with_no_end_is_hung_up_on() {
        let dir = std::env::temp_dir().join(format!("solium-calls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let path = dir.join("solium.sock");
        let display =
            smithay::reexports::wayland_server::Display::<Solium>::new().expect("display");
        let mut state = Solium::new(display.handle());
        let at = path.clone();
        let heard = served(&mut state, &path, move || {
            let mut stream = UnixStream::connect(at).expect("connects");
            let _ = stream.write_all(&vec![b'x'; LONGEST + 1]);
            let mut heard = String::new();
            let _ = stream.read_to_string(&mut heard);
            heard
        });
        assert!(heard.contains("too long"), "{heard:?}");
        drop(state);
        assert!(!path.exists(), "the socket outlived its session");
    }
}
