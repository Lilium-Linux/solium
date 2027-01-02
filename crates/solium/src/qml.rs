//! Qt Quick scenes, hosted in this process.
//!
//! The compositor's own surfaces — window decorations, the pointer, the
//! wallpaper and every other scene a script declares, a hosted shell among
//! them — are authored in QML and rendered by Qt's scene graph inside this
//! process. See `qml/host.cpp` for why in-process: a shell painting frames
//! over a protocol was tried and measured at ~15 fps, 39% CPU.
//!
//! Two paths, and only ever one of them per process, because Qt fixes its
//! scene graph backend inside `QGuiApplication`. The software rasteriser draws
//! into a `QImage` the compositor uploads — no QPA plugin here will adopt a
//! foreign EGL context, so a GL scene graph cannot simply be handed Solium's
//! own. The GPU path works around that from the other end: the compositor
//! allocates the buffer through GBM and Qt imports its dmabuf as a texture to
//! draw into. See `start_on_gpu`. Which of the two a process gets is
//! [`renderer`]'s decision, made before Qt starts: by default, the GPU on the
//! hardware when its pre-flight passes in a child process, and software
//! otherwise. See `renderer::a_passing_probe_means_gpu`,
//! `renderer::a_failed_probe_means_software` and
//! `renderer::auto_is_software_nested`.
//!
//! This module is the only unsafe surface in the compositor, and it is kept
//! deliberately narrow: a handle, a render call, some setters. Everything Qt is
//! behind the C ABI.

pub(crate) mod buffers;
pub(crate) mod data;
pub(crate) mod drag;
pub(crate) mod exchange;
pub(crate) mod flight;
pub(crate) mod hosted;
pub(crate) mod keys;
mod morph;
pub(crate) mod paint;
pub(crate) mod pointer;
pub(crate) mod popout;
pub(crate) mod region;
pub(crate) mod renderer;
mod target;
pub(crate) use target::Target;
pub(crate) mod wake;

/// The largest a scene may be, per side.
///
/// Re-exported because it is no longer only a GPU allocator's business. A
/// layer's canvas is the pane grown by an **author-controlled** `bleed`, so
/// `decoration::canvas` is where an absurd number is first turned into a size,
/// and it is the one place that can decline it before either path allocates —
/// the software path has no [`target::allocate`] to refuse it.
pub(crate) use morph::along;
pub(crate) use target::MAX_SIDE;

use std::{
    borrow::Cow,
    cell::Cell,
    ffi::{CStr, CString, c_char, c_double, c_int, c_longlong, c_uint, c_ulonglong},
    os::fd::{FromRawFd as _, OwnedFd},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow};
use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, gbm::GbmDevice},
        drm::{DrmDeviceFd, DrmNode, NodeType},
        udev,
    },
    utils::DeviceFd,
};

#[expect(
    unsafe_code,
    reason = "the Qt host is C++; this is the declaration of its C ABI"
)]
mod ffi {
    use super::{c_char, c_double, c_int, c_longlong, c_uint, c_ulonglong};

    #[repr(C)]
    pub(super) struct Scene {
        _opaque: [u8; 0],
    }

    unsafe extern "C" {
        pub(super) fn solium_qml_start(import_path: *const c_char) -> c_int;
        pub(super) fn solium_qml_start_gpu(import_path: *const c_char) -> c_int;
        pub(super) fn solium_qml_scene_new_gpu(
            qml_path: *const c_char,
            width: c_int,
            height: c_int,
            dmabuf_fd: c_int,
            stride: c_int,
            modifier: c_ulonglong,
            fourcc: c_uint,
            initial_json: *const c_char,
        ) -> *mut Scene;
        pub(super) fn solium_qml_scene_render_gpu(scene: *mut Scene, fence_fd: *mut c_int)
        -> c_int;
        pub(super) fn solium_qml_scene_rebind(
            scene: *mut Scene,
            dmabuf_fd: c_int,
            stride: c_int,
            modifier: c_ulonglong,
            fourcc: c_uint,
            buffer_width: c_int,
            buffer_height: c_int,
            width: c_int,
            height: c_int,
            scale: f64,
        ) -> bool;
        pub(super) fn solium_qml_clear_cache();
        pub(super) fn solium_qml_scene_new_with(
            qml_path: *const c_char,
            width: c_int,
            height: c_int,
            initial_json: *const c_char,
            error: *mut *const c_char,
        ) -> *mut Scene;
        pub(super) fn solium_qml_scene_free(scene: *mut Scene);
        pub(super) fn solium_qml_scene_resize(
            scene: *mut Scene,
            width: c_int,
            height: c_int,
            scale: f64,
        );
        pub(super) fn solium_qml_tick(elapsed_ms: c_longlong);
        pub(super) fn solium_qml_poll_set(
            timeout_ms: *mut c_int,
            fds: *mut super::PollFd,
            capacity: c_int,
        ) -> c_int;
        pub(super) fn solium_qml_animating() -> c_int;
        pub(super) fn solium_qml_drain(elapsed_ms: c_longlong, advance: c_int) -> c_int;
        #[cfg(test)]
        pub(super) fn solium_qml_scene_watch_for_test(
            scene: *mut Scene,
            fd: c_int,
            name: *const c_char,
        ) -> c_int;
        #[cfg(test)]
        pub(super) fn solium_qml_let_go_for_test(scene: *mut Scene) -> c_int;
        #[cfg(test)]
        pub(super) fn solium_qml_settle_workers(timeout_ms: c_int) -> c_int;
        #[cfg(test)]
        pub(super) fn solium_qml_theme_mark_for_test(import_path: *const c_char) -> c_int;
        #[cfg(test)]
        pub(super) fn solium_qml_input_context_for_test() -> *const c_char;
        pub(super) fn solium_qml_scene_render(scene: *mut Scene) -> c_int;
        pub(super) fn solium_qml_scene_pixels(scene: *const Scene, stride: *mut c_int)
        -> *const u8;
        pub(super) fn solium_qml_scene_take_string(
            scene: *mut Scene,
            name: *const c_char,
        ) -> *const c_char;
        pub(super) fn solium_qml_scene_set_string(
            scene: *mut Scene,
            name: *const c_char,
            value: *const c_char,
        );
        pub(super) fn solium_qml_scene_set_int(
            scene: *mut Scene,
            name: *const c_char,
            value: c_int,
        );
        pub(super) fn solium_qml_scene_get_int(scene: *mut Scene, name: *const c_char) -> c_int;
        pub(super) fn solium_qml_scene_set_bool(
            scene: *mut Scene,
            name: *const c_char,
            value: c_int,
        );
        pub(super) fn solium_qml_scene_get_bool(scene: *const Scene, name: *const c_char) -> c_int;
        pub(super) fn solium_qml_scene_get_real(
            scene: *const Scene,
            name: *const c_char,
            fallback: f64,
        ) -> f64;
        pub(super) fn solium_qml_scene_layer_count(scene: *const Scene) -> c_int;
        pub(super) fn solium_qml_scene_layer_field(
            scene: *const Scene,
            index: c_int,
            field: *const c_char,
        ) -> *const c_char;
        pub(super) fn solium_qml_scene_string_at(
            scene: *const Scene,
            name: *const c_char,
            index: c_int,
        ) -> *const c_char;
        pub(super) fn solium_qml_scene_dirty(scene: *const Scene) -> c_int;
        pub(super) fn solium_qml_scene_animating(scene: *const Scene, still: c_int) -> c_int;
        pub(super) fn solium_qml_scene_set_quiet(scene: *mut Scene, quiet: c_int);
        #[cfg(test)]
        pub(super) fn solium_qml_scene_ticking(scene: *const Scene) -> c_int;
        #[cfg(test)]
        pub(super) fn solium_qml_census_walks() -> u64;
        #[cfg(test)]
        pub(super) fn solium_qml_census_classes_found() -> c_int;
        #[cfg(test)]
        pub(super) fn solium_qml_property_lookups() -> u64;
        pub(super) fn solium_qml_scene_pointer(
            scene: *mut Scene,
            x: c_double,
            y: c_double,
            pressed: c_int,
        );
    }
}

/// The levels `qml/host.h` maps Qt's `QtMsgType` onto.
///
/// Ours rather than Qt's, and restated here by hand against the
/// `SOLIUM_QML_LOG_*` defines in that header. There are four, they are a
/// severity order, and they are not going to grow; the alternative is a
/// generated binding for one enum.
const LOG_DEBUG: c_int = 0;
const LOG_INFO: c_int = 1;
const LOG_WARN: c_int = 2;
const LOG_ERROR: c_int = 3;

/// A string Qt lent us for the length of one message.
///
/// `None` for the three a release Qt build leaves null — `file`, `function`,
/// and any category a hand-built context omitted.
///
/// # Safety
///
/// `ptr` is null, or points at a NUL-terminated string that stays valid for the
/// life of the returned value. For a `QMessageLogContext` that is the handler
/// call and nothing past it, which is why nothing here outlives one.
#[expect(unsafe_code, reason = "reading a C string the Qt host lent us")]
unsafe fn borrowed_from_qt<'a>(ptr: *const c_char) -> Option<Cow<'a, str>> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the caller's contract, discharged by `forward_qt_message` in
    // `qml/host.cpp` — every pointer it passes is either null or Qt's own.
    Some(unsafe { CStr::from_ptr(ptr) }.to_string_lossy())
}

/// The corner curve for `qml/rounded.cpp`'s shader, NUL-terminated: the one
/// definition the compositor's shaders join (`solium_effects::corner`).
#[expect(unsafe_code, reason = "the Qt host calls this across the C ABI")]
#[unsafe(no_mangle)]
extern "C" fn solium_corner_glsl() -> *const c_char {
    const SOURCE: &str = concat!(solium_effects::corner_glsl!(), "\0");
    SOURCE.as_ptr().cast()
}

/// `solium_effects::corner::reach`, for the outline the Qt host draws where it
/// paints in software (`qml/thumbnail.cpp`).
#[expect(unsafe_code, reason = "the Qt host calls this across the C ABI")]
#[unsafe(no_mangle)]
extern "C" fn solium_corner_reach(r: f64, smoothing: f64, half: f64) -> f64 {
    solium_effects::corner::reach(r, smoothing, half)
}

/// `solium_effects::corner::power`, beside [`solium_corner_reach`].
#[expect(unsafe_code, reason = "the Qt host calls this across the C ABI")]
#[unsafe(no_mangle)]
extern "C" fn solium_corner_power(r: f64, a: f64) -> f64 {
    solium_effects::corner::power(r, a)
}

/// Qt's entire diagnostic channel, arriving in `tracing`.
///
/// The one function in this module that is *called* across the boundary rather
/// than calling across it. `qml/host.cpp` installs a Qt message handler before
/// `QGuiApplication` exists and that handler calls this, so QML binding errors,
/// `console.log`/`console.warn`, and every `qWarning` in Qt and in the host
/// land in the same log as everything else the compositor says.
///
/// Until this existed they landed nowhere anyone would look. Qt's default
/// handler picks its destination from whether stderr is a console: stderr when
/// it is, journald when it is not — measured on Fedora's Qt 6.11, both ways.
/// A TTY session is the first case, so the messages went to the VT the
/// compositor had just taken, were never in `session.log`, and were never in
/// the journal either. Four separate silent failures in
/// `docs/spikes/2026-09-11-ricing-solium.md` inherit from that, three of them
/// presenting as a white screen.
///
/// `category` is carried as a field because it is how a reader tells a QML
/// binding error from a scene-graph warning, and it costs nothing. `file`,
/// `line` and `function` are `Option` because a release Qt leaves them empty,
/// and `tracing` records nothing at all for a `None` — so an ordinary line does
/// not carry three blank fields to say Qt was built without debug info.
///
/// No `target:` override, deliberately: these come out under `solium::qml` like
/// the rest of this module, so `RUST_LOG=solium=debug` reaches them. Qt's
/// `QtDebugMsg` — which is where a QML `console.log` arrives — is `debug!`, and
/// the default filter is `info`, so those need asking for.
///
/// Nothing in here may log through anything that could itself reach `qWarning`:
/// formatting and one macro, and the C++ side holds a per-thread guard behind
/// that. It may be called from any thread, so nothing here reads a thread-local.
#[expect(
    unsafe_code,
    reason = "the Qt message handler calls this across the C ABI"
)]
#[unsafe(no_mangle)]
extern "C" fn solium_qml_log_from_qt(
    level: c_int,
    category: *const c_char,
    message: *const c_char,
    file: *const c_char,
    line: c_int,
    function: *const c_char,
) {
    // SAFETY: `qml/host.cpp`'s `forward_qt_message` passes a QMessageLogContext's
    // own pointers and the bytes of a QByteArray that outlives the call. All of
    // them may be null and all of them are read before this returns.
    let (category, message, file, function) = unsafe {
        (
            borrowed_from_qt(category),
            borrowed_from_qt(message),
            borrowed_from_qt(file),
            borrowed_from_qt(function),
        )
    };
    let category = category.unwrap_or(Cow::Borrowed("default"));
    let message = message.unwrap_or(Cow::Borrowed("(Qt said nothing)"));
    let file = file.as_deref();
    let function = function.as_deref();
    let line = (line > 0).then_some(line);

    macro_rules! forward {
        ($level:ident) => {
            tracing::$level!(category = %category, file, line, function, "{message}")
        };
    }

    // Counted for `--check`, which fails a scene that warns while it is
    // built: `tests::qt_warnings_and_errors_are_counted`.
    if level >= LOG_WARN {
        WARNINGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    match level {
        LOG_DEBUG => forward!(debug),
        LOG_INFO => forward!(info),
        LOG_ERROR => forward!(error),
        LOG_WARN => forward!(warn),
        // A level neither side recognises is this file and `qml/host.h` having
        // drifted apart. Warn rather than drop: a Qt message is at least a
        // warning, and the drift is worth seeing.
        _ => forward!(warn),
    }
}

/// How many warnings and errors Qt has said in this process. One count for
/// every thread, because the handler above may be called from any of them.
/// `tests::qt_warnings_and_errors_are_counted`.
static WARNINGS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Where the count of Qt's warnings stands now, for [`warnings_since`].
pub(crate) fn warning_mark() -> u64 {
    WARNINGS.load(std::sync::atomic::Ordering::Relaxed)
}

/// How many warnings and errors Qt has said since `mark`.
/// `tests::qt_warnings_and_errors_are_counted`.
pub(crate) fn warnings_since(mark: u64) -> u64 {
    warning_mark().saturating_sub(mark)
}

/// Start Qt. Idempotent, and must happen on the thread that renders.
///
/// Every scene shares one engine and one import path, which is what makes the
/// design system a single object rather than a copy per surface — see
/// `qml/Solium/Theme.qml`.
///
/// On the scene graph [`renderer::decide`] chose for this process, and on
/// software when nothing has decided. See
/// `renderer::an_undecided_process_is_software`.
pub(crate) fn start() -> Result<()> {
    start_with(renderer::decided() == renderer::Renderer::Gpu)
}

/// The import path, as Qt takes it.
fn import_path_for_qt() -> Result<CString> {
    let path = PathBuf::from(import_path());
    CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| anyhow!("the QML import path contains a NUL byte"))
}

#[expect(unsafe_code, reason = "calling into the Qt host")]
fn start_with(gpu: bool) -> Result<()> {
    morph::start();
    let path = import_path_for_qt()?;

    // Which scene graph this process came up on, decided once. Qt fixes that
    // for the life of the process — there is no second chance and no way back
    // — so the whole decision, availability included, is made inside this
    // `OnceLock` and every later `start()` reads the answer rather than
    // re-asking the question.
    if gpu && *GPU.get_or_init(|| start_on_gpu(&path)) {
        return Ok(());
    }

    // SAFETY: `path` outlives the call, and the shim is idempotent.
    if unsafe { ffi::solium_qml_start(path.as_ptr()) } == 0 {
        return Err(anyhow!("could not start Qt"));
    }
    Ok(())
}

/// Whether Qt came up on the GPU. `None` until the first scene asks for one.
static GPU: OnceLock<bool> = OnceLock::new();

/// Whether the scenes in this process render on the GPU.
///
/// The question a surface has to ask before it builds anything, because Qt
/// fixes its scene graph for the life of the process and a host that came up on
/// one backend refuses scenes of the other kind — a GPU host will not build a
/// software scene, and `solium_qml_start` will not hand a software host back to
/// a caller that asked for the GPU. So this is not "is the knob set": it is
/// what Qt actually did with it, which is only known once `start` has run.
pub(crate) fn on_gpu() -> bool {
    GPU.get().copied().unwrap_or(false)
}

/// The allocator scenes are rendered through, set once by the backend.
///
/// A global because a `Scene` is created from wherever a frame is first needed
/// — a decoration, a wallpaper, a panel — and threading an allocator through
/// every one of those call sites would put GBM in the signature of things that
/// have no business knowing what GBM is.
static ALLOCATOR: OnceLock<GbmDevice<DrmDeviceFd>> = OnceLock::new();

/// Hand the compositor's GBM device to the scenes. First caller wins.
pub(crate) fn set_allocator(gbm: GbmDevice<DrmDeviceFd>) {
    let _ = ALLOCATOR.set(gbm);
}

/// A buffer the compositor draws into and a scene reads (`crate::lent`), or
/// `None` where there are none.
pub(crate) fn shared_buffer(width: i32, height: i32) -> Option<Target> {
    target::allocate(allocator()?, width, height)
        .inspect_err(|err| tracing::warn!(%err, "no buffer to lend a scene a window in"))
        .ok()
}

/// The device scene buffers come from, or `None` on a backend that has none.
fn allocator() -> Option<&'static GbmDevice<DrmDeviceFd>> {
    ALLOCATOR.get()
}

// How many `GlesFrame`s are alive on this thread.
//
// A counter and not a flag, and not because frames nest — they deliberately do
// not. Every render path in this compositor builds its elements before it binds
// anything (`offscreen.rs`, `winit.rs`, `tty.rs`, `screencopy.rs` all do), which
// is the convention this whole invariant rests on.
//
// It is a counter because the five marks are five independent RAII guards, and
// a boolean would be cleared by whichever of them dropped first. Should two ever
// overlap — which is the situation worth catching, not one to assume away — a
// flag would go false while a frame was still live and the assertion would stop
// asserting. A counter is wrong only if it is unbalanced, which `Drop` prevents.
thread_local! {
    static FRAMES_IN_FLIGHT: Cell<u32> = const { Cell::new(0) };
}

/// Says a `GlesFrame` is alive for as long as this is held. See
/// [`no_frame_in_flight`].
#[must_use = "the frame is only marked for as long as this is held"]
pub(crate) struct FrameInFlight(());

/// Mark a live `GlesFrame`, for the whole of its life.
pub(crate) fn frame_in_flight() -> FrameInFlight {
    FRAMES_IN_FLIGHT.with(|frames| frames.set(frames.get().saturating_add(1)));
    FrameInFlight(())
}

impl Drop for FrameInFlight {
    fn drop(&mut self) {
        FRAMES_IN_FLIGHT.with(|frames| frames.set(frames.get().saturating_sub(1)));
    }
}

impl std::fmt::Debug for FrameInFlight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FrameInFlight")
    }
}

/// Refuse to hand the thread to Qt while the compositor is mid-frame.
///
/// **The invariant this whole file depends on and cannot state in a signature:
/// no GPU-scene entry point may run while a `GlesFrame` is alive.**
///
/// A `GlesFrame` is the one thing in this design that carries a current GL
/// context *across* calls. `Renderer::render` makes the context current when it
/// builds the frame and every method on the frame afterwards assumes it still
/// is — `GlesFrame::with_context` is `Ok(func(&self.renderer.gl))` with no
/// `make_current` at all (smithay `gles/mod.rs:1999-2004`), and so are
/// `finish_internal` and the frame's own `Drop`. `warp.rs` calls exactly that
/// method, and its SAFETY comment is true only because the frame is alive.
///
/// Every GPU-scene call in here breaks that. Building a scene and freeing one
/// leave *no* context current; rendering one leaves Qt's. Do either inside a
/// live frame and every remaining `element.draw`, plus the `cleanup()` inside
/// `finish_internal`, becomes a GL call with no context — which on EGL is not
/// an error. It is a no-op. The frame comes out black, the renderer quietly
/// stops reclaiming textures, and nothing is written to the log: the same
/// signature as the three defects this path has already produced.
///
/// It holds today, and only by convention: every render path collects its
/// elements before it binds anything (`offscreen.rs`, `tty.rs`, `render.rs`),
/// and neither `RenderElement::draw` in `warp.rs` touches a scene. Decorations
/// on the GPU path are where that is easiest to break — a decoration that
/// builds or renders its scene lazily from inside `draw` is exactly this, and
/// would look like a rendering bug rather than an ordering one.
///
/// Loud in every build rather than only in a debug one. The counter costs a
/// `Cell` increment per frame, and the alternative in a release build is the
/// silence described above.
pub(crate) fn no_frame_in_flight(what: &str) {
    let live = FRAMES_IN_FLIGHT.with(Cell::get);
    if live == 0 {
        return;
    }
    // Once per process. The structural violation this catches would otherwise
    // be a line per scene, per output, per frame, for as long as the session
    // lasts — and `debug_assert_eq!` below is compiled out of a release build,
    // so in release there is nothing to stop the flood. One line says
    // everything a second would; the point is that the failure is not silent,
    // not that it is repeated.
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::error!(
            what,
            live,
            "a QML scene was touched inside a live GlesFrame: the compositor's \
             context is about to be taken off this thread mid-frame, and the GL \
             calls left in the frame will silently do nothing. Said once."
        );
    }
    debug_assert_eq!(
        live, 0,
        "{what} ran inside a live GlesFrame; see qml::no_frame_in_flight"
    );
}

/// The scene the pre-flight renders, and how big.
///
/// Small on purpose: it is proving that a buffer can be allocated, imported,
/// drawn into and fenced, and none of that gets more true at a larger size.
const PREFLIGHT_SIDE: i32 = 64;

/// What bringing Qt up on the GPU came to.
enum Bringup {
    /// Refused before Qt was committed, so software is still reachable.
    Declined(anyhow::Error),
    /// Qt is committed to the GPU for this process, and what the pre-flight
    /// said. `Ok(false)` is a pass without a fence; see [`preflight`].
    Committed {
        node: PathBuf,
        preflight: Result<bool>,
    },
}

/// Bring Qt up on the GPU, and prove the round trip before trusting it.
///
/// Two hard constraints shape this, both measured rather than assumed.
///
/// The first is that `solium_qml_start_gpu` **cannot fail politely**. It picks
/// the QPA platform plugin, Qt loads that inside `QGuiApplication`'s
/// constructor, and Qt calls `qFatal` on a plugin it cannot bring up — SIGABRT,
/// exit 134, no return value to inspect. So everything that can be decided
/// before it is decided before it — the render node, the KMS config, the GBM
/// device *and the buffer itself* — and a [`Bringup::Declined`] from this
/// function is always a decision taken while the software path was still
/// reachable.
///
/// The buffer belongs in that list and was not in it at first. Allocating it
/// inside the pre-flight reads naturally, and it put the one remaining
/// fallible, machine-dependent step on the wrong side of the door: a driver
/// that will not give out an ARGB8888 render buffer would have got a committed
/// GPU host and an empty desktop, one call after the software path was still
/// there for the taking.
///
/// The second is that a `1` back from it is not evidence the path *works*: it
/// says Qt came up on an RHI, and every remaining thing the GPU path depends on
/// — the render control initialising, the dmabuf importing, the driver handing
/// back a fence — is per scene. By then Qt is committed and there is no
/// fallback left, so the honest thing is not to pretend one exists but to find
/// out immediately and say so, once, at startup. That is the pre-flight: real
/// QML, a real buffer from `target::allocate`, the real import and the real
/// fence, before anything on screen depends on any of it.
///
/// `committing` runs just before Qt is committed, which is the last moment
/// anything can be written down before a start that aborts; see
/// `renderer::gpu_starting`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
fn bring_up_gpu(import_path: &CStr, committing: impl FnOnce()) -> Bringup {
    let Some(node) = render_node() else {
        return Bringup::Declined(anyhow!("no DRM render node could be found"));
    };
    if let Err(err) = keep_qt_off_the_hardware(&node) {
        return Bringup::Declined(err.context("could not fence Qt off the card node"));
    }
    // Said out loud because Smithay logs `unable to become drm master` from
    // inside the next call — `DrmDeviceFd` asks for it on any node it is handed
    // — and on a render node it can never be granted and is never needed. That
    // one warning is also the only visible symptom of Qt stealing master from
    // the compositor, which is what the KMS config above exists to prevent, and
    // a reader who finds it unexplained has to work out which of the two it is.
    tracing::info!(
        node = %node.display(),
        "opening the render node for QML; the drm master warning that follows is about it"
    );
    // Before Qt, not after: a device we cannot open is a reason to stay on the
    // software path, and after the next call that is no longer a choice.
    let gbm = match open_render_node(&node) {
        Ok(gbm) => gbm,
        Err(err) => {
            return Bringup::Declined(err.context(format!("no GBM device on {}", node.display())));
        }
    };
    // And the buffer with it, for exactly the same reason. Opening the device
    // says nothing about whether it will hand out an ARGB8888 buffer marked
    // RENDERING; that is a separate question with its own ways to fail, and it
    // can be answered here, while the software path still exists. Asking it one
    // call later — inside the pre-flight, where it started — left a machine
    // that cannot allocate with a committed GPU host and an empty desktop,
    // which is the outcome this whole ordering is arranged to avoid.
    let target = match target::allocate(&gbm, PREFLIGHT_SIDE, PREFLIGHT_SIDE) {
        Ok(target) => target,
        Err(err) => {
            return Bringup::Declined(err.context("no buffer to render a scene into"));
        }
    };

    committing();
    // SAFETY: `import_path` outlives the call. This is the point of no return:
    // it either sets the scene graph backend for the process or aborts it.
    if unsafe { ffi::solium_qml_start_gpu(import_path.as_ptr()) } != 1 {
        // Reachable only when Qt was already up on the software backend, since
        // everything else inside is either infallible or fatal. Nothing has
        // changed in that case, so the software path is still the right answer.
        return Bringup::Declined(anyhow!("Qt is already up on the software scene graph"));
    }

    // The device is finished with: the buffer above is the only thing this
    // needed it for, and a `Dmabuf` outlives the `GbmDevice` it came from.
    drop(gbm);

    Bringup::Committed {
        node,
        preflight: preflight(target),
    }
}

/// Start Qt on the GPU in this process, and say how it went.
///
/// `false` is always a decision taken while the software path was still
/// reachable; see [`Bringup::Declined`]. Anything but a pass ends in a line
/// beginning `QML renderer:`, which stands over the one `renderer::choose`
/// logged before it. Under `auto`, how it went is recorded for the next start;
/// see `renderer::Markers` and
/// `renderer::a_failed_gpu_start_is_recorded_for_this_build_only`.
fn start_on_gpu(import_path: &CStr) -> bool {
    match bring_up_gpu(import_path, renderer::gpu_starting) {
        Bringup::Declined(err) => {
            renderer::gpu_started(None);
            tracing::warn!(
                "QML renderer: software, because the GPU start in this process declined: {err:#}"
            );
            false
        }
        Bringup::Committed {
            node,
            preflight: Ok(fenced),
        } => {
            renderer::gpu_started(None);
            tracing::info!(
                node = %node.display(),
                fenced,
                "QML on the GPU: Qt rendered into a buffer we allocated"
            );
            true
        }
        // Loud, and not fatal. Qt's backend is fixed by now, so this cannot
        // fall back — but a compositor that quit here would take the session
        // with it, and the reason this line exists is so the failure is read
        // here rather than guessed at from a blank screen ten seconds later.
        // Under `auto` the next start of this build takes software instead:
        // see `renderer::a_failed_gpu_start_is_recorded_for_this_build_only`.
        Bringup::Committed {
            preflight: Err(err),
            ..
        } => {
            let reason = format!("{err:#}");
            match renderer::gpu_started(Some(&reason)) {
                Some(file) => tracing::error!(
                    "QML renderer: gpu, and it does not work: {reason}. Scenes will not draw \
                     in this session. The next start of this build renders QML in software, \
                     as recorded in {}",
                    file.display()
                ),
                None => tracing::error!(
                    "QML renderer: gpu, and it does not work: {reason}. Scenes will not draw; \
                     start with `--qml software` or SOLIUM_QML=software to render QML in software"
                ),
            }
            true
        }
    }
}

/// The GPU pre-flight on its own, for `solium --probe-qml-gpu`.
///
/// Exactly what [`start_on_gpu`] runs, answered rather than logged: the line to
/// print when it passes, the reason when it does not.
pub(crate) fn probe_gpu() -> Result<String> {
    let path = import_path_for_qt()?;
    match bring_up_gpu(&path, || ()) {
        Bringup::Declined(err) => Err(err),
        Bringup::Committed { node, preflight } => {
            let fenced = preflight?;
            Ok(format!(
                "gpu: Qt rendered QML into a buffer allocated on {}, {}",
                node.display(),
                if fenced {
                    "fenced"
                } else {
                    "unfenced (the host waited with glFinish)"
                }
            ))
        }
    }
}

/// Render one frame of real QML into a real dmabuf, and say whether it fenced.
///
/// `Ok(false)` is a pass, not a failure: the driver declining to export a fence
/// means the host waited on the CPU with `glFinish` instead, which is correct
/// and only costs a stall.
fn preflight(target: target::Target) -> Result<bool> {
    let qml = crate::assets::qml().join("probe.qml");
    let mut scene = Scene::gpu(&qml, PREFLIGHT_SIDE, PREFLIGHT_SIDE, target, None)?;
    // A scene is dirty the moment it is built, so this always renders. `None`
    // would mean Qt thought a scene it has never drawn was already up to date,
    // which is not a pass by another name.
    let fence = scene
        .render_gpu()?
        .ok_or_else(|| anyhow!("Qt reported a brand new scene as already up to date"))?;
    Ok(fence.is_some())
}

/// The render node of the GPU this seat boots on.
///
/// The *render* node, never the card: see `keep_qt_off_the_hardware`. Found
/// through udev rather than taken from `tty::State::open_gpu`, which computes
/// the same thing at `tty.rs:1110-1113`, because scenes are built while the
/// scripts load and that happens *before* the GPU is opened — the ordering is
/// the whole reason the next function exists. Asking udev works in either
/// order, and on the nested backend, where `open_gpu` never runs at all.
fn render_node() -> Option<PathBuf> {
    let seat = std::env::var("XDG_SEAT").unwrap_or_else(|_| "seat0".to_owned());
    let card = udev::primary_gpu(&seat)
        .inspect_err(|err| tracing::warn!(?err, seat, "asking udev for the primary GPU"))
        .ok()
        .flatten()?;
    let node = DrmNode::from_path(&card)
        .inspect_err(|err| tracing::warn!(?err, card = %card.display(), "reading the DRM node"))
        .ok()?;
    node.dev_path_with_type(NodeType::Render)
}

/// Everything Qt has to be told before it exists, so it touches no hardware.
///
/// Four pieces of machine state eglfs will otherwise take for itself: the DRM
/// card node, this process's input devices, its signal dispositions and the
/// console keyboard. Every one of them already has an owner — the compositor —
/// and every one of them is settled here, in the last moment before
/// `QGuiApplication` reads them. The signal and keyboard halves are argued at
/// the `set_var` calls below; the card node is the rest of this comment.
///
/// eglfs does not *need* master and cannot take one by asking. The kernel gives
/// it away implicitly, to whoever opens the card node while nobody holds it —
/// and Qt starts here, which on the hardware backend is before `open_gpu`: the
/// scripts load first, and a `surface` in a user's configuration builds a
/// scene, which starts Qt. Qt's fd becomes master, logind's `SetMaster` then
/// returns `EBUSY`, and the only thing said out loud about it is Smithay's
/// `unable to become drm master`, which `tty.rs` correctly documents as benign
/// noise for the ordinary case. A black screen on a TTY with nothing to read.
///
/// Both JSON keys are required, and that is measured: `device` on its own fails
/// the plugin with `drmModeGetResources failed (Permission denied)`, and
/// `headless` on its own still opens the card. With both, Qt opens the card
/// zero times and issues zero ioctls against it, and still renders QML into the
/// dmabuf. `QT_QPA_EGLFS_DEVICE` does not exist in this Qt build; the config
/// file is the only way in.
fn keep_qt_off_the_hardware(node: &Path) -> Result<()> {
    let node = node
        .to_str()
        .ok_or_else(|| anyhow!("the render node's path is not UTF-8"))?;
    // Hand-written JSON, so a path that needed escaping would produce a config
    // Qt reads as malformed and reports as "no device" — which looks exactly
    // like the machine having no GPU. Device nodes are named out of a very
    // small alphabet, so this is a should-never-happen guard.
    if node.contains(['"', '\\']) {
        return Err(anyhow!(
            "the render node's path needs JSON escaping: {node}"
        ));
    }
    let config = runtime_dir().join("solium-eglfs-kms.json");
    std::fs::write(
        &config,
        format!("{{ \"device\": \"{node}\", \"headless\": \"64x64\" }}\n"),
    )
    .with_context(|| format!("writing {}", config.display()))?;

    // SAFETY: `set_var` is unsound only against a concurrent reader of the
    // environment that bypasses its lock. This runs from `qml::start`, on the
    // thread that renders, before Qt exists — Qt reads all three inside
    // `QGuiApplication`'s constructor, which is the call after this one. Other
    // threads can be running by now and do read the environment: the session
    // bus thread (`session.rs`: zbus reads DBUS_SESSION_BUS_ADDRESS,
    // XDG_RUNTIME_DIR and FLATPAK_ID) and the async runtime zbus brings
    // (`blocking` reads BLOCKING_MAX_THREADS). All of them read through
    // `std::env`, which takes the same lock as `set_var`, and none of them
    // calls libc's `getenv`.
    #[expect(unsafe_code, reason = "std::env::set_var is unsafe in edition 2024")]
    unsafe {
        std::env::set_var("QT_QPA_EGLFS_KMS_CONFIG", &config);
        // No input and no event reader: the compositor owns the devices, and a
        // second reader of them inside Qt is a second consumer of every event.
        std::env::set_var("QT_QPA_EGLFS_DISABLE_INPUT", "1");
        std::env::set_var("QT_QPA_EGLFS_KMS_NO_EVENT_READER_THREAD", "1");
        // Qt does not get to decide when this process dies.
        //
        // eglfs builds a QFbVtHandler, which installs handlers for SIGINT,
        // SIGTERM, SIGCONT and SIGTSTP. They do not exit; each writes a byte to
        // a socketpair, and the `_exit(1)` happens later, wherever Qt's event
        // queue is next drained — for us that is `qml::tick`'s
        // `processEvents` on a drawn frame, or `qml::drain`, which the event
        // loop runs between frames as soon as a descriptor Qt watches with a
        // `QSocketNotifier` is ready
        // (`wake::tests::a_ready_descriptor_reaches_its_scene_with_no_frame_drawn`),
        // and QFbVtHandler watches that socketpair with one. So a SIGTERM
        // would be an `_exit(1)` from inside the event loop. That skips every Rust destructor on the way
        // out — the libseat session, the DRM master release, the VT restore.
        // A compositor that dies without putting the VT back is how a TTY
        // session ends in a reboot.
        //
        // Verified against libQt6EglFSDeviceIntegration.so.6.11.1: this string
        // is read at 0x12334 and gates the four `sigaction` calls at
        // 0x123b1-0x123fd; the `_exit` is at 0x12467.
        std::env::set_var("QT_QPA_NO_SIGNAL_HANDLER", "1");
        // And it does not get to mute the console keyboard either.
        //
        // Reads backwards: setting this makes Qt *leave the terminal keyboard
        // alone*. The same QFbVtHandler calls `isatty(0)` and, when stdin is a
        // terminal — which it is for a session started from a TTY login shell —
        // issues KDSKBMUTE and KDSKBMODE(K_OFF) on it. The matching restore
        // lives in ~QFbVtHandler, and this process never destroys its
        // QGuiApplication, so that restore cannot run.
        //
        // Solium already owns the console through libseat, which puts the VT in
        // graphics mode and restores it at the end of the session. A second
        // party muting the same keyboard and never unmuting it can only
        // subtract, and Qt has no keyboard to serve here anyway — the line
        // above told it not to take any input.
        std::env::set_var("QT_QPA_ENABLE_TERMINAL_KEYBOARD", "1");
    }
    tracing::debug!(config = %config.display(), node, "pointed Qt's eglfs at the render node");
    Ok(())
}

/// A GBM device on the render node, for the buffers Qt draws into.
///
/// Opened directly rather than through the session, which is the one thing a
/// render node is for: it grants no master, needs no seat, and on the hardware
/// backend there is no session to open it through at this point anyway — the
/// scripts, and so the first scene, run before `open_gpu`.
fn open_render_node(node: &Path) -> Result<GbmDevice<DrmDeviceFd>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(node)
        .with_context(|| format!("opening {}", node.display()))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file)));
    GbmDevice::new(fd).context("creating the GBM device")
}

/// Somewhere to write a file Qt has to be able to read back by path.
fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// Forget compiled QML, so the next scene is read from disk.
///
/// **In the tests, only on the Qt thread.** The compositor runs Qt on one
/// thread, and the tests have one of their own for it
/// (`qt_test::on_the_qt_thread`), but a reload in a test on any other of
/// `cargo test`'s threads clears the engine's component cache from there. Two
/// such clears at once, or one while the Qt thread builds a scene from that
/// cache, freed the same `QCache` twice and took the whole test binary down on
/// `SIGSEGV` (#237). Off the Qt thread, the clear is handed to it, so every
/// clear is serialised with the rest of Qt's work.
/// `tests::a_cache_clear_from_a_test_thread_runs_on_the_qt_thread`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn clear_cache() {
    #[cfg(test)]
    if !qt_test::is_the_qt_thread() {
        qt_test::on_the_qt_thread(clear_cache);
        return;
    }
    #[cfg(test)]
    qt_test::CLEARED_OFF_THE_QT_THREAD.fetch_add(
        usize::from(!qt_test::is_the_qt_thread()),
        std::sync::atomic::Ordering::Relaxed,
    );
    // SAFETY: the host checks that it has an engine.
    unsafe { ffi::solium_qml_clear_cache() }
}

/// Which `Solium.Theme` an engine given `import_path` the way the
/// compositor's own is given it resolves: the int property `mark` off that
/// singleton, or `None` when nothing resolves. A fresh engine of its own, so
/// the compositor's keeps its path; Qt has to have started. See
/// `hosting_tests::the_shipped_theme_is_found_before_a_users_own`.
#[cfg(test)]
#[expect(unsafe_code, reason = "calling into the Qt host")]
fn theme_mark_for_test(import_path: &std::ffi::OsStr) -> Option<i32> {
    let path = CString::new(import_path.as_encoded_bytes()).ok()?;
    // SAFETY: `path` outlives the call, which keeps nothing of it.
    let mark = unsafe { ffi::solium_qml_theme_mark_for_test(path.as_ptr()) };
    (mark != c_int::MIN).then_some(mark)
}

/// The class of the platform input context Qt built, `"none"`, or `"?"` when
/// the probe could not ask. Qt has to have started.
/// `launch::tests::the_compositors_qt_takes_no_input_method_from_the_session`.
#[cfg(test)]
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn input_context_for_test() -> String {
    // SAFETY: the host returns a NUL-terminated string it keeps until its
    // next call, copied here first.
    unsafe { CStr::from_ptr(ffi::solium_qml_input_context_for_test()) }
        .to_string_lossy()
        .into_owned()
}

/// Take the session's input method out of the compositor's own Qt (spike
/// SVC-S13).
///
/// Qt picks its input method inside `QGuiApplication`'s constructor, from
/// `QT_IM_MODULES` when that is set and from `QT_IM_MODULE` otherwise, loads
/// the plugin it names into the compositor and builds an input context from
/// it: with IBus in the session, IBus's own client, which the spike measured
/// starting a D-Bus thread. A hosted field types what the compositor's own
/// keyboard state says, so it needs none. Both names go, because either one
/// alone still loads a plugin; with neither, Qt builds no input context.
/// `launch::tests::the_compositors_qt_takes_no_input_method_from_the_session`.
///
/// The programs Solium starts still get the user's own: `main` notes the
/// environment first, and they are given what it noted.
/// `launch::tests::a_spawned_program_gets_the_input_method_the_compositors_qt_does_not`.
pub(crate) fn keep_input_methods_out() {
    // SAFETY: `remove_var` is unsound only against another thread reading
    // the environment at the same time. This runs from the top of `main`,
    // before any thread starts (`crate::prepare_environment`), and in a test
    // child that runs nothing else.
    #[expect(unsafe_code, reason = "std::env::remove_var is unsafe in edition 2024")]
    unsafe {
        std::env::remove_var("QT_IM_MODULE");
        std::env::remove_var("QT_IM_MODULES");
    }
}

/// Where QML modules are found, `Solium` among them.
///
/// Colon-separated, like a `PATH`, because there are two roots: the user's
/// own directory and the shipped one. Overridable so a whole design system
/// can be swapped without rebuilding, which is most of the point of it being
/// QML.
fn import_path() -> std::ffi::OsString {
    // Still the first word, and deliberately the *whole* answer rather than a
    // prefix: someone who names a path is replacing the search, not adding to
    // it. Unchanged by the move to `crate::assets`, which only decided where
    // the shipped half is.
    if let Some(path) = std::env::var_os("SOLIUM_QML_PATH") {
        return path;
    }
    search_path(user_qml_dir().as_deref(), &crate::assets::qml())
}

/// The import path, given the two roots it is built from.
///
/// Split out of [`import_path`] so the order can be asserted about without an
/// environment — `SOLIUM_QML_PATH` and `$XDG_CONFIG_HOME` are process-global
/// and `cargo test` is one process on several threads, so a test that set them
/// would be testing whichever thread got there last. `style::resolve` was split
/// from `style::find` for the same reason and is worth reading beside this.
///
/// Built as `OsString` rather than through `format!`, because a path is bytes:
/// `Path::display` is lossy and a home directory that is not UTF-8 would have
/// produced a search path with `U+FFFD` in it, pointing nowhere.
fn search_path(user: Option<&Path>, shipped: &Path) -> std::ffi::OsString {
    // The user's directory first, for the same reason the Lua search path puts
    // it first: dropping `Solium/Theme.qml` into ~/.config/solium/qml is meant
    // to restyle every frame and every surface, without copying the rest. It
    // does not yet: `qml/host.cpp` hands the entries to Qt one `addImportPath`
    // at a time, each of which goes in front of the ones before it, so Qt
    // searches them in the reverse order and the shipped module is found
    // first (#88; `hosting_tests::the_shipped_theme_is_found_before_a_users_own`).
    let mut path = std::ffi::OsString::new();
    for part in user
        .map(Path::to_path_buf)
        .into_iter()
        .chain([shipped.to_path_buf()])
    {
        if !path.is_empty() {
            path.push(":");
        }
        path.push(part);
    }
    path
}

/// `~/.config/solium/qml`, if it exists.
pub(crate) fn user_qml_dir() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        })?;
    let path = home.join("solium").join("qml");
    path.is_dir().then_some(path)
}

/// Advance every animation in the process, once per compositor frame.
///
/// Separate from rendering on purpose. The clock has to keep running even for
/// scenes that look settled -- an animation that is not advanced never
/// changes, so it never asks to be drawn, so it never gets advanced again, and
/// a loop with a pause in it dies at its first pause. Ticking is cheap and
/// unconditional; rendering waits to be asked.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn tick(elapsed: Duration) {
    hosted::touched();
    let millis = c_longlong::try_from(elapsed.as_millis()).unwrap_or(c_longlong::MAX);
    // SAFETY: the host is started before any scene exists, and this touches
    // only process-global state.
    unsafe { ffi::solium_qml_tick(millis) }
    morph::step(elapsed);
    note_the_clock();
}

/// The [`hosted::generation`] at which a tick or a drain last left the
/// animation clock still, or `u64::MAX` when it left it running.
///
/// An animation Qt is asked to start joins the clock only when Qt next runs
/// its event queue (a queued call), so for a moment the clock reads still
/// while a Transition or a flick has already begun. A tick or a drain runs
/// that queue; a clock still after one, with Qt not touched since, is a
/// clock nothing has asked to run.
static STILL_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

fn note_the_clock() {
    let still = if animating() {
        u64::MAX
    } else {
        hosted::generation()
    };
    STILL_AT.store(still, std::sync::atomic::Ordering::Relaxed);
}

/// Whether nothing at all can be animating: the clock was still when Qt last
/// ran its queue, nothing has touched Qt since, and it is still now. Then no
/// scene is in the middle of anything, and none needs its census walked.
/// `wake::tests::nothing_on_the_clock_is_no_walk`,
/// `wake::tests::a_transition_moves_on_the_frames_that_draw_it`.
fn nothing_on_the_clock() -> bool {
    STILL_AT.load(std::sync::atomic::Ordering::Relaxed) == hosted::generation() && !animating()
}

/// One descriptor Qt waits on, and for what. `SoliumQmlPollFd` in
/// `qml/host.h`, which is GLib's `GPollFD`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PollFd {
    pub(crate) fd: c_int,
    /// `G_IO_IN`, `G_IO_PRI` and `G_IO_OUT`, which on Linux are `poll`'s bits.
    /// `wake::tests::a_ready_descriptor_reaches_its_scene_with_no_frame_drawn`.
    pub(crate) events: u16,
    _revents: u16,
}

/// What Qt would wait for if it ran its own loop: the descriptors, written
/// into `fds`, and how long until its next timer is due, `None` when none is.
/// See `solium_qml_poll_set` in `qml/host.h`, and
/// `wake::tests::a_ready_descriptor_reaches_its_scene_with_no_frame_drawn`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn poll_set(fds: &mut Vec<PollFd>) -> Option<Duration> {
    let mut timeout: c_int = -1;
    loop {
        let capacity = c_int::try_from(fds.capacity()).unwrap_or(c_int::MAX);
        // SAFETY: `fds` has room for `capacity` entries, and the host writes
        // no more than that; touches only process-global state, as `tick`
        // does.
        let count =
            unsafe { ffi::solium_qml_poll_set(&raw mut timeout, fds.as_mut_ptr(), capacity) };
        let Ok(count) = usize::try_from(count) else {
            fds.clear();
            return None;
        };
        if count <= fds.capacity() {
            // SAFETY: the host wrote the first `count` entries.
            unsafe { fds.set_len(count) };
            break;
        }
        fds.clear();
        fds.reserve(count);
    }
    u64::try_from(timeout).ok().map(Duration::from_millis)
}

/// Whether anything in the process is on the animation clock, drawn or not
/// and whoever holds it: whether Qt's animation driver is running. See
/// `solium_qml_animating` in `qml/host.h`;
/// `wake::tests::a_timer_beside_an_undrawn_animation_fires_with_no_frame_drawn`,
/// `wake::tests::a_singleton_timer_beside_a_parentless_animation_fires_with_no_frame_drawn`.
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn animating() -> bool {
    // SAFETY: touches only process-global state, as `tick` does.
    unsafe { ffi::solium_qml_animating() != 0 }
}

/// Serve Qt between frames, on the clock [`tick`] advances, and say whether
/// that changed a scene: bring the clock to `elapsed`, deliver what Qt has
/// due, and, when `advance`, step every animation as a frame would. Pass
/// `false` while a frame is coming. See `solium_qml_drain` in `qml/host.h`;
/// `wake::tests::a_timer_fires_while_no_frame_is_drawn`, and on the GPU path
/// `dev/wirecheck`'s "a Timer on a GPU host, between frames".
#[expect(unsafe_code, reason = "calling into the Qt host")]
pub(crate) fn drain(elapsed: Duration, advance: bool) -> bool {
    no_frame_in_flight("qml::drain");
    hosted::touched();
    let millis = c_longlong::try_from(elapsed.as_millis()).unwrap_or(c_longlong::MAX);
    // SAFETY: touches only process-global state, as `tick` does.
    let changed = unsafe { ffi::solium_qml_drain(millis, c_int::from(advance)) != 0 };
    note_the_clock();
    changed
}

/// Matches `SOLIUM_QML_UNCHANGED` in `qml/host.h`.
const UNCHANGED: c_int = 2;

/// The result of a render: the scene's pixels, and whether they are new.
#[derive(Debug)]
pub(crate) struct Rendered<'a> {
    pub(crate) changed: bool,
    pub(crate) pixels: &'a [u8],
    pub(crate) stride: usize,
}

/// A live QML scene.
pub(crate) struct Scene {
    scene: *mut ffi::Scene,
    /// Device pixels — the size of the image the compositor uploads, and on
    /// the GPU path the size of the corner of its buffer the scene is drawn
    /// into, which can be smaller than the buffer (`qml::buffers`).
    size: (i32, i32),
    /// Device pixels per logical one.
    scale: f64,
    /// The buffer Qt draws into, on the GPU path; `None` on the software one.
    ///
    /// Held for the life of the scene even though nothing here reads it after
    /// the constructor. Qt is finished with it — EGL took its own reference
    /// during the import and the host keeps no fd — but the compositor
    /// re-imports the same dmabuf to sample what Qt drew, so it has to still
    /// exist. Nothing else owns it.
    target: Option<target::Target>,
    /// What the pacing counters call this scene.
    /// `pacing::tests::qml_time_is_charged_to_the_scene_that_spent_it`.
    pacing: crate::pacing::SceneId,
}

// The scene is bound to the GL context it was created on, and that context
// belongs to the render thread. Not Send, deliberately: sending it elsewhere
// would put Qt's scene graph on a thread with no current context.
impl Scene {
    /// One scene of the given pixel size, **on whichever path Qt came up on**.
    ///
    /// The constructor every scene in the compositor is built through, and the
    /// only one that is a decision rather than a preference. Qt fixes its scene
    /// graph inside `QGuiApplication` and a host that came up on one backend
    /// refuses scenes of the other kind — `host.cpp` says so in as many words,
    /// at both constructors — so this reads what Qt did rather than choosing
    /// anything.
    ///
    /// It is here, and public to the crate, because it was not. Three modules
    /// each picked a constructor for themselves and two of them picked the
    /// software one, so `SOLIUM_QML_GPU=1` produced a desktop with a wallpaper
    /// and no window frames and no pointer — every scene refused at
    /// construction, each refusal logged as its own unrelated failure. A
    /// fourth caller answering this question for itself is the same bug again.
    ///
    /// `check.rs`, behind `--check-qml`, is the one deliberate exception and
    /// says so where it sits: its host is software in every mode, so its scene is
    /// software by construction and not by preference. See
    /// `renderer::check_qml_is_software_in_every_mode`.
    pub(crate) fn for_host(
        qml_path: &Path,
        width: i32,
        height: i32,
        initial: Option<&str>,
    ) -> Result<Self> {
        // Qt's, and by a long way the most expensive thing Qt is ever asked to
        // do in a frame: a QML file read, compiled, instantiated into an object
        // tree, and on the GPU path a buffer allocated to render it into.
        //
        // Measured nested on the first frame of a session, before this was
        // bracketed: 283 ms, all of it inside `render::elements` and therefore
        // all of it reported against the compositor. Scenes are not only built
        // at startup — a window opening builds its decoration, a script can
        // declare a surface at any moment — so a frame that builds one is a
        // *stall on a running desktop*, which is very much the shape of thing
        // "sometimes everything lags" is made of. It should say so in Qt's
        // column, with `built` beside it.
        //
        // Interned from the path before the build, so the build's time is
        // charged to the scene being built
        // (`hosting_tests::a_scenes_build_and_render_are_charged_to_it`), and
        // given back when the build fails
        // (`hosted::tests::a_hosted_scene_is_named_by_its_file_and_monitor_and_gives_it_back`).
        let id = crate::pacing::scene_id(&crate::pacing::label_of(qml_path));
        let _qml = crate::pacing::qml(id);
        crate::pacing::scene_built();
        let built = if on_gpu() {
            Self::gpu_sized(qml_path, width, height, initial)
        } else {
            Self::with_properties(qml_path, width, height, initial)
        };
        match built {
            Ok(mut scene) => {
                scene.pacing = id;
                Ok(scene)
            }
            Err(err) => {
                crate::pacing::forget_scene(id);
                Err(err)
            }
        }
    }

    /// Load a QML file into a **software** scene, whatever the host is.
    ///
    /// Named for what it is rather than `new`, because `new` reads as the
    /// normal constructor and this one is an exception with exactly one
    /// legitimate caller: `check.rs`, behind `--check-qml`, which validates a
    /// file and exits. Anything that will be *drawn* wants [`Scene::for_host`], and on a
    /// GPU host this scene would be refused at construction — see `host.cpp`'s
    /// software constructor.
    ///
    /// Which is why its one caller decides `renderer::Entry::CheckQml` before
    /// [`start`], which is software in every mode. The pairing is the contract:
    /// this constructor is only sound in a process whose host was brought up
    /// software on purpose, and nothing here can check that from the inside.
    /// See `renderer::check_qml_is_software_in_every_mode`.
    pub(crate) fn software(qml_path: &Path, width: i32, height: i32) -> Result<Self> {
        Self::with_properties(qml_path, width, height, None)
    }

    /// Call this scene something more telling than its file, in the pacing
    /// report: a hosted scene's monitor, say. The name it had is given back.
    /// `hosted::tests::a_hosted_scene_is_named_by_its_file_and_monitor_and_gives_it_back`.
    pub(crate) fn label(&mut self, label: &str) {
        crate::pacing::forget_scene(self.pacing);
        self.pacing = crate::pacing::scene_id(label);
    }

    /// What the pacing counters call this scene.
    pub(crate) const fn pacing(&self) -> crate::pacing::SceneId {
        self.pacing
    }

    /// Build a scene, supplying properties it declares as required.
    ///
    /// Required properties must be given *at creation*: setting them after the
    /// fact is too late and the component never builds. `initial` is a JSON
    /// object.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    fn with_properties(
        qml_path: &Path,
        width: i32,
        height: i32,
        initial: Option<&str>,
    ) -> Result<Self> {
        let path = CString::new(qml_path.as_os_str().as_encoded_bytes())
            .map_err(|_| anyhow!("the QML path contains a NUL byte"))?;
        let initial = initial
            .map(|json| CString::new(json).map_err(|_| anyhow!("properties contain a NUL byte")))
            .transpose()?;
        let initial_ptr = initial
            .as_ref()
            .map_or(std::ptr::null(), |value| value.as_ptr());
        let mut error: *const c_char = std::ptr::null();

        // SAFETY: `path` and `initial` outlive the call; `error` is only read
        // when the call returns null, which is when the shim has set it.
        let scene = unsafe {
            ffi::solium_qml_scene_new_with(
                path.as_ptr(),
                width,
                height,
                initial_ptr,
                &raw mut error,
            )
        };

        if scene.is_null() {
            let reason = if error.is_null() {
                "unknown".to_owned()
            } else {
                // SAFETY: the shim sets this to a NUL-terminated string with
                // static or long-lived storage.
                unsafe { CStr::from_ptr(error) }
                    .to_string_lossy()
                    .into_owned()
            };
            return Err(anyhow!("loading {}: {reason}", qml_path.display()));
        }

        Ok(Self {
            scene,
            size: (width, height),
            scale: 1.0,
            target: None,
            pacing: crate::pacing::SceneId::NONE,
        })
    }

    /// A scene that renders into `target` on the GPU.
    ///
    /// The `Target` is moved in rather than borrowed. Qt has no further use for
    /// it once this returns, but the buffer is what the compositor samples, and
    /// tying its life to the scene's is the only arrangement in which the thing
    /// being read cannot be freed while something is still drawing into it.
    ///
    /// Leaves **no** GL context current on this thread.
    ///
    /// `QQuickRenderControl::initialize` makes Qt's own current and puts nothing
    /// back, so the host gives the thread up before returning — see
    /// `release_the_thread` in `qml/host.cpp`. That is deliberate and it is what
    /// lets this be called from somewhere with no renderer to restore, which
    /// `ShellSurface::new` is. An empty thread is safe *between* frames: every
    /// entry point on `GlesRenderer` itself makes its own context current
    /// before touching GL. It is not safe *inside* one — see
    /// [`no_frame_in_flight`], which is asserted here.
    ///
    /// `render_gpu` is the one call that does *not* hold to this, and says so.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    fn gpu(
        qml_path: &Path,
        width: i32,
        height: i32,
        target: target::Target,
        initial: Option<&str>,
    ) -> Result<Self> {
        // A GPU scene is built on a buffer exactly its size (the host's
        // constructor takes one size for both); it is given room to grow only
        // by a rebind (`qml::buffers`). A caller that allocated one size and
        // asked for another would hear about it a frame later, from the host,
        // in a warning about resizing — nowhere near the mistake. So it is
        // answered here, where the two sizes are both in scope.
        no_frame_in_flight("building a GPU scene");
        if (target.width, target.height) != (width, height) {
            return Err(anyhow!(
                "a {width}x{height} scene cannot render into a {}x{} buffer",
                target.width,
                target.height
            ));
        }
        let (fd, stride, modifier, fourcc) = target.as_ffi()?;
        let path = CString::new(qml_path.as_os_str().as_encoded_bytes())
            .map_err(|_| anyhow!("the QML path contains a NUL byte"))?;
        let initial = initial
            .map(|json| CString::new(json).map_err(|_| anyhow!("properties contain a NUL byte")))
            .transpose()?;

        // SAFETY: every pointer outlives the call. The fd is borrowed for the
        // length of it and nothing more: the host neither keeps nor dups it,
        // because EGL takes its own reference on the buffer inside
        // `eglCreateImageKHR` — measured, by closing the fd immediately after
        // the import and rendering correctly anyway. `target` stays the only
        // owner, and it outlives this call by being moved into the scene below.
        let scene = unsafe {
            ffi::solium_qml_scene_new_gpu(
                path.as_ptr(),
                width,
                height,
                fd,
                stride,
                c_ulonglong::from(modifier),
                c_uint::from(fourcc),
                initial
                    .as_ref()
                    .map_or(std::ptr::null(), |value| value.as_ptr()),
            )
        };
        if scene.is_null() {
            // No error string to report, unlike the software constructor: every
            // way this fails is a property of the driver or of Qt rather than
            // of the QML, so the useful detail is an EGL or GL code and the
            // host has already written it to the warning log.
            return Err(anyhow!(
                "the GPU scene would not load: {}",
                qml_path.display()
            ));
        }
        Ok(Self {
            scene,
            size: (width, height),
            scale: 1.0,
            target: Some(target),
            pacing: crate::pacing::SceneId::NONE,
        })
    }

    /// A GPU scene of `width` by `height` device pixels, buffer and all.
    ///
    /// A dmabuf cannot grow, so a size past the buffer's means a new buffer —
    /// but only the buffer. [`Scene::rebind_sized`] is how a surface outgrows
    /// one on this path, and [`Scene::resize`] how it changes size within one;
    /// this is only how it gets its first. `solium_qml_scene_resize` still
    /// refuses a size past the buffer, because it has no buffer to change to
    /// and falling through would swap the texture for a paint device and move
    /// the scene back onto the CPU behind the caller's back.
    ///
    /// Fails on a backend that set no allocator — the nested one — which is the
    /// only honest answer there: Qt is on the GPU, so a software scene is not
    /// available either.
    ///
    /// Leaves no GL context current on this thread, as [`Scene::gpu`] does.
    fn gpu_sized(qml_path: &Path, width: i32, height: i32, initial: Option<&str>) -> Result<Self> {
        let gbm = allocator().ok_or_else(|| {
            anyhow!("this backend has no GBM device, so it cannot render QML on the GPU")
        })?;
        let target = target::allocate(gbm, width, height)?;
        Self::gpu(qml_path, width, height, target, initial)
    }

    /// Move this scene onto a different buffer, keeping everything above it,
    /// and draw it at `width` by `height` into that buffer's top-left corner.
    ///
    /// The QML object tree survives, which is the point: rebuilding it restarts
    /// every animation inside the scene, and a pane's scene is resized on every
    /// frame of a window animation. A scene rebuilt per resize does not animate
    /// slowly, it never advances.
    ///
    /// The `Target` is moved in for the same reason [`Scene::gpu`] moves one in:
    /// the compositor samples this buffer, and tying its life to the scene's is
    /// the only arrangement where the thing being read cannot be freed while
    /// something is drawing into it. The previous one is dropped only once the
    /// host has taken the new one, so a rebind that failed leaves the scene on
    /// the buffer it was already drawing into.
    ///
    /// Leaves **no** GL context current on this thread, as building a scene and
    /// freeing one do — the host takes the thread for the import and gives it
    /// back. So this is subject to [`no_frame_in_flight`], asserted here.
    #[expect(unsafe_code, reason = "handing Qt a buffer we allocated")]
    fn rebind(
        &mut self,
        target: target::Target,
        width: i32,
        height: i32,
        scale: f64,
    ) -> Result<()> {
        no_frame_in_flight("rebinding a GPU scene");
        if self.target.is_none() {
            return Err(anyhow!("a software scene has no buffer to rebind"));
        }
        // Answered here rather than in a host warning, for the same reason
        // `gpu` answers it: this is where both sizes are in scope. A buffer
        // larger than the scene is the point (`qml::buffers`); a smaller one
        // cannot hold it.
        if width <= 0 || height <= 0 || width > target.width || height > target.height {
            return Err(anyhow!(
                "a {width}x{height} scene cannot render into a {}x{} buffer",
                target.width,
                target.height
            ));
        }
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let (fd, stride, modifier, fourcc) = target.as_ffi()?;

        // SAFETY: `self.scene` is non-null for the lifetime of `self`. The fd is
        // borrowed for the length of the call and nothing more — EGL takes its
        // own reference inside `eglCreateImageKHR` — and `target` outlives the
        // call either way, by being moved into `self` below or dropped after it.
        let ok = unsafe {
            ffi::solium_qml_scene_rebind(
                self.scene,
                fd,
                stride,
                c_ulonglong::from(modifier),
                c_uint::from(fourcc),
                target.width,
                target.height,
                width,
                height,
                scale,
            )
        };
        if !ok {
            // No error string, as with `gpu`: every way this fails is a property
            // of the driver or of Qt, and the host has already written the EGL
            // or GL code to the warning log.
            return Err(anyhow!(
                "Qt would not rebind the scene onto a {width}x{height} buffer"
            ));
        }
        // Held only after the host has taken its own reference, so a failed
        // rebind leaves the previous target in place and still being drawn. The
        // assignment is what drops the old one.
        self.target = Some(target);
        self.size = (width, height);
        self.scale = scale;
        Ok(())
    }

    /// Move this scene onto a fresh buffer of `buffer` device pixels, drawn
    /// at `width` by `height` in its top-left corner.
    ///
    /// [`Scene::rebind`] with the allocation done for it, the same way
    /// [`Scene::gpu_sized`] stands in for [`Scene::gpu`]. A caller that wants a
    /// differently sized scene has no business knowing what GBM is — see
    /// `ALLOCATOR`. How big a buffer to ask for is `qml::buffers`'.
    fn rebind_sized(
        &mut self,
        buffer: (i32, i32),
        width: i32,
        height: i32,
        scale: f64,
    ) -> Result<()> {
        hosted::touched();
        let gbm = allocator().ok_or_else(|| {
            anyhow!("this backend has no GBM device, so it cannot resize a GPU scene")
        })?;
        let target = target::allocate(gbm, buffer.0, buffer.1)?;
        self.rebind(target, width, height, scale)
    }

    /// The size of the buffer this scene draws into, on the GPU path: at
    /// least [`Self::size`], which is the corner of it the scene is drawn in.
    fn buffer_size(&self) -> Option<(i32, i32)> {
        self.target
            .as_ref()
            .map(|target| (target.width, target.height))
    }

    /// Which allocation the buffer is, on the GPU path: what tells a picture
    /// drawn into this buffer from one drawn into another
    /// (`paint::Sampled::buffer`).
    fn buffer_id(&self) -> Option<u64> {
        self.target.as_ref().map(|target| target.id)
    }

    /// The buffer this scene renders into, on the GPU path.
    ///
    /// What the compositor imports and samples. Borrowed rather than handed
    /// out: the scene owns the buffer, and the arrangement that makes the whole
    /// path safe is that the thing being read cannot outlive the thing drawing
    /// into it.
    fn buffer(&self) -> Option<&Dmabuf> {
        self.target.as_ref().map(|target| &target.dmabuf)
    }

    /// Render, returning a fence that signals when Qt's work has landed.
    ///
    /// `Ok(None)` means the scene was already up to date. A `None` fence inside
    /// `Some` means the driver gave none and the host waited with `glFinish`
    /// instead, so the frame is already complete — that is a correct answer and
    /// not an error, it just costs a stall rather than a hand-off.
    ///
    /// The one call here that leaves *Qt's* GL context current on this thread —
    /// building a scene and freeing one both leave none. It is not given back
    /// because the caller has to take its own context anyway before it can
    /// import Qt's fence, so a release here would only be an extra
    /// `eglMakeCurrent` on the way to the same place. Whoever holds a context
    /// has to make it current again before the next GL call, or that call fails
    /// somewhere with nothing to do with this one.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    fn render_gpu(&mut self) -> Result<Option<Option<OwnedFd>>> {
        if self.target.is_none() {
            // The host would refuse this too, with a warning. Refusing here
            // says which scene, and says it as an error the caller can carry.
            return Err(anyhow!("a software scene has no buffer to render into"));
        }
        no_frame_in_flight("rendering a GPU scene");
        let mut fence: c_int = -1;
        // SAFETY: `self.scene` is non-null for the lifetime of `self`, and
        // `fence` is a live local for the length of the call.
        let result = unsafe { ffi::solium_qml_scene_render_gpu(self.scene, &raw mut fence) };
        match result {
            0 => Err(anyhow!("the GPU render failed")),
            UNCHANGED => Ok(None),
            _ if fence < 0 => Ok(Some(None)),
            // SAFETY: the host handed ownership of this fd to us, and sets it
            // to -1 — caught above — on every path where it did not.
            _ => Ok(Some(Some(unsafe { OwnedFd::from_raw_fd(fence) }))),
        }
    }

    /// Resize a scene to `width` by `height` **device** pixels, at `scale`
    /// device pixels to a logical one.
    ///
    /// The scene is laid out in logical units and rasterised at the full size,
    /// so a titlebar declared 32 pixels tall in QML is 32 *logical* pixels on
    /// every monitor and is drawn with as many real pixels as that monitor has.
    /// The alternative — laying out in device pixels — makes every hardcoded
    /// size in every QML file mean something different per monitor.
    ///
    /// On a GPU scene the size can change up to the buffer's, the scene drawn
    /// into its top-left corner (`qml::buffers`), and no further: this call
    /// has no larger buffer to change to, so a size past it changes nothing
    /// here and the host would refuse it too. [`Scene::rebind_sized`] is the
    /// other half.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn resize(&mut self, width: i32, height: i32, scale: f64) {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        if width <= 0 || height <= 0 {
            return;
        }
        if self
            .buffer_size()
            .is_some_and(|buffer| width > buffer.0 || height > buffer.1)
        {
            return;
        }
        if self.size == (width, height) && (self.scale - scale).abs() < f64::EPSILON {
            return;
        }
        self.size = (width, height);
        self.scale = scale;
        hosted::touched();
        // SAFETY: `self.scene` is non-null for the lifetime of `self`.
        unsafe { ffi::solium_qml_scene_resize(self.scene, width, height, scale) }
    }

    /// Whether Qt has anything new to draw for this scene.
    ///
    /// Qt reports it through `renderRequested` and `sceneChanged`; asking is a
    /// flag read, so a screen of idle frames costs a comparison each.
    ///
    /// **Not the same question as [`Self::animation_in_flight`].** Qt raises
    /// this when a property that is actually rendered changes value, which a
    /// running animation does not do on every tick — so a scene can be clean
    /// and still be moving. Reading this alone as "still animating" is what
    /// froze decorations part-way through.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn needs_render(&self) -> bool {
        // SAFETY: `self.scene` is non-null for the lifetime of `self`.
        unsafe { ffi::solium_qml_scene_dirty(self.scene) != 0 }
    }

    /// Whether an animation inside this scene is still running.
    ///
    /// The other half of "will a later frame look different from this one",
    /// and the half [`Self::needs_render`] cannot answer: the tick that starts
    /// a `Behavior` has not moved anything yet, and an interpolation between
    /// two nearby values spends several ticks landing on the number it already
    /// had. Both are clean ticks in the middle of a live animation.
    ///
    /// Per scene, and deliberately not `QAnimationDriver::isRunning()`, which
    /// is process-wide: one animation anywhere would keep every scene drawing.
    /// `qml/host.cpp`'s `solium_qml_scene_animating` has the measurements, and
    /// `dev/wirecheck`'s scene case the proof. Only the process's "no" answers
    /// for every scene, and then the scene is not walked at all
    /// ([`nothing_on_the_clock`]).
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn animation_in_flight(&self) -> bool {
        let still = c_int::from(nothing_on_the_clock());
        // SAFETY: `self.scene` is non-null for the lifetime of `self`.
        unsafe { ffi::solium_qml_scene_animating(self.scene, still) != 0 }
    }

    /// The scene is not asked whether it moves this pass: a Transition seen
    /// running is forgotten, since one that ended while nobody looked would
    /// have its next run judged by the old one's start, and be called stuck.
    /// `wake::tests::a_transition_not_asked_about_is_forgotten`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn animation_unasked(&self) {
        // SAFETY: `self.scene` is non-null for the lifetime of `self`.
        let _nothing = unsafe { ffi::solium_qml_scene_animating(self.scene, 1) };
    }

    /// Keep the scene but stop it ticking, or start it again: its running
    /// Timers stopped and root animations paused, to start again when it is
    /// shown, and its changes asking for no frame. A native lock's scenes
    /// while the session is unlocked (`lock_scene.rs`).
    /// `lock_scene::tests::a_kept_scene_neither_ticks_nor_wakes_while_unlocked`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn set_quiet(&mut self, quiet: bool) {
        // SAFETY: `self.scene` is non-null for the lifetime of `self`.
        unsafe { ffi::solium_qml_scene_set_quiet(self.scene, c_int::from(quiet)) }
    }

    /// How many times a property's name has been looked up to read it, in this
    /// process. `wake::tests::a_property_is_looked_for_once_and_read_every_time`.
    #[cfg(test)]
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn property_lookups_for_test() -> u64 {
        // SAFETY: reads one counter of the host's.
        unsafe { ffi::solium_qml_property_lookups() }
    }

    /// How many scenes the census has walked in this process: what
    /// [`Self::animation_in_flight`] spends when it is not answered by the
    /// clock alone.
    #[cfg(test)]
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn census_walks_for_test() -> u64 {
        // SAFETY: reads a process-global counter.
        unsafe { ffi::solium_qml_census_walks() }
    }

    /// Whether the census found QtQuick's classes, so it asks each object
    /// about them by pointer rather than by name.
    #[cfg(test)]
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn census_classes_found_for_test() -> bool {
        // SAFETY: touches only process-global state.
        unsafe { ffi::solium_qml_census_classes_found() != 0 }
    }

    /// Whether a Timer or an animation in the scene is running.
    #[cfg(test)]
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn ticking_for_test(&self) -> bool {
        // SAFETY: `self.scene` is non-null for the lifetime of `self`.
        unsafe { ffi::solium_qml_scene_ticking(self.scene) != 0 }
    }

    /// Render the scene if it has changed, then hand back its pixels.
    ///
    /// Premultiplied ARGB32 with the returned row stride, owned by the scene
    /// and valid until the next render or resize — hence the borrow. `changed`
    /// is false when Qt reported nothing to redraw, in which case the pixels
    /// are the previous frame's and do not need re-uploading.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn render(&mut self) -> Result<Rendered<'_>> {
        // Qt's share of the frame, on the software path: the whole of the scene
        // graph rasterised into a `QImage`. The copy out of that image and the
        // upload of it are the compositor's and the driver's respectively, and
        // are measured where they happen -- see `pacing::Phase::Qml`. Charged
        // to this scene too: `hosting_tests::a_scenes_build_and_render_are_charged_to_it`.
        let _qml = crate::pacing::qml(self.pacing);
        // SAFETY: `self.scene` is non-null for the lifetime of `self`.
        let status = unsafe { ffi::solium_qml_scene_render(self.scene) };
        if status == 0 {
            return Err(anyhow!("the QML scene failed to render"));
        }
        let changed = status != UNCHANGED;
        if changed {
            crate::pacing::scene_rendered();
        }

        let mut stride: c_int = 0;
        // SAFETY: the scene rendered, so its image exists.
        let pixels = unsafe { ffi::solium_qml_scene_pixels(self.scene, &raw mut stride) };
        if pixels.is_null() || stride <= 0 {
            return Err(anyhow!("the QML scene produced no pixels"));
        }

        let stride = stride as usize;
        let height = usize::try_from(self.size.1.max(0)).unwrap_or_default();
        // SAFETY: the host guarantees `stride * height` readable bytes, owned
        // by the scene; the borrow ties them to `&mut self`, so the next render
        // cannot happen while they are held.
        let bytes = unsafe { std::slice::from_raw_parts(pixels, stride * height) };
        Ok(Rendered {
            changed,
            pixels: bytes,
            stride,
        })
    }

    /// Read a string property and clear it.
    ///
    /// The one direction state flows out of QML: a button writes it, the
    /// compositor takes it. A property both sides wrote would be two
    /// authorities over one piece of state, which is the mistake the old
    /// fork's drawer made.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn take_string(&mut self, name: &str) -> Option<String> {
        // Clearing the property runs the scene's handlers for it, which can
        // move its items.
        // `surface::tests::a_cached_hit_follows_published_rows_and_a_taken_action`.
        hosted::touched();
        let name = CString::new(name).ok()?;
        // SAFETY: `name` outlives the call.
        let value = unsafe { ffi::solium_qml_scene_take_string(self.scene, name.as_ptr()) };
        if value.is_null() {
            return None;
        }
        // SAFETY: non-null means the host stored a NUL-terminated string that
        // stays valid until the next call on this scene, and it is copied here.
        Some(
            unsafe { CStr::from_ptr(value) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn set_string(&mut self, name: &str, value: &str) {
        hosted::touched();
        let (Ok(name), Ok(value)) = (CString::new(name), CString::new(value)) else {
            tracing::warn!(name, "property name or value contains a NUL byte");
            return;
        };
        // SAFETY: both strings outlive the call.
        unsafe { ffi::solium_qml_scene_set_string(self.scene, name.as_ptr(), value.as_ptr()) }
    }

    /// Set a whole-number property on the scene's root.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn set_int(&mut self, name: &str, value: i32) {
        hosted::touched();
        let Ok(name) = std::ffi::CString::new(name) else {
            return;
        };
        // SAFETY: the scene is live for as long as `self`, and the name is a
        // NUL-terminated string that outlives the call.
        unsafe { ffi::solium_qml_scene_set_int(self.scene, name.as_ptr(), value) }
    }

    /// Read a whole-number property from the scene's root.
    ///
    /// `name` is a property *path*: `insetTop` and `insets.top` both work. A
    /// grouped property is a child object held in a property, and reaching
    /// into one used to be impossible here — `QObject::property` takes a name
    /// and looked the whole dotted string up in one piece, so `insets.top`
    /// resolved to nothing and read back as a perfectly plausible 0. See the
    /// note on `solium_qml_scene_get_int` in `qml/host.h`.
    #[expect(unsafe_code, reason = "as above")]
    pub(crate) fn get_int(&mut self, name: &str) -> i32 {
        let Ok(name) = std::ffi::CString::new(name) else {
            return 0;
        };
        // SAFETY: as above.
        unsafe { ffi::solium_qml_scene_get_int(self.scene, name.as_ptr()) }
    }

    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn set_bool(&mut self, name: &str, value: bool) {
        hosted::touched();
        let Ok(name) = CString::new(name) else {
            tracing::warn!(name, "property name contains a NUL byte");
            return;
        };
        // SAFETY: `name` outlives the call.
        unsafe { ffi::solium_qml_scene_set_bool(self.scene, name.as_ptr(), c_int::from(value)) }
    }

    /// Read a bool property QML owns.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn get_bool(&self, name: &str) -> bool {
        let Ok(name) = CString::new(name) else {
            return false;
        };
        // SAFETY: `name` outlives the call.
        unsafe { ffi::solium_qml_scene_get_bool(self.scene, name.as_ptr()) != 0 }
    }

    /// Read a number property QML owns, or `fallback` when the scene has no
    /// property by that path. Path-aware, as [`Self::get_int`] is.
    /// `decoration::tests::a_layers_opacity_is_its_roots_and_one_when_it_has_none`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn get_real(&self, name: &str, fallback: f64) -> f64 {
        let Ok(name) = CString::new(name) else {
            return fallback;
        };
        // SAFETY: `name` outlives the call.
        unsafe { ffi::solium_qml_scene_get_real(self.scene, name.as_ptr(), fallback) }
    }

    /// Watch `fd` from inside Qt, with a `QSocketNotifier` this scene owns:
    /// each read adds the bytes it got to the int property `name`. `fd` has
    /// to stay open until the scene is dropped. See
    /// `solium_qml_scene_watch_for_test` in `qml/host.h`, and
    /// `wake::tests::a_ready_descriptor_reaches_its_scene_with_no_frame_drawn`.
    #[cfg(test)]
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn watch_for_test(&mut self, fd: std::os::fd::BorrowedFd<'_>, name: &str) -> bool {
        use std::os::fd::AsRawFd as _;

        let Ok(name) = CString::new(name) else {
            return false;
        };
        // SAFETY: the scene is live for as long as `self`, and `name` outlives
        // the call; the host keeps only the descriptor's number.
        unsafe {
            ffi::solium_qml_scene_watch_for_test(self.scene, fd.as_raw_fd(), name.as_ptr()) != 0
        }
    }

    /// Let an object go in this scene the way a `Repeater` or a `Loader` lets
    /// an item go, with `deleteLater` asked for from outside any event. See
    /// `solium_qml_let_go_for_test` in `qml/host.cpp`, and
    /// `tests::a_scene_freed_deletes_what_its_items_let_go_of_first`.
    #[cfg(test)]
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn let_go_for_test(&mut self) {
        // SAFETY: the scene is live for as long as `self`.
        let _ = unsafe { ffi::solium_qml_let_go_for_test(self.scene) };
    }

    /// How many layers the style at this scene's root declares.
    ///
    /// `-1` when the root is not a `PaneStyle` at all, which is a different
    /// answer from `0`: a bundle whose `Pane.qml` declares the wrong root
    /// object has to be told apart from one that declares the right root and
    /// forgot to put any layers in it. See `crate::style::load`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn layer_count(&self) -> i32 {
        // SAFETY: `self.scene` is non-null for the lifetime of `self`.
        unsafe { ffi::solium_qml_scene_layer_count(self.scene) }
    }

    /// One field of one layer, as the string QML holds it as.
    ///
    /// `None` when the layer has no such property — which is also what an item
    /// in `layers` that is not a `Layer` reports, since the property is a
    /// `list<Item>` and accepts any `Item`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn layer_field(&self, index: usize, field: &str) -> Option<String> {
        let field = CString::new(field).ok()?;
        let index = c_int::try_from(index).ok()?;
        // SAFETY: `field` outlives the call.
        let value = unsafe { ffi::solium_qml_scene_layer_field(self.scene, index, field.as_ptr()) };
        if value.is_null() {
            return None;
        }
        // SAFETY: non-null means the host stored a NUL-terminated string that
        // stays valid until the next call on this thread, and it is copied
        // here before anything else can make one.
        Some(
            unsafe { CStr::from_ptr(value) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    /// Every element of a `list<string>` property, in declaration order.
    ///
    /// Empty when there is no such property, which is deliberately the same
    /// answer as an empty list: `PaneStyle.requires` is what this reads, and a
    /// style that declares nothing and one that declares `[]` are both saying
    /// *portable*. Where that distinction does matter — `layers` — the count is
    /// asked for separately and `-1` carries it.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn string_list(&self, name: &str) -> Vec<String> {
        let Ok(name) = CString::new(name) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for index in 0.. {
            // SAFETY: `name` outlives the call.
            let value =
                unsafe { ffi::solium_qml_scene_string_at(self.scene, name.as_ptr(), index) };
            if value.is_null() {
                break;
            }
            // SAFETY: non-null means the host stored a NUL-terminated string
            // that stays valid until the next call on this thread, and it is
            // copied here before anything else can make one.
            out.push(
                unsafe { CStr::from_ptr(value) }
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        out
    }

    /// Pointer input in scene coordinates. `None` is motion.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    pub(crate) fn pointer(&mut self, x: f64, y: f64, pressed: Option<bool>) {
        hosted::touched();
        let pressed = match pressed {
            Some(true) => 1,
            Some(false) => 0,
            None => -1,
        };
        // SAFETY: `self.scene` is non-null for the lifetime of `self`.
        unsafe { ffi::solium_qml_scene_pointer(self.scene, x, y, pressed) }
    }
}

impl Drop for Scene {
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    fn drop(&mut self) {
        // The pacing counters' name for it is given back:
        // `hosted::tests::a_hosted_scene_is_named_by_its_file_and_monitor_and_gives_it_back`.
        crate::pacing::forget_scene(self.pacing);

        // The buffer goes after the scene, which is what the field order in the
        // struct buys: a `Drop` body runs before the fields are dropped. Qt's
        // teardown releases the EGLImage it made from the dmabuf, and doing
        // that while the fd it was made from is already closed is a question
        // not worth asking of a driver.
        //
        // On a GPU scene this leaves *no* GL context current — Qt makes its own
        // current to tear the RHI down and then releases it, whatever was
        // current on the way in. Measured, in both orderings. Anything holding
        // a context has to make it current again afterwards.
        //
        if self.target.is_some() {
            no_frame_in_flight("freeing a GPU scene");
        }

        // SAFETY: freed exactly once, since `Scene` is not Clone and this
        // pointer is never handed out.
        unsafe { ffi::solium_qml_scene_free(self.scene) }
    }
}

impl std::fmt::Debug for Scene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Which of the two paths a scene is on is the first thing worth knowing
        // about it in a log, and it is not visible from the size.
        f.debug_struct("Scene")
            .field("size", &self.size)
            .field("gpu", &self.target.is_some())
            .finish()
    }
}

/// The one thread in a test process that is allowed to touch Qt.
///
/// Here rather than in whichever module first needed it, because the rule it
/// encodes belongs to the QML engine: it is the test-time half of [`start`]'s
/// "must happen on the thread that renders". `decoration` and `style` both
/// build scenes in their tests and both go through this.
#[cfg(test)]
pub(crate) mod qt_test {
    /// Run a test body on the one thread in this process that touches Qt.
    ///
    /// **Not a nicety, and not about racing.** [`super::start`]'s own first
    /// line says Qt has to come up on the thread that renders, and a
    /// `QQmlEngine` means it: the engine belongs to whichever thread created
    /// it, and a scene built from it on another one dies on
    ///
    /// ```text
    /// QQmlEngine: Illegal attempt to connect to QQuickMouseArea(…) that is in
    /// a different thread than the QML engine QQmlEngine(…)
    /// ```
    ///
    /// which is a `qFatal`. Qt aborts, so it is not one test failing — it is
    /// the whole binary going down on `SIGABRT`, and with no tracing subscriber
    /// installed the message that says why never reaches anyone. Measured: two
    /// frames built in two `#[test]`s pass one at a time and abort the run at
    /// `--test-threads=2`, which is the default.
    ///
    /// `cargo test` hands every test an arbitrary worker thread, so the fix is
    /// not a lock — a lock serialises the work without pinning it — but a
    /// thread of our own that all of it is handed to. Which is what the
    /// compositor does: one render thread, and Qt lives on it. Jobs are taken
    /// one at a time, so this serialises them as well.
    ///
    /// A panic is carried back and resumed here, so an assertion inside reads
    /// as that assertion failing on the test that wrote it.
    ///
    /// The work is not over until what it left Qt's worker-script thread to
    /// do is done: freeing a scene leaves that thread its `WorkerScript`
    /// engines to delete, and the process must not exit under them (#503).
    pub(crate) fn on_the_qt_thread(work: impl FnOnce() + Send + 'static) {
        type Job = Box<dyn FnOnce() + Send>;
        static QT: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<Job>>> =
            std::sync::OnceLock::new();

        let sender = QT.get_or_init(|| {
            let (sender, receiver) = std::sync::mpsc::channel::<Job>();
            std::thread::spawn(move || {
                ON_IT.with(|on_it| on_it.set(true));
                // Until the channel closes, which is when the process ends.
                for job in receiver {
                    job();
                }
            });
            std::sync::Mutex::new(sender)
        });

        let (done, finished) = std::sync::mpsc::channel();
        let job: Job = Box::new(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            // What the work's freed scenes left Qt's worker-script thread to do
            // is done before the test is, after a panic too. The test may be
            // the process's last, and that thread's work run into the
            // process's exit corrupts the heap (#503).
            let outcome = match (outcome, settle_workers()) {
                (Ok(()), false) => {
                    let busy: Box<dyn std::any::Any + Send> = Box::new(format!(
                        "Qt's worker-script thread was still busy {SETTLE:?} after the work ended"
                    ));
                    Err(busy)
                }
                (outcome, _) => outcome,
            };
            // The receiver is on a live test thread waiting on it; there is
            // nothing useful to do here if it has gone.
            let _ = done.send(outcome);
        });

        let sender = sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(sender.send(job).is_ok(), "the Qt thread is gone");
        drop(sender);

        match finished.recv() {
            Ok(Ok(())) => (),
            Ok(Err(panicked)) => std::panic::resume_unwind(panicked),
            Err(gone) => std::panic::resume_unwind(Box::new(format!(
                "the Qt thread went without saying why: {gone}"
            ))),
        }
    }

    /// How long a test's work may leave Qt's worker-script thread busy once it
    /// has ended: a script still running after this long is the test's own.
    const SETTLE: std::time::Duration = std::time::Duration::from_secs(10);

    /// Wait, up to [`SETTLE`], until Qt's worker-script thread has handled
    /// what the work posted to it, and say whether it did. See
    /// `solium_qml_settle_workers` in `qml/host.h`;
    /// `tests::the_qt_threads_work_ends_with_the_worker_scripts_it_freed_gone`.
    #[expect(unsafe_code, reason = "calling into the Qt host")]
    fn settle_workers() -> bool {
        let millis = std::ffi::c_int::try_from(SETTLE.as_millis()).unwrap_or(std::ffi::c_int::MAX);
        // SAFETY: called on the Qt thread, the one thread that touches Qt.
        unsafe { super::ffi::solium_qml_settle_workers(millis) != 0 }
    }

    thread_local! {
        /// Whether this is the thread [`on_the_qt_thread`] runs its work on.
        static ON_IT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Whether the code running now is on the Qt thread.
    /// `scripted::tests::a_surface_synced_off_the_qt_thread_builds_nothing`.
    /// How many times the engine's component cache was cleared from a thread
    /// other than the Qt thread: none, since #237 (see [`super::clear_cache`]).
    pub(crate) static CLEARED_OFF_THE_QT_THREAD: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    pub(crate) fn is_the_qt_thread() -> bool {
        ON_IT.with(std::cell::Cell::get)
    }
}

#[cfg(test)]
mod tests {
    /// **Qt's warnings and errors are counted**, for `--check` to fail on;
    /// its debug and info lines are not.
    #[test]
    fn qt_warnings_and_errors_are_counted() {
        super::qt_test::on_the_qt_thread(|| {
            let message = c"counted";
            let mark = super::warning_mark();
            for level in [
                super::LOG_DEBUG,
                super::LOG_INFO,
                super::LOG_WARN,
                super::LOG_ERROR,
            ] {
                super::solium_qml_log_from_qt(
                    level,
                    std::ptr::null(),
                    message.as_ptr(),
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                );
            }
            assert_eq!(super::warnings_since(mark), 2);
        });
    }

    /// **A scene freed deletes what its items let go of first** (#395). An
    /// object let go of with `deleteLater` from a call into the host, as a
    /// `Repeater` lets go of a delegate when the compositor changes its model,
    /// is not deleted by draining Qt's events: the compositor runs no Qt event
    /// loop. It goes when its scene is freed, while the scene's window, its
    /// context and its hosting record are still there -- not from Qt's exit
    /// handlers once they are gone, where every session ended on a corrupted
    /// heap.
    #[test]
    #[expect(unsafe_code, reason = "asking the Qt host what became of the object")]
    fn a_scene_freed_deletes_what_its_items_let_go_of_first() {
        super::qt_test::on_the_qt_thread(|| {
            super::start().expect("Qt starts");
            let directory = std::env::temp_dir().join("solium-qml-test-let-go");
            let _ = std::fs::remove_dir_all(&directory);
            std::fs::create_dir_all(&directory).expect("a temporary directory");
            let path = directory.join("Scene.qml");
            std::fs::write(&path, "import QtQuick\nItem {}\n").expect("writing the scene");
            let mut scene = super::Scene::for_host(&path, 64, 16, None).expect("the scene builds");
            scene.let_go_for_test();
            let _ = super::drain(std::time::Duration::ZERO, false);
            // SAFETY: no scene is passed, so the host only reads its own flag.
            let waiting = unsafe { super::ffi::solium_qml_let_go_for_test(std::ptr::null_mut()) };
            assert_eq!(
                waiting, 0,
                "the premise: draining Qt's events does not delete it"
            );
            drop(scene);
            // SAFETY: as above.
            let after = unsafe { super::ffi::solium_qml_let_go_for_test(std::ptr::null_mut()) };
            assert_eq!(
                after, 1,
                "freeing the scene left it waiting (0), or deleted it after the window (2)"
            );
            let _ = std::fs::remove_dir_all(&directory);
        });
    }

    /// The threads of this process that Qt named `QQmlThread`: one for each
    /// type loader, including the one a `WorkerScript`'s engine loads its
    /// script with.
    fn type_loader_threads() -> std::collections::BTreeSet<u64> {
        std::fs::read_dir("/proc/self/task")
            .expect("this process's threads")
            .filter_map(|task| {
                let task = task.ok()?;
                let name = std::fs::read_to_string(task.path().join("comm")).ok()?;
                if name.trim_end() != "QQmlThread" {
                    return None;
                }
                task.file_name().to_str()?.parse().ok()
            })
            .collect()
    }

    /// **The Qt thread's work ends with the worker scripts it freed gone**
    /// (#503). A `WorkerScript` runs in a JavaScript engine of its own on Qt's
    /// worker-script thread, and freeing its scene only asks that thread to
    /// delete the engine, whenever it next gets to it. Left to it, the delete
    /// ran after the test had ended, into the process's exit: the engine's
    /// destructor sweeps Qt's type registry while `exit()` destroys it, and
    /// the process died of a corrupted heap after every test had passed.
    ///
    /// The worker here is half a second into a message when its scene is
    /// freed, so its engine outlives the work on the Qt thread unless that
    /// waits for it. The engine's own type-loader thread is how its going is
    /// seen from outside.
    #[test]
    fn the_qt_threads_work_ends_with_the_worker_scripts_it_freed_gone() {
        const BUSY_MS: i32 = 500;
        let (loaders_out, loaders_in) = std::sync::mpsc::channel();
        super::qt_test::on_the_qt_thread(move || {
            super::start().expect("Qt starts");
            let directory = std::env::temp_dir().join("solium-qml-test-worker-freed");
            let _ = std::fs::remove_dir_all(&directory);
            std::fs::create_dir_all(&directory).expect("a temporary directory");
            std::fs::write(
                directory.join("worker.js"),
                r"
                WorkerScript.onMessage = function (message) {
                    const until = Date.now() + message.busy
                    while (Date.now() < until) {}
                    WorkerScript.sendMessage({})
                }
                ",
            )
            .expect("writing the worker");
            let path = directory.join("Scene.qml");
            std::fs::write(
                &path,
                r"
                import QtQuick

                Item {
                    id: root
                    property bool answered: false
                    property int busy: 0
                    onBusyChanged: worker.sendMessage({ busy: busy })
                    WorkerScript {
                        id: worker
                        source: 'worker.js'
                        onReadyChanged: if (ready) worker.sendMessage({ busy: 0 })
                        onMessage: root.answered = true
                    }
                }
                ",
            )
            .expect("writing the scene");
            // The engine every scene shares starts a loader thread of its own
            // with its first scene, and keeps it.
            let plain = directory.join("Plain.qml");
            std::fs::write(&plain, "import QtQuick\nItem {}\n").expect("writing a plain scene");
            drop(super::Scene::for_host(&plain, 64, 16, None).expect("the plain scene builds"));

            let before = type_loader_threads();
            let mut scene = super::Scene::for_host(&path, 64, 16, None).expect("the scene builds");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !scene.get_bool("answered") && std::time::Instant::now() < deadline {
                let _ = super::drain(std::time::Duration::ZERO, false);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(scene.get_bool("answered"), "the worker never answered");
            let loaders: Vec<u64> = type_loader_threads().difference(&before).copied().collect();
            assert!(
                !loaders.is_empty(),
                "the premise: a worker's engine loads its script on a thread of its own"
            );

            scene.set_int("busy", BUSY_MS);
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
            let _ = loaders_out.send(loaders);
        });

        let loaders = loaders_in.recv().expect("the worker's loader threads");
        // Its last moments: the loader thread is told to stop and waited
        // for, and only then leaves the kernel's list.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
        let mut left = type_loader_threads();
        while loaders.iter().any(|thread| left.contains(thread))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
            left = type_loader_threads();
        }
        let still: Vec<&u64> = loaders
            .iter()
            .filter(|thread| left.contains(thread))
            .collect();
        assert!(
            still.is_empty(),
            "the freed worker's engine outlived the work that freed it: its loader thread \
             {still:?} still runs"
        );
    }

    /// **A cache clear from a test thread runs on the Qt thread (#237).**
    /// `cargo test` runs this on one of its own threads, as a reload in any
    /// test does; the clear has to reach the engine from the Qt thread, where
    /// every other Qt call of the tests is made, or two at once free the same
    /// cache twice.
    #[test]
    fn a_cache_clear_from_a_test_thread_runs_on_the_qt_thread() {
        use std::sync::atomic::Ordering;
        assert!(
            !super::qt_test::is_the_qt_thread(),
            "the premise: this test runs on one of cargo's threads"
        );
        let before = super::qt_test::CLEARED_OFF_THE_QT_THREAD.load(Ordering::Relaxed);
        super::clear_cache();
        let handed: Vec<std::thread::JoinHandle<()>> = (0..4)
            .map(|_| std::thread::spawn(super::clear_cache))
            .collect();
        for each in handed {
            assert!(each.join().is_ok(), "a clear on its own thread panicked");
        }
        assert_eq!(
            super::qt_test::CLEARED_OFF_THE_QT_THREAD.load(Ordering::Relaxed),
            before,
            "no clear reached Qt from a thread other than the Qt thread"
        );
    }

    /// The guard has to actually catch the thing it exists for, and a guard
    /// that is never exercised is a comment with a runtime cost.
    #[test]
    fn a_scene_touched_inside_a_live_frame_is_refused() {
        assert_eq!(super::FRAMES_IN_FLIGHT.with(super::Cell::get), 0);
        {
            let _frame = super::frame_in_flight();
            assert_eq!(super::FRAMES_IN_FLIGHT.with(super::Cell::get), 1);
            // Nested, as the offscreen pass does.
            let _inner = super::frame_in_flight();
            assert_eq!(super::FRAMES_IN_FLIGHT.with(super::Cell::get), 2);
        }
        assert_eq!(super::FRAMES_IN_FLIGHT.with(super::Cell::get), 0);
    }

    /// And it has to *panic* in a debug build rather than only log, or the
    /// thing it is meant to stop is not stopped.
    ///
    /// Debug only, because that is the half of `no_frame_in_flight` that
    /// panics; a release build logs the same thing and carries on, which is
    /// deliberate and is argued there.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "live GlesFrame")]
    fn the_assertion_fires() {
        let _frame = super::frame_in_flight();
        super::no_frame_in_flight("a test");
    }
}

/// The import path's order.
///
/// Nothing here starts Qt: [`search_path`] is string work over two directories,
/// and the point of having split it out is that its order can be read off
/// without a QML engine, a display or an environment.
#[cfg(test)]
mod search_path_tests {
    use std::path::{Path, PathBuf};

    use super::search_path;

    /// The parts of a search path, in order.
    fn parts(path: &std::ffi::OsStr) -> Vec<PathBuf> {
        path.to_string_lossy()
            .split(':')
            .map(PathBuf::from)
            .collect()
    }

    /// The user's directory is in front of the shipped one in the string,
    /// which is the order the design means Qt to search: a `Solium/Theme.qml`
    /// dropped into the user's directory, with nothing else copied, would then
    /// be the one that resolves. Qt searches it in the reverse order, so
    /// today it is not (#88;
    /// `hosting_tests::the_shipped_theme_is_found_before_a_users_own`).
    ///
    /// Asserted as a *position*, not as a path. The shipped half moved to
    /// `crate::assets` and could move again; what may not change is that the
    /// user's directory is in front of it.
    #[test]
    fn the_user_directory_comes_before_the_shipped_one() {
        let user = Path::new("/home/someone/.config/solium/qml");
        let shipped = Path::new("/usr/share/solium/qml");
        let parts = parts(&search_path(Some(user), shipped));
        let user_at = parts.iter().position(|part| part == user);
        let shipped_at = parts.iter().position(|part| part == shipped);
        assert!(
            user_at < shipped_at,
            "the user's directory must come before the shipped one: {parts:?}"
        );
    }

    /// No user directory is one fewer entry, not an empty one — a leading
    /// colon is an entry, and it names the process's working directory.
    #[test]
    fn no_user_directory_leaves_no_empty_entry() {
        let shipped = Path::new("/usr/share/solium/qml");
        let path = search_path(None, shipped);
        assert_eq!(parts(&path), vec![shipped.to_path_buf()]);
        assert!(
            !path.to_string_lossy().starts_with(':'),
            "an empty first entry would put the working directory on the path"
        );
    }

    /// A home directory that is not UTF-8 survives, which `format!` over
    /// `Path::display` did not: it substituted `U+FFFD` and produced an entry
    /// pointing at a directory that does not exist.
    #[test]
    fn a_path_that_is_not_utf8_is_not_mangled() {
        use std::os::unix::ffi::OsStrExt as _;
        let raw = std::ffi::OsStr::from_bytes(b"/home/\xff/.config/solium/qml");
        let path = search_path(Some(Path::new(raw)), Path::new("/usr/share/solium/qml"));
        assert!(
            path.as_bytes().starts_with(raw.as_bytes()),
            "the user's directory was rewritten on its way onto the path"
        );
    }

    /// The real composition, with the resolver's real answer: whatever
    /// `crate::assets` decided, the user's directory still goes in front of it.
    ///
    /// `SOLIUM_QML_PATH` is not exercised here on purpose. It is read by
    /// `import_path` and returned whole before this function is reached, and
    /// setting a process-global variable to prove that would be a test racing
    /// every other test in the binary — which is what splitting this out of
    /// `import_path` was for.
    #[test]
    fn the_shipped_half_is_whatever_assets_resolved() {
        let user = Path::new("/home/someone/.config/solium/qml");
        let shipped = crate::assets::qml();
        assert_eq!(
            parts(&search_path(Some(user), &shipped)),
            vec![user.to_path_buf(), shipped]
        );
    }
}

/// Hosting a scene the way a shell's is hosted, with nothing but Qt's own
/// modules.
///
/// These start Qt, on the one thread that may touch it, and build real scenes.
#[cfg(test)]
mod hosting_tests {
    use std::path::{Path, PathBuf};

    use super::qt_test::on_the_qt_thread;

    /// A fresh directory under the system's temporary one.
    fn fixture_dir(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("a temporary directory");
        directory
    }

    fn write(path: &Path, text: impl AsRef<[u8]>) {
        std::fs::write(path, text).expect("writing a fixture");
    }

    /// **The shipped `Solium.Theme` is found before a user's own** (#88), so
    /// a `Solium/Theme.qml` dropped into `~/.config/solium/qml` restyles
    /// nothing yet.
    ///
    /// Two roots, each holding a `Solium` module whose `Theme` has a `mark` of
    /// its own, are put on a search path by `search_path`, the user's first,
    /// and handed to a fresh engine the way `qml/host.cpp` hands the
    /// compositor's its path, one `addImportPath` per entry. Each of those
    /// goes in front of the ones before it, so the shipped root is searched
    /// first and its `Theme` is the one a scene gets. Fixing #88 turns this
    /// round.
    #[test]
    fn the_shipped_theme_is_found_before_a_users_own() {
        on_the_qt_thread(|| {
            let directory = fixture_dir("solium-qml-test-import-order");
            let user = directory.join("user");
            let shipped = directory.join("shipped");
            for (root, mark) in [(&user, 1), (&shipped, 2)] {
                let module = root.join("Solium");
                std::fs::create_dir_all(&module).expect("a module directory");
                write(
                    &module.join("qmldir"),
                    "module Solium\nsingleton Theme 1.0 Theme.qml\n",
                );
                write(
                    &module.join("Theme.qml"),
                    format!(
                        "pragma Singleton\nimport QtQml\nQtObject {{ property int mark: {mark} }}\n"
                    ),
                );
            }

            super::start().expect("Qt starts");
            let path = super::search_path(Some(&user), &shipped);
            assert_eq!(
                super::theme_mark_for_test(&path),
                Some(2),
                "the Theme that resolved is not the shipped one (1 is the user's): {path:?}"
            );

            let _ = std::fs::remove_dir_all(&directory);
        });
    }

    /// **A root shaped like a window is drawn through its content item**, and
    /// its properties are the scene's.
    ///
    /// A window is not an Item: what is declared in it goes into its
    /// `contentItem`. So a root that is not an Item but holds a `contentItem`
    /// is drawn through that, and the root's own properties, `action` among
    /// them, are still where the compositor reads and writes. The root here
    /// is a plain `QtObject` holding one, which is that shape and nothing else
    /// of a window.
    #[test]
    fn a_window_shaped_root_is_drawn_through_its_content_item() {
        on_the_qt_thread(|| {
            let directory = fixture_dir("solium-qml-test-window-shaped-root");
            let scene = directory.join("Windowed.qml");
            write(
                &scene,
                r##"
                import QtQuick

                QtObject {
                    property int built: 7
                    property string action: ""
                    readonly property int drawnWidth: content.width

                    readonly property Item contentItem: Rectangle {
                        id: content
                        color: "#ff0000"

                        Rectangle { x: 0; y: 0; width: 4; height: 4; color: "#0000ff" }
                    }
                }
                "##,
            );

            super::start().expect("Qt starts");
            let mut scene =
                super::Scene::for_host(&scene, 16, 16, None).expect("a window-shaped root builds");
            assert_eq!(
                scene.get_int("built"),
                7,
                "the root's own property is unreachable"
            );
            assert_eq!(
                scene.get_int("drawnWidth"),
                16,
                "the content item was not given the scene's size"
            );
            scene.set_string("action", "open-launcher");
            assert_eq!(
                scene.take_string("action").as_deref(),
                Some("open-launcher")
            );

            // The pixels, on the path that has them to read.
            if !super::on_gpu() {
                let rendered = scene.render().expect("the scene renders");
                let pixel = |x: usize, y: usize| {
                    let at = y * rendered.stride + x * 4;
                    rendered.pixels.get(at..at + 4).map(<[u8]>::to_vec)
                };
                // Premultiplied ARGB32, little-endian: blue, green, red, alpha.
                assert_eq!(
                    pixel(1, 1),
                    Some(vec![255, 0, 0, 255]),
                    "the child is not drawn"
                );
                assert_eq!(
                    pixel(10, 10),
                    Some(vec![0, 0, 255, 255]),
                    "the colour is not drawn"
                );
            }

            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
        });
    }

    /// **Every colour the shipped `Solium.Theme` publishes is a grey**: red,
    /// green and blue the same. The maintainer's decision for now (2026-10-04)
    /// is a dark theme in black, greys and white, with no accent hue and none
    /// of the logo's or the wallpaper's colours, so this is the rule
    /// `Theme.qml`'s comment states.
    ///
    /// The colours are found by walking the singleton from QML rather than by
    /// a list written here, so one added later is held to the rule too; and
    /// their number is checked against the `property color` lines in the file,
    /// so a walk that silently found nothing could not pass.
    #[test]
    fn every_colour_the_theme_publishes_is_a_grey() {
        on_the_qt_thread(|| {
            let directory = fixture_dir("solium-qml-test-theme-greys");
            let scene = directory.join("Greys.qml");
            write(
                &scene,
                r#"
                import QtQuick
                import Solium

                Item {
                    // "name r g b a", 0 to 255, for every colour on Theme.
                    readonly property var colours: {
                        const found = [];
                        for (const key in Theme) {
                            const value = Theme[key];
                            if (value !== null && typeof value === "object"
                                    && value.hslHue !== undefined) {
                                found.push([key, value.r, value.g, value.b, value.a]
                                    .map((it, at) => at === 0 ? it : Math.round(it * 255))
                                    .join(" "));
                            }
                        }
                        return found;
                    }
                }
                "#,
            );

            super::start().expect("Qt starts");
            let built = super::Scene::for_host(&scene, 16, 16, None).expect("the scene builds");
            let colours = built.string_list("colours");

            let source = std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/qml/Solium/Theme.qml"
            ))
            .expect("the shipped Theme.qml");
            let declared = source
                .lines()
                .filter(|line| line.contains("property color "))
                .count();
            assert!(declared > 0, "Theme.qml declares no colours");
            assert_eq!(
                colours.len(),
                declared,
                "the walk found {colours:?}, and Theme.qml declares {declared} colours"
            );

            let tinted: Vec<&String> = colours
                .iter()
                .filter(|colour| {
                    let channels: Vec<&str> = colour.split(' ').skip(1).take(3).collect();
                    channels.windows(2).any(|pair| pair[0] != pair[1])
                })
                .collect();
            assert!(
                tinted.is_empty(),
                "a Theme colour with a hue (name r g b a): {tinted:?}"
            );

            drop(built);
            let _ = std::fs::remove_dir_all(&directory);
        });
    }

    /// **The time Qt spends building a scene and drawing it is charged to
    /// that scene**, inside a measured pass, under its folder and file.
    #[test]
    fn a_scenes_build_and_render_are_charged_to_it() {
        on_the_qt_thread(|| {
            let directory = fixture_dir("solium-qml-test-charged");
            let path = directory.join("Charged.qml");
            write(&path, "import QtQuick\nRectangle { color: \"red\" }\n");
            super::start().expect("Qt starts");

            let _measured = crate::pacing::measured();
            let pass = crate::pacing::frame();
            let mut scene = super::Scene::for_host(&path, 16, 16, None).expect("the scene builds");
            let built = crate::pacing::spent(scene.pacing());
            let label = crate::pacing::label(scene.pacing());
            let drawn = if super::on_gpu() {
                None
            } else {
                scene.render().expect("the scene renders");
                Some(crate::pacing::spent(scene.pacing()))
            };
            pass.finish(0);

            assert_eq!(label.as_deref(), Some("solium-qml-test-charged/Charged"));
            assert!(built > 0, "the build was charged to no scene");
            if let Some(drawn) = drawn {
                assert!(drawn > built, "the render was charged to no scene");
            }
            drop(scene);
            let _ = std::fs::remove_dir_all(&directory);
        });
    }
}
