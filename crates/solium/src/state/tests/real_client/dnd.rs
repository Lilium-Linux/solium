//! An application's drag and drop (#57, #109, #110), from both ends: a client
//! that starts a drag and a surface of it that is dragged over and dropped on,
//! every request and event over the wire.
//!
//! A client of its own rather than the module's: the one there binds the data
//! device at version 1, which has no actions, and the surfaces at versions
//! with no `wl_surface.offset`.

use super::*;
use wayland_client::EventQueue;
use wayland_client::protocol::{wl_data_device_manager::DndAction, wl_data_source};
use wayland_protocols::xdg::shell::client::xdg_wm_base;

use crate::drag::{Action, Phase, Settings, State, motion};

const TEXT: &str = "text/plain;charset=utf-8";
/// What is in the drag, which nothing but the two ends may see.
const SECRET: &str = "the contents of the drag";

#[derive(Debug, Default)]
struct Ends {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    seat: Option<wl_seat::WlSeat>,
    manager: Option<wl_data_device_manager::WlDataDeviceManager>,
    locks: Option<ext_session_lock_manager_v1::ExtSessionLockManagerV1>,
    /// The serial of the last press or touch, which a drag is started with.
    serial: u32,
    /// The offer of the drag over it, and the serial it entered with.
    offer: Option<wl_data_offer::WlDataOffer>,
    entered: u32,
    dropped: usize,
    called_back: usize,
    /// What the source heard: the drop's end, or its being called off.
    finished: usize,
    cancelled: usize,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Ends {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name, interface, ..
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" => state.compositor = Some(registry.bind(name, 5, qh, ())),
            "wl_shm" => state.shm = Some(registry.bind(name, 1, qh, ())),
            "xdg_wm_base" => state.wm_base = Some(registry.bind(name, 1, qh, ())),
            "wl_seat" => state.seat = Some(registry.bind(name, 5, qh, ())),
            "wl_data_device_manager" => state.manager = Some(registry.bind(name, 3, qh, ())),
            "ext_session_lock_manager_v1" => state.locks = Some(registry.bind(name, 1, qh, ())),
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Ends {
    fn event(
        state: &mut Self,
        _pointer: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button { serial, .. } = event {
            state.serial = serial;
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for Ends {
    fn event(
        state: &mut Self,
        _touch: &wl_touch::WlTouch,
        event: wl_touch::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_touch::Event::Down { serial, .. } = event {
            state.serial = serial;
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for Ends {
    fn event(
        state: &mut Self,
        _device: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::Enter { serial, id, .. } => {
                state.entered = serial;
                state.offer = id;
            }
            wl_data_device::Event::Leave => state.offer = None,
            wl_data_device::Event::Drop => state.dropped += 1,
            _ => {}
        }
    }

    wayland_client::event_created_child!(Ends, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_source::WlDataSource, ()> for Ends {
    fn event(
        state: &mut Self,
        _source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { fd, .. } => {
                use std::io::Write as _;
                std::fs::File::from(fd)
                    .write_all(SECRET.as_bytes())
                    .expect("writing what is dragged");
            }
            wl_data_source::Event::DndFinished => state.finished += 1,
            wl_data_source::Event::Cancelled => state.cancelled += 1,
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Ends {
    fn event(
        state: &mut Self,
        _callback: &wl_callback::WlCallback,
        event: wl_callback::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.called_back += 1;
        }
    }
}

/// A round trip's own, so a frame's callback alone is counted.
#[derive(Debug)]
struct RoundTrip;

impl Dispatch<wl_callback::WlCallback, RoundTrip> for Ends {
    fn event(
        _state: &mut Self,
        _callback: &wl_callback::WlCallback,
        _event: wl_callback::Event,
        _trip: &RoundTrip,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

wayland_client::delegate_noop!(Ends: ignore wl_compositor::WlCompositor);
wayland_client::delegate_noop!(Ends: ignore wl_surface::WlSurface);
wayland_client::delegate_noop!(Ends: ignore wl_shm::WlShm);
wayland_client::delegate_noop!(Ends: ignore wl_shm_pool::WlShmPool);
wayland_client::delegate_noop!(Ends: ignore wl_buffer::WlBuffer);
wayland_client::delegate_noop!(Ends: ignore wl_seat::WlSeat);
wayland_client::delegate_noop!(Ends: ignore wl_data_device_manager::WlDataDeviceManager);
wayland_client::delegate_noop!(Ends: ignore wl_data_offer::WlDataOffer);
wayland_client::delegate_noop!(Ends: ignore xdg_wm_base::XdgWmBase);
wayland_client::delegate_noop!(Ends: ignore xdg_surface::XdgSurface);
wayland_client::delegate_noop!(Ends: ignore xdg_toplevel::XdgToplevel);
wayland_client::delegate_noop!(Ends: ignore ext_session_lock_manager_v1::ExtSessionLockManagerV1);
wayland_client::delegate_noop!(Ends: ignore ext_session_lock_v1::ExtSessionLockV1);

/// Two windows of one client, 400 by 300, at (100, 100) and (900, 100), and
/// the seat's pointer and touch.
struct Desk {
    display: Display<Solium>,
    state: Solium,
    conn: Connection,
    queue: EventQueue<Ends>,
    qh: QueueHandle<Ends>,
    client: Ends,
    device: wl_data_device::WlDataDevice,
    left: wl_surface::WlSurface,
    time: u64,
}

const LEFT: (f64, f64) = (300.0, 200.0);
const RIGHT: (f64, f64) = (1100.0, 200.0);
const NOWHERE: (f64, f64) = (700.0, 900.0);

impl Desk {
    fn new() -> Self {
        let mut display = Display::<Solium>::new().expect("creating a test wayland display");
        let mut state = Solium::new(display.handle());
        // No scene in a process with a libwayland connection of its own.
        state
            .decorations
            .set_style(&mut state.panes, Some("none".to_string()));
        a_screen(&mut state, "dnd-test", (0, 0));
        let (server_side, client_side) = UnixStream::pair().expect("a socketpair");
        display
            .handle()
            .insert_client(server_side, std::sync::Arc::new(ClientState::default()))
            .expect("inserting the test client");
        let conn = Connection::from_socket(client_side).expect("wrapping the client socket");
        let mut queue = conn.new_event_queue::<Ends>();
        let qh = queue.handle();
        let mut client = Ends::default();
        conn.display().get_registry(&qh, ());
        round_trip(&mut display, &mut state, &conn, &mut queue, &mut client);
        let seat = client.seat.clone().expect("wl_seat bound");
        let _pointer = seat.get_pointer(&qh, ());
        let _touch = seat.get_touch(&qh, ());
        let device = client
            .manager
            .as_ref()
            .expect("wl_data_device_manager bound")
            .get_data_device(&seat, &qh, ());
        let left = window_at(&mut display, &mut state, &conn, &client, &qh, (100, 100));
        window_at(&mut display, &mut state, &conn, &client, &qh, (900, 100));
        let mut desk = Self {
            display,
            state,
            conn,
            queue,
            qh,
            client,
            device,
            left,
            time: 1_000_000,
        };
        desk.pump();
        desk
    }

    fn pump(&mut self) {
        round_trip(
            &mut self.display,
            &mut self.state,
            &self.conn,
            &mut self.queue,
            &mut self.client,
        );
    }

    fn region(&self) -> Rectangle<i32, Logical> {
        crate::monitor::union(&self.state.space).expect("a monitor")
    }

    fn mouse_to(&mut self, to: (f64, f64)) {
        self.time += 8_000;
        let region = self.region();
        let was = self
            .state
            .seat
            .get_pointer()
            .expect("a pointer")
            .current_location();
        crate::synth::send_motion(&mut self.state, region, Point::from(to) - was, self.time);
        self.pump();
    }

    fn button(&mut self, pressed: bool) {
        self.time += 8_000;
        let region = self.region();
        let state = if pressed {
            smithay::backend::input::ButtonState::Pressed
        } else {
            smithay::backend::input::ButtonState::Released
        };
        crate::synth::send_button(&mut self.state, region, 0x110, state, self.time);
        self.pump();
    }

    /// A surface for an icon, `side` square, with its buffer committed.
    fn icon(&mut self, side: i32) -> wl_surface::WlSurface {
        let surface = self
            .client
            .compositor
            .as_ref()
            .expect("wl_compositor bound")
            .create_surface(&self.qh, ());
        commit(&self.client, &self.qh, &surface, (side, side));
        surface
    }

    /// Start a drag from the left window with the last press or touch.
    fn start(&mut self, icon: Option<&wl_surface::WlSurface>) -> wl_data_source::WlDataSource {
        let source = self
            .client
            .manager
            .as_ref()
            .expect("wl_data_device_manager bound")
            .create_data_source(&self.qh, ());
        source.offer(TEXT.to_owned());
        source.set_actions(DndAction::Copy | DndAction::Move);
        self.device
            .start_drag(Some(&source), &self.left, icon, self.client.serial);
        self.pump();
        assert!(
            self.state.drag.drag().is_some(),
            "the drag did not begin with the press {} over {:?}",
            self.client.serial,
            self.state
                .seat
                .get_pointer()
                .and_then(|pointer| pointer.current_focus()),
        );
        // As every toolkit does once it is an icon, and so it is drawn.
        if let Some(icon) = icon {
            icon.commit();
            self.pump();
        }
        source
    }

    /// Press on the left window and start a drag from it.
    fn drag(&mut self, icon: Option<&wl_surface::WlSurface>) {
        self.mouse_to(LEFT);
        self.button(true);
        self.start(icon);
    }

    /// The surface under the drag takes its text, and would `action` it.
    fn accept(&mut self, action: DndAction) {
        let offer = self.client.offer.clone().expect("an offer");
        offer.accept(self.client.entered, Some(TEXT.to_owned()));
        offer.set_actions(DndAction::Copy | DndAction::Move, action);
        self.pump();
    }

    fn doing(&self) -> Option<(State, Action)> {
        self.state
            .drag
            .drag()
            .map(|drag| (drag.state(), drag.action()))
    }

    fn told(&mut self) -> Vec<(Phase, State, Action)> {
        self.state
            .drag
            .take_told()
            .into_iter()
            .map(|told| (told.phase, told.state, told.action))
            .collect()
    }

    /// Where the icon's box is drawn.
    fn at(&self) -> (f64, f64) {
        let placed = self.state.drag_placed().expect("a drag that is drawn");
        (placed.rect.loc.x, placed.rect.loc.y)
    }

    /// A pass `ms` on.
    fn pass(&mut self, ms: u64) {
        self.state.clock.advance(Duration::from_millis(ms));
        let now = self.state.clock.now();
        crate::drag::tick(&mut self.state, now);
    }

    fn lock(&mut self) {
        let locks = self.client.locks.clone().expect("a lock manager");
        let _lock = locks.lock(&self.qh, ());
        self.pump();
        assert!(self.state.lock.is_some(), "the session is locked");
    }
}

fn round_trip(
    display: &mut Display<Solium>,
    state: &mut Solium,
    conn: &Connection,
    queue: &mut EventQueue<Ends>,
    client: &mut Ends,
) {
    conn.display().sync(&queue.handle(), RoundTrip);
    conn.flush().expect("flushing the round trip");
    display
        .dispatch_clients(state)
        .expect("dispatching the round trip");
    display
        .flush_clients()
        .expect("flushing the server's events");
    queue
        .blocking_dispatch(client)
        .expect("reading the server's events");
}

fn commit(
    client: &Ends,
    qh: &QueueHandle<Ends>,
    surface: &wl_surface::WlSurface,
    (width, height): (i32, i32),
) {
    let bytes = width * height * 4;
    let fd = anon_file(bytes);
    let pool = client
        .shm
        .as_ref()
        .expect("wl_shm bound")
        .create_pool(fd.as_fd(), bytes, qh, ());
    let buffer = pool.create_buffer(
        0,
        width,
        height,
        width * 4,
        wl_shm::Format::Argb8888,
        qh,
        (),
    );
    surface.attach(Some(&buffer), 0, 0);
    surface.damage(0, 0, width, height);
    surface.commit();
}

fn window_at(
    display: &mut Display<Solium>,
    state: &mut Solium,
    conn: &Connection,
    client: &Ends,
    qh: &QueueHandle<Ends>,
    at: (i32, i32),
) -> wl_surface::WlSurface {
    let before: Vec<Window> = state.space.elements().cloned().collect();
    let surface = client
        .compositor
        .as_ref()
        .expect("wl_compositor bound")
        .create_surface(qh, ());
    let xdg = client
        .wm_base
        .as_ref()
        .expect("xdg_wm_base bound")
        .get_xdg_surface(&surface, qh, ());
    let _toplevel = xdg.get_toplevel(qh, ());
    commit(client, qh, &surface, (400, 300));
    conn.flush().expect("flushing the window");
    display
        .dispatch_clients(state)
        .expect("dispatching the window");
    let window = state
        .space
        .elements()
        .find(|window| !before.contains(window))
        .cloned()
        .expect("the window is mapped");
    state.sync_panes();
    // Its second buffer is the answer to being configured, and shows it.
    commit(client, qh, &surface, (400, 300));
    conn.flush().expect("flushing the window's answer");
    display
        .dispatch_clients(state)
        .expect("dispatching the window's answer");
    state.space.map_element(window, at, false);
    state.clock.advance(Duration::from_secs(2));
    state.sync_panes();
    let now = state.clock.now();
    state.settle(now);
    surface
}

/// **#110: an icon is where its client put it**: every `wl_surface.offset`
/// since the drag began, added up, and only those. What was said of the
/// surface before it was the icon is not the drag's, and a commit that says
/// nothing of it moves nothing.
#[test]
fn an_icon_is_where_its_client_moved_it() {
    let mut desk = Desk::new();
    let icon = desk.icon(32);
    icon.offset(50, 50);
    icon.commit();
    desk.drag(Some(&icon));
    assert_eq!(
        desk.at(),
        LEFT,
        "its corner is on the pointer to begin with"
    );

    icon.offset(-12, -8);
    icon.commit();
    desk.pump();
    assert_eq!(desk.at(), (LEFT.0 - 12.0, LEFT.1 - 8.0));
    icon.commit();
    desk.pump();
    assert_eq!(
        desk.at(),
        (LEFT.0 - 12.0, LEFT.1 - 8.0),
        "told once, moved once"
    );
    icon.offset(2, 0);
    icon.commit();
    desk.mouse_to(NOWHERE);
    assert_eq!(
        desk.at(),
        (NOWHERE.0 - 10.0, NOWHERE.1 - 8.0),
        "each is measured from the last, and they go with the pointer"
    );
}

/// The anchor configured outranks the client's offset, and the icon is
/// scaled about the hand, so the point held is the point under it.
#[test]
fn a_configured_anchor_holds_the_icon_where_it_says() {
    let mut desk = Desk::new();
    let icon = desk.icon(40);
    let hold = |anchor, scale| Settings {
        motions: motion::Motions {
            anchor,
            scale,
            ..motion::Motions::default()
        },
        ..Settings::default()
    };
    for (anchor, scale, by) in [
        (motion::Anchor::Client, 1.0, (-12.0, -8.0)),
        (motion::Anchor::Client, 2.0, (-24.0, -16.0)),
        (motion::Anchor::Pointer, 1.0, (0.0, 0.0)),
        (motion::Anchor::Centre, 1.0, (-20.0, -20.0)),
        (motion::Anchor::At(0.5, 1.0), 0.5, (-10.0, -20.0)),
    ] {
        desk.state.apply_drag_settings(hold(anchor, scale));
        desk.drag(Some(&icon));
        icon.offset(-12, -8);
        icon.commit();
        desk.pump();
        assert_eq!(
            desk.at(),
            (LEFT.0 + by.0, LEFT.1 + by.1),
            "{anchor:?} at {scale}"
        );
        desk.button(false);
    }
}

/// **What is under a drag, and what it said**, as a scene, a rule and the
/// window manager are told: nothing over nothing, nothing over a window that
/// has not answered, taken with the action the two settled on, not taken once
/// the window says so, and dropped. And the drop goes as it would have: the
/// data comes through, and the source hears that it is done.
#[test]
fn a_drag_says_what_is_under_it_and_what_that_answered() {
    let mut desk = Desk::new();
    desk.drag(None);
    desk.mouse_to(NOWHERE);
    assert_eq!(desk.doing(), Some((State::Carrying, Action::None)));
    desk.told();

    desk.mouse_to(RIGHT);
    assert_eq!(
        desk.doing(),
        Some((State::Carrying, Action::None)),
        "a window that has not answered has neither taken nor refused it"
    );
    desk.accept(DndAction::Copy);
    assert_eq!(desk.doing(), Some((State::Accepts, Action::Copy)));
    desk.accept(DndAction::Move);
    assert_eq!(desk.doing(), Some((State::Accepts, Action::Move)));

    let offer = desk.client.offer.clone().expect("an offer");
    offer.accept(desk.client.entered, None);
    desk.pump();
    assert_eq!(desk.doing().map(|(state, _)| state), Some(State::Refuses));
    desk.accept(DndAction::Copy);
    assert_eq!(
        desk.told(),
        [
            (Phase::Over, State::Carrying, Action::None),
            (Phase::Over, State::Accepts, Action::Copy),
            (Phase::Over, State::Accepts, Action::Move),
            (Phase::Over, State::Refuses, Action::Move),
            (Phase::Over, State::Accepts, Action::Move),
            (Phase::Over, State::Accepts, Action::Copy),
        ],
        "each told once, as it changed"
    );

    let offer = desk.client.offer.clone().expect("an offer");
    desk.button(false);
    assert_eq!(desk.client.dropped, 1, "the window was dropped on");
    assert_eq!(desk.told(), [(Phase::Drop, State::Dropping, Action::Copy)]);
    assert!(
        desk.state.drag.drag().is_none(),
        "nothing plays, it is gone"
    );

    let (mut reader, writer) = std::io::pipe().expect("a pipe");
    offer.receive(TEXT.to_owned(), writer.as_fd());
    desk.pump();
    drop(writer);
    desk.pump();
    offer.finish();
    desk.pump();
    desk.pump();
    let mut read = String::new();
    std::io::Read::read_to_string(&mut reader, &mut read).expect("reading what was dropped");
    assert_eq!((read.as_str(), desk.client.finished), (SECRET, 1));
}

/// **An icon is first drawn where its client puts it.** Qt draws its icon
/// before the drag and can only then say where it is held, so the first frame
/// had it with its corner at the hand, and the next a whole hotspot away. It
/// is not drawn, nor told to a scene, until its client has committed to it, or
/// for no longer than `drag.wait`; its pick-up plays from there.
#[test]
fn an_icon_is_first_drawn_where_its_client_puts_it() {
    let mut desk = Desk::new();
    let begin = |desk: &mut Desk, icon: &wl_surface::WlSurface| {
        desk.mouse_to(LEFT);
        desk.button(true);
        let (manager, qh) = (desk.client.manager.clone(), desk.qh.clone());
        let source = manager.expect("bound").create_data_source(&qh, ());
        desk.device
            .start_drag(Some(&source), &desk.left, Some(icon), desk.client.serial);
        desk.pump();
        assert!(desk.state.drag.drag().is_some(), "the drag began");
    };
    desk.state.apply_drag_settings(Settings {
        motions: motion::Motions {
            pick_up: Some(motion::Moment {
                scale: 1.0,
                opacity: 0.0,
                duration: Duration::from_millis(100),
                curve: solium_animation::Curve::Linear,
            }),
            ..motion::Motions::default()
        },
        ..Settings::default()
    });
    let icon = desk.icon(32);
    begin(&mut desk, &icon);
    desk.state.redraw = false;
    desk.pass(20);
    assert_eq!(desk.state.drag_placed(), None, "not before it is in place");
    assert!(
        desk.state.redraw,
        "and looked at again for as long as it waits"
    );
    icon.offset(-10, -8);
    icon.commit();
    desk.pump();
    assert_eq!(desk.at(), (LEFT.0 - 10.0, LEFT.1 - 8.0));
    desk.pass(50);
    let opacity = desk.state.drag_placed().expect("drawn").opacity;
    assert!((opacity - 0.5).abs() < 0.01, "half picked up: {opacity}");
    desk.button(false);

    // One that says nothing is drawn all the same, a moment later.
    let silent = desk.icon(32);
    begin(&mut desk, &silent);
    desk.pass(49);
    assert_eq!(desk.state.drag_placed(), None);
    desk.pass(1);
    assert_eq!(desk.at(), LEFT);
    desk.button(false);

    // With nothing to wait for, none does.
    desk.state.apply_drag_settings(Settings {
        wait: Duration::ZERO,
        ..Settings::default()
    });
    begin(&mut desk, &silent);
    assert_eq!(desk.at(), LEFT);
}

/// **What a surface answers in two requests is told as one answer.** GTK and
/// Qt refuse until they know better, and then set the action and take a type,
/// in that order: between the two it refuses still, and a script was told so.
#[test]
fn an_answer_half_given_is_not_told() {
    let mut desk = Desk::new();
    desk.drag(None);
    desk.mouse_to(RIGHT);
    let offer = desk.client.offer.clone().expect("an offer");
    offer.accept(desk.client.entered, None);
    desk.pump();
    let settled = |desk: &mut Desk| -> Vec<(State, Action)> {
        desk.state
            .drag
            .take_settled()
            .into_iter()
            .map(|told| (told.state, told.action))
            .collect()
    };
    assert_eq!(
        settled(&mut desk).last(),
        Some(&(State::Refuses, Action::None))
    );
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    offer.accept(desk.client.entered, Some(TEXT.to_owned()));
    desk.pump();
    assert_eq!(settled(&mut desk), [(State::Accepts, Action::Copy)]);
}

/// **A drag with no source is its own application's**, and is dropped only
/// over that application: no other is told of it at all.
#[test]
fn a_drag_of_its_own_application_is_dropped_only_on_it() {
    let mut desk = Desk::new();
    let begin = |desk: &mut Desk| {
        desk.mouse_to(LEFT);
        desk.button(true);
        desk.device
            .start_drag(None, &desk.left, None, desk.client.serial);
        desk.pump();
        desk.mouse_to(RIGHT);
        desk.told();
    };
    begin(&mut desk);
    desk.button(false);
    assert_eq!(
        desk.told(),
        [(Phase::Drop, State::Dropping, Action::None)],
        "its own other window"
    );
    // The same, over a window of another client.
    let _others = {
        let (server, client) = UnixStream::pair().expect("a socketpair");
        desk.display
            .handle()
            .insert_client(server, std::sync::Arc::new(ClientState::default()))
            .expect("inserting another client");
        let conn = Connection::from_socket(client).expect("wrapping the socket");
        let mut queue = conn.new_event_queue::<Ends>();
        let qh = queue.handle();
        let mut ends = Ends::default();
        conn.display().get_registry(&qh, ());
        round_trip(
            &mut desk.display,
            &mut desk.state,
            &conn,
            &mut queue,
            &mut ends,
        );
        let window = window_at(
            &mut desk.display,
            &mut desk.state,
            &conn,
            &ends,
            &qh,
            (900, 500),
        );
        ((conn, queue, ends), window)
    };
    begin(&mut desk);
    desk.mouse_to((1100.0, 700.0));
    let over = desk.state.drag.take_told().pop().and_then(|told| told.over);
    assert!(over.is_some(), "the premise: the other client's window");
    desk.button(false);
    assert_eq!(
        desk.told(),
        [(Phase::Cancel, State::Returning, Action::None)]
    );
}

/// A window the drag has left says nothing any more.
#[test]
fn an_offer_left_behind_does_not_speak_for_the_drag() {
    let mut desk = Desk::new();
    desk.drag(None);
    desk.mouse_to(RIGHT);
    let left_behind = desk.client.offer.clone().expect("an offer");
    let entered = desk.client.entered;
    desk.mouse_to(NOWHERE);
    left_behind.accept(entered, Some(TEXT.to_owned()));
    left_behind.set_actions(DndAction::Copy, DndAction::Copy);
    desk.pump();
    assert_eq!(desk.doing(), Some((State::Carrying, Action::None)));
}

/// **A drag begun with a finger is at the finger**, wherever the mouse is,
/// and says what the finger is over.
#[test]
fn a_drag_begun_with_a_finger_is_at_the_finger() {
    let mut desk = Desk::new();
    let icon = desk.icon(32);
    desk.mouse_to(NOWHERE);
    let region = desk.region();
    crate::synth::touch_down(&mut desk.state, region, 3, LEFT, 10_000);
    crate::synth::touch_frame(&mut desk.state, region);
    desk.pump();
    desk.start(Some(&icon));
    assert_eq!(desk.at(), LEFT);
    crate::synth::touch_motion(&mut desk.state, region, 3, RIGHT, 20_000);
    crate::synth::touch_frame(&mut desk.state, region);
    desk.pump();
    assert_eq!(desk.at(), RIGHT);
    desk.accept(DndAction::Copy);
    assert_eq!(desk.doing(), Some((State::Accepts, Action::Copy)));
    desk.mouse_to(LEFT);
    assert_eq!(desk.at(), RIGHT, "the mouse does not carry it");
    assert_eq!(desk.doing(), Some((State::Accepts, Action::Copy)));
    crate::synth::touch_up(&mut desk.state, region, 3, 30_000);
    desk.pump();
    assert_eq!(
        desk.told().last(),
        Some(&(Phase::Drop, State::Dropping, Action::Copy))
    );
}

/// **#109: an icon is told to draw again** at every refresh of the monitor
/// the hand is on, and of no other, so an animated one animates. Not while
/// the session is locked.
#[test]
fn a_drags_icon_is_told_to_draw_again() {
    let mut desk = Desk::new();
    let away = a_screen(&mut desk.state, "dnd-away", (1920, 0));
    let here = desk
        .state
        .space
        .outputs()
        .find(|output| **output != away)
        .cloned()
        .expect("the first screen");
    let icon = desk.icon(32);
    desk.drag(Some(&icon));
    let asks = |desk: &mut Desk, output: &Output, at: u64| {
        desk.client.called_back = 0;
        icon.frame(&desk.qh, ());
        icon.commit();
        desk.pump();
        desk.state
            .send_frames_on(output, Duration::from_millis(at), Duration::ZERO);
        desk.pump();
        desk.client.called_back
    };
    assert_eq!(asks(&mut desk, &away, 1000), 0, "it is not on this one");
    assert_eq!(
        asks(&mut desk, &here, 1010),
        2,
        "this frame's and the last's"
    );
    assert_eq!(asks(&mut desk, &here, 1020), 1);
    desk.lock();
    assert_eq!(asks(&mut desk, &here, 1030), 0, "nor at the lock screen");
}

/// **A refused drag flies back**, drawn from the picture its icon left
/// behind, and is gone when it is there; with nothing configured it is gone
/// at once, and the session has nothing more to draw.
#[test]
fn a_refused_drag_goes_back_when_it_is_asked_to() {
    let mut desk = Desk::new();
    let icon = desk.icon(32);
    desk.drag(Some(&icon));
    desk.mouse_to(NOWHERE);
    desk.button(false);
    assert!(desk.state.drag.drag().is_none(), "nothing plays by default");
    assert_eq!(desk.client.cancelled, 1);

    desk.state.apply_drag_settings(Settings {
        motions: motion::Motions {
            refused: Some(motion::Refused {
                moment: motion::Moment {
                    scale: 1.0,
                    opacity: 1.0,
                    duration: Duration::from_millis(200),
                    curve: solium_animation::Curve::OutCubic,
                },
                back: true,
            }),
            ..motion::Motions::default()
        },
        ..Settings::default()
    });
    let icon = desk.icon(32);
    desk.drag(Some(&icon));
    desk.pass(10);
    desk.mouse_to(NOWHERE);
    desk.pass(10);
    desk.pass(10);
    desk.button(false);
    icon.destroy();
    desk.pump();
    assert_eq!(desk.doing().map(|(state, _)| state), Some(State::Returning));
    desk.state.redraw = false;
    desk.pass(100);
    let (x, y) = desk.at();
    assert!(
        desk.state.redraw && LEFT.0 < x && x < NOWHERE.0 && LEFT.1 < y && y < NOWHERE.1,
        "half way it is on its way: ({x}, {y})"
    );
    assert_eq!(
        desk.state
            .drag_placed()
            .map(|placed| (placed.size.w, placed.size.h)),
        Some((32, 32)),
        "at the size it was, its surface gone"
    );
    desk.pass(150);
    assert!(desk.state.drag.drag().is_none(), "and there it is gone");
    desk.state.redraw = false;
    desk.pass(10);
    assert!(!desk.state.redraw, "the desktop sleeps again");
}

/// **An icon let go between its frames is still seen to go.** One that
/// animates commits a buffer a frame, so as often as not there is one no
/// frame has drawn as the button comes up, and a buffer not drawn has no
/// texture to keep: what flies back is then the icon as the last frame showed
/// it. Seen of GTK 4, whose card was gone in the frame it was let go in while
/// the light behind it flew home.
#[test]
fn an_icon_let_go_between_its_frames_is_still_seen_to_go() {
    use smithay::backend::renderer::{
        element::surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
        test::DummyRenderer,
    };
    let mut desk = Desk::new();
    desk.state.textures = Some(crate::remains::Textures::Dummy(
        smithay::backend::renderer::Renderer::context_id(&DummyRenderer),
    ));
    desk.state.apply_drag_settings(Settings {
        motions: motion::Motions {
            drop: Some(motion::Moment {
                scale: 1.0,
                opacity: 0.0,
                duration: Duration::from_millis(200),
                curve: solium_animation::Curve::OutCubic,
            }),
            ..motion::Motions::default()
        },
        ..Settings::default()
    });
    let icon = desk.icon(32);
    desk.drag(Some(&icon));
    // What a frame does: draw the icon, which makes its texture.
    let root = desk.state.dnd_icon().expect("the icon");
    let drawn: Vec<WaylandSurfaceRenderElement<DummyRenderer>> = render_elements_from_surface_tree(
        &mut DummyRenderer,
        &root,
        (0, 0),
        1.0,
        1.0,
        smithay::backend::renderer::element::Kind::Unspecified,
    );
    assert_eq!(drawn.len(), 1, "the premise: the icon is drawn");
    desk.state.drag_drawn();

    commit(&desk.client, &desk.qh, &icon, (32, 32));
    desk.pump();
    desk.mouse_to(RIGHT);
    desk.accept(DndAction::Copy);
    desk.button(false);
    icon.destroy();
    desk.pump();
    assert_eq!(desk.doing().map(|(state, _)| state), Some(State::Dropping));
    assert_eq!(
        desk.state
            .drag
            .drag()
            .and_then(crate::drag::Drag::picture_sizes),
        Some(vec![(32, 32)]),
        "as the last frame drew it"
    );
    assert_eq!(
        desk.state.drag.picture_buffers().count(),
        1,
        "its buffer with it, for a frame that reads it to hold"
    );
}

/// Nothing of a drag is on any monitor while the session is locked, and one
/// that ends there plays nothing.
#[test]
fn a_drag_is_nowhere_at_the_lock() {
    let mut desk = Desk::new();
    desk.state.apply_drag_settings(Settings {
        motions: motion::Motions {
            drop: Some(motion::Moment {
                scale: 0.0,
                opacity: 0.0,
                duration: Duration::from_secs(1),
                curve: solium_animation::Curve::OutCubic,
            }),
            ..motion::Motions::default()
        },
        ..Settings::default()
    });
    let icon = desk.icon(32);
    desk.drag(Some(&icon));
    assert_eq!(crate::drag::draw::monitors(&desk.state).len(), 1);
    desk.lock();
    assert!(crate::drag::draw::monitors(&desk.state).is_empty());
    desk.button(false);
    desk.pass(10);
    assert!(desk.state.drag.drag().is_none());
}

/// **A rule on `part = "drag"` is an owner of its own on the monitor the drag
/// is on**, resolved while its state matches and not when it does not.
#[test]
fn a_drags_rule_is_wanted_while_it_matches() {
    let mut desk = Desk::new();
    let fixtures = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/effects"
    ));
    desk.state.effects = crate::effect::host::Host::new(crate::effect::host::Library::with(
        Some(fixtures.to_owned()),
        fixtures.join("none"),
    ));
    desk.state.effect_settings.client_blur = None;
    desk.state
        .apply_effects(Ok(crate::effect::rules::parse(
            &crate::script::doc::tests::doc(
                r#"{ { match = { state = "accepts", mime = "text/*" }, part = "drag", slot = "behind", effect = "ring" } }"#,
            ),
        )
        .expect("parses")));
    desk.state
        .effects
        .compile_pending(&mut crate::effect::host::tests::Refusing);
    let wanted = |desk: &mut Desk| -> Vec<(bool, crate::effect::rules::Slot)> {
        crate::render::build_slots(&mut desk.state)
            .wants()
            .map(|(owner, slot, _)| {
                let drag = crate::effect::plan::Owner::Drag("dnd-test".to_owned());
                (*owner == drag, slot)
            })
            .collect()
    };
    let icon = desk.icon(32);
    desk.drag(Some(&icon));
    desk.mouse_to(RIGHT);
    assert_eq!(wanted(&mut desk), []);
    desk.accept(DndAction::Copy);
    assert_eq!(
        wanted(&mut desk),
        [(true, crate::effect::rules::Slot::Behind)]
    );
    desk.mouse_to(NOWHERE);
    assert_eq!(wanted(&mut desk), []);
}

/// **`sol.on("drag_and_drop")` hears a drag's life, and never its data**: a
/// table of what it is about, each moment once. Nothing while the session is
/// locked; what ended there is told once it is unlocked.
#[test]
fn a_window_manager_hears_a_drags_life_and_never_its_data() {
    let mut desk = Desk::new();
    let (directory, scripts) = crate::script::loaded(
        "solium-dnd-events",
        r#"
        heard = {}
        sol.on("drag_and_drop", function(event)
            local keys = {}
            for key in pairs(event) do keys[#keys + 1] = key end
            table.sort(keys)
            heard[#heard + 1] = table.concat({
                event.phase, event.state, event.action, event.mime_types[1],
                math.floor(event.x), event.icon and event.icon.w or "-",
                event.source and "from" or "-", event.target and "to" or "-",
                table.concat(keys, ","),
            }, " ")
        end)
        "#,
    );
    desk.state.start_scripts(Some(scripts));
    let _ = std::fs::remove_dir_all(&directory);
    let heard = |desk: &mut Desk| -> Vec<String> {
        desk.state.tell_drag();
        desk.state
            .scripts
            .as_ref()
            .expect("the scripts")
            .evaluate("local said = table.concat(heard, '\\n') heard = {} return said")
            .lines()
            .map(str::to_owned)
            .collect()
    };
    let icon = desk.icon(32);
    desk.drag(Some(&icon));
    desk.mouse_to(RIGHT);
    desk.accept(DndAction::Move);
    desk.button(false);
    let told = heard(&mut desk);
    let whole = "action,icon,mime_types,phase,source,state,target,x,y";
    let without = "action,icon,mime_types,phase,source,state,x,y";
    assert_eq!(
        told,
        [
            format!("start carrying none {TEXT} 300 32 from - {without}"),
            format!("over carrying none {TEXT} 1100 32 from to {whole}"),
            format!("over accepts move {TEXT} 1100 32 from to {whole}"),
            format!("drop dropping move {TEXT} 1100 32 from to {whole}"),
        ]
    );

    let icon = desk.icon(32);
    desk.drag(Some(&icon));
    assert_eq!(heard(&mut desk).len(), 1, "it began");
    desk.lock();
    desk.button(false);
    assert_eq!(heard(&mut desk), [""; 0], "nothing at the lock screen");
    desk.state.lock = None;
    let told = heard(&mut desk);
    assert!(
        told.last()
            .is_some_and(|last| last.starts_with("cancel returning")),
        "and its end once it is unlocked: {told:?}"
    );
}

/// **A drag's facts never hold what is dragged**, in any of the places they
/// are kept or told from: the data goes through a pipe the compositor passes
/// on, and the only end that reads it is the application's.
#[test]
fn a_drags_facts_never_hold_what_is_dragged() {
    let mut desk = Desk::new();
    desk.drag(None);
    desk.mouse_to(RIGHT);
    desk.accept(DndAction::Copy);
    let offer = desk.client.offer.clone().expect("an offer");
    let (_reader, writer) = std::io::pipe().expect("a pipe");
    offer.receive(TEXT.to_owned(), writer.as_fd());
    desk.pump();
    desk.pump();
    let everything = format!("{:?}", desk.state.drag);
    assert!(
        everything.contains(TEXT),
        "its types are known: {everything}"
    );
    assert!(!everything.contains(SECRET), "{everything}");
}
