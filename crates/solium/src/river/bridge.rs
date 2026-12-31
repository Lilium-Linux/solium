//! A window manager written for river, as the compositor's window manager.
//!
//! The compositor speaks to one window manager, over the protocol in
//! `crates/wm-protocol`, and this is one: the far end of that socket, inside
//! the compositor. What the compositor tells it (the desktop's windows and
//! monitors, a key, a window opening) it tells the river window manager as
//! river's objects and events, and what that one asks for in its manage and
//! render sequences it sends back as ordinary commands (`place`, `focus`,
//! `close`), with a `submit`. So everything above the socket (who waits for
//! what, a window manager that stops and is started again, the problems
//! overlay) is the same for both protocols.
//!
//! It answers every batch at once, from what it knows: a window that opens
//! is hidden until the river window manager has placed it, which is what
//! river promises ("the window will not be displayed until the first
//! dimensions event is received and the render sequence is finished"); a
//! key is the window manager's when one of its bindings is that key. River's
//! loop then runs at the window manager's own pace, and the compositor never
//! waits for it.
//!
//! Where river and Solium differ:
//!
//! - River waits for each window to take its new size between the manage
//!   and the render sequence. Solium does not wait: a tiled window is drawn
//!   in its rectangle at once and its application catches up. So the
//!   dimensions a render sequence reports are the ones proposed, and the
//!   size an application takes in their place (`sized`) is told in another
//!   render sequence.
//! - A dialog stays over the window it belongs to and a focused fullscreen
//!   window over everything, whatever order the nodes are put in.
//! - Frames are the compositor's QML, so the bridge asks for none
//!   (`decoration` `none`) and a window's rectangle is its content, as
//!   river's is. Borders are drawn; decoration surfaces, shell surfaces and
//!   clip boxes are taken and not drawn.
//! - No output or seat is told by its name in the registry (`wl_output`,
//!   `wl_seat`). libwayland has it, and `wayland-backend` 0.3.17 asks for it
//!   under a lock that libwayland's own answer takes again (its global
//!   filter): the call never returns, and the compositor with it.
//! - What a window is told it is (`inform_fullscreen`, `set_tiled` and the
//!   rest) is the compositor's to say, from where the window is.

use std::collections::{BTreeMap, HashSet};
use std::os::unix::net::UnixStream;
use std::time::Instant;

use smithay::reexports::wayland_server::{Client, DisplayHandle, Resource, backend::ClientId};
use solium_wm_protocol::{self as wire, Message, frame};

use super::binding::{self, Binding, BindingOf};
use super::protocol::layer_shell::river_layer_shell_output_v1::RiverLayerShellOutputV1;
use super::protocol::window_management::{
    river_node_v1::RiverNodeV1,
    river_output_v1::RiverOutputV1,
    river_seat_v1::RiverSeatV1,
    river_window_manager_v1::{Error, RiverWindowManagerV1},
    river_window_v1::{self, Edges, RiverWindowV1},
};
use super::window::{
    Full, RiverWindow, drawn, hidden, managed_differs, out_of_fullscreen, place, rect, rounded,
};

/// The events the bridge listens to, beyond the ones every window manager
/// hears.
const LISTENS: &[&str] = &[
    "opened",
    "closed",
    "renamed",
    "sized",
    "focused",
    "fullscreen",
    "maximize",
    "monitors-changed",
    "lock-changed",
    "key-released",
    "requested",
    "pointer-over",
];

/// The user data of a window's river objects: its id on the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowId(pub(crate) u64);

/// The user data of an output's river object: its monitor's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutputName(pub(crate) String);

/// Which part of river's loop it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sequence {
    /// Neither: the next change starts one.
    Idle,
    /// Between `manage_start` and `manage_finish`.
    Manage,
    /// Between `render_start` and `render_finish`.
    Render,
}

/// Where a node is put among the others.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Put {
    Top,
    Bottom,
    Above(u64),
    Below(u64),
}

/// An output as the river window manager knows it.
#[derive(Debug)]
struct RiverOutput {
    resource: RiverOutputV1,
    told: Option<(i32, i32, i32, i32)>,
    /// What it asked to hear of the bars on: `river_layer_shell_v1`.
    layer: Option<RiverLayerShellOutputV1>,
    left_told: Option<(i32, i32, i32, i32)>,
}

/// The pointer operation the river window manager started.
#[derive(Debug, Default)]
struct Operation {
    /// How far the pointer went in all, and as it was last told.
    by: (i32, i32),
    told: (i32, i32),
    /// The buttons are up, or the pointer was taken away; and it was told.
    released: bool,
    release_told: bool,
}

/// The river window manager, once it has bound the global.
#[derive(Debug)]
struct Bound {
    handle: DisplayHandle,
    client: Client,
    manager: RiverWindowManagerV1,
    seat: Option<RiverSeatV1>,
    windows: BTreeMap<u64, RiverWindow>,
    outputs: BTreeMap<String, RiverOutput>,
    /// The windows' nodes, the lowest first, and as the compositor was last
    /// asked to stack them.
    order: Vec<u64>,
    stacked: Vec<u64>,
    /// What it was last told: that the session is locked, where the pointer
    /// is and which window it is over.
    locked: bool,
    pointer: Option<(i32, i32)>,
    entered: Option<u64>,
}

/// The bridge: the window manager's end of the compositor's socket, and the
/// river window manager's objects.
#[derive(Debug)]
pub(crate) struct Bridge {
    socket: UnixStream,
    reader: frame::Reader,
    writer: frame::Writer,
    /// The river window manager's process: only it, or a process it
    /// started, may bind the global.
    pid: u32,
    /// The desktop as the compositor last told it.
    rows: BTreeMap<u64, wire::Window>,
    /// Windows whose life is over and whose rows may still come while they
    /// fade: to the river window manager they are gone.
    ended: HashSet<u64>,
    /// Top to bottom.
    stacking: Vec<u64>,
    monitors: Vec<wire::Monitor>,
    locked: bool,
    pointer: Option<(i32, i32)>,
    over: Option<u64>,
    bound: Option<Bound>,
    sequence: Sequence,
    /// When the river window manager was last asked for something it has
    /// not finished.
    since: Option<Instant>,
    manage_wanted: bool,
    render_wanted: bool,
    /// The windows a click or a touch reached since the last manage
    /// sequence, which it is told as interactions.
    interactions: Vec<u64>,
    /// What applications asked of their windows since then.
    requests: Vec<wire::ClientRequest>,
    /// What the river window manager asked of the windows in this manage
    /// sequence, applied at `manage_finish`.
    managing: Vec<wire::Command>,
    operation: Option<Operation>,
    bindings: Vec<Binding>,
    /// The combinations last declared to the compositor.
    declared: Vec<String>,
}

impl Bridge {
    /// The bridge on `socket`, for the river window manager that is process
    /// `pid`.
    pub(crate) fn new(socket: UnixStream, pid: u32) -> std::io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            reader: frame::Reader::default(),
            writer: frame::Writer::default(),
            pid,
            rows: BTreeMap::new(),
            ended: HashSet::new(),
            stacking: Vec::new(),
            monitors: Vec::new(),
            locked: false,
            pointer: None,
            over: None,
            bound: None,
            sequence: Sequence::Idle,
            since: None,
            manage_wanted: false,
            render_wanted: false,
            interactions: Vec::new(),
            requests: Vec::new(),
            managing: Vec::new(),
            operation: None,
            bindings: Vec::new(),
            declared: Vec::new(),
        })
    }

    /// The river window manager's process.
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether a river window manager has bound the global.
    pub(crate) fn is_bound(&self) -> bool {
        self.bound.is_some()
    }

    /// Whether `client` is the river window manager. Any client can bind
    /// river's globals, and none but this one is to end the session, bind a
    /// key or end the sequence it is in.
    /// `state::tests::real_client::river::only_the_window_manager_is_listened_to`.
    pub(crate) fn serves(&self, client: &ClientId) -> bool {
        self.bound
            .as_ref()
            .is_some_and(|bound| bound.client.id() == *client)
    }

    /// Whether `manager` is the object it was bound with: a client may bind
    /// the global again, and is told that one is unavailable.
    pub(crate) fn is_manager(&self, manager: &RiverWindowManagerV1) -> bool {
        self.bound
            .as_ref()
            .is_some_and(|bound| bound.manager == *manager)
    }

    /// Since when the river window manager has not finished the sequence it
    /// is in. The bridge answers the compositor in its stead, so this is
    /// all there is to see of one that hangs.
    pub(crate) fn waiting_since(&self) -> Option<Instant> {
        self.since
    }

    /// It is taken to have stopped: the reason, before it is disconnected.
    pub(crate) fn unresponsive(&mut self) {
        if let Some(bound) = &self.bound {
            bound.manager.post_error(
                Error::Unresponsive,
                "it did not finish the sequence it was in",
            );
        }
    }

    /// Read and answer everything the compositor has written, and write
    /// what its socket had no room for: called as soon as it writes, so an
    /// answer is there before it looks, and as it reads.
    pub(crate) fn pump(&mut self) {
        self.flush();
        let messages = match self.reader.read_ready(&mut &self.socket) {
            Ok(messages) => messages,
            Err(err) => {
                tracing::warn!(%err, "the river bridge cannot read the compositor");
                return;
            }
        };
        for message in messages {
            self.hear(message);
        }
    }

    fn flush(&mut self) {
        if let Err(err) = self.writer.flush(&mut &self.socket) {
            tracing::warn!(%err, "the river bridge cannot write to the compositor");
        }
    }

    fn say(&mut self, message: &Message) {
        self.writer.push(message);
        self.flush();
    }

    /// Commands of the river window manager's, asked for by no batch.
    fn submit(&mut self, commands: Vec<wire::Command>) {
        if !commands.is_empty() {
            tracing::debug!(?commands, "the river window manager asks");
            self.say(&Message::Submit(commands));
        }
    }

    fn hear(&mut self, message: Message) {
        match message {
            Message::Hello(_) => {
                let commands = self.setup();
                self.say(&Message::HelloAnswer(wire::HelloAnswer {
                    version: wire::VERSION.to_owned(),
                    commands,
                    source: None,
                }));
            }
            Message::Batch(batch) => {
                let answer = self.batch(batch);
                self.say(&Message::Answer(answer));
            }
            Message::Reload => {
                let commands = self.setup();
                self.say(&Message::Reloaded(wire::Reloaded::Loaded(wire::Answer {
                    commands,
                    ..wire::Answer::default()
                })));
                self.let_go();
                self.advance();
            }
            Message::Goodbye(_) | Message::Reply(_) => {}
            other => tracing::debug!(case = other.case(), "the river bridge passes over"),
        }
    }

    /// The compositor starts afresh at a reload, and the river window
    /// manager knows nothing of one: what was held is over, which nobody
    /// else will tell it.
    fn let_go(&mut self) {
        for binding in &mut self.bindings {
            self.manage_wanted |= binding.release();
        }
        if let Some(operation) = &mut self.operation {
            operation.released = true;
            self.manage_wanted = true;
        }
    }

    /// What the bridge asks for before the first frame, and again at a
    /// reload: the events it listens to, frames that are only the window,
    /// the river window manager's bindings, and the order and borders it
    /// gave the windows, which a reload forgets.
    fn setup(&self) -> Vec<wire::Command> {
        let mut commands = vec![
            wire::Command::Listen(LISTENS.iter().map(|event| (*event).to_owned()).collect()),
            wire::Command::Decoration(Some("none".to_owned())),
            wire::Command::Declare(self.declarations()),
        ];
        if let Some(bound) = &self.bound {
            if !bound.stacked.is_empty() {
                commands.push(wire::Command::Stack(bound.stacked.clone()));
            }
            commands.extend(
                bound
                    .windows
                    .values()
                    .filter(|window| !window.closed && window.bordered.width != NO_BORDER)
                    .map(|window| wire::Command::Border(window.bordered.clone())),
            );
        }
        commands
    }

    fn declarations(&self) -> wire::Declarations {
        wire::Declarations {
            bindings: self
                .declared
                .iter()
                .map(|combo| wire::Binding {
                    combo: combo.clone(),
                    ..wire::Binding::default()
                })
                .collect(),
            ..wire::Declarations::default()
        }
    }

    /// One batch: what changed, then what happened, answered.
    fn batch(&mut self, batch: wire::Batch) -> wire::Answer {
        let mut answer = wire::Answer {
            serial: batch.serial,
            ..wire::Answer::default()
        };
        for change in batch.changes {
            self.changed(change);
        }
        for event in batch.events {
            self.happened(event, &mut answer);
        }
        self.advance();
        answer
    }

    fn changed(&mut self, change: wire::Change) {
        use wire::Change;
        match change {
            Change::Window(row) if self.ended.contains(&row.id) => {}
            Change::Window(row) => {
                let id = row.id;
                let changed = self
                    .rows
                    .get(&id)
                    .is_none_or(|before| managed_differs(before, &row));
                self.manage_wanted |= changed;
                self.rows.insert(id, row);
                self.render_wanted |= self.dimensions_due(id);
            }
            Change::WindowGone(id) => {
                self.ended.remove(&id);
                self.manage_wanted |= self.rows.remove(&id).is_some();
            }
            Change::Stacking(order) => self.stacking = order,
            Change::Monitors(monitors) => {
                self.monitors = monitors;
                self.manage_wanted = true;
            }
            Change::Locked(locked) => {
                self.manage_wanted |= self.locked != locked;
                self.locked = locked;
            }
            // Told in the next sequence there is, and never the reason for
            // one, as river has it.
            Change::Cursor(at) => self.pointer_at(at.x, at.y),
            Change::PointerWindow(over) => self.over = over,
            _ => {}
        }
    }

    fn happened(&mut self, event: wire::Event, answer: &mut wire::Answer) {
        use wire::Event;
        match event {
            // Not drawn until the river window manager has placed it. It
            // may have already: a window's row comes before its opening
            // when its application names it before drawing (foot does),
            // and the river window manager places it then. Its first
            // frame put it where the compositor puts a window nobody
            // placed, so the answer places it again; the river window
            // manager, which changed nothing, would not.
            Event::Opened(id) if self.bound.is_some() => {
                answer.handled = true;
                let window = self.window(id);
                if let Some(placed) = window.and_then(|window| window.placed) {
                    answer.commands.push(place(id, placed));
                }
                if !window.is_some_and(|window| window.revealed) {
                    answer.commands.push(hidden(id));
                }
            }
            Event::Key(combo) => answer.handled |= self.pressed(&combo),
            Event::KeyReleased(combo) => {
                for binding in &mut self.bindings {
                    if binding.combo.as_ref() == Some(&combo) {
                        self.manage_wanted |= binding.release();
                    }
                }
            }
            Event::Focused(moved)
                if matches!(
                    moved.cause,
                    wire::FocusCause::Click | wire::FocusCause::Touch
                ) =>
            {
                self.interactions.push(moved.id);
                self.manage_wanted = true;
            }
            Event::Sized(size) => {
                let took = (size.size.w, size.size.h);
                if let Some(row) = self.rows.get(&size.id)
                    && let Some(window) = self
                        .bound
                        .as_mut()
                        .and_then(|bound| bound.windows.get_mut(&size.id))
                    && (window.tiled() || window.covers(row))
                {
                    window.took = Some(took);
                }
                self.render_wanted |= self.dimensions_due(size.id);
            }
            Event::Fullscreen(change) | Event::Maximize(change) => self.recovered(&change),
            // Its life is over, though its row may stay while it fades: the
            // river window manager is told it closed.
            Event::Closed(id) => {
                if self.rows.remove(&id).is_some() {
                    self.ended.insert(id);
                    self.manage_wanted = true;
                }
            }
            // The window manager's to do or to leave, all of them: river
            // does nothing of its own accord with what an application asks.
            Event::Requested(asked) if self.bound.is_some() => {
                answer.handled = true;
                self.requests.push(asked);
                self.manage_wanted = true;
            }
            Event::PointerOver(over) => {
                self.over = over;
                self.manage_wanted = true;
            }
            Event::Operation(told) => {
                if let Some(operation) = &mut self.operation {
                    operation.by = (rounded(told.dx), rounded(told.dy));
                    operation.released |= told.phase != wire::OperationPhase::Moved;
                    // River counts whole pixels: less than one is nothing
                    // to tell, and a sequence with nothing in it is work
                    // for nothing, a thousand times a second.
                    self.manage_wanted |= operation.told != operation.by
                        || (operation.released && !operation.release_told);
                }
            }
            _ => {}
        }
    }

    /// Whether the river window manager is to be told the size of a window,
    /// and there is one to tell: once it has drawn, or drawn another size
    /// of its own choosing.
    fn dimensions_due(&self, id: u64) -> bool {
        let (Some(row), Some(window)) = (self.rows.get(&id), self.window(id)) else {
            return false;
        };
        let size = window.size(row, &self.monitors);
        window.decided() && size.is_some() && (window.owed || size != window.told)
    }

    /// A window went into fullscreen or maximised or out of it. Where it
    /// was placed meanwhile was only kept, so it is placed again; and when
    /// this is not what the river window manager asked for last, its row
    /// says what it is from here.
    fn recovered(&mut self, change: &wire::WindowChange) {
        if let Some(window) = self.window_mut(change.id) {
            let asked = matches!(window.full, Full::On(_));
            if window.full != Full::Unsaid && asked != change.entering {
                window.full = Full::Unsaid;
            }
            window.placed = None;
            window.took = None;
            self.render_wanted = true;
        }
    }

    /// Where the pointer is.
    pub(crate) fn pointer_at(&mut self, x: f64, y: f64) {
        self.pointer = Some((rounded(x.floor()), rounded(y.floor())));
    }

    /// A key or button the compositor matched to a binding: each enabled
    /// river binding of that combination is pressed, and a manage sequence
    /// follows, which is where a river window manager acts on it. Whether
    /// one was.
    fn pressed(&mut self, combo: &str) -> bool {
        if self.bound.is_none() {
            return false;
        }
        // Another key down ends the repeating of what one held is doing.
        for held in self.bindings.iter().filter(|binding| binding.down) {
            if let BindingOf::Key(key) = &held.of
                && held.combo.as_deref() != Some(combo)
                && key.version() >= 2
            {
                key.stop_repeat();
            }
        }
        let mut any = false;
        for binding in &mut self.bindings {
            if binding.enabled && binding.combo.as_deref() == Some(combo) {
                binding.press();
                any = true;
            }
        }
        self.manage_wanted |= any;
        any
    }

    /// The river window manager bound the global: tell it everything there
    /// is, and start its first manage sequence.
    pub(crate) fn bind(
        &mut self,
        handle: DisplayHandle,
        client: Client,
        manager: RiverWindowManagerV1,
    ) {
        self.bound = Some(Bound {
            handle,
            client,
            manager,
            seat: None,
            windows: BTreeMap::new(),
            outputs: BTreeMap::new(),
            order: Vec::new(),
            stacked: Vec::new(),
            locked: false,
            pointer: None,
            entered: None,
        });
        self.rest();
        self.manage_wanted = true;
        self.advance();
        // What was on the desktop before it came is drawn: one the river
        // window manager before it had hidden too, which this one knows
        // nothing of.
        let there: Vec<u64> = self.rows.keys().copied().collect();
        self.submit(there.iter().copied().map(drawn).collect());
        if let Some(bound) = &mut self.bound {
            for window in bound.windows.values_mut() {
                window.revealed = true;
            }
        }
    }

    /// No sequence is running, and nothing is left of the last.
    fn rest(&mut self) {
        self.sequence = Sequence::Idle;
        self.since = None;
        self.managing.clear();
        self.interactions.clear();
        self.requests.clear();
        self.operation = None;
    }

    /// The compositor is done with this window manager: it is told it is
    /// finished.
    pub(crate) fn finish(&mut self) {
        if let Some(bound) = self.bound.take() {
            bound.manager.finished();
        }
    }

    /// The river window manager went, or asked to stop being told: the
    /// desktop is left as the compositor would have it, with every window
    /// drawn and no key kept from them.
    pub(crate) fn unbind(&mut self) {
        let Some(bound) = self.bound.take() else {
            return;
        };
        let mut commands = Vec::new();
        if self.operation.is_some() {
            commands.push(wire::Command::OperationEnd);
        }
        if !bound.stacked.is_empty() {
            commands.push(wire::Command::Stack(Vec::new()));
        }
        for (id, window) in bound.windows.iter().filter(|(_, window)| !window.closed) {
            if !window.revealed {
                commands.push(drawn(*id));
            }
            if window.bordered.width != NO_BORDER {
                commands.push(wire::Command::Border(wire::Border {
                    id: *id,
                    ..wire::Border::default()
                }));
            }
        }
        self.rest();
        self.bindings.clear();
        if !std::mem::take(&mut self.declared).is_empty() {
            commands.push(wire::Command::Declare(self.declarations()));
        }
        self.submit(commands);
    }

    /// Start whatever sequence is wanted, if none is running.
    fn advance(&mut self) {
        if self.bound.is_none() || self.sequence != Sequence::Idle {
            return;
        }
        if self.manage_wanted {
            self.manage_wanted = false;
            self.tell();
            if let Some(bound) = &self.bound {
                bound.manager.manage_start();
            }
            tracing::debug!("river manage sequence started");
            self.sequence = Sequence::Manage;
            self.since = Some(Instant::now());
        } else if self.render_wanted {
            self.start_render();
        }
    }

    /// Tell the river window manager every change since it was last told:
    /// the seat and outputs, new windows, what changed of each, what went,
    /// and what was done to them.
    fn tell(&mut self) {
        self.tell_seat_and_outputs();
        self.tell_windows();
        self.tell_input();
    }

    fn tell_seat_and_outputs(&mut self) {
        let Some(bound) = &mut self.bound else {
            return;
        };
        if bound.seat.is_none() {
            match bound
                .client
                .create_resource::<RiverSeatV1, (), crate::state::Solium>(
                    &bound.handle,
                    bound.manager.version(),
                    (),
                ) {
                Ok(seat) => {
                    bound.manager.seat(&seat);
                    bound.seat = Some(seat);
                }
                Err(err) => tracing::warn!(%err, "no river seat"),
            }
        }
        if bound.locked != self.locked {
            bound.locked = self.locked;
            if self.locked {
                bound.manager.session_locked();
            } else {
                bound.manager.session_unlocked();
            }
        }
        bound.outputs.retain(|name, output| {
            let there = self.monitors.iter().any(|monitor| &monitor.name == name);
            if !there {
                output.resource.removed();
                // As if it had asked: its windows come out of fullscreen
                // there.
                for (id, window) in &mut bound.windows {
                    if window.full == Full::On(name.clone()) {
                        window.leave_fullscreen();
                        self.managing.push(out_of_fullscreen(*id));
                    }
                }
            }
            there
        });
        for monitor in &self.monitors {
            if !bound.outputs.contains_key(&monitor.name) {
                match bound
                    .client
                    .create_resource::<RiverOutputV1, OutputName, crate::state::Solium>(
                        &bound.handle,
                        bound.manager.version(),
                        OutputName(monitor.name.clone()),
                    ) {
                    Ok(resource) => {
                        bound.manager.output(&resource);
                        bound.outputs.insert(
                            monitor.name.clone(),
                            RiverOutput {
                                resource,
                                told: None,
                                layer: None,
                                left_told: None,
                            },
                        );
                    }
                    Err(err) => tracing::warn!(%err, "no river output"),
                }
            }
            let Some(output) = bound.outputs.get_mut(&monitor.name) else {
                continue;
            };
            let whole = rect(&monitor.whole);
            if output.told != Some(whole) {
                output.resource.position(whole.0, whole.1);
                output.resource.dimensions(whole.2, whole.3);
                output.told = Some(whole);
            }
            let left = rect(&monitor.area);
            if let Some(layer) = &output.layer
                && output.left_told != Some(left)
            {
                layer.non_exclusive_area(left.0, left.1, left.2, left.3);
                output.left_told = Some(left);
            }
        }
    }

    fn tell_windows(&mut self) {
        let Some(bound) = &mut self.bound else {
            return;
        };
        for (id, window) in &mut bound.windows {
            if !window.closed && !self.rows.contains_key(id) {
                window.resource.closed();
                window.closed = true;
            }
        }
        // One it has already let go of has nobody left to destroy it.
        bound
            .windows
            .retain(|_, window| !window.closed || window.resource.is_alive());
        // New ones the lowest first, so the order they are told in is the
        // order they are stacked in: a new node is on top.
        let mut new: Vec<&wire::Window> = self
            .rows
            .values()
            .filter(|row| !bound.windows.contains_key(&row.id))
            .collect();
        // One the compositor has not stacked yet is the newest of all.
        new.sort_by_key(|row| std::cmp::Reverse(self.stacking.iter().position(|id| *id == row.id)));
        for row in new {
            match bound
                .client
                .create_resource::<RiverWindowV1, WindowId, crate::state::Solium>(
                    &bound.handle,
                    bound.manager.version(),
                    WindowId(row.id),
                ) {
                Ok(resource) => {
                    bound.manager.window(&resource);
                    if resource.version() >= 4 {
                        resource.identifier(row.id.to_string());
                    }
                    if let (Some(pid), true) = (row.pid, resource.version() >= 2) {
                        resource.unreliable_pid(i32::try_from(pid).unwrap_or(0));
                    }
                    bound
                        .windows
                        .insert(row.id, RiverWindow::new(row.id, resource));
                    bound.order.push(row.id);
                }
                Err(err) => tracing::warn!(%err, "no river window"),
            }
        }
        bound
            .order
            .retain(|id| bound.windows.get(id).is_some_and(|window| !window.closed));
        for row in self.rows.values() {
            if let Some(window) = bound.windows.get_mut(&row.id) {
                window.tell(row);
            }
        }
        // The parents, once every window of this batch exists.
        for row in self.rows.values() {
            let parent = match row.parent {
                wire::Parentage::Window(parent) => bound
                    .windows
                    .get(&parent)
                    .filter(|parent| !parent.closed)
                    .map(|window| (parent, window.resource.clone())),
                wire::Parentage::None | wire::Parentage::Unknown => None,
            };
            let id = parent.as_ref().map(|(id, _)| *id);
            if let Some(window) = bound.windows.get_mut(&row.id)
                && window.parent != id
            {
                window.parent = id;
                window
                    .resource
                    .parent(parent.as_ref().map(|(_, resource)| resource));
            }
        }
    }

    /// What the pointer did, and what was asked with it.
    fn tell_input(&mut self) {
        let Some(bound) = &mut self.bound else {
            return;
        };
        let Some(seat) = &bound.seat else {
            return;
        };
        if seat.version() >= 2
            && bound.pointer != self.pointer
            && let Some((x, y)) = self.pointer
        {
            seat.pointer_position(x, y);
            bound.pointer = self.pointer;
        }
        let open = |id: u64| bound.windows.get(&id).filter(|window| !window.closed);
        let over = self.over.filter(|id| open(*id).is_some());
        if bound.entered != over {
            if bound.entered.is_some() {
                seat.pointer_leave();
            }
            if let Some(window) = over.and_then(open) {
                seat.pointer_enter(&window.resource);
            }
            bound.entered = over;
        }
        for id in self.interactions.drain(..) {
            if let Some(window) = open(id) {
                seat.window_interaction(&window.resource);
            }
        }
        for asked in self.requests.drain(..) {
            use wire::Request;
            let Some(window) = open(asked.id).map(|window| &window.resource) else {
                continue;
            };
            match asked.what {
                Request::Fullscreen(output) => window.fullscreen_requested(
                    output
                        .and_then(|name| bound.outputs.get(&name))
                        .map(|output| &output.resource),
                ),
                Request::ExitFullscreen => window.exit_fullscreen_requested(),
                Request::Maximize => window.maximize_requested(),
                Request::Unmaximize => window.unmaximize_requested(),
                Request::Minimize => window.minimize_requested(),
                Request::Move => window.pointer_move_requested(seat),
                Request::Resize(edge) => window.pointer_resize_requested(seat, edges(&edge)),
            }
        }
        if let Some(operation) = &mut self.operation {
            if operation.told != operation.by {
                seat.op_delta(operation.by.0, operation.by.1);
                operation.told = operation.by;
            }
            if operation.released && !operation.release_told {
                seat.op_release();
                operation.release_told = true;
            }
        }
    }

    /// The manage sequence is over: apply what it asked of the windows, and
    /// start the render sequence.
    pub(crate) fn manage_finish(&mut self) -> Result<(), &'static str> {
        if self.sequence != Sequence::Manage {
            return Err("manage_finish outside a manage sequence");
        }
        let mut commands = std::mem::take(&mut self.managing);
        commands.extend(self.declare());
        self.submit(commands);
        self.start_render();
        Ok(())
    }

    /// Tell each window's dimensions where they changed or are owed, and
    /// start a render sequence.
    fn start_render(&mut self) {
        self.render_wanted = false;
        let Some(bound) = &mut self.bound else {
            return;
        };
        for (id, window) in &mut bound.windows {
            // Not until the window has a size: river does not draw a window
            // before its first dimensions, and neither does this.
            let Some(row) = self.rows.get(id).filter(|_| !window.closed) else {
                continue;
            };
            if !window.decided() {
                continue;
            }
            let Some(size) = window.size(row, &self.monitors) else {
                continue;
            };
            if window.owed || window.told != Some(size) {
                window.resource.dimensions(size.0, size.1);
                window.told = Some(size);
                window.owed = false;
            }
        }
        bound.manager.render_start();
        self.sequence = Sequence::Render;
        self.since = Some(Instant::now());
        tracing::debug!("river render sequence started");
    }

    /// The render sequence is over: place every window where its node is,
    /// draw what is shown, and put borders and the nodes' order on them.
    pub(crate) fn render_finish(&mut self) -> Result<(), &'static str> {
        if self.sequence != Sequence::Render {
            return Err("render_finish outside a render sequence");
        }
        let mut commands = Vec::new();
        if let Some(bound) = &mut self.bound {
            for (id, window) in &mut bound.windows {
                let Some(row) = self.rows.get(id).filter(|_| !window.closed) else {
                    continue;
                };
                if window.border != window.bordered {
                    commands.push(wire::Command::Border(window.border.clone()));
                    window.bordered = window.border.clone();
                }
                if window.told.is_none() {
                    continue;
                }
                let placed = window.place(row, &self.monitors);
                if let Some(placed) = placed
                    && window.placed != Some(placed)
                {
                    commands.push(place(*id, placed));
                    window.placed = Some(placed);
                }
                let shown = !window.hidden;
                if shown != window.revealed {
                    commands.push(if shown { drawn(*id) } else { hidden(*id) });
                    window.revealed = shown;
                }
            }
            if bound.order != bound.stacked {
                commands.push(wire::Command::Stack(bound.order.clone()));
                bound.stacked.clone_from(&bound.order);
            }
        }
        self.submit(commands);
        self.sequence = Sequence::Idle;
        self.since = None;
        self.advance();
        Ok(())
    }

    /// The river window manager asked for a manage sequence.
    pub(crate) fn manage_dirty(&mut self) {
        self.manage_wanted = true;
        self.advance();
    }

    /// Whether what is asked now can be: window management state is changed
    /// in a manage sequence and nowhere else. Asked outside one, it is the
    /// window manager's mistake, and river tells it so and hangs up.
    fn managing(&self) -> bool {
        self.in_order(self.sequence == Sequence::Manage)
    }

    /// The same for rendering state, which either sequence may change.
    fn rendering(&self) -> bool {
        self.in_order(self.sequence != Sequence::Idle)
    }

    fn in_order(&self, allowed: bool) -> bool {
        if !allowed && let Some(bound) = &self.bound {
            bound
                .manager
                .post_error(Error::SequenceOrder, "asked outside its sequence");
        }
        allowed
    }

    /// A window that can still be asked something: river ignores whatever
    /// is asked of one that has closed.
    fn open(&self, id: u64) -> bool {
        self.window(id).is_some_and(|window| !window.closed)
    }

    pub(crate) fn propose(&mut self, id: u64, width: i32, height: i32) {
        if !self.open(id) || !self.managing() {
            return;
        }
        if let Some(window) = self.window_mut(id) {
            if width < 0 || height < 0 {
                window.resource.post_error(
                    river_window_v1::Error::InvalidDimensions,
                    "a size under nothing",
                );
                return;
            }
            // The same again keeps what the application made of it: it is
            // not asked twice, and would not answer twice.
            if window.proposed != Some((width, height)) {
                window.proposed = Some((width, height));
                window.took = None;
            }
            window.owed = true;
        }
    }

    /// Fullscreen on the output of this name, or out of it.
    pub(crate) fn fullscreen(&mut self, id: u64, output: Option<String>) {
        if !self.open(id) || !self.managing() {
            return;
        }
        let Some(name) = output else {
            // Already out of it, there is nothing to forget: the size it
            // took is still the one it has.
            let covers = self.rows.get(&id).is_some_and(|row| {
                self.window(id)
                    .is_some_and(|window| window.covers(row) || row.fullscreen)
            });
            if covers && let Some(window) = self.window_mut(id) {
                window.leave_fullscreen();
                self.managing.push(out_of_fullscreen(id));
            }
            return;
        };
        // An output that went, asked for before it was told so.
        if !self.monitors.iter().any(|monitor| monitor.name == name) {
            return;
        }
        if let Some(window) = self.window_mut(id) {
            window.owed = true;
            window.took = None;
            window.placed = None;
            window.full = Full::On(name.clone());
        }
        self.managing
            .push(wire::Command::SetFullscreen(wire::SetFullscreen {
                id,
                on: true,
                monitor: Some(name),
            }));
    }

    pub(crate) fn position(&mut self, id: u64, x: i32, y: i32) {
        if self.open(id)
            && self.rendering()
            && let Some(window) = self.window_mut(id)
        {
            window.position = Some((x, y));
        }
    }

    pub(crate) fn show(&mut self, id: u64, shown: bool) {
        if self.open(id)
            && self.rendering()
            && let Some(window) = self.window_mut(id)
        {
            window.hidden = !shown;
        }
    }

    /// A window's border: `width` on the sides it has one.
    pub(crate) fn border(&mut self, id: u64, width: wire::Insets, colour: wire::Colour) {
        if self.open(id)
            && self.rendering()
            && let Some(window) = self.window_mut(id)
        {
            window.border = wire::Border { id, width, colour };
        }
    }

    /// Put a window's node somewhere else in the order.
    pub(crate) fn restack(&mut self, id: u64, to: Put) {
        if !self.open(id) || !self.rendering() {
            return;
        }
        let Some(bound) = &mut self.bound else {
            return;
        };
        let mut order = bound.order.clone();
        order.retain(|each| *each != id);
        let of = |other: u64| order.iter().position(|each| *each == other);
        let at = match to {
            Put::Top => Some(order.len()),
            Put::Bottom => Some(0),
            Put::Above(other) => of(other).map(|at| at + 1),
            Put::Below(other) => of(other),
        };
        // Beside itself, or beside a node that is no window: left where it
        // is.
        if let Some(at) = at {
            order.insert(at, id);
            bound.order = order;
        }
    }

    /// The node a window's order and place are changed by. One it has
    /// already is the window manager's mistake.
    pub(crate) fn node(&mut self, id: u64, node: RiverNodeV1) {
        let Some(bound) = &mut self.bound else {
            return;
        };
        let Some(window) = bound.windows.get_mut(&id).filter(|window| !window.closed) else {
            return;
        };
        if window.node.as_ref().is_some_and(Resource::is_alive) {
            window.resource.post_error(
                river_window_v1::Error::NodeExists,
                "the window has a node already",
            );
            return;
        }
        window.node = Some(node);
    }

    /// A command that changes window management state, applied at
    /// `manage_finish`.
    pub(crate) fn manage(&mut self, command: wire::Command) {
        if self.managing() {
            self.managing.push(command);
        }
    }

    pub(crate) fn close(&mut self, id: u64) {
        if self.open(id) {
            self.manage(wire::Command::Close(id));
        }
    }

    /// The keyboard for a window. A window manager asks in every sequence,
    /// so it is passed on only when that would change something: a window
    /// focused anew is told to every listener. `focused` is whether it has
    /// the keyboard, asked of the compositor: its row may be older.
    pub(crate) fn focus(&mut self, id: u64, focused: bool) {
        if !self.open(id) || !self.managing() {
            return;
        }
        let already = focused
            && !self
                .managing
                .iter()
                .any(|command| matches!(command, wire::Command::Focus(_) | wire::Command::Unfocus));
        if !already {
            self.managing.push(wire::Command::Focus(wire::Focus {
                id,
                cause: wire::FocusCause::Script,
                warp: None,
            }));
        }
    }

    /// `op_start_pointer`: ignored while one is on.
    pub(crate) fn start_operation(&mut self) {
        if self.managing() && self.operation.is_none() {
            self.operation = Some(Operation::default());
            self.managing
                .push(wire::Command::OperationStart(wire::Operation {
                    cursor: None,
                    free: false,
                }));
        }
    }

    /// `op_end`, after which the pointer is anybody's again.
    pub(crate) fn end_operation(&mut self) {
        if self.managing()
            && let Some(operation) = self.operation.take()
            && !operation.released
        {
            self.managing.push(wire::Command::OperationEnd);
        }
    }

    /// The river window manager destroyed a window's object. Its row may
    /// still be there, and then it is remembered, so the same window is not
    /// told of again as a new one.
    pub(crate) fn forget(&mut self, id: u64, resource: &RiverWindowV1) {
        if let Some(bound) = &mut self.bound
            && bound
                .windows
                .get(&id)
                .is_some_and(|window| window.closed && window.resource == *resource)
        {
            bound.windows.remove(&id);
        }
    }

    /// `river_layer_shell_v1.get_output`: whether the output had none yet.
    pub(crate) fn hear_of_bars(&mut self, name: &str, layer: RiverLayerShellOutputV1) -> bool {
        let Some(output) = self
            .bound
            .as_mut()
            .and_then(|bound| bound.outputs.get_mut(name))
        else {
            return true;
        };
        if output.layer.as_ref().is_some_and(Resource::is_alive) {
            return false;
        }
        output.layer = Some(layer);
        output.left_told = None;
        self.manage_wanted = true;
        self.advance();
        true
    }

    /// A key binding, by its keysym and river's modifiers.
    pub(crate) fn bind_key(&mut self, of: BindingOf, keysym: u32, modifiers: u32) {
        self.add_binding(of, binding::key(keysym, modifiers));
    }

    /// A button's, by its evdev code.
    pub(crate) fn bind_button(&mut self, of: BindingOf, button: u32, modifiers: u32) {
        self.add_binding(of, binding::button(button, modifiers));
    }

    fn add_binding(&mut self, of: BindingOf, combo: Option<String>) {
        if combo.is_none() {
            tracing::warn!(
                ?of,
                "a river binding with a modifier a combination has no word for; it never fires"
            );
        }
        self.bindings.push(Binding {
            of,
            combo,
            enabled: false,
            down: false,
        });
    }

    /// A binding turned on or off, or gone: said to the compositor when the
    /// sequence is over, once for all of them. A window manager may turn
    /// every one of its bindings on again each time.
    pub(crate) fn enable_binding(&mut self, of: &BindingOf, enabled: Option<bool>) {
        match enabled {
            Some(enabled) => {
                if self.managing()
                    && let Some(binding) = self.bindings.iter_mut().find(|each| each.of == *of)
                {
                    binding.enabled = enabled;
                }
            }
            None => {
                self.bindings.retain(|binding| binding.of != *of);
                if self.sequence != Sequence::Manage {
                    let declared = self.declare();
                    self.submit(declared.into_iter().collect());
                }
            }
        }
    }

    /// The bindings there are now, when that is not what the compositor was
    /// last told.
    fn declare(&mut self) -> Option<wire::Command> {
        let mut combos: Vec<String> = self
            .bindings
            .iter()
            .filter(|binding| binding.enabled)
            .filter_map(|binding| binding.combo.clone())
            .collect();
        combos.sort();
        combos.dedup();
        if combos == self.declared {
            return None;
        }
        self.declared = combos;
        Some(wire::Command::Declare(self.declarations()))
    }

    /// Commands the river window manager asks for at any time.
    pub(crate) fn now(&mut self, commands: Vec<wire::Command>) {
        self.submit(commands);
    }

    fn window(&self, id: u64) -> Option<&RiverWindow> {
        self.bound.as_ref()?.windows.get(&id)
    }

    fn window_mut(&mut self, id: u64) -> Option<&mut RiverWindow> {
        self.bound.as_mut()?.windows.get_mut(&id)
    }

    /// The process that may bind the global: the river window manager, or
    /// one of its descendants (a wrapper script runs it as a child).
    pub(crate) fn may_bind(&self, client_pid: u32) -> bool {
        let mut pid = client_pid;
        for _ in 0..16 {
            if pid == self.pid {
                return true;
            }
            match parent_of(pid) {
                Some(parent) if parent > 1 => pid = parent,
                _ => return false,
            }
        }
        false
    }
}

/// No border on any side.
const NO_BORDER: wire::Insets = wire::Insets {
    top: 0,
    right: 0,
    bottom: 0,
    left: 0,
};

/// An edge or corner, by the name the compositor tells it by, as river's
/// bits.
fn edges(name: &str) -> Edges {
    [
        ("top", Edges::Top),
        ("bottom", Edges::Bottom),
        ("left", Edges::Left),
        ("right", Edges::Right),
    ]
    .into_iter()
    .filter(|(edge, _)| name.split('_').any(|part| part == *edge))
    .fold(Edges::empty(), |all, (_, edge)| all | edge)
}

/// A process's parent, from `/proc`.
fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is in parentheses and may hold anything, spaces and
    // parentheses included: the fields after it are counted from its end.
    let after = &stat[stat.rfind(')')? + 1..];
    after.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edge_is_told_in_rivers_bits() {
        assert_eq!(edges("top"), Edges::Top);
        assert_eq!(edges("bottom_right"), Edges::Bottom | Edges::Right);
    }

    #[test]
    fn a_process_knows_its_parent() {
        let me = std::process::id();
        let parent = parent_of(me).expect("a parent");
        assert!(parent > 0 && parent != me);
    }
}
