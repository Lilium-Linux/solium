//! Winit backend: a window on a host compositor, for development.
//!
//! Never the path to a real session — that is DRM, later. This exists so the
//! compositor can be run and tested nested, without touching the developer's
//! live session.

use std::time::Duration;

use anyhow::{Context, Result};
use smithay::{
    backend::{
        allocator::gbm::GbmDevice,
        renderer::{
            Renderer as _,
            damage::OutputDamageTracker,
            element::{Id, Kind, texture::TextureRenderElement},
            gles::GlesRenderer,
        },
        winit::{self, WinitEvent},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{
            EventLoop,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::Display,
        winit::{
            dpi::LogicalSize,
            platform::{pump_events::PumpStatus, wayland::WindowAttributesExtWayland},
            window::WindowAttributes,
        },
    },
    utils::{Rectangle, Transform},
    wayland::dmabuf::DmabufFeedbackBuilder,
};

use crate::{
    capture, dev,
    power::{Lit, Step},
    render,
    script::Scripts,
    state::{ClientState, Solium},
    synth,
};

/// A capture's path with a frame number in it: `frame.ppm` -> `frame-003.ppm`.
fn numbered(path: &std::path::Path, index: usize) -> std::path::PathBuf {
    let extension = path
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{stem}-{index:03}{extension}"))
}

/// Frames a window must have been mapped for before a capture is honoured.
///
/// Counted from the first mapped window rather than from startup: a capture
/// taken before any client has drawn shows an empty compositor, which is the
/// misleading result this whole mechanism exists to avoid.
const CAPTURE_SETTLE_FRAMES: u32 = 30;

pub(crate) fn run() -> Result<()> {
    let mut event_loop: EventLoop<Solium> =
        EventLoop::try_new().context("creating the event loop")?;
    // Ctrl+C in the terminal, or `timeout`, leaves the way a quit binding
    // does, and Ctrl+C again ends a run that cannot.
    // `signals::tests::each_ending_signal_stops_the_loop` and
    // `the_same_signal_twice_ends_a_process_that_cannot_stop`.
    let signals = crate::signals::listen(&event_loop.handle(), |state: &mut Solium| {
        state.request = Some(crate::state::Request::Quit);
    });
    let display: Display<Solium> = Display::new().context("creating the wayland display")?;
    let display_handle = display.handle();

    let mut state = Solium::new(display_handle.clone());
    state.compose.read();
    // Slowed for a capture, before anything has started to move (#501).
    let rate = dev::clock_rate();
    if rate != 1.0 {
        tracing::info!(
            rate,
            "the compositor's clock runs at this rate (SOLIUM_CLOCK_RATE)"
        );
        state.clock.set_rate(rate);
    }

    // The socket clients connect to. Named, not guessed: a client that resolves
    // WAYLAND_DISPLAY to empty gets the *default* socket, which on a developer
    // machine is their real session.
    let source = smithay::wayland::socket::ListeningSocketSource::new_auto()
        .context("binding a wayland socket")?;
    let socket_name = source.socket_name().to_string_lossy().into_owned();
    state.socket_name = socket_name.clone();
    crate::wm::link::set_wayland_socket(std::ffi::OsStr::new(&socket_name));

    // X11 clients, if XWayland is installed. Started before the socket source
    // so that a client launched from a script's startup has a display to find.
    let loop_handle = event_loop.handle();
    state.explicit_sync.sender = Some(crate::explicit_sync::install(&loop_handle, |state| state)?);
    let x11_coming = crate::xwayland::start(&loop_handle, &display_handle);
    crate::calls::listen(&loop_handle, &mut state, |state| state);

    event_loop
        .handle()
        .insert_source(source, |client_stream, _, state| {
            if let Err(err) = state
                .display_handle
                .insert_client(client_stream, std::sync::Arc::new(ClientState::default()))
            {
                tracing::warn!(?err, "rejecting a client we could not insert");
            }
        })
        .map_err(|e| anyhow::anyhow!("inserting the socket source: {e}"))?;

    event_loop
        .handle()
        .insert_source(
            smithay::reexports::calloop::generic::Generic::new(
                display,
                smithay::reexports::calloop::Interest::READ,
                smithay::reexports::calloop::Mode::Level,
            ),
            |_, display, state| {
                // SAFETY: Smithay requires this to be unsafe because the display
                // must not be dispatched re-entrantly. It is dispatched only
                // here, from a single-threaded event loop, so that holds.
                #[allow(unsafe_code)]
                let dispatched = unsafe { display.get_mut().dispatch_clients(state) };
                dispatched?;
                // XWayland grab destruction has no handler callback in Smithay.
                // Reconcile before deciding whether an idle output needs a frame.
                state.refresh_inhibitors();
                Ok(smithay::reexports::calloop::PostAction::Continue)
            },
        )
        .map_err(|e| anyhow::anyhow!("inserting the display source: {e}"))?;

    // Qt's timers, between frames. See `qml::wake`.
    let mut qt = crate::qml::wake::Wake::insert(
        &event_loop.handle(),
        |state: &Solium| state.clock.now(),
        |state: &mut Solium, changed| {
            state.redraw |= changed;
            state.settle_scenes();
        },
    )?;

    // The desktop folder's inotify watch, so a file that appears or
    // disappears is seen on an otherwise idle desktop instead of waiting for
    // some unrelated redraw to reach `publish_models`. `None` only when
    // `folder::Watcher::new` could not prepare it, already warned there.
    if let Some(folder_watch) = state.folder_watcher.source() {
        event_loop
            .handle()
            .insert_source(
                smithay::reexports::calloop::generic::Generic::new(
                    folder_watch,
                    smithay::reexports::calloop::Interest::READ,
                    smithay::reexports::calloop::Mode::Level,
                ),
                |_, _, state: &mut Solium| {
                    // Drained here, not on the next drawn frame: the source is
                    // level-triggered, so left readable with nothing drawing it
                    // would wake the loop on every iteration
                    // (`one_poll_drains_everything_buffered_so_the_source_is_not_left_readable`).
                    if state.folder_watcher.poll() {
                        state.folder_changed = true;
                        state.redraw = true;
                    }
                    Ok(smithay::reexports::calloop::PostAction::Continue)
                },
            )
            .map_err(|e| anyhow::anyhow!("watching the desktop folder: {e}"))?;
    }

    // Automatic reload (#223): the same epoll-mirrored inotify shape as the
    // desktop folder watch above, over the configuration directories
    // `crate::autoreload::watch_roots` names instead. A change there does
    // not reload at once -- it notes the time and arms a one-shot,
    // self-rescheduling timer for the configured quiet period, so a burst of
    // saves still reloads only once (`tty.rs`'s own copy of this has the
    // fuller comment). Unlike the hardware backend, there is no
    // `reapply_input_settings` to run after: the nested backend holds no
    // real libinput devices (`crate::input::devices::Registry`'s own note).
    if let Some(reload_watch) = state.autoreload_watcher.source() {
        let timer_handle = loop_handle.clone();
        loop_handle
            .insert_source(
                smithay::reexports::calloop::generic::Generic::new(
                    reload_watch,
                    smithay::reexports::calloop::Interest::READ,
                    smithay::reexports::calloop::Mode::Level,
                ),
                move |_, _, state: &mut Solium| {
                    if state.autoreload_watcher.poll() {
                        let now = state.clock.now();
                        let quiet = Duration::from_millis(state.autoreload_settings.quiet_ms);
                        state.autoreload_debounce.note(now, quiet);
                        if !state.autoreload_timer_armed {
                            state.autoreload_timer_armed = true;
                            let armed = timer_handle.insert_source(
                                Timer::from_duration(quiet),
                                |_, (), state: &mut Solium| {
                                    let now = state.clock.now();
                                    // `decide_timer_outcome` re-checks
                                    // `automatic`, not only the fd callback
                                    // above that armed this timer: nothing
                                    // keeps the token to cancel it by, so a
                                    // change noted just before `automatic`
                                    // turns off must still be refused here.
                                    match crate::autoreload::decide_timer_outcome(
                                        state.autoreload_settings.automatic,
                                        &mut state.autoreload_debounce,
                                        now,
                                    ) {
                                        crate::autoreload::TimerOutcome::Reload => {
                                            state.autoreload_timer_armed = false;
                                            state.reload();
                                            TimeoutAction::Drop
                                        }
                                        crate::autoreload::TimerOutcome::Wait(remaining) => {
                                            TimeoutAction::ToDuration(remaining)
                                        }
                                        crate::autoreload::TimerOutcome::Drop => {
                                            state.autoreload_timer_armed = false;
                                            TimeoutAction::Drop
                                        }
                                    }
                                },
                            );
                            if armed.is_err() {
                                state.autoreload_timer_armed = false;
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
            .map_err(|e| anyhow::anyhow!("watching the configuration for automatic reload: {e}"))?;
    }

    // The app_id is stable and specific so the host compositor can be told
    // where to put this window and to leave the focus alone -- developing a
    // compositor should not steal focus from whatever is already running.
    // Do not wait for the host's vblank.
    //
    // Smithay already asks for this the proper way — `init_from_attributes`
    // passes `vsync: false`, which becomes an EGL swap interval of zero — and
    // the NVIDIA driver ignores it. Its own default wins unless this variable
    // says otherwise, so the request has to be made twice, in two languages.
    //
    // It has to be off. A nested compositor that blocks in `eglSwapBuffers`
    // waiting for a host that has stopped servicing its surface does not
    // stutter, it stops: the whole event loop is in that call, so no client is
    // answered, no input is read, and nothing in the log says why.
    //
    // The way to hit it is to let the machine go to sleep. The host stops
    // compositing, the vblank being waited for never arrives, and the session
    // is dead when you come back to it — which is how this was found, and it is
    // worth naming because it is not a thing anyone thinks to test. Backtrace
    // from a real one:
    //
    //     WlEglSurface::swap_buffers
    //     EGLSurface::swap_buffers
    //     WinitGraphicsBackend::submit
    //     solium::winit::run
    //
    // The host composites this window anyway, so waiting for its refresh buys
    // nothing even when it works. Set here rather than in a script so that
    // running the binary directly cannot hit it, and only if it is unset, so
    // anyone who wants the other behaviour can still ask for it.
    if std::env::var_os("__GL_SYNC_TO_VBLANK").is_none() {
        // SAFETY: single-threaded at this point -- this runs before the event
        // loop, the renderer, and any thread that could read the environment.
        #[expect(
            unsafe_code,
            reason = "setting an environment variable before EGL reads it"
        )]
        unsafe {
            std::env::set_var("__GL_SYNC_TO_VBLANK", "0");
        }
    }

    let (mut backend, mut winit) = winit::init_from_attributes::<GlesRenderer>(
        WindowAttributes::default()
            .with_title("Solium (nested)")
            .with_name("solium-nested", "solium-nested")
            .with_inner_size(LogicalSize::new(1600.0, 900.0)),
    )
    .map_err(|e| anyhow::anyhow!("initialising the winit backend: {e}"))?;
    // Whose imports a departing window's picture is read from. See
    // `crate::remains`.
    state.textures = Some(crate::remains::Textures::Gles(
        smithay::backend::renderer::Renderer::context_id(backend.renderer()),
    ));
    if crate::pacing::enabled() {
        let timer = crate::gputime::Timer::new(backend.renderer());
        tracing::info!(
            supported = timer.supported(),
            "pacing: GPU time per pass, from GL_EXT_disjoint_timer_query"
        );
        state.timer = Some(timer);
    }
    if crate::pacing::enabled()
        && let Ok(device) = smithay::backend::egl::EGLDevice::device_for_display(
            backend.renderer().egl_context().display(),
        )
        && let Ok(Some(node)) = device.try_get_render_node()
    {
        crate::clocks::start(node.major(), node.minor());
    }

    // The same hardware buffer sharing the hardware backend offers, so that a
    // client taking the fast path is exercised here rather than first
    // discovered on a TTY where nothing can be read.
    if std::env::var_os("SOLIUM_NO_DMABUF").is_none() {
        let formats: Vec<_> = backend
            .renderer()
            .egl_context()
            .dmabuf_texture_formats()
            .iter()
            .copied()
            .collect();
        let feedback = (|| -> Result<_> {
            anyhow::ensure!(!formats.is_empty(), "the renderer has no DMA-BUF formats");
            let device = smithay::backend::egl::EGLDevice::device_for_display(
                backend.renderer().egl_context().display(),
            )?;
            let node = device
                .try_get_render_node()?
                .context("the EGL device has no accessible DRM node")?;
            let node = node
                .node_with_type(smithay::backend::drm::NodeType::Render)
                .context("the EGL device has no render node")??;
            let feedback = DmabufFeedbackBuilder::new(node.dev_id(), formats)
                .build()
                .context("building nested DMA-BUF feedback")?;
            Ok((feedback, node.dev_id()))
        })();
        match feedback {
            Ok((feedback, node)) => {
                // Recording and portal clients need the actual allocation
                // device, not a version-3 format list with no device feedback.
                state.capture_gpu = crate::capture_target::Offered::by(backend.renderer(), node);
                state.dmabuf_global = Some(
                    state
                        .dmabuf_state
                        .create_global_with_default_feedback::<Solium>(&display_handle, &feedback),
                );
                tracing::info!("advertising nested dmabuf with device feedback");
            }
            Err(err) => {
                tracing::warn!(
                    ?err,
                    "no nested dmabuf feedback: clients will use shared memory"
                );
            }
        }
    }

    if state.dmabuf_global.is_some() {
        let device = render_node_fd(&mut backend);
        match device {
            Ok(device) => state.explicit_sync.enable(&display_handle, device, true),
            Err(err) => tracing::info!(?err, "nested explicit sync unavailable"),
        }
    }

    let size = backend.window_size();
    // The host's actual refresh, not an assumed 60: a client pacing itself to
    // the wrong number is a client that misses frames on purpose.
    let refresh = backend
        .window()
        .current_monitor()
        .and_then(|monitor| monitor.refresh_rate_millihertz())
        .and_then(|rate| i32::try_from(rate).ok())
        .unwrap_or(60_000);
    // One window, and as many monitors inside it as asked for. Side by side,
    // sharing the window's width.
    //
    // This exists because nested and hardware are different compositors, and
    // that has already cost this project a cursor that was invisible for its
    // entire life. Multi-monitor is the single-output assumption removed from a
    // dozen places, and every one of them would otherwise be developed against
    // a backend where the assumption is still true and then discovered on a
    // TTY, where nothing can be read and every attempt costs a session.
    //
    // The picture is the honest one: each of these gets its own layer map, its
    // own work area, its own elements built at its own origin. What it cannot
    // simulate is a second *pipeline* — one refresh rate, one page flip, one
    // buffer — which is exactly the part `tty.rs` owns.
    let count = dev::outputs();
    // The window's pixels, split between the monitors. Each one's *logical*
    // size is this divided by its own scale, which is what `output_geometry`
    // works out and what `place_outputs` lays out.
    let width = (size.w / i32::try_from(count).unwrap_or(1)).max(1);
    let mut outputs = Vec::new();
    for index in 0..count {
        let mode = Mode {
            size: (width, size.h).into(),
            refresh,
        };
        let output = Output::new(
            if count == 1 {
                "winit".to_owned()
            } else {
                format!("winit-{}", index + 1)
            },
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Solium".into(),
                model: "Winit".into(),
            },
        );
        // Kept, unlike before: a `GlobalId` is a handle and not a guard, so
        // taking a nested monitor away needs this to remove it with. See
        // `SOLIUM_OUTPUTS_AT`.
        let global = output.create_global::<Solium>(&display_handle);
        output.change_current_state(
            Some(mode),
            Some(Transform::Flipped180),
            None,
            Some((0, 0).into()),
        );
        output.set_preferred(mode);
        // Mapped anywhere; `place_outputs` decides where. Doing it in one place
        // means the nested backend and the hardware get the same arrangement
        // from the same configuration.
        state.space.map_output(&output, (0, 0));
        outputs.push((output, global));
    }
    state.place_outputs();
    if count > 1 {
        tracing::info!(count, width, "nested with more than one monitor");
    }
    // The output every device's absolute positions are measured against: the
    // window is one surface, so a position in it spans all of them.
    let output = outputs
        .first()
        .map(|(output, _)| output.clone())
        .ok_or_else(|| anyhow::anyhow!("no outputs: SOLIUM_OUTPUTS must be at least 1"))?;

    // The window manager is started before the first frame so a mode can be
    // triggered immediately. One that will not start is replaced by the
    // shipped configuration rather than refusing to start
    // (`Solium::first_scripts`).
    let scripts = state.first_scripts(crate::wm::Which::Chosen);
    // Here, with the configuration read and nothing drawn yet: every scene is
    // built after this, and one built undecided would start Qt on software.
    // See `qml::renderer::an_undecided_process_is_software`.
    let qml = scripts.as_ref().map(Scripts::qml).unwrap_or_default();
    let renderer = crate::qml::renderer::decide(crate::qml::renderer::Entry::Nested, &qml);
    // Asked for, the GPU path renders scenes into buffers from the host's
    // render node, the one the window is drawn with: what lets a scene in Qt
    // Quick 3D, which the software path cannot draw, be seen nested. Before
    // any scene is built, since one built without an allocator refuses for
    // the rest of its life (`tty.rs` says the same).
    if renderer == crate::qml::renderer::Renderer::Gpu {
        match render_node_fd(&mut backend)
            .and_then(|fd| GbmDevice::new(fd).context("creating the GBM device"))
        {
            Ok(gbm) => crate::qml::set_allocator(gbm),
            Err(err) => tracing::warn!(
                ?err,
                "no render node for QML scenes on the GPU nested: none will draw"
            ),
        }
    }
    // How a GPU scene's buffer is sized, before any scene is built:
    // `qml.buffers` (`qml::buffers`), read here as the renderer is.
    crate::qml::buffers::configure(qml.buffers.unwrap_or_default());
    // Nested, the session this window is in keeps its own environment: this
    // tells nobody unless `SOLIUM_SESSION_BUS` names a bus. See `session.rs`.
    // The wallet's login socket is the host session's, never this one's.
    let settings = scripts.as_ref().map(Scripts::session).unwrap_or_default();
    signals.stop_timeout(settings.stop_timeout);
    state.session = crate::session::Session::begin(
        settings,
        crate::session::Place::Nested,
        dev::session_bus(),
        None,
    );
    state.session.wayland(&socket_name);
    if !x11_coming {
        state.session.x11(None);
    }
    // Before the scripts, same as the session: see `tty.rs`.
    state.logind.begin(
        crate::session::Place::Nested,
        dev::logind_bus(),
        crate::logind::Settings::default(),
    );
    state.wm_watch = Some(crate::wm::Watch::new(event_loop.handle(), |state| state));
    state.start_scripts(scripts);
    // After the scripts, so that `idle.dbus_inhibit = false` owns nothing even
    // for a moment (`idle_dbus_inhibit_false_owns_nothing`), and by the
    // session's rule, so that a nested run owns it only on the bus
    // `SOLIUM_SESSION_BUS` names
    // (`a_nested_run_owns_no_name_unless_it_is_given_a_bus`).
    state
        .idle
        .serve_dbus(crate::session::Place::Nested, dev::session_bus());
    // And org.freedesktop.Notifications, by the same rule.
    state
        .services
        .notifications
        .permit(crate::session::Place::Nested, dev::session_bus());
    // And org.kde.StatusNotifierWatcher, the tray, by the same rule.
    state
        .services
        .tray
        .permit(crate::session::Place::Nested, dev::session_bus());
    // And the media players (#379), by the same rule.
    state
        .services
        .media
        .permit(crate::session::Place::Nested, dev::session_bus());
    // And the machine's own services (#167): none of them, unless
    // `SOLIUM_SYSTEM_BUS` names a bus.
    state.services.system.permit(
        crate::session::Place::Nested,
        dev::system_bus(),
        dev::backlight(),
        dev::iio(),
    );

    // The screens exist and the scripts have loaded: whichever came second,
    // this is the first moment a script can be told where the monitors are.
    state.monitors_ready();

    // Damage is tracked against the window. With one monitor the window *is*
    // the output, so the output's own tracker is right; with several the window
    // is the desk and each monitor is a texture on it, so it is built from the
    // window's size instead.
    let mut damage_tracker = if outputs.len() > 1 {
        OutputDamageTracker::new(size, 1.0, Transform::Flipped180)
    } else {
        OutputDamageTracker::from_output(&output)
    };
    // Which of the frames it records the window shows: a captured one is
    // drawn and not shown, and the window's buffer ages count only those
    // shown. See `crate::ages`.
    let mut ages = crate::ages::Ages::default();
    // Where each monitor sits in the global space. Refreshed every frame rather
    // than held, because `super+shift+r` can rearrange them.
    let mut screens: Vec<Rectangle<i32, smithay::utils::Logical>> = Vec::new();
    let mut monitors = crate::offscreen::Screens::new();
    // The monitors that are off, and have been drawn black. Nested there is
    // no display to switch off, so off is black and then not drawn at all:
    // see "What off is, per backend" in `power.rs`. No test reaches this
    // loop; `every_way_a_monitor_goes_off_and_on_is_one_step_at_a_time` is
    // the sequence it follows.
    let mut dark: Vec<Output> = Vec::new();

    // Frames are captured a few ticks in, not on the first one: a client that
    // has just been configured has not drawn yet, and a capture of an empty
    // compositor is exactly the misleading result this exists to avoid.
    let mut capture = dev::capture_path();
    let mut settled = 0_u32;

    // Dev knobs, both documented in dev/README.md. They exist so the transform
    // path can be exercised and photographed without a human at the keyboard,
    // which is the only way this becomes a regression test later.
    let capture_at = dev::capture_at();
    let mut capture_remaining = dev::capture_frames();
    let capture_interval = dev::capture_interval();
    let mut capture_due = capture_at;
    let mut capture_index = 0_usize;
    let mut triggers = dev::triggers();
    let mut clicks = dev::clicks();
    let mut drags = dev::drags();
    let mut moves = dev::moves();
    // Drags and moves under way, a step each pass until they arrive (#498).
    let mut journeys: Vec<synth::Journey> = Vec::new();
    let mut touches = dev::touches();
    let mut keys = dev::keys();
    let mut screen_changes = dev::outputs_at();
    let mut loadings = dev::loading_at();
    // Reversed so `last` is the *earliest*, which is what the `while ... pop`
    // below wants. `drags` was the one list that missed this, so with more than
    // one drag none fired until the latest was due and then they all fired at
    // once, newest first. A single drag is the same list either way, which is
    // why it went unnoticed through a dozen tests.
    triggers.reverse();
    clicks.reverse();
    loadings.reverse();
    drags.reverse();
    moves.reverse();
    touches.reverse();
    keys.reverse();
    screen_changes.reverse();

    // Frame pacing, reported periodically. Latency is the thing this
    // compositor will be judged on, and "it feels laggy" is not something that
    // can be acted on without a number.
    let mut frames = 0_u32;
    let mut window_started = Duration::ZERO;

    // Which host monitor the nested window landed on cannot be asked for at
    // startup: a Wayland client learns its output only when the host sends
    // wl_surface.enter, which is after the first frames. So it is reported once,
    // as soon as it is knowable.
    let mut monitor_reported = false;

    // Said once at startup, so every session log records which way captures
    // ran: `dev::tests::the_fence_wait_stays_on_unless_switched_off`.
    crate::dev::fence_wait();

    // Deliberately not exported into our own environment: clients need it in
    // *theirs*, and silently inheriting it is how a nested client ends up on the
    // developer's real session.
    tracing::info!(socket = %socket_name, "solium is up -- run clients with WAYLAND_DISPLAY set to this");

    let mut resized = false;
    loop {
        let status = winit.dispatch_new_events(|event| match event {
            WinitEvent::Resized { size, .. } => {
                // Every monitor, not just the first. Resizing only `output`
                // gave the left-hand screen the whole window's width, so it
                // then covered the right-hand one — and a pointer over the
                // second monitor was answered with the first, which is a
                // window opening on the screen you are not looking at.
                let count = i32::try_from(outputs.len()).unwrap_or(1).max(1);
                let width = (size.w / count).max(1);
                let wanted = (width, size.h).into();
                for (monitor, _) in &outputs {
                    // Only a size that changed: the host also sends this for
                    // a window that was moved or refocused, and each one
                    // that resized is a `monitors` event for the scripts.
                    // The refresh is the host monitor's, as it was made.
                    let current = monitor.current_mode();
                    if current.map(|mode| mode.size) != Some(wanted) {
                        let mode = Mode {
                            size: wanted,
                            refresh: current.map_or(60_000, |mode| mode.refresh),
                        };
                        monitor.change_current_state(Some(mode), None, None, None);
                        // Their positions depend on their widths, so the
                        // arrangement is decided again rather than kept.
                        resized = true;
                    }
                }
            }
            WinitEvent::Input(event) => {
                // The union, not one monitor: the host reports a position
                // within the *window*, and the window is every monitor at
                // once. Measuring against `outputs[0]` would squeeze the whole
                // window into the left-hand screen.
                let region = state
                    .displays_region()
                    .unwrap_or_else(|| Rectangle::from_size(size.to_logical(1)));
                crate::input::handle(&mut state, region, event);
            }
            WinitEvent::Focus(focused) => {
                tracing::info!(focused, "nested window focus changed");
                // A key held as the nested window lost focus comes up in
                // another window, where we never hear it, so a binding
                // repeating on it stops here. The nested equivalent of a VT
                // switch.
                if !focused {
                    state.held_binding = None;
                    crate::input::operation::let_go(&mut state);
                    state.buttons_down.clear();
                }
            }
            _ => {}
        });

        if let PumpStatus::Exit(_) = status {
            tracing::info!("window closed, shutting down");
            break;
        }

        // The same request the hardware backend honours. Nested it means
        // closing the window rather than handing back a VT, but a binding that
        // works on one backend and silently does nothing on the other is worse
        // than not having it.
        if matches!(state.request, Some(crate::state::Request::Reload)) {
            state.request = None;
            state.reload();
        }
        if matches!(state.request.take(), Some(crate::state::Request::Quit)) {
            tracing::info!("asked to stop");
            break;
        }

        if !monitor_reported && let Some(monitor) = backend.window().current_monitor() {
            let position = monitor.position();
            tracing::info!(
                monitor = monitor.name().unwrap_or_else(|| "unknown".to_owned()),
                x = position.x,
                y = position.y,
                "nested window is on this host monitor"
            );
            monitor_reported = true;
        }

        // Once for every resize this dispatch brought, however many: a host
        // dragging the window's edge sends one per step.
        if resized {
            resized = false;
            state.outputs_resized();
        }

        screens.clear();
        screens.extend(
            state
                .displays()
                .filter_map(|output| state.space.output_geometry(output)),
        );

        // A nested monitor is here whatever the arrangement turns off, so one
        // with no connector that it left out can go at once.
        if std::mem::take(&mut state.rescan_outputs) {
            state.displays_rescanned();
        }

        // Read once for the whole iteration, so everything animating in this
        // frame agrees about when "now" is.
        let now = state.clock.now();

        // Scripted input, fired through the same paths a keypress and a click
        // take. A knob that bypassed them would prove the knob works.
        while triggers.last().is_some_and(|(at, _)| now >= *at) {
            if let Some((_, combo)) = triggers.pop() {
                tracing::info!(combo, "scripted trigger");
                state.trigger(&combo);
            }
        }
        // A nested monitor going away and coming back. The DRM half of hotplug
        // needs a cable; this half -- what a layout does with a window whose
        // monitor has gone -- is identical nested, and it is the half that has
        // broken twice.
        while screen_changes.last().is_some_and(|(at, _)| now >= *at) {
            if let Some((_, wanted)) = screen_changes.pop() {
                tracing::info!(wanted, have = outputs.len(), "scripted monitor change");
                while outputs.len() > wanted {
                    let Some((output, global)) = outputs.pop() else {
                        break;
                    };
                    tracing::info!(monitor = output.name(), "monitor gone");
                    dark.retain(|each| each != &output);
                    state.monitor_gone(&output, global);
                }
                while outputs.len() < wanted {
                    let index = outputs.len();
                    let output = Output::new(
                        format!("winit-{}", index + 1),
                        PhysicalProperties {
                            size: (0, 0).into(),
                            subpixel: Subpixel::Unknown,
                            make: "Solium".into(),
                            model: "Winit".into(),
                        },
                    );
                    let global = output.create_global::<Solium>(&display_handle);
                    let mode = Mode {
                        size: (width, size.h).into(),
                        refresh,
                    };
                    output.change_current_state(
                        Some(mode),
                        Some(Transform::Flipped180),
                        None,
                        Some((0, 0).into()),
                    );
                    output.set_preferred(mode);
                    state.space.map_output(&output, (0, 0));
                    tracing::info!(monitor = output.name(), "monitor arrived");
                    outputs.push((output, global));
                }
                // The same call the hardware backend makes, which is the whole
                // point of this knob existing.
                state.settle_monitors();
            }
        }

        while touches.last().is_some_and(|sample| now >= sample.at) {
            if let Some(sample) = touches.pop() {
                let region = state
                    .displays_region()
                    .unwrap_or_else(|| Rectangle::from_size(size.to_logical(1)));
                let time = u64::try_from(sample.at.as_micros()).unwrap_or(u64::MAX);
                match sample.phase {
                    dev::TouchPhase::Down => {
                        synth::touch_down(&mut state, region, sample.slot, sample.point, time)
                    }
                    dev::TouchPhase::Motion => {
                        synth::touch_motion(&mut state, region, sample.slot, sample.point, time)
                    }
                    dev::TouchPhase::Up => synth::touch_up(&mut state, region, sample.slot, time),
                    dev::TouchPhase::Cancel => synth::touch_cancel(&mut state, region),
                }
                synth::touch_frame(&mut state, region);
            }
        }
        while drags.last().is_some_and(|drag| now >= drag.at) {
            if let Some(drag) = drags.pop() {
                tracing::info!(?drag, "scripted drag");
                let region = state
                    .displays_region()
                    .unwrap_or_else(|| Rectangle::from_size(size.to_logical(1)));
                if drag.over.is_zero() {
                    synth::drag_holding(&mut state, region, &drag, 12);
                } else {
                    journeys.push(synth::Journey::begin(&mut state, region, now, &drag, true));
                }
            }
        }
        while moves.last().is_some_and(|step| now >= step.at) {
            if let Some(step) = moves.pop() {
                tracing::info!(?step, "scripted pointer move");
                let region = state
                    .displays_region()
                    .unwrap_or_else(|| Rectangle::from_size(size.to_logical(1)));
                journeys.push(synth::Journey::begin(&mut state, region, now, &step, false));
            }
        }
        if !journeys.is_empty() {
            let region = state
                .displays_region()
                .unwrap_or_else(|| Rectangle::from_size(size.to_logical(1)));
            journeys.retain(|journey| !journey.step(&mut state, region, now));
        }
        while keys.last().is_some_and(|(at, _)| now >= *at) {
            if let Some((at, combo)) = keys.pop() {
                tracing::info!(combo, "scripted key");
                let region = state
                    .displays_region()
                    .unwrap_or_else(|| Rectangle::from_size(size.to_logical(1)));
                let time = u64::try_from(at.as_millis()).unwrap_or(u64::MAX);
                synth::key(&mut state, region, &combo, time);
            }
        }
        while loadings.last().is_some_and(|(at, _)| now >= *at) {
            if let Some((_, program)) = loadings.pop() {
                tracing::info!(program, "scripted loading window");
                state.begin_loading(&program, None);
            }
        }
        while clicks.last().is_some_and(|(at, _)| now >= *at) {
            if let Some((_, (x, y))) = clicks.pop() {
                tracing::info!(x, y, "scripted click");
                state.trigger_click(x, y);
            }
        }

        let size = backend.window_size();
        let damage = Rectangle::from_size(size);

        // What each monitor does this frame, in `screens` order.
        let steps: Vec<(Option<Output>, Step)> = screens
            .iter()
            .map(|screen| step_of(&state, &dark, *screen))
            .collect();
        // A monitor going black or coming back needs a frame whatever else
        // does, and one drawn in full; every one resting needs none at all.
        let changing = steps
            .iter()
            .any(|(_, step)| matches!(step, Step::Blank | Step::Wake));
        let resting = !steps.is_empty() && steps.iter().all(|(_, step)| *step == Step::Rest);
        let pictures = steps
            .iter()
            .any(|(_, step)| matches!(step, Step::Draw | Step::Wake));

        // How many frames ago this buffer was last drawn, which is what lets
        // the damage tracker work out what is stale in it. Passing 0 means
        // "contents unknown", and the tracker then redraws everything every
        // frame and reports damage every frame — an idle compositor that never
        // stops rendering, which is exactly what it was doing.
        //
        // Zero while locked, which asks for the whole screen every time. A
        // damage-tracked frame only redraws what changed and trusts the rest
        // of the buffer to still hold the previous frame -- and the buffers in
        // a swapchain outlive the lock, so one of them holds a picture of the
        // desktop from before it. Getting the age wrong by one anywhere in the
        // loop would put that picture back on screen through the gaps in the
        // damage, which is the one thing a lock screen may never do. A locked
        // screen is static, so the whole cost of this is a full redraw on the
        // handful of frames a lock screen ever draws.
        //
        // **In the tracker's frames, not the window's.** The window counts
        // the frames it was shown, and a captured frame is drawn and never
        // shown, so its age handed straight over leaves out a frame of damage:
        // the strip a moving window uncovered in it stays where its edge was
        // (#235, #179). `ages::tests::a_frame_drawn_and_not_shown_leaves_no_stale_strip`.
        let age = if state.lock.is_some() || changing {
            0
        } else {
            ages.for_tracker(backend.buffer_age().unwrap_or(0))
        };

        // Before the frame is decided: a drag that moved since the last one is
        // applied once, here, however many times the mouse reported it. See
        // `settle_resize`.
        // And a move drag's last motion, told once (#452). Before the
        // resize, so a window a listener restores is placed in this frame.
        crate::input::operation::end_of_pass(&mut state);
        // What this pass told the window manager without waiting (its
        // fingers, its drags), sent, and answered in time for the frame:
        // `wm::before_frame`.
        crate::wm::before_frame(&mut state, true);
        state.settle_resize();
        // What the focused text field said since the last pass, told to the
        // configuration once, so a pill it moves to the caret is in this
        // frame: `text_input::tests::text_input_is_told_when_the_caret_moves_once_a_pass`.
        state.settle_text_input();
        // The clipboard and the drags scenes and applications share.
        crate::exchange::settle(&mut state, &loop_handle);
        crate::window_scene::settle(&mut state, &loop_handle, |state| state);
        // **Out to the clients now, not after the frame.** A drag's new size was
        // decided just above and sat in the clients' buffers until the frame was
        // drawn, so every configure carried a pointer position that much older
        // by the time it arrived -- as did every input event this pass delivered.
        // Measured nested on 2026-10-16 with a client that reads each configure
        // the moment it arrives: 3.5 ms from the pointer to the configure, 2.1 ms
        // with this, Hyprland 1.9 ms through the same host. On a monitor it is the
        // render time of whichever pass drew. The flush at the end of the pass
        // still sends what drawing adds: the frame callbacks.
        let _ = state.display_handle.flush_clients();
        // And a Wayland client waiting on an X11 client's clipboard. Here
        // because this is where a loop handle exists; see `settle_selection`.
        crate::xwayland::settle_selection(&mut state, &loop_handle);

        // A capture that is due needs a frame to be captured *from*. Asked for
        // rather than assumed: with drawing gated on damage a still screen
        // draws nothing, and a capture of a still screen is exactly what most
        // of these tests want to look at.
        if capture_due.is_some_and(|at| now >= at) && capture_remaining > 0 {
            state.redraw = true;
        }

        // Drawn when something has changed, and not otherwise -- the same test
        // the hardware backend makes, and deliberately so. This loop used to
        // draw every iteration, which meant every animation was developed and
        // verified against a compositor that redrew whatever happened. A
        // missing damage signal is invisible here and obvious on the hardware,
        // which is the worst possible way round.
        let wanted = (state.redraw || state.animating || changing) && !resting;
        // Cleared before drawing, not after: a client that commits while we are
        // rendering has damaged the *next* frame, not this one.
        state.take_redraw();
        // And every commit applied by now is in the frame it draws (#76):
        // `fifo::latch`. One window shows every monitor.
        if wanted {
            let at = crate::pacing::monotonic_now();
            for output in state.displays() {
                crate::fifo::latch(output, at);
            }
        }

        // `SOLIUM_PACING`, and only over the part of the loop that draws. An
        // iteration that decided not to draw is not a frame that was slow --
        // it is the compositor correctly doing nothing, and counting it would
        // put the idle timeout below into the measurement.
        //
        // Nested is not the hardware, and the difference is stated in the
        // README: there is one window, one swap and no page flip. What it
        // *does* exercise, with the real Qt and the real driver, is every phase
        // above the commit -- which is where this instrument's own correctness
        // lives.
        let pace = if wanted {
            let pace = crate::pacing::frame();
            // GPU time, read passes later: `gputime::tests::a_pass_is_read_three_passes_later_and_never_waited_for`.
            // After `age` was read above, and before anything is drawn: this
            // `with_context` leaves the window's surface uncurrent until the
            // window's own render makes it current again. `bind()` does not
            // (smithay 0.7), so a pass whose window draw finds no damage
            // leaves it so, and the next pass's `buffer_age()` fails and draws
            // in full: seen nested, a cost of measuring that the TTY, which
            // has no window surface, does not pay.
            if let Some(timer) = state.timer.as_mut() {
                timer.begin_pass(backend.renderer(), pace.serial());
                for (pass, gpu) in timer.take_resolved() {
                    crate::pacing::gpu_resolved(pass, gpu);
                }
            }
            pace
        } else {
            // Nothing to draw. No `timer.idle` here, unlike the TTY: a
            // `with_context` now would leave the window's surface uncurrent,
            // and the next pass's `buffer_age()` (read before anything is
            // drawn) would fail with EGL_BAD_SURFACE and fall back to 0, a
            // full redraw. The next `begin_pass` resolves what is in; a parked
            // report is sent now without waiting for it.
            // `pacing::tests::idle_flushes_a_parked_report`.
            crate::pacing::idle();
            crate::pacing::Frame::off()
        };
        if let Some(output) = state.displays().min_by_key(|output| frame_interval(output)) {
            pace.deadline(frame_interval(output), || output.name());
        }

        // A window being resized may draw its next size now, while this frame
        // of its last is drawn: `Solium::send_resize_frames_on`, as on the
        // hardware.
        if wanted && pictures {
            let wall = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            let lit: Vec<Output> = state
                .displays()
                .filter(|each| !state.power.is_off(each))
                .cloned()
                .collect();
            for each in &lit {
                state.send_resize_frames_on(each, wall, frame_interval(each));
            }
            let _ = state.display_handle.flush_clients();
        }

        // The renderer borrow must end before submit(), so rendering happens in
        // its own scope and only two flags escape.
        // Before the output buffer is bound: this pass binds framebuffers of
        // its own, and doing that underneath a bound output redirects the
        // whole frame into a texture. See `render::Prepared`.
        let source_buffers = if wanted && pictures {
            crate::explicit_sync::snapshot(&mut state)
        } else {
            Vec::new()
        };
        // Those with no display have passes of their own, below.
        let displays: Vec<Output> = state.displays().cloned().collect();
        let prepared = if wanted && pictures {
            let drawing = if state.virtual_monitors.is_empty() {
                crate::drawing::Drawing::every()
            } else {
                crate::drawing::Drawing::only(displays.iter().map(Output::name).collect())
            };
            render::prepare(&mut state, backend.renderer(), drawing)
        } else {
            render::Prepared::default()
        };

        // Before the output buffer is bound, alongside `prepare` and for the
        // same reason: a capture binds a framebuffer of its own, and doing
        // that underneath a bound output redirects the whole frame into it.
        {
            let _prep = crate::pacing::span(crate::pacing::Phase::Prep);
            crate::screencopy::settle(&mut state, backend.renderer(), &prepared, |output| {
                displays.contains(output)
            });
        }

        // The lock this frame is built under, and the monitors drawn into it:
        // once it is submitted, each of them has shown the lock. See "When
        // `locked` is sent" in `lock.rs`. No test reaches this loop.
        let built_under = state.lock_frame();
        let mut drawn: Vec<Output> = Vec::new();

        // Not `match backend.bind() { _ if !wanted => ... }`: the scrutinee runs
        // before the guard, so that acquired a buffer on every idle frame and
        // threw it away without ever submitting it. The host's EGL surface ends
        // up in a state it complains about at sixty errors a second.
        let (rendered, captured, failed) = if !wanted {
            (false, false, false)
        } else {
            match backend.bind() {
                Err(err) => {
                    tracing::warn!(?err, "could not bind the backend buffer, skipping frame");
                    (false, false, false)
                }
                Ok((renderer, mut framebuffer)) => {
                    // Every window reaches the screen through the presentation
                    // transform, so a mode cannot animate differently from the
                    // layout -- they are the same code path.
                    //
                    // One monitor takes the direct path, which is every
                    // ordinary nested run: elements straight into the window's
                    // buffer, damage tracked per element, nothing extra. More
                    // than one and each is drawn into a texture of its own
                    // first, because that is what having its own buffer means.
                    let elements = if screens.len() > 1 {
                        let mut whole = Vec::new();
                        // Each monitor takes its share of the window's
                        // *pixels*, and its logical size is that share divided
                        // by its own scale. So a 2x monitor's texture comes
                        // back twice as large in logical terms and exactly the
                        // share wide in pixels, and goes into the window one
                        // to one — which is the point: you are looking at the
                        // pixels that monitor would scan out, not a picture of
                        // them.
                        let mut at = 0.0_f64;
                        for (index, screen) in screens.iter().enumerate() {
                            let scale = state
                                .output_for(*screen)
                                .map_or(1.0, |output| output.current_scale().fractional_scale());
                            // Off: its share of the window is black, and its
                            // picture is not built.
                            if steps
                                .get(index)
                                .is_some_and(|(_, step)| matches!(step, Step::Blank | Step::Rest))
                            {
                                let pixels: smithay::utils::Size<i32, smithay::utils::Physical> = (
                                    ((f64::from(screen.size.w) * scale).ceil() as i32).max(1),
                                    ((f64::from(screen.size.h) * scale).ceil() as i32).max(1),
                                )
                                    .into();
                                whole.push(render::Element::Solid(
                                    smithay::backend::renderer::element::solid::SolidColorRenderElement::new(
                                        Id::new(),
                                        Rectangle::new(((at as i32), 0).into(), pixels),
                                        smithay::backend::renderer::utils::CommitCounter::default(),
                                        [0.0, 0.0, 0.0, 1.0],
                                        Kind::Unspecified,
                                    ),
                                ));
                                at += f64::from(pixels.w);
                                continue;
                            }
                            let Some((texture, pixels)) = monitors
                                .draw(&mut state, renderer, &prepared, index, *screen, scale)
                            else {
                                continue;
                            };
                            drawn.extend(state.output_for(*screen));
                            // One monitor's picture built. Counted here rather
                            // than at the submit below, because the submit is
                            // one window however many monitors are inside it.
                            pace.drew();
                            // `src` must be given whenever `size` is: Smithay
                            // defaults it to the drawn size, which crops the
                            // texture to its top-left corner instead of
                            // scaling it. Same trap `Decoration::frame`
                            // records, and it cost the same half hour again.
                            let source = Rectangle::from_size(
                                (f64::from(pixels.w), f64::from(pixels.h)).into(),
                            );
                            whole.push(render::Element::Screen(
                                TextureRenderElement::from_static_texture(
                                    Id::new(),
                                    renderer.context_id(),
                                    (at, 0.0),
                                    texture,
                                    1,
                                    Transform::Normal,
                                    None,
                                    Some(source),
                                    Some((pixels.w, pixels.h).into()),
                                    None,
                                    Kind::Unspecified,
                                ),
                            ));
                            at += f64::from(pixels.w);
                        }
                        whole
                    } else if steps
                        .first()
                        .is_some_and(|(_, step)| matches!(step, Step::Blank | Step::Rest))
                    {
                        // Off: nothing, over the black cleared below.
                        Vec::new()
                    } else {
                        let screen = screens.first().copied().unwrap_or_default();
                        let scale = state
                            .output_for(screen)
                            .map_or(1.0, |output| output.current_scale().fractional_scale());
                        drawn.extend(state.output_for(screen));
                        pace.drew();
                        render::elements(
                            &mut state,
                            renderer,
                            &prepared,
                            render::Picture::screen(screen, scale),
                        )
                    };
                    // Black when the one monitor there is is going off, and
                    // the usual grey behind everything otherwise.
                    let clear = if screens.len() <= 1
                        && steps.first().is_some_and(|(_, step)| *step == Step::Blank)
                    {
                        [0.0, 0.0, 0.0, 1.0]
                    } else {
                        [0.05, 0.05, 0.06, 1.0]
                    };

                    // As on the hardware backend: the frame is built and
                    // finished inside this call, so the mark brackets it and is
                    // dropped before anything looks at the result. See
                    // `qml::no_frame_in_flight`.
                    let frame = crate::qml::frame_in_flight();
                    let gles = crate::pacing::span(crate::pacing::Phase::Gles);
                    let result = damage_tracker.render_output(
                        renderer,
                        &mut framebuffer,
                        age,
                        &elements,
                        clear,
                    );
                    drop(gles);
                    drop(frame);
                    if let Err(err) = &result {
                        tracing::warn!(?err, "render failed");
                    }
                    let damaged = result.as_ref().is_ok_and(|output| output.damage.is_some());

                    let mut captured = false;
                    let due = match capture_due {
                        Some(at) => now >= at,
                        None => settled > CAPTURE_SETTLE_FRAMES,
                    };
                    if result.is_ok()
                        && due
                        && capture_remaining > 0
                        && let Some(path) = capture.as_ref()
                    {
                        captured = true;
                        // Numbered only when there is a sequence, so a single
                        // capture keeps the name it was given.
                        let path = if dev::capture_frames() > 1 {
                            numbered(path, capture_index)
                        } else {
                            path.clone()
                        };
                        match capture::take_frame(renderer, &framebuffer, size.w, size.h, &path) {
                            // When, on the compositor's clock: a burst's
                            // frames are as far apart as the passes that drew
                            // them, so a video made from them is paced by
                            // these, not by the interval asked for (#497).
                            Ok(()) => tracing::info!(
                                path = %path.display(),
                                at_us = u64::try_from(now.as_micros()).unwrap_or(u64::MAX),
                                "captured a frame"
                            ),
                            Err(err) => tracing::warn!(?err, "capturing a frame failed"),
                        }

                        capture_index += 1;
                        capture_remaining -= 1;
                        capture_due = if capture_remaining > 0 {
                            Some(now + capture_interval)
                        } else {
                            capture.take();
                            None
                        };
                    }

                    (result.is_ok() && damaged, captured, result.is_err())
                }
            }
        };

        // Reading the framebuffer back invalidates the bind, so a captured
        // frame is not presented. One frame of a 60 Hz window is not visible,
        // and attempting the submit anyway costs an EGL surface reallocation
        // that fails. The damage tracker has recorded it all the same, which
        // is what `ages` is told below.
        // Presentation feedback, nested.
        //
        // A compositor inside another compositor cannot know when the host
        // actually put the frame on a screen — there is no page flip here to
        // ask. So the callbacks are answered with the moment the frame was
        // handed over and *without* the Vsync flag, which is the protocol's way
        // of saying this timestamp is when it was submitted rather than when it
        // was shown. Discarding them instead would be worse: a client would
        // wait for an answer that never comes.
        if rendered
            && let Some(mut feedback) = state
                .displays()
                .next()
                .cloned()
                .map(|output| state.presentation_feedback(&output))
        {
            // CLOCK_MONOTONIC, because that is the clock id the clients were
            // told. Not `SystemTime`: that is the realtime clock and would be
            // off by the epoch, which is the one way to make this worse than
            // saying nothing.
            let refresh = std::time::Duration::from_micros(16_667);
            feedback.presented(
                smithay::utils::Clock::<smithay::utils::Monotonic>::new().now(),
                smithay::wayland::presentation::Refresh::variable(refresh),
                0,
                smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::empty(),
            );
        }

        if !source_buffers.is_empty() {
            crate::explicit_sync::submitted(&mut state, backend.renderer(), source_buffers);
            // bind() only describes a target. An empty frame actually makes
            // its host EGL surface current again, without changing its pixels.
            // The completion fence above already covers every client read.
            let size = backend.window_size();
            match backend.bind() {
                Ok((renderer, mut target)) => {
                    use smithay::backend::renderer::Frame as _;
                    let restored = renderer
                        .render(&mut target, size, Transform::Normal)
                        .and_then(|frame| frame.finish());
                    if let Err(err) = restored {
                        tracing::warn!(
                            ?err,
                            "restoring the nested output after its completion fence"
                        );
                    }
                }
                Err(err) => {
                    tracing::warn!(?err, "binding the nested output after its completion fence")
                }
            }
        }

        // The nested stand-in for the hardware's DRM commit: handing the frame
        // to the host. Measured under the same phase so the two backends read
        // the same way, with the caveat in `dev/README.md` that there is no
        // page flip here and the host may or may not block us.
        let shown = if rendered && !captured {
            let _commit = crate::pacing::span(crate::pacing::Phase::Commit);
            match backend.submit(Some(&[damage])) {
                // Handed to the host: as far as a nested compositor can see,
                // on the screen.
                Ok(()) => {
                    for output in &drawn {
                        state.frame_presented(output, built_under);
                    }
                    // A monitor drawn black is dark now, and one woken is lit.
                    for (output, step) in &steps {
                        let Some(output) = output else {
                            continue;
                        };
                        match step {
                            Step::Blank => {
                                tracing::info!(
                                    monitor = output.name(),
                                    "blanked: a nested monitor has no display to power off"
                                );
                                dark.push(output.clone());
                                state.output_dark(output);
                            }
                            Step::Wake => dark.retain(|each| each != output),
                            Step::Draw | Step::Darken | Step::Rest => {}
                        }
                    }
                    true
                }
                Err(err) => {
                    tracing::warn!(?err, "submit failed");
                    false
                }
            }
        } else {
            false
        };
        // Every frame the tracker recorded, and whether the window was shown
        // it: a capture, or a submit that failed, was not. A render that
        // failed reset the tracker, which keeps nothing old after it.
        // `ages::tests::a_frame_drawn_and_not_shown_leaves_no_stale_strip`.
        if rendered {
            ages.recorded(shown);
        } else if failed {
            ages.forget();
        }

        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        // Throttled to a lit monitor's refresh, not to nothing: see the note
        // on `send_frames` in tty.rs. Zero here means every client redraws as
        // fast as it can for as long as it is open. A window only a monitor
        // that is off shows is `send_dark_frames`', as on the hardware.
        //
        // Every lit monitor, as on the hardware, and not the first alone: a
        // layer or lock surface is told only by its own monitor's refresh
        // (`a_layer_surface_is_not_told_to_draw_by_a_monitor_it_is_not_on`),
        // so with `SOLIUM_OUTPUTS=2` a bar on the second would never be told.
        let lit: Vec<_> = state
            .displays()
            .filter(|each| !state.power.is_off(each))
            .cloned()
            .collect();
        for lit in &lit {
            state.send_frames_on(lit, wall, frame_interval(lit));
        }
        // To a window manager that asked for the frames, once in each refresh
        // of the host's however many of ours that is.
        if wanted && !state.frame_clocks.idle() {
            let lit: Vec<_> = state
                .displays()
                .filter(|each| !state.power.is_off(each))
                .cloned()
                .collect();
            for output in lit {
                let interval = frame_interval(&output);
                state.frame_passed(&output, interval);
            }
        }
        state.send_dark_frames(wall);

        settled = if state.space.elements().next().is_some() {
            settled.saturating_add(1)
        } else {
            0
        };

        // Retire transforms that have landed, so a settled window costs nothing
        // to draw, and learn whether anything still needs the next frame.
        {
            let _settle = crate::pacing::span(crate::pacing::Phase::Settle);
            state.settle(now);
        }
        pace.finish(state.panes.len());

        frames += 1;
        if now.saturating_sub(window_started) >= Duration::from_secs(2) {
            let elapsed = now.saturating_sub(window_started).as_secs_f64();
            let fps = f64::from(frames) / elapsed;
            tracing::debug!(fps = format!("{fps:.1}"), "frame pacing");
            frames = 0;
            window_started = now;
        }

        // The monitors with no connector that are due a pass. It leaves the
        // window's surface uncurrent, so the window's next frame is drawn in
        // full: a cost only this backend has.
        let _ = crate::virtual_monitors::pass(&mut state, backend.renderer(), false);
        state.follow_moving_effects();

        state.space.refresh();
        // A window that appeared or went away is a different screen, whatever
        // route it took there. Smithay drops a dead client's element during
        // `refresh` and tells nobody, so without this the last frame it was
        // in can sit there until something unrelated causes damage.
        if state.sync_panes() {
            state.redraw = true;
        }
        state.popups.cleanup();
        // Who has been idle long enough to be told about it. Once a frame
        // rather than on a timer: both loops wake at least every 16 ms, and
        // a notification that arrives up to one frame late is a notification
        // about somebody having left the room.
        crate::idle::settle(&mut state);
        // What logind's `Lock` and sleep signals ask for: see `logind.rs`.
        crate::logind::settle(&mut state);
        // What the services' threads heard, and their timers: `services`.
        crate::services::settle(&mut state);
        // What `run{}`'s children said, and the timers due, on the
        // same once-a-loop check (#472): `runs.rs`, `timers.rs`.
        crate::runs::settle(&mut state);
        crate::timers::settle(&mut state);
        // And the commits held by fifo and commit timing that no refresh
        // reached (#76): `fifo.rs`.
        crate::fifo::settle(&mut state);
        // What its reads, writes and watches came to, and its stores saved
        // when they changed (#473): `files.rs`.
        crate::files::settle(&mut state);
        state.settle_looks();
        // What the window manager answered after the compositor stopped
        // waiting for it, and one that has stopped, started again: `wm`.
        crate::wm::settle(&mut state);
        // The native lock's password check: the one place its yes unlocks.
        crate::lock_auth::settle(&mut state);
        // And the end of its exit, at `lock.exit_ms` whatever the scene does.
        crate::lock_scene::settle(&mut state);
        // And a key held for the scene holding the keyboard repeats, on the
        // same once-a-loop check (Ruling 14).
        // `input::tests::a_held_key_repeats_into_the_scene_at_the_keyboards_rate`.
        let now = state.clock.now();
        state.repeat_scene_key(now);
        // And a held binding that asked to repeat, on the same check (#224).
        // `input::tests::held`.
        state.repeat_binding(now);
        // And what every other person's hands are in the middle of.
        state.settle_other_seats(now);
        if let Err(err) = state.display_handle.flush_clients() {
            tracing::warn!(?err, "flushing clients failed");
        }

        // How long to wait for the next event, and the reason the drag used to
        // trail the cursor. A flat 16 ms caps the compositor at ~60 fps however
        // fast the display runs; on a 260 Hz screen the window lands four
        // frames behind the pointer. While anything is moving the wait is
        // short and `submit` above paces us against the host's vblank instead;
        // when nothing is moving there is nothing to be quick for.
        let timeout = if rendered {
            Duration::from_millis(1)
        } else {
            Duration::from_millis(16)
        };
        // Or until a monitor with no connector is due its next pass.
        let owed = state.virtual_wait(false);
        let timeout = owed.map_or(timeout, |owed| timeout.min(owed));
        // Whether the next frame will advance QML's clock, asked with this one
        // done. `qml::wake::tests::a_frame_is_coming_only_if_a_monitor_will_draw_it`.
        let next: Vec<Step> = screens
            .iter()
            .map(|screen| step_of(&state, &dark, *screen).1)
            .collect();
        let wanted = state.redraw
            || state.animating
            || next
                .iter()
                .any(|step| matches!(step, Step::Blank | Step::Wake));
        qt.arm(
            owed.is_some() || crate::qml::wake::frame_coming(wanted, next.into_iter().map(Some)),
        );
        if event_loop.dispatch(Some(timeout), &mut state).is_err() {
            break;
        }
    }

    // The configuration's stores saved, and every write it asked for
    // landed, before the compositor goes (#473).
    crate::files::finish(&mut state);
    crate::pacing::summary();
    state.session.end();
    Ok(())
}

/// What the monitor at `screen` does this frame, given the monitors this
/// backend has made `dark`. Nested, a monitor never reports `Blanked`: the
/// black frame is the whole of going off, so it goes from `Blank` straight to
/// `Dark`.
fn step_of(
    state: &Solium,
    dark: &[Output],
    screen: Rectangle<i32, smithay::utils::Logical>,
) -> (Option<Output>, Step) {
    let output = state.output_for(screen);
    let step = output.as_ref().map_or(Step::Draw, |output| {
        let lit = if dark.contains(output) {
            Lit::Dark
        } else {
            Lit::On
        };
        state.power_step(output, lit)
    });
    (output, step)
}

/// How long one frame of an output lasts. Refresh is in millihertz.
fn frame_interval(output: &smithay::output::Output) -> std::time::Duration {
    let refresh = output
        .current_mode()
        .map(|mode| mode.refresh)
        .filter(|refresh| *refresh > 0)
        .unwrap_or(60_000);
    std::time::Duration::from_nanos(
        1_000_000_000_000_u64 / u64::try_from(refresh).unwrap_or(60_000),
    )
}

/// The render node the nested window is drawn with, opened: what clients'
/// dmabufs are synced against, and what QML scenes on the GPU path render
/// into buffers from.
fn render_node_fd(
    backend: &mut smithay::backend::winit::WinitGraphicsBackend<GlesRenderer>,
) -> Result<smithay::backend::drm::DrmDeviceFd> {
    let device = smithay::backend::egl::EGLDevice::device_for_display(
        backend.renderer().egl_context().display(),
    )?;
    let node = device
        .try_get_render_node()?
        .ok_or_else(|| anyhow::anyhow!("renderer has no DRM render node"))?;
    let path = node
        .dev_path()
        .ok_or_else(|| anyhow::anyhow!("render node has no device path"))?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    Ok(smithay::backend::drm::DrmDeviceFd::new(
        smithay::utils::DeviceFd::from(std::os::fd::OwnedFd::from(file)),
    ))
}
