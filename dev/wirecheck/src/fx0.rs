//! Phase 0 of the shader work, on a real GPU: the cases `cargo test` cannot
//! reach because they need a GL context. Run alone with `WIRECHECK_ONLY=fx0`,
//! and after case 11 in a full run. Each prints a `=== FX0:` heading.

use anyhow::{Result, anyhow};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture, ffi};
use smithay::backend::renderer::{
    Bind as _, Color32F, ExportMem as _, Frame as _, ImportMem as _, Offscreen as _,
    Renderer as _,
};
use smithay::utils::{Rectangle, Transform};

#[path = "../../../crates/solium/src/gputime.rs"]
#[allow(dead_code, reason = "the compositor's timer, of which this case needs part")]
mod gputime;

#[path = "../../../crates/solium/src/warp/gl.rs"]
#[allow(dead_code, reason = "the compositor's warp program")]
pub(crate) mod warp_gl;

#[path = "../../../crates/solium/src/pool.rs"]
#[allow(
    dead_code,
    unfulfilled_lint_expectations,
    reason = "the compositor's pool, of which these cases need part, and which expects some of it read only here"
)]
pub(crate) mod pool;

/// Every FX0 case, in order.
pub(crate) fn all(renderer: &mut GlesRenderer) -> Result<()> {
    gpu_timestamps(renderer)?;
    closed_outside_a_frame(renderer)?;
    no_wait_through_smithay(renderer)?;
    no_wait_through_raw_gl(renderer)?;
    warp_program_draws(renderer)?;
    pooled_target_through_the_carrier(renderer)?;
    a_warp_redrawn_under_partial_damage_blends_once(renderer)?;
    clipped_programs_cut_the_clients_corners(renderer)?;
    a_captured_panes_pixels_match_its_flat_draw(renderer)?;
    a_capture_is_the_picture_scanned_out(renderer)?;
    Ok(())
}

/// **Case 11b, second half: a region closed outside a frame resolves at the
/// first idle after its work is done.** The TTY's shape: `open` before a
/// frame and `close` after its `finish`, as `tty.rs` stamps an output around
/// `render_frame`; then the frame's fence waited on, as the kernel waits on
/// it before the flip, so the frame's work is done however slow the GPU
/// (iris at cold clocks); 10 ms for the flip; then one `idle`, as the vblank
/// handler calls it. The wait flushes nothing (`SyncPoint::wait`), so the
/// closing stamp reaches the GPU only if `close` sent it. Ten passes, and
/// every one must be in at that first idle, or the report waiting for it
/// goes as `unread` (`Timer::close`).
fn closed_outside_a_frame(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX0: a region closed outside a frame resolves at the first idle ===");
    let mut timer = gputime::Timer::new(renderer);
    let side = 1024;
    let mut target: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (side, side).into())
        .map_err(|err| anyhow!("a target for the timed draw: {err}"))?;
    let whole = Rectangle::from_size((side, side).into());
    let passes = 10_u64;
    let mut missing = Vec::new();
    for pass in 1..=passes {
        timer.begin_pass(renderer, pass);
        for _ in timer.take_resolved() {}
        let stamp = timer.open(renderer, gputime::Region::Output(0));
        let sync = {
            let mut framebuffer = renderer
                .bind(&mut target)
                .map_err(|err| anyhow!("binding: {err}"))?;
            let mut frame = renderer
                .render(&mut framebuffer, (side, side).into(), Transform::Normal)
                .map_err(|err| anyhow!("rendering: {err}"))?;
            for index in 0..50 {
                let shade = (index % 10) as f32 / 10.0;
                frame
                    .draw_solid(whole, &[whole], Color32F::new(shade, 0.2, 0.4, 1.0))
                    .map_err(|err| anyhow!("drawing: {err}"))?;
            }
            frame.finish().map_err(|err| anyhow!("finishing: {err}"))?
        };
        timer.close(renderer, stamp);
        // The kernel's wait before the flip, after the close as on the TTY.
        sync.wait()
            .map_err(|err| anyhow!("waiting for the frame's fence: {err}"))?;
        std::thread::sleep(std::time::Duration::from_millis(10));
        timer.idle(renderer);
        let resolved = timer
            .take_resolved()
            .any(|(each, gpu)| each == pass && matches!(gpu, gputime::Gpu::Ok(_)));
        if !resolved {
            missing.push(pass);
        }
    }
    if missing.is_empty() {
        println!("  {passes} of {passes} passes resolved at the first idle after their work");
        Ok(())
    } else {
        Err(anyhow!(
            "passes {missing:?} were not resolved at the first idle after their work: \
             a stamp made after a frame's finish is not flushed"
        ))
    }
}

/// The least GPU time 200 fills of 1024² can take: 200 Mpix at 2 Tpix/s,
/// several times the fill rate of any GPU there is. Two timestamps that do
/// not bracket the fills read a microsecond or two, and this is how case 11b
/// tells them apart (its control closes the region before the fills).
const LEAST_PLAUSIBLE_NS: u64 = 100_000;

/// **Case 11b: a pass's GPU time resolves, and is a plausible number.** 200
/// full-target fills into a 1024² texture, inside a frame, between two
/// timestamps: the timer must find the extension, load both entry points,
/// and resolve the pass within 20 polls of `idle`, 10 ms apart, with
/// `100 us <= ns < 1 s` ([`LEAST_PLAUSIBLE_NS`]): the stamps time the fills.
fn gpu_timestamps(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX0: GPU timestamps through GL_EXT_disjoint_timer_query ===");
    let mut timer = gputime::Timer::new(renderer);
    if !timer.supported() {
        return Err(anyhow!(
            "GL_EXT_disjoint_timer_query is not usable here, so gpu_us cannot be measured"
        ));
    }
    let side = 1024;
    let mut target: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (side, side).into())
        .map_err(|err| anyhow!("a target for the timed draw: {err}"))?;
    let whole = Rectangle::from_size((side, side).into());
    // One pass, drawn and finished once. Then only `idle` polls: it resolves
    // what is in without taking a slot, so pass 1's slot is never recycled
    // and its result cannot be dropped as late while a slow GPU (iris at cold
    // clocks) is still drawing it. Up to 20 polls 10 ms apart.
    timer.begin_pass(renderer, 1);
    {
        let mut framebuffer = renderer
            .bind(&mut target)
            .map_err(|err| anyhow!("binding: {err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, (side, side).into(), Transform::Normal)
            .map_err(|err| anyhow!("rendering: {err}"))?;
        let stamp = timer.open_in(&mut frame, gputime::Region::Capture);
        for index in 0..200 {
            let shade = (index % 10) as f32 / 10.0;
            frame
                .draw_solid(whole, &[whole], Color32F::new(shade, 0.2, 0.4, 1.0))
                .map_err(|err| anyhow!("drawing: {err}"))?;
        }
        timer.close_in(&mut frame, stamp);
        let _ = frame.finish().map_err(|err| anyhow!("finishing: {err}"))?;
    }
    let mut got = None;
    for _poll in 0..20 {
        timer.idle(renderer);
        for (resolved, gpu) in timer.take_resolved() {
            if resolved == 1 {
                got = Some(gpu);
            }
        }
        if got.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    match got {
        Some(gputime::Gpu::Ok(sample))
            if (LEAST_PLAUSIBLE_NS..1_000_000_000).contains(&sample.captures_ns) =>
        {
            println!(
                "  200 fills of 1024x1024 took {} us of GPU time",
                sample.captures_ns / 1_000
            );
            Ok(())
        }
        other => Err(anyhow!(
            "pass 1's GPU time did not resolve to a plausible number: {other:?}. \
             Under {LEAST_PLAUSIBLE_NS} ns means the two timestamps do not bracket \
             the fills drawn between them"
        )),
    }
}

/// The last fill's colour alternates per round, so a read that saw the
/// previous round, or an unfinished one, is told from a right one. White and
/// black read the same in either channel order.
fn shade(round: u32) -> ([f32; 3], u8) {
    if round % 2 == 0 {
        ([1.0, 1.0, 1.0], 255)
    } else {
        ([0.0, 0.0, 0.0], 0)
    }
}

/// 500 full-target fills of 1024², the last one `colour`, finished and the
/// fence **dropped unwaited**: what a capture with `SOLIUM_FENCE_WAIT=off` does.
fn draw_heavy(
    renderer: &mut GlesRenderer,
    source: &mut GlesTexture,
    colour: [f32; 3],
) -> Result<()> {
    let side = 1024;
    let whole = Rectangle::from_size((side, side).into());
    let mut framebuffer = renderer
        .bind(source)
        .map_err(|err| anyhow!("binding the capture: {err}"))?;
    let mut frame = renderer
        .render(&mut framebuffer, (side, side).into(), Transform::Normal)
        .map_err(|err| anyhow!("rendering the capture: {err}"))?;
    for _ in 0..499 {
        frame
            .draw_solid(whole, &[whole], Color32F::new(0.5, 0.5, 0.5, 1.0))
            .map_err(|err| anyhow!("{err}"))?;
    }
    frame
        .draw_solid(whole, &[whole], Color32F::new(colour[0], colour[1], colour[2], 1.0))
        .map_err(|err| anyhow!("{err}"))?;
    drop(frame.finish().map_err(|err| anyhow!("finishing the capture: {err}"))?);
    Ok(())
}

/// Read a texture back, after its own draw has been waited for.
fn read(renderer: &mut GlesRenderer, texture: &mut GlesTexture, side: i32) -> Result<Vec<u8>> {
    let framebuffer = renderer
        .bind(texture)
        .map_err(|err| anyhow!("binding to read: {err}"))?;
    let mapping = renderer
        .copy_framebuffer(&framebuffer, Rectangle::from_size((side, side).into()), Fourcc::Argb8888)
        .map_err(|err| anyhow!("copying: {err}"))?;
    drop(framebuffer);
    Ok(renderer
        .map_texture(&mapping)
        .map_err(|err| anyhow!("mapping: {err}"))?
        .to_vec())
}

/// Every colour byte is `value` (alpha is not looked at).
fn all_are(pixels: &[u8], value: u8) -> bool {
    pixels
        .chunks_exact(4)
        .all(|pixel| pixel[..3].iter().all(|byte| *byte == value))
}

/// **Case 11c: a capture sampled through smithay with no CPU wait reads the
/// finished picture**, a hundred times running, under load. The rounded
/// pass's route: `render_texture_from_to`, whose `wait_for_upload` waits on
/// the GPU (smithay `gles/mod.rs:2703`).
fn no_wait_through_smithay(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX0: a capture sampled with no CPU wait, through smithay ===");
    let mut source: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (1024, 1024).into())
        .map_err(|err| anyhow!("{err}"))?;
    let mut sink: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (64, 64).into())
        .map_err(|err| anyhow!("{err}"))?;
    for round in 0..100 {
        let (colour, byte) = shade(round);
        draw_heavy(renderer, &mut source, colour)?;
        {
            let mut framebuffer = renderer.bind(&mut sink).map_err(|err| anyhow!("{err}"))?;
            let mut frame = renderer
                .render(&mut framebuffer, (64, 64).into(), Transform::Normal)
                .map_err(|err| anyhow!("{err}"))?;
            frame
                .render_texture_from_to(
                    &source,
                    Rectangle::from_size((1024.0, 1024.0).into()),
                    Rectangle::from_size((64, 64).into()),
                    &[Rectangle::from_size((64, 64).into())],
                    &[],
                    Transform::Normal,
                    1.0,
                    None,
                    &[],
                )
                .map_err(|err| anyhow!("sampling the capture: {err}"))?;
            frame
                .finish()
                .map_err(|err| anyhow!("{err}"))?
                .wait()
                .map_err(|err| anyhow!("waiting for the sample: {err:?}"))?;
        }
        if !all_are(&read(renderer, &mut sink, 64)?, byte) {
            return Err(anyhow!(
                "round {round}: a capture sampled with no CPU wait read pixels it had not finished"
            ));
        }
    }
    println!("  100 rounds of 500 fills, sampled at once through smithay: every pixel right");
    Ok(())
}

const PLAIN_VERTEX: &str = "attribute vec2 position; varying vec2 uv; void main() { uv = position * 0.5 + 0.5; gl_Position = vec4(position, 0.0, 1.0); }\n";
const PLAIN_FRAGMENT: &str = "precision mediump float; uniform sampler2D tex; varying vec2 uv; void main() { gl_FragColor = texture2D(tex, uv); }\n";

/// Compile and link a two-stage program, and a vertex buffer holding one
/// full-target quad, as `warp.rs` keeps its vertices in a buffer of its own.
///
/// # Safety
/// A context is current (inside `with_context`).
unsafe fn plain_program(gl: &ffi::Gles2) -> Option<(ffi::types::GLuint, ffi::types::GLuint)> {
    unsafe {
        let stage = |kind, source: &str| {
            let shader = gl.CreateShader(kind);
            let length = i32::try_from(source.len()).unwrap_or(0);
            gl.ShaderSource(shader, 1, [source.as_ptr().cast()].as_ptr(), &raw const length);
            gl.CompileShader(shader);
            let mut done = 0;
            gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &raw mut done);
            (done != 0).then_some(shader)
        };
        let (vertex, fragment) = (
            stage(ffi::VERTEX_SHADER, PLAIN_VERTEX)?,
            stage(ffi::FRAGMENT_SHADER, PLAIN_FRAGMENT)?,
        );
        let program = gl.CreateProgram();
        gl.AttachShader(program, vertex);
        gl.AttachShader(program, fragment);
        gl.BindAttribLocation(program, 0, c"position".as_ptr().cast());
        gl.LinkProgram(program);
        let mut linked = 0;
        gl.GetProgramiv(program, ffi::LINK_STATUS, &raw mut linked);
        if linked == 0 {
            return None;
        }
        let quad: [f32; 12] = [
            -1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, 1.0,
        ];
        let mut buffer = 0;
        gl.GenBuffers(1, &raw mut buffer);
        gl.BindBuffer(ffi::ARRAY_BUFFER, buffer);
        gl.BufferData(
            ffi::ARRAY_BUFFER,
            std::mem::size_of_val(&quad) as isize,
            quad.as_ptr().cast(),
            ffi::STATIC_DRAW,
        );
        gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
        Some((program, buffer))
    }
}

/// **Case 11d: the same, sampled the way `warp.rs` samples**: the raw texture
/// name, through a program of its own inside `frame.with_context`, with no
/// `glWaitSync` anywhere. Only GL's single-context order makes this right.
fn no_wait_through_raw_gl(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX0: a capture sampled with no CPU wait, through raw GL as the warp does ===");
    let mut source: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (1024, 1024).into())
        .map_err(|err| anyhow!("{err}"))?;
    let mut sink: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (64, 64).into())
        .map_err(|err| anyhow!("{err}"))?;
    // SAFETY: `with_context` makes the context current for the call.
    let (program, buffer) = renderer
        .with_context(|gl| unsafe { plain_program(gl) })
        .map_err(|err| anyhow!("{err}"))?
        .ok_or_else(|| anyhow!("the plain sampling program did not build"))?;
    for round in 0..100 {
        let (colour, byte) = shade(round);
        draw_heavy(renderer, &mut source, colour)?;
        let texture = source.tex_id();
        {
            let mut framebuffer = renderer.bind(&mut sink).map_err(|err| anyhow!("{err}"))?;
            let mut frame = renderer
                .render(&mut framebuffer, (64, 64).into(), Transform::Normal)
                .map_err(|err| anyhow!("{err}"))?;
            // SAFETY: inside the frame's context; every name is this context's.
            frame
                .with_context(|gl| unsafe {
                    gl.UseProgram(program);
                    gl.ActiveTexture(ffi::TEXTURE0);
                    gl.BindTexture(ffi::TEXTURE_2D, texture);
                    gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
                    gl.Disable(ffi::BLEND);
                    gl.BindBuffer(ffi::ARRAY_BUFFER, buffer);
                    gl.EnableVertexAttribArray(0);
                    gl.VertexAttribDivisor(0, 0);
                    gl.VertexAttribPointer(0, 2, ffi::FLOAT, ffi::FALSE, 0, std::ptr::null());
                    gl.DrawArrays(ffi::TRIANGLES, 0, 6);
                    gl.DisableVertexAttribArray(0);
                    gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
                    gl.BindTexture(ffi::TEXTURE_2D, 0);
                    gl.UseProgram(0);
                })
                .map_err(|err| anyhow!("{err}"))?;
            frame
                .finish()
                .map_err(|err| anyhow!("{err}"))?
                .wait()
                .map_err(|err| anyhow!("{err:?}"))?;
        }
        if !all_are(&read(renderer, &mut sink, 64)?, byte) {
            return Err(anyhow!(
                "round {round}: a capture sampled through raw GL with no CPU wait read pixels it had not finished"
            ));
        }
    }
    println!("  100 rounds of 500 fills, sampled at once through raw GL: every pixel right");
    Ok(())
}

/// **The control: the same check with a reader on another display**, which no
/// GL order covers. A dmabuf is drawn the same way, its fence dropped, and read
/// at once through an independent EGL display (`join_readback`, readback.cpp).
/// Seeing a stale read even once proves 11c and 11d could see a race; never
/// seeing one is recorded, and then 11c and 11d are regression guards only.
pub(crate) fn cross_control(
    renderer: &mut GlesRenderer,
    gbm: &smithay::backend::allocator::gbm::GbmDevice<smithay::backend::drm::DrmDeviceFd>,
    node: &str,
) -> Result<()> {
    println!("\n=== FX0 control: the same draw read from another display, with no wait ===");
    let side = 1024;
    let target = super::target::allocate(gbm, side, side).map_err(|err| anyhow!("{err}"))?;
    let (fd, stride, modifier, fourcc) = target.as_ffi().map_err(|err| anyhow!("{err}"))?;
    let node_c = std::ffi::CString::new(node)?;
    let mut stale = 0;
    for round in 0..100 {
        let (colour, byte) = shade(round);
        let mut buffer = target.dmabuf.clone();
        {
            let whole = Rectangle::from_size((side, side).into());
            let mut framebuffer = renderer.bind(&mut buffer).map_err(|err| anyhow!("{err}"))?;
            let mut frame = renderer
                .render(&mut framebuffer, (side, side).into(), Transform::Normal)
                .map_err(|err| anyhow!("{err}"))?;
            for _ in 0..499 {
                frame
                    .draw_solid(whole, &[whole], Color32F::new(0.5, 0.5, 0.5, 1.0))
                    .map_err(|err| anyhow!("{err}"))?;
            }
            frame
                .draw_solid(whole, &[whole], Color32F::new(colour[0], colour[1], colour[2], 1.0))
                .map_err(|err| anyhow!("{err}"))?;
            drop(frame.finish().map_err(|err| anyhow!("{err}"))?);
        }
        let mut raw = vec![0_u8; usize::try_from(side * side * 4).unwrap_or(0)];
        // SAFETY: the fd and the layout are the buffer's own; `raw` is big enough.
        let rc = unsafe {
            super::join_readback(node_c.as_ptr(), fd, side, side, stride, modifier, fourcc, raw.as_mut_ptr())
        };
        if rc != 0 {
            return Err(anyhow!("the independent readback failed with rc={rc}"));
        }
        if !all_are(&raw, byte) {
            stale += 1;
        }
    }
    println!("  a reader on another display saw an unfinished picture in {stale} of 100 rounds");
    Ok(())
}

/// **Case 11e: the warp program compiles and draws its texture.** A 64² target,
/// a full-target mesh of two triangles over a solid texture: the interior is
/// the texture's colour. Nothing else in the gate compiles the warp's shaders.
fn warp_program_draws(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX0: the warp program compiles and draws ===");
    let side = 64;
    let solid: Vec<u8> = [32_u8, 160, 192, 255].repeat((side * side) as usize);
    let texture = renderer
        .import_memory(&solid, Fourcc::Abgr8888, (side, side).into(), false)
        .map_err(|err| anyhow!("{err}"))?;
    // SAFETY: `with_context` makes the context current.
    let program = renderer
        .with_context(|gl| unsafe { warp_gl::Program::compile(gl) })
        .map_err(|err| anyhow!("{err}"))?
        .map_err(|why| anyhow!("{why}"))?;
    let edge = side as f32;
    // x, y, u·q, v·q, q: two triangles over the whole target, q = 1.
    let vertices: Vec<f32> = [
        (0.0, 0.0, 0.0, 0.0),
        (edge, 0.0, 1.0, 0.0),
        (edge, edge, 1.0, 1.0),
        (0.0, 0.0, 0.0, 0.0),
        (edge, edge, 1.0, 1.0),
        (0.0, edge, 0.0, 1.0),
    ]
    .iter()
    .flat_map(|(x, y, u, v)| [*x, *y, *u, *v, 1.0])
    .collect();
    let mut target: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (side, side).into())
        .map_err(|err| anyhow!("{err}"))?;
    {
        let mut framebuffer = renderer.bind(&mut target).map_err(|err| anyhow!("{err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, (side, side).into(), Transform::Normal)
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .clear(Color32F::TRANSPARENT, &[Rectangle::from_size((side, side).into())])
            .map_err(|err| anyhow!("{err}"))?;
        let projection = *frame.projection();
        let name = texture.tex_id();
        // SAFETY: inside the frame's context; the program and texture are its.
        frame
            .with_context(|gl| unsafe { program.draw(gl, &projection, name, (&vertices).into(), 1.0, &[]) })
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let pixels = read(renderer, &mut target, side)?;
    let centre = ((side / 2) * side + side / 2) as usize * 4;
    let got = pixels.get(centre..centre + 3).map(<[u8]>::to_vec);
    if got.as_deref() != Some(&[192, 160, 32][..]) && got.as_deref() != Some(&[32, 160, 192][..]) {
        return Err(anyhow!("the warp drew {got:?} at the centre, not the texture"));
    }
    println!("  the warp program drew its texture");
    Ok(())
}

/// **Case 11f: a pooled target is drawn through its own framebuffer object,
/// in a frame opened on the carrier, and the carrier is untouched.** That
/// nothing between `render` and `finish` rebinds the draw framebuffer is what
/// the pool rests on. Painted again with nothing, the target reads back
/// transparent: `paint`'s clear reaches it too.
fn pooled_target_through_the_carrier(renderer: &mut GlesRenderer) -> Result<()> {
    use smithay::backend::renderer::element::{Id, Kind, solid::SolidColorRenderElement};
    use smithay::backend::renderer::utils::CommitCounter;
    println!("\n=== FX0: a pooled target drawn through its own framebuffer, on the carrier ===");
    let side = 64;
    let mut pool = pool::Pool::new(64 << 20);
    let target = pool
        .target(&mut pool::Gl(renderer), (side, side).into(), pool::Format::Rgba8)
        .ok_or_else(|| anyhow!("no pooled target"))?;
    let mut carrier = pool.carrier(renderer).ok_or_else(|| anyhow!("no carrier"))?;
    {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame = renderer
            .render(&mut bound, (1, 1).into(), Transform::Normal)
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .clear(Color32F::new(0.0, 0.0, 1.0, 1.0), &[Rectangle::from_size((1, 1).into())])
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame =
            pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
        let white = SolidColorRenderElement::new(
            Id::new(),
            Rectangle::from_size((side, side).into()),
            CommitCounter::default(),
            Color32F::new(1.0, 1.0, 1.0, 1.0),
            Kind::Unspecified,
        );
        pool::paint(&mut frame, (side, side).into(), &[white], 1.0)
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let mut drawn = target.texture().clone();
    if !all_are(&read(renderer, &mut drawn, side)?, 255) {
        return Err(anyhow!("the pooled target is not what was drawn into it"));
    }
    {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame =
            pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
        pool::paint::<SolidColorRenderElement>(&mut frame, (side, side).into(), &[], 1.0)
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    if !read(renderer, &mut drawn, side)?.iter().all(|byte| *byte == 0) {
        return Err(anyhow!("a pooled target painted with nothing is not transparent"));
    }
    // Blue is one full channel of three, in either byte order; white is three.
    let carried = read(renderer, &mut carrier, 1)?;
    let full = carried.iter().take(3).filter(|byte| **byte == 255).count();
    if full != 1 {
        return Err(anyhow!(
            "the carrier is no longer blue ({carried:?}): the draw went to the carrier, not the target"
        ));
    }
    drop(target);
    pool.sweep(renderer);
    println!(
        "  drawn through its own framebuffer, and cleared transparent; the carrier untouched; \
         the framebuffer deleted at the sweep"
    );
    Ok(())
}

/// **Case 11g: a warp redrawn under partial damage blends once.** A
/// translucent warp over the whole target, then the left half cleared and
/// drawn again under its scissor: a pixel in the right half is unchanged.
fn a_warp_redrawn_under_partial_damage_blends_once(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX0: a warp redrawn under partial damage blends once ===");
    let side = 64;
    let grey: Vec<u8> = [128_u8, 128, 128, 128].repeat((side * side) as usize);
    let texture = renderer
        .import_memory(&grey, Fourcc::Abgr8888, (side, side).into(), false)
        .map_err(|err| anyhow!("{err}"))?;
    // SAFETY: `with_context` makes the context current.
    let program = renderer
        .with_context(|gl| unsafe { warp_gl::Program::compile(gl) })
        .map_err(|err| anyhow!("{err}"))?
        .map_err(|why| anyhow!("{why}"))?;
    let edge = side as f32;
    let vertices: Vec<f32> = [
        (0.0, 0.0, 0.0, 0.0),
        (edge, 0.0, 1.0, 0.0),
        (edge, edge, 1.0, 1.0),
        (0.0, 0.0, 0.0, 0.0),
        (edge, edge, 1.0, 1.0),
        (0.0, edge, 0.0, 1.0),
    ]
    .iter()
    .flat_map(|(x, y, u, v)| [*x, *y, *u, *v, 1.0])
    .collect();
    let mut target: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (side, side).into())
        .map_err(|err| anyhow!("{err}"))?;
    let whole = Rectangle::from_size((side, side).into());
    let left = Rectangle::from_size((side / 2, side).into());
    for (clear, damage) in [(whole, None), (left, Some(left))] {
        let mut framebuffer = renderer.bind(&mut target).map_err(|err| anyhow!("{err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, (side, side).into(), Transform::Normal)
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .clear(Color32F::TRANSPARENT, &[clear])
            .map_err(|err| anyhow!("{err}"))?;
        let projection = *frame.projection();
        let name = texture.tex_id();
        let scissors: Vec<[i32; 4]> = damage
            .map(|rect| vec![warp_gl::scissor_box(&projection, [0, 0, side, side], rect)])
            .unwrap_or_default();
        // SAFETY: inside the frame's context.
        frame
            .with_context(|gl| unsafe {
                program.draw(gl, &projection, name, (&vertices).into(), 1.0, &scissors)
            })
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let pixels = read(renderer, &mut target, side)?;
    let right = (((side / 2) * side + side * 3 / 4) * 4) as usize;
    let alpha = pixels.get(right + 3).copied();
    if alpha != Some(128) {
        return Err(anyhow!(
            "a pixel outside the damage has alpha {alpha:?}, not 128: the warp was blended twice"
        ));
    }
    println!("  outside the damage, blended once");
    Ok(())
}

/// A 64² target cleared transparent, one draw into it through `draw`, and
/// the pixels read back once the draw is done. FX2's 12j draws through it too.
pub(crate) fn drawn_alone(
    renderer: &mut GlesRenderer,
    side: i32,
    draw: impl FnOnce(
        &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
    ) -> Result<(), smithay::backend::renderer::gles::GlesError>,
) -> Result<Vec<u8>> {
    let mut target: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (side, side).into())
        .map_err(|err| anyhow!("{err}"))?;
    {
        let mut framebuffer = renderer.bind(&mut target).map_err(|err| anyhow!("{err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, (side, side).into(), Transform::Normal)
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .clear(
                Color32F::TRANSPARENT,
                &[Rectangle::from_size((side, side).into())],
            )
            .map_err(|err| anyhow!("{err}"))?;
        draw(&mut frame).map_err(|err| anyhow!("drawing through the program: {err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    read(renderer, &mut target, side)
}

/// **Case 11h: the clipped-surface programs cut the client's corners, and
/// only the client's.** Both compile, in every variant smithay builds (three
/// texture defines, each with and without `DEBUG_FLAGS`; the pixel program
/// with and without it). Then, each into its own 64² target cleared
/// transparent, as one 64² client at radius 16: a root surface over the whole
/// client, in the ARGB and the XRGB variant (whose X byte is zero, so
/// `NO_ALPHA` must force it opaque), has its four corners cut and its centre
/// white; a 32² subsurface at the client's bottom-right quarter is cut at
/// (63, 63), the client's corner, and not at (32, 32), its own; a single-pixel
/// buffer drawn as a solid over the client is cut at (0, 0) and white at the
/// centre.
fn clipped_programs_cut_the_clients_corners(renderer: &mut GlesRenderer) -> Result<()> {
    use crate::uniforms::registration;
    use smithay::backend::renderer::gles::{Uniform, UniformValue};
    use solium_effects::fragment::{
        CLIPPED_SOLID, CLIPPED_SURFACE, COLOUR_UNIFORM, GEO_PX_UNIFORM, GEO_SIZE_UNIFORM,
        INPUT_TO_GEO_UNIFORM, RADIUS_UNIFORM,
    };
    println!("\n=== FX0: the clipped-surface programs cut the client's corners ===");
    let texture_program = renderer
        .compile_custom_texture_shader(CLIPPED_SURFACE, &registration(CLIPPED_SURFACE))
        .map_err(|err| anyhow!("CLIPPED_SURFACE did not compile in every variant: {err}"))?;
    let solid_program = renderer
        .compile_custom_pixel_shader(CLIPPED_SOLID, &registration(CLIPPED_SOLID))
        .map_err(|err| anyhow!("CLIPPED_SOLID did not compile in both variants: {err}"))?;

    let side = 64;
    // Column-major: v_coords 0..1 onto the client's 0..64.
    let root: [f32; 9] = [64.0, 0.0, 0.0, 0.0, 64.0, 0.0, 0.0, 0.0, 1.0];
    // v_coords 0..1 onto the client's 32..64, both axes.
    let subsurface: [f32; 9] = [32.0, 0.0, 0.0, 0.0, 32.0, 0.0, 32.0, 32.0, 1.0];
    let uniforms = |matrix: [f32; 9]| -> Vec<Uniform<'static>> {
        vec![
            Uniform::new(
                INPUT_TO_GEO_UNIFORM,
                UniformValue::Matrix3x3 {
                    matrices: vec![matrix],
                    transpose: false,
                },
            ),
            Uniform::new(GEO_SIZE_UNIFORM, (64.0_f32, 64.0_f32)),
            Uniform::new(RADIUS_UNIFORM, (16.0_f32, 16.0_f32, 16.0_f32, 16.0_f32)),
            Uniform::new(GEO_PX_UNIFORM, 1.0_f32),
        ]
    };
    let alpha_at = |pixels: &[u8], x: i32, y: i32| pixels[((y * side + x) * 4 + 3) as usize];
    let white_at = |pixels: &[u8], x: i32, y: i32| {
        let at = ((y * side + x) * 4) as usize;
        pixels.get(at..at + 4) == Some(&[255, 255, 255, 255][..])
    };

    for (what, fourcc, fourth) in [
        ("root surface", Fourcc::Argb8888, 255_u8),
        ("root surface, XRGB", Fourcc::Xrgb8888, 0_u8),
    ] {
        let picture = [255_u8, 255, 255, fourth].repeat((side * side) as usize);
        let surface = renderer
            .import_memory(&picture, fourcc, (side, side).into(), false)
            .map_err(|err| anyhow!("{err}"))?;
        let whole = Rectangle::from_size((side, side).into());
        let wanted = uniforms(root);
        let pixels = drawn_alone(renderer, side, |frame| {
            frame.render_texture_from_to(
                &surface,
                Rectangle::from_size((f64::from(side), f64::from(side)).into()),
                whole,
                &[whole],
                &[],
                Transform::Normal,
                1.0,
                Some(&texture_program),
                &wanted,
            )
        })?;
        for (x, y) in [(0, 0), (side - 1, 0), (0, side - 1), (side - 1, side - 1)] {
            let alpha = alpha_at(&pixels, x, y);
            if alpha != 0 {
                return Err(anyhow!(
                    "the {what}: the client's corner pixel ({x}, {y}) is at alpha {alpha}, not cut"
                ));
            }
        }
        if !white_at(&pixels, side / 2, side / 2) {
            return Err(anyhow!(
                "the {what}: the centre pixel (32, 32) is not opaque white"
            ));
        }
    }

    let quarter = side / 2;
    let picture = [255_u8; 4].repeat((quarter * quarter) as usize);
    let surface = renderer
        .import_memory(&picture, Fourcc::Argb8888, (quarter, quarter).into(), false)
        .map_err(|err| anyhow!("{err}"))?;
    let wanted = uniforms(subsurface);
    let pixels = drawn_alone(renderer, side, |frame| {
        frame.render_texture_from_to(
            &surface,
            Rectangle::from_size((f64::from(quarter), f64::from(quarter)).into()),
            Rectangle::new((quarter, quarter).into(), (quarter, quarter).into()),
            &[Rectangle::from_size((quarter, quarter).into())],
            &[],
            Transform::Normal,
            1.0,
            Some(&texture_program),
            &wanted,
        )
    })?;
    let alpha = alpha_at(&pixels, side - 1, side - 1);
    if alpha != 0 {
        return Err(anyhow!(
            "the subsurface: pixel (63, 63), the client's corner, is at alpha {alpha}, not cut"
        ));
    }
    if !white_at(&pixels, quarter, quarter) {
        return Err(anyhow!(
            "the subsurface: pixel (32, 32), its own corner and not the client's, was cut"
        ));
    }

    let mut wanted = uniforms(root);
    wanted.push(Uniform::new(
        COLOUR_UNIFORM,
        (1.0_f32, 1.0_f32, 1.0_f32, 1.0_f32),
    ));
    let pixels = drawn_alone(renderer, side, |frame| {
        frame.render_pixel_shader_to(
            &solid_program,
            Rectangle::from_size((f64::from(side), f64::from(side)).into()),
            Rectangle::from_size((side, side).into()),
            (side, side).into(),
            None,
            1.0,
            &wanted,
        )
    })?;
    let alpha = alpha_at(&pixels, 0, 0);
    if alpha != 0 {
        return Err(anyhow!(
            "the single-pixel buffer: pixel (0, 0) is at alpha {alpha}, not cut"
        ));
    }
    if !white_at(&pixels, side / 2, side / 2) {
        return Err(anyhow!(
            "the single-pixel buffer: the centre pixel (32, 32) is not opaque white"
        ));
    }
    println!(
        "  both compiled; a root surface (ARGB and XRGB), a subsurface and a single-pixel \
         buffer are cut at the client's corners, and the subsurface not at its own"
    );
    Ok(())
}

/// **Case 11i: `pool::paint` draws a captured pane's elements back to front,
/// so a smaller opaque client wins where it overlaps a larger opaque layer
/// behind it** -- issue #227's own request, a test that a captured pane's
/// pixels match its flat draw, on the GPU-backed path the old element-order
/// fallback left unchecked. Two solid elements, listed `[client, behind]`
/// exactly as `PANE_ORDER` lists them (`Piece::Client` before
/// `Piece::Layers(Depth::Behind)`, both topmost-first): `behind` covers the
/// whole target, `client` a quarter of it, each its own opaque colour.
/// Painted together through the real `pool::paint` -- not a bare array, as
/// `tests::a_topmost_first_list_is_painted_back_to_front` in `pool.rs`
/// already covers -- the composite's pixel inside the client's quarter must
/// match a flat, one-element `paint` of the client alone at that point, and
/// its pixel outside the quarter must match a flat `paint` of `behind`
/// alone. Compared against those flat draws rather than a literal colour
/// constant, because the renderer's own channel order is not this test's to
/// assume (case 11d already treats it as unknown).
fn a_captured_panes_pixels_match_its_flat_draw(renderer: &mut GlesRenderer) -> Result<()> {
    use smithay::backend::renderer::element::{Id, Kind, solid::SolidColorRenderElement};
    use smithay::backend::renderer::utils::CommitCounter;
    println!("\n=== FX0: a captured pane's pixels match its flat draw ===");
    let side = 64;
    let inside = (8_i32, 8_i32);
    let outside = (48_i32, 48_i32);
    let pixel_at = |pixels: &[u8], (x, y): (i32, i32)| -> [u8; 4] {
        let at = ((y * side + x) * 4) as usize;
        [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
    };

    let behind = SolidColorRenderElement::new(
        Id::new(),
        Rectangle::from_size((side, side).into()),
        CommitCounter::default(),
        Color32F::new(0.0, 1.0, 0.0, 1.0),
        Kind::Unspecified,
    );
    let client = SolidColorRenderElement::new(
        Id::new(),
        Rectangle::new((0, 0).into(), (side / 2, side / 2).into()),
        CommitCounter::default(),
        Color32F::new(1.0, 0.0, 0.0, 1.0),
        Kind::Unspecified,
    );

    let mut pool = pool::Pool::new(64 << 20);
    let target = pool
        .target(&mut pool::Gl(renderer), (side, side).into(), pool::Format::Rgba8)
        .ok_or_else(|| anyhow!("no pooled target"))?;
    let mut carrier = pool.carrier(renderer).ok_or_else(|| anyhow!("no carrier"))?;

    {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame =
            pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
        pool::paint(
            &mut frame,
            (side, side).into(),
            std::slice::from_ref(&client),
            1.0,
        )
        .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let mut drawn = target.texture().clone();
    let client_alone = read(renderer, &mut drawn, side)?;

    {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame =
            pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
        pool::paint(
            &mut frame,
            (side, side).into(),
            std::slice::from_ref(&behind),
            1.0,
        )
        .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let behind_alone = read(renderer, &mut drawn, side)?;

    let client_colour = pixel_at(&client_alone, inside);
    let behind_colour = pixel_at(&behind_alone, outside);
    if client_colour == behind_colour {
        return Err(anyhow!(
            "the two flat draws read back the same colour ({client_colour:?}): this renderer \
             cannot distinguish the two elements, so the comparison below would be vacuous"
        ));
    }

    {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame =
            pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
        // `client` first, `behind` last: `PANE_ORDER`'s own topmost-first
        // shape, the same list order a captured pane's own elements arrive in.
        pool::paint(&mut frame, (side, side).into(), &[client, behind], 1.0)
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let composite = read(renderer, &mut drawn, side)?;

    let overlap = pixel_at(&composite, inside);
    if overlap != client_colour {
        return Err(anyhow!(
            "the composite's pixel inside the client's quarter is {overlap:?}, not the \
             client's own flat colour {client_colour:?}: the client lost to `behind` where \
             they overlap (#227)"
        ));
    }
    let clear = pixel_at(&composite, outside);
    if clear != behind_colour {
        return Err(anyhow!(
            "the composite's pixel outside the client's quarter is {clear:?}, not `behind`'s \
             own flat colour {behind_colour:?}"
        ));
    }
    drop(target);
    pool.sweep(renderer);
    println!(
        "  the composite's pixels match each element's own flat draw: the client wins inside \
         its quarter, `behind` outside it"
    );
    Ok(())
}

/// **Case 11k: a capture is the picture the monitor scans out** (#398). A
/// monitor's frame goes to the screen through smithay's damage tracker; a
/// capture of it (`screencopy::fill`) and a nested monitor of several
/// (`offscreen::Screens::draw`) are drawn by hand through
/// `pool::paint_over`. The same elements, drawn both ways onto the same
/// background, must read back byte for byte the same: a gradient past every
/// edge of the target by a pad -- a backdrop effect's result padded by its
/// reach -- and a square across its bottom-right corner. And the hand-drawn
/// loop as it was, handing each element the target's own rectangle as its
/// damage, must not: that is the band a reach wide at the right and bottom
/// that captures lost, so this case can tell the two apart.
fn a_capture_is_the_picture_scanned_out(renderer: &mut GlesRenderer) -> Result<()> {
    use smithay::backend::renderer::damage::OutputDamageTracker;
    use smithay::backend::renderer::element::texture::TextureRenderElement;
    use smithay::backend::renderer::element::{Element as _, Id, Kind, RenderElement};
    use smithay::utils::Scale;
    println!("\n=== FX0: a capture is the picture the monitor scans out ===");
    let side = 64;
    let pad = 12;
    let background = Color32F::new(0.05, 0.05, 0.06, 1.0);

    let grown = side + 2 * pad;
    let mut gradient = Vec::with_capacity((grown * grown * 4) as usize);
    for y in 0..grown {
        for x in 0..grown {
            gradient.extend_from_slice(&[(x * 255 / grown) as u8, (y * 255 / grown) as u8, 128, 255]);
        }
    }
    let gradient = renderer
        .import_memory(&gradient, Fourcc::Abgr8888, (grown, grown).into(), false)
        .map_err(|err| anyhow!("{err}"))?;
    let square = renderer
        .import_memory(&[230_u8, 40, 20, 255].repeat(20 * 20), Fourcc::Abgr8888, (20, 20).into(), false)
        .map_err(|err| anyhow!("{err}"))?;
    let element = |texture: &GlesTexture, at: (i32, i32)| {
        TextureRenderElement::from_static_texture(
            Id::new(),
            renderer.context_id(),
            (f64::from(at.0), f64::from(at.1)),
            texture.clone(),
            1,
            Transform::Normal,
            None,
            None,
            None,
            None,
            Kind::Unspecified,
        )
    };
    // Topmost first, as `render::elements` lists them.
    let elements = [element(&square, (side - 10, side - 10)), element(&gradient, (-pad, -pad))];

    let mut scanned: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (side, side).into())
        .map_err(|err| anyhow!("{err}"))?;
    {
        let mut framebuffer = renderer.bind(&mut scanned).map_err(|err| anyhow!("{err}"))?;
        let mut tracker = OutputDamageTracker::new((side, side), 1.0, Transform::Normal);
        tracker
            .render_output(renderer, &mut framebuffer, 0, &elements, background)
            .map_err(|err| anyhow!("{err:?}"))?
            .sync
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let scanned = read(renderer, &mut scanned, side)?;

    let mut captured: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (side, side).into())
        .map_err(|err| anyhow!("{err}"))?;
    {
        let mut framebuffer = renderer.bind(&mut captured).map_err(|err| anyhow!("{err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, (side, side).into(), Transform::Normal)
            .map_err(|err| anyhow!("{err}"))?;
        pool::paint_over(&mut frame, (side, side).into(), background, &elements, 1.0)
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let captured = read(renderer, &mut captured, side)?;

    let mut before: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (side, side).into())
        .map_err(|err| anyhow!("{err}"))?;
    {
        let mut framebuffer = renderer.bind(&mut before).map_err(|err| anyhow!("{err}"))?;
        let mut frame = renderer
            .render(&mut framebuffer, (side, side).into(), Transform::Normal)
            .map_err(|err| anyhow!("{err}"))?;
        let whole = [Rectangle::from_size((side, side).into())];
        frame.clear(background, &whole).map_err(|err| anyhow!("{err}"))?;
        for each in elements.iter().rev() {
            RenderElement::<GlesRenderer>::draw(
                each,
                &mut frame,
                each.src(),
                each.geometry(Scale::from(1.0)),
                &whole,
                &[],
            )
            .map_err(|err| anyhow!("{err}"))?;
        }
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let before = read(renderer, &mut before, side)?;

    if let Some(at) = scanned.iter().zip(&captured).position(|(a, b)| a != b) {
        let pixel = (at / 4) as i32;
        return Err(anyhow!(
            "the capture differs from the scanned-out frame at ({}, {}): {:?} against {:?}",
            pixel % side,
            pixel / side,
            &captured[at - at % 4..at - at % 4 + 4],
            &scanned[at - at % 4..at - at % 4 + 4],
        ));
    }
    if before == scanned {
        return Err(anyhow!(
            "the old capture loop draws the scanned-out frame too: this case cannot tell them apart"
        ));
    }
    println!(
        "  {side}x{side}, an element {pad} px past every edge and one across the corner: the \
         capture is the scanned-out frame byte for byte, and the old loop is not"
    );
    Ok(())
}
