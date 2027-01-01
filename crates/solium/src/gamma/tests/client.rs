//! Programs that set a monitor's table, as gammastep does.

use std::os::{fd::AsFd as _, unix::net::UnixStream};

use smithay::{
    output::{Output, PhysicalProperties, Subpixel},
    reexports::wayland_server::Display,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle,
    protocol::{wl_output, wl_registry},
};
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1,
    zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
};

use super::*;
use crate::{gamma::night::Settings, state::ClientState};

/// What a program was told of its control.
#[derive(Debug, Default)]
struct Client {
    manager: Option<ZwlrGammaControlManagerV1>,
    output: Option<wl_output::WlOutput>,
    sizes: Vec<u32>,
    failed: u32,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Client {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
        {
            match interface.as_str() {
                "zwlr_gamma_control_manager_v1" => {
                    state.manager = Some(registry.bind(name, 1, qh, ()));
                }
                "wl_output" => state.output = Some(registry.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<ZwlrGammaControlV1, ()> for Client {
    fn event(
        state: &mut Self,
        _control: &ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => state.sizes.push(size),
            zwlr_gamma_control_v1::Event::Failed => state.failed += 1,
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(Client: ignore wl_output::WlOutput);
wayland_client::delegate_noop!(Client: ignore ZwlrGammaControlManagerV1);

struct Program {
    conn: Connection,
    queue: EventQueue<Client>,
    client: Client,
}

impl Program {
    fn new(display: &mut Display<Solium>, state: &mut Solium) -> Self {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        display
            .handle()
            .insert_client(ours, Arc::new(ClientState::default()))
            .expect("a client");
        let conn = Connection::from_socket(theirs).expect("connected");
        let queue = conn.new_event_queue::<Client>();
        conn.display().get_registry(&queue.handle(), ());
        let mut program = Self {
            conn,
            queue,
            client: Client::default(),
        };
        program.turn(display, state);
        program.turn(display, state);
        program
    }

    /// Everything said both ways.
    fn turn(&mut self, display: &mut Display<Solium>, state: &mut Solium) {
        for _ in 0..3 {
            let _ = self.conn.flush();
            display.dispatch_clients(state).expect("served");
            display.flush_clients().expect("flushed");
            if let Some(read) = self.conn.prepare_read() {
                let _ = read.read();
            }
            let _ = self.queue.dispatch_pending(&mut self.client);
        }
    }

    fn control(&mut self) -> ZwlrGammaControlV1 {
        let output = self.client.output.as_ref().expect("the monitor");
        self.client
            .manager
            .as_ref()
            .expect("the manager")
            .get_gamma_control(output, &self.queue.handle(), ())
    }
}

/// A monitor called `DP-1`, as clients see one.
fn monitor(display: &Display<Solium>) -> Output {
    let output = Output::new(
        "DP-1".to_owned(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "solium".to_owned(),
            model: "gamma".to_owned(),
        },
    );
    output.create_global::<Solium>(&display.handle());
    output
}

fn table(size: u16) -> std::fs::File {
    use std::io::Write as _;
    let mut file = tempfile();
    for value in 0..size * 3 {
        file.write_all(&value.to_ne_bytes()).expect("written");
    }
    file
}

fn stage() -> (Display<Solium>, Solium, Output) {
    let display = Display::<Solium>::new().expect("a display");
    let state = Solium::new(display.handle());
    let output = monitor(&display);
    (display, state, output)
}

/// **A monitor with no table says so at once**, and one that is turned off
/// or unplugged ends the control it had; a program that waits for a size
/// that never comes is not left waiting.
#[test]
fn a_monitor_with_no_table_fails_its_client() {
    let (mut display, mut state, _output) = stage();
    let mut program = Program::new(&mut display, &mut state);
    let _refused = program.control();
    program.turn(&mut display, &mut state);
    assert_eq!((program.client.failed, program.client.sizes.len()), (1, 0));

    state
        .gamma
        .lit("DP-1", Some(Hardware { size: 4, hdr: None }));
    let _held = program.control();
    program.turn(&mut display, &mut state);
    assert_eq!(program.client.sizes, [4]);
    // The same monitor lit again is no news.
    state.gamma.lit(
        "DP-1",
        Some(Hardware {
            size: 4,
            hdr: Some(203.0),
        }),
    );
    program.turn(&mut display, &mut state);
    assert_eq!(program.client.failed, 1);
    state.gamma.lit("DP-1", None);
    program.turn(&mut display, &mut state);
    assert_eq!(program.client.failed, 2);
    assert!(state.gamma.plain());
}

/// **A program's table is the whole table**: Solium's own night light leaves
/// the monitor to it, and has it back when the program goes.
#[test]
fn a_clients_table_stands_in_for_the_night_light() {
    let (mut display, mut state, _output) = stage();
    state
        .gamma
        .lit("DP-1", Some(Hardware { size: 4, hdr: None }));
    state.gamma.night.configure(Settings {
        enabled: true,
        ..Settings::default()
    });
    state.gamma.settle(std::time::Duration::from_secs(1), || 0);
    assert!(matches!(state.gamma.wanted("DP-1"), Table::Warm { .. }));

    let mut program = Program::new(&mut display, &mut state);
    let control = program.control();
    program.turn(&mut display, &mut state);
    // Held, and no table set yet: as it was, rather than cold for a moment.
    assert!(matches!(state.gamma.wanted("DP-1"), Table::Warm { .. }));
    assert_eq!(state.gamma.held().collect::<Vec<_>>(), ["DP-1"]);
    let file = table(4);
    control.set_gamma(file.as_fd());
    program.turn(&mut display, &mut state);
    let Table::Client { ramp, hdr: None } = state.gamma.wanted("DP-1") else {
        panic!("{:?}", state.gamma.wanted("DP-1"));
    };
    assert_eq!(ramp.0, (0..12).collect::<Vec<u16>>());

    // A second program is refused, and changes nothing of the first's.
    let mut second = Program::new(&mut display, &mut state);
    let _refused = second.control();
    second.turn(&mut display, &mut state);
    assert_eq!(second.client.failed, 1);

    control.destroy();
    program.turn(&mut display, &mut state);
    assert!(matches!(state.gamma.wanted("DP-1"), Table::Warm { .. }));
    assert_eq!(state.gamma.held().count(), 0);

    // And one that just dies leaves nothing behind either.
    let held = second.control();
    held.set_gamma(table(4).as_fd());
    second.turn(&mut display, &mut state);
    assert!(matches!(state.gamma.wanted("DP-1"), Table::Client { .. }));
    drop((held, second));
    display.dispatch_clients(&mut state).expect("served");
    display.flush_clients().expect("flushed");
    assert!(matches!(state.gamma.wanted("DP-1"), Table::Warm { .. }));
}
