//! Running on the hardware: DRM output, libinput devices, a libseat session.
//!
//! The winit backend is for development — a window inside somebody else's
//! compositor. This is the one that makes Solium a session you can log into.
//!
//! Three pieces, and each exists to avoid needing root:
//!
//! * **libseat** takes the seat and opens the DRM and input devices on our
//!   behalf. A compositor that needs `sudo` is a compositor nobody should get
//!   used to running.
//! * **DRM** drives the display directly: connectors, modes, page flips paced
//!   by the vblank rather than by a timer.
//! * **libinput** provides real devices, and feeds the same `input::handle`
//!   seam the winit backend does — so the input profile, the bindings and the
//!   scripts do not know or care which backend is underneath.
//!
//! Switching away with Ctrl+Alt+F-something pauses the session: every device is
//! released and rendering stops until it comes back. Getting that wrong leaves
//! a black screen on return, which is the failure this file most needs to not
//! have.

use std::{
    collections::HashMap,
    os::fd::{AsFd, BorrowedFd},
    path::PathBuf,
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use smithay::{
    backend::{
        allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        drm::{
            DrmDevice, DrmDeviceFd, DrmDeviceNotifier, DrmEvent, DrmEventTime, DrmNode, NodeType,
            VrrSupport,
            compositor::{DrmCompositor, FrameFlags},
            exporter::gbm::GbmFramebufferExporter,
        },
        egl::{EGLContext, EGLDisplay, context::ContextPriority},
        input::{Event as _, InputEvent},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::gles::GlesRenderer,
        session::{Event as SessionEvent, Session as _, libseat::LibSeatSession},
        udev::{self, UdevBackend, UdevEvent},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, LoopSignal, Mode as Polled, PostAction,
            RegistrationToken,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        drm::control::{Device as _, Mode as DrmMode, ModeTypeFlags, connector, crtc},
        input::Libinput,
        rustix::fs::OFlags,
        wayland_server::Display,
    },
    utils::{DeviceFd, Logical, Rectangle, Transform},
    wayland::dmabuf::DmabufFeedbackBuilder,
};

use smithay::backend::allocator::format::FormatSet;
use smithay::reexports::{
    wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind as Presented,
    wayland_server::backend::GlobalId,
};

use crate::{
    power::{self, Lit, Step},
    render,
    script::Scripts,
    state::{ClientState, Request, Solium},
};

mod cards;
mod gamma;
mod hdr;

/// Each frame's user data is the lock it was built under, if any
/// ([`Solium::lock_frame`]): `frame_submitted` hands back the user data of the
/// frame whose flip has just completed, which is how the vblank knows whether
/// what reached the screen was the lock. See "When `locked` is sent" in
/// `lock.rs`.
type Compositor = DrmCompositor<
    GbmAllocator<DrmDeviceFd>,
    GbmFramebufferExporter<DrmDeviceFd>,
    Option<crate::lock::LockFrame>,
    DrmDeviceFd,
>;

/// List the graphics devices and their outputs, and exit.
///
/// Safe to run inside an existing session: it opens the card read-only and
/// takes no DRM master, so it answers "will this work here" without taking the
/// screen away from whatever is currently drawing on it.
pub(crate) fn probe() -> Result<()> {
    let seat = std::env::var("XDG_SEAT").unwrap_or_else(|_| "seat0".to_owned());
    let primary = udev::primary_gpu(&seat)
        .context("asking udev for the primary GPU")?
        .ok_or_else(|| anyhow!("no GPU on seat {seat}"))?;
    println!("seat        {seat}");
    println!("primary gpu {}", primary.display());
    let cards = udev::all_gpus(&seat).unwrap_or_default();
    for card in cards::all(&cards, std::path::Path::new("/sys/class/drm")) {
        println!(
            "  {} ({}){}{}",
            card.path.display(),
            card.driver,
            if card.connected.is_empty() { "" } else { ": " },
            card.connected.join(", ")
        );
    }

    // Deliberately *not* Smithay's `DrmDevice`: constructing one asks to become
    // DRM master, and on drop tries to restore modesetting state it never owned
    // — which prints a permission error that reads like a failure and is not.
    // Enumerating connectors needs neither, so the probe stays what it claims to
    // be: a read-only question, quiet inside a running session.
    let card = Card(
        std::fs::File::open(&primary).with_context(|| format!("opening {}", primary.display()))?,
    );

    let resources = card.resource_handles().context("reading DRM resources")?;
    for handle in resources.connectors() {
        let Ok(connector) = card.get_connector(*handle, false) else {
            continue;
        };
        let name = format!(
            "{}-{}",
            connector.interface().as_str(),
            connector.interface_id()
        );
        if connector.state() != connector::State::Connected {
            println!("  {name:<12} disconnected");
            continue;
        }
        let modes = connector.modes();
        let best = preferred_mode(&connector);
        // The dots per inch, and therefore the scale `auto` will choose. The
        // one number you need to decide whether to override it, and the one
        // thing a monitor's own menu never tells you.
        let (physical_width, physical_height) = connector.size().unwrap_or((0, 0));
        let density = match (best, physical_width) {
            (Some(mode), physical) if physical > 0 => {
                let scale = crate::monitor::automatic(
                    (
                        i32::try_from(physical).unwrap_or_default(),
                        i32::try_from(physical_height).unwrap_or_default(),
                    )
                        .into(),
                    (i32::from(mode.size().0), i32::from(mode.size().1)).into(),
                );
                format!(
                    ", {}x{}mm, {:.0} dpi, scale {scale}",
                    physical_width,
                    physical_height,
                    f64::from(mode.size().0) / (f64::from(physical_width) / 25.4),
                )
            }
            _ => ", no physical size reported, scale 1".to_owned(),
        };
        println!(
            "  {name:<12} connected, {} modes, best {}{density}",
            modes.len(),
            best.map_or_else(
                || "none".to_owned(),
                |mode| format!(
                    "{}x{}@{:.0}",
                    mode.size().0,
                    mode.size().1,
                    f64::from(mode.vrefresh())
                )
            ),
        );
        println!("    {}", State::said_by(&card, *handle));
        // Every mode it offers, in the form `mode` in the configuration takes,
        // because knowing what to write there is the whole reason to ask. One
        // line per resolution with its rates beside it: a monitor advertises
        // thirty-odd modes and most of them are the same handful of sizes.
        let mut sizes: Vec<(u16, u16)> = Vec::new();
        for mode in modes {
            if !sizes.contains(&mode.size()) {
                sizes.push(mode.size());
            }
        }
        for (width, height) in sizes {
            let mut rates: Vec<u32> = modes
                .iter()
                .filter(|mode| mode.size() == (width, height))
                .map(|mode| mode.vrefresh())
                .collect();
            rates.sort_unstable_by(|a, b| b.cmp(a));
            rates.dedup();
            let rates: Vec<String> = rates.iter().map(u32::to_string).collect();
            let flagged = modes.iter().any(|mode| {
                mode.size() == (width, height)
                    && mode.mode_type().contains(ModeTypeFlags::PREFERRED)
            });
            let preferred = if flagged { "  (preferred)" } else { "" };
            println!(
                "                 {width}x{height}@{}{preferred}",
                rates.join(", ")
            );
        }
    }
    Ok(())
}

/// How long one frame of an output lasts.
///
/// The refresh rate is in millihertz, so this is a period in nanoseconds, with
/// 60 Hz as the fallback for an output that does not say.
fn frame_interval(output: &Output) -> Duration {
    let refresh = output
        .current_mode()
        .map(|mode| mode.refresh)
        .filter(|refresh| *refresh > 0)
        .unwrap_or(60_000);
    Duration::from_nanos(1_000_000_000_000_u64 / u64::try_from(refresh).unwrap_or(60_000))
}

/// A DRM device opened only to be asked questions.
///
/// The `drm` traits are blanket-implemented for anything that can lend a file
/// descriptor, so this is the whole of what the probe needs.
struct Card(std::fs::File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl smithay::reexports::drm::Device for Card {}
impl smithay::reexports::drm::control::Device for Card {}

/// The mode a connector was asked for, or the best it offers.
///
/// Anything that cannot be satisfied warns and falls back to the automatic
/// choice: a configuration that asks for a mode the monitor does not have
/// should cost a line in the log, never a black screen.
fn chosen_mode(
    connector: &connector::Info,
    wanted: crate::monitor::Wanted,
    name: &str,
) -> Option<DrmMode> {
    use crate::monitor::Wanted;

    let (width, height, refresh) = match wanted {
        Wanted::Best => return preferred_mode(connector),
        Wanted::Preferred => {
            // The EDID's preferred flag taken literally, refresh rate and all.
            // For a monitor that is unstable at its highest rate, which is a
            // real thing and not something `Best` can know about.
            return connector
                .modes()
                .iter()
                .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
                .or_else(|| connector.modes().first())
                .copied();
        }
        Wanted::Widest => {
            // The largest area, and then the fastest at that size.
            let widest = connector
                .modes()
                .iter()
                .max_by_key(|mode| i64::from(mode.size().0) * i64::from(mode.size().1))?
                .size();
            return connector
                .modes()
                .iter()
                .filter(|mode| mode.size() == widest)
                .max_by_key(|mode| mode.vrefresh())
                .copied();
        }
        Wanted::Exact {
            width,
            height,
            refresh,
        } => (width, height, refresh),
    };

    let matching: Vec<&DrmMode> = connector
        .modes()
        .iter()
        .filter(|mode| i32::from(mode.size().0) == width && i32::from(mode.size().1) == height)
        .collect();

    let picked = match refresh {
        // Within one hertz: a 59.94 Hz mode is reported as 60, and asking for
        // 60 must find it.
        Some(refresh) => matching
            .iter()
            .find(|mode| {
                i32::try_from(mode.vrefresh())
                    .unwrap_or(0)
                    .abs_diff(refresh)
                    <= 1
            })
            .copied(),
        None => matching.iter().max_by_key(|mode| mode.vrefresh()).copied(),
    };

    match picked {
        Some(mode) => Some(*mode),
        None => {
            tracing::warn!(
                monitor = name,
                asked = format!(
                    "{width}x{height}{}",
                    refresh.map(|r| format!("@{r}")).unwrap_or_default()
                ),
                "this monitor has no such mode -- using its best instead; \
                 `solium --probe` lists how many it offers"
            );
            preferred_mode(connector)
        }
    }
}

/// The best mode a connector offers.
///
/// The EDID's preferred flag names a *resolution*, and usually pairs it with a
/// pedestrian refresh rate — a 260 Hz panel reports 2560x1440@60 as preferred.
/// Taking that literally would drive a fast display slowly and make every
/// animation in the compositor look worse than it is, so the highest refresh at
/// the preferred resolution wins.
fn preferred_mode(connector: &connector::Info) -> Option<DrmMode> {
    let modes = connector.modes();
    let preferred = modes
        .iter()
        .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
        .or_else(|| modes.first())?;

    modes
        .iter()
        .filter(|mode| mode.size() == preferred.size())
        .max_by_key(|mode| mode.vrefresh())
        .or(Some(preferred))
        .copied()
}

/// The hardware session. `place` says whether this is the user's graphical
/// session (`--tty --session`) or a start by hand (`--tty`); see `session.rs`.
pub(crate) fn run(place: crate::session::Place) -> Result<()> {
    let mut event_loop: EventLoop<'static, State> =
        EventLoop::try_new().context("creating the event loop")?;
    // First, so that a SIGTERM from logind at any point from here on stops
    // the loop, and the session ends through `Session::end` below. If the
    // loop cannot stop, the process still ends: see `signals.rs`.
    // `signals::tests::each_ending_signal_stops_the_loop`.
    let signals = crate::signals::listen(&event_loop.handle(), |state: &mut State| {
        state.signal.stop()
    });
    let display: Display<Solium> = Display::new().context("creating the wayland display")?;
    let display_handle = display.handle();

    // The session comes first: everything else is opened through it.
    let (session, notifier) = LibSeatSession::new().context("taking the seat")?;
    let seat_name = session.seat();
    tracing::info!(seat = seat_name, "session acquired");

    let mut solium = Solium::new(display_handle.clone());
    solium.compose.read();
    solium.socket_name = start_socket(&mut event_loop, display)?;
    crate::wm::link::set_wayland_socket(std::ffi::OsStr::new(&solium.socket_name));

    let loop_handle = event_loop.handle();
    solium.explicit_sync.sender = Some(crate::explicit_sync::install(
        &loop_handle,
        |state: &mut State| &mut state.solium,
    )?);
    let x11_coming = crate::xwayland::start(&loop_handle, &display_handle);

    let scripts = solium.first_scripts(crate::wm::Which::Chosen);
    // Here, with the configuration read and nothing drawn yet: every scene is
    // built after this, and one built undecided would start Qt on software.
    // See `qml::renderer::an_undecided_process_is_software`.
    let qml = scripts.as_ref().map(Scripts::qml).unwrap_or_default();
    crate::qml::renderer::decide(crate::qml::renderer::Entry::Tty, &qml);
    // How a GPU scene's buffer is sized, before any scene is built:
    // `qml.buffers` (`qml::buffers`), read here as the renderer is.
    crate::qml::buffers::configure(qml.buffers.unwrap_or_default());
    // Told once the configuration has said whether to, with the socket
    // already bound. See `session.rs` and its tests.
    let settings = scripts.as_ref().map(Scripts::session).unwrap_or_default();
    signals.stop_timeout(settings.stop_timeout);
    let gpu = settings.gpu.clone();
    solium.session = crate::session::Session::begin(
        settings,
        place,
        crate::dev::session_bus(),
        crate::session::wallet(),
    );
    solium.session.wayland(&solium.socket_name);
    if !x11_coming {
        solium.session.x11(None);
    }
    // Before the scripts, same as the session: `lock.before_sleep`'s default
    // (on) takes the inhibitor at once, and a `lock` in the first dispatch
    // (`start_scripts`, next) reconfigures it through `Command::Lock` like any
    // reload. `SOLIUM_LOGIND_BUS` names a bus to hear logind on instead of the
    // system bus, the same override `SOLIUM_SESSION_BUS` is for the session.
    solium.logind.begin(
        place,
        crate::dev::logind_bus(),
        crate::logind::Settings::default(),
    );
    solium.wm_watch = Some(crate::wm::Watch::new(loop_handle.clone(), |state| {
        &mut state.solium
    }));
    solium.start_scripts(scripts);
    // After the scripts, as nested: see `winit.rs` and `screensaver.rs`.
    solium.idle.serve_dbus(place, crate::dev::session_bus());
    solium
        .services
        .notifications
        .permit(place, crate::dev::session_bus());
    solium
        .services
        .tray
        .permit(place, crate::dev::session_bus());
    solium
        .services
        .media
        .permit(place, crate::dev::session_bus());
    solium.services.system.permit(
        place,
        crate::dev::system_bus(),
        crate::dev::backlight(),
        crate::dev::iio(),
    );

    let qt = crate::qml::wake::Wake::insert(
        &event_loop.handle(),
        |state: &State| state.solium.clock.now(),
        |state: &mut State, changed| {
            state.solium.redraw |= changed;
            state.solium.settle_scenes();
        },
    )?;

    // The desktop folder's inotify watch, so a file that appears or
    // disappears is seen on an otherwise idle desktop instead of waiting for
    // some unrelated redraw to reach `publish_models`. `None` only when
    // `folder::Watcher::new` could not prepare it, already warned there.
    if let Some(folder_watch) = solium.folder_watcher.source() {
        loop_handle
            .insert_source(
                smithay::reexports::calloop::generic::Generic::new(
                    folder_watch,
                    smithay::reexports::calloop::Interest::READ,
                    smithay::reexports::calloop::Mode::Level,
                ),
                |_, _, state: &mut State| {
                    // Drained here, not on the next drawn frame: the source is
                    // level-triggered, so left readable with nothing drawing it
                    // would wake the loop on every iteration
                    // (`one_poll_drains_everything_buffered_so_the_source_is_not_left_readable`).
                    if state.solium.folder_watcher.poll() {
                        state.solium.folder_changed = true;
                        state.solium.redraw = true;
                    }
                    Ok(smithay::reexports::calloop::PostAction::Continue)
                },
            )
            .map_err(|err| anyhow!("watching the desktop folder: {err}"))?;
    }

    // Automatic reload (#223): the same epoll-mirrored inotify shape as the
    // desktop folder watch above, over the configuration directories
    // `crate::autoreload::watch_roots` names instead -- but a change there
    // does not reload at once. It notes the time in `autoreload_debounce` and
    // arms a one-shot timer for the configured quiet period, so a burst of
    // saves still reloads only once. The timer reschedules itself
    // (`TimeoutAction::ToDuration`) rather than firing on a fixed tick
    // forever, so an idle session with nothing pending wakes the loop for
    // this only when a change actually happened.
    if let Some(reload_watch) = solium.autoreload_watcher.source() {
        let timer_handle = loop_handle.clone();
        loop_handle
            .insert_source(
                smithay::reexports::calloop::generic::Generic::new(
                    reload_watch,
                    smithay::reexports::calloop::Interest::READ,
                    smithay::reexports::calloop::Mode::Level,
                ),
                move |_, _, state: &mut State| {
                    // Drained here for the same reason the folder watch is:
                    // left readable, a level-triggered source wakes the loop
                    // on every iteration.
                    if state.solium.autoreload_watcher.poll() {
                        let now = state.solium.clock.now();
                        let quiet =
                            Duration::from_millis(state.solium.autoreload_settings.quiet_ms);
                        state.solium.autoreload_debounce.note(now, quiet);
                        if !state.solium.autoreload_timer_armed {
                            state.solium.autoreload_timer_armed = true;
                            let armed = timer_handle.insert_source(
                                Timer::from_duration(quiet),
                                |_, (), state: &mut State| {
                                    let now = state.solium.clock.now();
                                    // `decide_timer_outcome` re-checks
                                    // `automatic`, not only the fd callback
                                    // above that armed this timer: nothing
                                    // keeps the token to cancel it by, so a
                                    // change noted just before `automatic`
                                    // turns off must still be refused here.
                                    match crate::autoreload::decide_timer_outcome(
                                        state.solium.autoreload_settings.automatic,
                                        &mut state.solium.autoreload_debounce,
                                        now,
                                    ) {
                                        crate::autoreload::TimerOutcome::Reload => {
                                            state.solium.autoreload_timer_armed = false;
                                            // Exactly what `super+shift+r`
                                            // does, plus the backend half only
                                            // it can do: see `Request::Reload`
                                            // below.
                                            state.solium.reload();
                                            reapply_input_settings(state);
                                            TimeoutAction::Drop
                                        }
                                        crate::autoreload::TimerOutcome::Wait(remaining) => {
                                            TimeoutAction::ToDuration(remaining)
                                        }
                                        crate::autoreload::TimerOutcome::Drop => {
                                            state.solium.autoreload_timer_armed = false;
                                            TimeoutAction::Drop
                                        }
                                    }
                                },
                            );
                            // Failing to arm it must not wedge every future
                            // change behind a flag nothing will ever clear --
                            // `super+shift+r` is the fallback either way.
                            if armed.is_err() {
                                state.solium.autoreload_timer_armed = false;
                                tracing::warn!(
                                    "could not arm the automatic-reload timer; \
                                     `super+shift+r` still works"
                                );
                            }
                        }
                    }
                    Ok(smithay::reexports::calloop::PostAction::Continue)
                },
            )
            .map_err(|err| anyhow!("watching the configuration for automatic reload: {err}"))?;
    }

    let mut state = State {
        solium,
        qt,
        session,
        renderer: None,
        hdr_refused: HashMap::new(),
        screens: Vec::new(),
        gbm: None,
        node: None,
        input: None,
        animating: false,
        input_devices: 0,
        live_devices: HashMap::new(),
        device_outputs: HashMap::new(),
        drm: None,
        signal: event_loop.get_signal(),
        handle: event_loop.handle(),
        active: true,
        chain: None,
        look: None,
        looking: false,
        woken: Duration::ZERO,
        watched: None,
    };
    crate::calls::listen(&event_loop.handle(), &mut state, |state| &mut state.solium);

    // Whether the seat has been handed over yet.
    //
    // An inactive session gets no input devices, and the input watchdog then
    // stops the compositor twenty seconds later for a reason that has nothing
    // to do with input. Worth saying up front, because the rest of start-up
    // looks perfectly healthy: the GPU opens, the connectors are enumerated,
    // modes and CRTCs are chosen, XWayland starts.
    //
    // A warning and not a refusal: libseat can enable a session a moment after
    // it is created.
    //
    // Note this says nothing about DRM master. Smithay warns "unable to become
    // drm master, assuming unprivileged mode" on every run here, and on a
    // modern kernel that is noise -- the kernel grants modeset to a session
    // with no other master, and Smithay skips the error deliberately. Reading
    // that warning as a failure cost an afternoon and produced a wrong issue.
    if !state.session.is_active() {
        tracing::warn!(
            "the seat has not been handed over yet, so there are no input devices. if this \
             does not resolve in a few seconds, something else still holds seat0 -- \
             `loginctl list-sessions` shows which session is active."
        );
    }

    let drm_events = state.open_gpu(&seat_name, gpu.as_deref())?;
    // The scripts loaded before the GPU was open, so this is the first moment
    // one can be told where the monitors are. See `Solium::monitors_ready`.
    state.solium.monitors_ready();
    state.input = Some(start_input(&mut event_loop, &state.session, &seat_name)?);

    // The vblank is what paces rendering: a frame is drawn when the last one
    // has actually reached the screen, rather than on a timer that has no idea.
    event_loop
        .handle()
        .insert_source(drm_events, move |event, metadata, state| match event {
            // Which CRTC flipped, and therefore which monitor. Ignored while
            // there was one screen; with two it is the whole of telling them
            // apart, and answering the wrong one's clients with this one's
            // timestamp is exactly what presentation-time exists to prevent.
            DrmEvent::VBlank(crtc) => {
                let Some(screen) = state.screens.iter_mut().find(|screen| screen.crtc == crtc)
                else {
                    // A flip from a CRTC we do not drive. Nothing to do with
                    // it, and nothing to be alarmed about either.
                    return;
                };
                // One the pipeline knows nothing of: a game's buffer, flipped
                // in beside it (`tearing.rs`). Built under no lock, since
                // nothing owns a monitor under one.
                let own = screen.tearing.landed();
                // Or its gamma table, set between two frames (`tty/gamma.rs`).
                let table = screen.lut.as_mut().is_some_and(gamma::Lut::landed);
                let submitted = if own.is_some() || table {
                    Ok(None)
                } else {
                    screen.compositor.frame_submitted()
                };
                match submitted {
                    // The frame that has just reached the screen, and the lock
                    // it was built under. Not "a flip after the lock": a
                    // frame queued before the lock can be the first to flip
                    // after it, because `render` skips a screen whose flip is
                    // pending, and that frame is the desktop.
                    // `a_flip_already_in_flight_at_the_lock_does_not_count`
                    // plays this sequence through `Solium`; this wiring needs
                    // a GPU, and no test reaches it.
                    Ok(_) if own.is_some() || table => {}
                    Ok(frame) => {
                        state
                            .solium
                            .frame_presented(&screen.output, frame.flatten());
                    }
                    Err(err) => {
                        tracing::warn!(?err, "the frame that just flipped was not accepted");
                    }
                }

                // The kernel's flip, for `late`: counted whether or not
                // anything asked for presentation feedback. The rules are
                // `pacing::vblanks_missed`'s tests; this wiring needs a GPU,
                // and no test reaches it.
                let flip = match metadata.as_ref().map(|it| (it.time, it.sequence)) {
                    Some((DrmEventTime::Monotonic(at), seq)) => {
                        Some(crate::pacing::Flip { seq, at })
                    }
                    _ => None,
                };
                if let (Some(flip), Some(queued)) = (flip, screen.queued.take()) {
                    let late = crate::pacing::vblanks_missed(
                        queued,
                        flip,
                        frame_interval(&screen.output),
                        screen.blank,
                    );
                    crate::pacing::flipped(late, queued, flip, || screen.output.name());
                }

                // The frame is on the screen, and *this* is the moment clients
                // asked about. The kernel's own flip timestamp and sequence
                // number, not ours: a number we invented here would be a guess
                // at the thing the protocol exists to stop clients guessing.
                if let Some(mut feedback) = screen.pending_feedback.take() {
                    // No `flip`: a realtime timestamp, or no metadata at all
                    // on a driver that does not provide it. Discarded rather
                    // than answered with our own clock, because the client
                    // was told these timestamps are CLOCK_MONOTONIC and a
                    // realtime one would be off by the epoch.
                    let Some(crate::pacing::Flip {
                        seq: sequence,
                        at: time,
                    }) = flip
                    else {
                        feedback.discarded();
                        screen.pending = false;
                        return;
                    };
                    // This monitor's refresh, not some other monitor's: a
                    // client on a 60 Hz panel told it has 3.8 ms to draw will
                    // miss every frame it is paced by.
                    let refresh = screen
                        .output
                        .current_mode()
                        .map(|mode| {
                            std::time::Duration::from_secs_f64(
                                1000.0 / f64::from(mode.refresh.max(1)) / 1000.0,
                            )
                        })
                        .unwrap_or_else(|| std::time::Duration::from_millis(16));
                    feedback.presented::<_, smithay::utils::Monotonic>(
                        time,
                        smithay::wayland::presentation::Refresh::fixed(refresh),
                        u64::from(sequence),
                        if own == Some(true) {
                            Presented::empty()
                        } else {
                            Presented::Vsync
                        },
                    );
                }
                // This screen's pipeline is free, and its clients may draw the
                // next frame. Only this screen's: a monitor still waiting on
                // its own flip has not freed anything.
                screen.pending = false;
                // The phase its vblanks keep, for a rest after a pass that
                // queues nothing on it (`cadence.rs`).
                let at = flip.map_or_else(crate::pacing::monotonic_now, |flip| flip.at);
                screen.cadence.flipped(at);
                if let Some(lut) = screen.lut.as_mut().filter(|_| !table) {
                    lut.drew(at);
                }
                // And the phase a timed commit is let go on (#76): only the
                // kernel's own flip time, never a guess at it.
                if let Some(flip) = flip {
                    crate::fifo::flipped(&screen.output, flip.at);
                }
                state.send_frames();
                state.solium.follow_moving_effects();
                // Before the next frame is drawn, which has the display until
                // its own flip: on a screen that draws every refresh this is
                // the one moment a gamma table that has waited long enough
                // can go. This needs a display, and no test reaches it.
                state.settle_gamma();
                // `owed` as well as the usual two: this screen may have been
                // skipped while it was busy, and nothing else is going to ask
                // on its behalf. Not one that rests: the end of its rest asks.
                let owed = state.owed_now(crate::pacing::monotonic_now());
                if state.solium.redraw || state.animating || owed {
                    // A window manager on the frame clock has this frame's
                    // poses in it if they are here by now.
                    state.solium.hear_for_frame();
                    state.chain = flip.map(|flip| (crtc, flip));
                    state.render();
                    state.chain = None;
                } else {
                    state.idle();
                }
            }
            DrmEvent::Error(err) => tracing::error!(?err, "DRM error"),
        })
        .map_err(|err| anyhow!("watching for page flips: {err}"))?;

    // Monitors arriving and leaving. The kernel sends a `change` uevent on the
    // DRM device when a connector's state changes -- a cable, a dock, a
    // monitor's own power switch -- and without watching for it the connectors
    // are whatever they were at startup, forever.
    //
    // `Added` and `Removed` are about the *GPU*, not about monitors, and are
    // logged rather than acted on: a second graphics card appearing mid-session
    // is real (#63) and is not this.
    let udev = UdevBackend::new(seat_name.clone())
        .map_err(|err| anyhow!("watching udev for monitors: {err}"))?;
    event_loop
        .handle()
        .insert_source(udev, move |event, (), state| match event {
            UdevEvent::Changed { device_id } => {
                // Every DRM device on the seat reports here, and this
                // compositor drives one. Comparing the id keeps another card's
                // hotplug from re-reading ours for nothing.
                if state.node.is_some_and(|node| node.dev_id() == device_id) {
                    tracing::info!("the connectors changed");
                    state.resync_screens();
                }
            }
            UdevEvent::Added { path, .. } => {
                tracing::info!(gpu = %path.display(), "a GPU appeared; not driving it (#63)");
            }
            UdevEvent::Removed { device_id } => {
                if state.node.is_some_and(|node| node.dev_id() == device_id) {
                    tracing::error!("the GPU this session is running on was removed");
                }
            }
        })
        .map_err(|err| anyhow!("watching udev: {err}"))?;

    // Session changes: switching away must release the devices, and switching
    // back must take them again and redraw. Skipping either half is what leaves
    // a black screen on return.
    event_loop
        .handle()
        .insert_source(notifier, move |event, (), state| match event {
            SessionEvent::PauseSession => {
                tracing::info!("session paused");
                state.active = false;
                // A key held when the VT switched away comes up on another
                // VT, where we never hear it, so a binding repeating on it
                // stops here.
                state.solium.held_binding = None;
                // And every other key and button held, the same way: what a
                // binding or the window manager's own drag had of it is over.
                crate::input::operation::let_go(&mut state.solium);
                state.solium.buttons_down.clear();
                // Every device has to be handed back, and each one has to be
                // handed back by us. libinput keeps polling fds the kernel has
                // revoked otherwise, and the DRM device keeps a master lock
                // that the compositor taking over the screen now needs.
                if let Some(input) = state.input.as_mut() {
                    input.suspend();
                }
                state.plain_gamma();
                state.pause_hdr();
                if let Some(drm) = state.drm.as_mut() {
                    drm.pause();
                }
                // No vblank is coming while the session is away, so a frame
                // left marked in-flight would block every render on return --
                // on every screen, because every screen has its own. Nor is
                // its flip, and a frame left waiting for one would be paired
                // with the next flip this screen reports and judged late by
                // the whole time away (`pacing::vblanks_missed`); this handler
                // needs a session, and no test reaches it.
                for screen in &mut state.screens {
                    screen.pending = false;
                    screen.queued = None;
                    screen.tearing.forget();
                    if let Some(lut) = screen.lut.as_mut() {
                        lut.forget();
                    }
                }
            }
            SessionEvent::ActivateSession => {
                tracing::info!("session resumed");
                // And taken back in the same order, before anything tries to
                // use them. Skipping either half is what turns a VT switch into
                // a session with a dead screen and dead input -- and with input
                // dead, the key that would switch away again does not work
                // either, so there is no way out but the power button.
                if let Some(input) = state.input.as_mut()
                    && input.resume().is_err()
                {
                    tracing::error!("libinput did not resume: input is gone");
                }
                if let Some(drm) = state.drm.as_mut()
                    && let Err(err) = drm.activate(true)
                {
                    tracing::error!(?err, "the GPU did not come back");
                }
                state.resume_hdr();
                state.resume_gamma();
                for screen in &mut state.screens {
                    if let Err(err) = screen.compositor.reset_state() {
                        tracing::warn!(
                            ?err,
                            monitor = screen.output.name(),
                            "could not reset a display after resuming"
                        );
                    }
                }
                state.active = true;
                state.solium.idle.stir(state.solium.clock.now());
                state.solium.wake_screens();
                state.render();
            }
        })
        .map_err(|err| anyhow!("watching the session: {err}"))?;

    // A compositor with no input devices has taken the machine hostage: it
    // holds the display, and there is no key anyone can press to get it back —
    // not even the VT switch, which is itself a key. Better to give the screen
    // back and say why than to sit there looking like a crash.
    //
    // The deadline is generous on purpose. The first version of this waited
    // five seconds and shut down a session that was working, which reads
    // exactly like an instant crash from the other side of the screen. A
    // watchdog that fires early is worse than none, because it breaks the
    // thing it is guarding. (The three to four seconds libinput seemed to
    // take to report the first device were the wait for somebody to touch
    // one; `start_input` now hands the devices over on the loop's first pass,
    // #48, so a working session has them before the first check.)
    //
    // Checked repeatedly rather than once, so the wait is visible in the log
    // instead of being a silent gap before a shutdown.
    let deadline = Duration::from_secs(20);
    let interval = Duration::from_secs(2);
    let mut waited = Duration::ZERO;
    event_loop
        .handle()
        .insert_source(Timer::from_duration(interval), move |_, (), state| {
            if state.input_devices > 0 {
                return TimeoutAction::Drop;
            }
            waited += interval;
            if waited < deadline {
                tracing::warn!(
                    seconds = waited.as_secs(),
                    "still no input devices, waiting"
                );
                return TimeoutAction::ToDuration(interval);
            }
            tracing::error!(
                seconds = deadline.as_secs(),
                "no input devices -- stopping rather than holding the display \
                 with no way to escape. check that this user is on an active seat."
            );
            state.signal.stop();
            TimeoutAction::Drop
        })
        .map_err(|err| anyhow!("arming the input watchdog: {err}"))?;

    // Said once at startup, so every session log records which way captures
    // ran: `dev::tests::the_fence_wait_stays_on_unless_switched_off`.
    crate::dev::fence_wait();

    tracing::info!(
        socket = %state.solium.socket_name,
        "solium is up on the hardware -- run clients with WAYLAND_DISPLAY set to this"
    );

    crate::stillness::hang(&state.handle)?;

    // A first frame, then the vblank drives the rest.
    state.render();

    event_loop
        // Woken by what happens, and by the timer `State::sleep` leaves for
        // what has to be looked for. Ten seconds is for the case in which that
        // timer could not be made.
        .run(Some(Duration::from_secs(10)), &mut state, |state| {
            // Drawn when something has changed, and not otherwise. The test
            // used to be "is any window's drawn rect non-empty", which is true
            // of every mapped window forever: a completely still screen was
            // being redrawn every tick, on a 260 Hz panel, for nothing.
            //
            // Client damage arrives as an event, so the loop is already awake
            // when it matters; how long it sleeps when nothing at all is
            // happening is `stillness.rs`.
            // Before the frame is decided: a drag that moved since the last
            // one is applied once, here, however many times the mouse
            // reported it. See `settle_resize`.
            // And a move drag's last motion, told once (#452).
            crate::input::operation::end_of_pass(&mut state.solium);
            // A game that tears waits out no rest: its frame is shown as soon as
            // there is one (`Tearing::fresh`).
            for screen in &mut state.screens {
                if screen.tearing.fresh() {
                    screen.cadence.wake();
                }
            }
            // What this pass told the window manager without waiting (its
            // fingers, its drags), sent, and answered in time for the
            // frame when one is about to be drawn: `wm::before_frame`.
            let drawable = state.drawable_now(crate::pacing::monotonic_now());
            crate::wm::before_frame(&mut state.solium, drawable);
            state.solium.settle_resize();
            // What the focused text field said since the last pass, told to the
            // configuration once, so a pill it moves to the caret is in this
            // frame: `text_input::tests::text_input_is_told_when_the_caret_moves_once_a_pass`.
            state.solium.settle_text_input();
            crate::colour::settle(&mut state.solium);
            // The clipboard and the drags scenes and applications share.
            crate::exchange::settle(&mut state.solium, &state.handle);
            crate::window_scene::settle(&mut state.solium, &state.handle, |state| {
                &mut state.solium
            });
            // And a Wayland client waiting on an X11 client's clipboard, as
            // the nested loop serves it (#362); see `settle_selection`.
            crate::xwayland::settle_selection(&mut state.solium, &state.handle);
            // **Out to the clients now, not after the frame.** A drag's new size was
            // decided just above and sat in the clients' buffers until the frame was
            // drawn, so every configure carried a pointer position that much older
            // by the time it arrived -- as did every input event this pass delivered.
            // Measured nested on 2026-10-16 with a client that reads each configure
            // the moment it arrives: 3.5 ms from the pointer to the configure, 2.1 ms
            // with this, Hyprland 1.9 ms through the same host. On a monitor it is the
            // render time of whichever pass drew. The flush at the end of the pass
            // still sends what drawing adds: the frame callbacks.
            let _ = state.solium.display_handle.flush_clients();
            // Only when a screen can be drawn: one waiting on its flip, or
            // resting after a pass that queued nothing on it, is drawn by
            // the flip or the end of its rest, which ask for the pass
            // themselves; `redraw` stays set for them. Drawn on every event
            // instead, a 1000 Hz mouse was 1,000 passes a second (#392).
            if (state.solium.redraw || state.animating)
                && state.drawable_now(crate::pacing::monotonic_now())
            {
                state.render();
            }
            state.render_virtual();
            // After the frames: a gamma table goes where none was needed. One
            // that none of these passes left room for goes from the flip above.
            state.settle_gamma();
            state.solium.space.refresh();
            // A window that appeared or went away is a different screen, whatever
            // route it took there. Smithay drops a dead client's element during
            // `refresh` and tells nobody, so without this the last frame it was
            // in can sit there until something unrelated causes damage.
            if state.solium.sync_panes() {
                state.solium.redraw = true;
            }
            state.solium.popups.cleanup();
            // Who has been idle long enough to be told about it. Once a frame
            // rather than on a timer: a still loop looks once a second, and a
            // notification that arrives up to a second late is a notification
            // about somebody having left the room.
            crate::idle::settle(&mut state.solium);
            // What logind's `Lock` and sleep signals ask for: see `logind.rs`.
            crate::logind::settle(&mut state.solium);
            crate::services::settle(&mut state.solium);
            // What `run{}`'s children said, and the timers due, on the
            // same once-a-loop check (#472): `runs.rs`, `timers.rs`.
            crate::runs::settle(&mut state.solium);
            crate::timers::settle(&mut state.solium);
            // And the commits held by fifo and commit timing that no refresh
            // reached (#76): `fifo.rs`.
            crate::fifo::settle(&mut state.solium);
            // What its reads, writes and watches came to, and its stores
            // saved when they changed (#473): `files.rs`.
            crate::files::settle(&mut state.solium);
            // What the window manager answered after the compositor stopped
            // waiting for it, and one that has stopped, started again: `wm`.
            crate::wm::settle(&mut state.solium);
            // The native lock's password check: the one place its yes unlocks.
            crate::lock_auth::settle(&mut state.solium);
            // And the end of its exit, at `lock.exit_ms` whatever the scene
            // does.
            crate::lock_scene::settle(&mut state.solium);
            // And a key held for the scene holding the keyboard repeats, on
            // the same once-a-loop check (Ruling 14).
            // `input::tests::a_held_key_repeats_into_the_scene_at_the_keyboards_rate`.
            let now = state.solium.clock.now();
            state.solium.repeat_scene_key(now);
            // And a held binding that asked to repeat, on the same check
            // (#224). `input::tests::held`.
            state.solium.repeat_binding(now);
            // And what every other person's hands are in the middle of.
            state.solium.settle_other_seats(now);
            // What any of the above asked of the backend, with no input event
            // to serve it after. Before the rescan below, so a reload that
            // turns a monitor off or on does so in this pass.
            serve_request(state);
            // A screen that is off has no vblank to pace its windows, so they
            // are told here instead, throttled. See `power.rs`.
            state.solium.send_dark_frames(wall_clock());
            // A reload that turned a monitor off or on. The same path a cable
            // takes, deliberately: it is the one that gets exercised, because
            // editing a configuration is something people do at a desk and
            // unplugging a monitor is something they do once.
            //
            // Not while another VT has the screen, where no monitor can be
            // lit: it waits for the switch back. Asked for from there, as one
            // does to get screens back that a virtual monitor was added
            // `alone` over, it would light none of them and take the virtual
            // one away as well.
            if state.active && std::mem::take(&mut state.solium.rescan_outputs) {
                state.resync_screens();
                state.solium.displays_rescanned();
            }
            let coming = state.frame_coming()
                || state.active && state.solium.virtual_wait(state.animating).is_some();
            state.qt.arm(coming);
            let _ = state.solium.display_handle.flush_clients();
            state.sleep();
        })
        // The totals however the loop ended: a session that died is the one
        // whose numbers are wanted. This needs a session, and no test
        // reaches it. And the stores saved, the same way (#473).
        .inspect_err(|_| {
            crate::files::finish(&mut state.solium);
            crate::pacing::summary();
        })
        .map_err(|err| anyhow!("running the event loop: {err}"))?;
    // The configuration's stores saved, and every write it asked for
    // landed, before the session goes (#473).
    crate::files::finish(&mut state.solium);
    crate::pacing::summary();
    state.plain_gamma();
    state.leave_hdr();
    state.solium.session.end();
    Ok(())
}

/// One monitor's pipeline: its connector, its CRTC, its buffers, its flips.
///
/// There is one of these per screen and they are genuinely independent. Two
/// monitors have two refresh rates, and their page flips arrive whenever each
/// display is ready — so `pending` and the feedback callbacks belong to a
/// screen and not to the compositor. Held as one value they were: a 60 Hz
/// display would have paced a 260 Hz one, and a flip on either would have
/// answered the other's clients with the wrong timestamp.
struct Screen {
    output: Output,
    /// Which CRTC drives it, which is how a page flip is matched back to it.
    crtc: crtc::Handle,
    /// The `wl_output` global, kept only so it can be removed again.
    ///
    /// A `GlobalId` is a handle and not a guard -- dropping it leaves the
    /// global advertised -- so a monitor that is unplugged and forgotten stays
    /// in every client's list of screens forever, and a client that puts a
    /// window on it is putting it nowhere. This is the one place in the
    /// compositor where `remove_global` is genuinely necessary.
    global: GlobalId,
    /// The connector this screen is driven through.
    ///
    /// Kept for the same reason as the CRTC: when the connectors are
    /// enumerated again after a hotplug, this is what says whether *this*
    /// screen is one of the ones still there.
    connector: connector::Handle,
    compositor: Compositor,
    /// A frame has been queued on this CRTC and has not reached the screen.
    ///
    /// Building another before this one flips is work that can only be thrown
    /// away, and it is how a compositor ends up rendering faster than the
    /// display can show — which costs the GPU everything and the viewer
    /// nothing.
    pending: bool,
    /// The feedback callbacks for the frame in flight on *this* screen,
    /// waiting for the page flip that will say when it was actually shown.
    pending_feedback: Option<smithay::desktop::utils::OutputPresentationFeedback>,
    /// This screen was skipped because it was busy, and still owes a frame.
    ///
    /// Necessary the moment the pipelines are separate, and easy to miss.
    /// `redraw` is one flag for the whole compositor and it is cleared by the
    /// render that consumed it — so a 260 Hz monitor drawing while a 75 Hz one
    /// is mid-flip clears the flag on the slow monitor's behalf, and the slow
    /// monitor is left showing a frame that is one change out of date until
    /// something unrelated happens to damage the screen again.
    ///
    /// This is the same shape of bug as an animation that only advances when
    /// something else asks for a frame.
    owed: bool,
    /// What has been done to this display on its way off and back. See
    /// `power.rs`: the monitor stays in the session whatever this says.
    lit: Lit,
    /// The frame queued on this screen and not yet flipped, for `late`.
    /// `pacing::tests::a_frame_held_past_a_vblank_by_its_fence_is_late`.
    queued: Option<crate::pacing::Queued>,
    /// How long its mode's vertical blank lasts, at whose end a flip is
    /// stamped, for `late`.
    /// `pacing::tests::a_flip_from_idle_on_a_cea_1080p60_mode_is_judged_by_its_blank`.
    blank: Duration,
    /// When this screen's clients were last told they may draw, on the
    /// `wall_clock`: by a flip, or after a pass that queued nothing. What
    /// the next answer to such a pass is paced by ([`answer_in`]).
    told: Option<Duration>,
    /// A timer is armed to tell this screen's clients they may draw
    /// ([`State::answer_unqueued`]), so another pass arms none.
    answering: bool,
    /// Resting until its next vblank after a pass that queued nothing on
    /// it, so it is drawn at most once a refresh (#392). See `cadence.rs`.
    cadence: crate::cadence::Cadence,
    /// The mode, rotation and variable refresh it was lit with: a screen
    /// the arrangement now wants lit otherwise is lit again (#51,
    /// `monitor::Arrangement::lit_as`).
    lit_with: (DrmMode, Transform, Option<crate::vrr::Vrr>),
    /// Variable refresh, as it is now. See [`Self::follow`].
    vrr: crate::vrr::Live,
    /// A game's frames shown as soon as they are finished, beside the
    /// pipeline (#37).
    tearing: crate::tearing::Tearing,
    /// Makes a framebuffer of a client's buffer, for `tearing`; the one in
    /// `compositor` is its own.
    exporter: GbmFramebufferExporter<DrmDeviceFd>,
    /// What the log last heard of how its frames reach it (`direct.rs`).
    told_outcome: crate::direct::Told,
    /// HDR and bits a channel, as it was lit (`tty/hdr.rs`).
    light: hdr::Light,
    /// Its gamma table, on a driver that has one (`tty/gamma.rs`).
    lut: Option<gamma::Lut>,
}

impl Screen {
    /// Whether a pass at `now` may draw it: no flip of its own is pending
    /// and it is not resting after a pass that queued nothing (`cadence.rs`).
    fn ready(&self, now: Duration) -> bool {
        !self.pending && !self.cadence.resting(now)
    }

    /// Switch variable refresh for a frame `owner` owns, or nobody does
    /// (#243): on the very pass that draws it, so the change goes with the
    /// frame. Whether this frame carries a switch. The rule is
    /// `vrr::tests::it_is_switched_once_as_a_window_comes_and_once_as_it_goes`;
    /// the switch needs a display, and no test reaches it.
    fn follow(&mut self, owner: Option<&crate::owner::Owner>) -> bool {
        let Some(on) = self.vrr.change(owner.map(|owner| owner.vrr)) else {
            return self.vrr.switching();
        };
        match self.compositor.use_vrr(on) {
            Ok(()) => {
                tracing::info!(monitor = self.output.name(), on, "variable refresh rate");
                self.vrr.switch(on);
            }
            Err(err) => {
                // Not asked again until the monitor is lit again: it would be
                // asked at every frame.
                tracing::warn!(?err, monitor = self.output.name(), "could not set vrr");
                self.vrr.asked = None;
            }
        }
        self.vrr.switching()
    }

    /// The display refused a frame: whether that was for the switch of
    /// variable refresh it carried, and is put right for the next frame. What
    /// is done is `Live::refused`'s; the modeset is Smithay's, which makes one
    /// of the next frame once what the display has is not what it is to have.
    fn unswitch(&mut self) -> bool {
        let Some(retry) = self.vrr.refused() else {
            return false;
        };
        tracing::warn!(
            monitor = self.output.name(),
            ?retry,
            "the display would not switch its variable refresh between two frames; from here it \
             stays as vrr_modeset says"
        );
        if let crate::vrr::Retry::Back(on) = retry
            && let Err(err) = self.compositor.use_vrr(on)
        {
            tracing::warn!(?err, monitor = self.output.name(), "could not set vrr back");
        }
        if let Err(err) = self.compositor.reset_state() {
            tracing::warn!(
                ?err,
                monitor = self.output.name(),
                "could not read the display's state"
            );
        }
        true
    }

    /// A game's buffer put on the display past the pipeline, as `step` says.
    fn flip(
        &mut self,
        game: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        buffer: smithay::backend::renderer::utils::Buffer,
        step: crate::tearing::Step,
    ) -> crate::tearing::Flip {
        let plane = self.compositor.plane();
        self.tearing.flip(
            (self.compositor.surface().device_fd(), plane),
            &self.exporter,
            (game, buffer),
            step,
        )
    }

    /// Say how this frame reached the monitor: in the pass's `PACING` line
    /// and record, and in the log when it has changed.
    fn say(&mut self, outcome: &crate::direct::Outcome, now: Duration) {
        if !crate::direct::wanted() {
            return;
        }
        let name = self.output.name();
        crate::pacing::scanned(&name, outcome);
        if self.told_outcome.say(outcome, now) {
            tracing::debug!(monitor = name, scanout = %outcome, "how this monitor is shown");
        }
    }
}

impl std::fmt::Debug for Screen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Screen")
            .field("output", &self.output.name())
            .field("crtc", &self.crtc)
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

/// Everything the hardware backend holds, plus the compositor itself.
pub(crate) struct State {
    pub(crate) solium: Solium,
    /// Qt's timers, between frames. See `qml::wake`.
    qt: crate::qml::wake::Wake,
    session: LibSeatSession,
    renderer: Option<GlesRenderer>,
    /// One per connected monitor, in the order the connectors were enumerated.
    screens: Vec<Screen>,
    /// The libinput context, kept so it can be suspended and resumed.
    ///
    /// A VT switch revokes every device fd. libinput has to be told, or it
    /// comes back holding fds the kernel has already taken away — which is a
    /// session with a display and no way to talk to it.
    input: Option<Libinput>,
    /// Whether any window was still moving at the last frame.
    animating: bool,
    /// How many input devices libinput has handed us.
    ///
    /// Zero is not a slow start, it is a session nobody can talk to — see the
    /// watchdog in `run`.
    input_devices: usize,
    /// Every device still plugged in, by `sysname`, kept so a reload can hand
    /// the new `config.lua` `input` section to devices already connected —
    /// `Solium` itself only holds what the configuration says (#157), never a
    /// live libinput handle, which only this backend has.
    live_devices: HashMap<String, smithay::reexports::input::Device>,
    /// Effective connector binding per device. Regions are resolved at dispatch
    /// so a monitor's movement or hotplug cannot leave stale coordinates.
    device_outputs: HashMap<String, Option<String>>,
    /// Held for the session's lifetime: dropping it closes the device.
    drm: Option<DrmDevice>,
    /// The monitors whose driver refused HDR, each with the settings it was
    /// refused under: not tried again until those change, or the monitor is
    /// plugged in again.
    hdr_refused: HashMap<String, crate::hdr::LitAs>,
    /// The buffer allocator and the node it belongs to.
    ///
    /// Locals in `open_gpu` until hotplug: a monitor plugged in later needs
    /// exactly the same pieces a monitor found at startup did, and reopening
    /// the GPU to get them would take the screen away from the monitors that
    /// are already working.
    gbm: Option<GbmDevice<DrmDeviceFd>>,
    node: Option<DrmNode>,
    signal: LoopSignal,
    active: bool,
    /// The flip whose vblank handler is drawing right now, and its CRTC: a
    /// frame queued in that render is chained to it.
    /// `pacing::tests::a_chained_frame_that_skipped_a_vblank_is_one_late`.
    chain: Option<(crtc::Handle, crate::pacing::Flip)>,
    /// The loop, for the timers that tell a screen's clients they may draw
    /// after a pass that queued nothing there ([`State::answer_unqueued`]).
    handle: LoopHandle<'static, State>,
    /// The next look at what does not wake the loop by itself, and when, on
    /// the monotonic clock ([`State::sleep`]).
    look: Option<(RegistrationToken, Duration)>,
    /// This pass is that look and nothing else.
    looking: bool,
    /// When the loop was last woken by anything else.
    woken: Duration,
    /// The configuration's file watches in the loop ([`State::hear_files`]).
    watched: Option<RegistrationToken>,
}

impl State {
    /// Have the loop wake for a change of a watched file, by the descriptor of
    /// the watches there are now: a reload ends the old ones, and theirs goes
    /// from the loop with them, since nothing reads it any more
    /// (`files::tests::a_reload_takes_the_watches_descriptor_back`).
    fn hear_files(&mut self) {
        let Some(watched) = self.solium.files.take_watched() else {
            return;
        };
        if let Some(old) = self.watched.take() {
            self.handle.remove(old);
        }
        let Some(watched) = watched else {
            return;
        };
        let heard = self.handle.insert_source(
            Generic::new(watched, Interest::READ, Polled::Level),
            // Read by `files::settle`, in this same pass.
            |_, _, _| Ok(PostAction::Continue),
        );
        match heard {
            Ok(token) => self.watched = Some(token),
            Err(err) => {
                tracing::warn!(err = %err.error, "file changes are heard once a second");
            }
        }
    }

    /// Before the loop waits again: leave a timer for the next look at what
    /// does not wake it by itself. How long is `stillness::sleep`'s and
    /// `stillness::tests`'; the timer needs a session, and no test reaches it.
    fn sleep(&mut self) {
        self.hear_files();
        let now = crate::pacing::monotonic_now();
        if !std::mem::take(&mut self.looking) {
            self.woken = now;
        }
        let drawing = self.active
            && (self.solium.redraw
                || self.animating
                || self.screens.iter().any(|screen| screen.owed));
        let sleep = crate::stillness::sleep(
            drawing || self.solium.waits_on_ticks(),
            now.saturating_sub(self.woken),
            self.solium.next_due(),
        );
        let until = now + sleep;
        // One sooner than needed is kept: it looks, and sleeps anew. So a
        // busy loop arms one timer a tick and not one a pass.
        if self.look.is_some_and(|(_, at)| at <= until) {
            return;
        }
        if let Some((later, _)) = self.look.take() {
            self.handle.remove(later);
        }
        let armed =
            self.handle
                .insert_source(Timer::from_duration(sleep), |_, (), state: &mut State| {
                    state.look = None;
                    state.looking = true;
                    TimeoutAction::Drop
                });
        match armed {
            Ok(token) => self.look = Some((token, until)),
            Err(err) => tracing::warn!(err = %err.error, "could not arm the loop's next look"),
        }
    }

    /// Drive one connector: a DRM surface, an output, a display pipeline.
    ///
    /// Split out of `open_gpu` for hotplug. A monitor plugged in while the
    /// session runs needs precisely what a monitor found at startup needed, and
    /// the only honest way to guarantee that is for both to be this function --
    /// the alternative is a second copy that drifts, and it drifts in the
    /// direction of the path nobody exercises.
    ///
    /// Returns whether the screen came up. A failure here loses *one* monitor
    /// rather than the session: on a two-screen desk, refusing to continue
    /// because the second display did something odd is worse than coming up on
    /// the first and saying why.
    fn add_screen(
        &mut self,
        connector: &connector::Info,
        crtc: crtc::Handle,
        mode: DrmMode,
        formats: &FormatSet,
    ) -> bool {
        let (Some(drm), Some(gbm), Some(node)) = (self.drm.as_mut(), self.gbm.as_ref(), self.node)
        else {
            return false;
        };
        let gbm = gbm.clone();
        let name = format!(
            "{}-{}",
            connector.interface().as_str(),
            connector.interface_id()
        );
        let (width, height) = mode.size();
        let (_, _, scanned) = mode.vsync();
        tracing::info!(
            monitor = name,
            mode = format!("{width}x{height}@{:.0}", f64::from(mode.vrefresh())),
            ?crtc,
            "driving this connector"
        );

        // A rotation makes the logical size portrait -- `output_geometry`
        // applies the transform to the mode -- so layouts and work areas
        // follow it without knowing about it, and the display pipeline
        // does the turning.
        let transform = self
            .solium
            .arrangement
            .transform(&name)
            .unwrap_or(Transform::Normal);

        // Told what it will be sent while it is dark, before the surface:
        // see `crate::hdr::signal`.
        let colour = self.solium.arrangement.colour(&name);
        let size = transform.transform_size((i32::from(width), i32::from(height)).into());
        let refused = self.hdr_refused.get(&name) == Some(&colour.lit_as());
        if !refused {
            self.hdr_refused.remove(&name);
        }
        let mut light = hdr::light(
            drm,
            self.renderer.as_mut(),
            connector.handle(),
            (&name, size),
            &colour,
            refused,
        );

        // Each connector gets its own surface on its own CRTC. A failure
        // here loses *one* monitor rather than the session: on a two-screen
        // desk, a compositor that refuses to start because the second
        // display did something odd is worse than one that comes up on the
        // first and says why.
        let surface = match drm.create_surface(crtc, mode, &[connector.handle()]) {
            Ok(surface) => surface,
            Err(err) => {
                tracing::error!(?err, monitor = name, "no DRM surface for this connector");
                hdr::put_back(drm, connector.handle(), &name, &light);
                return false;
            }
        };
        let planes = drm.planes(&crtc).ok();

        // In millimetres, as EDID reports it -- and plenty of monitors
        // report 0x0, which is why the scale heuristic has to cope with
        // knowing nothing.
        let (physical_width, physical_height) = connector.size().unwrap_or((0, 0));
        let physical: smithay::utils::Size<i32, smithay::utils::Raw> = (
            i32::try_from(physical_width).unwrap_or_default(),
            i32::try_from(physical_height).unwrap_or_default(),
        )
            .into();
        let output = Output::new(
            name.clone(),
            PhysicalProperties {
                size: physical,
                subpixel: Subpixel::Unknown,
                make: "Solium".into(),
                model: "DRM".into(),
            },
        );
        let wl_mode = Mode {
            size: (i32::from(width), i32::from(height)).into(),
            refresh: i32::try_from(mode.vrefresh()).unwrap_or(60) * 1000,
        };
        // The returned `GlobalId` is a handle, not a guard: dropping it
        // does not remove the global, which is why nothing keeps it.
        let global = output.create_global::<Solium>(&self.solium.display_handle);
        // The scale is applied by `place_outputs`, once, for both
        // backends -- see `Solium::scale_outputs`. It changes only the
        // logical size and needs no modeset, unlike the mode and the
        // transform, which is why those two are settled here and it is
        // not.
        // Every mode the monitor offers, so a program arranging the monitors
        // can choose one (#51), and the one its EDID prefers named so.
        for offered in mode_infos(connector) {
            output.add_mode(Mode {
                size: (offered.width, offered.height).into(),
                refresh: offered.refresh,
            });
        }
        output.change_current_state(Some(wl_mode), Some(transform), None, Some((0, 0).into()));
        output.set_preferred(
            mode_infos(connector)
                .into_iter()
                .find(|offered| offered.preferred)
                .map_or(wl_mode, |offered| Mode {
                    size: (offered.width, offered.height).into(),
                    refresh: offered.refresh,
                }),
        );
        let blank = crate::pacing::vertical_blank(frame_interval(&output), height, scanned);
        // Mapped anywhere; `place_outputs` decides where, once, from the
        // configured arrangement — the same call the nested backend makes,
        // so both get the same layout from the same configuration.
        self.solium.space.map_output(&output, (0, 0));

        let cursor_size = drm.cursor_size();
        let pipeline = |surface, planes, colours: Vec<_>| {
            DrmCompositor::new(
                &output,
                surface,
                planes,
                GbmAllocator::new(
                    gbm.clone(),
                    GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
                ),
                // The exporter turns a rendered buffer into something the
                // display can scan out; the GBM device alone is not that.
                GbmFramebufferExporter::new(gbm.clone(), node.into()),
                colours,
                formats.clone(),
                cursor_size,
                Some(gbm.clone()),
            )
        };
        let mut built = pipeline(surface, planes, light.formats());
        // It tests the mode and the format with HDR already on, so a driver
        // that cannot do the three together says so here, and the monitor is
        // lit as it would have been without.
        if let Err(err) = &built
            && light.hdr()
        {
            tracing::warn!(?err, monitor = name, "no HDR pipeline; it stays SDR");
            self.hdr_refused.insert(name.clone(), colour.lit_as());
            hdr::put_back(drm, connector.handle(), &name, &light);
            light = hdr::light(drm, None, connector.handle(), (&name, size), &colour, true);
            match drm.create_surface(crtc, mode, &[connector.handle()]) {
                Ok(surface) => {
                    built = pipeline(surface, drm.planes(&crtc).ok(), light.formats());
                }
                Err(err) => tracing::error!(?err, monitor = name, "no DRM surface a second time"),
            }
        }
        let compositor = match built {
            Ok(compositor) => compositor,
            Err(err) => {
                tracing::error!(?err, monitor = name, "no display pipeline for this monitor");
                hdr::put_back(drm, connector.handle(), &name, &light);
                self.solium.space.unmap_output(&output);
                return false;
            }
        };

        let mut lut = gamma::Lut::new(drm, crtc);
        // Variable refresh rate, when asked for and when the monitor and
        // the driver both agree. Reported either way: a monitor sold on
        // having VRR and not offering it over the cable in use is a thing
        // that happens, and hearing so from a log beats inferring it from
        // stutter.
        let vrr = self.light_vrr(&compositor, connector.handle(), &name);
        let tearing = crate::tearing::Tearing::new(
            compositor.surface().device_fd(),
            compositor.plane(),
            compositor.surface().is_legacy(),
        );
        tracing::info!(monitor = name, tearing = tearing.able(), "page flips");

        let white = light.hdr().then_some(colour.sdr_white);
        let table = self.solium.gamma.light(
            &name,
            lut.as_ref().map(|lut| lut.hardware(white)),
            self.solium.clock.now(),
            crate::gamma::night::wall,
        );
        if let Some(lut) = lut.as_mut() {
            lut.set_dark(table, &name);
        }
        self.solium.colour.lit(&name, light.panel());
        self.screens.push(Screen {
            output,
            crtc,
            global,
            connector: connector.handle(),
            compositor,
            pending: false,
            pending_feedback: None,
            owed: false,
            lit: Lit::On,
            queued: None,
            blank,
            told: None,
            answering: false,
            cadence: crate::cadence::Cadence::default(),
            lit_with: (mode, transform, vrr.asked),
            vrr,
            tearing,
            exporter: GbmFramebufferExporter::new(gbm.clone(), node.into()),
            told_outcome: crate::direct::Told::default(),
            light,
            lut,
        });
        true
    }

    /// What the monitor `name` is asked for and offers of variable refresh,
    /// off to begin with: the first frame switches it ([`Screen::follow`]).
    /// The questions are the driver's, and no test reaches them; what is made
    /// of the answers is `vrr::tests`'.
    fn light_vrr(
        &self,
        compositor: &Compositor,
        connector: connector::Handle,
        name: &str,
    ) -> crate::vrr::Live {
        use crate::vrr::{Offer, When};
        let asked = self.solium.arrangement.vrr(name);
        let mut live = crate::vrr::Live::new(asked);
        let Some(vrr) = asked.filter(|vrr| vrr.when != When::Never) else {
            return live;
        };
        live.offer = match compositor.vrr_supported(connector) {
            Ok(VrrSupport::NotSupported) => {
                tracing::warn!(
                    monitor = name,
                    "asked for vrr and this connector does not offer it"
                );
                Offer::No
            }
            Ok(VrrSupport::RequiresModeset) => {
                if vrr.when == When::Fullscreen {
                    tracing::info!(
                        monitor = name,
                        on = vrr.fallback_on,
                        "vrr = \"fullscreen\": this display goes dark at every switch, so it \
                         stays as vrr_modeset says"
                    );
                }
                Offer::Modeset
            }
            Ok(VrrSupport::Supported) => Offer::Yes,
            Err(err) => {
                tracing::warn!(?err, monitor = name, "could not ask about vrr");
                Offer::No
            }
        };
        live
    }

    /// Stop driving one screen and take it out of the session.
    ///
    /// Four things have to happen and leaving any of them out is its own bug:
    /// the global goes, or every client keeps offering a monitor that is not
    /// there; the layer surfaces are closed, or a bar waits forever for a
    /// configure from a screen that has gone; the output is unmapped, or the
    /// space keeps a rectangle nothing can draw to; and the `Screen` is
    /// dropped, which is what releases the CRTC for whatever is plugged in
    /// next.
    ///
    /// The frame in flight needs nothing done to it, and that is worth saying
    /// because it looks like it should: this screen may hold presentation
    /// feedback for a page flip that will now never arrive, and the protocol
    /// requires every client to be told either `presented` or `discarded`.
    /// Smithay's `SurfacePresentationFeedback` discards itself on drop, so
    /// dropping the `Screen` is the whole of it. Checked rather than assumed --
    /// the alternative was every `wp_presentation` client hanging on a
    /// callback that never came.
    fn drop_screen(&mut self, index: usize) {
        if index >= self.screens.len() {
            return;
        }
        let screen = self.screens.remove(index);
        tracing::info!(monitor = screen.output.name(), "monitor gone");
        self.solium
            .monitor_gone(&screen.output, screen.global.clone());
        let Screen {
            output,
            connector,
            compositor,
            light,
            ..
        } = screen;
        // Dark first, then told SDR: nothing in PQ is ever shown as sRGB.
        drop(compositor);
        let monitor = output.name();
        self.solium.colour.lit(&monitor, None);
        self.solium.gamma.lit(&monitor, None);
        if let Some(drm) = self.drm.as_ref() {
            hdr::put_back(drm, connector, &monitor, &light);
        }
    }

    /// Make the screens match what is actually plugged in.
    ///
    /// Called on a DRM `change` uevent -- which is what the kernel sends when
    /// a connector's state changes -- and on a configuration reload, because
    /// `enabled = false` on a monitor is an unplug as far as everything down
    /// from here is concerned. Those being the same path is the point: one of
    /// them is exercised every time somebody edits their configuration and the
    /// other only when they reach behind the desk.
    fn resync_screens(&mut self) {
        let Some(drm) = self.drm.as_ref() else {
            return;
        };
        // Forced: see `connected`. Without this the kernel hands back what it
        // knew before the cable moved, and nothing ever changes.
        let found = match connected(drm, &self.solium.arrangement, true) {
            Ok(found) => found,
            Err(err) => {
                tracing::error!(?err, "could not re-read the connectors");
                return;
            }
        };

        tracing::debug!(
            found = ?found
                .iter()
                .map(|(connector, _, _)| format!(
                    "{}-{}",
                    connector.interface().as_str(),
                    connector.interface_id()
                ))
                .collect::<Vec<_>>(),
            "connectors after a forced probe"
        );

        // Gone first, so a connector that was unplugged releases its CRTC
        // before anything newly plugged in tries to claim one. There are only
        // so many CRTCs, and on most hardware fewer than there are connectors:
        // adding before dropping is how a monitor moved from one port to
        // another fails to come up.
        let mine: Vec<_> = self.screens.iter().map(|screen| screen.connector).collect();
        let theirs: Vec<_> = found
            .iter()
            .map(|(connector, _, _)| connector.handle())
            .collect();
        let mut changed = false;
        // Descending, so removing one does not shift the next one's index out
        // from under it.
        for index in gone(&mine, &theirs) {
            // Another monitor may be plugged in there next.
            self.hdr_refused.remove(&self.screens[index].output.name());
            self.drop_screen(index);
            changed = true;
        }
        // Still here, and wanted lit with another mode, rotation or variable
        // refresh (#51): dropped, and lit again below as a monitor just
        // plugged in is, with what the arrangement says now.
        let arrangement = &self.solium.arrangement;
        let relit: Vec<usize> = self
            .screens
            .iter()
            .enumerate()
            .filter(|(_, screen)| {
                found.iter().any(|(connector, _, mode)| {
                    let name = screen.output.name();
                    connector.handle() == screen.connector
                        && (screen.lit_with
                            != (
                                *mode,
                                arrangement.transform(&name).unwrap_or(Transform::Normal),
                                arrangement.vrr(&name),
                            )
                            || screen.light.wanted() != arrangement.colour(&name).lit_as()
                            || (screen.light.hdr() && self.hdr_refused.contains_key(&name)))
                })
            })
            .map(|(index, _)| index)
            .rev()
            .collect();
        for index in relit {
            tracing::info!(
                monitor = self.screens[index].output.name(),
                "lit again with a new mode, rotation, vrr or colour"
            );
            self.drop_screen(index);
            changed = true;
        }
        if let Some(drm) = self.drm.as_ref() {
            self.solium.output_management.dark = switched_off(drm, &self.solium.arrangement);
        }

        let formats = match self.renderer.as_ref() {
            Some(renderer) => renderer.egl_context().dmabuf_render_formats().clone(),
            None => return,
        };
        for (connector, crtc, mode) in found {
            if self
                .screens
                .iter()
                .any(|screen| screen.connector == connector.handle())
            {
                continue;
            }
            let name = format!(
                "{}-{}",
                connector.interface().as_str(),
                connector.interface_id()
            );
            tracing::info!(monitor = name, "monitor arrived");
            if self.add_screen(&connector, crtc, mode, &formats) {
                changed = true;
            }
        }

        if !changed {
            // Worth a line. This is what a stale connector probe looks like
            // from the log -- the event arrives, nothing happens, and there is
            // no way to tell that from the event never arriving. Which is the
            // shape the first hardware test took.
            let names: Vec<String> = self
                .screens
                .iter()
                .map(|screen| screen.output.name())
                .collect();
            tracing::info!(
                driving = ?names,
                connected = theirs.len(),
                "the connectors changed and the set of screens did not"
            );
            return;
        }

        if self.screens.is_empty() {
            // Not fatal. Every monitor can be unplugged from a running machine
            // and plugged back in, and a compositor that ended the session on
            // the way through would take every application with it -- for a
            // cable.
            tracing::warn!("no monitors are connected; waiting for one");
        }

        // Where the remaining screens sit, then the windows on them. A window
        // whose slot was on the monitor that went away is still a valid
        // rectangle in the global space and simply is not on any screen, so
        // the layout is asked to place everything again rather than being told
        // about the one that moved.
        // Everything a monitor change has to do, in the one call both backends
        // make. See `Solium::settle_monitors`.
        self.solium.settle_monitors();
        for screen in &mut self.screens {
            screen.owed = true;
        }
    }

    /// Open the GPU, pick a connector, and set up its output.
    fn open_gpu(&mut self, seat: &str, asked: Option<&str>) -> Result<DrmDeviceNotifier> {
        let primary: PathBuf = udev::primary_gpu(seat)
            .context("asking udev for the primary GPU")?
            .ok_or_else(|| anyhow!("no GPU on seat {seat}"))?;
        let cards = udev::all_gpus(seat).unwrap_or_default();
        let cards = cards::all(&cards, std::path::Path::new("/sys/class/drm"));
        let path = cards::choose(&cards, primary, asked);
        for (monitor, card) in cards::dark(&cards, &path) {
            tracing::warn!(
                monitor,
                card = %card.display(),
                using = %path.display(),
                "a monitor in another graphics card stays dark: one card runs \
                 the desktop, and session.gpu says which"
            );
        }
        let node = DrmNode::from_path(&path).context("reading the DRM node")?;
        // The primary node is the one that can modeset; falling back to the
        // node we opened is right for a card that has only one.
        let node = node
            .node_with_type(NodeType::Primary)
            .and_then(Result::ok)
            .unwrap_or(node);
        tracing::info!(gpu = %path.display(), ?node, "opening the GPU");

        let fd = self
            .session
            .open(
                &path,
                OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
            )
            .map_err(|err| anyhow!("opening {} through the session: {err}", path.display()))?;
        let fd = DrmDeviceFd::new(DeviceFd::from(fd));

        let (device, notifier) = DrmDevice::new(fd.clone(), true).context("initialising DRM")?;
        let gbm = GbmDevice::new(fd).context("creating the GBM device")?;
        // The buffers QML scenes render into come from here too, on this
        // backend and only on this one. Said as soon as the device exists
        // rather than beside the renderer below, because a scene built in
        // between would find no allocator and refuse for the rest of its life
        // — and the reason this is a global at all is that scenes are built
        // from places that never see this function.
        crate::qml::set_allocator(gbm.clone());

        // SAFETY: the GBM device outlives the display; both are moved into the
        // compositor below.
        #[expect(unsafe_code, reason = "EGLDisplay::new is unsafe by contract")]
        let egl = unsafe { EGLDisplay::new(gbm.clone()) }.context("creating the EGL display")?;
        // At high priority, so a game with the GPU to itself does not hold up
        // the frame that shows it: a hint, which a driver without
        // `EGL_IMG_context_priority` never hears and another may refuse. A
        // refused one is asked for again without it.
        let context = EGLContext::new_with_priority(&egl, ContextPriority::High)
            .or_else(|err| {
                tracing::info!(?err, "no high-priority EGL context; an ordinary one");
                EGLContext::new(&egl)
            })
            .context("creating the EGL context")?;
        #[expect(unsafe_code, reason = "GlesRenderer::new is unsafe by contract")]
        let mut renderer =
            unsafe { GlesRenderer::new(context) }.context("creating the renderer")?;
        if crate::pacing::enabled() {
            let timer = crate::gputime::Timer::new(&mut renderer);
            tracing::info!(
                supported = timer.supported(),
                "pacing: GPU time per pass, from GL_EXT_disjoint_timer_query"
            );
            self.solium.timer = Some(timer);
            crate::clocks::start(node.major(), node.minor());
        }
        // Hardware buffer sharing, through `zwp_linux_dmabuf_v1` and not
        // through `wl_drm`.
        //
        // `bind_wl_display` used to be here, and it was worse than having
        // nothing: it advertises the legacy `wl_drm` global, GL clients take it
        // in preference to shared memory, and every buffer they sent came back
        // `NotManaged` from the import.
        //
        // The global carries *feedback*, which is the part that matters and the
        // part that was missing. Feedback names the device a client should
        // allocate on. Without it a client is handed a list of formats and left
        // to guess which GPU they belong to; kitty guessed, and died calling a
        // null entry point — twelve times in seven seconds, in the kernel log,
        // while this compositor sat there having spawned it exactly once.
        if std::env::var_os("SOLIUM_NO_DMABUF").is_some() {
            tracing::warn!("SOLIUM_NO_DMABUF is set: clients will use shared memory");
        } else {
            let formats: Vec<_> = renderer
                .egl_context()
                .dmabuf_texture_formats()
                .iter()
                .copied()
                .collect();
            // The render node, not the primary one: that is the device a client
            // can actually open and allocate against.
            let render = node
                .node_with_type(NodeType::Render)
                .and_then(Result::ok)
                .unwrap_or(node);
            match DmabufFeedbackBuilder::new(render.dev_id(), formats).build() {
                Ok(feedback) => {
                    tracing::info!(node = %render, "advertising dmabuf with feedback");
                    self.solium.capture_gpu =
                        crate::capture_target::Offered::by(&renderer, render.dev_id());
                    self.solium.dmabuf_global = Some(
                        self.solium
                            .dmabuf_state
                            .create_global_with_default_feedback::<Solium>(
                                &self.solium.display_handle,
                                &feedback,
                            ),
                    );
                }
                Err(err) => {
                    // Shared memory still works. Advertising a fast path we
                    // cannot describe is what caused the crash in the first
                    // place, so not advertising one is the safe failure.
                    tracing::error!(?err, "no dmabuf feedback: clients will use shared memory");
                }
            }
        }

        let formats = renderer.egl_context().dmabuf_render_formats().clone();
        // Whose imports a departing window's picture is read from. See
        // `crate::remains`.
        self.solium.textures = Some(crate::remains::Textures::Gles(
            smithay::backend::renderer::Renderer::context_id(&renderer),
        ));
        self.solium.explicit_sync.enable(
            &self.solium.display_handle,
            device.device_fd().clone(),
            self.solium.dmabuf_global.is_some(),
        );
        self.renderer = Some(renderer);
        self.node = Some(node);
        self.gbm = Some(gbm);
        let found = connected(&device, &self.solium.arrangement, false)?;
        self.solium.output_management.dark = switched_off(&device, &self.solium.arrangement);
        self.drm = Some(device);

        // With no display connected, or none wanted, a virtual monitor is
        // enough to start on. With one connected that will not light it is
        // not: that is a session nobody can see, on the seat.
        let dark = !found.is_empty() || self.solium.arrangement.virtuals().next().is_none();
        for (connector, crtc, mode) in found {
            self.add_screen(&connector, crtc, mode, &formats);
        }

        if self.screens.is_empty() && dark {
            return Err(anyhow!("no connected display could be driven"));
        }
        tracing::info!(monitors = self.screens.len(), "displays up");
        // Positions, then the anchored surfaces that depend on them.
        self.solium.place_outputs();
        Ok(notifier)
    }

    /// Whether a frame will be drawn, and QML's clock advanced by it, with
    /// nothing else happening: `render` is asked for one, and some screen will
    /// draw a picture or is flipping and will ask again when it lands.
    /// `qml::wake::tests::a_frame_is_coming_only_if_a_monitor_will_draw_it`.
    fn frame_coming(&self) -> bool {
        let wanted = self.active
            && (self.solium.redraw
                || self.animating
                || self.screens.iter().any(|screen| screen.owed));
        let now = crate::pacing::monotonic_now();
        crate::qml::wake::frame_coming(
            wanted,
            self.screens.iter().map(|screen| {
                screen
                    .ready(now)
                    .then(|| self.solium.power_step(&screen.output, screen.lit))
            }),
        )
    }

    /// Whether a pass at `now` would draw some screen: one is neither
    /// waiting on its flip nor resting (`cadence.rs`).
    fn drawable_now(&self, now: Duration) -> bool {
        self.screens.iter().any(|screen| screen.ready(now))
    }

    /// Whether a screen a pass at `now` could draw owes a frame.
    fn owed_now(&self, now: Duration) -> bool {
        self.screens
            .iter()
            .any(|screen| screen.owed && screen.ready(now))
    }

    /// Draw a frame on every screen that is ready for one.
    ///
    /// A monitor still waiting on its own page flip is skipped and the others
    /// are drawn anyway. That is the point of the pipelines being separate: a
    /// 60 Hz display must not pace a 260 Hz one, and it would if either being
    /// busy stopped the whole frame.
    fn render(&mut self) {
        if !self.active {
            return;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        // Read once for the whole frame, so everything animating on every
        // screen agrees about when "now" is.
        let now = self.solium.clock.now();
        // Cleared before drawing, not after: a client that commits while we
        // are rendering has damaged the *next* frame, not this one.
        self.solium.take_redraw();

        // What each screen does this frame, decided before anything is built:
        // `None` for one whose flip is still pending, and otherwise its step
        // on the way off and back (`power.rs`). A frame in which no screen
        // draws a picture needs none of the work below, so a machine with
        // every screen off does none of it.
        let ready_at = crate::pacing::monotonic_now();
        let steps: Vec<Option<Step>> = self
            .screens
            .iter()
            .map(|screen| {
                screen
                    .ready(ready_at)
                    .then(|| self.solium.power_step(&screen.output, screen.lit))
            })
            .collect();
        let pictures = steps
            .iter()
            .any(|step| matches!(step, Some(Step::Draw | Step::Wake)));

        let source_buffers = if pictures {
            crate::explicit_sync::snapshot(&mut self.solium)
        } else {
            Vec::new()
        };

        // `SOLIUM_PACING`. Off, a pass reads the clock twice and counts
        // itself and its miss (`pacing::tests::a_miss_is_counted_with_the_knob_off`),
        // and each frame it queues reads it once more, for `late`
        // (`pacing::tests::a_late_flip_is_counted_with_the_knob_off`); see
        // `pacing.rs`, which argues that trade at 260 Hz.
        let pace = crate::pacing::frame();
        // GPU time, read passes later: `gputime::tests::a_pass_is_read_three_passes_later_and_never_waited_for`.
        if let Some(timer) = self.solium.timer.as_mut() {
            timer.begin_pass(renderer, pace.serial());
            for (pass, gpu) in timer.take_resolved() {
                crate::pacing::gpu_resolved(pass, gpu);
            }
        }
        // The tightest interval among the monitors being *driven*, not among
        // the ones this pass gets to draw. One event loop draws both screens,
        // so a pass that overruns has held every monitor off for the whole of
        // it, whichever one it was drawing at the time. `Frame::deadline` has
        // the argument in full. Taken on every pass, because every pass is
        // counted; the name only with the knob on, because `Output::name`
        // allocates: `pacing::tests::the_deadline_takes_no_name_with_the_knob_off`.
        if let Some(screen) = self
            .screens
            .iter()
            .min_by_key(|screen| frame_interval(&screen.output))
        {
            pace.deadline(frame_interval(&screen.output), || screen.output.name());
        }

        // Once per frame and not once per screen: offscreen captures, the QML
        // tick. See `render::prepare`. It also has to happen
        // before any output's buffer is bound, because it binds framebuffers
        // of its own.
        let prepared = if pictures {
            // What only a monitor this pass draws needs is made only for one
            // (`drawing.rs`).
            let drawing = crate::drawing::Drawing::only(
                self.screens
                    .iter()
                    .zip(&steps)
                    .filter(|(_, step)| matches!(step, Some(Step::Draw | Step::Wake)))
                    .map(|(screen, _)| screen.output.name())
                    .collect(),
            );
            render::prepare(&mut self.solium, renderer, drawing)
        } else {
            render::Prepared::default()
        };

        // Before any output's buffer is bound, for the reason `Prepared` gives:
        // a capture binds a framebuffer of its own.
        if pictures {
            let _prep = crate::pacing::span(crate::pacing::Phase::Prep);
            let here: Vec<Output> = self.solium.displays().cloned().collect();
            crate::screencopy::settle(&mut self.solium, renderer, &prepared, |output| {
                here.contains(output)
            });
        }

        for index in 0..self.screens.len() {
            // Indexed rather than iterated: building a screen's elements needs
            // `&mut self.solium` as well as `&mut` that screen, and they are
            // fields of the same struct.
            let Some(step) = steps.get(index).copied() else {
                continue;
            };
            let Some(step) = step else {
                // Its flip is pending, or it rests until its vblank.
                // Remembered, because the flag that asked for this frame is
                // about to be cleared by the screens that could draw it.
                if let Some(screen) = self.screens.get_mut(index) {
                    screen.owed = true;
                }
                continue;
            };
            // Every commit applied by now is in what this pass draws here,
            // whatever step it takes (#76): `fifo::latch`.
            if let Some(screen) = self.screens.get(index) {
                crate::fifo::latch(&screen.output, ready_at);
            }
            match step {
                Step::Draw => {}
                Step::Rest => {
                    if let Some(screen) = self.screens.get_mut(index) {
                        screen.owed = false;
                    }
                    continue;
                }
                Step::Blank => {
                    self.blank(index);
                    continue;
                }
                Step::Darken => {
                    self.darken(index);
                    continue;
                }
                Step::Wake => {
                    // Back on: `clear` left the surface's pending state holding
                    // its mode and connectors, so the frame queued below is a
                    // modeset back to the same mode. Drawn in full, trusting
                    // nothing any buffer held before
                    // (`powering_a_monitor_on_while_locked_draws_only_the_lock`
                    // plays the step; the modeset needs a GPU).
                    if let Some(screen) = self.screens.get_mut(index) {
                        screen.compositor.reset_buffers();
                        screen.tearing.forget();
                        screen.light.relit();
                        screen.lit = power::after(Step::Wake, true);
                        tracing::info!(monitor = screen.output.name(), "display on");
                    }
                }
            }
            let Some(screen) = self.screens.get(index) else {
                continue;
            };
            let output = screen.output.clone();
            // A window being resized may draw its next size now, while this
            // frame of its last is drawn, rather than at this frame's flip:
            // `Solium::send_resize_frames_on`. Out to it at once, since the
            // drawing below is exactly the time it is meant to have.
            self.solium
                .send_resize_frames_on(&output, wall_clock(), frame_interval(&output));
            let _ = self.solium.display_handle.flush_clients();
            let area = self
                .solium
                .space
                .output_geometry(&output)
                .unwrap_or_default();
            let Some(renderer) = self.renderer.as_mut() else {
                return;
            };
            // This monitor's scale, not a constant. Two screens in one frame
            // can want different ones.
            let scale = output.current_scale().fractional_scale();
            // Carried with the frame to its flip. See `Compositor`.
            let built_under = self.solium.lock_frame();
            let elements = render::elements(
                &mut self.solium,
                renderer,
                &prepared,
                render::Picture::screen(area, scale),
            );

            let owner = self.solium.owner_on(area, now);
            let Some(screen) = self.screens.get_mut(index) else {
                continue;
            };
            let switched = screen.follow(owner.as_ref());
            // The one frame that may be shown past the pipeline: a game's own
            // buffer and nothing else (`tearing.rs`). A change of variable
            // refresh is the pipeline's to commit, so not on that frame.
            let game = owner
                .as_ref()
                .filter(|owner| owner.tearing && owner.scanout && !switched)
                // Nothing converts its values past the pipeline, and a display
                // in HDR reads them as PQ: the pipeline hands it the ones that
                // already are (`colour::draw::untouched`).
                .filter(|_| screen.tearing.able() && !screen.light.hdr())
                .and_then(|owner| {
                    let buffer = crate::tearing::whole(&elements, renderer, &output)?;
                    Some((owner.surface.clone(), buffer))
                });
            let mut step = screen.tearing.step(game.as_ref().map(|(game, _)| game));
            if matches!(
                step,
                crate::tearing::Step::Show | crate::tearing::Step::Tear
            ) && let Some((game, buffer)) = game
            {
                let _commit = crate::pacing::span(crate::pacing::Phase::Commit);
                match screen.flip(&game, buffer, step) {
                    crate::tearing::Flip::Queued => {
                        screen.owed = false;
                        screen.pending = true;
                        // Not judged late: a frame that waits for no blank
                        // has missed none.
                        screen.queued = None;
                        screen.pending_feedback = Some(self.solium.presentation_feedback(&output));
                        screen.say(
                            &if step == crate::tearing::Step::Tear {
                                crate::direct::Outcome::Torn
                            } else {
                                crate::direct::Outcome::Direct
                            },
                            now,
                        );
                        pace.drew();
                        continue;
                    }
                    // Nothing new of the game's: a rest, as after any pass
                    // that queues nothing, or a game standing still would have
                    // a pass drawn for every event of a mouse. Its next frame
                    // ends it (`Tearing::fresh`).
                    crate::tearing::Flip::Same => {
                        screen.owed = false;
                        self.answer_unqueued(index);
                        self.rest(index);
                        continue;
                    }
                    crate::tearing::Flip::Refused => {
                        step = screen.tearing.step(None);
                    }
                }
            }
            // Drawn now, whatever the outcome: an empty result means there was
            // nothing on this screen to draw, which settles the debt as surely
            // as a queued frame does.
            screen.owed = false;
            // As in the nested backend: while locked, every frame is drawn in
            // full. Resetting the buffer ages tells the compositor that no
            // buffer's contents can be relied on, so nothing of the desktop
            // can survive in the parts of a scanout buffer that damage
            // tracking would otherwise leave alone.
            if built_under.is_some() {
                screen.compositor.reset_buffers();
                screen.light.forget();
            }
            // `render_frame` builds and finishes a `GlesFrame` inside itself,
            // so the mark brackets the call rather than a scope of ours, and is
            // dropped before the result is matched on. See
            // `qml::no_frame_in_flight`.
            let region = crate::gputime::Region::Output(u8::try_from(index).unwrap_or(u8::MAX));
            let stamp = self
                .solium
                .timer
                .as_mut()
                .map(|timer| timer.open(renderer, region));
            let frame = crate::qml::frame_in_flight();
            let gles = crate::pacing::span(crate::pacing::Phase::Gles);
            // `SOLIUM_FULL_REDRAW`: every frame drawn whole, as a capture is,
            // so a picture that differs between the screen and a capture can
            // be pinned on damage or ruled out (#436).
            if full_redraw() || step == crate::tearing::Step::Back {
                screen.compositor.reset_buffer_ages();
                screen.light.forget();
            }
            // Nothing on an overlay plane under a live backdrop (#209): its
            // cut is drawn from the elements, and an element scanned out
            // beneath the composited frame -- an underlay, with its
            // holepunch -- would show through the blur unblurred.
            let mut flags = if self.solium.xrays.live_on(&screen.output.name()) {
                FrameFlags::DEFAULT.difference(FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT)
            } else {
                FrameFlags::DEFAULT
            };
            // A window that has the monitor to itself: its buffer whatever
            // its format, where the display reads it, rather than only in the
            // one the pipeline draws in (#244); and nothing showing round it.
            let alone = owner.as_ref().is_some_and(|owner| owner.scanout);
            if alone {
                flags |= FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY;
            }
            if screen.vrr.pointer_waits(owner.is_some()) {
                flags |= FrameFlags::SKIP_CURSOR_ONLY_UPDATES;
            }
            // A switch of variable refresh goes with a frame of the pipeline's
            // own, so that one the display refuses was refused for the switch:
            // over a window's buffer, the buffer would take the blame and not
            // be tried again.
            if switched {
                flags.remove(
                    FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT
                        | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY,
                );
            }
            if step == crate::tearing::Step::Enter {
                flags = FrameFlags::empty();
            }
            let ground = if alone {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                [0.05, 0.05, 0.06, 1.0]
            };
            // Encoded for a monitor in HDR, and left alone for any other:
            // `tty/hdr.rs`.
            let framed = if screen.light.hdr() {
                let white = self.solium.arrangement.colour(&output.name()).sdr_white;
                screen
                    .light
                    .frame(renderer, elements, &output, (white, ground), flags)
            } else {
                Some((elements, flags))
            };
            let Some((elements, flags)) = framed else {
                drop(gles);
                drop(frame);
                if let (Some(timer), Some(stamp)) = (self.solium.timer.as_mut(), stamp) {
                    timer.close(renderer, stamp);
                }
                pace.drew();
                self.not_in_hdr(index);
                self.answer_unqueued(index);
                self.rest(index);
                continue;
            };
            let mut refused = false;
            let rendered = screen
                .compositor
                .render_frame(renderer, &elements, ground, flags);
            drop(gles);
            drop(frame);
            if let (Some(timer), Some(stamp)) = (self.solium.timer.as_mut(), stamp) {
                timer.close(renderer, stamp);
            }
            pace.drew();
            // The atomic commit, measured apart from the drawing it commits.
            // They fail and stall for completely unrelated reasons -- one is
            // the renderer and the driver, the other is the kernel deciding
            // whether it can put this buffer on that plane -- and a single
            // number covering both would name the wrong one half the time.
            let _commit = crate::pacing::span(crate::pacing::Phase::Commit);
            // How it reached the monitor, asked before the frame is queued:
            // the answer borrows the pipeline.
            let outcome = match &rendered {
                Ok(result) if !result.is_empty && crate::direct::wanted() => Some(
                    if step == crate::tearing::Step::Enter || (switched && owner.is_some()) {
                        crate::direct::Outcome::Drawn(crate::direct::Why::Entering)
                    } else {
                        crate::direct::judge(
                            owner.as_ref(),
                            crate::direct::Planes {
                                converted: matches!(
                                    elements.as_slice(),
                                    [render::Element::Encoded(_)]
                                ),
                                ..crate::direct::Planes::of(result, &elements)
                            },
                            |owner| self.solium.over_owner(owner, area, now),
                        )
                    },
                ),
                _ => None,
            };
            let empty = matches!(&rendered, Ok(result) if result.is_empty);
            let queued = match rendered {
                Ok(result) if !result.is_empty => {
                    // `SOLIUM_SCANOUT_DUMP`: this frame as the display gets
                    // it, beside the same frame drawn as a capture (#436).
                    if let Some((dir, shot)) = crate::scanout::due(&output.name())
                        && let Err(err) = crate::scanout::write(
                            renderer,
                            &result,
                            &elements,
                            &output,
                            (&dir, shot),
                        )
                    {
                        tracing::warn!(?err, monitor = output.name(), "SOLIUM_SCANOUT_DUMP failed");
                    }
                    match screen.compositor.queue_frame(built_under) {
                        Ok(()) => {
                            screen.vrr.took();
                            screen.light.landed();
                            screen.pending = true;
                            screen.queued = Some(crate::pacing::Queued {
                                at: crate::pacing::monotonic_now(),
                                after: self
                                    .chain
                                    .filter(|(crtc, _)| *crtc == screen.crtc)
                                    .map(|(_, flip)| flip),
                                pass: pace.serial(),
                            });
                            // Taken now, reported at *this* screen's flip. The
                            // callbacks belong to the frame just queued here, and
                            // neither a later frame's commits nor another
                            // monitor's may be answered with this one's timestamp.
                            screen.pending_feedback =
                                Some(self.solium.presentation_feedback(&output));
                            true
                        }
                        Err(err) => {
                            tracing::warn!(
                                ?err,
                                monitor = output.name(),
                                "could not queue a frame"
                            );
                            refused = screen.light.refused();
                            if screen.unswitch() {
                                self.solium.redraw = true;
                            }
                            false
                        }
                    }
                }
                Ok(_) => false,
                Err(err) => {
                    tracing::warn!(?err, monitor = output.name(), "rendering failed");
                    refused = screen.light.refused();
                    false
                }
            };
            // An empty result is a display that already shows this frame, so
            // a game may follow it as it may one that was queued. Not so after
            // `Back`, which must put another buffer in the place of the game's.
            if queued || (empty && step != crate::tearing::Step::Back) {
                screen.tearing.drawn(step);
            }
            if let Some(outcome) = outcome.filter(|_| queued) {
                screen.say(&outcome, now);
            }
            // A pass that queued nothing has no flip coming to tell this
            // screen's clients they may draw, so it tells them itself, a
            // refresh after they were last told: a commit that carried no new
            // buffer (a client asking only for its frame callback, as
            // Firefox's vsync does), damage nothing on screen shows, or a
            // first frame held to the clear colour. Told only on a flip, such
            // a client waits until something else flips the screen, and its
            // next picture with it.
            // `state::tests::real_client::lock_focus::frames::a_commit_that_draws_nothing_is_still_told_when_it_may_draw`,
            // `tests::a_pass_that_queued_nothing_tells_its_clients_a_refresh_after_the_last`;
            // the timer needs a GPU, and no test reaches it.
            if refused {
                self.not_in_hdr(index);
            }
            if !queued {
                self.answer_unqueued(index);
                self.rest(index);
            }
        }

        if let Some(renderer) = self.renderer.as_mut() {
            crate::explicit_sync::submitted(&mut self.solium, renderer, source_buffers);
        }

        // When the frame after this one will be seen, to a window manager
        // that asked: this one at the next vblank, and that a refresh later.
        // This needs a display; `Solium::frame_drawn`'s test plays the rest.
        if !self.solium.frame_clocks.idle() {
            for (screen, step) in self.screens.iter().zip(&steps) {
                if matches!(step, Some(Step::Draw | Step::Wake)) {
                    let interval = frame_interval(&screen.output);
                    let seen = screen.cadence.next(ready_at, interval) + interval;
                    let after = seen.saturating_sub(crate::pacing::monotonic_now());
                    self.solium.frame_drawn(&screen.output, after, interval);
                }
            }
        }

        {
            let _settle = crate::pacing::span(crate::pacing::Phase::Settle);
            self.animating = self.solium.settle(now);
        }
        pace.finish(self.solium.panes.len());
    }

    /// Pass over the monitors with no connector that are due, and wake the
    /// loop for the next that will be (`virtual_monitors.rs`).
    fn render_virtual(&mut self) {
        if !self.active {
            return;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if let Some(animating) =
            crate::virtual_monitors::pass(&mut self.solium, renderer, self.animating)
        {
            self.animating = animating;
            self.solium.follow_moving_effects();
        }
        let Some(wait) = self.solium.virtual_wait(self.animating) else {
            return;
        };
        let at = crate::pacing::monotonic_now() + wait;
        if let Some(armed) = self.solium.virtual_monitors.armed
            && armed <= at
        {
            return;
        }
        // Only to wake the loop, which comes by here each time round.
        let armed =
            self.handle
                .insert_source(Timer::from_duration(wait), |_, (), state: &mut State| {
                    state.solium.virtual_monitors.armed = None;
                    TimeoutAction::Drop
                });
        match armed {
            Ok(_) => self.solium.virtual_monitors.armed = Some(at),
            Err(err) => tracing::warn!(?err, "could not pace a virtual monitor"),
        }
    }

    /// A flip landed and nothing is to be drawn: what has flipped has
    /// finished on the GPU, so its time is read, and once no monitor waits on
    /// a flip a report still waiting for its time goes, or one a late flip
    /// made due. `pacing::tests::idle_flushes_a_parked_report`,
    /// `pacing::tests::a_late_flip_before_idle_is_reported_at_idle`.
    fn idle(&mut self) {
        if let (Some(timer), Some(renderer)) = (self.solium.timer.as_mut(), self.renderer.as_mut())
        {
            timer.idle(renderer);
            for (pass, gpu) in timer.take_resolved() {
                crate::pacing::gpu_resolved(pass, gpu);
            }
        }
        // A monitor still waiting has its own flip to come, which calls this
        // again, or `render`, whose `begin_pass` reads the time and whose
        // `frame` sends the line after eight passes. The rule is
        // `tests::a_parked_report_waits_for_every_monitors_flip`; this call
        // needs a GPU, and no test reaches it.
        if nothing_in_flight(self.screens.iter().map(|screen| screen.pending)) {
            crate::pacing::idle();
        }
    }

    /// One frame of black on screen `index`, on its way off.
    ///
    /// Queued like any other frame, so the display is switched off only once
    /// this has flipped -- see "What off is, per backend" in `power.rs` for
    /// why black comes first. Carries the lock it was built under, like any
    /// frame: black shows nothing of the session
    /// (`a_monitor_powered_off_while_locking_lets_locked_go` plays it). The
    /// DRM calls here need a GPU, and no test reaches them.
    fn blank(&mut self, index: usize) {
        let (Some(renderer), Some(screen)) = (self.renderer.as_mut(), self.screens.get_mut(index))
        else {
            return;
        };
        let built_under = self.solium.lock_frame();
        screen.compositor.reset_buffers();
        let nothing: [render::Element; 0] = [];
        let frame = crate::qml::frame_in_flight();
        let rendered = screen.compositor.render_frame(
            renderer,
            &nothing,
            [0.0, 0.0, 0.0, 1.0],
            FrameFlags::DEFAULT,
        );
        drop(frame);
        // So the vblank of this frame asks for the next step, `Darken`.
        screen.owed = true;
        let queued = match rendered {
            Ok(result) if !result.is_empty => match screen.compositor.queue_frame(built_under) {
                Ok(()) => true,
                Err(err) => {
                    tracing::warn!(
                        ?err,
                        monitor = screen.output.name(),
                        "could not queue black"
                    );
                    false
                }
            },
            Ok(_) => false,
            Err(err) => {
                tracing::warn!(?err, monitor = screen.output.name(), "could not draw black");
                false
            }
        };
        screen.pending = queued;
        if queued {
            screen.tearing.drawn(crate::tearing::Step::Back);
        }
        screen.lit = power::after(Step::Blank, queued);
        if !queued {
            // No flip is coming to ask for the next step, so the loop does:
            // black again, since this one was never queued
            // (`every_way_a_monitor_goes_off_and_on_is_one_step_at_a_time`).
            self.solium.redraw = true;
        }
    }

    /// Switch screen `index`'s display off: `DrmCompositor::clear`. See
    /// "What off is, per backend" in `power.rs`.
    ///
    /// A driver that refuses is answered on the protocol with `failed`, and
    /// the monitor is drawn again
    /// (`a_display_that_will_not_switch_off_is_failed_and_stays_on` plays the
    /// call; `clear` itself needs a GPU, and no test reaches it).
    fn darken(&mut self, index: usize) {
        let Some(screen) = self.screens.get_mut(index) else {
            return;
        };
        screen.owed = false;
        let output = screen.output.clone();
        match screen.compositor.clear() {
            Ok(()) => {
                screen.lit = power::after(Step::Darken, true);
                tracing::info!(monitor = output.name(), "display off");
                self.solium.output_dark(&output);
            }
            Err(err) => {
                tracing::warn!(
                    ?err,
                    monitor = output.name(),
                    "could not switch this display off; it stays on"
                );
                screen.lit = power::after(Step::Darken, false);
                screen.compositor.reset_buffers();
                self.solium.power_refused(&output);
            }
        }
    }

    /// Tell clients the frame reached the screen and they may draw the next.
    ///
    /// Sent on the page flip rather than on every render, and throttled to the
    /// output's own refresh rather than to nothing at all. `Duration::ZERO`
    /// means "draw again immediately", and sending that on every pass through
    /// the loop is an invitation a client will accept: an idle kitty sat at
    /// better than thirty percent of a core answering it. A client should be
    /// paced by the display, which is the only thing that can actually show
    /// its work.
    fn send_frames(&mut self) {
        let now = wall_clock();
        // Every screen, each at its own refresh. A window on a 60 Hz monitor
        // paced by a 260 Hz one is a client asked to draw four times as often
        // as anything can show it; the other way round it misses every frame.
        // Smithay throttles per output, so a window straddling two monitors is
        // correctly paced by both rather than by whichever asked last.
        //
        // Not a screen that is off, and not a window only such a screen
        // shows: those are `send_dark_frames`', once a second. See
        // `power.rs`, and
        // `a_window_on_a_dark_monitor_is_told_to_draw_once_a_second_and_not_every_frame`.
        //
        // Each screen's own layer and lock surfaces as well, told by that
        // screen alone (`a_layer_surface_is_not_told_to_draw_by_a_monitor_it_is_not_on`).
        for screen in &mut self.screens {
            if self.solium.power.is_off(&screen.output) {
                continue;
            }
            self.solium
                .send_frames_on(&screen.output, now, frame_interval(&screen.output));
            screen.told = Some(now);
        }
    }

    /// Screen `index` was drawn and queued nothing: it rests until its next
    /// vblank, and a timer then asks for the pass a flip would have asked
    /// for. See `cadence.rs`; the timer needs a GPU, and no test reaches it.
    fn rest(&mut self, index: usize) {
        let Some(screen) = self.screens.get_mut(index) else {
            return;
        };
        let now = crate::pacing::monotonic_now();
        let until = screen
            .cadence
            .drew_nothing(now, frame_interval(&screen.output));
        let crtc = screen.crtc;
        let armed = self.handle.insert_source(
            Timer::from_duration(until.saturating_sub(now)),
            move |_, (), state: &mut State| {
                state.rest_over(crtc, until);
                TimeoutAction::Drop
            },
        );
        if let Err(err) = armed {
            // Not resting rather than resting for good with nothing to end it.
            tracing::warn!(?err, "could not arm a screen's rest");
            screen.cadence.wake();
        }
    }

    /// The rest of the screen on `crtc` that was to end at `until` is over:
    /// the pass it owes, or that anything else wants, is drawn now. A timer
    /// of a rest since replaced does nothing (`Cadence::woke`).
    fn rest_over(&mut self, crtc: crtc::Handle, until: Duration) {
        let Some(screen) = self.screens.iter_mut().find(|screen| screen.crtc == crtc) else {
            return;
        };
        if !screen.cadence.woke(until) {
            return;
        }
        if !self.active {
            return;
        }
        if self.solium.redraw || self.animating || self.owed_now(crate::pacing::monotonic_now()) {
            self.render();
        }
    }

    /// Tell screen `index`'s clients they may draw after a pass that queued
    /// no frame there, when [`answer_in`] says: at once, or from a timer a
    /// refresh after they were last told. One timer a screen at a time, so a
    /// client committing nothing on every pass is told once a refresh.
    fn answer_unqueued(&mut self, index: usize) {
        let Some(screen) = self.screens.get_mut(index) else {
            return;
        };
        if screen.answering {
            return;
        }
        let interval = frame_interval(&screen.output);
        let now = wall_clock();
        let Some(delay) = answer_in(false, screen.told, now, interval) else {
            return;
        };
        if !delay.is_zero() {
            let crtc = screen.crtc;
            let armed = self.handle.insert_source(
                Timer::from_duration(delay),
                move |_, (), state: &mut State| {
                    state.answer_due(crtc);
                    TimeoutAction::Drop
                },
            );
            match armed {
                Ok(_) => {
                    screen.answering = true;
                    return;
                }
                // Told now rather than not at all: a client told a little
                // early draws a frame early, one never told stops drawing.
                Err(err) => tracing::warn!(?err, "could not arm a screen's frame callbacks"),
            }
        }
        self.solium.send_frames_on(&screen.output, now, interval);
        screen.told = Some(now);
    }

    /// The timer [`State::answer_unqueued`] armed for the screen on `crtc`
    /// is due: its clients are told, unless a frame queued since will tell
    /// them at its flip, the screen has gone off (the dark pass tells them,
    /// see `power.rs`), or the session is away.
    fn answer_due(&mut self, crtc: crtc::Handle) {
        let Some(screen) = self.screens.iter_mut().find(|screen| screen.crtc == crtc) else {
            return;
        };
        screen.answering = false;
        if screen.pending || !self.active || self.solium.power.is_off(&screen.output) {
            return;
        }
        let now = wall_clock();
        self.solium
            .send_frames_on(&screen.output, now, frame_interval(&screen.output));
        screen.told = Some(now);
    }
}

/// Whether `SOLIUM_FULL_REDRAW` is set: then every frame on a monitor is
/// drawn whole, whatever the damage says, as a capture is (#436). Read once.
fn full_redraw() -> bool {
    static FULL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FULL.get_or_init(|| {
        std::env::var_os("SOLIUM_FULL_REDRAW").is_some_and(|v| !v.is_empty() && v != "0")
    })
}

/// The time frame callbacks are stamped with.
fn wall_clock() -> Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
}

/// Every connected connector with a mode, each given a CRTC of its own.
///
/// A CRTC is the hardware that scans a buffer out to a connector, and there
/// are a fixed few of them — usually four. Two monitors need two, and they
/// must be *different* ones: hand the same CRTC to both connectors and the
/// second modeset takes the first's screen away, which looks like the first
/// monitor going black the moment the second is set up.
///
/// Assigned greedily, in connector order, from the CRTCs each connector's
/// encoders can actually reach. Greedy is not optimal — a card where the last
/// connector can only use a CRTC an earlier one already took would lose that
/// monitor, and a matching algorithm would not. That case needs hardware that
/// restricts routing far more than anything current does, so the cost of
/// getting it wrong is one monitor and a line in the log rather than a
/// session, and it is written down here rather than discovered.
/// Which of the screens being driven are no longer connected, by index,
/// highest first.
///
/// Highest first because the caller removes them one at a time from a `Vec`,
/// and ascending indices go stale the moment the first one is removed --
/// silently, by dropping the wrong monitor.
///
/// Generic over the handle so it can be tested. Everything else in the resync
/// path needs a real GPU, and this is the half with the reasoning in it.
fn gone<T: Copy + PartialEq>(driving: &[T], connected: &[T]) -> Vec<usize> {
    driving
        .iter()
        .enumerate()
        .filter(|(_, handle)| !connected.contains(handle))
        .map(|(index, _)| index)
        .rev()
        .collect()
}

/// Every connector with a monitor on it, with a CRTC and a mode for each.
///
/// `probe` decides whether the kernel is made to go and *ask* the connector,
/// or whether its cached answer is good enough, and getting that wrong is
/// invisible until somebody pulls a cable. The cache is filled when the device
/// is opened and is not refreshed by the `change` uevent -- the uevent is the
/// kernel saying "something changed, come and look", and a compositor that
/// comes and looks without forcing a probe is handed the same answer it had
/// before. That is exactly what happened the first time this was tested on
/// hardware: the event arrived three times, `connected` reported both monitors
/// every time, and a disconnected screen kept its CRTC and kept being drawn
/// to.
///
/// Not forced at startup, because there the cache was filled a moment ago by
/// the open, and a forced probe is a DDC round trip per connector -- which is
/// tens of milliseconds each and can wake a monitor that was asleep.
fn connected(
    device: &DrmDevice,
    arrangement: &crate::monitor::Arrangement,
    probe: bool,
) -> Result<Vec<(connector::Info, crtc::Handle, DrmMode)>> {
    let resources = device.resource_handles().context("reading DRM resources")?;
    let mut found = Vec::new();
    let mut taken: Vec<crtc::Handle> = Vec::new();

    for handle in resources.connectors() {
        let Ok(connector) = device.get_connector(*handle, probe) else {
            continue;
        };
        let name = format!(
            "{}-{}",
            connector.interface().as_str(),
            connector.interface_id()
        );
        if connector.state() != connector::State::Connected {
            continue;
        }
        // Switched off in the configuration. Skipped before a CRTC is claimed,
        // so it frees one for another monitor rather than merely staying dark
        // — which is the point of turning a screen off on a card with three
        // CRTCs and four connectors.
        if !arrangement.enabled(&name) {
            tracing::info!(
                monitor = name,
                "connected, and switched off by configuration"
            );
            continue;
        }
        let Some(mode) = chosen_mode(&connector, arrangement.mode(&name), &name) else {
            // Connected and offering nothing to drive it with. Rare, and worth
            // a line: from the other side of the screen it is indistinguishable
            // from the compositor ignoring the monitor.
            tracing::warn!(monitor = name, "connected but offers no usable mode");
            continue;
        };

        let mut chosen = None;
        for encoder in connector.encoders() {
            let Ok(encoder) = device.get_encoder(*encoder) else {
                continue;
            };
            chosen = resources
                .filter_crtcs(encoder.possible_crtcs())
                .into_iter()
                .find(|crtc| !taken.contains(crtc));
            if chosen.is_some() {
                break;
            }
        }
        match chosen {
            Some(crtc) => {
                taken.push(crtc);
                found.push((connector, crtc, mode));
            }
            None => tracing::warn!(
                monitor = name,
                "no free CRTC for this connector -- it will stay dark"
            ),
        }
    }

    if found.is_empty() {
        return Err(anyhow!("no connected display with a usable mode"));
    }
    Ok(found)
}

/// Every mode a connector offers, once each, its refresh in mHz as the
/// output reports it, and which its EDID prefers (#51).
fn mode_infos(connector: &connector::Info) -> Vec<crate::output_management::ModeInfo> {
    let mut infos: Vec<crate::output_management::ModeInfo> = Vec::new();
    for mode in connector.modes() {
        let (width, height) = mode.size();
        let offered = crate::output_management::ModeInfo {
            width: i32::from(width),
            height: i32::from(height),
            refresh: i32::try_from(mode.vrefresh()).unwrap_or(60) * 1000,
            preferred: mode.mode_type().contains(ModeTypeFlags::PREFERRED),
        };
        match infos.iter_mut().find(|each| {
            (each.width, each.height, each.refresh)
                == (offered.width, offered.height, offered.refresh)
        }) {
            Some(each) => each.preferred |= offered.preferred,
            None => infos.push(offered),
        }
    }
    infos
}

/// The connected monitors the configuration switched off, as a program
/// arranging the monitors is told them, so it can turn one on (#51). Read
/// from the connector cache `connected` filled.
fn switched_off(
    device: &DrmDevice,
    arrangement: &crate::monitor::Arrangement,
) -> Vec<crate::output_management::Dark> {
    let Ok(resources) = device.resource_handles() else {
        return Vec::new();
    };
    resources
        .connectors()
        .iter()
        .filter_map(|handle| device.get_connector(*handle, false).ok())
        .filter(|connector| connector.state() == connector::State::Connected)
        .filter_map(|connector| {
            let name = format!(
                "{}-{}",
                connector.interface().as_str(),
                connector.interface_id()
            );
            if arrangement.enabled(&name) {
                return None;
            }
            let (width, height) = connector.size().unwrap_or((0, 0));
            Some(crate::output_management::Dark {
                modes: mode_infos(&connector),
                make: "Solium".to_owned(),
                model: "DRM".to_owned(),
                physical: (
                    i32::try_from(width).unwrap_or_default(),
                    i32::try_from(height).unwrap_or_default(),
                ),
                name,
            })
        })
        .collect()
}

/// Real input devices, feeding the same seam the winit backend feeds.
fn start_input(
    event_loop: &mut EventLoop<State>,
    session: &LibSeatSession,
    seat: &str,
) -> Result<Libinput> {
    let mut context = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
    context
        .udev_assign_seat(seat)
        .map_err(|()| anyhow!("libinput could not take seat {seat}"))?;
    // Cloned rather than moved: the context is refcounted, and suspending and
    // resuming it across a VT switch is the caller's job, not the backend's.
    let handle = context.clone();
    let mut queued = context.clone();

    event_loop
        .handle()
        .insert_source(LibinputInputBackend::new(context), |event, (), state| {
            route_input(state, event);
        })
        .map_err(|err| anyhow!("watching input devices: {err}"))?;

    // The devices libinput found while taking the seat, handed over on the
    // loop's first pass rather than at the first key press (#48).
    //
    // libinput reports them "during libinput_dispatch()", and smithay's
    // backend dispatches only when libinput's fd turns readable -- which a
    // keyboard nobody is pressing and a mouse nobody is moving never make
    // it. So until somebody touched something there were no devices, and
    // the watchdog in `run` counts them: a session left alone for twenty
    // seconds was stopped with the seat active and every device present.
    // The "three to four seconds" libinput seemed to take was how long the
    // person at the machine took to reach for it.
    let seat = seat.to_owned();
    on_first_pass(
        &event_loop.handle(),
        move || queued_input(&mut queued),
        route_input,
        move |state: &mut State| {
            // Once, so a session that still comes up with no devices says
            // from its own log which way it failed: an inactive session gets
            // none, an active one with none points at the seat or udev. This
            // needs a seat, and no test reaches it.
            let env = |name: &str| std::env::var(name).unwrap_or_else(|_| "unset".to_owned());
            tracing::info!(
                devices = state.input_devices,
                session_active = state.session.is_active(),
                seat,
                xdg_session_id = env("XDG_SESSION_ID"),
                xdg_vtnr = env("XDG_VTNR"),
                "input devices at start-up"
            );
        },
    );
    Ok(handle)
}

/// Every event libinput holds now, as smithay's backend would hand it over.
///
/// `dispatch` first, as the backend does and libinput asks: the devices found
/// while taking the seat are reported during it. Then the whole queue, mapped
/// arm for arm as `LibinputInputBackend::process_events` maps it in smithay
/// 0.7 -- every kind of event and not only devices, because taking from the
/// queue takes whatever is in it, and an event left out here would be lost
/// rather than delivered later. What smithay drops, a tablet pad or a kind
/// newer than it knows, is dropped here too.
///
/// No test: libinput's events come only from a seat's devices, and there is
/// neither under `cargo test`. `on_first_pass`'s tests hold the delivery
/// around it.
fn queued_input(context: &mut Libinput) -> Vec<InputEvent<LibinputInputBackend>> {
    use smithay::{
        backend::libinput::PointerScrollAxis as Scroll,
        reexports::input::event::{
            DeviceEvent, Event, EventTrait as _, GestureEvent, KeyboardEvent, PointerEvent,
            SwitchEvent, TabletToolEvent, TouchEvent,
            gesture::{GestureHoldEvent, GesturePinchEvent, GestureSwipeEvent},
        },
    };

    if let Err(err) = context.dispatch() {
        tracing::warn!(?err, "libinput could not read its devices at start-up");
    }
    context
        .by_ref()
        .filter_map(|event| {
            Some(match event {
                Event::Device(DeviceEvent::Added(event)) => InputEvent::DeviceAdded {
                    device: event.device(),
                },
                Event::Device(DeviceEvent::Removed(event)) => InputEvent::DeviceRemoved {
                    device: event.device(),
                },
                Event::Touch(TouchEvent::Down(event)) => InputEvent::TouchDown { event },
                Event::Touch(TouchEvent::Motion(event)) => InputEvent::TouchMotion { event },
                Event::Touch(TouchEvent::Up(event)) => InputEvent::TouchUp { event },
                Event::Touch(TouchEvent::Cancel(event)) => InputEvent::TouchCancel { event },
                Event::Touch(TouchEvent::Frame(event)) => InputEvent::TouchFrame { event },
                Event::Keyboard(KeyboardEvent::Key(event)) => InputEvent::Keyboard { event },
                Event::Pointer(PointerEvent::Motion(event)) => InputEvent::PointerMotion { event },
                Event::Pointer(PointerEvent::MotionAbsolute(event)) => {
                    InputEvent::PointerMotionAbsolute { event }
                }
                Event::Pointer(PointerEvent::ScrollWheel(event)) => InputEvent::PointerAxis {
                    event: Scroll::Wheel(event),
                },
                Event::Pointer(PointerEvent::ScrollFinger(event)) => InputEvent::PointerAxis {
                    event: Scroll::Finger(event),
                },
                Event::Pointer(PointerEvent::ScrollContinuous(event)) => InputEvent::PointerAxis {
                    event: Scroll::Continuous(event),
                },
                Event::Pointer(PointerEvent::Button(event)) => InputEvent::PointerButton { event },
                Event::Gesture(GestureEvent::Swipe(GestureSwipeEvent::Begin(event))) => {
                    InputEvent::GestureSwipeBegin { event }
                }
                Event::Gesture(GestureEvent::Swipe(GestureSwipeEvent::Update(event))) => {
                    InputEvent::GestureSwipeUpdate { event }
                }
                Event::Gesture(GestureEvent::Swipe(GestureSwipeEvent::End(event))) => {
                    InputEvent::GestureSwipeEnd { event }
                }
                Event::Gesture(GestureEvent::Pinch(GesturePinchEvent::Begin(event))) => {
                    InputEvent::GesturePinchBegin { event }
                }
                Event::Gesture(GestureEvent::Pinch(GesturePinchEvent::Update(event))) => {
                    InputEvent::GesturePinchUpdate { event }
                }
                Event::Gesture(GestureEvent::Pinch(GesturePinchEvent::End(event))) => {
                    InputEvent::GesturePinchEnd { event }
                }
                Event::Gesture(GestureEvent::Hold(GestureHoldEvent::Begin(event))) => {
                    InputEvent::GestureHoldBegin { event }
                }
                Event::Gesture(GestureEvent::Hold(GestureHoldEvent::End(event))) => {
                    InputEvent::GestureHoldEnd { event }
                }
                Event::Tablet(TabletToolEvent::Axis(event)) => InputEvent::TabletToolAxis { event },
                Event::Tablet(TabletToolEvent::Proximity(event)) => {
                    InputEvent::TabletToolProximity { event }
                }
                Event::Tablet(TabletToolEvent::Tip(event)) => InputEvent::TabletToolTip { event },
                Event::Tablet(TabletToolEvent::Button(event)) => {
                    InputEvent::TabletToolButton { event }
                }
                Event::Switch(SwitchEvent::Toggle(event)) => InputEvent::SwitchToggle { event },
                _ => return None,
            })
        })
        .collect()
}

/// Hand `take`'s events to `route` on the loop's first pass, whether or not
/// any fd has woken by then, and then call `then` (#48).
///
/// An idle callback, so it runs at the end of the first `dispatch`: after any
/// source that did wake in that pass. `take` and the backend read one queue,
/// so whichever runs first hands an event over and the other finds it gone --
/// nothing is handed over twice, and nothing is left behind for a key press.
/// `the_first_pass_hands_over_what_was_queued_with_no_key_pressed` and
/// `nothing_is_handed_over_twice`, against a fake backend that, like
/// libinput's, runs only when its fd is readable;
/// `without_it_the_devices_wait_for_the_first_key` is the bug itself.
fn on_first_pass<S, E>(
    handle: &LoopHandle<'_, S>,
    take: impl FnOnce() -> Vec<E> + 'static,
    route: impl Fn(&mut S, E) + 'static,
    then: impl FnOnce(&mut S) + 'static,
) {
    handle.insert_idle(move |state| {
        for event in take() {
            route(state, event);
        }
        then(state);
    });
}

/// One libinput event, from the backend or the first pass, to `handle_input`.
fn route_input(state: &mut State, event: InputEvent<LibinputInputBackend>) {
    let device = match &event {
        InputEvent::TouchDown { event } => Some(event.device().sysname().to_owned()),
        InputEvent::TouchMotion { event } => Some(event.device().sysname().to_owned()),
        InputEvent::PointerMotionAbsolute { event } => Some(event.device().sysname().to_owned()),
        InputEvent::TabletToolAxis { event } => Some(event.device().sysname().to_owned()),
        InputEvent::TabletToolProximity { event } => Some(event.device().sysname().to_owned()),
        InputEvent::TabletToolTip { event } => Some(event.device().sysname().to_owned()),
        InputEvent::TabletToolButton { event } => Some(event.device().sysname().to_owned()),
        _ => None,
    };
    let region = if device.is_some() {
        let screens: Vec<_> = state
            .screens
            .iter()
            .filter_map(|screen| {
                state
                    .solium
                    .space
                    .output_geometry(&screen.output)
                    .map(|region| (screen.output.name(), region))
            })
            .collect();
        region_for_device(&screens, &state.device_outputs, device.as_deref())
    } else {
        state
            .screens
            .first()
            .and_then(|screen| state.solium.space.output_geometry(&screen.output))
    };
    let lifecycle = matches!(
        &event,
        InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }
    );
    let Some(region) = region_for_input(region, lifecycle) else {
        return;
    };
    handle_input(state, region, event);
}

/// Device bookkeeping outlives outputs. Its region is unused, while positional
/// input must wait for real output geometry rather than invent coordinates.
fn region_for_input(
    region: Option<Rectangle<i32, Logical>>,
    lifecycle: bool,
) -> Option<Rectangle<i32, Logical>> {
    region.or_else(|| lifecycle.then(Rectangle::default))
}

/// Resolve the connector against current logical geometry, retaining the
/// first-screen fallback for devices without a connected binding (#42).
fn region_for_device(
    screens: &[(String, Rectangle<i32, Logical>)],
    device_outputs: &HashMap<String, Option<String>>,
    device: Option<&str>,
) -> Option<Rectangle<i32, Logical>> {
    let wanted = device
        .and_then(|id| device_outputs.get(id))
        .and_then(|name| name.as_deref());
    crate::input::devices::absolute_region(
        wanted,
        screens
            .iter()
            .map(|(name, region)| (name.as_str(), *region)),
    )
}

/// Route a libinput event through the same profile the nested backend uses.
fn handle_input(
    state: &mut State,
    region: Rectangle<i32, Logical>,
    event: InputEvent<LibinputInputBackend>,
) {
    match &event {
        InputEvent::DeviceAdded { device } => {
            state.input_devices += 1;
            let mut info = crate::input::devices::DeviceInfo::of(device);
            info.output = device.output_name().map(str::to_owned);
            let settings = state.solium.input.config().resolve(&info);
            bind_device_output(&mut state.device_outputs, &state.screens, &info, &settings);
            let mut handle = device.clone();
            let report = crate::input::devices::apply(&mut handle, &settings);
            log_device(&info, &report);
            state.live_devices.insert(info.id.clone(), handle);
            state.solium.input.device_seen(info, report);
            state.solium.pointer_devices_changed();
        }
        InputEvent::DeviceRemoved { device } => {
            let info = crate::input::devices::DeviceInfo::of(device);
            state.live_devices.remove(&info.id);
            state.device_outputs.remove(&info.id);
            state.solium.input.device_gone(&info.id);
            state.solium.pointer_devices_changed();
        }
        _ => {}
    }

    // Asked before the event is given away.
    let blanket = asks_for_a_frame(&event);

    // The same entry point the nested backend uses: a binding, a profile or a
    // grab must not behave differently because libinput is underneath.
    crate::input::handle(&mut state.solium, region, event);

    // Served here, event by event, so two requests in one pass are both
    // answered: `Solium::request` holds one.
    serve_request(state);

    // Input changes what is on screen, and the vblank has no way to know that,
    // so it asks for a frame -- drawn by the loop once this pass's input is all
    // in and `settle_resize` has sent its configures, not here. Drawn here, the
    // first motion after a flip drew the whole frame before the loop got to
    // `settle_resize`, and the client heard where an edge was dragged that much
    // later: a frame of the glass style is 2.5 to 6.5 ms in the 2026-10-16 TTY
    // trace. This wiring needs a GPU, and no test reaches it.
    if blanket {
        state.solium.redraw = true;
    }
}

/// Whether an event asks for a frame whatever came of it.
///
/// Every one but a mouse's movement, which asks for its own when the pointer
/// moved (`input::pointer_relative`): a game that has locked the pointer has
/// nothing drawn for it here, and a frame asked for on its behalf found
/// nothing to draw and held the monitor until its next vblank, with the
/// game's own frame behind it.
/// `tests::a_mouses_movement_asks_for_its_own_frame_and_no_other_event_does`,
/// `state::tests::real_client::follow::a_mouse_moving_under_a_locked_pointer_asks_for_no_frame`.
fn asks_for_a_frame<B: smithay::backend::input::InputBackend>(event: &InputEvent<B>) -> bool {
    !matches!(event, InputEvent::PointerMotion { .. })
}

/// Answer what a key or a script asked of the backend: another terminal, the
/// end of the session, or the configuration read again. Things the rest of
/// the compositor cannot do itself, because only a backend has a session and
/// real devices to do them with.
///
/// Called after each input event, and once a pass of the loop for a request
/// made with no input behind it: a reload or a quit from a timer,
/// a watch or a finished run, which otherwise waited for the next key or
/// motion. The nested loop looks once a pass too. This needs a session, and no
/// test reaches it.
fn serve_request(state: &mut State) {
    let Some(request) = state.solium.request.take() else {
        return;
    };
    match request {
        Request::Vt(vt) => {
            tracing::info!(vt, "switching virtual terminal");
            state.switch_hdr();
            if let Err(err) = state.session.change_vt(vt) {
                tracing::warn!(?err, vt, "could not switch to that terminal");
            }
        }
        Request::Quit => {
            tracing::info!("stopping: asked to by a key or a script");
            state.signal.stop();
        }
        Request::Reload => {
            state.solium.reload();
            // The scripted half: `commands.rs` already stored whatever
            // the new `config.lua` says in `state.solium.input`. This is
            // the half only a backend can do, since only it holds real
            // libinput devices to hand the new settings to.
            reapply_input_settings(state);
        }
    }
}

/// What a device got, for the log -- the issue's own "log what each device
/// got", and the only thing that stands in for `input_devices` today:
/// a device's settings are told to the log, not yet to Lua (#157's own
/// deliberate cut, see the PR this lands in).
fn log_device(info: &crate::input::devices::DeviceInfo, report: &crate::input::devices::Report) {
    tracing::info!(
        device = info.name,
        kind = info.kind.as_str(),
        applied = ?report.applied(),
        unsupported = ?report.unsupported(),
        "input device configured"
    );
}

/// Keep routing and the diagnostic binding line in step on plug and reload.
fn bind_device_output(
    bindings: &mut HashMap<String, Option<String>>,
    screens: &[Screen],
    info: &crate::input::devices::DeviceInfo,
    settings: &crate::input::devices::Settings,
) {
    use crate::input::devices::{DeviceKind, bound_output};

    let wanted = bound_output(info, settings);
    bindings.insert(info.id.clone(), wanted.map(str::to_owned));
    if !matches!(info.kind, DeviceKind::Touchscreen | DeviceKind::TabletTool) {
        return;
    }
    let connected = screens
        .iter()
        .find(|screen| wanted == Some(screen.output.name().as_str()));
    let output = connected
        .or_else(|| screens.first())
        .map(|screen| screen.output.name());
    let source = if settings.output.is_some() {
        "config"
    } else if info.output.is_some() {
        "libinput"
    } else {
        "default"
    };
    tracing::info!(
        device = info.name,
        kind = info.kind.as_str(),
        requested = ?wanted,
        output = ?output,
        source,
        fallback = connected.is_none(),
        "absolute input device bound"
    );
}

/// The backend half of a reload: `state.solium.reload()`, just before this
/// runs, has already read the new `config.lua` and stored its `input`
/// section (`commands.rs`'s `Command::Input`). What only a backend can do is
/// hand the result to the libinput devices it is still holding open --
/// `Solium` itself never sees a real device.
///
/// Collected into `seen` rather than told to `state.solium.input` as each
/// device is reached: `live_devices` is borrowed mutably for the walk, and
/// `state.solium` is a different field of the same `state`, but a method
/// call on it while the walk is still open is easy to mis-borrow, and
/// "every device wrote back to the registry once the walk is done" costs one
/// small `Vec` to be sure of rather than clever about.
fn reapply_input_settings(state: &mut State) {
    let config = state.solium.input.config().clone();
    let mut seen = Vec::new();
    for device in state.live_devices.values_mut() {
        let mut info = crate::input::devices::DeviceInfo::of(device);
        info.output = device.output_name().map(str::to_owned);
        let settings = config.resolve(&info);
        bind_device_output(&mut state.device_outputs, &state.screens, &info, &settings);
        let report = crate::input::devices::apply(device, &settings);
        log_device(&info, &report);
        seen.push((info, report));
    }
    for (info, report) in seen {
        state.solium.input.device_seen(info, report);
    }
}

/// Bind the Wayland socket and start accepting clients.
fn start_socket(event_loop: &mut EventLoop<State>, display: Display<Solium>) -> Result<String> {
    let source = smithay::wayland::socket::ListeningSocketSource::new_auto()
        .context("binding a wayland socket")?;
    let name = source.socket_name().to_string_lossy().into_owned();

    event_loop
        .handle()
        .insert_source(source, |stream, (), state| {
            if let Err(err) = state
                .solium
                .display_handle
                .insert_client(stream, std::sync::Arc::new(ClientState::default()))
            {
                tracing::warn!(?err, "rejecting a client we could not insert");
            }
        })
        .map_err(|err| anyhow!("inserting the socket source: {err}"))?;

    event_loop
        .handle()
        .insert_source(
            smithay::reexports::calloop::generic::Generic::new(
                display,
                smithay::reexports::calloop::Interest::READ,
                smithay::reexports::calloop::Mode::Level,
            ),
            |_, display, state| {
                // SAFETY: dispatched only here, from a single-threaded loop.
                #[expect(unsafe_code, reason = "smithay requires this to be unsafe")]
                let dispatched = unsafe { display.get_mut().dispatch_clients(&mut state.solium) };
                dispatched?;
                // XWayland grab destruction has no handler callback in Smithay.
                // Reconcile before deciding whether an idle output needs a frame.
                state.solium.refresh_inhibitors();
                Ok(smithay::reexports::calloop::PostAction::Continue)
            },
        )
        .map_err(|err| anyhow!("inserting the display source: {err}"))?;

    Ok(name)
}

/// No monitor waits on a flip, so every frame queued has been drawn.
/// `tests::a_parked_report_waits_for_every_monitors_flip`.
fn nothing_in_flight(pending: impl IntoIterator<Item = bool>) -> bool {
    !pending.into_iter().any(|pending| pending)
}

/// Whether a screen's pass owes its clients their frame callbacks itself: a
/// pass the first frame's gate held that queued nothing, so no flip will
/// send them. `tests::a_held_pass_that_queued_nothing_tells_its_clients`.
/// How long after `now` a screen's pass tells its clients they may draw:
/// never, for a pass that `queued` a frame, whose flip tells them; otherwise
/// a refresh (`interval`) after its clients were last `told`, at once when
/// that is past or they never were, and never more than a refresh away
/// whichever way the wall clock jumped. So a client that asks for its frame
/// callback with a commit that draws nothing is told at the display's rate,
/// as a flip would tell it, and not on every pass the commit causes.
/// `tests::a_pass_that_queued_nothing_tells_its_clients_a_refresh_after_the_last`,
/// `state::tests::real_client::lock_focus::frames::a_commit_that_draws_nothing_is_still_told_when_it_may_draw`.
pub(crate) fn answer_in(
    queued: bool,
    told: Option<Duration>,
    now: Duration,
    interval: Duration,
) -> Option<Duration> {
    if queued {
        return None;
    }
    Some(told.map_or(Duration::ZERO, |told| {
        (told + interval).saturating_sub(now).min(interval)
    }))
}

#[cfg(test)]
mod tests {
    use super::{gone, nothing_in_flight, on_first_pass};

    /// **A mouse's movement asks for its own frame, and no other event
    /// does**: a button, and a device arriving, are drawn for whatever the
    /// input path made of them.
    #[test]
    fn a_mouses_movement_asks_for_its_own_frame_and_no_other_event_does() {
        use crate::synth::{Synthetic, events_for_test};
        let [motion, button] = events_for_test();
        let arrived = smithay::backend::input::InputEvent::<Synthetic>::DeviceAdded {
            device: crate::synth::SynthDevice,
        };
        assert_eq!(
            [&motion, &button, &arrived].map(super::asks_for_a_frame),
            [false, true, true],
            "(a mouse moved, a button pressed, a device plugged in)"
        );
    }

    #[test]
    fn device_lifecycle_is_routed_without_outputs_but_positional_input_is_not() {
        use smithay::utils::Rectangle;

        assert_eq!(
            super::region_for_input(None, true),
            Some(Rectangle::default())
        );
        assert_eq!(super::region_for_input(None, false), None);
        let region = Rectangle::new((0, 1440).into(), (1920, 1080).into());
        assert_eq!(super::region_for_input(Some(region), true), Some(region));
        assert_eq!(super::region_for_input(Some(region), false), Some(region));
    }

    /// Wrong device ids, missing bindings and unplugged outputs must retain
    /// the first-screen fallback; a named second output must not (#42).
    #[test]
    fn an_absolute_event_uses_its_devices_current_screen_region() {
        use smithay::utils::Rectangle;
        use std::collections::HashMap;

        let screens = [
            (
                "DP-2".into(),
                Rectangle::new((0, 0).into(), (2560, 1440).into()),
            ),
            (
                "eDP-1".into(),
                Rectangle::new((0, 1440).into(), (1920, 1080).into()),
            ),
        ];
        let bindings = HashMap::from([
            ("event1".into(), Some("eDP-1".into())),
            ("event2".into(), None),
            ("event3".into(), Some("HDMI-A-1".into())),
        ]);
        assert_eq!(
            super::region_for_device(&screens, &bindings, Some("event1")),
            Some(screens[1].1)
        );
        for device in [Some("unknown"), None, Some("event2"), Some("event3")] {
            assert_eq!(
                super::region_for_device(&screens, &bindings, device),
                Some(screens[0].1),
                "fallback for {device:?}"
            );
        }
        assert_eq!(
            super::region_for_device(&[], &bindings, Some("event1")),
            None
        );
        let rearranged = [(
            "eDP-1".into(),
            Rectangle::new((-1920, 0).into(), (1920, 1080).into()),
        )];
        assert_eq!(
            super::region_for_device(&rearranged, &bindings, Some("event1")),
            Some(rearranged[0].1),
            "positions follow the current layout"
        );
    }

    use std::{
        cell::RefCell, collections::VecDeque, io::Read as _, io::Write as _,
        os::unix::net::UnixStream, rc::Rc, time::Duration,
    };

    use smithay::reexports::calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic};

    /// What a test's loop has been handed, in order.
    type Seen = Vec<&'static str>;
    /// libinput's queue, shared by the fake backend and `on_first_pass`.
    type Queue = Rc<RefCell<VecDeque<&'static str>>>;

    /// libinput and smithay's backend for it, without a seat (#48).
    ///
    /// One queue, and a source that reads it only when its fd is readable --
    /// `Interest::READ`, level-triggered, as `LibinputInputBackend::register`
    /// asks -- and then hands over the whole of it, as its `process_events`
    /// does. Writing to the returned socket is a key press: the kernel event
    /// that makes libinput's fd readable.
    fn fake_backend(event_loop: &EventLoop<'static, Seen>) -> (Queue, UnixStream) {
        let queue = Queue::default();
        let (fd, key) = UnixStream::pair().expect("a socket pair");
        fd.set_nonblocking(true).expect("a non-blocking socket");
        let drained = queue.clone();
        event_loop
            .handle()
            .insert_source(
                Generic::new(fd, Interest::READ, Mode::Level),
                move |_, fd, seen: &mut Seen| {
                    // Read what woke it, as `dispatch` reads the devices, so
                    // it is not readable again until the next key.
                    let mut buf = [0; 64];
                    while matches!((&**fd).read(&mut buf), Ok(read) if read > 0) {}
                    seen.extend(drained.borrow_mut().drain(..));
                    Ok(PostAction::Continue)
                },
            )
            .expect("the fake backend");
        (queue, key)
    }

    /// Three devices, queued while the seat was taken and before the loop ran.
    fn three_devices(queue: &Queue) {
        queue
            .borrow_mut()
            .extend(["keyboard added", "mouse added", "power button added"]);
    }

    fn dispatch(event_loop: &mut EventLoop<'static, Seen>, seen: &mut Seen) {
        event_loop
            .dispatch(Some(Duration::ZERO), seen)
            .expect("dispatching the loop");
    }

    /// The bug, in miniature: what was queued before the fd woke waits for
    /// the first key, however many passes the loop makes. The pacing runs of
    /// 2026-10-05 show it on the hardware: the devices arrive in the same
    /// instant as the first Super press, or not within the watchdog's twenty
    /// seconds when nobody touches anything.
    #[test]
    fn without_it_the_devices_wait_for_the_first_key() {
        let mut event_loop: EventLoop<Seen> = EventLoop::try_new().expect("an event loop");
        let (queue, mut key) = fake_backend(&event_loop);
        three_devices(&queue);
        let mut seen = Seen::new();
        for _ in 0..5 {
            dispatch(&mut event_loop, &mut seen);
        }
        assert!(seen.is_empty(), "handed over without a key: {seen:?}");

        queue.borrow_mut().push_back("super pressed");
        key.write_all(&[1]).expect("a key press");
        dispatch(&mut event_loop, &mut seen);
        assert_eq!(
            seen,
            [
                "keyboard added",
                "mouse added",
                "power button added",
                "super pressed"
            ]
        );
    }

    #[test]
    fn the_first_pass_hands_over_what_was_queued_with_no_key_pressed() {
        let mut event_loop: EventLoop<Seen> = EventLoop::try_new().expect("an event loop");
        let (queue, _key) = fake_backend(&event_loop);
        three_devices(&queue);
        let drained = queue.clone();
        on_first_pass(
            &event_loop.handle(),
            move || drained.borrow_mut().drain(..).collect(),
            |seen: &mut Seen, event| seen.push(event),
            |seen: &mut Seen| seen.push("then"),
        );
        let mut seen = Seen::new();
        dispatch(&mut event_loop, &mut seen);
        assert_eq!(
            seen,
            [
                "keyboard added",
                "mouse added",
                "power button added",
                "then"
            ]
        );

        // Once: a later pass hands over nothing more.
        dispatch(&mut event_loop, &mut seen);
        assert_eq!(seen.len(), 4, "handed over again: {seen:?}");
    }

    /// Neither path hands over what the other already did, whichever runs
    /// first: the first pass before any key, then a key; or a key pressed
    /// before the loop ever ran, so the backend wakes in that same pass.
    #[test]
    fn nothing_is_handed_over_twice() {
        for key_first in [false, true] {
            let mut event_loop: EventLoop<Seen> = EventLoop::try_new().expect("an event loop");
            let (queue, mut key) = fake_backend(&event_loop);
            three_devices(&queue);
            let drained = queue.clone();
            on_first_pass(
                &event_loop.handle(),
                move || drained.borrow_mut().drain(..).collect(),
                |seen: &mut Seen, event| seen.push(event),
                |_: &mut Seen| {},
            );
            let mut seen = Seen::new();
            let mut press = || {
                queue.borrow_mut().push_back("super pressed");
                key.write_all(&[1]).expect("a key press");
            };
            if key_first {
                press();
                dispatch(&mut event_loop, &mut seen);
            } else {
                dispatch(&mut event_loop, &mut seen);
                press();
                dispatch(&mut event_loop, &mut seen);
            }
            dispatch(&mut event_loop, &mut seen);
            assert_eq!(
                seen,
                [
                    "keyboard added",
                    "mouse added",
                    "power button added",
                    "super pressed"
                ],
                "key first: {key_first}"
            );
        }
    }

    /// A parked report goes at idle only once every monitor has flipped: a
    /// flip of one can land while the pass just drawn on another is still
    /// on the GPU, whose time the report is waiting for.
    #[test]
    fn a_parked_report_waits_for_every_monitors_flip() {
        assert!(
            !nothing_in_flight([false, true]),
            "one monitor still waits on its flip"
        );
        assert!(nothing_in_flight([false, false]));
        assert!(nothing_in_flight([]));
    }

    /// **A pass that queued nothing tells its screen's clients to draw, a
    /// refresh after they were last told**: whatever queued nothing (a
    /// commit with no new buffer, a first frame held to the clear colour),
    /// no flip comes to send the frame callbacks, so the pass sends them,
    /// at the display's rate and not on every pass. A queued frame's flip
    /// sends them.
    #[test]
    fn a_pass_that_queued_nothing_tells_its_clients_a_refresh_after_the_last() {
        use std::time::Duration;
        let ms = Duration::from_millis;
        let refresh = ms(16);
        assert_eq!(
            super::answer_in(true, Some(ms(0)), ms(5), refresh),
            None,
            "its flip tells them"
        );
        assert_eq!(
            super::answer_in(false, None, ms(5), refresh),
            Some(Duration::ZERO),
            "never told: told at once"
        );
        assert_eq!(
            super::answer_in(false, Some(ms(0)), ms(5), refresh),
            Some(ms(11)),
            "told a refresh after the last"
        );
        assert_eq!(
            super::answer_in(false, Some(ms(0)), ms(40), refresh),
            Some(Duration::ZERO),
            "a refresh has passed: told at once"
        );
        assert_eq!(
            super::answer_in(false, Some(ms(1_000)), ms(5), refresh),
            Some(refresh),
            "a wall clock that went back holds it no more than a refresh"
        );
    }

    #[test]
    fn nothing_changed_means_nothing_to_drop() {
        assert!(gone(&[1, 2, 3], &[1, 2, 3]).is_empty());
    }

    #[test]
    fn a_monitor_that_went_away_is_found_by_index() {
        assert_eq!(gone(&[1, 2, 3], &[1, 3]), vec![1]);
    }

    /// Highest first, and this is the whole reason the function exists rather
    /// than being a `filter` at the call site. The caller removes them one at
    /// a time from a `Vec`; ascending, removing index 0 shifts index 2 to 1
    /// and the second removal takes a monitor that is still plugged in.
    #[test]
    fn several_are_reported_highest_first() {
        assert_eq!(gone(&[1, 2, 3, 4], &[2, 4]), vec![2, 0]);
    }

    #[test]
    fn every_monitor_unplugged_is_allowed() {
        assert_eq!(gone(&[1, 2], &[]), vec![1, 0]);
    }

    /// A monitor moved from one port to another looks like one going and a
    /// different one arriving, which is exactly what it is.
    #[test]
    fn a_monitor_moved_to_another_port_is_a_swap() {
        assert_eq!(gone(&[1, 2], &[1, 3]), vec![1]);
    }
}
