//! A Wayland client that asks the compositor questions and prints the answers.
//!
//! Solium cannot test its own protocol support from the inside, and "the global
//! is advertised" is a different claim from "a client that uses it gets the
//! right answers back". The difference has been the whole story of a week of
//! protocol work: a cursor that was advertised and invisible, a relative
//! pointer that was advertised and correct, a lock that was granted too early
//! to be heard.
//!
//! Real applications were borrowed for that verification — Firefox's own
//! `WAYLAND_DEBUG` log is a fine oracle — and it works right up until no
//! installed application happens to use the protocol you just added. Firefox
//! never binds `wp_presentation`, so nothing on this machine could tell whether
//! presentation feedback worked at all. This is that gap, filled.
//!
//!     cargo run -p wl-probe
//!
//! It maps one small window, waits for a few frames, and reports what came
//! back. Exit status is zero only if every check passed, so it can be a gate.

use std::os::unix::io::{AsFd as _, AsRawFd as _};
use std::time::Duration;

mod crop;
mod dmabuf;
mod gpu;
mod outputs;
mod pacing;
mod pixels;
mod toplevels;

use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_compositor::WlCompositor,
    wl_keyboard::{self, WlKeyboard},
    wl_output::{self, WlOutput},
    wl_pointer::{self, WlPointer},
    wl_registry,
    wl_seat::WlSeat,
    wl_shm,
    wl_shm_pool::WlShmPool,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use wayland_protocols::wp::idle_inhibit::zv1::client::{
    zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
};
use wayland_protocols::wp::presentation_time::client::{
    wp_presentation::{self, WpPresentation},
    wp_presentation_feedback::{self, WpPresentationFeedback},
};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
    zxdg_toplevel_decoration_v1::{self, Mode as DecorationMode, ZxdgToplevelDecorationV1},
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup::XdgPopup,
    xdg_positioner::{self, XdgPositioner},
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::XdgToplevel,
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

/// How tall a probe bar is, and how much of the screen it reserves.
const BAR: i32 = 48;

/// How many frames to ask about before reporting.
const FRAMES: usize = 5;

#[derive(Default)]
struct Probe {
    /// Every global the compositor advertised, with its version.
    globals: Vec<(String, u32)>,
    compositor: Option<WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<XdgWmBase>,
    layer_shell: Option<ZwlrLayerShellV1>,
    /// `ext_background_effect_manager_v1`, for `WL_PROBE_BLUR` (#78).
    background_effect: Option<
        wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
    >,
    screencopy: Option<ZwlrScreencopyManagerV1>,
    session_lock: Option<ExtSessionLockManagerV1>,
    idle_notifier: Option<ExtIdleNotifierV1>,
    idle_inhibit: Option<ZwpIdleInhibitManagerV1>,
    /// Every `idled`/`resumed` in order, so a check can assert on the
    /// *sequence* and not just the final state -- "it went idle, came back and
    /// went idle again" is the claim, and only the sequence carries it.
    idle_events: Vec<&'static str>,
    seat: Option<WlSeat>,
    /// The layouts named in the keymap the compositor sent, in order, and
    /// which one is active. The only way a client can find out: the keymap
    /// arrives as a file descriptor and nothing else describes it.
    layouts: Vec<String>,
    active_layout: Option<u32>,
    repeat: Option<(i32, i32)>,
    /// Where the compositor said the pointer was, in the surface's own
    /// coordinates. The one number a client cannot check any other way: a
    /// compositor that reports the wrong place has buttons that miss.
    pointer_at: Vec<(f64, f64)>,
    /// Whether the compositor said the session is locked, and whether it
    /// refused. Exactly one of these is the answer to "did the lock take".
    locked: bool,
    lock_refused: bool,
    /// Each lock surface the compositor configured, by output name and size.
    lock_surfaces: Vec<(String, u32, u32)>,
    decorations: Option<ZxdgDecorationManagerV1>,
    presentation: Option<WpPresentation>,
    /// `wp_fifo_manager_v1` and `wp_commit_timing_manager_v1`, for
    /// `pacing.rs` (#76).
    fifo: Option<wayland_protocols::wp::fifo::v1::client::wp_fifo_manager_v1::WpFifoManagerV1>,
    commit_timing: Option<
        wayland_protocols::wp::commit_timing::v1::client::wp_commit_timing_manager_v1::WpCommitTimingManagerV1,
    >,
    /// What a capture told us to allocate, and how it went.
    shot: Option<Shot>,
    /// The bars, kept alive past the layer check.
    ///
    /// Not tidiness: the capture check looks for one of them in the top rows
    /// of the image, which is the only way a client can tell an upside-down
    /// screenshot from a right-way-up one. Dropped at the end of `main` with
    /// everything else.
    bars_alive: Vec<(WlSurface, ZwlrLayerSurfaceV1)>,
    /// Every output, in the order advertised: the proxy, its name, and the
    /// size of its current mode.
    outputs: Vec<Screen>,
    /// The size each layer surface was configured to, by the output it named.
    bars: Vec<(String, u32, u32)>,
    /// The clock id the compositor says its timestamps are on.
    clock: Option<u32>,
    surface: Option<WlSurface>,
    configured: bool,
    /// One entry per frame the compositor said it had presented.
    presented: Vec<Presented>,
    discarded: usize,
}

/// A screen capture in progress.
#[derive(Debug, Default)]
struct Shot {
    /// From the `buffer` event: what to allocate.
    format: Option<u32>,
    width: u32,
    height: u32,
    stride: u32,
    /// Whether the compositor finished describing the buffer.
    described: bool,
    /// Whether it said the copy is done, and whether it gave up.
    ready: bool,
    failed: bool,
    /// The flags it reported, `Y_INVERT` among them.
    flags: u32,
}

/// One `wl_output`, as a client learns about it.
#[derive(Debug)]
struct Screen {
    output: WlOutput,
    /// From `wl_output.name`, which is version 4 — the connector name, and the
    /// same string `monitors` in the configuration uses.
    name: String,
    width: i32,
    height: i32,
    transform: u32,
    /// From `wl_output.scale`. Device pixels per logical one, as an integer —
    /// the protocol has no fractional form, and a compositor rounds up.
    scale: i32,
}

impl Screen {
    /// The monitor's size in *logical* pixels, which is what every protocol
    /// that positions anything speaks in.
    fn logical(&self) -> (i32, i32) {
        let scale = self.scale.max(1);
        let (w, h) = if self.transform % 2 == 1 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        (w / scale, h / scale)
    }
}

#[derive(Debug)]
struct Presented {
    /// Reassembled from the protocol's split seconds-hi/seconds-lo/nanos.
    when: Duration,
    refresh: Duration,
    sequence: u64,
    flags: u32,
}

impl Probe {
    fn has(&self, name: &str) -> bool {
        self.globals.iter().any(|(it, _)| it == name)
    }
}

#[cfg(test)]
mod tests {
    use super::layouts_in_keymap_text;

    #[test]
    fn fractional_fixture_bar_uses_upright_output_width() {
        for (transform, expected) in [
            (0, 1067),
            (1, 600),
            (2, 1067),
            (3, 600),
            (4, 1067),
            (5, 600),
            (6, 1067),
            (7, 600),
        ] {
            assert_eq!(
                super::fixture_logical_width(1600, 900, transform, 1.5),
                expected,
                "transform {transform}"
            );
        }
    }

    const TWO: &str = "\
xkb_keymap {
xkb_types \"complete\" {
\ttype \"ONE_LEVEL\" {
\t\tlevel_name[1]= \"Any\";
\t};
};
xkb_symbols \"pc_ua_us_2_inet(evdev)\" {
\tname[1]=\"Ukrainian\";
\tname[2]=\"English (Dvorak)\";
};
};";

    /// In group order, and a variant is simply part of the name -- which is
    /// the whole reason this reads the group names rather than the section's.
    #[test]
    fn layouts_in_group_order() {
        assert_eq!(
            layouts_in_keymap_text(TWO),
            ["Ukrainian", "English (Dvorak)"]
        );
    }

    /// `xkb_types` is full of `level_name[1]= "Any"`. A looser match reports
    /// the modifier levels as keyboard layouts, which is why the scan is
    /// confined to the symbols section.
    #[test]
    fn modifier_levels_are_not_layouts() {
        assert!(!layouts_in_keymap_text(TWO).iter().any(|it| it == "Any"));
    }

    #[test]
    fn a_keymap_that_names_nothing() {
        assert_eq!(
            layouts_in_keymap_text("xkb_keymap {};"),
            Vec::<String>::new()
        );
    }
}

fn main() {
    // The windows on `ext-foreign-toplevel-list-v1`, by the identifier a
    // capture of one names it by: `grim -T <identifier>` (#47).
    if std::env::var_os("WL_PROBE_TOPLEVELS").is_some() {
        if let Err(err) = toplevels::list() {
            eprintln!("wl-probe: the window list: {err}");
            std::process::exit(1);
        }
        return;
    }
    // The monitors as a program arranging them sees them, and an arrangement
    // proposed: `outputs.rs` (#51).
    if std::env::var_os("WL_PROBE_OUTPUTS").is_some()
        || std::env::var_os("WL_PROBE_ARRANGE").is_some()
    {
        if let Err(err) = outputs::run() {
            eprintln!("wl-probe: output management: {err}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::var_os("WL_PROBE_DMABUF").is_some() {
        if let Err(err) = dmabuf::check() {
            eprintln!("wl-probe: DMA-BUF feedback: {err}");
            std::process::exit(1);
        }
        return;
    }
    let connection = match Connection::connect_to_env() {
        Ok(connection) => connection,
        Err(err) => {
            eprintln!("wl-probe: no compositor to talk to: {err}");
            eprintln!("          set WAYLAND_DISPLAY to the socket Solium reported.");
            std::process::exit(2);
        }
    };
    let display = connection.display();
    let mut queue = connection.new_event_queue();
    let handle = queue.handle();
    display.get_registry(&handle, ());

    let mut probe = Probe::default();
    // Two roundtrips: the first brings the globals, the second whatever binding
    // them produced -- the presentation clock arrives that way.
    for _ in 0..2 {
        if let Err(err) = queue.roundtrip(&mut probe) {
            eprintln!("wl-probe: the compositor stopped talking: {err}");
            std::process::exit(2);
        }
    }

    // Two windows to look at: one the compositor decorates, one that says it
    // will decorate itself. Optionally one of them then asks for the screen.
    //
    // This exists because the things worth photographing here -- a
    // server-side frame beside a client-side one, and what entering fullscreen
    // looks like frame by frame -- need a client that will do exactly that on
    // cue. Real applications will not: Firefox attaches to whatever instance
    // is already running, and Electron takes half a minute to start and then
    // argues about Vulkan.
    if let Ok(hold) = std::env::var("WL_PROBE_WINDOWS") {
        let seconds: u64 = hold.trim().parse().unwrap_or(20);
        show_windows(&connection, &mut queue, &mut probe, seconds);
        return;
    }

    // A translucent panel that asks for what is behind it to be blurred
    // (#78), held up to be photographed: the blur region is two halves with a
    // gap between them, so a capture shows the blur cut to the region the
    // client named and not to the surface. `WL_PROBE_BLUR=<seconds>`.
    if let Ok(hold) = std::env::var("WL_PROBE_BLUR") {
        let seconds: u64 = hold.trim().parse().unwrap_or(20);
        if let Err(reason) = show_blur_panel(&connection, &mut queue, &mut probe, seconds) {
            eprintln!("wl-probe: {reason}");
            std::process::exit(1);
        }
        return;
    }

    // One window and a popup reaching past its bottom-right corner, in two
    // colours nothing else draws, held up to be photographed: what a menu over
    // a warped window looks like. `dev/present-check.sh`'s menu case.
    if let Ok(hold) = std::env::var("WL_PROBE_POPUP") {
        let seconds: u64 = hold.trim().parse().unwrap_or(20);
        show_popup(&connection, &mut queue, &mut probe, seconds);
        return;
    }

    // Watch for layout changes. Its own mode because it needs something else
    // to do the switching, and because it deliberately sits still.
    if let Ok(seconds) = std::env::var("WL_PROBE_KEYBOARD")
        && let Ok(seconds) = seconds.trim().parse::<u64>()
    {
        match watch_keyboard(&connection, &mut queue, &mut probe, seconds) {
            Ok(()) => return,
            Err(reason) => {
                eprintln!("wl-probe: {reason}");
                std::process::exit(1);
            }
        }
    }

    // Go idle, be held awake, go idle again. Not part of the ordinary run: it
    // deliberately does nothing for several seconds, and a gate that sits
    // still is a gate people stop running.
    if std::env::var_os("WL_PROBE_IDLE").is_some() {
        match watch_idle(&connection, &mut queue, &mut probe) {
            Ok(()) => return,
            Err(reason) => {
                eprintln!("wl-probe: {reason}");
                std::process::exit(1);
            }
        }
    }

    // Lock the session and hold it. Separate from the ordinary run rather than
    // part of it, because a check that locks the screen in the middle of a
    // gate is a check that locks the screen of whoever ran the gate.
    if let Ok(hold) = std::env::var("WL_PROBE_LOCK") {
        let seconds: u64 = hold.trim().parse().unwrap_or(10);
        match lock_the_session(&connection, &mut queue, &mut probe, seconds) {
            Ok(()) => return,
            Err(reason) => {
                eprintln!("wl-probe: {reason}");
                std::process::exit(1);
            }
        }
    }

    // A monitor captured on the GPU, as Sunshine captures one. See `gpu.rs`.
    if let Ok(name) = std::env::var("WL_PROBE_GPU") {
        if let Err(reason) = gpu::check(&connection, &name) {
            eprintln!("wl-probe: {reason}");
            std::process::exit(1);
        }
        return;
    }

    // Pixel-for-pixel region checks against a static hosted-scene fixture.
    if std::env::var_os("WL_PROBE_CROP").is_some() {
        if let Err(reason) = crop::check(&connection, &mut queue, &mut probe) {
            eprintln!("wl-probe: {reason}");
            std::process::exit(1);
        }
        return;
    }

    // Connect, learn what is there, and leave -- with no surface of any kind.
    //
    // This exists to be a client lifecycle with no window in it. `super+return`
    // in the soak both connects a client *and* maps a toplevel, so a leak that
    // tracks it cannot be attributed to either; churning this instead can. See
    // issue #33.
    if std::env::var_os("WL_PROBE_CONNECT_ONLY").is_some() {
        println!("connected, {} globals, leaving", probe.globals.len());
        return;
    }

    let mut failures = Vec::new();

    println!("globals: {}", probe.globals.len());
    for wanted in [
        "wl_compositor",
        "wl_shm",
        "xdg_wm_base",
        "wp_presentation",
        "wp_viewporter",
        "wp_fractional_scale_manager_v1",
        "xdg_activation_v1",
        "zwp_relative_pointer_manager_v1",
        "zwp_pointer_constraints_v1",
        "zwp_primary_selection_device_manager_v1",
        "zxdg_decoration_manager_v1",
        "zwlr_layer_shell_v1",
        "zwlr_screencopy_manager_v1",
        "ext_session_lock_manager_v1",
        "ext_idle_notifier_v1",
        "zwp_idle_inhibit_manager_v1",
        "wp_fifo_manager_v1",
        "wp_commit_timing_manager_v1",
    ] {
        let version = probe
            .globals
            .iter()
            .find(|(it, _)| it == wanted)
            .map(|(_, version)| *version);
        match version {
            Some(version) => println!("  ok      {wanted} v{version}"),
            None => {
                println!("  MISSING {wanted}");
                failures.push(format!("{wanted} is not advertised"));
            }
        }
    }

    println!();
    match (probe.layouts.is_empty(), probe.repeat) {
        (true, _) => {
            println!("keyboard: the compositor sent no keymap");
            failures.push("no keymap arrived on wl_keyboard".to_owned());
        }
        (false, repeat) => {
            let active = probe.active_layout.unwrap_or(0) as usize;
            let named: Vec<String> = probe
                .layouts
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    if index == active {
                        format!("[{name}]")
                    } else {
                        name.clone()
                    }
                })
                .collect();
            println!("keyboard layouts: {}", named.join(" "));
            match repeat {
                Some((rate, delay)) => println!("keyboard repeat: {rate}/s after {delay}ms"),
                None => println!("keyboard repeat: never told (wl_seat below version 4)"),
            }
        }
    }

    println!();
    println!("outputs: {}", probe.outputs.len());
    for screen in &probe.outputs {
        let name = if screen.name.is_empty() {
            // Version 4 or nothing. A compositor that does not send a name
            // leaves a client unable to say which monitor it wants, which is
            // the whole of putting a bar on the right screen.
            "(no name — wl_output is below version 4)"
        } else {
            &screen.name
        };
        let (logical_width, logical_height) = screen.logical();
        if screen.scale > 1 {
            println!(
                "  {name}  {}x{} at {}x  ({logical_width}x{logical_height} logical)",
                screen.width, screen.height, screen.scale
            );
        } else {
            println!("  {name}  {}x{}", screen.width, screen.height);
        }
    }
    if probe.outputs.iter().any(|screen| screen.name.is_empty()) {
        failures.push("an output arrived with no name".to_owned());
    }

    // A bar, a dock or a wallpaper is a layer surface, and which monitor one
    // lands on cannot be checked from inside the compositor.
    if probe.has("zwlr_layer_shell_v1") {
        match anchor_a_bar(&connection, &mut queue, &mut probe) {
            Ok(()) => {}
            Err(reason) => failures.push(reason),
        }
    }

    // A screenshot, which is the one check that looks at what the compositor
    // actually drew rather than at what it said.
    if probe.has("zwlr_screencopy_manager_v1") {
        // The whole monitor, then a region straddling our own bar's bottom.
        // Its majority is the known nonzero bar, and its last rows are the
        // desktop: ignoring the offset leaves one flat bar colour. An arbitrary
        // interior crop can legitimately be mostly black wallpaper.
        for region in [None, Some((200, BAR - 8, 400, 15))] {
            match take_a_shot(&connection, &mut queue, &mut probe, region) {
                Ok(()) => {}
                Err(reason) => failures.push(reason),
            }
        }
    }

    // Presentation feedback needs a window on screen to be about, and so do
    // fifo and commit timing, which are checked by it: `pacing.rs`.
    if probe.has("wp_presentation") {
        match map_and_measure(&connection, &mut queue, &mut probe) {
            Ok(()) => {
                if probe.fifo.is_some()
                    && probe.commit_timing.is_some()
                    && let Err(reason) = pacing::check(&connection, &mut queue, &mut probe)
                {
                    failures.push(reason);
                }
            }
            Err(reason) => failures.push(reason),
        }
    }

    // Held up so the compositor's own picture can be looked at: an exclusive
    // zone is a claim about the *other* windows, and no client can see those.
    if let Ok(seconds) = std::env::var("WL_PROBE_HOLD")
        && let Ok(seconds) = seconds.trim().parse::<u64>()
    {
        println!();
        println!("holding the bars up for {seconds}s — capture the compositor now");
        let until = std::time::Instant::now() + Duration::from_secs(seconds);
        while std::time::Instant::now() < until {
            if queue.roundtrip(&mut probe).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Where the pointer was told it was, while it was over a bar. The bars
        // are anchored to the top of the screen at y 0, so with a click driven
        // to a known place these coordinates should be that place. Printed
        // rather than asserted because only the caller knows where it aimed.
        if probe.pointer_at.is_empty() {
            println!("the pointer never entered a bar");
        } else {
            let mut seen: Vec<String> = Vec::new();
            for (x, y) in &probe.pointer_at {
                let at = format!("{x:.0},{y:.0}");
                if !seen.contains(&at) {
                    seen.push(at);
                }
            }
            println!("pointer, in the bar's own coordinates: {}", seen.join("  "));
        }
    }

    println!();
    if failures.is_empty() {
        println!("wl-probe: everything asked for was answered");
    } else {
        for failure in &failures {
            println!("wl-probe: FAIL — {failure}");
        }
        std::process::exit(1);
    }
}

/// Map two windows -- one decorated by the compositor, one not -- and hold
/// them up to be looked at.
///
/// `WL_PROBE_WINDOWS=<seconds>` holds them; `WL_PROBE_FULLSCREEN=1` makes the
/// first one ask for the screen a second in, which is what makes the
/// transition photographable.
fn show_windows(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
    seconds: u64,
) {
    let handle = queue.handle();
    let (Some(compositor), Some(shm), Some(wm_base)) = (
        probe.compositor.clone(),
        probe.shm.clone(),
        probe.wm_base.clone(),
    ) else {
        eprintln!("wl-probe: the compositor would not hand over the basics");
        return;
    };

    let mut windows = Vec::new();
    for (index, own_frame) in [(0, false), (1, true)] {
        let surface = compositor.create_surface(&handle, ());
        let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg.get_toplevel(&handle, ());
        toplevel.set_title(if own_frame {
            "client-side — draws its own frame".to_owned()
        } else {
            "server-side — the compositor's frame".to_owned()
        });
        toplevel.set_app_id(format!("wl-probe-{index}"));

        // The half that matters: one of them tells the compositor it will
        // decorate itself, which is what an Electron or GTK application does.
        let decoration = probe.decorations.as_ref().map(|manager| {
            let decoration = manager.get_toplevel_decoration(&toplevel, &handle, ());
            decoration.set_mode(if own_frame {
                DecorationMode::ClientSide
            } else {
                DecorationMode::ServerSide
            });
            decoration
        });
        surface.commit();
        windows.push((surface, toplevel, decoration));
    }

    // Configured before anything is attached: a toplevel may not draw until it
    // has been told a size once.
    for _ in 0..60 {
        if settle(connection, queue, probe).is_err() {
            return;
        }
        if probe.configured {
            break;
        }
    }

    // Something with an obvious edge, so the frame around it is easy to see
    // and a size change is easy to measure.
    for (surface, _, _) in &windows {
        let buffer = solid_buffer(&shm, &handle, 520, 360);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, i32::MAX, i32::MAX);
        surface.commit();
    }
    for _ in 0..10 {
        let _ = settle(connection, queue, probe);
    }
    println!("two windows up: one server-side, one client-side");

    let fullscreen = std::env::var_os("WL_PROBE_FULLSCREEN").is_some();
    let until = std::time::Instant::now() + Duration::from_secs(seconds);
    let mut asked = false;
    let start = std::time::Instant::now();
    while std::time::Instant::now() < until {
        if fullscreen && !asked && start.elapsed() >= Duration::from_secs(1) {
            if let Some((_, toplevel, _)) = windows.first() {
                println!("asking for fullscreen");
                toplevel.set_fullscreen(None);
            }
            asked = true;
        }
        // Redraw whatever we were configured to, so a resize is honoured.
        if queue.roundtrip(probe).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// `WL_PROBE_POPUP=<seconds>`: a 520x360 toplevel in the window colour and a
/// 160x120 popup in the menu colour, anchored 20 px inside its bottom-right
/// corner so it reaches past it.
fn show_popup(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
    seconds: u64,
) {
    let handle = queue.handle();
    let (Some(compositor), Some(shm), Some(wm_base)) = (
        probe.compositor.clone(),
        probe.shm.clone(),
        probe.wm_base.clone(),
    ) else {
        eprintln!("wl-probe: the compositor would not hand over the basics");
        return;
    };
    let surface = compositor.create_surface(&handle, ());
    let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg.get_toplevel(&handle, ());
    toplevel.set_title("menu".to_owned());
    toplevel.set_app_id("wl-probe-popup".to_owned());
    surface.commit();
    for _ in 0..60 {
        if settle(connection, queue, probe).is_err() {
            return;
        }
        if probe.configured {
            break;
        }
    }
    let window = tinted_buffer(&shm, &handle, 520, 360, [0xc0, 0xa0, 0x20, 0xff]);
    surface.attach(Some(&window), 0, 0);
    surface.damage(0, 0, i32::MAX, i32::MAX);
    surface.commit();
    let _ = settle(connection, queue, probe);

    let menu = compositor.create_surface(&handle, ());
    let menu_xdg = wm_base.get_xdg_surface(&menu, &handle, ());
    let positioner = wm_base.create_positioner(&handle, ());
    positioner.set_size(160, 120);
    positioner.set_anchor_rect(500, 340, 1, 1);
    positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
    positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
    let _popup = menu_xdg.get_popup(Some(&xdg), &positioner, &handle, ());
    probe.configured = false;
    menu.commit();
    for _ in 0..60 {
        if settle(connection, queue, probe).is_err() {
            return;
        }
        if probe.configured {
            break;
        }
    }
    let colour = tinted_buffer(&shm, &handle, 160, 120, [0x40, 0x20, 0xd0, 0xff]);
    menu.attach(Some(&colour), 0, 0);
    menu.damage(0, 0, i32::MAX, i32::MAX);
    menu.commit();
    println!("a window and its menu are up");
    let until = std::time::Instant::now() + Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        if queue.roundtrip(probe).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// A 900×140 panel over the windows at the bottom of the screen, a dark tint
/// at a third opacity, its blur region its left and right 420 px with a 60 px
/// gap in the middle (#78).
fn show_blur_panel(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
    seconds: u64,
) -> Result<(), String> {
    let handle = queue.handle();
    let (Some(compositor), Some(shm), Some(layer_shell)) = (
        probe.compositor.clone(),
        probe.shm.clone(),
        probe.layer_shell.clone(),
    ) else {
        return Err("the compositor would not hand over a layer shell".to_owned());
    };
    let Some(manager) = probe.background_effect.clone() else {
        return Err("ext_background_effect_manager_v1 is not offered".to_owned());
    };
    let surface = compositor.create_surface(&handle, ());
    let panel = layer_shell.get_layer_surface(
        &surface,
        None,
        Layer::Top,
        "wl-probe-blur".to_owned(),
        &handle,
        "blur".to_owned(),
    );
    panel.set_anchor(Anchor::Bottom);
    panel.set_size(900, 140);
    panel.set_margin(0, 0, 80, 0);
    surface.commit();
    for _ in 0..50 {
        settle(connection, queue, probe)?;
        if probe.bars.iter().any(|(on, _, _)| on == "blur") {
            break;
        }
    }
    let effect = manager.get_background_effect(&surface, &handle, ());
    let region = compositor.create_region(&handle, ());
    region.add(0, 0, 420, 140);
    region.add(480, 0, 420, 140);
    effect.set_blur_region(Some(&region));
    // Premultiplied: a dark violet at a third.
    let buffer = tinted_buffer(&shm, &handle, 900, 140, [0x26, 0x12, 0x1c, 0x55]);
    surface.attach(Some(&buffer), 0, 0);
    surface.damage(0, 0, i32::MAX, i32::MAX);
    surface.commit();
    println!("a blurred panel is up");
    let until = std::time::Instant::now() + Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        if queue.roundtrip(probe).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

/// Ask for a screenshot, and look at it.
///
/// The only check here that examines what the compositor *drew* rather than
/// what it said. Every other one reads an event; this one reads pixels, which
/// is the difference between "the protocol answers" and "there is a desktop in
/// the buffer".
///
/// Nothing that speaks this protocol is installed on the machine this was
/// written on — no grim, no wf-recorder, no portal — so this is not a
/// convenience. It is the only oracle there is.
///
/// `WL_PROBE_SHOT=<path>` writes the capture out as a binary PPM, because
/// "some pixels were not zero" and "that is my desktop" are different claims
/// and only one of them can be checked by a program.
fn take_a_shot(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
    region: Option<(i32, i32, i32, i32)>,
) -> Result<(), String> {
    let Captured {
        width,
        height,
        stride,
        pixels,
        ..
    } = capture_output(connection, queue, probe, 0, region)?;
    let name = probe
        .outputs
        .first()
        .map_or("unknown", |screen| screen.name.as_str());
    // What the buffer *should* be: the whole monitor in device pixels, or the
    // region asked for scaled the same way. A wrong size here is a capture of
    // something other than what was asked for, and every check below would
    // pass on it.
    let scale = probe
        .outputs
        .first()
        .map_or(1, |screen| screen.scale.max(1));
    let expected = match region {
        None => u32::try_from(screen_pixels(probe)).unwrap_or(0),
        Some((_, _, w, _)) => u32::try_from(w.max(0) * scale).unwrap_or(0),
    };
    if width != expected {
        return Err(format!(
            "a capture of {name} is {width} wide, expected {expected} device pixels"
        ));
    }

    if let Ok(path) = std::env::var("WL_PROBE_SHOT") {
        write_ppm(&path, width, height, stride, &pixels);
        println!("  wrote {path}");
    }

    // Not all zeros. An unbound framebuffer reads back as nothing at all, and
    // that is the failure this catches -- but only that one: the compositor
    // clears to a dark grey, so "not black" is true of an empty desktop too.
    let lit = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0)
        .count();
    if lit * 2 <= (width * height) as usize {
        return Err(format!(
            "a capture of {name} came back mostly zeros -- the copy went somewhere else"
        ));
    }

    // More than one colour in it. A capture that is a single flat colour is
    // either an empty clear or a copy of the wrong thing, and both look fine
    // to the check above.
    let mut seen = std::collections::HashSet::new();
    for row in 0..height as usize {
        let start = row * stride as usize;
        for x in (0..width as usize).step_by(7) {
            let at = start + x * 4;
            if let Some(pixel) = pixels.get(at..at + 3) {
                seen.insert([pixel[0], pixel[1], pixel[2]]);
            }
        }
        if seen.len() > 8 {
            break;
        }
    }
    println!("  ok      {} distinct colours sampled", seen.len());
    if seen.len() < 2 {
        return Err(format!(
            "a capture of {name} is one flat colour -- nothing was drawn into it"
        ));
    }

    // And the right way up, or in the right place. A bar was anchored to the
    // *top* of this monitor a moment ago, so its colour belongs in the top
    // rows of a whole-output capture and in neither band of a capture that
    // starts below it.
    //
    // The first of those is a check that cannot be done any other way: an
    // upside-down screenshot is perfectly legible and reads as a compositor
    // bug rather than a row-order one, which is exactly how it happened here.
    // The second catches a region offset that was ignored, which would hand
    // back the top-left corner whatever was asked for.
    fn band(pixels: &[u8], width: u32, height: u32, stride: u32, from: usize) -> usize {
        let mut found = 0;
        for row in from..(from + 8).min(height as usize) {
            let start = row * stride as usize;
            for x in (0..width as usize).step_by(5) {
                let Some(pixel) = pixels.get(start + x * 4..start + x * 4 + 3) else {
                    continue;
                };
                // The bar is a solid mid-blue; the desktop behind it is
                // near-black and the windows a dark slate. Blue clearly
                // dominant is the test, not an exact value — the buffer is
                // BGRX, so blue is byte zero.
                if usize::from(pixel[0]) > usize::from(pixel[2]) + 40 {
                    found += 1;
                }
            }
        }
        found
    }
    let (top, bottom) = (
        band(&pixels, width, height, stride, 2),
        band(&pixels, width, height, stride, height as usize - 10),
    );
    println!("  ok      bar pixels: {top} near the top, {bottom} near the bottom");
    match region {
        None if top <= bottom => Err(format!(
            "a capture of {name} has the top-anchored bar at the bottom -- the rows are \
             upside down ({top} bar pixels at the top, {bottom} at the bottom)"
        )),
        // A region that starts below the bar must not contain it. If it does,
        // the offset was ignored and this is the top of the screen.
        Some((_, y, _, _)) if y > 64 && top > 0 => Err(format!(
            "a capture of {name} from y={y} contains the bar, which is at the top of the \
             screen -- the region offset was ignored"
        )),
        _ => Ok(()),
    }
}

/// A real client's screencopy buffer, including its row orientation.
struct Captured {
    width: u32,
    height: u32,
    stride: u32,
    flags: u32,
    pixels: Vec<u8>,
}

/// Shared transport for the default probe and the pixel comparison check.
fn capture_output(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
    output_index: usize,
    region: Option<(i32, i32, i32, i32)>,
) -> Result<Captured, String> {
    let handle = queue.handle();
    let (Some(shm), Some(screencopy)) = (probe.shm.clone(), probe.screencopy.clone()) else {
        return Err("zwlr_screencopy_manager_v1 is advertised and would not bind".to_owned());
    };
    let Some(screen) = probe.outputs.get(output_index) else {
        return Err("no outputs to capture".to_owned());
    };
    let (output, name, transform) = (screen.output.clone(), screen.name.clone(), screen.transform);

    println!();
    probe.shot = Some(Shot::default());
    // No cursor: a screenshot with somebody's mouse in it is the thing
    // `overlay_cursor` exists to let you avoid, and asking for it here would
    // make the pixel check depend on where the pointer happens to be.
    let frame = match region {
        None => screencopy.capture_output(0, &output, &handle, ()),
        Some((x, y, w, h)) => screencopy.capture_output_region(0, &output, x, y, w, h, &handle, ()),
    };

    for turn in 0..50 {
        if turn == 10 {
            eprintln!("wl-probe: still waiting to be told what buffer to allocate…");
        }
        settle(connection, queue, probe)?;
        if probe.shot.as_ref().is_some_and(|shot| shot.described) {
            break;
        }
    }

    let (format, width, height, stride) = {
        let shot = probe.shot.as_ref().ok_or("the capture vanished")?;
        if !shot.described {
            return Err("the compositor never said what buffer a capture needs".to_owned());
        }
        (
            shot.format.ok_or("a capture with no format")?,
            shot.width,
            shot.height,
            shot.stride,
        )
    };
    println!("capture of {name}: {width}x{height}, stride {stride}, format {format}");

    if width == 0 || height == 0 {
        return Err("a capture of nothing".to_owned());
    }
    if stride < width * 4 {
        return Err(format!(
            "a stride of {stride} cannot hold {width} pixels of four bytes"
        ));
    }
    // Optional guarded suballocation: offset, row padding and a second pool
    // region must survive a capture into this buffer unchanged.
    let guarded = std::env::var_os("WL_PROBE_SHM_LAYOUT").is_some();
    let offset = if guarded { 64 } else { 0 };
    let client_stride = stride + if guarded { 16 } else { 0 };
    let suffix = if guarded { 32 } else { 0 };
    let length = offset + (client_stride * height) as usize + suffix;
    let file = tempfile_rs();
    file.set_len(length as u64)
        .unwrap_or_else(|err| panic!("wl-probe: could not size the capture pool: {err}"));
    if guarded {
        use std::os::unix::fs::FileExt as _;
        file.write_all_at(&vec![0xa7; length], 0)
            .map_err(|e| e.to_string())?;
    }
    let pool = shm.create_pool(file.as_fd(), length as i32, &handle, ());
    let buffer = pool.create_buffer(
        offset as i32,
        width as i32,
        height as i32,
        client_stride as i32,
        wl_shm::Format::try_from(format).unwrap_or(wl_shm::Format::Xrgb8888),
        &handle,
        (),
    );

    frame.copy(&buffer);
    for turn in 0..100 {
        if turn == 20 {
            eprintln!("wl-probe: still waiting for the capture to be filled…");
        }
        settle(connection, queue, probe)?;
        let shot = probe.shot.as_ref().ok_or("the capture vanished")?;
        if shot.ready || shot.failed {
            break;
        }
    }

    let shot = probe.shot.as_ref().ok_or("the capture vanished")?;
    if shot.failed {
        return Err(format!("the compositor refused to capture {name}"));
    }
    if !shot.ready {
        return Err(format!(
            "asked for a capture of {name} and was never told it was done"
        ));
    }
    println!("  ok      filled, flags {:#04b}", shot.flags);

    // And now the part no event can tell us: is there a desktop in it?
    let pixels = std::fs::read(
        std::path::Path::new("/proc/self/fd").join(file.as_fd().as_raw_fd().to_string()),
    )
    .unwrap_or_default();
    let pixels = if pixels.len() >= length {
        pixels
    } else {
        // Reading back through /proc is a convenience, not a guarantee. Map
        // the pool instead if it did not work.
        return Err("could not read the capture back to look at it".to_owned());
    };

    if guarded {
        if pixels[..offset].iter().any(|v| *v != 0xa7)
            || pixels[length - suffix..].iter().any(|v| *v != 0xa7)
        {
            return Err("capture overwrote another region of the SHM pool".to_owned());
        }
        for row in 0..height as usize {
            let start = offset + row * client_stride as usize + width as usize * 4;
            let end = offset + (row + 1) * client_stride as usize;
            if pixels[start..end].iter().any(|v| *v != 0xa7) {
                return Err("capture overwrote row padding".to_owned());
            }
        }
        println!("  ok      nonzero SHM offset and row padding preserved");
    }
    let (width, height, stride, pixels) = pixels::normalise(
        &pixels[offset..],
        width,
        height,
        client_stride,
        shot.flags,
        transform,
    )?;

    let flags = 0;
    buffer.destroy();
    pool.destroy();
    frame.destroy();
    Ok(Captured {
        width,
        height,
        stride,
        flags,
        pixels,
    })
}

/// Upright logical width of a bar fixture at a fractional output scale.
fn fixture_logical_width(width: i32, height: i32, transform: u32, scale: f64) -> i32 {
    let upright_width = if transform % 2 == 1 { height } else { width };
    (f64::from(upright_width) / scale).ceil() as i32
}

/// The first output's width in device pixels.
fn screen_pixels(probe: &Probe) -> i32 {
    probe.outputs.first().map_or(0, |screen| {
        if screen.transform % 2 == 1 {
            screen.height
        } else {
            screen.width
        }
    })
}

/// Write a captured buffer out as a binary PPM, so a person can look at it.
fn write_ppm(path: &str, width: u32, height: u32, stride: u32, pixels: &[u8]) {
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    for row in 0..height as usize {
        let start = row * stride as usize;
        for x in 0..width as usize {
            let at = start + x * 4;
            // Xrgb8888 is little-endian BGRX in memory.
            let (Some(b), Some(g), Some(r)) =
                (pixels.get(at), pixels.get(at + 1), pixels.get(at + 2))
            else {
                return;
            };
            out.extend_from_slice(&[*r, *g, *b]);
        }
    }
    let _ = std::fs::write(path, out);
}

/// Anchor a bar to the top of every monitor and check where each one landed.
///
/// This is the dock question, and it is one a compositor cannot answer about
/// itself. A layer surface names the output it wants; if the compositor puts it
/// on a different monitor, the configure comes back with the wrong width, and
/// that is measurable from out here and from nowhere else.
///
/// The exclusive zone is the other half, and it is *not* checkable from a
/// client: it is a claim about where the compositor puts everybody else's
/// windows. `WL_PROBE_HOLD=<seconds>` keeps the bars up so the compositor's own
/// frame can be captured and looked at.
fn anchor_a_bar(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
) -> Result<(), String> {
    let handle = queue.handle();
    let (Some(compositor), Some(shm), Some(layer_shell)) = (
        probe.compositor.clone(),
        probe.shm.clone(),
        probe.layer_shell.clone(),
    ) else {
        return Err("zwlr_layer_shell_v1 is advertised and would not bind".to_owned());
    };
    if probe.outputs.is_empty() {
        return Err("no outputs to put a bar on".to_owned());
    }

    println!();
    // One monitor, when asked for. A bar on every screen cannot tell "each
    // monitor's own work area" from "every monitor's work area" — the picture
    // looks the same either way. One bar on one screen can.
    let only = std::env::var("WL_PROBE_BAR").ok();
    // The *logical* width, because that is what a layer surface is configured
    // in. Comparing against the mode said a bar on a 2x monitor had landed on
    // another monitor, which is what this check is for and was wrong about:
    // the compositor was right and the expectation was 1x-only.
    let screens: Vec<(WlOutput, String, i32)> = probe
        .outputs
        .iter()
        .filter(|screen| only.as_deref().is_none_or(|only| only == screen.name))
        .map(|screen| {
            let width = std::env::var("WL_PROBE_CROP_SCALE")
                .ok()
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|scale| scale.is_finite() && *scale > 0.0)
                .map_or_else(
                    || screen.logical().0,
                    |scale| {
                        fixture_logical_width(screen.width, screen.height, screen.transform, scale)
                    },
                );
            (screen.output.clone(), screen.name.clone(), width)
        })
        .collect();
    if screens.is_empty() {
        return Err(format!(
            "no output called {:?} — this compositor has {:?}",
            only.unwrap_or_default(),
            probe
                .outputs
                .iter()
                .map(|screen| screen.name.clone())
                .collect::<Vec<_>>()
        ));
    }

    let mut surfaces = Vec::new();
    for (output, name, _) in &screens {
        let surface = compositor.create_surface(&handle, ());
        // Named explicitly. A surface that names no output is put wherever the
        // compositor's primary monitor is, which is the right default and the
        // wrong thing to test with: it cannot tell a correct answer from a
        // coincidence.
        let bar = layer_shell.get_layer_surface(
            &surface,
            Some(output),
            Layer::Top,
            format!("wl-probe-bar-{name}"),
            &handle,
            name.clone(),
        );
        bar.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
        bar.set_size(0, BAR as u32);
        // The claim the rest of the desktop has to honour: this many pixels
        // off *this* monitor's work area, and no other monitor's.
        bar.set_exclusive_zone(BAR);
        surface.commit();
        surfaces.push((surface, bar, name.clone()));
    }

    for turn in 0..50 {
        if turn == 10 {
            eprintln!("wl-probe: still waiting for the bars to be configured…");
        }
        settle(connection, queue, probe)?;
        if probe.bars.len() >= screens.len() {
            break;
        }
    }

    // Configured, so they can be drawn. Something visible, because the point
    // of holding them up is to look at them.
    for (surface, _, _) in &surfaces {
        let buffer = solid_buffer(&shm, &handle, 3840, BAR);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, i32::MAX, i32::MAX);
        surface.commit();
    }
    settle(connection, queue, probe)?;

    let mut wrong = Vec::new();
    for (_, name, width) in &screens {
        match probe.bars.iter().find(|(on, _, _)| on == name) {
            Some((_, configured, height)) => {
                let ok = i64::from(*configured) == i64::from(*width);
                println!(
                    "  {} bar on {name}: configured {configured}x{height}, monitor is \
                     {width} logical wide",
                    if ok { "ok     " } else { "MISMATCH" }
                );
                if !ok {
                    // Anchored left and right, so the width it is given is the
                    // width of the monitor it is on. A different number means a
                    // different monitor.
                    wrong.push(format!(
                        "a bar that named {name} was configured {configured} wide, but {name} \
                         is {width} logical — it landed on another monitor"
                    ));
                }
                if i64::from(*height) != i64::from(BAR) {
                    wrong.push(format!(
                        "a bar on {name} asked for {BAR} tall and was configured {height}"
                    ));
                }
            }
            None => wrong.push(format!("a bar that named {name} was never configured")),
        }
    }

    // Held past this function: see `Probe::bars_alive`.
    probe
        .bars_alive
        .extend(surfaces.into_iter().map(|(surface, bar, _)| (surface, bar)));

    if let Some(first) = wrong.into_iter().next() {
        return Err(first);
    }
    Ok(())
}

/// Put a window up, ask about `FRAMES` frames, and check the answers.
fn map_and_measure(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
) -> Result<(), String> {
    let handle = queue.handle();
    let (Some(compositor), Some(shm), Some(wm_base), Some(presentation)) = (
        probe.compositor.clone(),
        probe.shm.clone(),
        probe.wm_base.clone(),
        probe.presentation.clone(),
    ) else {
        return Err("the compositor advertised globals it then refused to bind".to_owned());
    };

    println!();
    match probe.clock {
        // 1 is CLOCK_MONOTONIC. Anything else is legal but means every
        // timestamp below is on a clock this program is not reading.
        Some(1) => println!("presentation clock: 1 (CLOCK_MONOTONIC)"),
        Some(other) => println!("presentation clock: {other} — not CLOCK_MONOTONIC"),
        None => return Err("wp_presentation never said which clock it uses".to_owned()),
    }

    let surface = compositor.create_surface(&handle, ());
    let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg.get_toplevel(&handle, ());
    toplevel.set_title("wl-probe".to_owned());
    surface.commit();
    probe.surface = Some(surface.clone());

    // Wait to be configured before attaching anything: a client may not attach
    // a buffer until it has been told its size once.
    //
    // `roundtrip` and not `blocking_dispatch`. The latter waits for an event
    // that may never come, and a probe that hangs is worse than a probe that
    // reports nothing -- it takes the shell it was run from with it. A
    // roundtrip sends a sync and waits for its reply, so it returns as long as
    // the compositor is alive at all.
    for turn in 0..50 {
        // Only if it is taking unusually long. A compositor that configures
        // promptly should say nothing; one that never does should say what it
        // is waiting for rather than looking hung.
        if turn == 10 {
            eprintln!("wl-probe: still waiting to be configured…");
        }
        settle(connection, queue, probe)?;
        if probe.configured {
            break;
        }
    }
    if !probe.configured {
        return Err("the compositor never configured the window".to_owned());
    }

    let buffer = solid_buffer(&shm, &handle, 320, 200);

    for _ in 0..FRAMES {
        // Ask about *this* frame before committing it. The callback is
        // per-commit, which is the whole point: it answers about one frame.
        presentation.feedback(&surface, &handle, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, i32::MAX, i32::MAX);
        surface.commit();
        // Long enough for a compositor that only draws on damage to have drawn
        // and, on real hardware, for the page flip to have happened.
        for _ in 0..20 {
            settle(connection, queue, probe)?;
            if probe.presented.len() + probe.discarded >= FRAMES {
                break;
            }
        }
    }

    println!(
        "frames asked about: {FRAMES}   presented: {}   discarded: {}",
        probe.presented.len(),
        probe.discarded
    );
    for frame in &probe.presented {
        println!(
            "  at {:?}  refresh {:?}  seq {}  flags {:#04b}",
            frame.when, frame.refresh, frame.sequence, frame.flags
        );
    }

    if probe.presented.is_empty() {
        return Err(format!(
            "asked about {FRAMES} frames and was told about none — \
             the global is advertised and answers nothing"
        ));
    }

    // Timestamps must go forward. Out of order means the compositor is
    // reporting something other than when the frame was shown.
    let ordered = probe
        .presented
        .windows(2)
        .all(|pair| pair[1].when >= pair[0].when);
    if !ordered {
        return Err("presentation timestamps went backwards".to_owned());
    }

    // A monotonic timestamp near zero means it is being measured from this
    // process rather than from boot, which is the mistake that looks fine
    // locally and breaks anything comparing against its own clock.
    if let Some(first) = probe.presented.first()
        && probe.clock == Some(1)
        && first.when < Duration::from_secs(60)
    {
        return Err(format!(
            "the first timestamp is {:?}, which is not CLOCK_MONOTONIC \
             — that clock counts from boot",
            first.when
        ));
    }

    Ok(())
}

/// Flush, wait for the compositor to answer, dispatch whatever arrived.
///
/// Bounded by construction: the sync it sends is answered by any live
/// compositor, so this cannot wait forever on a compositor that has simply
/// stopped having anything to say.
fn settle(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
) -> Result<(), String> {
    connection.flush().ok();
    queue
        .roundtrip(probe)
        .map_err(|err| format!("the compositor stopped talking: {err}"))?;
    std::thread::sleep(Duration::from_millis(20));
    Ok(())
}

/// A buffer with something in it, so the compositor has a frame to present.
fn solid_buffer(
    shm: &wl_shm::WlShm,
    handle: &QueueHandle<Probe>,
    width: i32,
    height: i32,
) -> WlBuffer {
    // Opaque mid-blue, premultiplied — anything non-zero, so the compositor is
    // presenting a real frame rather than nothing.
    tinted_buffer(shm, handle, width, height, [0x80, 0x50, 0x20, 0xff])
}

/// The same, in a colour of the caller's choosing.
///
/// Worth the parameter because the whole point of some of these checks is
/// telling whose pixels are on screen: the lock screen has to be a colour
/// nothing else in the compositor draws, or a screenshot proves nothing.
fn tinted_buffer(
    shm: &wl_shm::WlShm,
    handle: &QueueHandle<Probe>,
    width: i32,
    height: i32,
    pixel: [u8; 4],
) -> WlBuffer {
    let stride = width * 4;
    let size = stride * height;
    let file = tempfile(size as usize, pixel);
    let pool = shm.create_pool(file.as_fd(), size, handle, ());
    pool.create_buffer(
        0,
        width,
        height,
        stride,
        wl_shm::Format::Argb8888,
        handle,
        (),
    )
}

/// An anonymous file of `size` bytes, filled with an opaque colour.
fn tempfile(size: usize, pixel: [u8; 4]) -> std::fs::File {
    use std::io::{Seek as _, Write as _};
    let mut file = tempfile_rs();
    let row: Vec<u8> = pixel.iter().copied().cycle().take(size).collect();
    file.write_all(&row).ok();
    file.flush().ok();
    file.seek(std::io::SeekFrom::Start(0)).ok();
    file
}

fn tempfile_rs() -> std::fs::File {
    // `O_TMPFILE` would be tidier; a named file in the runtime dir that is
    // unlinked immediately is portable and does the same thing.
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_owned());
    let path = format!("{dir}/wl-probe-{}", std::process::id());
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .unwrap_or_else(|err| panic!("wl-probe: could not make a buffer file: {err}"));
    std::fs::remove_file(&path).ok();
    file
}

/// Map a window, take focus, and report every layout change that arrives.
///
/// `WL_PROBE_KEYBOARD=<seconds>`. The compositor switching its own active
/// layout is one claim and the client being *told* is a different one, and
/// only the second matters -- a layout that changed and was not announced is a
/// keyboard that types the wrong letters. A client only hears about it through
/// `wl_keyboard.modifiers`, and only while it has focus, so this maps a window
/// first and holds it.
fn watch_keyboard(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
    seconds: u64,
) -> Result<(), String> {
    let handle = queue.handle();
    let (Some(compositor), Some(shm), Some(wm_base)) = (
        probe.compositor.clone(),
        probe.shm.clone(),
        probe.wm_base.clone(),
    ) else {
        return Err("no compositor, shm or xdg_wm_base".to_owned());
    };

    let surface = compositor.create_surface(&handle, ());
    let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg.get_toplevel(&handle, ());
    toplevel.set_title("wl-probe keyboard".to_owned());
    surface.commit();
    for _ in 0..50 {
        settle(connection, queue, probe)?;
        if probe.configured {
            break;
        }
    }
    let buffer = solid_buffer(&shm, &handle, 320, 200);
    surface.attach(Some(&buffer), 0, 0);
    surface.damage(0, 0, i32::MAX, i32::MAX);
    surface.commit();
    settle(connection, queue, probe)?;

    println!();
    println!("layouts: {}", probe.layouts.join(", "));
    let started = probe.active_layout;
    println!("active at the start: {:?}", started);
    println!("watching for {seconds}s — switch the layout now");

    let mut seen: Vec<u32> = started.into_iter().collect();
    let until = std::time::Instant::now() + Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        settle(connection, queue, probe)?;
        if let Some(active) = probe.active_layout
            && !seen.contains(&active)
        {
            let name = probe
                .layouts
                .get(active as usize)
                .cloned()
                .unwrap_or_else(|| format!("group {active}"));
            println!("told the active layout is now {active} ({name})");
            seen.push(active);
        }
        std::thread::sleep(Duration::from_millis(40));
    }

    toplevel.destroy();
    xdg.destroy();
    surface.destroy();
    if seen.len() < 2 {
        return Err(format!(
            "the active layout never changed as far as this client was told (saw {seen:?})"
        ));
    }
    Ok(())
}

/// Go idle, be held awake, and go idle again.
///
/// Run with `WL_PROBE_IDLE=1`. The two protocols this exercises are only
/// correct together, so it checks them together, as one sequence:
///
///   1. ask to be told after a short timeout, touch nothing, and be told;
///   2. take an inhibitor on a mapped window, and be told we are back;
///   3. hold it through more than the timeout, and be told nothing;
///   4. drop it, and be told again.
///
/// Steps 2 and 4 are the ones that matter. A compositor that advertises the
/// inhibitor and ignores it passes step 1 and step 3 looks identical to a
/// compositor whose timer simply stopped -- so the check is the whole
/// sequence, not any one event in it.
fn watch_idle(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
) -> Result<(), String> {
    let handle = queue.handle();
    let (Some(compositor), Some(shm), Some(wm_base), Some(notifier), Some(inhibit_manager)) = (
        probe.compositor.clone(),
        probe.shm.clone(),
        probe.wm_base.clone(),
        probe.idle_notifier.clone(),
        probe.idle_inhibit.clone(),
    ) else {
        return Err("the idle protocols are advertised and would not bind".to_owned());
    };
    let Some(seat) = probe.seat.clone() else {
        return Err("no wl_seat, so there is nothing to be idle on".to_owned());
    };

    // Short, because this runs in a gate. Long enough that one slow frame
    // cannot make the compositor look late.
    let timeout_ms: u32 = 700;
    let timeout = Duration::from_millis(u64::from(timeout_ms));

    println!();
    // A window first: an inhibitor applies while its surface is *visible*, so
    // a check that takes one on an unmapped surface is asking the compositor
    // to be wrong.
    let surface = compositor.create_surface(&handle, ());
    let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg.get_toplevel(&handle, ());
    toplevel.set_title("wl-probe idle".to_owned());
    surface.commit();
    for _ in 0..50 {
        settle(connection, queue, probe)?;
        if probe.configured {
            break;
        }
    }
    if !probe.configured {
        return Err("the compositor never configured the window".to_owned());
    }
    let buffer = solid_buffer(&shm, &handle, 320, 200);
    surface.attach(Some(&buffer), 0, 0);
    surface.damage(0, 0, i32::MAX, i32::MAX);
    surface.commit();
    settle(connection, queue, probe)?;

    let notification = notifier.get_idle_notification(timeout_ms, &seat, &handle, ());
    probe.idle_events.clear();

    let wait = |probe: &mut Probe,
                queue: &mut wayland_client::EventQueue<Probe>,
                want: usize,
                how_long: Duration|
     -> Result<(), String> {
        let until = std::time::Instant::now() + how_long;
        while std::time::Instant::now() < until && probe.idle_events.len() < want {
            settle(connection, queue, probe)?;
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    };

    // 1. Nobody is touching anything, so this should arrive.
    wait(probe, queue, 1, timeout * 4)?;
    if probe.idle_events.first() != Some(&"idled") {
        return Err(format!(
            "waited {}ms past a {timeout_ms}ms timeout and was never told the seat went idle \
             (events: {:?})",
            timeout.as_millis() * 4,
            probe.idle_events
        ));
    }
    println!("idled after {timeout_ms}ms with nobody at the keyboard");

    // 2. The veto. A player asks to stay awake, and the answer should be
    //    immediate -- inhibition is not "start the timer again", it is "you
    //    are not idle".
    let inhibitor = inhibit_manager.create_inhibitor(&surface, &handle, ());
    wait(probe, queue, 2, timeout * 2)?;
    if probe.idle_events.get(1) != Some(&"resumed") {
        return Err(format!(
            "an inhibitor was taken on a visible window and the seat stayed idle (events: {:?})",
            probe.idle_events
        ));
    }
    println!("resumed as soon as a visible window asked to stay awake");

    // 3. And it holds. This is the step that would catch an inhibitor the
    //    compositor accepted and then forgot about one frame later.
    wait(probe, queue, 3, timeout * 3)?;
    if probe.idle_events.len() != 2 {
        return Err(format!(
            "the inhibitor was held for {}ms and the seat went idle anyway (events: {:?})",
            timeout.as_millis() * 3,
            probe.idle_events
        ));
    }
    println!(
        "held awake for {}ms while the inhibitor was up",
        timeout.as_millis() * 3
    );

    // 4. And releasing it puts things back, rather than leaving the seat awake
    //    for good.
    inhibitor.destroy();
    wait(probe, queue, 3, timeout * 4)?;
    if probe.idle_events.get(2) != Some(&"idled") {
        return Err(format!(
            "the inhibitor was dropped and the seat never went idle again (events: {:?})",
            probe.idle_events
        ));
    }
    println!("idled again once the inhibitor was dropped");

    // 5. And an inhibitor stops counting behind a lock screen. A player left
    //    running would otherwise keep the machine awake all night showing a
    //    lock screen, which is what neither feature is for. Opt-in, because it
    //    locks the screen of whoever ran it.
    if std::env::var_os("WL_PROBE_IDLE_LOCK").is_some()
        && let Some(manager) = probe.session_lock.clone()
    {
        let inhibitor = inhibit_manager.create_inhibitor(&surface, &handle, ());
        wait(probe, queue, 4, timeout * 2)?;
        if probe.idle_events.get(3) != Some(&"resumed") {
            return Err(format!(
                "took an inhibitor again and the seat stayed idle (events: {:?})",
                probe.idle_events
            ));
        }

        let lock = manager.lock(&handle, ());
        settle(connection, queue, probe)?;
        if !probe.locked {
            return Err("the compositor did not confirm the lock".to_owned());
        }
        // The inhibitor is still held, and deliberately not touched. The
        // window behind the lock screen has not gone anywhere; it has stopped
        // being visible, and that is the whole claim.
        wait(probe, queue, 5, timeout * 4)?;
        let idled_behind_the_lock = probe.idle_events.get(4) == Some(&"idled");
        lock.unlock_and_destroy();
        inhibitor.destroy();
        connection.flush().ok();
        settle(connection, queue, probe)?;
        if !idled_behind_the_lock {
            return Err(format!(
                "a window kept holding the machine awake behind a lock screen (events: {:?})",
                probe.idle_events
            ));
        }
        println!("idled behind a lock screen even with the inhibitor still held");
    }

    // 6. And a window the compositor has moved off every screen stops holding
    //    the machine awake, which is what a workspace switch does to the
    //    windows it hides. The compositor has to do the moving, so this waits
    //    while something else -- `SOLIUM_TRIGGER_AT` with a workspace binding
    //    -- does it. See dev/README.md for the pair of commands.
    if let Ok(seconds) = std::env::var("WL_PROBE_IDLE_HIDDEN")
        && let Ok(seconds) = seconds.trim().parse::<u64>()
    {
        let inhibitor = inhibit_manager.create_inhibitor(&surface, &handle, ());
        let before = probe.idle_events.len();
        wait(probe, queue, before + 1, timeout * 2)?;
        if probe.idle_events.get(before) != Some(&"resumed") {
            return Err(format!(
                "took an inhibitor again and the seat stayed idle (events: {:?})",
                probe.idle_events
            ));
        }
        println!("holding an inhibitor for {seconds}s — hide this window now");
        wait(probe, queue, before + 2, Duration::from_secs(seconds))?;
        let idled_while_hidden = probe.idle_events.get(before + 1) == Some(&"idled");
        inhibitor.destroy();
        connection.flush().ok();
        if !idled_while_hidden {
            return Err(format!(
                "a window moved off every screen kept holding the machine awake \
                 (events: {:?})",
                probe.idle_events
            ));
        }
        println!("idled once the window was no longer on any screen");
    }

    notification.destroy();
    toplevel.destroy();
    xdg.destroy();
    surface.destroy();
    Ok(())
}

/// Lock the session, hold it, and let it go.
///
/// Run with `WL_PROBE_LOCK=<seconds>`. This is the only lock client on the
/// machine, and without one the protocol cannot be checked at all: the
/// compositor cannot lock itself, and every question worth asking about a lock
/// screen -- does the desktop stop being visible, do bindings stop firing,
/// does a monitor with no surface go blank rather than clear -- is a question
/// about what a *second* process can see.
///
/// It deliberately does not draw a password field. What it draws is a flat
/// colour, chosen to be nothing like the compositor's own backdrop, so a
/// screenshot answers "whose pixels are these" without anyone having to guess.
fn lock_the_session(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<Probe>,
    probe: &mut Probe,
    seconds: u64,
) -> Result<(), String> {
    let handle = queue.handle();
    let (Some(compositor), Some(shm), Some(manager)) = (
        probe.compositor.clone(),
        probe.shm.clone(),
        probe.session_lock.clone(),
    ) else {
        return Err("ext_session_lock_manager_v1 is not advertised".to_owned());
    };
    if probe.outputs.is_empty() {
        return Err("no outputs to lock".to_owned());
    }

    println!();
    let lock = manager.lock(&handle, ());
    settle(connection, queue, probe)?;
    if probe.lock_refused {
        return Err("the compositor refused the lock (finished)".to_owned());
    }
    if !probe.locked {
        return Err("the compositor neither confirmed nor refused the lock".to_owned());
    }
    println!("locked: the compositor confirmed before any surface existed");

    // One surface per monitor, and on purpose one *fewer* than that when asked.
    // A lock screen that covers the monitor it was told about and leaves the
    // other showing the desktop is the failure this protocol exists to
    // prevent, and it is invisible unless something deliberately declines to
    // cover a screen. `WL_PROBE_LOCK_SKIP=<name>` is that.
    let skip = std::env::var("WL_PROBE_LOCK_SKIP").ok();
    let screens: Vec<(WlOutput, String)> = probe
        .outputs
        .iter()
        .filter(|screen| skip.as_deref() != Some(screen.name.as_str()))
        .map(|screen| (screen.output.clone(), screen.name.clone()))
        .collect();

    let mut surfaces = Vec::new();
    for (output, name) in &screens {
        let surface = compositor.create_surface(&handle, ());
        let locked = lock.get_lock_surface(&surface, output, &handle, name.clone());
        // No commit yet. A lock surface may not attach a buffer before its
        // first configure, and the size to attach is in that configure.
        surfaces.push((surface, locked, name.clone()));
    }

    for turn in 0..50 {
        if turn == 10 {
            eprintln!("wl-probe: still waiting for the lock surfaces to be configured…");
        }
        settle(connection, queue, probe)?;
        if probe.lock_surfaces.len() >= screens.len() {
            break;
        }
    }
    if probe.lock_surfaces.len() < screens.len() {
        return Err(format!(
            "{} of {} lock surfaces were configured",
            probe.lock_surfaces.len(),
            screens.len()
        ));
    }

    for (surface, _, name) in &surfaces {
        let Some((width, height)) = probe
            .lock_surfaces
            .iter()
            .find(|(each, _, _)| each == name)
            .map(|(_, width, height)| (*width, *height))
        else {
            continue;
        };
        // Bright green, and nothing else in this compositor is bright green.
        let buffer = tinted_buffer(
            &shm,
            &handle,
            width as i32,
            height as i32,
            [0x20, 0xc0, 0x40, 0xff],
        );
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width as i32, height as i32);
        surface.commit();
        println!("lock surface on {name}: {width}x{height}");
    }
    if let Some(name) = skip.as_deref() {
        println!(
            "lock surface on {name}: none, deliberately — it should be blank, not the desktop"
        );
    }

    settle(connection, queue, probe)?;
    println!("holding the lock for {seconds}s — the desktop must not be visible anywhere");
    let until = std::time::Instant::now() + Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        settle(connection, queue, probe)?;
        std::thread::sleep(Duration::from_millis(80));
    }

    // The only legitimate way out. Destroying the lock object *without* this
    // must leave the session locked, which is the other half of the protocol
    // and is checked by `WL_PROBE_LOCK_ABANDON=1` below.
    if std::env::var_os("WL_PROBE_LOCK_ABANDON").is_some() {
        println!("leaving without unlocking — the session must stay locked and blank");
        connection.flush().ok();
        return Ok(());
    }
    lock.unlock_and_destroy();
    connection.flush().ok();
    queue
        .roundtrip(probe)
        .map_err(|err| format!("the compositor stopped talking: {err}"))?;
    println!("unlocked");
    Ok(())
}

impl Dispatch<ExtSessionLockV1, ()> for Probe {
    fn event(
        probe: &mut Self,
        _lock: &ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        _data: &(),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        match event {
            ext_session_lock_v1::Event::Locked => probe.locked = true,
            // Not an error to receive: it is how a compositor says another
            // client already holds the lock. It *is* an error to ignore --
            // after `finished` the session is not locked and never will be by
            // this client.
            ext_session_lock_v1::Event::Finished => probe.lock_refused = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtSessionLockSurfaceV1, String> for Probe {
    fn event(
        probe: &mut Self,
        surface: &ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        name: &String,
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            surface.ack_configure(serial);
            probe.lock_surfaces.retain(|(each, _, _)| each != name);
            probe.lock_surfaces.push((name.clone(), width, height));
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Probe {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        state.globals.push((interface.clone(), version));
        match interface.as_str() {
            "wl_compositor" => {
                state.compositor = Some(registry.bind(name, version.min(5), handle, ()));
            }
            "wl_shm" => state.shm = Some(registry.bind(name, 1, handle, ())),
            "xdg_wm_base" => state.wm_base = Some(registry.bind(name, version.min(6), handle, ())),
            // Version 4 for `wl_output.name`, which is the connector name and
            // the only way a client can say *which* monitor it means.
            "wl_output" => {
                let output: WlOutput = registry.bind(name, version.min(4), handle, ());
                state.outputs.push(Screen {
                    output,
                    name: String::new(),
                    width: 0,
                    height: 0,
                    transform: 0,
                    scale: 1,
                });
            }
            "zwlr_layer_shell_v1" => {
                state.layer_shell = Some(registry.bind(name, version.min(4), handle, ()));
            }
            "ext_background_effect_manager_v1" => {
                state.background_effect = Some(registry.bind(name, 1, handle, ()));
            }
            "zwlr_screencopy_manager_v1" => {
                state.screencopy = Some(registry.bind(name, version.min(3), handle, ()));
            }
            "ext_session_lock_manager_v1" => {
                state.session_lock = Some(registry.bind(name, version.min(1), handle, ()));
            }
            "ext_idle_notifier_v1" => {
                state.idle_notifier = Some(registry.bind(name, version.min(2), handle, ()));
            }
            "zwp_idle_inhibit_manager_v1" => {
                state.idle_inhibit = Some(registry.bind(name, version.min(1), handle, ()));
            }
            "wl_seat" => {
                let seat: WlSeat = registry.bind(name, version.min(5), handle, ());
                seat.get_pointer(handle, ());
                seat.get_keyboard(handle, ());
                state.seat = Some(seat);
            }
            "zxdg_decoration_manager_v1" => {
                state.decorations = Some(registry.bind(name, version.min(1), handle, ()));
            }
            "wp_presentation" => {
                state.presentation = Some(registry.bind(name, version.min(1), handle, ()));
            }
            "wp_fifo_manager_v1" => state.fifo = Some(registry.bind(name, 1, handle, ())),
            "wp_commit_timing_manager_v1" => {
                state.commit_timing = Some(registry.bind(name, 1, handle, ()));
            }
            _ => {}
        }
    }
}

impl Dispatch<WpPresentation, ()> for Probe {
    fn event(
        state: &mut Self,
        _: &WpPresentation,
        event: wp_presentation::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            state.clock = Some(clk_id);
        }
    }
}

impl Dispatch<WpPresentationFeedback, ()> for Probe {
    fn event(
        state: &mut Self,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                seq_hi,
                seq_lo,
                flags,
                ..
            } => {
                let seconds = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
                state.presented.push(Presented {
                    when: Duration::new(seconds, tv_nsec),
                    refresh: Duration::from_nanos(u64::from(refresh)),
                    sequence: (u64::from(seq_hi) << 32) | u64::from(seq_lo),
                    flags: u32::from(flags),
                });
            }
            wp_presentation_feedback::Event::Discarded => state.discarded += 1,
            _ => {}
        }
    }
}

impl Dispatch<XdgWmBase, ()> for Probe {
    fn event(
        _: &mut Self,
        base: &XdgWmBase,
        event: xdg_wm_base::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // A ping unanswered is a client the compositor is entitled to kill.
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for Probe {
    fn event(
        state: &mut Self,
        xdg: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg.ack_configure(serial);
            state.configured = true;
            if let Some(surface) = state.surface.as_ref() {
                surface.commit();
            }
        }
    }
}

delegate_noop!(Probe: ignore WlCompositor);
delegate_noop!(Probe: ignore wayland_client::protocol::wl_region::WlRegion);
delegate_noop!(Probe: ignore wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1);
delegate_noop!(Probe: ignore wayland_protocols::ext::background_effect::v1::client::ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1);
delegate_noop!(Probe: ignore WlSurface);
delegate_noop!(Probe: ignore wl_shm::WlShm);
delegate_noop!(Probe: ignore WlShmPool);
delegate_noop!(Probe: ignore WlBuffer);
delegate_noop!(Probe: ignore XdgToplevel);
delegate_noop!(Probe: ignore XdgPopup);
delegate_noop!(Probe: ignore XdgPositioner);
delegate_noop!(Probe: ignore ZwlrLayerShellV1);
delegate_noop!(Probe: ignore ZwlrScreencopyManagerV1);
delegate_noop!(Probe: ignore ExtSessionLockManagerV1);
delegate_noop!(Probe: ignore ExtIdleNotifierV1);
delegate_noop!(Probe: ignore ZwpIdleInhibitManagerV1);
delegate_noop!(Probe: ignore ZwpIdleInhibitorV1);

impl Dispatch<ExtIdleNotificationV1, ()> for Probe {
    fn event(
        probe: &mut Self,
        _notification: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _data: &(),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => probe.idle_events.push("idled"),
            ext_idle_notification_v1::Event::Resumed => probe.idle_events.push("resumed"),
            _ => {}
        }
    }
}
delegate_noop!(Probe: ignore WlSeat);
delegate_noop!(Probe: ignore wayland_protocols::wp::fifo::v1::client::wp_fifo_manager_v1::WpFifoManagerV1);
delegate_noop!(Probe: ignore wayland_protocols::wp::fifo::v1::client::wp_fifo_v1::WpFifoV1);
delegate_noop!(Probe: ignore wayland_protocols::wp::commit_timing::v1::client::wp_commit_timing_manager_v1::WpCommitTimingManagerV1);
delegate_noop!(Probe: ignore wayland_protocols::wp::commit_timing::v1::client::wp_commit_timer_v1::WpCommitTimerV1);

impl Dispatch<WlKeyboard, ()> for Probe {
    fn event(
        probe: &mut Self,
        _keyboard: &WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        match event {
            // The keymap is a file descriptor holding XKB text, and it is the
            // only place a client can learn what layouts it has. No event
            // names them, so the file has to be read and parsed -- which is
            // also the only way to check a compositor's keyboard
            // configuration from the outside.
            wl_keyboard::Event::Keymap { fd, size, .. } => {
                probe.layouts = layouts_in_keymap(fd, size as usize);
            }
            wl_keyboard::Event::Modifiers { group, .. } => probe.active_layout = Some(group),
            wl_keyboard::Event::RepeatInfo { rate, delay } => probe.repeat = Some((rate, delay)),
            _ => {}
        }
    }
}

/// Read the keymap the compositor sent and pull the layout names out of it.
///
/// XKB text names its layouts in the `xkb_symbols` section, as a `+`-joined
/// recipe like `pc+us+ua:2+inet(evdev)`. Parsing that is unlovely and it is
/// what the information is: there is no protocol event that says "you have
/// these two layouts", so every client that shows a layout indicator does
/// this or does without.
fn layouts_in_keymap(fd: std::os::fd::OwnedFd, size: usize) -> Vec<String> {
    // `read_at`, not `read`. The compositor's own file offset is wherever it
    // left it -- at the end, having just written the keymap -- and the fd
    // carries that offset with it, so a plain `read` returns zero bytes and
    // looks exactly like a compositor that sent nothing. The protocol tells
    // clients to mmap this, which is why every real toolkit works and this
    // did not; `read_at` is the same thing without a dependency.
    use std::os::unix::fs::FileExt as _;
    let file = std::fs::File::from(fd);
    let mut bytes = vec![0u8; size];
    let read = file.read_at(&mut bytes, 0).unwrap_or(0);
    let mut text = String::new();
    bytes.truncate(read);
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    text.push_str(&String::from_utf8_lossy(&bytes));

    // `WL_PROBE_KEYMAP=<path>` writes it out. A keymap is the compositor's
    // most opaque answer -- tens of thousands of lines behind a file
    // descriptor -- and "the layouts look right" is a different claim from
    // "here is what it sent".
    if let Ok(path) = std::env::var("WL_PROBE_KEYMAP")
        && std::fs::write(&path, &text).is_ok()
    {
        println!("keymap written to {path} ({} bytes)", text.len());
    }
    layouts_in_keymap_text(&text)
}

/// The layout names a keymap declares, in group order.
///
/// From the `name[N]="..."` lines inside the compiled `xkb_symbols` section,
/// which is the one place in a keymap that names layouts unambiguously and in
/// the language a person reads: `"Ukrainian"`, `"English (Dvorak)"`.
///
/// Two wrong turns are worth recording, because both looked right.
///
/// The section's own name is a recipe -- `pc_ua_us_2_inet(evdev)_group(alt_shift_toggle)`
/// -- and parsing it is a trap: the separator is `_`, the options' arguments
/// contain `_` themselves, the group index arrives as a bare token because
/// `us:2` is written `us_2`, and a layout with a variant (`us(dvorak)`) cannot
/// be told from an option (`inet(evdev)`) without a list of every option group
/// xkb has, which would rot.
///
/// The second was `name[Group1]=`, which is what `xkbcomp` writes and what
/// every example online shows. libxkbcommon writes `name[1]=`. The difference
/// is invisible until you read a keymap this compositor actually sent, which
/// is what `WL_PROBE_KEYMAP` is for.
///
/// Confined to the symbols section on purpose: `xkb_types` is full of
/// `level_name[1]= "Any"`, and a looser match reports the modifier levels as
/// keyboard layouts.
fn layouts_in_keymap_text(text: &str) -> Vec<String> {
    let mut layouts: Vec<(usize, String)> = Vec::new();
    let mut in_symbols = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("xkb_") {
            in_symbols = trimmed.starts_with("xkb_symbols");
            continue;
        }
        if !in_symbols {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("name[") else {
            continue;
        };
        let Some((index, rest)) = rest.split_once(']') else {
            continue;
        };
        let Ok(index) = index.parse::<usize>() else {
            continue;
        };
        let Some(name) = rest.split('"').nth(1) else {
            continue;
        };
        if !layouts.iter().any(|(seen, _)| *seen == index) {
            layouts.push((index, name.to_owned()));
        }
    }
    layouts.sort_by_key(|(index, _)| *index);
    layouts.into_iter().map(|(_, name)| name).collect()
}

impl Dispatch<WlPointer, ()> for Probe {
    fn event(
        probe: &mut Self,
        _pointer: &WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _connection: &Connection,
        _handle: &QueueHandle<Self>,
    ) {
        // `enter` and `motion` both carry the position *within the surface*,
        // and that is the only number here worth recording: the compositor
        // works in its own coordinates and has to subtract the surface's
        // corner to get this one. Subtracting the wrong corner is invisible
        // from inside the compositor and is a bar whose buttons all miss.
        match event {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                ..
            }
            | wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => probe.pointer_at.push((surface_x, surface_y)),
            _ => {}
        }
    }
}
delegate_noop!(Probe: ignore ZxdgDecorationManagerV1);

impl Dispatch<ZxdgToplevelDecorationV1, ()> for Probe {
    fn event(
        _state: &mut Self,
        _decoration: &ZxdgToplevelDecorationV1,
        event: zxdg_toplevel_decoration_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_toplevel_decoration_v1::Event::Configure { mode } = event {
            println!("  decoration mode: {mode:?}");
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for Probe {
    fn event(
        state: &mut Self,
        _frame: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(shot) = state.shot.as_mut() else {
            return;
        };
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                shot.format = Some(format.into());
                shot.width = width;
                shot.height = height;
                shot.stride = stride;
                // Version 3 sends `buffer_done`; older versions do not, so a
                // buffer event is enough on its own to start allocating.
                shot.described = true;
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => shot.described = true,
            zwlr_screencopy_frame_v1::Event::Flags { flags } => shot.flags = flags.into(),
            zwlr_screencopy_frame_v1::Event::Ready { .. } => shot.ready = true,
            zwlr_screencopy_frame_v1::Event::Failed => shot.failed = true,
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, ()> for Probe {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(screen) = state
            .outputs
            .iter_mut()
            .find(|screen| &screen.output == output)
        else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => screen.name = name,
            wl_output::Event::Geometry { transform, .. } => screen.transform = transform.into(),
            // The *current* mode, not every mode the monitor offers -- an
            // output sends one of these per mode it supports.
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) => {
                screen.width = width;
                screen.height = height;
            }
            wl_output::Event::Scale { factor } => screen.scale = factor,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, String> for Probe {
    fn event(
        state: &mut Self,
        bar: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        on: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                // Acknowledged before anything is attached: the protocol says
                // a surface may not draw until it has agreed a size, and a
                // compositor is within its rights to kill a client that does.
                bar.ack_configure(serial);
                state.bars.push((on.clone(), width, height));
            }
            zwlr_layer_surface_v1::Event::Closed => {
                eprintln!("wl-probe: the compositor closed the bar on {on}");
            }
            _ => {}
        }
    }
}
