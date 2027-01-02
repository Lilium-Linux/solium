//! The *compositor's* side of the join, on real hardware.
//!
//! joincheck proved Qt can fill a buffer we allocated. This proves the
//! compositor can then put it on screen, by running the exact sequence
//! `ShellSurface::on_gpu` runs, against a real smithay `GlesRenderer` built the
//! way `tty::State::open_gpu` builds one:
//!
//!   scene_new_gpu -> restore our EGL context -> render_gpu -> restore again
//!   -> EGLFence::import -> Renderer::wait -> import_dmabuf
//!   -> TextureRenderElement::draw into an offscreen target -> read back
//!
//! The picture is checked against the *memory* path rather than against an
//! absolute orientation: the same known image is uploaded with `import_memory`
//! (which is top-down by definition, and is what the software shell path uses)
//! and drawn through the identical element parameters. Two readbacks that match
//! byte for byte mean the GPU buffer is stored the same way the memory one is,
//! whatever convention the offscreen target itself has -- it cancels.
//!
//! Rust side: the crate's own `crates/solium/src/qml/target.rs`, by path.
//! C++ side: the crate's own `crates/solium/qml/host.cpp`, compiled from source.

use anyhow::{Context, Result, anyhow};
use smithay::backend::allocator::gbm::GbmDevice;
use smithay::backend::allocator::{Buffer as _, Fourcc};
use smithay::backend::drm::DrmDeviceFd;
use smithay::backend::egl::fence::EGLFence;
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::renderer::element::texture::TextureRenderElement;
use smithay::backend::renderer::element::{Element as _, Id, Kind, RenderElement};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexProgram, GlesTexture, Uniform};
use smithay::backend::renderer::sync::SyncPoint;
use smithay::backend::renderer::{
    Bind as _, Color32F, ExportMem as _, Frame as _, ImportDma as _, ImportMem as _,
    Offscreen as _, Renderer as _,
};
use smithay::utils::{DeviceFd, Rectangle, Scale, Transform};
use std::ffi::{CString, c_char, c_int, c_uint, c_void};
use std::os::fd::{FromRawFd as _, OwnedFd};

// The crate's own allocator, included by path relative to this file rather
// than copied: `allocate` and `as_ffi` here are the real functions.
#[path = "../../../crates/solium/src/qml/target.rs"]
#[allow(
    dead_code,
    reason = "target.rs carries fields only the compositor reads"
)]
mod target;

// The compositor's buffer policy (`qml.buffers`), included by path, so
// `WIRECHECK_TIME_RESIZE` times the rule the compositor draws with.
#[path = "../../../crates/solium/src/qml/buffers.rs"]
#[allow(
    dead_code,
    reason = "buffers.rs carries the configuration half only the compositor reads"
)]
mod buffers;

// The compositor's smithay registrations, read from each shader's own source
// (#95) and included by path, so cases 11 and 11h register exactly what
// `pass::Programs::clip` does
// (`pass::tests::the_registered_uniforms_are_the_declared_ones_but_smithays`).
#[path = "../../../crates/solium/src/pass/uniforms.rs"]
mod uniforms;

mod fx0;
mod fx2;
mod fx3;

unsafe extern "C" {
    fn solium_qml_start_gpu(import_path: *const c_char) -> c_int;
    fn solium_qml_scene_new_gpu(
        qml_path: *const c_char,
        width: c_int,
        height: c_int,
        dmabuf_fd: c_int,
        stride: c_int,
        modifier: u64,
        fourcc: c_uint,
        initial_json: *const c_char,
    ) -> *mut c_void;
    fn solium_qml_scene_render_gpu(scene: *mut c_void, fence_fd: *mut c_int) -> c_int;
    fn solium_qml_host_next_sized_by_root(width: c_int, height: c_int);
    fn solium_qml_scene_root_size(scene: *const c_void, width: *mut f64, height: *mut f64)
    -> c_int;
    fn solium_qml_scene_resize(scene: *mut c_void, width: c_int, height: c_int, scale: f64);
    fn solium_qml_scene_rebind(
        scene: *mut c_void,
        dmabuf_fd: c_int,
        stride: c_int,
        modifier: u64,
        fourcc: c_uint,
        buffer_width: c_int,
        buffer_height: c_int,
        width: c_int,
        height: c_int,
        scale: f64,
    ) -> bool;
    fn solium_qml_scene_set_int(scene: *mut c_void, name: *const c_char, value: c_int);
    fn solium_qml_scene_set_string(scene: *mut c_void, name: *const c_char, value: *const c_char);
    fn solium_qml_scene_set_bool(scene: *mut c_void, name: *const c_char, value: c_int);
    fn solium_qml_scene_get_int(scene: *mut c_void, name: *const c_char) -> c_int;
    fn solium_qml_scene_free(scene: *mut c_void);
    fn solium_qml_scene_animating(scene: *const c_void, still: c_int) -> c_int;
    fn solium_qml_tick(elapsed_ms: i64);
    fn solium_qml_next_due_ms() -> c_int;
    fn solium_qml_drain(elapsed_ms: i64, advance: c_int) -> c_int;
    fn solium_qml_animating() -> c_int;

    fn wirecheck_belief_names_scene(scene: *mut c_void) -> c_int;
    fn wirecheck_egl_agrees_with(scene: *mut c_void) -> c_int;
    fn wirecheck_anything_animating() -> c_int;

    fn join_readback(
        node: *const c_char,
        dmabuf_fd: c_int,
        w: c_int,
        h: c_int,
        stride: c_int,
        modifier: u64,
        fourcc: c_uint,
        out: *mut u8,
    ) -> c_int;
}

/// Qt's diagnostics, for a harness that has no `tracing` in it.
///
/// `host.cpp` installs a Qt message handler that calls this, and the compositor
/// defines it in `crates/solium/src/qml.rs` with one `tracing` macro per level.
/// Nothing in this binary links that crate, so the symbol has to exist here
/// too — and it has to *print*, because the render control's entire content is
/// Qt saying it could not build a render target, and a control whose
/// diagnostics vanish is a control nobody can read.
///
/// The `qt` prefix and the bracketed category are the only difference from what
/// Qt's own handler used to put on these lines. Nothing in README.md's
/// expectations reads them: every line quoted there is one this harness prints
/// about its own assertions.
#[unsafe(no_mangle)]
extern "C" fn solium_qml_log_from_qt(
    level: c_int,
    category: *const c_char,
    message: *const c_char,
    _file: *const c_char,
    _line: c_int,
    _function: *const c_char,
) {
    // Borrowed for the call and no longer, exactly as host.h says.
    let borrowed = |ptr: *const c_char| -> String {
        if ptr.is_null() {
            return String::new();
        }
        // SAFETY: host.cpp passes a QMessageLogContext's own pointers, or the
        // bytes of a QByteArray that outlives the call.
        unsafe { std::ffi::CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    };
    // The SOLIUM_QML_LOG_* values from crates/solium/qml/host.h.
    let name = match level {
        0 => "debug",
        1 => "info",
        3 => "error",
        _ => "warn",
    };
    eprintln!("qt {name} [{}]: {}", borrowed(category), borrowed(message));
}

/// `icon.cpp`'s other half, same as `solium_qml_log_from_qt` above: nothing
/// in this binary links `crates/solium/src/icon.rs`, so the symbol has to
/// exist here too. Nothing this harness renders asks for
/// `image://solium/icon/...`, so there is nothing to resolve: always "not
/// found", which is a real, valid answer `icon.cpp` already handles (an
/// empty `QImage`), not a special case.
#[unsafe(no_mangle)]
extern "C" fn solium_icon_lookup(_name: *const c_char, _size: c_int, _scale: c_int) -> *mut c_char {
    std::ptr::null_mut()
}

/// Always called with what `solium_icon_lookup` returned, which is always
/// null here, so there is nothing to free; defined anyway because `icon.cpp`
/// calls it unconditionally when a lookup does return something.
#[unsafe(no_mangle)]
extern "C" fn solium_icon_lookup_free(path: *mut c_char) {
    if path.is_null() {
        return;
    }
    // SAFETY: only ever a pointer `solium_icon_lookup` returned, which here
    // is always null -- this path never runs, kept only so the two symbols
    // match the real compositor's contract exactly.
    unsafe {
        drop(std::ffi::CString::from_raw(path));
    }
}

/// The corner curve for the real `qml/rounded.cpp` and `qml/thumbnail.cpp`,
/// as the compositor hands it to them (`crates/solium/src/qml.rs`).
#[unsafe(no_mangle)]
extern "C" fn solium_corner_glsl() -> *const c_char {
    const SOURCE: &str = concat!(solium_effects::corner_glsl!(), "\0");
    SOURCE.as_ptr().cast()
}

#[unsafe(no_mangle)]
extern "C" fn solium_corner_reach(r: f64, smoothing: f64, half: f64) -> f64 {
    solium_effects::corner::reach(r, smoothing, half)
}

#[unsafe(no_mangle)]
extern "C" fn solium_corner_power(r: f64, a: f64) -> f64 {
    solium_effects::corner::power(r, a)
}

/// This checkout, from where the binary was compiled rather than from where it
/// happens to be run.
fn repo() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf()
}

/// Everything Qt must be told before it exists, so it touches no hardware.
///
/// The same four settings `qml::keep_qt_off_the_hardware` writes, for the same
/// reason and with the same measurements behind them: eglfs will otherwise open
/// the card node and take DRM master from whatever session is running. Done
/// here rather than left to the caller so this is one binary to run and not a
/// binary plus a remembered environment.
fn keep_qt_off_the_hardware(node: &str) -> Result<()> {
    let config = std::env::temp_dir().join("wirecheck-eglfs-kms.json");
    std::fs::write(
        &config,
        format!("{{ \"device\": \"{node}\", \"headless\": \"64x64\" }}\n"),
    )
    .with_context(|| format!("writing {}", config.display()))?;
    // SAFETY: single-threaded, before Qt exists, and nothing else here reads
    // the environment.
    unsafe {
        std::env::set_var("QT_QPA_PLATFORM", "eglfs");
        std::env::set_var("QT_QPA_EGLFS_KMS_CONFIG", &config);
        std::env::set_var("QT_QPA_EGLFS_DISABLE_INPUT", "1");
        std::env::set_var("QT_QPA_EGLFS_KMS_NO_EVENT_READER_THREAD", "1");
        std::env::set_var("QT_QPA_NO_SIGNAL_HANDLER", "1");
        std::env::set_var("QT_QPA_ENABLE_TERMINAL_KEYBOARD", "1");
        // Qt's warnings went to journald on Fedora otherwise, which was the
        // whole diagnostic half of host.cpp invisible. See dev/README.md.
        //
        // Redundant now that host.cpp installs its own message handler and
        // `solium_qml_log_from_qt` above prints them: Qt's default handler is
        // the only thing this variable steers, and nothing reaches it any more.
        // Kept because it covers the window before the handler is installed,
        // and because a harness that stops printing Qt's own words is a thing
        // this project should have to decide on rather than inherit.
        std::env::set_var("QT_FORCE_STDERR_LOGGING", "1");
    }
    Ok(())
}

/// What the probe QML paints, top-down, as ARGB8888 little-endian (B,G,R,A).
///
/// The same four quadrants joincheck uses: top-left blue, top-right green,
/// bottom-left white, bottom-right red.
fn expected_argb(w: i32, h: i32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let px: [u8; 4] = match (y >= h / 2, x >= w / 2) {
                (false, false) => [255, 0, 0, 255],    // blue
                (false, true) => [0, 255, 0, 255],     // green
                (true, false) => [255, 255, 255, 255], // white
                (true, true) => [0, 0, 255, 255],      // red
            };
            let i = ((y * w + x) * 4) as usize;
            out[i..i + 4].copy_from_slice(&px);
        }
    }
    out
}

/// A distinct picture per guard texture, so a name that got swapped for another
/// is as visible as a name that got deleted.
fn guard_image(index: usize, w: i32, h: i32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    #[allow(clippy::cast_possible_truncation)]
    let seed = (index as u8).wrapping_mul(37).wrapping_add(29);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            // Never all-zero: a deleted texture samples as zeros, and a guard
            // that was legitimately zero could not tell the two apart.
            out[i] = seed | 0x11;
            #[allow(clippy::cast_possible_truncation)]
            {
                out[i + 1] = (x as u8) | 0x21;
                out[i + 2] = (y as u8) | 0x41;
            }
            out[i + 3] = 255;
        }
    }
    out
}

/// Which GL object names exist in the compositor's context right now.
///
/// The direct instrument. "Did the picture change" only catches a delete that
/// happens to hit a name we are still sampling; this catches every delete, of
/// every object kind, whether or not anything was using it.
fn gl_names(renderer: &mut GlesRenderer, upto: u32) -> Result<Vec<(char, u32)>> {
    renderer
        .with_context(|gl| {
            let mut live = Vec::new();
            for name in 1..=upto {
                unsafe {
                    if gl.IsTexture(name) != 0 {
                        live.push(('t', name));
                    }
                    if gl.IsBuffer(name) != 0 {
                        live.push(('b', name));
                    }
                    if gl.IsFramebuffer(name) != 0 {
                        live.push(('f', name));
                    }
                    if gl.IsProgram(name) != 0 {
                        live.push(('p', name));
                    }
                    if gl.IsRenderbuffer(name) != 0 {
                        live.push(('r', name));
                    }
                }
            }
            live
        })
        .map_err(|err| anyhow!("gl_names: {err}"))
}

/// Empty the GL error queue, and say what was in it.
///
/// `glGetError` pops **one** error per call and clears it, so a probe that does
/// not drain first reports whatever the last few hundred lines happened to
/// leave behind and attributes it to the operation it is sitting under. That is
/// not hypothetical: under the render control the queue already holds 0x501
/// before the rebind, and the probe after the rebind reported it as the
/// rebind's -- failing the run with a message naming code that is fine and
/// sending the reader there.
///
/// So each probed operation is bracketed: drain to zero immediately before it,
/// read once immediately after it. Anything the drain finds is printed rather
/// than fatal -- it belongs to something further up, and failing here would be
/// the same misattribution in the other direction.
fn drain_gl_errors(renderer: &mut GlesRenderer, before: &str) -> Result<()> {
    let found = renderer
        .with_context(|gl| {
            let mut found = Vec::new();
            // Bounded: a context that never returns GL_NO_ERROR would otherwise
            // spin here for ever, which is a worse failure than a missed error.
            for _ in 0..32 {
                let error = unsafe { gl.GetError() };
                if error == 0 {
                    break;
                }
                found.push(format!("0x{error:x}"));
            }
            found
        })
        .map_err(|err| anyhow!("draining GL errors: {err}"))?;
    if !found.is_empty() {
        println!("  !! GL error(s) {found:?} already pending BEFORE {before}; drained, not theirs");
    }
    Ok(())
}

fn open_gbm(path: &str) -> Result<GbmDevice<DrmDeviceFd>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("opening {path}"))?;
    GbmDevice::new(DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file))))
        .context("creating the GBM device")
}

/// `surface.rs::restore`, verbatim in behaviour.
fn restore(renderer: &GlesRenderer) -> Result<()> {
    unsafe { renderer.egl_context().make_current() }
        .map_err(|err| anyhow!("making our EGL context current again: {err}"))
}

/// `surface.rs::wait_for`, verbatim in behaviour.
fn wait_for(renderer: &mut GlesRenderer, fence: OwnedFd) -> Result<()> {
    let imported = {
        let display = renderer.egl_context().display();
        EGLFence::import(display, fence).map_err(|err| anyhow!("importing Qt's fence: {err}"))?
    };
    renderer
        .wait(&SyncPoint::from(imported))
        .map_err(|err| anyhow!("waiting on Qt's fence: {err}"))
}

/// Clear the scene's buffer to transparent, through the compositor's renderer.
///
/// `glFinish` rather than a fence: this has to have landed before Qt is asked
/// to draw over it, and the point of the wipe is defeated by racing it.
fn wipe(
    renderer: &mut GlesRenderer,
    buffer: &smithay::backend::allocator::dmabuf::Dmabuf,
    w: i32,
    h: i32,
) -> Result<()> {
    let mut buffer = buffer.clone();
    {
        let mut framebuffer = renderer
            .bind(&mut buffer)
            .map_err(|err| anyhow!("binding the scene buffer to wipe it: {err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, (w, h).into(), Transform::Normal)
            .map_err(|err| anyhow!("wiping: {err}"))?;
        frame
            .clear(
                Color32F::TRANSPARENT,
                &[Rectangle::from_size((w, h).into())],
            )
            .map_err(|err| anyhow!("clearing: {err}"))?;
        let _ = frame
            .finish()
            .map_err(|err| anyhow!("finishing the wipe: {err}"))?;
    }
    renderer
        .with_context(|gl| unsafe { gl.Finish() })
        .map_err(|err| anyhow!("finishing the wipe: {err}"))?;
    Ok(())
}

/// A `w`x`h` image of one colour, in the byte order every fourcc here uses.
///
/// `fourth` is the A of an ARGB8888 and the X of an XRGB8888 -- the same byte,
/// and the whole point of `the rounded corners cut` below passing **zero** for
/// it in the no-alpha case. See `fragment.rs`'s `NO_ALPHA` arm: the X byte is
/// undefined by the format, an ordinary opaque client leaves it at zero, and a
/// shader that multiplies it in draws that window completely invisible.
fn solid(w: i32, h: i32, blue_green_red: [u8; 3], fourth: u8) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    for pixel in out.chunks_exact_mut(4) {
        pixel[..3].copy_from_slice(&blue_green_red);
        pixel[3] = fourth;
    }
    out
}

/// Draw a texture through a fragment program and read the pixels back.
///
/// [`draw_and_read`]'s sibling, and it exists because they cannot be one
/// function: a `TextureRenderElement` has no constructor that takes a program
/// -- which is the whole reason `solium::clip::Clipped` is written by hand --
/// so the program has to reach the draw through `render_texture_from_to`. The
/// argument list is `Clipped::draw`'s, in the same order, deliberately: what
/// this is checking is the call the compositor makes.
fn draw_through_program(
    renderer: &mut GlesRenderer,
    texture: &GlesTexture,
    program: &GlesTexProgram,
    side: i32,
    radii: (f32, f32, f32, f32),
) -> Result<Vec<u8>> {
    let mut into: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (side, side).into())
        .map_err(|err| anyhow!("offscreen buffer for the program draw: {err}"))?;
    let size = (side, side).into();
    {
        let mut framebuffer = renderer
            .bind(&mut into)
            .map_err(|err| anyhow!("binding the program draw's buffer: {err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, size, Transform::Normal)
            .map_err(|err| anyhow!("starting the program draw: {err}"))?;
        // Transparent, as `pool::paint` clears a capture to, so a cut
        // corner reads back as nothing rather than as black.
        frame
            .clear(Color32F::TRANSPARENT, &[Rectangle::from_size(size)])
            .map_err(|err| anyhow!("clearing: {err}"))?;
        frame
            .render_texture_from_to(
                texture,
                Rectangle::from_size((f64::from(side), f64::from(side)).into()),
                Rectangle::from_size(size),
                &[Rectangle::from_size(size)],
                // Nothing claimed opaque, so this blends. A region an element
                // calls opaque is drawn with blending DISABLED
                // (`gles/mod.rs:2585`), and the mask would stop working there.
                &[],
                Transform::Normal,
                1.0,
                Some(program),
                &[
                    // `(tl, tr, bl, br)` -- `Corners`' field order, which is
                    // the order `fragment.rs` indexes `corner_radius` by, and
                    // the order `clip::Clipped`'s uniforms pack. Four values
                    // the CALLER chooses
                    // rather than one repeated, because a transposition
                    // type-checks, compiles, and draws a perfectly ordinary
                    // window with its corners swapped. `rounded_corners_cut`
                    // sends four distinct ones for exactly that reason, and it
                    // is the only draw in the tree that can see the packing of
                    // the tuple in this file.
                    //
                    // A 4-tuple and not a bare `f32`, which `UniformValue`
                    // would turn into `_1f` against a `vec4` location and
                    // mismatch the `UniformType::_4f` this program was compiled
                    // with above, leaving every fragment unset.
                    Uniform::new(solium_effects::fragment::RADIUS_UNIFORM, radii),
                    // Both physical, and both the texture's own size, which is
                    // the pair the shader's `v_coords * tex_size` is written
                    // against. If this never arrives the uniform stays 0, the
                    // clamp makes `r` 0 and `away` 0, and every fragment comes
                    // back at exactly 50% -- so the centre assertion below is
                    // also the check that `tex_size` reached the program.
                    Uniform::new(
                        solium_effects::fragment::SIZE_UNIFORM,
                        (side as f32, side as f32),
                    ),
                ],
            )
            .map_err(|err| anyhow!("drawing through the program: {err}"))?;
        let _ = frame
            .finish()
            .map_err(|err| anyhow!("finishing the program draw: {err}"))?;
    }
    let framebuffer = renderer
        .bind(&mut into)
        .map_err(|err| anyhow!("re-binding the program draw to read it: {err}"))?;
    let mapping = renderer
        .copy_framebuffer(
            &framebuffer,
            Rectangle::from_size((side, side).into()),
            Fourcc::Argb8888,
        )
        .map_err(|err| anyhow!("copying the program draw: {err}"))?;
    drop(framebuffer);
    let pixels = renderer
        .map_texture(&mapping)
        .map_err(|err| anyhow!("mapping the program draw: {err}"))?
        .to_vec();
    Ok(pixels)
}

/// **That the compiled program actually cuts a corner**, which compiling it
/// does not say.
///
/// Every other check on this shader in the tree is a statement about its
/// *text*: `fragment.rs` matches whole lines, and `pass.rs` transcribes the
/// distance field into Rust and evaluates it. A defect this class of check
/// cannot see, by construction, is a line ADDED to the program -- append
/// `gl_FragColor = vec4(1.0);` after the mask and every `has_line`, the
/// `corner_radius` usage loop, `FIELD`, the `away` transcription, fmt, clippy,
/// the build and the compile above all stay green while every window with a
/// radius renders a solid white rectangle. Measured, not imagined.
///
/// So: draw a known picture through the program the compositor would use, read
/// it back, and ask three things of the pixels. Three points and two counts
/// rather than a golden image, deliberately -- a golden image is how a GPU gate
/// becomes flaky and then gets switched off, which would be worse than not
/// checking at all.
///
/// Two of smithay's three variants are covered. It compiles the program for
/// `&[]`, `&[NO_ALPHA]` and `&[EXTERNAL]` and picks between them per texture
/// from the texture's own format, so importing the same picture twice -- once
/// as ARGB8888 and once as XRGB8888 -- draws through two different programs.
/// `EXTERNAL` is not reachable from here: it is chosen when the format is
/// `None`, which is how a hardware-decoded video surface arrives, and nothing
/// in this harness can make one.
fn rounded_corners_cut(renderer: &mut GlesRenderer, program: &GlesTexProgram) -> Result<()> {
    // 64x64 because every other readback here is, and a radius of a quarter of
    // the side puts 68 pixels on the softened band -- enough that the antialias
    // count below is a property rather than a lucky pixel.
    const SIDE: i32 = 64;
    const RADIUS: f32 = 16.0;
    // B, G, R: the byte order both `import_memory` and `copy_framebuffer` use
    // here. Three different values, so a channel swap is as visible as a
    // missing draw.
    const COLOUR: [u8; 3] = [0x3C, 0x78, 0xC8];

    for (what, fourcc, fourth) in [
        ("alpha", Fourcc::Argb8888, 255_u8),
        // ZERO, and that is the case rather than an arbitrary filler: the X
        // byte of an XRGB8888 is undefined, an ordinary opaque client leaves it
        // at nought, and a shader that multiplied it in would draw that window
        // completely invisible. `fragment.rs`'s `NO_ALPHA` arm exists for this
        // and nothing until now has drawn through it.
        ("no-alpha", Fourcc::Xrgb8888, 0_u8),
    ] {
        let source = renderer
            .import_memory(
                &solid(SIDE, SIDE, COLOUR, fourth),
                fourcc,
                (SIDE, SIDE).into(),
                false,
            )
            .map_err(|err| anyhow!("import_memory for the {what} variant: {err}"))?;
        let out = draw_through_program(
            renderer,
            &source,
            program,
            SIDE,
            (RADIUS, RADIUS, RADIUS, RADIUS),
        )?;
        let at = |x: i32, y: i32| -> [u8; 4] {
            let i = ((y * SIDE + x) * 4) as usize;
            [out[i], out[i + 1], out[i + 2], out[i + 3]]
        };

        // 1. The middle is the picture, untouched and opaque.
        //
        // Which is three claims at once. The mask leaves the interior alone; the
        // colour survives the program unswapped; and `tex_size` arrived -- if
        // that uniform never reaches the shader it stays 0, the clamp makes `r`
        // 0, `away` 0, and `smoothstep(-0.5, 0.5, 0.0)` paints *every* fragment
        // at exactly 50%: recognise it rather than hunt it as a blend bug.
        let middle = at(SIDE / 2, SIDE / 2);
        let wanted = [COLOUR[0], COLOUR[1], COLOUR[2], 255];
        if middle != wanted {
            return Err(anyhow!(
                "the {what} variant drew the middle of the texture as {middle:?}, not \
                 {wanted:?}. Each wrong answer names a different cause, so read the \
                 numbers: a flat [255, 255, 255, 255] -- or any solid colour that is \
                 not the picture -- means something writes `gl_FragColor` AFTER the \
                 mask does; half alpha means `tex_size` never reached the \
                 program, which makes `half_size` zero, `r` zero and `away` \
                 zero -- the smoothstep's midpoint -- at every fragment. That \
                 used to be the signature of a missing `corner_radius` too, and \
                 is not any more: since `fragment.rs` gained the interior term \
                 an unset radius draws the texture fully OPAQUE and uncut, so \
                 it is assertion 2 below that catches it, not this one. Note \
                 the uniforms are THIS file's, not the compositor's: nothing \
                 here runs `clip::Clipped::draw`, so a wrong uniform there is \
                 invisible to this case (case 11h draws through it); nothing at all \
                 means the picture did not reach the program; the right colour \
                 in the wrong order means a channel swap on the way in or out"
            ));
        }

        // 2. All four corners are gone.
        //
        // Four and not one, because `abs()` folding the coordinate into a single
        // quadrant is what draws all four from one expression -- a field written
        // for the top-left only passes at (0, 0).
        //
        // **It IS the check that `corner_radius` arrived, and it became that
        // when the shader gained its interior term.** It did not use to be:
        // with the old field an unset radius made `away` 0 at every point,
        // which is the smoothstep's midpoint, so the whole texture came back
        // at alpha 127 and the middle assertion above fired first -- dropping
        // either uniform reds with the identical message, measured rather than
        // reasoned. The exact field reports the real distance to the edge
        // instead, so `r == 0` now draws a plain opaque RECTANGLE: the middle
        // is right, and it is these four corners that are wrong.
        //
        // So read a failure here as either of two things -- a field written
        // for one quadrant rather than folded with `abs()`, or a
        // `corner_radius` that never arrived -- and the per-corner case below
        // tells them apart, since an unset uniform cuts nothing anywhere.
        for (x, y) in [(0, 0), (SIDE - 1, 0), (0, SIDE - 1), (SIDE - 1, SIDE - 1)] {
            let corner = at(x, y);
            if corner[3] != 0 {
                return Err(anyhow!(
                    "the {what} variant left the corner at ({x}, {y}) at alpha {} \
                     rather than cutting it. Reaching here means the middle of \
                     the texture was right, so the uniforms arrived and the \
                     field is being evaluated -- what is wrong is its SHAPE. A \
                     field written for one quadrant rather than folded with \
                     `abs()` is the case this catches: it cuts (0, 0) and \
                     leaves the other three",
                    corner[3]
                ));
            }
        }

        // 3. The counts: enough cut to be this radius, and a soft edge.
        //
        // From the shader's own field evaluated over a 64x64 at r=16: 184 fully
        // cut, 68 on the softened band, 3844 untouched. Banded rather than
        // matched, so this is not a second transcription of the geometry --
        // what it pins is the magnitude (r=8 would cut 40 and r=32 would cut
        // 812) and the *existence* of a band, which is the antialias claim.
        let mut cut = 0_usize;
        let mut soft = 0_usize;
        for pixel in out.chunks_exact(4) {
            match pixel[3] {
                0..=7 => cut += 1,
                248..=255 => {}
                _ => soft += 1,
            }
        }
        println!(
            "  rounded-corner shader, {what} variant: {cut} px cut, {soft} px on the \
             antialiased band, middle {middle:?}"
        );
        if !(120..=280).contains(&cut) {
            return Err(anyhow!(
                "the {what} variant cut {cut} pixels of a 64x64 at radius 16, where \
                 the field puts 184. A radius applied at the wrong scale lands here: \
                 8 would cut about 40 and 32 about 812"
            ));
        }
        if soft < 32 {
            return Err(anyhow!(
                "the {what} variant left only {soft} pixels between opaque and cut, \
                 where the one-texel `smoothstep` puts about 68. The corner is a hard \
                 step, which is what a mask without the smoothstep looks like"
            ));
        }
    }

    // 4. FOUR DISTINCT radii, which is the only draw in this tree that can
    //    see the `vec4` packing at all.
    //
    // Everything above sends one radius four times, and under that every
    // permutation of `corner_radius` draws the identical picture. So a
    // transposition between `Corners`' field order and the shader's component
    // order type-checks, compiles, links, and swaps a window's corners on
    // screen. This file's own tuple, and what a GPU does with it, nothing but
    // a real draw with four different values can tell.
    //
    // `style.rs` had this exact blindness and closed it the same way: four
    // distinct values instead of one repeated.
    {
        const RADII: (f32, f32, f32, f32) = (6.0, 12.0, 20.0, 28.0);
        let source = renderer
            .import_memory(
                &solid(SIDE, SIDE, COLOUR, 255),
                Fourcc::Argb8888,
                (SIDE, SIDE).into(),
                false,
            )
            .map_err(|err| anyhow!("import_memory for the per-corner draw: {err}"))?;
        let out = draw_through_program(renderer, &source, program, SIDE, RADII)?;
        // Indexed `(tl, tr, bl, br)`, the order the uniform is packed in.
        let mut cut = [0_usize; 4];
        for y in 0..SIDE {
            for x in 0..SIDE {
                if out[((y * SIDE + x) * 4 + 3) as usize] <= 7 {
                    let quadrant = usize::from(x >= SIDE / 2) + 2 * usize::from(y >= SIDE / 2);
                    cut[quadrant] += 1;
                }
            }
        }
        println!(
            "  rounded-corner shader, per-corner {RADII:?}: tl={} tr={} bl={} br={} px cut",
            cut[0], cut[1], cut[2], cut[3]
        );

        // From the shader's own field evaluated over a 64x64 at these radii:
        // 5, 23, 76, 154. Banded rather than matched, for the reason the
        // single-radius count above is banded -- a second transcription of the
        // geometry is not what this is for. The bands do not overlap, which is
        // the property that matters: every one of the 23 wrong permutations
        // puts at least one count outside its own band.
        for (corner, count, low, high) in [
            ("top-left (r=6)", cut[0], 2_usize, 12_usize),
            ("top-right (r=12)", cut[1], 13, 40),
            ("bottom-left (r=20)", cut[2], 52, 105),
            ("bottom-right (r=28)", cut[3], 115, 200),
        ] {
            if !(low..=high).contains(&count) {
                return Err(anyhow!(
                    "the {corner} corner cut {count} pixels, where the field puts \
                     it in {low}..={high}. The four counts this draw produced were \
                     {cut:?} as (tl, tr, bl, br), against about (5, 23, 76, 154): \
                     read them as a permutation first, because a `corner_radius` \
                     packed in any order but (tl, tr, bl, br) lands here and \
                     nothing else in the workspace can see it. `fragment.rs`'s \
                     `picked` lines, `clip::Clipped`'s tuple and this \
                     file's `Uniform::new` all have to agree"
                ));
            }
        }
        // Belt and braces over the bands, and cheap: strictly increasing is
        // what four increasing radii mean, and it stays true if someone
        // retunes the radii above without retuning the bands.
        if !(cut[0] < cut[1] && cut[1] < cut[2] && cut[2] < cut[3]) {
            return Err(anyhow!(
                "the cut areas {cut:?} as (tl, tr, bl, br) are not strictly \
                 increasing, where the radii {RADII:?} are -- so the components \
                 of `corner_radius` do not reach the quadrants they name"
            ));
        }
    }

    // 5. A radius of ZERO on two corners: the shape `panes/flush/` ships, and
    //    the case where "square" has to mean *opaque* and not merely uncut.
    //
    // Everything above sends a radius of at least 6 to every quadrant, and
    // every radius at or above half a pixel is past the smoothstep's far end
    // -- so the whole family draws the same picture whether the shader's
    // distance field carries its interior term or not. Drop that term and this
    // draw is the only one in the tree that changes: a zero radius makes the
    // interior report exactly 0, which is the smoothstep's MIDPOINT, and the
    // two square quadrants come back at alpha 127 across every pixel. A window
    // with a square top drawn at half transparency, with the top half of the
    // desktop showing through it.
    //
    // That is why the assertion is "nothing cut AND nothing partial" rather
    // than the cut count the other cases use. A 50% quadrant cuts nothing: it
    // would pass every count in this function and pass every unit test in the
    // workspace, because `Corners { top_left: 0.0, .. }` is a perfectly
    // ordinary value that the CPU side has no opinion about. The partial count
    // is what sees it.
    //
    // It is also the tighter half of the same claim `clip::cut_corners`
    // makes on the CPU -- a square corner gives up no pixel, which is a lie
    // unless the outermost row really is opaque -- and the measured failure at
    // r=0.3, alpha 228, is inside the partial band by twenty counts. So this
    // catches the near miss and not only the flagrant one.
    {
        const RADII: (f32, f32, f32, f32) = (0.0, 0.0, RADIUS, RADIUS);
        let source = renderer
            .import_memory(
                &solid(SIDE, SIDE, COLOUR, 255),
                Fourcc::Argb8888,
                (SIDE, SIDE).into(),
                false,
            )
            .map_err(|err| anyhow!("import_memory for the squared-corner draw: {err}"))?;
        let out = draw_through_program(renderer, &source, program, SIDE, RADII)?;
        // Indexed `(tl, tr, bl, br)`, as above.
        let mut cut = [0_usize; 4];
        let mut partial = [0_usize; 4];
        for y in 0..SIDE {
            for x in 0..SIDE {
                let quadrant = usize::from(x >= SIDE / 2) + 2 * usize::from(y >= SIDE / 2);
                match out[((y * SIDE + x) * 4 + 3) as usize] {
                    0..=7 => cut[quadrant] += 1,
                    248..=255 => {}
                    _ => partial[quadrant] += 1,
                }
            }
        }
        let corner_alpha = |x: i32, y: i32| out[((y * SIDE + x) * 4 + 3) as usize];
        println!(
            "  rounded-corner shader, squared top {RADII:?}: cut {cut:?}, partial \
             {partial:?} as (tl, tr, bl, br); the two square corner pixels are at \
             alpha {} and {}",
            corner_alpha(0, 0),
            corner_alpha(SIDE - 1, 0),
        );

        for (corner, quadrant) in [("top-left", 0_usize), ("top-right", 1)] {
            if cut[quadrant] != 0 || partial[quadrant] != 0 {
                return Err(anyhow!(
                    "the {corner} quadrant was given a radius of 0 and came back \
                     with {} pixels cut and {} pixels neither opaque nor cut, \
                     where a square corner has none of either. Its outermost \
                     pixel is at alpha {}. **127, or anything near it, across \
                     the whole quadrant is the interior term missing from \
                     `away` in `fragment.rs`** -- `length(max(p, 0.0)) - r` \
                     saturates at -r inside the shape, which is exactly 0 when \
                     r is 0, which is the smoothstep's midpoint. A handful of \
                     partial pixels along the outer rows instead is the \
                     boundary moving: a fragment centre sits half a pixel \
                     inside the edge and must report -0.5, the smoothstep's \
                     near end. Pixels CUT here is a different fault -- the \
                     radius reaching the wrong quadrant -- and case 4 above \
                     names it",
                    cut[quadrant],
                    partial[quadrant],
                    corner_alpha(if quadrant == 0 { 0 } else { SIDE - 1 }, 0),
                ));
            }
        }
        // And the other two really were cut, so the draw is not simply an
        // uncut rectangle passing the two assertions above by doing nothing.
        // The same band the single-radius case puts r=16 in, per corner:
        // 184 over four corners is 46 each.
        for (corner, quadrant) in [("bottom-left", 2_usize), ("bottom-right", 3)] {
            if !(25..=75).contains(&cut[quadrant]) {
                return Err(anyhow!(
                    "the {corner} quadrant was given a radius of {RADIUS} and cut \
                     {} pixels, where the field puts it near 46. The two square \
                     corners passed, so a wholly uncut draw -- a `corner_radius` \
                     that never arrived -- lands here rather than above",
                    cut[quadrant],
                ));
            }
        }
    }
    Ok(())
}

/// Draw one element into a fresh offscreen texture and read the pixels back.
///
/// The shape a capture had before the pool (`offscreen::draw` now draws through
/// `pool::frame_for`): bind, render, draw, copy back.
fn draw_and_read(
    renderer: &mut GlesRenderer,
    element: &TextureRenderElement<GlesTexture>,
    w: i32,
    h: i32,
    scale: f64,
) -> Result<Vec<u8>> {
    let mut into: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (w, h).into())
        .map_err(|err| anyhow!("offscreen buffer: {err}"))?;
    let size = (w, h).into();
    {
        let mut framebuffer = renderer
            .bind(&mut into)
            .map_err(|err| anyhow!("binding the offscreen buffer: {err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, size, Transform::Normal)
            .map_err(|err| anyhow!("starting the frame: {err}"))?;
        frame
            .clear(Color32F::TRANSPARENT, &[Rectangle::from_size(size)])
            .map_err(|err| anyhow!("clearing: {err}"))?;
        let whole = [Rectangle::from_size(size)];
        let src = element.src();
        let dst = element.geometry(Scale::from(scale));
        <TextureRenderElement<GlesTexture> as RenderElement<GlesRenderer>>::draw(
            element,
            &mut frame,
            src,
            dst,
            &whole,
            &[],
        )
        .map_err(|err| anyhow!("drawing the element: {err}"))?;
        let _ = frame.finish().map_err(|err| anyhow!("finishing: {err}"))?;
    }
    let framebuffer = renderer
        .bind(&mut into)
        .map_err(|err| anyhow!("re-binding to read back: {err}"))?;
    let mapping = renderer
        .copy_framebuffer(
            &framebuffer,
            Rectangle::from_size((w, h).into()),
            Fourcc::Argb8888,
        )
        .map_err(|err| anyhow!("copying the framebuffer: {err}"))?;
    drop(framebuffer);
    let pixels = renderer
        .map_texture(&mapping)
        .map_err(|err| anyhow!("mapping: {err}"))?
        .to_vec();
    Ok(pixels)
}

/// The bounding box of everything drawn in a `w`x`h` ARGB8888 readback, as
/// `(min_x, min_y, max_x, max_y)`, or nothing if the buffer is empty.
///
/// Only meaningful against a buffer [`wipe`] cleared to transparent first: what
/// counts as drawn is any pixel with a byte in it, which includes the faintest
/// antialiased edge. That is deliberate — the question being asked is *how far
/// the drawing reaches*, and a threshold would answer a slightly different one
/// and would have to be defended against every future change to the stroke.
///
/// The one step up from the `nonzero` count next door, and the reason it is
/// worth taking for exactly one scene is in the pointer's case below: a count
/// cannot tell a pointer drawn at the size it was given from the same pointer
/// drawn at 24 in a bigger buffer, because both are the same number of bytes.
fn drawn_extent(raw: &[u8], w: i32, h: i32) -> Option<(i32, i32, i32, i32)> {
    let width = usize::try_from(w).ok()?;
    let height = usize::try_from(h).ok()?;
    let row = width.checked_mul(4)?;
    if row == 0 {
        return None;
    }
    let (mut min_x, mut min_y) = (usize::MAX, usize::MAX);
    let (mut max_x, mut max_y) = (0usize, 0usize);
    let mut anything = false;
    for (y, line) in raw.chunks_exact(row).take(height).enumerate() {
        for (x, pixel) in line.chunks_exact(4).enumerate() {
            if pixel.iter().all(|byte| *byte == 0) {
                continue;
            }
            anything = true;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if !anything {
        return None;
    }
    Some((
        i32::try_from(min_x).ok()?,
        i32::try_from(min_y).ok()?,
        i32::try_from(max_x).ok()?,
        i32::try_from(max_y).ok()?,
    ))
}

/// Read a dmabuf straight back, with no element and no draw in between.
///
/// Import it as a texture, bind that as a framebuffer, copy it out. What it
/// answers is "is there anything in this buffer", which is the whole question
/// for a scene whose picture this harness has no reference for.
fn read_dmabuf(
    renderer: &mut GlesRenderer,
    buffer: &smithay::backend::allocator::dmabuf::Dmabuf,
    w: i32,
    h: i32,
) -> Result<Vec<u8>> {
    let mut texture = renderer
        .import_dmabuf(buffer, None)
        .map_err(|err| anyhow!("import_dmabuf for a readback: {err}"))?;
    let framebuffer = renderer
        .bind(&mut texture)
        .map_err(|err| anyhow!("binding a buffer to read it back: {err}"))?;
    let mapping = renderer
        .copy_framebuffer(
            &framebuffer,
            Rectangle::from_size((w, h).into()),
            Fourcc::Argb8888,
        )
        .map_err(|err| anyhow!("copying a buffer to read it back: {err}"))?;
    drop(framebuffer);
    Ok(renderer
        .map_texture(&mapping)
        .map_err(|err| anyhow!("mapping: {err}"))?
        .to_vec())
}

fn element_for(
    renderer: &GlesRenderer,
    texture: GlesTexture,
    pixels: (i32, i32),
    logical: (i32, i32),
    scale: f64,
) -> TextureRenderElement<GlesTexture> {
    // Exactly `ShellSurface::on_gpu`'s parameters, at area.loc = (0, 0).
    let source = Rectangle::from_size((f64::from(pixels.0), f64::from(pixels.1)).into());
    TextureRenderElement::from_static_texture(
        Id::new(),
        renderer.context_id(),
        (0.0 * scale, 0.0 * scale),
        texture,
        1,
        Transform::Normal,
        Some(1.0),
        Some(source),
        Some(logical.into()),
        None,
        Kind::Unspecified,
    )
}

/// The counter `quadrants.qml` carries, as the object tree currently holds it.
fn frames_of(scene: *mut c_void) -> i32 {
    unsafe { solium_qml_scene_get_int(scene, c"frames".as_ptr()) }
}

/// A compositor frame's worth of time, near enough. The exact figure does not
/// matter; that the clock moves by a fixed amount each time does.
const FRAME_MS: i64 = 16;

/// Advance the compositor's clock, which is the only thing that moves a QML
/// animation in this process.
///
/// `render::prepare` calls this once per frame for the whole process. Nothing
/// in this harness did until the animation assertion in the resize case needed
/// one: an animation that is never advanced never changes, so "did it move
/// across the rebind" asked of an unticked scene is a question about a clock
/// that never ran, and would have answered "no" for the wrong reason.
fn tick(clock: &mut i64, by: i64) {
    *clock += by;
    unsafe { solium_qml_tick(*clock) };
}

/// Where `quadrants.qml`'s running animation has got to.
///
/// Read out of the object tree, like `frames`, and for a stronger reason: a
/// rebuilt tree does not merely forget a number, it starts a *new* animation
/// from its declared `from:`. So a tree that was replaced reads back near zero
/// however long the clock has been running.
fn spin_of(scene: *mut c_void) -> i32 {
    unsafe { solium_qml_scene_get_int(scene, c"spin".as_ptr()) }
}

/// Whether the host says an animation is running inside this scene.
///
/// The compositor's whole animation loop now hangs on this one answer -- a
/// decoration is drawn again only while `dirty || animating` -- and it is a
/// claim about *Qt*, not about anything in this repository: that a
/// `QQuickAbstractAnimation` driven by a `Behavior` or by `NumberAnimation on`
/// sets its own `running` property, and clears it when it is done. Nothing in
/// `cargo test` can ask, because asking needs a live Qt.
///
/// Checked both ways in this run and that is the whole of its negative control,
/// so it needs no edited copy of anything: `quadrants.qml` holds an animation
/// with `loops: Animation.Infinite` and must read 1 for the length of the run,
/// while `cursor.qml` and `panes/top/Frame.qml` are built and rendered and must
/// read 0 -- the pane layer is written to, but only on properties carrying no
/// `Behavior`. See the `dress` block. A stub answering "yes" fails on the
/// second, one answering "no" fails on the first, and an answer read off the
/// process rather than the scene -- `QAnimationDriver::isRunning()`, which is
/// the obvious wrong answer -- fails on the second too, because by then
/// `quadrants.qml` has been animating for the whole run.
fn animating(scene: *mut c_void) -> bool {
    unsafe { solium_qml_scene_animating(scene.cast_const(), 0) != 0 }
}

/// Does an animation started from a settled desktop actually *run*, or does it
/// land on its final value in one step?
///
/// The question the compositor's animation clock decides, and the one thing
/// `solium_qml_scene_animating` cannot answer: a scene can say "yes, animating"
/// on every tick of an animation that is being advanced 650ms at a time and has
/// therefore already finished. On the hardware that is a titlebar that
/// sometimes slides out and sometimes is simply *there*, at its final position,
/// with no animation at all.
///
/// Qt's contract for `QAnimationDriver::elapsed()` is "the number of
/// milliseconds since the animations was started" -- its own driver returns
/// `d->running ? d->timer.elapsed() : 0`, restarted inside `start()`. It relies
/// on that: when the driver starts, `QUnifiedTimer::startAnimationDriver` takes
/// `driverStartTime` from Qt's own clock and adds `elapsed()` to it from then
/// on (qtbase v6.11.2, `src/corelib/animation/qabstractanimation.cpp:242-266`),
/// so the first delta a brand new animation is given is whatever `elapsed()`
/// reads right then. A driver reporting the compositor's uptime hands it the
/// whole uptime, and any animation shorter than the session is over before its
/// first drawn frame.
///
/// Which is why this has to run **first**, before any other scene exists. The
/// driver starts only on the edge from nothing on the clock to something --
/// host.cpp keeps a pause registered so that it stops at all -- and
/// `quadrants.qml`'s `Animation.Infinite` keeps it running from the moment it
/// is built until the process exits. On any later line the driver never
/// starts, the deltas are all 16ms, and this case would pass with the defect
/// present. The precondition, a stopped driver, is asserted through
/// `wirecheck_anything_animating` rather than left to this comment.
///
/// The assertion is that the value passes *through the middle*. Not that it
/// reaches its end -- it does that either way, instantly, which is the bug --
/// and not an exact trajectory, which would be a test of Qt's easing curve.
/// `appear.qml` slides 34 units over 260ms on a linear curve, so with a 16ms
/// frame roughly sixteen readings must land strictly between the two ends; one
/// is enough to prove it interpolated.
///
/// The scene is kept alive and handed back rather than freed. Freeing it here
/// would reach C-1's defect in C-1's own ordering, before C-1's census is
/// taken, which is the same reason the scene case below keeps its two.
fn appear_animation(
    gbm: &GbmDevice<DrmDeviceFd>,
    renderer: &GlesRenderer,
    clock: &mut i64,
) -> Result<(*mut c_void, target::Target)> {
    println!("\n=== an appear animation, on a desktop where nothing else is moving ===");
    const SIZE: i32 = 64;
    let buffer = target::allocate(gbm, SIZE, SIZE).context("the appear scene's buffer")?;
    let (fd, stride, modifier, fourcc) = buffer.as_ffi().context("as_ffi")?;
    let path = CString::new(
        repo()
            .join("dev/wirecheck/appear.qml")
            .as_os_str()
            .as_encoded_bytes(),
    )?;
    let scene = unsafe {
        solium_qml_scene_new_gpu(
            path.as_ptr(),
            SIZE,
            SIZE,
            fd,
            stride,
            modifier,
            fourcc,
            std::ptr::null(),
        )
    };
    restore(renderer)?;
    if scene.is_null() {
        return Err(anyhow!(
            "a GPU host could not build dev/wirecheck/appear.qml"
        ));
    }

    // A window that has been sitting there. Forty frames of the compositor
    // drawing and ticking, which is also what puts the clock past this
    // animation's own duration -- the defect is invisible below it, and a
    // harness whose clock starts at zero is a harness that cannot see it. Real
    // uptime when somebody hovers a window is minutes, not milliseconds.
    let travel = unsafe { solium_qml_scene_get_int(scene, c"travel".as_ptr()) };
    for _ in 0..40 {
        tick(clock, FRAME_MS);
    }
    let settled = unsafe { solium_qml_scene_get_int(scene, c"slid".as_ptr()) };
    println!(
        "  settled after 40 frames: slid = {settled} of -{travel}..0, clock = {clock}ms, \
         scene animating = {}",
        animating(scene)
    );
    if settled != -travel {
        return Err(anyhow!(
            "the appear scene did not settle at its starting value: slid reads {settled}, \
             want -{travel}. This case measures an animation from rest and there is no rest"
        ));
    }
    // Both preconditions. The scene's own, and the process's -- which is the one
    // that decides whether this case is testing anything at all.
    if animating(scene) || unsafe { wirecheck_anything_animating() } != 0 {
        return Err(anyhow!(
            "something in this process is already animating before the appear case writes \
             anything. Qt takes the driver's clock into its own only when the driver starts, \
             so with it already running this case cannot fail however broken the clock is. \
             A scene built ahead of this one is the way that happens"
        ));
    }

    // `Decoration::tell`: the property write that starts the `Behavior`.
    unsafe { solium_qml_scene_set_bool(scene, c"pointerInside".as_ptr(), 1) };
    // Read where `Drawn::drawing` reads it, before the draw -- and on the write
    // frame, which is the frame the shipped code already gets right. Recorded
    // rather than asserted on its own: it was `true` here both before and after
    // the fix, so it separates nothing, and printing it is what stops the next
    // reader assuming this case is about that.
    println!(
        "  the frame that writes pointerInside: scene animating = {}, slid = {}",
        animating(scene),
        unsafe { solium_qml_scene_get_int(scene, c"slid".as_ptr()) }
    );

    // Twenty frames is 320ms, comfortably past the 260ms the animation lasts.
    let mut readings = Vec::new();
    for _ in 0..20 {
        tick(clock, FRAME_MS);
        readings.push(unsafe { solium_qml_scene_get_int(scene, c"slid".as_ptr()) });
    }
    println!("  slid, frame by frame: {readings:?}");
    let midway = readings
        .iter()
        .filter(|slid| **slid > -travel && **slid < 0)
        .count();
    println!("  readings strictly between -{travel} and 0: {midway}");
    if midway == 0 {
        return Err(anyhow!(
            "the appear animation never took a step: `slid` went {:?}, from -{travel} to 0 \
             with nothing in between, over {} frames of a {}ms animation. The animation was \
             advanced past its own end in a single tick, so the bar does not slide out -- it \
             is simply there. `solium_qml_scene_animating` cannot see this: it says `true` \
             throughout, which is why the compositor draws exactly the frames it should and \
             every one of them shows the finished value",
            readings,
            readings.len(),
            260,
        ));
    }
    if readings.last() != Some(&0) {
        return Err(anyhow!(
            "the appear animation did not finish: `slid` went {readings:?} and ends at {:?} \
             rather than 0, so the clock is now advancing too slowly rather than too fast",
            readings.last()
        ));
    }
    Ok((scene, buffer))
}

/// **A `Timer` on a GPU host fires between frames**, the way `qml::wake`
/// serves one: Qt's own deadline from `solium_qml_next_due_ms`, then
/// `solium_qml_drain` on the compositor's clock, with no `solium_qml_tick` and
/// no render in between.
///
/// Three things are asserted. The Timer fires. The drain reports the scene it
/// changed, so the compositor would draw it. And the compositor's EGL context
/// is still current after every drain: the drain runs from the event loop with
/// the compositor holding the thread, and a drain that took it would leave the
/// next frame's GL going nowhere.
///
/// After the appear case, which needs a process with the driver stopped, and
/// before `quadrants.qml`, whose endless animation puts every Timer on the
/// animation driver for the rest of the run: `timer_beside_an_animation` runs
/// this scene again there. The Timer is stopped again before returning, and
/// the scene is kept for the same reason the appear case keeps its own.
fn timer_between_frames(
    gbm: &GbmDevice<DrmDeviceFd>,
    renderer: &mut GlesRenderer,
    clock: &mut i64,
) -> Result<(*mut c_void, target::Target)> {
    println!("\n=== a Timer on a GPU host, between frames ===");
    const SIZE: i32 = 16;
    let buffer = target::allocate(gbm, SIZE, SIZE).context("the timer scene's buffer")?;
    let (fd, stride, modifier, fourcc) = buffer.as_ffi().context("as_ffi")?;
    let path = CString::new(
        repo()
            .join("dev/wirecheck/timer.qml")
            .as_os_str()
            .as_encoded_bytes(),
    )?;
    let scene = unsafe {
        solium_qml_scene_new_gpu(
            path.as_ptr(),
            SIZE,
            SIZE,
            fd,
            stride,
            modifier,
            fourcc,
            std::ptr::null(),
        )
    };
    restore(renderer)?;
    if scene.is_null() {
        return Err(anyhow!(
            "a GPU host could not build dev/wirecheck/timer.qml"
        ));
    }
    // Drawn once, so the scene is clean and a change is a change.
    let mut fence: c_int = -1;
    if unsafe { solium_qml_scene_render_gpu(scene, &raw mut fence) } != 1 {
        return Err(anyhow!("the timer scene's first render failed"));
    }
    restore(renderer)?;
    if fence >= 0 {
        wait_for(renderer, unsafe { OwnedFd::from_raw_fd(fence) })?;
    }

    let window = std::time::Duration::from_millis(600);
    let started = std::time::Instant::now();
    let from = *clock;
    let (mut drains, mut changed) = (0_u32, 0_u32);
    loop {
        let left = window.saturating_sub(started.elapsed());
        if left.is_zero() {
            break;
        }
        let due = unsafe { solium_qml_next_due_ms() };
        let wait = u64::try_from(due)
            .map(std::time::Duration::from_millis)
            .map_or(left, |due| due.min(left));
        std::thread::sleep(wait);
        *clock = from + i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        if unsafe { solium_qml_drain(*clock, 1) } != 0 {
            changed += 1;
        }
        drains += 1;
        if !renderer.egl_context().is_current() {
            return Err(anyhow!(
                "solium_qml_drain took the compositor's EGL context off the thread: the next \
                 frame's GL would go to no context at all, which on EGL is not an error"
            ));
        }
    }
    let fired = unsafe { solium_qml_scene_get_int(scene, c"fired".as_ptr()) };
    println!(
        "  {drains} drains in {}ms, {changed} of them found the scene clean and changed it \
         (nothing redraws it here); the 50ms Timer fired {fired} times; our context \
         current after every one",
        window.as_millis()
    );
    if fired < 6 {
        return Err(anyhow!(
            "a 50ms Timer fired {fired} times in {}ms with no frame drawn",
            window.as_millis()
        ));
    }
    if changed == 0 {
        return Err(anyhow!(
            "the Timer recoloured the scene {fired} times and no drain said so, so the \
             compositor would never draw it"
        ));
    }

    unsafe { solium_qml_scene_set_bool(scene, c"ticking".as_ptr(), 0) };
    unsafe { solium_qml_drain(*clock, 1) };
    restore(renderer)?;
    Ok((scene, buffer))
}

/// **A `Timer` beside an animation no frame draws, on a GPU host**, served the
/// way `qml::wake` serves it: while any animation runs, every Timer is on the
/// animation driver, so between frames the wake advances the compositor's
/// clock a frame at a time with `solium_qml_drain`, and nothing renders.
///
/// Run with `quadrants.qml`'s endless animation alive, which is asserted
/// rather than assumed, on `timer_between_frames`' scene started again. The
/// Timer must fire, and the compositor's EGL context must still be current
/// after every drain: advancing animations is property writes and nothing
/// else, and a drain that reached GL would leave the next frame's going
/// nowhere. Stopped again before returning, for the cases after it.
fn timer_beside_an_animation(
    renderer: &mut GlesRenderer,
    scene: *mut c_void,
    clock: &mut i64,
) -> Result<()> {
    println!("\n=== a Timer beside an animation no frame draws, on a GPU host ===");
    unsafe { solium_qml_scene_set_bool(scene, c"ticking".as_ptr(), 1) };
    let before = unsafe { solium_qml_scene_get_int(scene, c"fired".as_ptr()) };
    let window = std::time::Duration::from_millis(600);
    let started = std::time::Instant::now();
    let from = *clock;
    let mut drains = 0_u32;
    while started.elapsed() < window {
        std::thread::sleep(std::time::Duration::from_millis(16));
        *clock = from + i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        unsafe { solium_qml_drain(*clock, 1) };
        drains += 1;
        if !renderer.egl_context().is_current() {
            return Err(anyhow!(
                "advancing the animation clock between frames took the compositor's EGL context \
                 off the thread"
            ));
        }
        if unsafe { solium_qml_animating() } == 0 {
            return Err(anyhow!(
                "nothing is animating, so this proves nothing: quadrants.qml's endless \
                 animation is meant to be running"
            ));
        }
    }
    let fired = unsafe { solium_qml_scene_get_int(scene, c"fired".as_ptr()) } - before;
    println!(
        "  {drains} drains in {}ms, the clock advanced by each; the 50ms Timer fired {fired} \
         times; our context current after every one",
        window.as_millis()
    );
    unsafe { solium_qml_scene_set_bool(scene, c"ticking".as_ptr(), 0) };
    unsafe { solium_qml_drain(*clock, 1) };
    restore(renderer)?;
    if fired < 6 {
        return Err(anyhow!(
            "a 50ms Timer beside a running animation fired {fired} times in {}ms with no frame \
             drawn",
            window.as_millis()
        ));
    }
    Ok(())
}

/// Advance that counter by one, and hand back what it now reads.
///
/// Deliberately round-trips through the QML item rather than counting here: the
/// count is *stored in the object tree and nowhere else*, so a tree that was
/// rebuilt hands back the property's declared default and the count restarts at
/// zero. Counting on this side would survive a rebuild and measure nothing,
/// which is the failure mode this whole harness keeps finding in itself.
fn bump(scene: *mut c_void) -> i32 {
    let next = frames_of(scene) + 1;
    unsafe { solium_qml_scene_set_int(scene, c"frames".as_ptr(), next) };
    next
}

/// Make a scene dirty without changing what it lays out to.
///
/// A scale change and back leaves the same geometry and the same picture, so
/// what follows is a render of an unchanged scene rather than of a different
/// one. `solium_qml_scene_render_gpu` returns SOLIUM_QML_UNCHANGED otherwise
/// and never touches the buffer.
fn poke(scene: *mut c_void, pixels: i32, scale: f64) {
    unsafe { solium_qml_scene_resize(scene, pixels, pixels, scale * 2.0) };
    unsafe { solium_qml_scene_resize(scene, pixels, pixels, scale) };
}

/// A scene drawn into a buffer larger than itself lands one to one, at its
/// scale, in the buffer's top-left corner, and the compositor's element over
/// that corner draws it as it draws a buffer exactly its size (2026-10-16,
/// `qml::buffers`).
///
/// The question the buffers of `qml::buffers` hang off, asked of Qt rather
/// than of its documentation: drawing into a texture larger than the scene,
/// does Qt Quick map the scene's logical coordinates onto the first
/// `width`x`height` pixels, top row first after `mirror_for_the_compositor`,
/// or does it stretch the scene, shrink it, or put it at the bottom?
/// `place_in_buffer` in `host.cpp` declares the render target at
/// `target_size`: as much of the buffer as is whole logical pixels, so Qt does
/// not make a new target, a depth-stencil buffer and a framebuffer object at
/// every size a frame is drawn at (#428). On 2026-10-16 it gave the target
/// the whole buffer, and this case failed it at scale 2 on this odd-sized
/// buffer: Qt rounds the target's size over the ratio to whole logical pixels
/// for its projection, so the 192x160 scene lost its last column and row (894
/// bytes); `target_size` rounds the target down to whole logical pixels for
/// that reason.
///
/// Three sizes in one buffer, as a window frame being dragged is drawn: the
/// scene rebound from a buffer its own size onto one larger by an odd amount
/// on each side, then drawn at a larger size and a smaller one within it
/// (`solium_qml_scene_resize`, no new buffer), the last two not square so a
/// transposition shows. Each time the dmabuf is read back whole, and its
/// corner must be `quadrants.qml`'s picture at that size byte for byte (the
/// reading the pointer's route already holds to `expected_argb`, case 6),
/// the same picture must *not* be at the buffer's bottom-left (so the check
/// can tell top from bottom), and no byte outside the corner may be drawn:
/// Qt clears what its target covers there, and nothing else.
/// Then the compositor's own element over the corner (`Gpu::element`'s
/// source rectangle, from the texture's origin) must draw exactly what the
/// same picture uploaded with `import_memory` and drawn the same way does.
/// Run at `WIRECHECK_SCALE=1.25` and `2` as well after touching it.
fn in_a_larger_buffer(
    gbm: &GbmDevice<DrmDeviceFd>,
    renderer: &mut GlesRenderer,
    qml: &CString,
    logical: i32,
    scale: f64,
) -> Result<()> {
    println!("\n=== a scene in a buffer larger than itself ===");
    #[allow(clippy::cast_possible_truncation)]
    let px = |logical: i32| ((f64::from(logical) * scale).round() as i32).max(1);
    let first = (px(logical), px(logical));
    let own = target::allocate(gbm, first.0, first.1).context("the scene's own buffer")?;
    let (fd, stride, modifier, fourcc) = own.as_ffi().context("as_ffi")?;
    let scene = unsafe {
        solium_qml_scene_new_gpu(
            qml.as_ptr(),
            first.0,
            first.1,
            fd,
            stride,
            modifier,
            fourcc,
            std::ptr::null(),
        )
    };
    if scene.is_null() {
        return Err(anyhow!("the larger-buffer case's scene would not build"));
    }
    restore(renderer)?;
    // Odd amounts larger than any size drawn below, so nothing lines up by
    // accident with the scene's own edges.
    let room = (px(logical * 2) + 37, px(logical * 2) + 53);
    let large = target::allocate(gbm, room.0, room.1).context("the larger buffer")?;
    // Wiped, so what is outside the corner before the first frame is known.
    wipe(renderer, &large.dmabuf, room.0, room.1)?;
    let (lfd, lstride, lmodifier, lfourcc) = large.as_ffi().context("as_ffi")?;
    let ok = unsafe {
        solium_qml_scene_rebind(
            scene, lfd, lstride, lmodifier, lfourcc, room.0, room.1, first.0, first.1, scale,
        )
    };
    restore(renderer)?;
    if !ok {
        return Err(anyhow!(
            "solium_qml_scene_rebind refused a {}x{} scene on a {}x{} buffer",
            first.0,
            first.1,
            room.0,
            room.1
        ));
    }
    // Logical sizes whose pixels are whole at every scale the harness runs
    // (1, 1.25, 2) for the default 64: the element below is then one to one,
    // as `Gpu::element` is on a monitor whose scale makes it so.
    let sizes = [
        (logical, logical),
        (logical * 3 / 2, logical * 5 / 4),
        (logical / 2, logical * 3 / 4),
    ];
    // Every element drawn, held to the end: dropping one queues its texture
    // for smithay to delete, and a delete between the two censuses below
    // would read as the free's.
    let mut held = Vec::new();
    for (index, (lw, lh)) in sizes.into_iter().enumerate() {
        let (w, h) = (px(lw), px(lh));
        if index > 0 {
            // Within the buffer: no new one.
            unsafe { solium_qml_scene_resize(scene, w, h, scale) };
        }
        let before = read_dmabuf(renderer, &large.dmabuf, room.0, room.1)?;
        let mut fence: c_int = -1;
        let rendered = unsafe { solium_qml_scene_render_gpu(scene, &raw mut fence) };
        restore(renderer)?;
        if rendered != 1 {
            return Err(anyhow!(
                "a {w}x{h} scene on a {}x{} buffer: render_gpu returned {rendered}",
                room.0,
                room.1
            ));
        }
        if fence >= 0 {
            wait_for(renderer, unsafe { OwnedFd::from_raw_fd(fence) })?;
        }

        let raw = read_dmabuf(renderer, &large.dmabuf, room.0, room.1)?;
        let row = usize::try_from(room.0)? * 4;
        let width = usize::try_from(w)? * 4;
        let height = usize::try_from(h)?;
        let corner = |top: usize| -> Vec<u8> {
            (top..top + height)
                .flat_map(|y| raw[y * row..y * row + width].iter().copied())
                .collect()
        };
        let want = expected_argb(w, h);
        let (bad, first_bad) = differing(&corner(0), &want);
        let bottom = usize::try_from(room.1)? - height;
        let (mirrored, _) = differing(&corner(bottom), &want);
        // What Qt did outside the corner: cleared what its target covers
        // there, since the target is as much of the buffer as Qt draws one to
        // one (`target_size` in host.cpp), and drew nothing. A byte there
        // that changed to anything but transparent is a scene drawn past its
        // corner, or a corner in the wrong place.
        let mut outside = 0;
        let mut cleared = 0;
        for (y, (line, was)) in raw
            .chunks_exact(row)
            .zip(before.chunks_exact(row))
            .enumerate()
        {
            for (x, (byte, old)) in line.iter().zip(was.iter()).enumerate() {
                if (y >= height || x >= width) && byte != old {
                    if *byte == 0 {
                        cleared += 1;
                    } else {
                        outside += 1;
                    }
                }
            }
        }
        println!(
            "  {lw}x{lh} logical, {w}x{h} px in a {}x{} buffer: the top-left corner \
             differs from the picture in {bad} of {} bytes, the bottom-left in {mirrored}; \
             outside the corner {outside} bytes drawn, {cleared} cleared",
            room.0,
            room.1,
            want.len()
        );
        if bad != 0 {
            return Err(anyhow!(
                "a {w}x{h} scene drawn into a {}x{} buffer is not its picture in the buffer's \
                 top-left corner: {bad} of {} bytes differ, the first at byte {first_bad:?}. \
                 Qt does not draw a scene one to one into the corner of a larger render \
                 target, which `qml::buffers` depends on",
                room.0,
                room.1,
                want.len()
            ));
        }
        if mirrored == 0 {
            return Err(anyhow!(
                "the picture is at the buffer's bottom-left as well as its top-left, so this \
                 case cannot tell top from bottom"
            ));
        }
        if outside != 0 {
            return Err(anyhow!(
                "{outside} bytes outside the {w}x{h} corner of a {}x{} buffer were drawn in a \
                 frame drawn into the corner",
                room.0,
                room.1
            ));
        }

        // The compositor's element over the corner, against the same picture
        // uploaded and drawn the same way.
        let reference_texture = renderer
            .import_memory(&want, Fourcc::Argb8888, (w, h).into(), false)
            .map_err(|err| anyhow!("the corner's reference: {err}"))?;
        let reference_element = element_for(renderer, reference_texture, (w, h), (lw, lh), scale);
        let reference = draw_and_read(renderer, &reference_element, w, h, scale)?;
        let texture = renderer
            .import_dmabuf(&large.dmabuf, None)
            .map_err(|err| anyhow!("import_dmabuf on the larger buffer: {err}"))?;
        let element = element_for(renderer, texture, (w, h), (lw, lh), scale);
        let got = draw_and_read(renderer, &element, w, h, scale)?;
        held.push(reference_element);
        held.push(element);
        let (drawn_bad, _) = differing(&reference, &got);
        println!(
            "    drawn through an element over the corner: {drawn_bad} of {} bytes differ \
             from the picture uploaded",
            reference.len()
        );
        if drawn_bad != 0 {
            return Err(anyhow!(
                "the compositor's element over the {w}x{h} corner of a {}x{} buffer draws \
                 something else than the picture: {drawn_bad} of {} bytes differ",
                room.0,
                room.1,
                reference.len()
            ));
        }
    }
    // Freed with the compositor's context current and censused either side,
    // as the resize case frees its scene, so C-1 below starts from an
    // undamaged baseline.
    restore(renderer)?;
    let live_before_free = gl_names(renderer, 64)?;
    unsafe { solium_qml_scene_free(scene) };
    restore(renderer)?;
    let live_after_free = gl_names(renderer, 64)?;
    let lost: Vec<_> = live_before_free
        .iter()
        .filter(|it| !live_after_free.contains(it))
        .collect();
    if !lost.is_empty() {
        return Err(anyhow!(
            "freeing the larger-buffer case's scene destroyed {} of the compositor's GL \
             objects: {lost:?}",
            lost.len()
        ));
    }
    drop(held);
    Ok(())
}

/// What a window frame costs Qt per frame of a drag that widens it a pixel
/// a frame, with a buffer exactly its size (a new one every frame, the rule
/// before `qml.buffers`) and with the compositor's buffer policy: printed,
/// not judged. Opt-in, `WIRECHECK_TIME_RESIZE=1`, because it is a measurement
/// rather than a check. The shipped glass bar (`panes/glass/Frame.qml`) at
/// 1150x850 to 1449x850, dressed as `Decoration::tell` dresses it; a frame is
/// what `Gpu::refresh` spends on a miss: the rebind or resize, the render,
/// the context put back, Qt's fence waited on and the buffer imported.
fn resize_cost(
    gbm: &GbmDevice<DrmDeviceFd>,
    renderer: &mut GlesRenderer,
    scale: f64,
) -> Result<()> {
    println!("\n=== what a window frame costs per frame of a drag (WIRECHECK_TIME_RESIZE) ===");
    // `WIRECHECK_FRAME=<path>` times another frame: a configuration's own
    // layer, as `rounded-violet`'s were timed for #428.
    let frame = std::env::var_os("WIRECHECK_FRAME").map_or_else(
        || repo().join("crates/solium/qml/panes/glass/Frame.qml"),
        std::path::PathBuf::from,
    );
    println!("  {}", frame.display());
    let path = CString::new(frame.as_os_str().as_encoded_bytes())?;
    // The third is the floor: the size held and the scene changed (a new
    // title each frame), what a frame redrawn at the size it has costs.
    for (name, policy, grows) in [
        (
            "a buffer its own size",
            buffers::Buffers::new(0, buffers::SHRINK),
            1,
        ),
        ("qml.buffers' default", Some(buffers::Buffers::default()), 1),
        (
            "the same size, a new title each frame",
            Some(buffers::Buffers::default()),
            0,
        ),
    ] {
        let policy = policy.ok_or_else(|| anyhow!("a policy out of its bounds"))?;
        let (w0, h) = (1150, 850);
        let mut target = target::allocate(gbm, w0, h).context("the frame's first buffer")?;
        let (fd, stride, modifier, fourcc) = target.as_ffi().context("as_ffi")?;
        let scene = unsafe {
            solium_qml_scene_new_gpu(
                path.as_ptr(),
                w0,
                h,
                fd,
                stride,
                modifier,
                fourcc,
                std::ptr::null(),
            )
        };
        restore(renderer)?;
        if scene.is_null() {
            return Err(anyhow!("{} would not build", frame.display()));
        }
        unsafe {
            solium_qml_scene_resize(scene, w0, h, scale);
            solium_qml_scene_set_int(scene, c"insetBottom".as_ptr(), 32);
            solium_qml_scene_set_string(scene, c"title".as_ptr(), c"wirecheck".as_ptr());
        }
        let mut drawn: Option<(i32, i32)> = None;
        let mut spent = Vec::new();
        let mut rebinds = 0;
        for step in 0..300 {
            let size = (w0 + step * grows, h);
            if grows == 0 {
                let title = CString::new(format!("wirecheck {step}"))?;
                unsafe { solium_qml_scene_set_string(scene, c"title".as_ptr(), title.as_ptr()) };
            }
            let started = std::time::Instant::now();
            let room = (target.width, target.height);
            match buffers::plan(policy, Some(room), size, drawn == Some(size), false) {
                buffers::Plan::Rebind(next) => {
                    rebinds += 1;
                    let fresh = target::allocate(gbm, next.0, next.1).context("a buffer")?;
                    let (fd, stride, modifier, fourcc) = fresh.as_ffi().context("as_ffi")?;
                    let ok = unsafe {
                        solium_qml_scene_rebind(
                            scene, fd, stride, modifier, fourcc, next.0, next.1, size.0, size.1,
                            scale,
                        )
                    };
                    if !ok {
                        return Err(anyhow!("a rebind onto {next:?} was refused"));
                    }
                    target = fresh;
                }
                buffers::Plan::InPlace => unsafe {
                    solium_qml_scene_resize(scene, size.0, size.1, scale);
                },
            }
            let mut fence: c_int = -1;
            let rendered = unsafe { solium_qml_scene_render_gpu(scene, &raw mut fence) };
            restore(renderer)?;
            if rendered == 2 && grows == 0 {
                println!("  {name}: nothing in this scene shows a title");
                break;
            }
            if rendered != 1 {
                return Err(anyhow!("render_gpu returned {rendered} at {size:?}"));
            }
            if fence >= 0 {
                wait_for(renderer, unsafe { OwnedFd::from_raw_fd(fence) })?;
            }
            let _texture = renderer
                .import_dmabuf(&target.dmabuf, None)
                .map_err(|err| anyhow!("import_dmabuf: {err}"))?;
            spent.push(started.elapsed().as_micros());
            drawn = Some(size);
        }
        if spent.is_empty() {
            restore(renderer)?;
            unsafe { solium_qml_scene_free(scene) };
            restore(renderer)?;
            continue;
        }
        spent.sort_unstable();
        let at = |q: f64| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let i = ((spent.len() as f64) * q) as usize;
            spent[i.min(spent.len() - 1)]
        };
        println!(
            "  {name}: 300 frames, {rebinds} new buffers, a frame p50 {} us p95 {} us max {} us",
            at(0.5),
            at(0.95),
            spent[spent.len() - 1]
        );
        restore(renderer)?;
        unsafe { solium_qml_scene_free(scene) };
        restore(renderer)?;
    }
    Ok(())
}

/// What a pane's capture costs per frame of a drag that widens it a pixel a
/// frame, against the same capture redrawn at the size it has: the pool's
/// target taken at the new size and the old one given back, as
/// `keyed::Capture::target_for` does, then cleared through its framebuffer as
/// a capture is drawn. Printed, not judged, with `WIRECHECK_TIME_RESIZE`.
/// The budget is the compositor's for a 2560x1440 monitor (twice its bytes),
/// so what the pool keeps and drops is what it keeps and drops there (#428).
fn capture_cost(renderer: &mut GlesRenderer) -> Result<()> {
    use smithay::backend::renderer::{Color32F, Frame as _};
    println!("\n=== what a pane's capture costs per frame of a drag (WIRECHECK_TIME_RESIZE) ===");
    let mut carrier = fx0::pool::Pool::<GlesTexture>::new(0)
        .carrier(renderer)
        .ok_or_else(|| anyhow!("no carrier"))?;
    for (name, grows, room) in [
        ("a new size each frame, exact", 1, false),
        ("a new size each frame, with room (#428)", 1, true),
        ("the same size", 0, false),
    ] {
        let mut pool = fx0::pool::Pool::new(2 * 2560 * 1440 * 4);
        let mut held: Option<fx0::pool::Target> = None;
        let mut spent = Vec::new();
        let made = pool.made();
        for step in 0..300 {
            let size = (1150 + step * grows, 850);
            let started = std::time::Instant::now();
            let fits = |target: &fx0::pool::Target| {
                if room {
                    fx0::pool::has_room_for(target.size(), size.into())
                } else {
                    (target.size().w, target.size().h) == size
                }
            };
            let target = match held.take() {
                Some(target) if fits(&target) => target,
                old => {
                    if let Some(old) = old {
                        pool.give_back(old);
                    }
                    let alloc = &mut fx0::pool::Gl(renderer);
                    if room {
                        pool.target_with_room(alloc, size.into(), fx0::pool::Format::Rgba8)
                    } else {
                        pool.target(alloc, size.into(), fx0::pool::Format::Rgba8)
                    }
                    .ok_or_else(|| anyhow!("no pooled target at {size:?}"))?
                }
            };
            {
                let mut bound = renderer
                    .bind(&mut carrier)
                    .map_err(|err| anyhow!("{err}"))?;
                let mut frame = fx0::pool::frame_in(renderer, &mut bound, &target, size.into())
                    .map_err(|err| anyhow!("{err}"))?;
                frame
                    .clear(Color32F::TRANSPARENT, &[Rectangle::from_size(size.into())])
                    .map_err(|err| anyhow!("{err}"))?;
                let _ = frame.finish().map_err(|err| anyhow!("{err}"))?;
            }
            pool.sweep(renderer);
            spent.push(started.elapsed().as_micros());
            held = Some(target);
        }
        let made = pool.made() - made;
        drop(held);
        pool.sweep(renderer);
        spent.sort_unstable();
        println!(
            "  {name}: 300 frames, {made} targets made, a frame p50 {} us p95 {} us max {} us",
            spent[spent.len() / 2],
            spent[spent.len() * 95 / 100],
            spent[spent.len() - 1]
        );
    }
    renderer
        .with_context(|gl| unsafe { gl.Finish() })
        .map_err(|err| anyhow!("{err}"))?;
    Ok(())
}

fn differing(a: &[u8], b: &[u8]) -> (usize, Option<usize>) {
    let mut bad = 0;
    let mut first = None;
    for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
        if x != y {
            bad += 1;
            if first.is_none() {
                first = Some(i);
            }
        }
    }
    (bad, first)
}

/// A child started once Qt is up holds none of Qt's descriptors (#175).
///
/// Started with a plain `Command`, as anything but `State::spawn` starts one --
/// smithay's Xwayland, or Qt's own `QProcess` -- so what this checks is
/// `host.cpp` marking Qt's descriptors close-on-exec, and not the hook
/// `launch::command` puts in a child. Without the mark, the child holds the
/// socketpair eglfs's `QFbVtHandler` made inside `QGuiApplication`, and one
/// byte from it, 15, makes this process `_exit(1)` at the next drain of Qt's
/// queue. So the child writes that byte into every descriptor above stdio it
/// holds, and the check fails if it held any.
fn a_child_cannot_reach_qt() -> Result<()> {
    println!("\n=== a child started after Qt, the way smithay starts Xwayland ===");
    // `ls` runs in a process of its own, and lists the shell's descriptors.
    let script = r#"ls /proc/$$/fd; fd=3; while [ "$fd" -lt 1024 ]; do printf '\017' 2>/dev/null >&"$fd"; fd=$((fd + 1)); done"#;
    let output = std::process::Command::new("sh")
        .args(["-c", script])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .output()
        .context("running sh")?;
    let held: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .filter(|fd| fd.parse::<u32>().is_ok_and(|fd| fd > 2))
        .map(str::to_owned)
        .collect();
    if !held.is_empty() {
        return Err(anyhow!(
            "a child started after Qt holds descriptors {held:?} beyond stdio, \
             and has written byte 15 into each"
        ));
    }
    println!("  it held no descriptor beyond stdio");
    Ok(())
}

fn main() -> Result<()> {
    let node = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/dev/dri/renderD128".to_owned());
    let scale: f64 = std::env::var("WIRECHECK_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0);
    let logical: i32 = std::env::var("WIRECHECK_LOGICAL")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(64);
    let skip_restore = std::env::var_os("WIRECHECK_NO_RESTORE").is_some();
    // The compositor's clock, advanced by hand. See `tick`.
    let mut clock: i64 = 0;
    #[allow(clippy::cast_possible_truncation)]
    let pixels = ((f64::from(logical) * scale).round() as i32).max(1);
    println!(
        "=== the compositor's renderer, {logical} logical -> {pixels} device px at scale {scale} ==="
    );
    if skip_restore {
        println!("  !! WIRECHECK_NO_RESTORE: the context restore is deliberately skipped");
    }

    keep_qt_off_the_hardware(&node)?;

    // The buffers' device.
    let gbm = open_gbm(&node)?;

    // The compositor's renderer, built as tty::State::open_gpu builds it. In
    // the real compositor it comes up *after* Qt (scripts load, a scene starts
    // Qt, and only then does open_gpu run) and on a device of its own -- the
    // card node, opened through the session. Both are knobs here so the
    // difference can be bisected rather than argued about.
    let late = std::env::var_os("WIRECHECK_LATE_RENDERER").is_some();
    let separate = std::env::var_os("WIRECHECK_SEPARATE_GBM").is_some();
    let renderer_node = std::env::var("WIRECHECK_RENDERER_NODE").unwrap_or_else(|_| node.clone());
    let make_renderer = |gbm: &GbmDevice<DrmDeviceFd>| -> Result<GlesRenderer> {
        let own;
        let device = if separate {
            own = open_gbm(&renderer_node)?;
            &own
        } else {
            gbm
        };
        let display = unsafe { EGLDisplay::new(device.clone()) }.context("EGL display")?;
        let context = EGLContext::new(&display).context("EGL context")?;
        Ok(unsafe { GlesRenderer::new(context) }.context("GlesRenderer")?)
    };
    println!(
        "  renderer: {} Qt, on {} device ({renderer_node})",
        if late { "after" } else { "before" },
        if separate { "its own" } else { "the buffers'" }
    );
    // `WIRECHECK_ONLY=fx0`, `fx2` or `fx3`: those cases alone, with no Qt, so
    // they can be run on a machine that has only this binary (the Surface Pro 7).
    match std::env::var("WIRECHECK_ONLY").as_deref() {
        Ok("fx0") => {
            let mut renderer = make_renderer(&gbm)?;
            fx0::all(&mut renderer)?;
            if std::env::var_os("WIRECHECK_FX0_CROSS").is_some() {
                fx0::cross_control(&mut renderer, &gbm, &node)?;
            }
            println!("\nFX0 cases passed");
            return Ok(());
        }
        Ok("fx2") => {
            let mut renderer = make_renderer(&gbm)?;
            fx2::all(&mut renderer)?;
            println!("\nFX2 cases passed");
            return Ok(());
        }
        Ok("fx3") => {
            let mut renderer = make_renderer(&gbm)?;
            fx3::all(&mut renderer)?;
            println!("\nFX3 cases passed");
            return Ok(());
        }
        _ => {}
    }
    let mut renderer = if late {
        // Qt first, exactly as the compositor orders it.
        let import_path = CString::new(
            repo()
                .join("crates/solium/qml")
                .as_os_str()
                .as_encoded_bytes(),
        )?;
        if unsafe { solium_qml_start_gpu(import_path.as_ptr()) } != 1 {
            return Err(anyhow!("start_gpu refused"));
        }
        make_renderer(&gbm)?
    } else {
        make_renderer(&gbm)?
    };
    println!("  our GlesRenderer is up");
    // Taken before Qt exists, so anything in it is unambiguously the
    // compositor's. Without this the census at the end could be waved away as
    // Qt having made those objects itself.
    let live_before_qt = if late {
        Vec::new() // Qt is already up in this mode; the census would prove nothing.
    } else {
        gl_names(&mut renderer, 64)?
    };
    println!("  GL objects that exist before Qt is started at all: {live_before_qt:?}");

    // The reference: the same picture through the path the software shell uses.
    let reference_texture = renderer
        .import_memory(
            &expected_argb(pixels, pixels),
            Fourcc::Argb8888,
            (pixels, pixels).into(),
            false,
        )
        .map_err(|err| anyhow!("import_memory: {err}"))?;
    let reference_element = element_for(
        &renderer,
        reference_texture,
        (pixels, pixels),
        (logical, logical),
        scale,
    );
    let reference = draw_and_read(&mut renderer, &reference_element, pixels, pixels, scale)?;
    println!(
        "  reference drawn through import_memory ({} bytes)",
        reference.len()
    );

    // Qt, on the GPU (already up when WIRECHECK_LATE_RENDERER is set).
    if !late {
        let import_path = CString::new(
            repo()
                .join("crates/solium/qml")
                .as_os_str()
                .as_encoded_bytes(),
        )?;
        if unsafe { solium_qml_start_gpu(import_path.as_ptr()) } != 1 {
            return Err(anyhow!("start_gpu refused"));
        }
    }
    a_child_cannot_reach_qt()?;
    // ------------------------------------------------------------------
    // An appear animation, started on a desktop where nothing else is moving.
    //
    // The first scene in the run, and it has to be: the defect it looks for
    // exists only while the process has *no* animation registered at all, and
    // the very next scene built below leaves one running for the rest of the
    // run. See `appear_animation`, which asserts that precondition rather than
    // trusting this comment to stay true.
    // Both bindings are held to the end of the run and neither is read again:
    // the scene is deliberately not freed (see `appear_animation`), and the
    // buffer under it closes its dmabuf fd when it drops, so it has to outlive
    // the scene that is still pointed at it.
    let (_appearing, _appear_buffer) = appear_animation(&gbm, &renderer, &mut clock)?;
    let (timing, _timer_buffer) = timer_between_frames(&gbm, &mut renderer, &mut clock)?;

    let scene_target = target::allocate(&gbm, pixels, pixels).context("target::allocate")?;
    let (fd, stride, modifier, fourcc) = scene_target.as_ffi().context("as_ffi")?;
    let qml = match std::env::var_os("WIRECHECK_QML") {
        Some(path) => std::path::PathBuf::from(path),
        None => repo().join("dev/wirecheck/quadrants.qml"),
    };
    let qml = CString::new(qml.as_os_str().as_encoded_bytes())?;
    let scene = unsafe {
        solium_qml_scene_new_gpu(
            qml.as_ptr(),
            pixels,
            pixels,
            fd,
            stride,
            modifier,
            fourcc,
            std::ptr::null(),
        )
    };
    if scene.is_null() {
        return Err(anyhow!("scene_new_gpu returned NULL"));
    }
    // Qt's `initialize()` has made Qt's context current on this thread.
    let early = !skip_restore && std::env::var("WIRECHECK_RESTORE_EARLY").as_deref() != Ok("0");
    if early {
        restore(&renderer)?;
    }
    println!(
        "  scene built; our context {} after Qt's initialize()",
        if early { "restored" } else { "LEFT WITH QT'S" }
    );

    // Scale only: the pixel size is the buffer's.
    unsafe { solium_qml_scene_resize(scene, pixels, pixels, scale) };

    let mut fence_fd: c_int = -1;
    let rendered = unsafe { solium_qml_scene_render_gpu(scene, &raw mut fence_fd) };
    if rendered != 1 {
        return Err(anyhow!("render_gpu returned {rendered}"));
    }
    if !skip_restore {
        restore(&renderer)?;
    }
    println!("  Qt rendered; fence fd = {fence_fd}; our context restored");

    if fence_fd >= 0 {
        let fence = unsafe { OwnedFd::from_raw_fd(fence_fd) };
        wait_for(&mut renderer, fence)?;
        println!("  EGLFence::import + Renderer::wait: OK");
    } else {
        println!("  no fence: the host waited with glFinish");
    }
    timer_beside_an_animation(&mut renderer, timing, &mut clock)?;

    // Control, before Qt's buffer is touched: allocate a second buffer of the
    // same size and modifier, fill it *with smithay* by binding the dmabuf and
    // clearing it, then import that same dmabuf back as a texture and read it.
    // If this comes back empty too, smithay cannot import this modifier at all
    // and Qt has nothing to do with it.
    {
        let mine = target::allocate(&gbm, pixels, pixels).context("control buffer")?;
        let mut buffer = mine.dmabuf.clone();
        {
            let mut framebuffer = renderer
                .bind(&mut buffer)
                .map_err(|err| anyhow!("binding our own dmabuf: {err}"))?;
            let mut frame = renderer
                .render(&mut framebuffer, (pixels, pixels).into(), Transform::Normal)
                .map_err(|err| anyhow!("rendering into our own dmabuf: {err}"))?;
            frame
                .clear(
                    Color32F::new(0.0, 1.0, 0.0, 1.0),
                    &[Rectangle::from_size((pixels, pixels).into())],
                )
                .map_err(|err| anyhow!("clearing: {err}"))?;
            let _ = frame.finish().map_err(|err| anyhow!("finishing: {err}"))?;
        }
        let control = renderer
            .import_dmabuf(&mine.dmabuf, None)
            .map_err(|err| anyhow!("import_dmabuf on our own buffer: {err}"))?;
        let mut control = control;
        let framebuffer = renderer
            .bind(&mut control)
            .map_err(|err| anyhow!("binding the control texture: {err}"))?;
        let mapping = renderer
            .copy_framebuffer(
                &framebuffer,
                Rectangle::from_size((pixels, pixels).into()),
                Fourcc::Argb8888,
            )
            .map_err(|err| anyhow!("copying the control texture: {err}"))?;
        drop(framebuffer);
        let raw = renderer
            .map_texture(&mapping)
            .map_err(|err| anyhow!("mapping: {err}"))?
            .to_vec();
        println!(
            "  CONTROL smithay writes a dmabuf and re-imports it: {} of {} bytes non-zero, first px {:?}",
            raw.iter().filter(|b| **b != 0).count(),
            raw.len(),
            &raw[..4]
        );
    }

    drain_gl_errors(&mut renderer, "import_dmabuf")?;
    let texture = renderer
        .import_dmabuf(&scene_target.dmabuf, None)
        .map_err(|err| anyhow!("import_dmabuf: {err}"))?;
    println!("  import_dmabuf: OK");
    // Side by side, same process, same moment, same fd: an independent EGL
    // display of joincheck's making, versus smithay's.
    {
        let mut raw = vec![0u8; (pixels * pixels * 4) as usize];
        let node_c = CString::new(node.as_str())?;
        let rc = unsafe {
            join_readback(
                node_c.as_ptr(),
                fd,
                pixels,
                pixels,
                stride,
                modifier,
                fourcc,
                raw.as_mut_ptr(),
            )
        };
        let nonzero = raw.iter().filter(|b| **b != 0).count();
        println!(
            "  INDEPENDENT display reading the same fd: rc={rc}, {nonzero} of {} bytes non-zero",
            raw.len()
        );
        // Checked, not printed. This is the only control separating "the
        // compositor cannot see these pixels" from "there are no pixels", and a
        // printed rc=-1 on a box whose render node enumerates differently
        // degrades it to nothing while the run still exits 0.
        if rc != 0 {
            return Err(anyhow!("the independent readback failed with rc={rc}"));
        }
        if nonzero == 0 {
            return Err(anyhow!(
                "an independent EGL display sees nothing in the buffer Qt reported rendering"
            ));
        }
        // That call left *its* context current. Take the thread back.
        restore(&renderer)?;
    }

    let gl_error = renderer
        .with_context(|gl| unsafe { gl.GetError() })
        .map_err(|err| anyhow!("with_context: {err}"))?;
    println!("  glGetError right after import_dmabuf: 0x{gl_error:x}");
    {
        use smithay::backend::renderer::Texture as _;
        let format = scene_target.dmabuf.format();
        let renderable = renderer
            .egl_context()
            .dmabuf_render_formats()
            .contains(&format);
        let samplable = renderer
            .egl_context()
            .dmabuf_texture_formats()
            .contains(&format);
        println!(
            "  texture {:?}; format {:?} mod 0x{:016x}: in render formats {renderable}, in texture formats {samplable} (external = {})",
            texture.size(),
            format.code,
            u64::from(format.modifier),
            !renderable
        );
    }
    // What smithay itself sees in the buffer, with no draw in between: bind the
    // imported texture as a framebuffer and copy it straight back.
    {
        let mut direct = texture.clone();
        let framebuffer = renderer
            .bind(&mut direct)
            .map_err(|err| anyhow!("binding the imported texture: {err}"))?;
        let mapping = renderer
            .copy_framebuffer(
                &framebuffer,
                Rectangle::from_size((pixels, pixels).into()),
                Fourcc::Argb8888,
            )
            .map_err(|err| anyhow!("copying the imported texture: {err}"))?;
        drop(framebuffer);
        let raw = renderer
            .map_texture(&mapping)
            .map_err(|err| anyhow!("mapping: {err}"))?
            .to_vec();
        let nonzero = raw.iter().filter(|b| **b != 0).count();
        println!(
            "  straight read of the imported texture: {nonzero} of {} bytes non-zero",
            raw.len()
        );
        let at = |x: i32, y: i32| {
            let i = ((y * pixels + x) * 4) as usize;
            [raw[i], raw[i + 1], raw[i + 2], raw[i + 3]]
        };
        println!(
            "    corners bgra: tl {:?} tr {:?} bl {:?} br {:?}",
            at(pixels / 4, pixels / 4),
            at(3 * pixels / 4, pixels / 4),
            at(pixels / 4, 3 * pixels / 4),
            at(3 * pixels / 4, 3 * pixels / 4)
        );
    }

    let got_element = element_for(
        &renderer,
        texture,
        (pixels, pixels),
        (logical, logical),
        scale,
    );
    let got = draw_and_read(&mut renderer, &got_element, pixels, pixels, scale)?;

    for (name, buf) in [("reference", &reference), ("gpu", &got)] {
        let at = |x: i32, y: i32| {
            let i = ((y * pixels + x) * 4) as usize;
            [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
        };
        println!(
            "  {name:>9} corners bgra: tl {:?} tr {:?} bl {:?} br {:?}  ({} non-zero bytes)",
            at(pixels / 4, pixels / 4),
            at(3 * pixels / 4, pixels / 4),
            at(pixels / 4, 3 * pixels / 4),
            at(3 * pixels / 4, 3 * pixels / 4),
            buf.iter().filter(|b| **b != 0).count()
        );
    }
    let (bad, first) = differing(&reference, &got);
    println!(
        "\n  GPU path vs software path, byte for byte: {bad} of {} bytes differ",
        reference.len()
    );
    if let Some(i) = first {
        let px = i / 4;
        println!(
            "  first difference at byte {i} (pixel {}, {}): reference {:?} got {:?}",
            px % pixels as usize,
            px / pixels as usize,
            &reference[i - i % 4..i - i % 4 + 4],
            &got[i - i % 4..i - i % 4 + 4],
        );
    } else {
        println!("  the two paths produce the identical frame");
    }

    // ------------------------------------------------------------------
    // The pointer's route: Qt's dmabuf, read back and uploaded as memory.
    //
    // The one scene that does *not* reach the screen as a texture. smithay
    // reaches a DRM cursor plane only through `RenderElement::underlying_storage`,
    // whose two variants are `Wayland` and `Memory`; a `TextureRenderElement`
    // has none, so a GPU pointer drawn as a texture silently loses the plane and
    // every pointer motion becomes a full composite and page flip. So `cursor.rs`
    // lets Qt draw into the dmabuf -- it must, a GPU host refuses software scenes
    // -- and then reads it straight back into a `MemoryRenderBuffer`.
    //
    // That hangs on a claim nobody had checked: that what `copy_framebuffer`
    // hands back is byte-identical to what `import_memory` would have been given
    // on the software path. Three conventions meet there -- Qt's render target,
    // which `mirror_for_the_compositor` flips; smithay's readback; and
    // `MemoryRenderBuffer`'s top-down rows -- and two of them cancelling is not
    // the same as all three agreeing. Asserted twice: against the known picture
    // directly, and then through an element built from it.
    println!("\n=== the pointer's route: the dmabuf read back and uploaded as memory ===");
    {
        // The first frame's picture, which is the one every configuration of
        // this harness draws correctly -- placed here rather than after the
        // frame loop for that reason. Reading a buffer the loop above had
        // already found wrong would make this case fail on the loop's defect
        // and name it as a readback fault.
        let raw = read_dmabuf(&mut renderer, &scene_target.dmabuf, pixels, pixels)?;
        let want = expected_argb(pixels, pixels);
        let (bad, first) = differing(&want, &raw);
        println!(
            "  the readback vs the known picture, byte for byte: {bad} of {} bytes differ",
            want.len()
        );
        // An *empty* buffer is not this case's defect and must not be reported
        // as one. It means nothing wrote into the dmabuf, which is a render-path
        // failure -- the render control produces exactly that -- and a message
        // here about flipped or swizzled bytes would send the reader to the one
        // place the fault is not. The same misattribution the glGetError probes
        // had, in a different instrument.
        if bad != 0 && raw.iter().all(|byte| *byte == 0) {
            return Err(anyhow!(
                "the scene's buffer is empty: nothing has written into it, so there is nothing \
                 for the pointer's route to read back. That is a render-path failure and not a \
                 readback one -- read the frame comparison above this line, not this message"
            ));
        }
        if bad != 0 {
            let i = first.unwrap_or(0);
            return Err(anyhow!(
                "reading a scene's dmabuf back does not give the bytes the software path \
                 uploads: {bad} of {} bytes differ, first at {i} (want {:?} got {:?}) -- so a \
                 pointer read back this way is flipped, swizzled or padded",
                want.len(),
                &want[i - i % 4..i - i % 4 + 4],
                &raw[i - i % 4..i - i % 4 + 4],
            ));
        }

        // And through the element, which is what actually reaches the screen.
        let uploaded = renderer
            .import_memory(&raw, Fourcc::Argb8888, (pixels, pixels).into(), false)
            .map_err(|err| anyhow!("import_memory on the readback: {err}"))?;
        let element = element_for(
            &renderer,
            uploaded,
            (pixels, pixels),
            (logical, logical),
            scale,
        );
        let drawn = draw_and_read(&mut renderer, &element, pixels, pixels, scale)?;
        let (bad, _) = differing(&reference, &drawn);
        println!(
            "  and drawn through an element: {bad} of {} bytes differ",
            reference.len()
        );
        if bad != 0 {
            return Err(anyhow!(
                "the pointer's readback route does not draw what the software path draws: \
                 {bad} of {} bytes differ",
                reference.len()
            ));
        }

        // What it costs, because the whole argument for this route is that the
        // pointer pays it once per size per change rather than once per frame.
        // A number here is what stops that being a guess: if it were milliseconds
        // the cache would not be enough and the design would need revisiting.
        const RUNS: u32 = 50;
        let started = std::time::Instant::now();
        for _ in 0..RUNS {
            let _ = read_dmabuf(&mut renderer, &scene_target.dmabuf, pixels, pixels)?;
        }
        let each = started.elapsed() / RUNS;
        println!("  import + bind + copy_framebuffer + map, {pixels}x{pixels}: {each:?} each");
    }

    // Frames 2..N: the steady state, and the only ordering the compositor is
    // ever actually in. Our context is current on the way in, because the last
    // frame put it back; Qt has to notice and take the thread again.
    let frames: usize = std::env::var("WIRECHECK_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);
    let mut worst = 0usize;
    for frame in 2..=frames {
        // Wipe the buffer first, and this is the whole reason the comparison
        // below means anything.
        //
        // `quadrants.qml` paints an unchanging picture, and a frame Qt issues
        // against the *compositor's* context writes nothing at all -- so
        // without this the dmabuf still holds the previous frame's identical
        // pixels and the comparison reads zero. "Qt did not write" and "Qt
        // wrote the same thing again" are the same measurement. That is exactly
        // how this control came to pass with the render-path fix reverted.
        //
        // Cleared through the compositor's own renderer, which is also a small
        // proof in itself: if these pixels survive to the comparison, nothing
        // wrote over them.
        wipe(&mut renderer, &scene_target.dmabuf, pixels, pixels)?;

        poke(scene, pixels, scale);
        let mut fd2: c_int = -1;
        let rendered = unsafe { solium_qml_scene_render_gpu(scene, &raw mut fd2) };
        restore(&renderer)?;
        if rendered != 1 {
            return Err(anyhow!("frame {frame}: render_gpu returned {rendered}"));
        }
        if fd2 >= 0 {
            wait_for(&mut renderer, unsafe { OwnedFd::from_raw_fd(fd2) })?;
        }
        let texture = renderer
            .import_dmabuf(&scene_target.dmabuf, None)
            .map_err(|err| anyhow!("frame {frame}: import_dmabuf: {err}"))?;
        let element = element_for(
            &renderer,
            texture,
            (pixels, pixels),
            (logical, logical),
            scale,
        );
        let got = draw_and_read(&mut renderer, &element, pixels, pixels, scale)?;
        let (bad, _) = differing(&reference, &got);
        worst = worst.max(bad);
        println!(
            "  frame {frame}: {bad} of {} bytes differ from the reference",
            reference.len()
        );
    }

    // ------------------------------------------------------------------
    // A resize that keeps the object tree.
    //
    // `render_on_gpu` used to answer a size change by rebuilding the scene --
    // a fresh QQuickRenderControl, a fresh QOpenGLContext, a fresh QRhi, a
    // fresh GBM allocation, a recompiled QML tree and, since C-1, a full Qt
    // teardown as well. The cost was the smaller half of it. A rebuilt scene is
    // a *new object tree*, so every animation, transition and stored property
    // inside it restarts from zero -- and a pane's scene is sized from an
    // *animating* rectangle, so that happened on every frame of every window
    // animation. A scene that animates while its window animates did not run
    // slowly; it never advanced.
    //
    // Two assertions, and neither is worth having alone. The counter carrying
    // across says the object tree survived. The picture being right at the new
    // size says the scene is drawing into the *new* buffer -- a rebind that
    // returned true and left Qt on the old texture would carry the counter
    // across perfectly.
    println!("\n=== a GPU scene resized onto a new buffer, in place ===");
    {
        let big_logical = logical * 2;
        let big_pixels = pixels * 2;
        let small =
            target::allocate(&gbm, pixels, pixels).context("the resize case's first buffer")?;
        let (fd4, stride4, modifier4, fourcc4) = small.as_ffi().context("as_ffi")?;
        let mut counting = unsafe {
            solium_qml_scene_new_gpu(
                qml.as_ptr(),
                pixels,
                pixels,
                fd4,
                stride4,
                modifier4,
                fourcc4,
                std::ptr::null(),
            )
        };
        if counting.is_null() {
            return Err(anyhow!("the resize case's scene would not build"));
        }
        restore(&renderer)?;
        unsafe { solium_qml_scene_resize(counting, pixels, pixels, scale) };

        for frame in 1..=5 {
            bump(counting);
            // The clock, as `render::prepare` advances it: once per frame, for
            // the whole process. Without it the animation below stands still
            // and proves nothing either way.
            tick(&mut clock, FRAME_MS);
            poke(counting, pixels, scale);
            let mut fd: c_int = -1;
            let rendered = unsafe { solium_qml_scene_render_gpu(counting, &raw mut fd) };
            restore(&renderer)?;
            if rendered != 1 {
                return Err(anyhow!(
                    "the resize case's frame {frame}: render_gpu returned {rendered}"
                ));
            }
            if fd >= 0 {
                wait_for(&mut renderer, unsafe { OwnedFd::from_raw_fd(fd) })?;
            }
        }
        let before = frames_of(counting);
        let spun_before = spin_of(counting);
        println!(
            "  {pixels}x{pixels}, five frames rendered; the tree's counter reads {before}, \
             its animation reads {spun_before}"
        );
        // The instrument, checked before what it measures. A `frames` property
        // that did not exist on the root item would read 0 every time and be
        // written 1 every time, and the comparison below would then fail for a
        // reason with nothing to do with resizing.
        if before != 5 {
            return Err(anyhow!(
                "the counter did not count: five frames left it at {before}, so this case \
                 cannot tell a rebuilt tree from a kept one"
            ));
        }
        // And the same question of the animation, which has its own ways to be
        // blind: a `spin` property that was not animated, or an animation the
        // driver never advanced because nothing ticked, both read 0 forever --
        // and 0 is a number every later reading is trivially greater than or
        // equal to. Asserted here so "it moved across the rebind" is a claim
        // about an animation that was running in the first place.
        if spun_before <= 0 {
            return Err(anyhow!(
                "the animation did not run: five ticked frames left `spin` at {spun_before}, \
                 so this case cannot tell a restarted animation from a continuing one"
            ));
        }
        // And the host's own answer about the same animation, which is what the
        // compositor actually gates its frames on. `spin` moving says an
        // animation ran; this says the scene will *admit* to it on a tick that
        // moved no pixel, which is the only tick where the answer decides
        // anything. See `animating` for why the pair of readings here and in
        // the scene case below is this instrument's negative control.
        if !animating(counting) {
            return Err(anyhow!(
                "`solium_qml_scene_animating` says nothing is animating in a scene whose \
                 `spin` just moved {spun_before} units under an `Animation.Infinite`. Every \
                 QML animation in the compositor stops dead one tick after it stops changing \
                 pixels if this is wrong"
            ));
        }

        // The new buffer, wiped through the compositor's own renderer before Qt
        // is asked for a frame in it -- the same reason the frame loop wipes. A
        // fresh GBM allocation is not reliably zeroed, and "Qt drew this" must
        // not be the same measurement as "this is what the allocator handed
        // back".
        let large = target::allocate(&gbm, big_pixels, big_pixels)
            .context("the resize case's second buffer")?;
        wipe(&mut renderer, &large.dmabuf, big_pixels, big_pixels)?;
        let (fd5, stride5, modifier5, fourcc5) = large.as_ffi().context("as_ffi")?;

        // The negative control for this case, kept rather than run once and
        // thrown away. With WIRECHECK_REBUILD_ON_RESIZE set, the resize is
        // answered the way `render_on_gpu` used to answer it -- a new scene on
        // the new buffer, the old one freed after it exists -- and the counter
        // check below must then fail. A check that passes either way proves
        // nothing, and this harness has been in that state four times.
        //
        // It has to live here rather than in `surface.rs`. Nothing in this
        // binary links the compositor crate, so reverting `render_on_gpu` to
        // `build(...)` changes nothing that this runs; the control has to be at
        // the level the harness actually measures, which is the host entry
        // point. What `surface.rs` still owns is the *choice* between the two,
        // and that is one line under a size comparison.
        drain_gl_errors(&mut renderer, "the rebind")?;
        let rebuild = std::env::var_os("WIRECHECK_REBUILD_ON_RESIZE").is_some();
        let ok = if rebuild {
            println!("  !! WIRECHECK_REBUILD_ON_RESIZE: rebuilding the scene instead of rebinding");
            let replacement = unsafe {
                solium_qml_scene_new_gpu(
                    qml.as_ptr(),
                    big_pixels,
                    big_pixels,
                    fd5,
                    stride5,
                    modifier5,
                    fourcc5,
                    std::ptr::null(),
                )
            };
            if replacement.is_null() {
                return Err(anyhow!("the control's replacement scene would not build"));
            }
            unsafe { solium_qml_scene_free(counting) };
            counting = replacement;
            unsafe { solium_qml_scene_resize(counting, big_pixels, big_pixels, scale) };
            true
        } else {
            unsafe {
                solium_qml_scene_rebind(
                    counting, fd5, stride5, modifier5, fourcc5, big_pixels, big_pixels, big_pixels,
                    big_pixels, scale,
                )
            }
        };
        restore(&renderer)?;
        if !ok {
            return Err(anyhow!(
                "solium_qml_scene_rebind refused a {big_pixels}x{big_pixels} buffer"
            ));
        }
        // A rebind releases the previous EGLImage and the previous texture, and
        // this is the probe for what that left behind. It cannot prove the
        // releases went to the right context -- a GL delete against the wrong
        // one destroys whatever that context calls N and returns cleanly, which
        // is the whole reason the census below exists. What it does catch is a
        // delete that actually faulted, which would otherwise sit in the queue
        // until the teardown probe at the end of the run and be read as Qt's.
        let gl_error = renderer
            .with_context(|gl| unsafe { gl.GetError() })
            .map_err(|err| anyhow!("with_context after the rebind: {err}"))?;
        println!(
            "  {} onto a {big_pixels}x{big_pixels} buffer; glGetError after it: 0x{gl_error:x}",
            if rebuild { "rebuilt" } else { "rebound" }
        );
        if gl_error != 0 {
            return Err(anyhow!(
                "the resize left GL error 0x{gl_error:x} in the compositor's context"
            ));
        }

        // No poke: a rebind leaves the scene dirty by itself, having changed
        // both the geometry and the target.
        bump(counting);
        // The animation check's own negative control, and it needs one for the
        // reason every instrument here needs one: `spin` is read out of QML, and
        // a property that never moves reads the same number twice whether the
        // tree survived or not. With the clock stopped from here on, the tree is
        // kept and the counter still counts -- so the counter check below passes
        // -- and the animation assertion must fail on its own. A run where it
        // does not is a run where it was never testing anything.
        let ticked = std::env::var_os("WIRECHECK_STOP_THE_CLOCK").is_none();
        if ticked {
            tick(&mut clock, FRAME_MS);
        } else {
            println!(
                "  !! WIRECHECK_STOP_THE_CLOCK: not ticking past the rebind, so the animation \
                 assertion below must fail by itself"
            );
        }
        let mut fd6: c_int = -1;
        let rendered = unsafe { solium_qml_scene_render_gpu(counting, &raw mut fd6) };
        restore(&renderer)?;
        if rendered != 1 {
            return Err(anyhow!(
                "the frame after the rebind: render_gpu returned {rendered}"
            ));
        }
        if fd6 >= 0 {
            wait_for(&mut renderer, unsafe { OwnedFd::from_raw_fd(fd6) })?;
        }
        let after = frames_of(counting);
        let spun_after = spin_of(counting);
        println!(
            "  after the resize and one more frame, the counter reads {after} and the \
             animation reads {spun_after}"
        );
        if after <= before {
            return Err(anyhow!(
                "the QML tree was rebuilt by a resize: frames went {before} -> {after}, so \
                 every animation in a resizing scene restarts on every frame it is resized \
                 (and this one did: `spin` went {spun_before} -> {spun_after})"
            ));
        }
        // The counter is a proxy; this is the thing itself. A tree that
        // survived with every animation reset to its `from:` would carry the
        // counter across perfectly and still be the bug -- a decoration is
        // sized from an animating rectangle for the length of every window
        // animation, so "the tree was kept" is only worth anything if what was
        // running in it kept running.
        if spun_after <= spun_before {
            // Two whole messages rather than one with a clause spliced into it,
            // because they are two different findings: under the control this
            // is the instrument working, and saying "across a ticked frame"
            // when the frame was deliberately not ticked is the harness lying
            // about its own run.
            return Err(if ticked {
                anyhow!(
                    "a running animation did not survive the resize: `spin` went \
                     {spun_before} -> {spun_after} across a rebind and a ticked frame, so an \
                     animation inside a resizing scene stands still"
                )
            } else {
                anyhow!(
                    "`spin` went {spun_before} -> {spun_after} across a rebind and a frame the \
                     clock was deliberately stopped for. This is WIRECHECK_STOP_THE_CLOCK, the \
                     animation assertion's own negative control: failing here is what it is \
                     for, and the counter passing above it is the other half"
                )
            });
        }

        // And it is drawing the new buffer, at the new size. Through the same
        // comparison the rest of this harness uses rather than an absolute
        // orientation: the identical picture uploaded with `import_memory` and
        // drawn through identical element parameters, so whatever convention
        // the offscreen target has cancels.
        let big_reference_texture = renderer
            .import_memory(
                &expected_argb(big_pixels, big_pixels),
                Fourcc::Argb8888,
                (big_pixels, big_pixels).into(),
                false,
            )
            .map_err(|err| anyhow!("the resized reference: {err}"))?;
        let big_reference_element = element_for(
            &renderer,
            big_reference_texture,
            (big_pixels, big_pixels),
            (big_logical, big_logical),
            scale,
        );
        let big_reference = draw_and_read(
            &mut renderer,
            &big_reference_element,
            big_pixels,
            big_pixels,
            scale,
        )?;
        let big_texture = renderer
            .import_dmabuf(&large.dmabuf, None)
            .map_err(|err| anyhow!("import_dmabuf on the resized buffer: {err}"))?;
        let big_element = element_for(
            &renderer,
            big_texture,
            (big_pixels, big_pixels),
            (big_logical, big_logical),
            scale,
        );
        let big_got = draw_and_read(&mut renderer, &big_element, big_pixels, big_pixels, scale)?;
        let (big_bad, _) = differing(&big_reference, &big_got);
        println!(
            "  the resized picture vs the software path: {big_bad} of {} bytes differ",
            big_reference.len()
        );
        if big_bad != 0 {
            return Err(anyhow!(
                "a scene rebound onto a {big_pixels}x{big_pixels} buffer does not draw it: \
                 {big_bad} of {} bytes differ from the software path",
                big_reference.len()
            ));
        }

        // Freed in the dangerous ordering, with the compositor's context
        // current, and censused either side of it. Not for its own sake -- C-1
        // below is the case for that -- but so C-1 starts from an undamaged
        // baseline: its census is taken after this block, and anything wrecked
        // here would be invisible to it.
        //
        // Which is exactly why it has to be skippable. This free is C-1's own
        // ordering, so under the teardown control it reaches the same defect
        // first and the run stops here -- and then C-1's census, its
        // precondition assertion and its guard textures only ever execute in
        // the *passing* state, where a regression in the instrument itself
        // would be invisible. WIRECHECK_KEEP_RESIZED_SCENE leaves this scene
        // alive to the end of the process so that control reaches C-1. Nothing
        // is leaked past the run, and Qt keeps its own reference to the buffer.
        if std::env::var_os("WIRECHECK_KEEP_RESIZED_SCENE").is_some() {
            println!(
                "  !! WIRECHECK_KEEP_RESIZED_SCENE: left alive, so C-1 below runs its own \
                 instrument under the teardown control"
            );
        } else {
            restore(&renderer)?;
            let live_before_free = gl_names(&mut renderer, 64)?;
            unsafe { solium_qml_scene_free(counting) };
            restore(&renderer)?;
            let live_after_free = gl_names(&mut renderer, 64)?;
            let lost: Vec<_> = live_before_free
                .iter()
                .filter(|it| !live_after_free.contains(it))
                .collect();
            println!("  DESTROYED in our context by freeing the resized scene: {lost:?}");
            if !lost.is_empty() {
                return Err(anyhow!(
                    "freeing the resized scene destroyed {} of the compositor's GL objects",
                    lost.len()
                ));
            }
        }
    }

    // ------------------------------------------------------------------
    // Every scene the compositor builds, on a GPU host.
    //
    // Before they moved to the GPU path, the cursor and the window frames went
    // down `solium_qml_scene_new_with`, which a GPU host refuses outright --
    // one scene graph per process, and Qt picked the other one. So
    // `SOLIUM_QML_GPU=1` produced a desktop with a wallpaper on it and no
    // window frames and no pointer, each refusal logged by its own caller as
    // its own unrelated failure and nothing anywhere saying that a whole class
    // of scene was missing.
    //
    // The compositor's *real* QML, not a stand-in: what this is checking is
    // that these particular files come up under the RHI scene graph, and a
    // `Rectangle` of our own would come up under anything. `cursor.qml` draws
    // through `QtQuick.Shapes` with the curve renderer, and `panes/top/Frame.qml`
    // puts glyphs through a text atlas — neither of which the four flat
    // rectangles in `quadrants.qml` exercise at all. Note what the *number*
    // below can see of that: nothing. The glyphs are drawn inside an opaque
    // band, so a non-zero byte count is identical with a title and without one.
    // What the count measures is the band; the glyph path is exercised, and a
    // failure in it would surface as a refusal or a Qt warning rather than as a
    // smaller number.
    //
    // **A pane layer has to be dressed before it draws anything.** The insets
    // live in the style's `Pane.qml` and are *written* onto each
    // layer, so a `Frame.qml` built standalone has `insetTop` at its default of
    // 0: a bar of height zero, the hairline inside it, and the title centred in
    // it. Measured, that left 544 of 1228800 bytes non-zero — two 13x13 button
    // circles — where the file had rendered 81920 before the conversion. The
    // `nonzero == 0` guard below can still fail at 544, so it was not a rubber
    // stamp, but a control that thin is one theme change away from reddening
    // the gate for a reason with nothing to do with the GPU path, and this
    // check has been blinded five separate times already. So the two properties
    // the compositor would write are written here too. See `dress` below.
    //
    // What it cannot do is check the picture: there is no reference for a
    // titlebar here and inventing one would be asserting today's design system
    // rather than the path. So it wipes the buffer through the compositor's own
    // renderer first and asks whether anything at all came back -- which does
    // prove Qt built the component, brought up an RHI for it, imported *our*
    // dmabuf and wrote into it, and proves nothing whatever about what it drew.
    in_a_larger_buffer(&gbm, &mut renderer, &qml, logical, scale)?;
    if std::env::var_os("WIRECHECK_TIME_RESIZE").is_some() {
        resize_cost(&gbm, &mut renderer, scale)?;
        capture_cost(&mut renderer)?;
    }

    println!("\n=== every scene the compositor builds, on a GPU host ===");
    // Kept alive to the end of the run rather than freed, and deliberately.
    //
    // A free with the compositor's context current is C-1's own ordering, so
    // freeing anything here would reach that defect *before* C-1's census is
    // taken -- and under the teardown control, with WIRECHECK_KEEP_RESIZED_SCENE
    // set to let C-1 run its own instrument, this would stop the run in the
    // resize case's place and C-1 would go back to only ever executing in the
    // passing state. Nothing is leaked past the run; Qt keeps its own reference
    // to each buffer, and the process is about to exit.
    let mut kept_scenes: Vec<*mut c_void> = Vec::new();
    // The buffers with them: a `Target` closes its dmabuf fd when it drops, and
    // a scene that is still alive is still pointed at one.
    let mut kept_buffers: Vec<target::Target> = Vec::new();
    for (what, file, w, h, dress) in [
        ("cursor", "crates/solium/qml/cursor.qml", 64, 64, false),
        (
            "pane layer",
            "crates/solium/qml/panes/top/Frame.qml",
            640,
            480,
            true,
        ),
        ("delegate", "dev/wirecheck/delegate.qml", 64, 64, false),
    ] {
        let path = CString::new(repo().join(file).as_os_str().as_encoded_bytes())?;
        let buffer =
            target::allocate(&gbm, w, h).with_context(|| format!("the {what} scene's buffer"))?;
        wipe(&mut renderer, &buffer.dmabuf, w, h)?;
        let (fd, stride, modifier, fourcc) = buffer.as_ffi().context("as_ffi")?;
        let built = unsafe {
            solium_qml_scene_new_gpu(
                path.as_ptr(),
                w,
                h,
                fd,
                stride,
                modifier,
                fourcc,
                std::ptr::null(),
            )
        };
        restore(&renderer)?;
        if built.is_null() {
            return Err(anyhow!(
                "a GPU host could not build the {what} scene ({file}); with the compositor's \
                 own QML this is the refusal at host.cpp's software constructor, which is what \
                 a desktop with no frames and no pointer looks like from in here"
            ));
        }
        unsafe { solium_qml_scene_resize(built, w, h, scale) };
        if dress {
            // What `LayerScene::build` and `Decoration::tell` write onto a
            // layer, and the only two this file needs to draw: the band it may
            // paint in, and something to put in it. 32 is what the shipped
            // style reserves today; it is a stand-in for the compositor's write
            // rather than a copy that has to track `Pane.qml`, and any
            // plausible height would do the same job here. With it, the count
            // below reads 81920 again -- the figure this file rendered before
            // the conversion, to the byte.
            //
            // Both are animation-safe, which matters because the census below
            // asserts this scene reads 0. The only `Behavior`s in the file are
            // on `color` and on `scale`; `color` follows `focused` and `scale`
            // follows a pressed `MouseArea`, and neither is written here.
            // Asserted rather than assumed — if this ever did start one, the
            // `animating` check below is what would say so.
            unsafe {
                solium_qml_scene_set_int(built, c"insetTop".as_ptr(), 32);
                solium_qml_scene_set_string(built, c"title".as_ptr(), c"wirecheck".as_ptr());
            }
        }
        tick(&mut clock, FRAME_MS);
        let mut fd7: c_int = -1;
        let rendered = unsafe { solium_qml_scene_render_gpu(built, &raw mut fd7) };
        restore(&renderer)?;
        if rendered != 1 {
            return Err(anyhow!(
                "the {what} scene returned {rendered} from render_gpu"
            ));
        }
        if fd7 >= 0 {
            wait_for(&mut renderer, unsafe { OwnedFd::from_raw_fd(fd7) })?;
        }
        let raw = read_dmabuf(&mut renderer, &buffer.dmabuf, w, h)?;
        let nonzero = raw.iter().filter(|byte| **byte != 0).count();
        println!(
            "  {what} ({w}x{h}, {file}): built, rendered, {nonzero} of {} bytes non-zero",
            raw.len()
        );
        if nonzero == 0 {
            return Err(anyhow!(
                "the {what} scene rendered into a buffer this wiped first and left it empty"
            ));
        }
        // The other half of the animation census, and the half that makes it an
        // instrument rather than a rubber stamp. Nothing in either of these two
        // is animating: `cursor.qml` has no animation in it at all, and the
        // pane layer's `Behavior`s are all on properties nothing here writes --
        // `color` follows `focused`, `scale` follows a pressed `MouseArea`, and
        // `dress` above sets neither. `insetTop` and `title` carry no
        // `Behavior`, which is the whole reason those two were the ones chosen
        // to write. They must read 0 here while `quadrants.qml` reads 1 above,
        // in the same process, with the same driver, on the same tick budget.
        //
        // So this is no longer "nothing has been written to it" -- something
        // has -- and the claim is the sharper one: what was written starts no
        // animation. A `Behavior` added to `insetTop` in `Frame.qml` would red
        // this line, which is a true thing for it to say.
        //
        // Which is also what rules out answering this from `QAnimationDriver`:
        // it is one object for the process, `quadrants.qml` has been animating
        // since long before this loop, and Qt restarts a hand-advanced driver
        // on every tick whether or not anything is registered. A process-wide
        // answer is `true` on this line, for ever, and a compositor gated on it
        // never sleeps again.
        // `delegate.qml` is the one scene in this loop that *is* animating, and
        // it is here to be the positive half of the same instrument. Its only
        // animation sits inside a `Repeater` delegate, which `Repeater` parents
        // visually rather than as a `QObject` child -- so a host that walks
        // only `QObject::children()` from the root cannot see it and answers
        // `false`. Measured both ways in this process: with host.cpp's walk
        // reaching visual children it reads 1, and with that half removed it
        // reads 0 while every other line of this run is unchanged.
        //
        // The two halves are what make either one mean anything. `cursor` and
        // `pane layer` must read 0 or the host says yes to everything; this
        // must read 1 or the host is blind to a construct any decoration
        // drawing a list of anything is built from.
        if what == "delegate" {
            if !animating(built) {
                return Err(anyhow!(
                    "`solium_qml_scene_animating` says {file} is not animating. Its only \
                     animation is inside a `Repeater` delegate, running and infinite, so \
                     this is the host walking `QObject::children()` and stopping at the \
                     delegate boundary. Every animation in a `Repeater` -- which is how a \
                     decoration draws a list of anything -- then renders one frame and \
                     freezes, because nothing ever marks the scene dirty again"
                ));
            }
            kept_scenes.push(built);
            kept_buffers.push(buffer);
            continue;
        }
        if animating(built) {
            return Err(anyhow!(
                "`solium_qml_scene_animating` says the {what} scene ({file}) is animating. \
                 Nothing here has started one: this scene declares no animation of its own, \
                 and the only properties written to it are `insetTop` and `title`, which \
                 carry no `Behavior`. So either the host is answering yes to everything -- \
                 and an answer that is always yes keeps every monitor redrawing at full \
                 rate for as long as the compositor is running -- or a `Behavior` was added \
                 to one of those two in the QML, which is a real animation and wants \
                 writing before the first tick rather than after it"
            ));
        }
        kept_scenes.push(built);
        kept_buffers.push(buffer);
    }

    // ------------------------------------------------------------------
    // And the pointer is drawn at the size it was given.
    //
    // **The one claim in #81 that nothing could see.** `cursor.rs` sizes the
    // scene to the configured `cursor.size` -- or `XCURSOR_SIZE`, whichever
    // `cursor::theme::Settings` resolved -- and `host.cpp` puts that logical
    // size on the root item. `cursor.qml` then has to *use* it. While the arrow
    // was drawn in literal units in a hard-coded 24-unit item it did not, and
    // the setting was half inert in one direction and destructive in the other:
    // `size = 48` padded the buffer around a 24-pixel arrow, and
    // `XCURSOR_SIZE=16` cut the arrow's tail off, because the path ran to
    // y≈19.3 in a render target 16 pixels tall. A clipped pointer on the arm
    // `cursor.rs` calls its floor -- the one a machine with no cursor theme
    // installed is guaranteed to get -- is the invisible-pointer failure
    // wearing a smaller hat.
    //
    // `cargo test` cannot ask. `cursor::tests` has
    // `the_configured_size_reaches_the_qml_pointer_scaled`, which asserts the
    // arithmetic `Cursor::element` does on its first line and nothing about
    // what Qt then draws -- so it passed, correctly, through both defects. The
    // question is what a real Qt puts in a real buffer, and this is the only
    // thing in the gate with one.
    //
    // Nor can the `nonzero` count above: a 24-pixel arrow in a 48-pixel buffer
    // is exactly as many non-zero bytes as a 24-pixel arrow in a 24-pixel one.
    // What separates them is *where the drawing reaches*, so this measures the
    // bounding box and compares it against the buffer.
    //
    // Four sizes, and the two on the ends are what make it an instrument rather
    // than a snapshot of today: 16 is under the old hard-coded 24 and 96 is far
    // over it, so a pointer that ignores its item fails at both ends. Measured
    // both ways in this process, against the pre-fix `cursor.qml` with nothing
    // else in the tree changed:
    //
    //     16x16: (0, 0)..(14, 15) -- 0.94 across, 1.00 down   [clipped]
    //     48x48: (0, 0)..(14, 20) -- 0.31 across, 0.44 down   [inert]
    //
    // Anything that only ever draws 24 units passes at 24 alone, which is
    // exactly how this shipped.
    println!("\n=== the QML pointer is drawn at the size it is given ===");
    // What the drawing's own proportions are, measured off the file: the path
    // reaches 12.9 across and 18.3 down in a 24-unit square, and the 1.6-unit
    // stroke adds half of itself at each end -- so 14.5 by 19.9 of 24, which is
    // 0.60 by 0.83. What comes back is 0.61-0.62 by 0.83-0.88, the top of that
    // spread being 16 and 24, where an antialiased edge and the round join at
    // the tail are a larger share of a small buffer. `drawn_extent` counts the
    // faintest of them deliberately; the alternative is a threshold that would
    // have to be defended against every future change to the stroke.
    //
    // So the bands are wide, and on purpose twice over: these are proportions
    // of a drawing that is allowed to be redrawn. What they are narrow enough
    // to catch is a pointer not scaling with its item at all, which is the pair
    // of readings above.
    const ACROSS: std::ops::RangeInclusive<f64> = 0.50..=0.78;
    const DOWN: std::ops::RangeInclusive<f64> = 0.72..=0.96;
    let cursor_qml = repo().join("crates/solium/qml/cursor.qml");
    let cursor_path = CString::new(cursor_qml.as_os_str().as_encoded_bytes())?;
    for edge in [16, 24, 48, 96] {
        let buffer = target::allocate(&gbm, edge, edge)
            .with_context(|| format!("the {edge}x{edge} pointer's buffer"))?;
        wipe(&mut renderer, &buffer.dmabuf, edge, edge)?;
        let (fd, stride, modifier, fourcc) = buffer.as_ffi().context("as_ffi")?;
        let built = unsafe {
            solium_qml_scene_new_gpu(
                cursor_path.as_ptr(),
                edge,
                edge,
                fd,
                stride,
                modifier,
                fourcc,
                std::ptr::null(),
            )
        };
        restore(&renderer)?;
        if built.is_null() {
            return Err(anyhow!(
                "a GPU host could not build the pointer at {edge}x{edge}"
            ));
        }
        // Scale 1, whatever `WIRECHECK_SCALE` says, and deliberately: what is
        // in question is the *logical* size reaching the QML, and `host.cpp`
        // divides the device size by the scale to get it. At 1 the two are the
        // same number and the fractions below are the drawing's own
        // proportions rather than a scale's. The scale itself is pinned
        // elsewhere in this run, and by `theme::pixels`' own unit tests.
        unsafe { solium_qml_scene_resize(built, edge, edge, 1.0) };
        tick(&mut clock, FRAME_MS);
        let mut fence: c_int = -1;
        let rendered = unsafe { solium_qml_scene_render_gpu(built, &raw mut fence) };
        restore(&renderer)?;
        if rendered != 1 {
            return Err(anyhow!(
                "the {edge}x{edge} pointer returned {rendered} from render_gpu"
            ));
        }
        if fence >= 0 {
            wait_for(&mut renderer, unsafe { OwnedFd::from_raw_fd(fence) })?;
        }
        let raw = read_dmabuf(&mut renderer, &buffer.dmabuf, edge, edge)?;
        let Some((min_x, min_y, max_x, max_y)) = drawn_extent(&raw, edge, edge) else {
            return Err(anyhow!(
                "the pointer drew nothing at all at {edge}x{edge}, in a buffer this wiped first"
            ));
        };
        let across = f64::from(max_x - min_x + 1) / f64::from(edge);
        let down = f64::from(max_y - min_y + 1) / f64::from(edge);
        println!(
            "  {edge}x{edge}: drawn ({min_x}, {min_y})..({max_x}, {max_y}) — {across:.2} across \
             and {down:.2} down of the buffer"
        );
        // The hotspot, which is the other half of this and is not cosmetic.
        // `cursor.rs`'s `HOTSPOT` is (0, 0) and the buffer is placed by
        // subtracting it, so the arrow's point has to be in the corner of the
        // image at *every* size -- a pointer whose point is a few pixels off
        // what it points at is maddening to use and almost invisible in a
        // screenshot. An inset that did not scale with the size would put it
        // one pixel out at 24 and four out at 256.
        if min_x != 0 || min_y != 0 {
            return Err(anyhow!(
                "the {edge}x{edge} pointer's drawing starts at ({min_x}, {min_y}) and not at the \
                 corner. `cursor.rs` places the buffer by subtracting HOTSPOT = (0, 0), so the \
                 arrow's tip is now that far from what it points at"
            ));
        }
        if !ACROSS.contains(&across) || !DOWN.contains(&down) {
            return Err(anyhow!(
                "the pointer fills {across:.2} x {down:.2} of a {edge}x{edge} buffer, wanted \
                 {ACROSS:?} x {DOWN:?}. The arrow is drawn in a 24-unit square scaled to the \
                 item, so the fraction is the same at every size: too small means it is still \
                 drawing in absolute units and the configured size only pads the buffer, and \
                 1.00 means the drawing runs off the edge and the pointer is clipped"
            ));
        }
        kept_scenes.push(built);
        kept_buffers.push(buffer);
    }

    // ------------------------------------------------------------------
    // A pointer scene's glow, on a GPU host.
    //
    // `cursor.scene` (#213) is a scene sized by its own root, built the way
    // `qml::Scene::sized_by_root` builds it, and it can do what any scene can:
    // Qt's `MultiEffect` is a shader, so it draws on this path, and on the
    // software one it draws nothing. `cargo test` has no GPU and a nested run
    // has no GBM device, so this is the one place a pointer's glow can be seen
    // at all. `glow.qml` draws a white square in the middle of a 48-pixel
    // scene; anything beside the square is the glow.
    println!("\n=== a pointer scene's MultiEffect glow, on a GPU host ===");
    {
        // Built at `cursor.size`, 24, as `cursor::Cursor::configured` builds
        // it, and moved onto a buffer of the root's own size, as the first
        // `Gpu::sample` moves it: the rebind is where a host that wrote the
        // root's size would shrink the scene to the buffer it was built on.
        const BUILT: c_int = 24;
        const SIDE: c_int = 48;
        let glow_qml = repo().join("dev/wirecheck/glow.qml");
        let glow_path = CString::new(glow_qml.as_os_str().as_encoded_bytes())?;
        let first = target::allocate(&gbm, BUILT, BUILT).context("the pointer's first buffer")?;
        let (fd, stride, modifier, fourcc) = first.as_ffi().context("as_ffi")?;
        unsafe { solium_qml_host_next_sized_by_root(BUILT, BUILT) };
        let built = unsafe {
            solium_qml_scene_new_gpu(
                glow_path.as_ptr(),
                BUILT,
                BUILT,
                fd,
                stride,
                modifier,
                fourcc,
                std::ptr::null(),
            )
        };
        unsafe { solium_qml_host_next_sized_by_root(0, 0) };
        restore(&renderer)?;
        if built.is_null() {
            return Err(anyhow!(
                "a GPU host could not build a pointer scene with a MultiEffect in it"
            ));
        }
        // Read on the buffer it was built on, which is where a host that wrote
        // the root's size would have made it 24.
        let (mut width, mut height) = (0.0, 0.0);
        unsafe { solium_qml_scene_root_size(built, &raw mut width, &raw mut height) };
        let buffer = target::allocate(&gbm, SIDE, SIDE).context("the glowing pointer's buffer")?;
        wipe(&mut renderer, &buffer.dmabuf, SIDE, SIDE)?;
        let (fd, stride, modifier, fourcc) = buffer.as_ffi().context("as_ffi")?;
        let rebound = unsafe {
            solium_qml_scene_rebind(
                built, fd, stride, modifier, fourcc, SIDE, SIDE, SIDE, SIDE, 1.0,
            )
        };
        restore(&renderer)?;
        if !rebound {
            return Err(anyhow!(
                "the pointer scene would not move onto its own size's buffer"
            ));
        }
        drop(first);
        // A few frames, so the effect's own layer of the square is rendered
        // before the effect samples it.
        for _ in 0..3 {
            tick(&mut clock, FRAME_MS);
            let mut fence: c_int = -1;
            let rendered = unsafe { solium_qml_scene_render_gpu(built, &raw mut fence) };
            restore(&renderer)?;
            if rendered == 0 {
                return Err(anyhow!(
                    "the glowing pointer scene did not render on the GPU"
                ));
            }
            if fence >= 0 {
                wait_for(&mut renderer, unsafe { OwnedFd::from_raw_fd(fence) })?;
            }
        }
        let raw = read_dmabuf(&mut renderer, &buffer.dmabuf, SIDE, SIDE)?;
        // ARGB8888 read back little-endian: blue, green, red, alpha.
        let alpha = |x: c_int, y: c_int| {
            usize::try_from((y * SIDE + x) * 4 + 3)
                .ok()
                .and_then(|at| raw.get(at).copied())
                .unwrap_or_default()
        };
        let (square, beside, corner) = (alpha(24, 24), alpha(12, 24), alpha(0, 0));
        println!(
            "  root {width}x{height} on the buffer it was built on; alpha in the square \
             {square}, 4 px beside it {beside}, in the corner {corner}"
        );
        if (width, height) != (48.0, 48.0) {
            return Err(anyhow!(
                "a scene sized by its root read {width}x{height} on the 24-pixel buffer it was \
                 built on, not the 48x48 its root says: the host wrote the root's size"
            ));
        }
        if square != 255 {
            return Err(anyhow!(
                "the glowing pointer scene did not draw its square ({square} alpha inside it)"
            ));
        }
        if beside == 0 {
            return Err(anyhow!(
                "MultiEffect drew no glow beside the square on the GPU path: a pointer scene's \
                 effects would be invisible on the one path that is meant to draw them"
            ));
        }
        kept_scenes.push(built);
        kept_buffers.push(buffer);
    }

    // The rounded-corner program, compiled against a real GL context.
    //
    // Nothing else in the gate can fail on a bad shader: `cargo test` has no
    // GPU, and the unit tests can only check that the source is the SHAPE
    // smithay wants -- that it has a `//_DEFINES_` line, no `#version` of
    // smithay's own, a declaration for each uniform, and an arm for each of the
    // three variants. That a driver accepts it is a different question and this
    // is the only place in the tree that can ask it. The two failures the unit
    // tests are structurally unable to see are the ones that land here: a link
    // error, and a `//_DEFINES_` that was never substituted -- which is the
    // documented-versus-real marker spelling `fragment.rs` warns about, and
    // which compiles perfectly and then fails to link because the `#define`s it
    // needed are still a comment.
    //
    // Three programs, not one: `compile_custom_texture_shader` builds a variant
    // for each of `&[]`, `&[NO_ALPHA]` and `&[EXTERNAL]`, so one call here
    // exercises every `#if defined(..)` arm in the file. A shader that ignored
    // them would draw an XRGB window invisible and a video surface black.
    match renderer.compile_custom_texture_shader(
        solium_effects::fragment::ROUNDED_CORNERS,
        &uniforms::registration(solium_effects::fragment::ROUNDED_CORNERS),
    ) {
        Ok(program) => {
            println!("  rounded-corner shader: compiled");
            rounded_corners_cut(&mut renderer, &program)?;
        }
        Err(err) => {
            return Err(anyhow!(
                "the rounded-corner shader did not compile: {err}. Every window with \
                 a `client.radius` is drawn square until this builds, and no test \
                 outside this file can see it -- `cargo test` has no GL context"
            ));
        }
    }

    // Case 11b onwards: Phase 0 of the shader work, in `fx0.rs`.
    fx0::all(&mut renderer)?;
    // Cases 12a and 12b: FX2's effect programs, in `fx2.rs`.
    fx2::all(&mut renderer)?;
    // Cases 13a onwards: FX3's memo and its crop, in `fx3.rs`.
    fx3::all(&mut renderer)?;

    // ------------------------------------------------------------------
    // The first rebind, on a scene that has never rendered.
    //
    // The shape production is actually in, and the one the resize case above
    // cannot reach: it renders five frames before it rebinds. Nothing on screen
    // does. `ShellSurface::new` builds at 1x1 with its size recorded as (0, 0),
    // because the real size is not known until something asks for a frame; a
    // `Decoration` is built at the client's size and has to end up on the
    // *outer* rect at the monitor's scale, which is two numbers that arrive
    // with the first draw. Both take the rebind branch on their very first
    // frame, with `QQuickRenderControl::initialize()` the only thing that has
    // ever made this scene's context current.
    //
    // Worth its own case because the rebind's preconditions are not obviously
    // met there. `take_the_thread` needs the scene's `qt_context` and
    // `qt_surface`, and `clear_stale_current_context` is reasoning about a
    // thread-local Qt sets when it renders -- on this path it has never
    // rendered, so that belief is either null or another scene's.
    println!("\n=== the first rebind, on a scene that has never rendered ===");
    {
        let placeholder = target::allocate(&gbm, 1, 1).context("the 1x1 placeholder buffer")?;
        let (fd8, stride8, modifier8, fourcc8) = placeholder.as_ffi().context("as_ffi")?;
        let fresh = unsafe {
            solium_qml_scene_new_gpu(
                qml.as_ptr(),
                1,
                1,
                fd8,
                stride8,
                modifier8,
                fourcc8,
                std::ptr::null(),
            )
        };
        restore(&renderer)?;
        if fresh.is_null() {
            return Err(anyhow!("the 1x1 scene would not build"));
        }
        println!("  built 1x1; no render, no resize, straight to the rebind");

        let real = target::allocate(&gbm, pixels, pixels).context("the first real buffer")?;
        // Wiped for the same reason every other case here wipes: a fresh GBM
        // allocation is not reliably zeroed, and "Qt drew this" must not be the
        // same measurement as "this is what the allocator handed back".
        wipe(&mut renderer, &real.dmabuf, pixels, pixels)?;
        let (fd9, stride9, modifier9, fourcc9) = real.as_ffi().context("as_ffi")?;
        drain_gl_errors(&mut renderer, "the first rebind")?;
        let ok = unsafe {
            solium_qml_scene_rebind(
                fresh, fd9, stride9, modifier9, fourcc9, pixels, pixels, pixels, pixels, scale,
            )
        };
        restore(&renderer)?;
        if !ok {
            return Err(anyhow!(
                "a scene that has never rendered would not rebind from 1x1 onto \
                 {pixels}x{pixels} -- which is the first frame of every shell surface and \
                 every window frame on this path"
            ));
        }
        // The same probe the resize case takes after its rebind, and with the
        // same limit: it cannot prove the releases went to the right context --
        // a GL delete against the wrong one destroys whatever that context calls
        // N and returns cleanly, which is what the censuses below are for. What
        // it catches is a delete that actually faulted, which would otherwise
        // sit in the queue until the teardown probe at the end and be read as
        // Qt's.
        let gl_error = renderer
            .with_context(|gl| unsafe { gl.GetError() })
            .map_err(|err| anyhow!("with_context after the first rebind: {err}"))?;
        println!("  rebound onto {pixels}x{pixels}; glGetError after it: 0x{gl_error:x}");
        if gl_error != 0 {
            return Err(anyhow!(
                "the first rebind left GL error 0x{gl_error:x} in the compositor's context"
            ));
        }

        tick(&mut clock, FRAME_MS);
        let mut fd10: c_int = -1;
        let rendered = unsafe { solium_qml_scene_render_gpu(fresh, &raw mut fd10) };
        restore(&renderer)?;
        if rendered != 1 {
            return Err(anyhow!(
                "the first frame after a never-rendered scene's rebind: render_gpu returned \
                 {rendered}"
            ));
        }
        if fd10 >= 0 {
            wait_for(&mut renderer, unsafe { OwnedFd::from_raw_fd(fd10) })?;
        }
        // And it is the *new* buffer being drawn, at the new size. Through the
        // same reference comparison as everything else here rather than an
        // absolute orientation: a rebind that returned true and left Qt on the
        // 1x1 texture would sail past a non-zero check.
        let texture = renderer
            .import_dmabuf(&real.dmabuf, None)
            .map_err(|err| anyhow!("import_dmabuf on the first rebind's buffer: {err}"))?;
        let element = element_for(
            &renderer,
            texture,
            (pixels, pixels),
            (logical, logical),
            scale,
        );
        let got = draw_and_read(&mut renderer, &element, pixels, pixels, scale)?;
        let (bad, _) = differing(&reference, &got);
        println!(
            "  the picture after it vs the software path: {bad} of {} bytes differ",
            reference.len()
        );
        if bad != 0 {
            return Err(anyhow!(
                "a scene rebound before it had ever rendered does not draw its new buffer: \
                 {bad} of {} bytes differ from the software path",
                reference.len()
            ));
        }
        // Kept alive, for the reason the case above states.
        kept_scenes.push(fresh);
        kept_buffers.push(real);
        kept_buffers.push(placeholder);
    }
    println!(
        "  {} scene(s) and {} buffer(s) left alive so C-1 below keeps its baseline",
        kept_scenes.len(),
        kept_buffers.len()
    );

    // ------------------------------------------------------------------
    // Built and freed without ever being rendered.
    //
    // The free path that reaches `clear_stale_current_context`'s
    // `believed == nullptr` early return: `release_the_thread` left the thread
    // empty when this scene was built, and Qt's thread-local was never set
    // because nothing rendered. The branch is correct -- a null thread-local
    // means Qt holds no stale belief, so `ensureContext()` will make its
    // context current properly on the way out -- but it is the one branch
    // neither the frame loop nor C-1 ever takes.
    //
    // It used to be the hot path by accident: a resize rebuilt the scene, so
    // every frame of every animation built one scene and freed another. It is
    // not any more, which is why this case has to exist deliberately. The
    // render side of the same branch still runs on its own -- a rebind gives
    // the thread back, so the render right after one finds a null belief -- and
    // that is the resize case above.
    println!("\n=== a scene built and freed without ever rendering ===");
    {
        let unrendered = target::allocate(&gbm, pixels, pixels).context("second buffer")?;
        let (fd2, stride2, modifier2, fourcc2) = unrendered.as_ffi().context("as_ffi")?;
        let before = gl_names(&mut renderer, 64)?;
        let scene2 = unsafe {
            solium_qml_scene_new_gpu(
                qml.as_ptr(),
                pixels,
                pixels,
                fd2,
                stride2,
                modifier2,
                fourcc2,
                std::ptr::null(),
            )
        };
        if scene2.is_null() {
            return Err(anyhow!("the second scene would not build"));
        }
        println!("  built; no render at all");
        // Put the compositor's context back before the free. It still takes
        // `clear_stale_current_context`'s null-belief early return -- nothing
        // rendered, so Qt has no belief -- but it puts the census either side
        // of a *live* compositor context, which is the one state no other case
        // here exercises.
        restore(&renderer)?;
        unsafe { solium_qml_scene_free(scene2) };
        restore(&renderer)?;
        let after = gl_names(&mut renderer, 64)?;
        let lost: Vec<_> = before.iter().filter(|it| !after.contains(it)).collect();
        println!("  DESTROYED in our context by build-then-free: {lost:?}");
        if !lost.is_empty() {
            return Err(anyhow!(
                "building and freeing a scene without rendering destroyed {} of the compositor's GL objects",
                lost.len()
            ));
        }
        // And the renderer still works afterwards, which is the other half of
        // "nothing was quietly taken".
        let still = renderer
            .import_memory(&expected_argb(4, 4), Fourcc::Argb8888, (4, 4).into(), false)
            .map(|_| "OK")
            .unwrap_or("FAILED");
        println!("  a GL call afterwards: {still}");
    }

    // ------------------------------------------------------------------
    // The ordering the rest of this harness structurally cannot produce.
    //
    // Both rebuild paths in `render_on_gpu` evaluate `build(...)` before the old
    // `Scene` is dropped, so at free time the *new* scene's context is current
    // and QRhi's ensureContext() does the right thing by accident. That is the
    // same shape as the pre-flight passing on frame one: the instrument
    // arranged so the bug cannot appear.
    //
    // The reachable ordering has no new scene in it at all -- a pane closing, a
    // loading scene replaced when its client attaches, a scripted instance
    // dropped on reload. Then the compositor's own context is what is current
    // when Qt tears down, QRhiGles2::destroy() and the scenegraph invalidate
    // skip their makeCurrent, and executeDeferredReleases() runs
    // glDeleteTextures / glDeleteBuffers / glDeleteFramebuffers /
    // glDeleteProgram for *Qt's* names against *our* objects.
    //
    // So: guard textures the compositor owns, read before and after, with the
    // free done in exactly that ordering.
    println!("\n=== C-1: free a scene with the compositor's context current ===");
    const GUARDS: usize = 8;
    let mut guards = Vec::new();
    for index in 0..GUARDS {
        let texture = renderer
            .import_memory(
                &guard_image(index, pixels, pixels),
                Fourcc::Argb8888,
                (pixels, pixels).into(),
                false,
            )
            .map_err(|err| anyhow!("guard texture {index}: {err}"))?;
        let element = element_for(
            &renderer,
            texture.clone(),
            (pixels, pixels),
            (logical, logical),
            scale,
        );
        let before = draw_and_read(&mut renderer, &element, pixels, pixels, scale)?;
        guards.push((texture, before));
    }
    {
        use smithay::backend::renderer::gles::GlesTexture as _T;
        let names: Vec<u32> = guards.iter().map(|(t, _)| _T::tex_id(t)).collect();
        println!("  {GUARDS} guard textures the compositor owns, GL names {names:?}");
    }

    // Qt's own names, for the overlap that makes this dangerous at all.
    println!("  the scene's texture in Qt's context is GL name 1 (joincheck reports it)");

    // Our context is current here -- the frame loop above restored it -- and
    // nothing else is built. This is the ordering.
    let live_before = gl_names(&mut renderer, 64)?;
    println!("  GL objects live in the compositor's context before the free: {live_before:?}");

    // One more render, immediately before the free, so Qt's thread-local names
    // this scene's context and EGL names ours. That is the state the whole case
    // is about, and it has to be established here rather than inherited: the
    // build-and-free above tears a context down, and a context destructor
    // clears the thread-local. Getting that ordering by luck is how the first
    // version of this test came to pass with the bug present.
    poke(scene, pixels, scale);
    let mut fd3: c_int = -1;
    if unsafe { solium_qml_scene_render_gpu(scene, &raw mut fd3) } != 1 {
        return Err(anyhow!("the pre-free render failed"));
    }
    restore(&renderer)?;
    if fd3 >= 0 {
        wait_for(&mut renderer, unsafe { OwnedFd::from_raw_fd(fd3) })?;
    }

    // The precondition, asserted rather than assumed, and asserted about *this*
    // scene rather than about the existence of a belief.
    //
    // Both halves are needed. A belief naming some other live scene is safe --
    // ensureContext() compares it against its own ctx and corrects -- and a
    // belief that EGL agrees with is not stale at all. Only "Qt thinks it has
    // the thread, for this scene, and it does not" makes the teardown skip its
    // makeCurrent, which is the thing under test.
    let names = unsafe { wirecheck_belief_names_scene(scene) };
    let egl_agrees = unsafe { wirecheck_egl_agrees_with(scene) };
    println!(
        "  precondition: Qt's belief names this scene = {}, EGL agrees = {} (want true/false)",
        names == 1,
        egl_agrees == 1
    );
    if names != 1 || egl_agrees != 0 {
        return Err(anyhow!(
            "precondition lost: Qt's belief is not a stale one about this scene, \
             so this case cannot distinguish the fix from its absence"
        ));
    }

    println!("  freeing the scene with the compositor's context current");
    drain_gl_errors(&mut renderer, "Qt's teardown")?;
    unsafe { solium_qml_scene_free(scene) };
    restore(&renderer)?;

    let live_after = gl_names(&mut renderer, 64)?;
    let destroyed: Vec<_> = live_before
        .iter()
        .filter(|it| !live_after.contains(it))
        .collect();
    println!("  GL objects live after:  {live_after:?}");
    println!("  DESTROYED by Qt's teardown, in our context: {destroyed:?}");
    let ours: Vec<_> = destroyed
        .iter()
        .filter(|it| live_before_qt.contains(***&it))
        .collect();
    println!("  ...of which existed before Qt was started, so are certainly ours: {ours:?}");

    let mut clobbered = 0usize;
    for (index, (texture, before)) in guards.iter().enumerate() {
        let element = element_for(
            &renderer,
            texture.clone(),
            (pixels, pixels),
            (logical, logical),
            scale,
        );
        let after = draw_and_read(&mut renderer, &element, pixels, pixels, scale)?;
        let (bad, _) = differing(before, &after);
        if bad != 0 {
            clobbered += 1;
        }
        println!(
            "    guard {index}: {bad} of {} bytes differ after Qt's teardown",
            before.len()
        );
    }

    let gl_error = renderer
        .with_context(|gl| unsafe { gl.GetError() })
        .map_err(|err| anyhow!("with_context after teardown: {err}"))?;
    println!("  glGetError after Qt's teardown: 0x{gl_error:x}");
    let still_renders = renderer
        .import_memory(&expected_argb(4, 4), Fourcc::Argb8888, (4, 4).into(), false)
        .map(|_| "OK")
        .unwrap_or("FAILED");
    println!("  a GL call after scene_free (context restored): {still_renders}");
    println!(
        "  => {} of {GUARDS} compositor textures survived Qt's teardown",
        GUARDS - clobbered
    );

    if clobbered != 0 || !destroyed.is_empty() {
        return Err(anyhow!(
            "Qt's teardown destroyed {} of the compositor's GL objects ({clobbered} of {GUARDS} guard textures visibly clobbered)",
            destroyed.len()
        ));
    }

    if bad != 0 || worst != 0 {
        return Err(anyhow!("the GPU path does not match the software path"));
    }
    Ok(())
}
