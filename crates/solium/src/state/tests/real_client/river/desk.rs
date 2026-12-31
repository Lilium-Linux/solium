//! A river window manager and ordinary windows on one desk, for what river's
//! protocol promises one thing at a time: what it is told, in which order,
//! and what becomes of what it asks. It does nothing in a sequence but what
//! the test gives it to do.

use super::*;
use crate::pane::PaneId;
use smithay::backend::input::{ButtonState, KeyState};

const LEFT_BUTTON: u32 = 0x110;
/// Super and `t`, as xkb keycodes.
const SUPER: u32 = 133;
const T: u32 = 28;

struct Desk {
    display: Display<Solium>,
    state: Solium,
    river: Connected,
    conn: Connection,
    queue: wayland_client::EventQueue<Client>,
    client: Client,
    qh: QueueHandle<Client>,
    time: u64,
}

struct Opened {
    window: Window,
    pane: PaneId,
    toplevel: xdg_toplevel::XdgToplevel,
    surface: wl_surface::WlSurface,
}

impl Desk {
    fn new(screens: usize) -> Self {
        let mut display = Display::<Solium>::new().expect("creating a test wayland display");
        let mut state = Solium::new(display.handle());
        if screens == 2 {
            side_by_side(&mut state, "left-test");
        } else {
            one_screen(&mut state);
        }
        state.start_scripts(Some(Scripts::river_here().expect("the river bridge")));
        let mut river = connect_river(&mut display, &mut state);
        river.wm.quiet = true;
        settle(&mut display, &mut state, &mut river);
        let (conn, queue, client) = connect(&mut display, &mut state);
        let qh = queue.handle();
        let _pointer = client.seat_pointer(&qh);
        Self {
            display,
            state,
            river,
            conn,
            queue,
            client,
            qh,
            time: 1_000_000,
        }
    }

    /// The compositor, its clients and the window manager, until none has
    /// anything left to say.
    fn settle(&mut self) {
        settle(&mut self.display, &mut self.state, &mut self.river);
        self.state.sync_panes();
        pump(
            &mut self.display,
            &mut self.state,
            &self.conn,
            &self.qh,
            &mut self.queue,
            &mut self.client,
        );
        settle(&mut self.display, &mut self.state, &mut self.river);
    }

    /// A window 64 pixels square, told of and not decided on yet.
    fn open(&mut self) -> Opened {
        let (window, toplevel, surface) = open_surface(
            &mut self.display,
            &mut self.state,
            &self.conn,
            &self.client,
            &self.qh,
        );
        self.settle();
        let pane = self.state.panes.id_of(&window).expect("a pane");
        Opened {
            window,
            pane,
            toplevel,
            surface,
        }
    }

    /// One proposed 400 by 300 and put at (`x`, `y`).
    fn open_at(&mut self, x: i32, y: i32) -> Opened {
        let opened = self.open();
        self.ask(
            |wm, _| last(wm).window.propose_dimensions(400, 300),
            move |wm, _| last(wm).node.set_position(x, y),
        );
        commit_buffer(&self.client, &self.qh, &opened.surface, 400, 300);
        self.settle();
        opened
    }

    /// Have the window manager ask for a sequence, and do this in it.
    fn ask(
        &mut self,
        manage: impl FnOnce(&RiverWm, &QueueHandle<RiverWm>) + 'static,
        render: impl FnOnce(&RiverWm, &QueueHandle<RiverWm>) + 'static,
    ) {
        self.river.wm.managing.push(Box::new(manage));
        self.river.wm.rendering.push(Box::new(render));
        self.river.wm.manage_dirty();
        self.settle();
    }

    fn manage(&mut self, job: impl FnOnce(&RiverWm, &QueueHandle<RiverWm>) + 'static) {
        self.ask(job, |_, _| {});
    }

    fn render(&mut self, job: impl FnOnce(&RiverWm, &QueueHandle<RiverWm>) + 'static) {
        self.ask(|_, _| {}, job);
    }

    /// What the window manager was told since the last look, the sequences
    /// themselves left out.
    fn told(&mut self) -> Vec<String> {
        std::mem::take(&mut self.river.wm.log)
            .into_iter()
            .filter(|said| said != "manage")
            .collect()
    }

    /// And of those, the ones about this.
    fn told_of(&mut self, what: &str) -> Vec<String> {
        let mut told = self.told();
        told.retain(|said| said.contains(what));
        told
    }

    fn slot(&self, opened: &Opened) -> Rectangle<i32, Logical> {
        self.state
            .panes
            .get(opened.pane)
            .map(Pane::slot)
            .expect("the pane")
    }

    /// Whether the window is drawn, and not kept out of sight.
    fn shown(&self, opened: &Opened) -> bool {
        !crate::present::presented(self.state.panes.get(opened.pane).expect("the pane"))
    }

    fn at(&self) -> Point<f64, Logical> {
        self.state
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .unwrap_or_default()
    }

    /// The mouse moved to (`x`, `y`), and the pass it moved in ended.
    fn mouse(&mut self, x: f64, y: f64) {
        self.time += 8_000;
        let region = crate::monitor::union(&self.state.space).expect("a monitor");
        let by = Point::from((x, y)) - self.at();
        crate::synth::send_motion(&mut self.state, region, by, self.time);
        crate::input::operation::end_of_pass(&mut self.state);
        self.settle();
    }

    fn button(&mut self, pressed: bool) {
        self.time += 8_000;
        let region = crate::monitor::union(&self.state.space).expect("a monitor");
        let state = if pressed {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        };
        crate::synth::send_button(&mut self.state, region, LEFT_BUTTON, state, self.time);
        self.settle();
    }

    fn key(&mut self, code: u32, down: bool) {
        let state = if down {
            KeyState::Pressed
        } else {
            KeyState::Released
        };
        crate::input::key(&mut self.state, code.into(), state, 0);
        self.settle();
    }

    /// The code the window manager was hung up on with, and the interface.
    fn error(&mut self) -> Option<(u32, String)> {
        self.settle_river();
        self.river
            .conn
            .protocol_error()
            .map(|error| (error.code, error.object_interface))
    }

    fn settle_river(&mut self) {
        settle(&mut self.display, &mut self.state, &mut self.river);
    }

    fn lock(&mut self) {
        let locks = self.client.locks.clone().expect("a lock manager");
        let _lock = locks.lock(&self.qh, ());
        self.settle();
        assert!(self.state.lock.is_some(), "the session is locked");
        self.state.trigger_relayout();
        self.settle();
    }
}

fn last(wm: &RiverWm) -> &Tile {
    wm.tiles.last().expect("a window")
}

fn tile(wm: &RiverWm, at: usize) -> &Tile {
    wm.tiles.get(at).expect("the window")
}

fn size(w: i32, h: i32) -> Size<i32, Logical> {
    (w, h).into()
}

/// **Any client can bind river's globals, and only the window manager is
/// listened to**: another's request ends no session, stops nothing and
/// binds no key.
#[test]
fn only_the_window_manager_is_listened_to() {
    let mut desk = Desk::new(1);
    let mut other = connect_river(&mut desk.display, &mut desk.state);
    settle(&mut desk.display, &mut desk.state, &mut other);
    assert!(other.wm.unavailable);
    let manager = other.wm.manager.clone().expect("it bound the global");
    manager.exit_session();
    manager.manage_finish();
    manager.stop();
    manager.destroy();
    settle(&mut desk.display, &mut desk.state, &mut other);
    assert!(desk.state.request.is_none(), "the session goes on");
    assert!(other.conn.protocol_error().is_none());

    // And the one that is bound still is.
    desk.told();
    let opened = desk.open_at(10, 20);
    assert_eq!(
        desk.slot(&opened),
        Rectangle::new((10, 20).into(), size(400, 300))
    );
}

/// **A window is drawn once the window manager has said how large it is to
/// be**, and until then nobody sees it where it is not going to be.
#[test]
fn a_new_window_is_drawn_once_a_size_was_proposed() {
    let mut desk = Desk::new(1);
    let opened = desk.open();
    desk.ask(|_, _| {}, |_, _| {});
    assert!(!desk.shown(&opened), "nothing was decided");
    desk.told();
    desk.manage(|wm, _| last(wm).window.propose_dimensions(0, 0));
    assert!(desk.shown(&opened));
    assert_eq!(desk.told_of("x"), ["0 64x64"], "at the size it chose");
}

/// **Every proposal is answered**, with the size there was already too: a
/// window manager may be waiting for it.
#[test]
fn a_proposal_of_the_size_it_has_is_answered() {
    let mut desk = Desk::new(1);
    desk.open_at(0, 0);
    desk.told();
    desk.manage(|wm, _| last(wm).window.propose_dimensions(400, 300));
    assert_eq!(desk.told_of("x"), ["0 400x300"]);
    desk.ask(|_, _| {}, |_, _| {});
    assert_eq!(desk.told_of("x"), Vec::<String>::new(), "and once");
}

/// **A size the application took in place of the proposed one is told**,
/// once, and it is not asked again: a terminal rounding down to its cells
/// would shrink a step with every answer.
#[test]
fn a_size_the_application_took_itself_is_told_once() {
    let mut desk = Desk::new(1);
    let opened = desk.open_at(0, 0);
    desk.manage(|wm, _| last(wm).window.propose_dimensions(800, 600));
    desk.told();
    let configures = desk.client.configures.len();
    commit_buffer(&desk.client, &desk.qh, &opened.surface, 795, 590);
    desk.settle();
    past_patience(&mut desk.state);
    desk.settle();
    assert_eq!(desk.told_of("x"), ["0 795x590"]);
    desk.manage(|wm, _| last(wm).window.propose_dimensions(800, 600));
    assert_eq!(
        desk.told_of("x"),
        ["0 795x590"],
        "the same proposal has the same answer"
    );
    assert_eq!(desk.client.configures.len(), configures, "asked once");
}

/// **Fullscreen is where the window manager says, and not turned round**:
/// out of it and into it in one sequence is into it, on another output it
/// moves there, its dimensions are the output's, and let out it is back in
/// the place it had.
#[test]
fn fullscreen_goes_to_the_output_named_and_comes_back() {
    let mut desk = Desk::new(2);
    let opened = desk.open_at(50, 60);
    let place = desk.slot(&opened);
    desk.told();
    let covers = |desk: &Desk| {
        let full = crate::state::window_states(&opened.window).fullscreen;
        let at = desk.state.real_geometry(&opened.window).expect("a place");
        (full, at.loc)
    };

    desk.manage(|wm, _| {
        let window = &last(wm).window;
        window.exit_fullscreen();
        window.fullscreen(wm.outputs.first().expect("an output"));
    });
    assert_eq!(covers(&desk), (true, (0, 0).into()));
    assert_eq!(desk.told_of("x"), ["0 1920x1080"]);

    desk.manage(|wm, _| {
        last(wm)
            .window
            .fullscreen(wm.outputs.get(1).expect("a second output"));
    });
    assert_eq!(covers(&desk), (true, (1920, 0).into()), "it moved there");

    desk.manage(|wm, _| {
        let window = &last(wm).window;
        window.exit_fullscreen();
        window.propose_dimensions(400, 300);
    });
    commit_buffer(&desk.client, &desk.qh, &opened.surface, 400, 300);
    desk.settle();
    past_patience(&mut desk.state);
    desk.settle();
    assert!(!crate::state::window_states(&opened.window).fullscreen);
    assert_eq!(desk.slot(&opened), place, "where it was put before");
    assert_eq!(
        desk.told_of("x").last().map(String::as_str),
        Some("0 400x300")
    );
}

/// **What an application asks is the window manager's to do**, and what it
/// does not do is not done.
#[test]
fn what_an_application_asks_is_told_and_left_to_the_window_manager() {
    let mut desk = Desk::new(1);
    let opened = desk.open_at(100, 100);
    desk.mouse(300.0, 200.0);
    desk.told();
    opened.toplevel.set_fullscreen(None);
    opened.toplevel.set_maximized();
    opened.toplevel.set_minimized();
    desk.settle();
    desk.settle();
    assert_eq!(
        desk.told_of("asks"),
        [
            "0 asks fullscreen false",
            "0 asks maximize",
            "0 asks minimize"
        ]
    );
    let states = crate::state::window_states(&opened.window);
    assert!(!states.fullscreen && !states.maximized && desk.shown(&opened));

    desk.button(true);
    let seat = desk.client.seat.clone().expect("a seat");
    let serial = desk.client.pressed_with.expect("a press");
    opened.toplevel._move(&seat, serial);
    opened
        .toplevel
        .resize(&seat, serial, xdg_toplevel::ResizeEdge::TopLeft);
    desk.settle();
    desk.settle();
    assert_eq!(desk.told_of("asks"), ["0 asks move", "0 asks resize 5"]);
    desk.button(false);
}

/// **A window is dragged by a bound button**, as river's window managers
/// do it: pressed, an operation started, told the whole way in a sequence,
/// let go once, and ended. The window under the pointer hears none of it.
#[test]
fn a_window_is_dragged_by_a_bound_button() {
    let mut desk = Desk::new(1);
    let opened = desk.open_at(100, 100);
    desk.manage(|wm, qh| {
        let seat = wm.seat.as_ref().expect("a seat");
        seat.get_pointer_binding(LEFT_BUTTON, river_seat_v1::Modifiers::Mod4, qh, ())
            .enable();
    });
    desk.mouse(300.0, 200.0);
    desk.told();

    desk.key(SUPER, true);
    desk.river.wm.managing.push(Box::new(|wm, _| {
        wm.seat.as_ref().expect("a seat").op_start_pointer();
    }));
    desk.button(true);
    assert_eq!(desk.told(), ["button"]);

    desk.river.wm.log.clear();
    desk.mouse(300.3, 200.2);
    assert_eq!(
        desk.river.wm.log,
        Vec::<String>::new(),
        "less than a pixel is no reason for a sequence"
    );

    desk.river
        .wm
        .rendering
        .push(Box::new(|wm, _| last(wm).node.set_position(130, 120)));
    desk.mouse(330.0, 220.0);
    assert_eq!(desk.told(), ["pointer 330,220", "by 30,20"]);
    assert_eq!(
        desk.slot(&opened),
        Rectangle::new((130, 120).into(), size(400, 300))
    );

    desk.button(false);
    let told = desk.told();
    assert_eq!(told.iter().filter(|said| *said == "let go").count(), 1);
    assert!(told.contains(&"button up".to_owned()), "{told:?}");
    desk.key(SUPER, false);
    desk.manage(|wm, _| wm.seat.as_ref().expect("a seat").op_end());
    desk.mouse(340.0, 220.0);
    assert_eq!(desk.told_of("by "), Vec::<String>::new(), "it is over");
    assert_eq!(desk.client.buttons, [], "the window heard no click");
    assert!(
        desk.client.pointer_on.is_some(),
        "and has the pointer again"
    );
}

/// **A key is let go when it is let go**, not as it is pressed; another key
/// pressed meanwhile ends its repeating.
#[test]
fn a_key_is_told_let_go_when_it_is() {
    let mut desk = Desk::new(1);
    desk.key(SUPER, true);
    desk.key(T, true);
    assert_eq!(desk.told_of("key"), ["key"]);
    desk.manage(|wm, qh| {
        let seat = wm.seat.as_ref().expect("a seat");
        let bindings = wm.bindings.as_ref().expect("the bindings' global");
        bindings
            .get_xkb_binding(seat, 0x71, river_seat_v1::Modifiers::Mod4, qh, ())
            .enable();
    });
    // `q`, 24.
    desk.key(24, true);
    assert_eq!(desk.told(), ["stop repeat", "key"]);
    desk.key(24, false);
    desk.key(SUPER, false);
    assert_eq!(desk.told(), ["key up"]);
    desk.key(T, false);
    assert_eq!(desk.told(), ["key up"]);
}

/// **After `stop` the desktop is the compositor's**: no key is kept from a
/// window, one that was hidden is drawn, and nothing holds the order.
#[test]
fn a_window_manager_that_stops_leaves_nothing_behind() {
    let mut desk = Desk::new(1);
    let hidden = desk.open_at(0, 0);
    desk.open_at(100, 0);
    desk.render(|wm, _| {
        tile(wm, 0).window.hide();
        tile(wm, 0)
            .window
            .set_borders(river_window_v1::Edges::all(), 3, 0, 0, 0, u32::MAX);
    });
    assert!(!desk.shown(&hidden));
    assert_eq!(desk.state.stacking.len(), 2);
    let bound = |desk: &Desk| {
        desk.state
            .scripts
            .as_ref()
            .is_some_and(|scripts| scripts.has_binding("super+t"))
    };
    assert!(bound(&desk));

    desk.river.wm.manager.clone().expect("a manager").stop();
    desk.settle();
    assert!(!bound(&desk));
    assert!(desk.shown(&hidden));
    assert_eq!(desk.state.stacking, []);
    let pane = desk.state.panes.get(hidden.pane).expect("the pane");
    assert!(pane.shown_border().is_none());
}

/// **A window hidden by a window manager that died is drawn for the next**,
/// which knows nothing of its having been hidden.
#[test]
fn a_window_the_last_one_hid_is_drawn_for_the_next() {
    let mut desk = Desk::new(1);
    let opened = desk.open_at(0, 0);
    desk.render(|wm, _| last(wm).window.hide());
    assert!(!desk.shown(&opened), "the premise: it is hidden");
    desk.state
        .start_scripts(Some(Scripts::river_here().expect("another bridge")));
    assert!(!desk.shown(&opened), "the premise: and still is");
    desk.river = connect_river(&mut desk.display, &mut desk.state);
    desk.river.wm.quiet = true;
    desk.settle();
    assert!(desk.shown(&opened));
}

/// **One that hangs is noticed.** The bridge answers the compositor for it,
/// so it is the sequence that never ends which says so; and one that has
/// nothing to do is left alone however long that lasts.
#[test]
fn one_that_never_finishes_a_sequence_is_noticed() {
    let mut desk = Desk::new(1);
    let later = std::time::Instant::now() + Duration::from_secs(3600);
    let down = |desk: &mut Desk| {
        let scripts = desk.state.scripts.as_mut().expect("the bridge");
        scripts.stalled(later);
        scripts.down()
    };
    assert!(!down(&mut desk), "idle is not hung");
    desk.river.wm.stuck = true;
    desk.river.wm.manage_dirty();
    desk.settle_river();
    assert!(down(&mut desk));
    desk.display.flush_clients().expect("flushing");
    while desk
        .river
        .queue
        .blocking_dispatch(&mut desk.river.wm)
        .is_ok()
    {}
    assert_eq!(
        desk.river.conn.protocol_error().map(|error| error.code),
        Some(river_window_manager_v1::Error::Unresponsive as u32)
    );
}

/// **The lock is told with a sequence after it**, never in the middle of
/// one, and to one that comes while the session is locked.
#[test]
fn the_lock_is_told_before_a_sequence_and_to_one_that_comes_late() {
    let mut desk = Desk::new(1);
    desk.river.wm.log.clear();
    desk.lock();
    let log = std::mem::take(&mut desk.river.wm.log);
    let locked = log.iter().position(|said| said == "locked");
    assert!(
        locked.is_some_and(|at| log.get(at + 1).is_some_and(|next| next == "manage")),
        "{log:?}"
    );
    desk.state
        .start_scripts(Some(Scripts::river_here().expect("another bridge")));
    desk.river = connect_river(&mut desk.display, &mut desk.state);
    desk.settle_river();
    let log = &desk.river.wm.log;
    let place = |what: &str| log.iter().position(|said| said == what);
    assert!(place("locked").is_some() && place("locked") < place("manage"));
}

/// **A parent is told when it changes**, and not in every sequence.
#[test]
fn a_parent_is_told_once() {
    let mut desk = Desk::new(1);
    let parent = desk.open_at(0, 0);
    let dialog = desk.open();
    assert_eq!(desk.told_of("parent"), Vec::<String>::new(), "it has none");
    dialog.toplevel.set_parent(Some(&parent.toplevel));
    // Told with the next thing there is to tell.
    dialog.toplevel.set_title("a dialog".to_owned());
    dialog.surface.commit();
    desk.settle();
    assert_eq!(desk.told_of("parent"), ["1 parent Some(0)"]);
    for _ in 0..3 {
        desk.ask(|_, _| {}, |_, _| {});
    }
    assert_eq!(desk.told_of("parent"), Vec::<String>::new());
}

/// **The nodes' order is the windows'**, focused or moved whichever, and it
/// and the borders are there again after a reload, which river's window
/// manager is told nothing of.
#[test]
fn the_nodes_order_and_the_borders_are_the_windows() {
    let mut desk = Desk::new(1);
    let first = desk.open_at(0, 0);
    let second = desk.open_at(50, 50);
    let top = |desk: &Desk| {
        desk.state
            .window_under((200.0, 200.0).into())
            .map(|(window, _)| window)
    };
    assert_eq!(
        top(&desk),
        Some(second.window.clone()),
        "a new one is on top"
    );
    desk.manage(|wm, _| {
        let seat = wm.seat.as_ref().expect("a seat");
        seat.focus_window(&tile(wm, 0).window);
    });
    assert_eq!(desk.state.focused_window(), Some(first.window.clone()));
    assert_eq!(top(&desk), Some(second.window.clone()), "focus raises none");

    desk.render(|wm, _| {
        let (first, second) = (tile(wm, 0), tile(wm, 1));
        first.node.place_above(&second.node);
        first.node.place_above(&first.node);
        // Half-seen red, multiplied by its alpha as river has it.
        let half = u32::MAX / 2;
        first
            .window
            .set_borders(river_window_v1::Edges::Top, 3, half, 0, 0, half);
    });
    let holds = |desk: &Desk| {
        assert_eq!(top(desk), Some(first.window.clone()));
        let order = [&second, &first].map(|each| each.pane.get());
        assert_eq!(desk.state.stacking, order, "a click raises none either");
        let pane = desk.state.panes.get(first.pane).expect("the pane");
        let border = pane.shown_border().expect("a border");
        assert_eq!((border.widths.top, border.widths.left), (3, 0));
        let straight = [1.0, 0.0, 0.0, 0.5];
        let premultiplied = [0.5, 0.0, 0.0, 0.5];
        let near = |to: [f32; 4]| {
            border
                .colour
                .iter()
                .zip(to)
                .all(|(have, want)| (have - want).abs() < 1e-6)
        };
        assert!(near(straight) || near(premultiplied), "{:?}", border.colour);
    };
    holds(&desk);
    desk.state.reload();
    desk.settle();
    holds(&desk);

    desk.render(|wm, _| tile(wm, 1).node.place_top());
    desk.render(|wm, _| tile(wm, 1).node.place_below(&tile(wm, 0).node));
    holds(&desk);
}

/// **What bars leave of an output is told**, to one that asks, and again as
/// a bar comes: a window manager that knows only the whole of it lays its
/// windows out under the bar.
#[test]
fn what_bars_leave_of_an_output_is_told() {
    let mut desk = Desk::new(1);
    desk.manage(|wm, qh| {
        let shell = wm.layer_shell.as_ref().expect("the layer shell's global");
        let _ = shell.get_output(wm.outputs.first().expect("an output"), qh, ());
    });
    assert_eq!(desk.told_of("left"), ["left 1920x1080+0+0"]);
    let _bar = bar(
        &mut desk.display,
        &mut desk.state,
        &desk.conn,
        &desk.client,
        &desk.qh,
        40,
    );
    desk.settle();
    desk.state.trigger_monitors_changed();
    desk.settle();
    assert_eq!(desk.told_of("left"), ["left 1920x1040+0+40"]);
    desk.manage(|wm, qh| {
        let shell = wm.layer_shell.as_ref().expect("the layer shell's global");
        let _ = shell.get_output(wm.outputs.first().expect("an output"), qh, ());
    });
    assert_eq!(
        desk.error(),
        Some((0, "river_layer_shell_v1".to_owned())),
        "one for each output"
    );
}

/// **An output that goes and comes back is one new output**, and the object
/// of the old one, destroyed late, does not take the new one with it.
#[test]
fn an_output_that_comes_back_is_told_of_once() {
    let mut desk = Desk::new(2);
    let output = desk
        .state
        .space
        .outputs()
        .find(|output| output.name() == RIGHT_SCREEN)
        .cloned()
        .expect("the right monitor");
    let old = desk.river.wm.outputs.clone();
    desk.told();
    desk.state.space.unmap_output(&output);
    desk.state.trigger_monitors_changed();
    desk.settle();
    desk.state.space.map_output(&output, (1920, 0));
    desk.state.trigger_monitors_changed();
    desk.settle();
    for output in old {
        output.destroy();
    }
    desk.settle();
    desk.state.trigger_monitors_changed();
    desk.settle();
    assert_eq!(
        desk.told_of("output")
            .iter()
            .filter(|said| *said == "output")
            .count(),
        1
    );
}

/// **The window manager's mistakes are its protocol errors**, as on river.
#[test]
fn a_mistake_is_the_protocols_error() {
    type Mistake = fn(&RiverWm, &QueueHandle<RiverWm>);
    let mistakes: [(Mistake, u32, &str); 3] = [
        (
            |wm, qh| {
                let _ = last(wm).window.get_node(qh, ());
            },
            river_window_v1::Error::NodeExists as u32,
            "river_window_v1",
        ),
        (
            |wm, _| last(wm).window.propose_dimensions(-1, 10),
            river_window_v1::Error::InvalidDimensions as u32,
            "river_window_v1",
        ),
        (
            |wm, _| {
                last(wm)
                    .window
                    .set_borders(river_window_v1::Edges::Top, -1, 0, 0, 0, 0);
            },
            river_window_v1::Error::InvalidBorder as u32,
            "river_window_v1",
        ),
    ];
    for (mistake, code, interface) in mistakes {
        let mut desk = Desk::new(1);
        desk.open_at(0, 0);
        desk.river.wm.managing.push(Box::new(mistake));
        desk.river.wm.manage_dirty();
        assert_eq!(desk.error(), Some((code, interface.to_owned())));
    }
    // A size proposed with no sequence running.
    let mut desk = Desk::new(1);
    desk.open_at(0, 0);
    last(&desk.river.wm).window.propose_dimensions(10, 10);
    assert_eq!(
        desk.error(),
        Some((
            river_window_manager_v1::Error::SequenceOrder as u32,
            "river_window_manager_v1".to_owned()
        ))
    );
}

/// **An object it was told is unavailable is not the one it manages
/// with**: destroying it, as river says to, or a `stop` on it, leaves the
/// first as it was.
#[test]
fn a_second_manager_of_its_own_is_not_the_first() {
    let mut desk = Desk::new(1);
    let first = desk.river.wm.manager.clone().expect("the first");
    let qh = desk.river.queue.handle();
    desk.river.conn.display().get_registry(&qh, ());
    desk.settle();
    desk.settle();
    let second = desk.river.wm.manager.clone().expect("the second");
    assert_ne!(first, second, "the premise");
    assert!(desk.river.wm.unavailable);
    second.stop();
    second.destroy();
    desk.river.wm.manager = Some(first);
    desk.settle();
    let opened = desk.open_at(10, 20);
    assert_eq!(
        desk.slot(&opened),
        Rectangle::new((10, 20).into(), size(400, 300)),
        "it is listened to still"
    );
}

/// **An output that goes takes its fullscreen with it**, as if the window
/// manager had asked: the window is placed and sized as any other again.
#[test]
fn a_window_fullscreen_on_an_output_that_goes_is_out_of_it() {
    let mut desk = Desk::new(2);
    let opened = desk.open_at(50, 60);
    desk.manage(|wm, _| {
        last(wm)
            .window
            .fullscreen(wm.outputs.get(1).expect("a second output"));
    });
    assert!(crate::state::window_states(&opened.window).fullscreen);
    let output = desk
        .state
        .space
        .outputs()
        .find(|output| output.name() == RIGHT_SCREEN)
        .cloned()
        .expect("the right monitor");
    desk.state.space.unmap_output(&output);
    desk.state.trigger_monitors_changed();
    desk.settle();
    desk.told();
    desk.ask(
        |wm, _| last(wm).window.propose_dimensions(400, 300),
        |wm, _| last(wm).node.set_position(70, 80),
    );
    commit_buffer(&desk.client, &desk.qh, &opened.surface, 400, 300);
    desk.settle();
    past_patience(&mut desk.state);
    desk.settle();
    assert!(!crate::state::window_states(&opened.window).fullscreen);
    assert_eq!(
        desk.slot(&opened),
        Rectangle::new((70, 80).into(), size(400, 300))
    );
    assert!(desk.told_of("x").contains(&"0 400x300".to_owned()));
}

/// **The keyboard goes back to the window it was taken from**, however soon
/// it is asked for: what the window manager was told last may be older.
#[test]
fn the_keyboard_taken_and_given_back_is_given_back() {
    let mut desk = Desk::new(1);
    let opened = desk.open_at(0, 0);
    let focus = |wm: &RiverWm, _: &QueueHandle<RiverWm>| {
        let seat = wm.seat.as_ref().expect("a seat");
        seat.focus_window(&last(wm).window);
    };
    desk.manage(focus);
    assert_eq!(desk.state.focused_window(), Some(opened.window.clone()));
    desk.manage(|wm, _| wm.seat.as_ref().expect("a seat").clear_focus());
    assert_eq!(desk.state.focused_window(), None);
    desk.manage(focus);
    assert_eq!(desk.state.focused_window(), Some(opened.window));
}

/// **Let out of a fullscreen it was not in, a window has the size it had**:
/// a window manager that says so in every sequence is told nothing new.
#[test]
fn a_window_let_out_of_no_fullscreen_keeps_the_size_it_took() {
    let mut desk = Desk::new(1);
    let opened = desk.open_at(0, 0);
    desk.manage(|wm, _| last(wm).window.propose_dimensions(800, 600));
    commit_buffer(&desk.client, &desk.qh, &opened.surface, 795, 590);
    desk.settle();
    past_patience(&mut desk.state);
    desk.settle();
    assert_eq!(
        desk.told_of("x").last().map(String::as_str),
        Some("0 795x590"),
        "the premise"
    );
    desk.manage(|wm, _| last(wm).window.exit_fullscreen());
    assert_eq!(desk.told_of("x"), Vec::<String>::new());
}
