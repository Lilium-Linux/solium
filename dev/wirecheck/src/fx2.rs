//! FX2's GPU cases: what an effect program does on this driver, which no unit
//! test can reach. Run alone with `WIRECHECK_ONLY=fx2`, and after FX0's cases
//! in a full run. Each prints a `=== FX2:` heading.

use std::collections::HashMap;

use anyhow::{Result, anyhow};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture, ffi};
use smithay::backend::renderer::{Bind as _, ExportMem as _, ImportMem as _, Texture as _};
use smithay::utils::Rectangle;
use solium_effects::glsl::{self, Host, ParamKind, Signature};
use solium_effects::spec::Value;
use solium_effects::stage::{self, Binding, Depends, Format, Plan, Stage};

#[path = "../../../crates/solium/src/effect/gl.rs"]
#[allow(
    dead_code,
    reason = "the compositor's effect programs, of which these cases need part"
)]
pub(crate) mod gl;

/// The compositor's packed params, which `gl`'s `PixelUniforms` carries:
/// case 12j sets them.
#[path = "../../../crates/solium/src/effect/params.rs"]
#[allow(
    dead_code,
    reason = "the compositor's params, of which case 12j packs some and blends none"
)]
pub(crate) mod params;

/// `gl`'s `super::warp`: the warp's own GL, whose draw `draw_warp` shares,
/// as the compositor's `effect` module names it.
use crate::fx0::warp_gl as warp;

/// The compositor's executor, with `gl` and `pool` beside it as `super::`
/// (Ruling 2): cases 12d to 12g and 12q run plans through it.
#[path = "../../../crates/solium/src/effect/run.rs"]
#[allow(
    dead_code,
    unfulfilled_lint_expectations,
    reason = "the compositor's executor, of which these cases read what the compositor does not"
)]
pub(crate) mod run;

/// The compositor's effect element (Smithay and `solium_effects` only): case
/// 12h draws it, a crop included, which the compositor places from Task 44,
/// and FX3's 13b a memo's crop.
#[path = "../../../crates/solium/src/effect/element.rs"]
#[allow(
    dead_code,
    unfulfilled_lint_expectations,
    reason = "the compositor's effect element, of which case 12h draws the element and a crop the compositor does not place yet"
)]
pub(crate) mod element;

/// The compositor's crossfade element (Smithay and `solium_effects` only,
/// beside `element`): case 12k draws it.
#[path = "../../../crates/solium/src/effect/crossfade.rs"]
#[allow(
    dead_code,
    unfulfilled_lint_expectations,
    reason = "the compositor's crossfade element, of which case 12k draws the element"
)]
pub(crate) mod crossfade;

/// The compositor's pool, included once, by FX0's cases: case 12c probes
/// its formats, and the executor draws into its targets.
use crate::fx0::pool;

/// Every FX2 case, in order.
pub(crate) fn all(renderer: &mut GlesRenderer) -> Result<()> {
    a_typo_is_reported_at_its_own_line(renderer)?;
    introspection_agrees_with_the_signature(renderer)?;
    rgba16f_is_renderable_or_reported(renderer)?;
    an_identity_pass_returns_its_input(renderer)?;
    a_kawase_blur_matches_the_cpu(renderer)?;
    the_shipped_blur_matches_a_dual_kawase_reference(renderer)?;
    a_pass_reading_three_textures_samples_each(renderer)?;
    smithay_draws_as_before_after_a_run(renderer)?;
    a_withheld_program_is_pending(renderer)?;
    an_instance_keeps_its_targets_between_runs(renderer)?;
    a_state_is_rebuilt_only_when_its_depends_changes(renderer)?;
    a_held_instance_dropped_gives_its_targets_back(renderer)?;
    a_chain_feeds_each_links_result_to_the_next(renderer)?;
    nothing_is_allocated_while_a_result_is_drawn(renderer)?;
    a_result_is_cut_by_its_mask(renderer)?;
    a_crossfade_mixes_two_results_in_one_draw(renderer)?;
    a_warp_drawn_through_a_folders_frag(renderer)?;
    a_chain_with_room_draws_what_exact_targets_draw(renderer)?;
    the_genie_vert_lands_where_the_rust_genie_puts_it(renderer)?;
    Ok(())
}

fn signature() -> Signature {
    Signature {
        host: Host::Pass,
        params: vec![
            ("offset".to_owned(), ParamKind::Float),
            ("passes".to_owned(), ParamKind::Int),
            ("tint".to_owned(), ParamKind::Vec4),
        ],
        uses: vec!["sharp".to_owned()],
        known: vec!["sharp".to_owned(), "soft".to_owned()],
    }
}

fn compile(
    renderer: &mut GlesRenderer,
    user: &str,
) -> Result<std::result::Result<gl::Program, gl::Log>> {
    compile_sources(renderer, &glsl::assemble(&signature(), user))
}

fn compile_sources(
    renderer: &mut GlesRenderer,
    sources: &glsl::Sources,
) -> Result<std::result::Result<gl::Program, gl::Log>> {
    // SAFETY: `with_context` makes the context current for the compile.
    renderer
        .with_context(|context| unsafe {
            gl::Program::compile(context, glsl::PASS_VERTEX, sources.strings())
        })
        .map_err(|err| anyhow!("{err}"))
}

/// **Case 12a: a `.frag` with a typo is reported at its own line, on this
/// driver.** Line 3 of the user's string reads an undeclared name; the
/// driver's log, through `glsl::compile_log` and the driver's `#line` rule
/// read from its log of `glsl::line_probe` (as `GlCompiler::line_shift` reads
/// it), must say string 1, line 3. The case prints which rule the driver
/// follows: GLSL ES 1.00's, where the line after `#line 0 1` is 1, or GLSL ES
/// 3.00's, where it is 0 (NVIDIA's).
fn a_typo_is_reported_at_its_own_line(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: a .frag's error is reported at its own line ===");
    let probe = match compile_sources(renderer, &glsl::line_probe())? {
        Ok(_) => return Err(anyhow!("the line probe, reading an undeclared name, compiled")),
        Err(log) => log,
    };
    let shift = glsl::line_shift(&probe.text);
    let user =
        "vec4 sol_effect(vec2 uv) {\n    vec4 c = sol_tex(uv);\n    return c * not_declared_here;\n}\n";
    let log = match compile(renderer, user)? {
        Ok(_) => return Err(anyhow!("a .frag reading an undeclared name compiled")),
        Err(log) => log,
    };
    let found = glsl::compile_log(&log.text);
    if !found
        .iter()
        .any(|each| each.string == Some(1) && each.line.map(|line| line + shift) == Some(3))
    {
        return Err(anyhow!(
            "the log did not map to string 1, line 3 (line rule shift {shift}, probe log {:?}): {:?}\n{}",
            probe.text,
            found,
            log.text
        ));
    }
    println!(
        "  {}: string 1, line 3, by GLSL ES {}'s #line rule",
        log.text.lines().next().unwrap_or(""),
        if shift == 1 { "3.00" } else { "1.00" }
    );
    Ok(())
}

/// **Case 12b: the prelude compiles, and introspection agrees with the
/// signature**: every param the `.frag` reads is active with the type the
/// prelude declared it as.
fn introspection_agrees_with_the_signature(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: the prelude compiles, and its uniforms are what it declared ===");
    let user = "vec4 sol_effect(vec2 uv) {\n    return sol_sharp(uv) * p_offset * float(p_passes) + p_tint * sol_shape(uv) + sol_tex(uv);\n}\n";
    let program = compile(renderer, user)?
        .map_err(|log| anyhow!("the prelude did not compile ({}): {}", log.stage, log.text))?;
    for (name, kind) in [
        ("p_offset", ffi::FLOAT),
        ("p_passes", ffi::INT),
        ("p_tint", ffi::FLOAT_VEC4),
        ("sol_sharp_sampler", ffi::SAMPLER_2D),
        ("sol_tex_sampler", ffi::SAMPLER_2D),
    ] {
        let found = program.uniforms().iter().find(|(each, _, _)| each == name);
        if found.map(|(_, _, ty)| *ty) != Some(kind) {
            return Err(anyhow!("{name} is {found:?}, not GL type {kind:#x}"));
        }
    }
    // SAFETY: the context is current inside `with_context`.
    renderer
        .with_context(|context| unsafe { program.delete(context) })
        .map_err(|err| anyhow!("{err}"))?;
    println!("  float, int, vec4 and two samplers, as declared");
    Ok(())
}

/// **Case 12c: an `rgba16f` target is renderable here, or reported
/// unsupported**, and the probe agrees with a real draw: 0.5 cleared into a
/// 1×1 half-float target through the pool's own framebuffer reads back as
/// 0.5, which an 8-bit target could not hold exactly.
fn rgba16f_is_renderable_or_reported(renderer: &mut GlesRenderer) -> Result<()> {
    use smithay::backend::renderer::{Bind as _, Color32F, Frame as _};
    use smithay::utils::Rectangle;
    println!("\n=== FX2: rgba16f renders here, or is reported missing ===");
    let mut pool = pool::Pool::new(1 << 20);
    let formats = pool::formats(renderer, &mut pool);
    pool.sweep(renderer);
    if !formats.rgba16f {
        println!("  rgba16f: not renderable on this GPU; effects start at a fallback (Ruling 11)");
        return Ok(());
    }
    let target = pool
        .target(&mut pool::Gl(renderer), (1, 1).into(), pool::Format::Rgba16f)
        .ok_or_else(|| anyhow!("the probe said yes and no target came"))?;
    let mut carrier = pool.carrier(renderer).ok_or_else(|| anyhow!("no carrier"))?;
    {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame =
            pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
        frame
            .clear(Color32F::new(0.5, 0.5, 0.5, 0.5), &[Rectangle::from_size((1, 1).into())])
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let read = read_float(renderer, target.fbo())?;
    drop(target);
    pool.sweep(renderer);
    if read.iter().any(|channel| (channel - 0.5).abs() > 1e-3) {
        return Err(anyhow!("an rgba16f target cleared to 0.5 read back {read:?}"));
    }
    println!("  rgba16f: renderable, 0.5 reads back as {}", read[0]);
    Ok(())
}

/// One pixel of a float colour buffer, read as `RGBA`/`FLOAT`, which GLES 3
/// accepts for any floating-point framebuffer, through the target's own
/// framebuffer object.
fn read_float(renderer: &mut GlesRenderer, fbo: u32) -> Result<[f32; 4]> {
    let mut pixel = [0.0_f32; 4];
    // SAFETY: `with_context` makes the context current; the framebuffer was
    // made in it, and `pixel` holds the four floats one pixel reads as.
    let error = renderer
        .with_context(|gl| unsafe {
            gl.BindFramebuffer(ffi::FRAMEBUFFER, fbo);
            gl.ReadPixels(0, 0, 1, 1, ffi::RGBA, ffi::FLOAT, pixel.as_mut_ptr().cast());
            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
            gl.GetError()
        })
        .map_err(|err| anyhow!("{err}"))?;
    if error != ffi::NO_ERROR {
        return Err(anyhow!("reading the rgba16f target back failed: GL error {error:#x}"));
    }
    Ok(pixel)
}

/// A test effect folder of `crates/solium/tests/fixtures/effects/`, as its
/// description binds at the params given: its inputs, its stages and its
/// params, and its frags by file name.
pub(crate) struct Fixture {
    inputs: &'static [&'static str],
    stages: Vec<Stage>,
    params: Vec<(String, Value)>,
    frags: &'static [(&'static str, &'static str)],
}

fn pass(frag: &str, scale: f64, uses: &[&str]) -> Stage {
    Stage::Pass {
        frag: frag.to_owned(),
        scale,
        format: Format::Rgba8,
        uses: uses.iter().map(|name| (*name).to_owned()).collect(),
        input: None,
        per_part: false,
    }
}

/// `identity/`: one pass returning `sol_tex(uv)`.
fn identity() -> Fixture {
    Fixture {
        inputs: &["self"],
        stages: vec![pass("effect.frag", 1.0, &[])],
        params: Vec::new(),
        frags: &[(
            "effect.frag",
            include_str!("../../../crates/solium/tests/fixtures/effects/identity/effect.frag"),
        )],
    }
}

/// `kawase/` at `passes` and `offset`: \[16\] §3's dual Kawase, `passes`
/// down at half scale and as many up at twice.
fn kawase(passes: u32, offset: f64) -> Fixture {
    let mut stages: Vec<Stage> = (0..passes).map(|_| pass("down.frag", 0.5, &[])).collect();
    stages.extend((0..passes).map(|_| pass("up.frag", 2.0, &[])));
    Fixture {
        inputs: &["self"],
        stages,
        params: vec![
            ("offset".to_owned(), Value::Number(offset)),
            ("passes".to_owned(), Value::Int(i64::from(passes))),
        ],
        frags: &[
            (
                "down.frag",
                include_str!("../../../crates/solium/tests/fixtures/effects/kawase/down.frag"),
            ),
            (
                "up.frag",
                include_str!("../../../crates/solium/tests/fixtures/effects/kawase/up.frag"),
            ),
        ],
    }
}

/// The shipped `blur/` at `passes` and `offset`, as its `stages` make it
/// (no Lua here): `passes` down at half scale and as many up at twice, its
/// own frags, its input the backdrop.
pub(crate) fn shipped_blur(passes: u32, offset: f64) -> Fixture {
    let mut stages: Vec<Stage> = (0..passes).map(|_| pass("down.frag", 0.5, &[])).collect();
    stages.extend((0..passes).map(|_| pass("up.frag", 2.0, &[])));
    Fixture {
        inputs: &["backdrop"],
        stages,
        params: vec![
            ("offset".to_owned(), Value::Number(offset)),
            ("passes".to_owned(), Value::Int(i64::from(passes))),
        ],
        frags: &[
            (
                "down.frag",
                include_str!("../../../crates/solium/effects/blur/down.frag"),
            ),
            (
                "up.frag",
                include_str!("../../../crates/solium/effects/blur/up.frag"),
            ),
        ],
    }
}

/// The shipped `shade/` with `params` (the glass style's are its defaults),
/// as its description makes it (no Lua here): its one pass, its input the
/// part's shape alone. FX3's case 13j draws it.
pub(crate) fn shipped_shade(params: Vec<(String, Value)>) -> Fixture {
    Fixture {
        inputs: &["shape"],
        stages: vec![pass("shade.frag", 1.0, &[])],
        params,
        frags: &[(
            "shade.frag",
            include_str!("../../../crates/solium/effects/shade/shade.frag"),
        )],
    }
}

/// `three/`: a state drawing green, and one pass reading `self`'s red, the
/// state's green and the analytic shape's coverage as blue.
fn three() -> Fixture {
    Fixture {
        inputs: &["self", "shape", "state:a"],
        stages: vec![
            Stage::State {
                name: "a".to_owned(),
                format: Format::Rgba8,
                scale: 1.0,
                depends: Depends::Params,
                body: vec![pass("a.frag", 1.0, &[])],
            },
            pass("three.frag", 1.0, &["a", "shape"]),
        ],
        params: Vec::new(),
        frags: &[
            (
                "a.frag",
                include_str!("../../../crates/solium/tests/fixtures/effects/three/a.frag"),
            ),
            (
                "three.frag",
                include_str!("../../../crates/solium/tests/fixtures/effects/three/three.frag"),
            ),
        ],
    }
}

/// `state-count/`: a state `n`, made again only when the params move, whose
/// pass writes `fract(sol_time)` into red, and a pass returning the state.
fn state_count() -> Fixture {
    Fixture {
        inputs: &["self"],
        stages: vec![
            Stage::State {
                name: "n".to_owned(),
                format: Format::Rgba8,
                scale: 1.0,
                depends: Depends::Params,
                body: vec![pass("count.frag", 1.0, &[])],
            },
            pass("read.frag", 1.0, &["n"]),
        ],
        params: vec![("n".to_owned(), Value::Number(1.0))],
        frags: &[
            (
                "count.frag",
                include_str!("../../../crates/solium/tests/fixtures/effects/state-count/count.frag"),
            ),
            (
                "read.frag",
                include_str!("../../../crates/solium/tests/fixtures/effects/state-count/read.frag"),
            ),
        ],
    }
}

/// `tint/` at `amount`: one pass mixing the colour toward its alpha.
fn tint(amount: f64) -> Fixture {
    Fixture {
        inputs: &["self"],
        stages: vec![pass("effect.frag", 1.0, &[])],
        params: vec![("amount".to_owned(), Value::Number(amount))],
        frags: &[(
            "effect.frag",
            include_str!("../../../crates/solium/tests/fixtures/effects/tint/effect.frag"),
        )],
    }
}

/// A fixture flattened as the host flattens it, each step's key set as the
/// host sets it, and every program compiled through `gl::Program::compile`.
pub(crate) fn build(renderer: &mut GlesRenderer, fixture: Fixture) -> Result<(Plan, HashMap<u64, gl::Program>)> {
    let Fixture {
        inputs,
        stages,
        params,
        frags,
    } = fixture;
    let mut resolve = |_: &str, _: &[(String, Value)]| -> std::result::Result<Binding, String> {
        Ok(Binding {
            stages: stages.clone(),
            inputs: inputs.iter().map(|name| (*name).to_owned()).collect(),
            params: params.clone(),
        })
    };
    let mut plan = stage::flatten("fixture", &[], &mut resolve).map_err(|err| anyhow!("{err}"))?;
    let mut programs = HashMap::new();
    for step in plan
        .steps
        .iter_mut()
        .chain(plan.states.iter_mut().flat_map(|state| state.steps.iter_mut()))
    {
        let text = frags
            .iter()
            .find(|(name, _)| *name == step.frag)
            .map(|(_, text)| *text)
            .ok_or_else(|| anyhow!("no fixture frag {}", step.frag))?;
        let sources = glsl::assemble(&step.signature, text);
        step.key = sources.key(glsl::PASS_VERTEX);
        if !programs.contains_key(&step.key) {
            let program = compile_sources(renderer, &sources)?.map_err(|log| {
                anyhow!("{} did not compile ({}): {}", step.frag, log.stage, log.text)
            })?;
            programs.insert(step.key, program);
        }
    }
    Ok((plan, programs))
}

pub(crate) fn free(renderer: &mut GlesRenderer, programs: HashMap<u64, gl::Program>) -> Result<()> {
    // SAFETY: `with_context` makes the context current; every program was
    // made in it.
    renderer
        .with_context(|context| unsafe {
            for program in programs.values() {
                program.delete(context);
            }
        })
        .map_err(|err| anyhow!("{err}"))
}

/// The compiled programs as the host answers for them: a key not compiled is
/// pending.
pub(crate) fn lookup(programs: &HashMap<u64, gl::Program>, key: u64) -> run::Lookup<'_> {
    programs
        .get(&key)
        .map_or(run::Lookup::Pending, run::Lookup::Ready)
}

/// What a run reads when its one input fills the box: the whole box is the
/// part, square-cornered, at rest.
pub(crate) fn whole<'a>(
    size: (usize, usize),
    textures: &'a [(&'a str, GlesTexture, run::BoxMap)],
) -> run::Inputs<'a> {
    run::Inputs {
        padded: (
            u32::try_from(size.0).unwrap_or(1),
            u32::try_from(size.1).unwrap_or(1),
        ),
        content: [0.0, 0.0, 1.0, 1.0],
        textures,
        radii: [0.0; 4],
        smoothing: 0.0,
        time: 0.0,
        transition: run::Transition::default(),
        clamp_first: false,
        room: false,
    }
}

/// One run on a carrier bound for it, as `prepare` binds one, its result
/// waited for so it can be read back; its states keyed on nothing moving.
pub(crate) fn run_once<'p>(
    renderer: &mut GlesRenderer,
    pool: &mut pool::Pool,
    programs: &dyn Fn(u64) -> run::Lookup<'p>,
    plan: &Plan,
    held: &mut run::Held,
    inputs: &run::Inputs<'_>,
) -> Result<run::Outcome> {
    run_keyed(renderer, pool, programs, plan, held, inputs, &run::Keys::default())
}

/// [`run_once`] with the keys its states are kept on.
fn run_keyed<'p>(
    renderer: &mut GlesRenderer,
    pool: &mut pool::Pool,
    programs: &dyn Fn(u64) -> run::Lookup<'p>,
    plan: &Plan,
    held: &mut run::Held,
    inputs: &run::Inputs<'_>,
    keys: &run::Keys,
) -> Result<run::Outcome> {
    let formats = Some(pool::probe_formats(renderer));
    let mut carrier = pool.carrier(renderer).ok_or_else(|| anyhow!("no carrier"))?;
    let outcome = {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        run::run(renderer, &mut bound, pool, programs, formats, plan, held, inputs, keys)
    };
    if let run::Outcome::Done(_, _, sync) = &outcome {
        sync.wait().map_err(|err| anyhow!("{err:?}"))?;
    }
    Ok(outcome)
}

/// A picture of `size`, every pixel `pixel(x, y)` as RGBA bytes, top row
/// first, uploaded as a texture: the texture and its bytes.
pub(crate) fn upload(
    renderer: &mut GlesRenderer,
    size: (usize, usize),
    pixel: impl Fn(usize, usize) -> [u8; 4],
) -> Result<(GlesTexture, Vec<u8>)> {
    let mut bytes = Vec::with_capacity(size.0 * size.1 * 4);
    for y in 0..size.1 {
        for x in 0..size.0 {
            bytes.extend(pixel(x, y));
        }
    }
    let side = |n: usize| i32::try_from(n).unwrap_or(1);
    let texture = renderer
        .import_memory(&bytes, Fourcc::Abgr8888, (side(size.0), side(size.1)).into(), false)
        .map_err(|err| anyhow!("uploading: {err}"))?;
    Ok((texture, bytes))
}

/// A texture read back as RGBA bytes, its first row first.
pub(crate) fn read_rgba(renderer: &mut GlesRenderer, texture: &GlesTexture) -> Result<Vec<u8>> {
    let mut texture = texture.clone();
    let region = Rectangle::from_size(texture.size());
    let framebuffer = renderer
        .bind(&mut texture)
        .map_err(|err| anyhow!("binding to read: {err}"))?;
    let mapping = renderer
        .copy_framebuffer(&framebuffer, region, Fourcc::Abgr8888)
        .map_err(|err| anyhow!("copying: {err}"))?;
    drop(framebuffer);
    Ok(renderer
        .map_texture(&mapping)
        .map_err(|err| anyhow!("mapping: {err}"))?
        .to_vec())
}

/// The first pixel where two pictures of `width` differ: where, and each one's.
fn first_difference(got: &[u8], want: &[u8], width: usize) -> Option<((usize, usize), Vec<u8>, Vec<u8>)> {
    let at = got
        .chunks_exact(4)
        .zip(want.chunks_exact(4))
        .position(|(a, b)| a != b)
        .or_else(|| (got.len() != want.len()).then_some(got.len().min(want.len()) / 4))?;
    let pixel = |bytes: &[u8]| bytes.get(at * 4..at * 4 + 4).map(<[u8]>::to_vec).unwrap_or_default();
    Some(((at % width, at / width), pixel(got), pixel(want)))
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// 12d's and 12q's input: 64×32, the top-left quadrant red, the rest blue.
fn quadrant(renderer: &mut GlesRenderer) -> Result<(GlesTexture, Vec<u8>, (usize, usize))> {
    let size = (64, 32);
    let (texture, bytes) = upload(renderer, size, |x, y| {
        if x < size.0 / 2 && y < size.1 / 2 { RED } else { BLUE }
    })?;
    Ok((texture, bytes, size))
}

/// **Case 12d: an identity pass returns its input byte for byte, top row
/// first.** The `identity` fixture over a 64×32 picture whose top-left
/// quadrant is red: the result, read back, is the input, so `uv` (0, 0) is
/// the top-left of a texture that stores its top row first, in what a pass
/// reads and in what it writes (Ruling 6).
fn an_identity_pass_returns_its_input(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: an identity pass returns its input byte for byte, top row first ===");
    let (input, bytes, size) = quadrant(renderer)?;
    let (plan, programs) = build(renderer, identity())?;
    let mut pool = pool::Pool::new(0);
    let mut held = run::Held::default();
    let textures = [("self", input, run::BoxMap::WHOLE)];
    let outcome = run_once(
        renderer,
        &mut pool,
        &|key| lookup(&programs, key),
        &plan,
        &mut held,
        &whole(size, &textures),
    )?;
    let run::Outcome::Done(result, _, _) = outcome else {
        return Err(anyhow!("the identity run came to {outcome:?}"));
    };
    let read = read_rgba(renderer, &result)?;
    if let Some(((x, y), got, want)) = first_difference(&read, &bytes, size.0) {
        let red = read
            .chunks_exact(4)
            .position(|pixel| pixel == RED)
            .map(|at| (at % size.0, at / size.0));
        return Err(anyhow!(
            "the identity pass moved or changed its input: {got:?} at ({x}, {y}), not {want:?}; the first red is at {red:?}"
        ));
    }
    drop(result);
    held.release(&mut pool);
    pool.sweep(renderer);
    free(renderer, programs)?;
    println!("  64×32 through one pass: every byte where it was, the red quadrant top-left");
    Ok(())
}

/// One picture on the CPU, each channel 0 to 255, top row first.
pub(crate) struct Cpu {
    pub(crate) size: (usize, usize),
    pub(crate) pixels: Vec<[f64; 4]>,
}

impl Cpu {
    /// `sol_tex(uv)`: clamped half a texel inside the edge, as `run`
    /// clamps it (`run::clamp_rect`), then read as `GL_LINEAR` reads it.
    #[expect(clippy::cast_precision_loss, reason = "a texture side")]
    fn sample(&self, uv: [f64; 2]) -> [f64; 4] {
        let (w, h) = (self.size.0 as f64, self.size.1 as f64);
        let u = uv[0].clamp(0.5 / w, 1.0 - 0.5 / w) * w - 0.5;
        let v = uv[1].clamp(0.5 / h, 1.0 - 0.5 / h) * h - 0.5;
        let (x0, y0) = (u.floor(), v.floor());
        let (fx, fy) = (u - x0, v - y0);
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a texel index, 0 or more")]
        let at = |x: f64, y: f64| {
            let (x, y) = ((x as usize).min(self.size.0 - 1), (y as usize).min(self.size.1 - 1));
            self.pixels[y * self.size.0 + x]
        };
        let (a, b, c, d) = (at(x0, y0), at(x0 + 1.0, y0), at(x0, y0 + 1.0), at(x0 + 1.0, y0 + 1.0));
        std::array::from_fn(|k| {
            (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy
        })
    }

    /// One Kawase pass, `down.frag` or `up.frag` (the fixture's and blur's), into `size`,
    /// each channel rounded to a byte as an `rgba8` target stores it.
    #[expect(clippy::cast_precision_loss, reason = "a texture side")]
    fn kawase(&self, up: bool, offset: f64, size: (usize, usize)) -> Cpu {
        let texel = [1.0 / self.size.0 as f64, 1.0 / self.size.1 as f64];
        let h = [texel[0] * 0.5 * offset, texel[1] * 0.5 * offset];
        let mut pixels = Vec::with_capacity(size.0 * size.1);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let uv = [(x as f64 + 0.5) / size.0 as f64, (y as f64 + 0.5) / size.1 as f64];
                let s = |dx: f64, dy: f64| self.sample([uv[0] + dx, uv[1] + dy]);
                let taps: Vec<([f64; 4], f64)> = if up {
                    vec![
                        (s(-2.0 * h[0], 0.0), 1.0),
                        (s(2.0 * h[0], 0.0), 1.0),
                        (s(0.0, -2.0 * h[1]), 1.0),
                        (s(0.0, 2.0 * h[1]), 1.0),
                        (s(h[0], h[1]), 2.0),
                        (s(-h[0], -h[1]), 2.0),
                        (s(h[0], -h[1]), 2.0),
                        (s(-h[0], h[1]), 2.0),
                    ]
                } else {
                    vec![
                        (s(0.0, 0.0), 4.0),
                        (s(-h[0], -h[1]), 1.0),
                        (s(h[0], h[1]), 1.0),
                        (s(h[0], -h[1]), 1.0),
                        (s(-h[0], h[1]), 1.0),
                    ]
                };
                let total: f64 = taps.iter().map(|(_, weight)| weight).sum();
                pixels.push(std::array::from_fn(|k| {
                    (taps.iter().map(|(tap, weight)| tap[k] * weight).sum::<f64>() / total)
                        .round()
                        .clamp(0.0, 255.0)
                }));
            }
        }
        Cpu { size, pixels }
    }
}

/// A dual Kawase on the CPU over `bytes` (RGBA, top row first, `size`): one
/// [`Cpu::kawase`] for each of `plan`'s steps, `up.frag` up and any other
/// down, at the size `Plan::sizes` gives that step for `size`. 12e's and
/// 12i's reference, and FX3's 13a's over a whole monitor.
pub(crate) fn cpu_kawase(plan: &Plan, bytes: &[u8], size: (usize, usize), offset: f64) -> Cpu {
    let side = |n: usize| u32::try_from(n).unwrap_or(1);
    let (sizes, _) = plan.sizes((side(size.0), side(size.1)));
    let mut cpu = Cpu {
        size,
        pixels: bytes
            .chunks_exact(4)
            .map(|pixel| std::array::from_fn(|k| f64::from(pixel[k])))
            .collect(),
    };
    for (step, size) in plan.steps.iter().zip(&sizes) {
        let size = (
            usize::try_from(size.0).unwrap_or(1),
            usize::try_from(size.1).unwrap_or(1),
        );
        cpu = cpu.kawase(step.frag == "up.frag", offset, size);
    }
    cpu
}

/// **Case 12e: a dual Kawase built from `pass` matches a CPU reference
/// within ±1.** The `kawase` fixture at `passes = 2, offset = 2` over a
/// 257×129 checkerboard of 8-pixel squares, 0 and 255 at a different phase
/// in each channel: sizes from `Plan::sizes` (129×65, 65×33, back to 129×65
/// and 257×129), `sol_texel` one texel of each pass's input, bilinear reads
/// clamped at the edge, every channel within 1 of the CPU's.
fn a_kawase_blur_matches_the_cpu(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: a dual Kawase built from pass matches a CPU reference within one ===");
    let (off, (x, y)) = kawase_against_the_cpu(renderer, kawase(2, 2.0), 2.0)?;
    if off > 1.0 {
        return Err(anyhow!(
            "the kawase blur differs from the CPU reference by {off} at ({x}, {y})"
        ));
    }
    println!("  two down and two up over 257×129: at most {off} from the CPU's, at ({x}, {y})");
    Ok(())
}

/// **Case 12i: the shipped blur matches a dual Kawase reference within
/// one.** `crates/solium/effects/blur/`'s own `down.frag` and `up.frag`, in
/// the plan its `stages` make at `passes = 3, offset = 3` (three down at
/// half scale, three up at twice), over 12e's checkerboard and against 12e's
/// CPU reference at the same params: sizes 129×65, 65×33, 33×17 and back to
/// 257×129, every channel within 1. Its input is the backdrop, as the
/// folder declares it, which the run reads by that name.
fn the_shipped_blur_matches_a_dual_kawase_reference(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: the shipped blur matches a dual Kawase reference within one ===");
    let (off, (x, y)) = kawase_against_the_cpu(renderer, shipped_blur(3, 3.0), 3.0)?;
    if off > 1.0 {
        return Err(anyhow!(
            "the shipped blur differs from the CPU reference by {off} at ({x}, {y})"
        ));
    }
    println!("  three down and three up over 257×129: at most {off} from the CPU's, at ({x}, {y})");
    Ok(())
}

/// 12e's and 12i's harness: `fixture`, a dual Kawase at `offset`, run once
/// over a 257×129 checkerboard of 8-pixel squares, 0 and 255 at a different
/// phase in each channel, its one input bound under the plan's first input's
/// name; and [`Cpu::kawase`] over the same picture, pass for pass at the
/// plan's sizes. The worst channel's difference and where it is.
fn kawase_against_the_cpu(
    renderer: &mut GlesRenderer,
    fixture: Fixture,
    offset: f64,
) -> Result<(f64, (usize, usize))> {
    let size = (257, 129);
    let phases: [(usize, usize); 4] = [(0, 0), (3, 5), (5, 2), (2, 7)];
    let checker = |x: usize, y: usize| -> [u8; 4] {
        std::array::from_fn(|k| {
            let (px, py) = phases[k];
            if ((x + px) / 8 + (y + py) / 8) % 2 == 0 { 255 } else { 0 }
        })
    };
    let (input, bytes) = upload(renderer, size, checker)?;
    let (plan, programs) = build(renderer, fixture)?;
    let cpu = cpu_kawase(&plan, &bytes, size, offset);
    if cpu.size != size {
        return Err(anyhow!("the plan came back to {:?}, not {size:?}", cpu.size));
    }
    let mut pool = pool::Pool::new(0);
    let mut held = run::Held::default();
    let textures = [(plan.first_input.as_str(), input, run::BoxMap::WHOLE)];
    let outcome = run_once(
        renderer,
        &mut pool,
        &|key| lookup(&programs, key),
        &plan,
        &mut held,
        &whole(size, &textures),
    )?;
    let run::Outcome::Done(result, _, _) = outcome else {
        return Err(anyhow!("the kawase run came to {outcome:?}"));
    };
    if result.size() != (257, 129).into() {
        return Err(anyhow!("the kawase result is {:?}, not 257×129", result.size()));
    }
    let read = read_rgba(renderer, &result)?;
    let mut worst = (0.0_f64, (0, 0));
    for (at, (got, want)) in read.chunks_exact(4).zip(&cpu.pixels).enumerate() {
        for k in 0..4 {
            let off = (f64::from(got[k]) - want[k]).abs();
            if off > worst.0 {
                worst = (off, (at % size.0, at / size.0));
            }
        }
    }
    drop(result);
    held.release(&mut pool);
    pool.sweep(renderer);
    free(renderer, programs)?;
    Ok(worst)
}

/// **Case 12f: a pass reading three textures samples each.** The `three`
/// fixture over a solid red 16×16 `self`: a state draws green, and one pass
/// reads `self` on unit 0, the state on unit 1 and the analytic shape, which
/// covers the whole box; its centre is white.
fn a_pass_reading_three_textures_samples_each(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: a pass reading three textures samples each ===");
    let size = (16, 16);
    let (input, _) = upload(renderer, size, |_, _| RED)?;
    let (plan, programs) = build(renderer, three())?;
    let mut pool = pool::Pool::new(0);
    let mut held = run::Held::default();
    let textures = [("self", input, run::BoxMap::WHOLE)];
    let outcome = run_once(
        renderer,
        &mut pool,
        &|key| lookup(&programs, key),
        &plan,
        &mut held,
        &whole(size, &textures),
    )?;
    let run::Outcome::Done(result, _, _) = outcome else {
        return Err(anyhow!("the three-texture run came to {outcome:?}"));
    };
    let read = read_rgba(renderer, &result)?;
    drop(result);
    held.release(&mut pool);
    pool.sweep(renderer);
    free(renderer, programs)?;
    let centre = (8 * size.0 + 8) * 4;
    let got = read.get(centre..centre + 3).map(<[u8]>::to_vec).unwrap_or_default();
    if got != [255, 255, 255] {
        return Err(anyhow!("a pass reading three textures got {got:?}"));
    }
    println!("  self's red, the state's green and the shape's blue, all at the centre");
    Ok(())
}

/// Smithay's own draw of a solid colour into a 32×32 pooled target, through
/// `pool::paint`, as captures draw: the bytes it leaves.
fn smithay_solid(
    renderer: &mut GlesRenderer,
    pool: &mut pool::Pool,
    colour: smithay::backend::renderer::Color32F,
) -> Result<Vec<u8>> {
    use smithay::backend::renderer::element::{Id, Kind, solid::SolidColorRenderElement};
    use smithay::backend::renderer::utils::CommitCounter;
    use smithay::backend::renderer::Frame as _;
    let side = 32;
    let target = pool
        .target(&mut pool::Gl(renderer), (side, side).into(), pool::Format::Rgba8)
        .ok_or_else(|| anyhow!("no pooled target"))?;
    let mut carrier = pool.carrier(renderer).ok_or_else(|| anyhow!("no carrier"))?;
    {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame =
            pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
        let solid = SolidColorRenderElement::new(
            Id::new(),
            Rectangle::from_size((side, side).into()),
            CommitCounter::default(),
            colour,
            Kind::Unspecified,
        );
        pool::paint(&mut frame, (side, side).into(), &[solid], 1.0)
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let read = read_rgba(renderer, target.texture())?;
    drop(target);
    pool.sweep(renderer);
    Ok(read)
}

/// What smithay leaves for whatever draws next, at its worst for a pass: a
/// divisor of 1 on attribute 0, as smithay's own per-instance attribute
/// carries wherever the driver put it.
fn leave_a_divisor_on_attribute_0(renderer: &mut GlesRenderer) -> Result<()> {
    // SAFETY: `with_context` makes the context current.
    renderer
        .with_context(|context| unsafe { context.VertexAttribDivisor(0, 1) })
        .map_err(|err| anyhow!("{err}"))
}

/// The executor's draw of one `sol_tex` pass with its divisor line left out:
/// 12g's control. A scratch copy of `run::Draw::draw`, cut to what the
/// `identity` fixture reads.
///
/// # Safety
/// Inside a frame's own context, with the program and texture its.
unsafe fn draw_without_divisor_reset(
    context: &ffi::Gles2,
    program: &gl::Program,
    texture: ffi::types::GLuint,
) {
    const QUAD: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
    // SAFETY: the caller's contract.
    unsafe {
        context.Disable(ffi::BLEND);
        context.UseProgram(program.id);
        context.ActiveTexture(ffi::TEXTURE0);
        context.BindTexture(ffi::TEXTURE_2D, texture);
        let linear = i32::try_from(ffi::LINEAR).unwrap_or_default();
        let edge = i32::try_from(ffi::CLAMP_TO_EDGE).unwrap_or_default();
        context.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, linear);
        context.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, linear);
        context.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, edge);
        context.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, edge);
        if let Some(location) = program.location("sol_tex_sampler") {
            context.Uniform1i(location, 0);
        }
        for name in ["sol_tex_box", "sol_tex_clamp"] {
            if let Some(location) = program.location(name) {
                context.Uniform4f(location, 0.0, 0.0, 1.0, 1.0);
            }
        }
        context.BindBuffer(ffi::ARRAY_BUFFER, program.buffer);
        context.BufferData(
            ffi::ARRAY_BUFFER,
            isize::try_from(std::mem::size_of_val(&QUAD)).unwrap_or_default(),
            QUAD.as_ptr().cast(),
            ffi::STREAM_DRAW,
        );
        context.EnableVertexAttribArray(0);
        context.VertexAttribPointer(0, 2, ffi::FLOAT, ffi::FALSE, 0, std::ptr::null());
        // `run::Draw::draw` resets attribute 0's divisor here.
        context.DrawArrays(ffi::TRIANGLE_STRIP, 0, 4);
        context.DisableVertexAttribArray(0);
        context.BindBuffer(ffi::ARRAY_BUFFER, 0);
        context.BindTexture(ffi::TEXTURE_2D, 0);
        context.UseProgram(0);
        context.Enable(ffi::BLEND);
    }
}

/// **Case 12g: after a run, smithay draws as before; and a run after smithay
/// draws right.** A solid drawn by smithay through `pool::paint` after a run
/// of the `kawase` plan is byte for byte the solid it drew before any run.
/// Then smithay draws, attribute 0 is left with a divisor of 1 (what smithay's
/// per-instance attribute carries, wherever the driver put it), and the
/// `identity` plan still returns its input; its control, the same pass drawn
/// with the divisor line left out, must come out wrong, or the case proves
/// nothing.
fn smithay_draws_as_before_after_a_run(renderer: &mut GlesRenderer) -> Result<()> {
    use smithay::backend::renderer::{Color32F, Frame as _};
    println!("\n=== FX2: after a run smithay draws as before, and a run after smithay draws right ===");
    let colour = Color32F::new(0.25, 0.5, 0.75, 1.0);
    let mut pool = pool::Pool::new(0);
    let before = smithay_solid(renderer, &mut pool, colour)?;
    if before.chunks_exact(4).any(|pixel| pixel != before.get(..4).unwrap_or_default()) {
        return Err(anyhow!("smithay's own solid is not one colour: {:?}", before.get(..8)));
    }
    let (plan, programs) = build(renderer, kawase(2, 2.0))?;
    let (checker, _) = upload(renderer, (257, 129), |x, y| if (x / 8 + y / 8) % 2 == 0 { RED } else { BLUE })?;
    let mut held = run::Held::default();
    let textures = [("self", checker, run::BoxMap::WHOLE)];
    let outcome = run_once(
        renderer,
        &mut pool,
        &|key| lookup(&programs, key),
        &plan,
        &mut held,
        &whole((257, 129), &textures),
    )?;
    if !matches!(outcome, run::Outcome::Done(..)) {
        return Err(anyhow!("the kawase run came to {outcome:?}"));
    }
    drop(outcome);
    held.release(&mut pool);
    free(renderer, programs)?;
    let after = smithay_solid(renderer, &mut pool, colour)?;
    if let Some(((x, y), got, want)) = first_difference(&after, &before, 32) {
        return Err(anyhow!(
            "smithay's solid after a run is {got:?} at ({x}, {y}), not {want:?}"
        ));
    }
    // A run after smithay, attribute 0 left per instance.
    let (input, bytes, size) = quadrant(renderer)?;
    let (plan, programs) = build(renderer, identity())?;
    smithay_solid(renderer, &mut pool, colour)?;
    leave_a_divisor_on_attribute_0(renderer)?;
    let mut held = run::Held::default();
    let textures = [("self", input.clone(), run::BoxMap::WHOLE)];
    let outcome = run_once(
        renderer,
        &mut pool,
        &|key| lookup(&programs, key),
        &plan,
        &mut held,
        &whole(size, &textures),
    )?;
    let run::Outcome::Done(result, _, _) = outcome else {
        return Err(anyhow!("the identity run after smithay came to {outcome:?}"));
    };
    if let Some(((x, y), got, want)) = first_difference(&read_rgba(renderer, &result)?, &bytes, size.0) {
        return Err(anyhow!(
            "a run after smithay drew {got:?} at ({x}, {y}), not {want:?}"
        ));
    }
    drop(result);
    held.release(&mut pool);
    // The control: the same pass, its divisor line left out, attribute 0
    // left per instance inside the frame, after the clear, since smithay's
    // clear is a solid draw that sets its own divisors.
    let program = plan
        .steps
        .first()
        .and_then(|step| programs.get(&step.key))
        .ok_or_else(|| anyhow!("no identity program"))?;
    let target = pool
        .target(&mut pool::Gl(renderer), (64, 32).into(), pool::Format::Rgba8)
        .ok_or_else(|| anyhow!("no pooled target"))?;
    let mut carrier = pool.carrier(renderer).ok_or_else(|| anyhow!("no carrier"))?;
    {
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame =
            pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
        frame
            .clear(Color32F::TRANSPARENT, &[Rectangle::from_size((64, 32).into())])
            .map_err(|err| anyhow!("{err}"))?;
        let name = input.tex_id();
        // SAFETY: inside the frame's own context; the program and texture
        // are its.
        frame
            .with_context(|context| unsafe {
                context.VertexAttribDivisor(0, 1);
                draw_without_divisor_reset(context, program, name);
            })
            .map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let control = read_rgba(renderer, target.texture())?;
    // SAFETY: `with_context` makes the context current; attribute 0 goes
    // back to per vertex, as the run left it.
    renderer
        .with_context(|context| unsafe { context.VertexAttribDivisor(0, 0) })
        .map_err(|err| anyhow!("{err}"))?;
    drop(target);
    pool.sweep(renderer);
    free(renderer, programs)?;
    if first_difference(&control, &bytes, size.0).is_none() {
        return Err(anyhow!("the control saw no corruption, so 12g sees nothing"));
    }
    println!(
        "  smithay's solid unchanged by a run; a run after smithay exact, and without its divisor reset not"
    );
    Ok(())
}

/// **Case 12q: a program withheld is pending, and latches nothing.** The
/// `identity` plan run with its program answered as not compiled yet: the
/// run is pending, nothing is drawn and the chain has not failed; with the
/// program, the same `Held` runs, twice, and draws 12d's picture each time.
/// A failed program fails the chain, and the failure stays when the program
/// is there: the real-GPU half of `run`'s unit test, whose latch is inside
/// `run`.
fn a_withheld_program_is_pending(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: a withheld program is pending and latches nothing ===");
    let (input, bytes, size) = quadrant(renderer)?;
    let (plan, programs) = build(renderer, identity())?;
    let mut pool = pool::Pool::new(0);
    let mut held = run::Held::default();
    let textures = [("self", input, run::BoxMap::WHOLE)];
    let inputs = whole(size, &textures);
    let outcome = run_once(renderer, &mut pool, &|_| run::Lookup::Pending, &plan, &mut held, &inputs)?;
    if !matches!(outcome, run::Outcome::Pending) || held.failed() || held.output().is_some() {
        return Err(anyhow!(
            "a pending program latched the chain: {outcome:?}, failed {}, a result {}",
            held.failed(),
            held.output().is_some()
        ));
    }
    for round in 1..=2 {
        let outcome = run_once(
            renderer,
            &mut pool,
            &|key| lookup(&programs, key),
            &plan,
            &mut held,
            &inputs,
        )?;
        let run::Outcome::Done(result, _, _) = outcome else {
            return Err(anyhow!("the run after the compile did not draw (round {round}): {outcome:?}"));
        };
        if let Some(((x, y), got, want)) = first_difference(&read_rgba(renderer, &result)?, &bytes, size.0) {
            return Err(anyhow!(
                "the run after the compile did not draw (round {round}): {got:?} at ({x}, {y}), not {want:?}"
            ));
        }
    }
    let mut broken = run::Held::default();
    let failed = run_once(renderer, &mut pool, &|_| run::Lookup::Failed, &plan, &mut broken, &inputs)?;
    let again = run_once(
        renderer,
        &mut pool,
        &|key| lookup(&programs, key),
        &plan,
        &mut broken,
        &inputs,
    )?;
    if !matches!(failed, run::Outcome::Failed) || !matches!(again, run::Outcome::Failed) || !broken.failed() {
        return Err(anyhow!(
            "a failed program did not latch the chain: {failed:?}, then {again:?}"
        ));
    }
    held.release(&mut pool);
    pool.sweep(renderer);
    free(renderer, programs)?;
    println!("  pending: nothing drawn, nothing latched; then drawn twice; a failure latched");
    Ok(())
}

/// 12l's to 12p's input: a 257×129 checkerboard of 8-pixel squares, red and
/// blue, the size 12e blurs.
fn checker(renderer: &mut GlesRenderer) -> Result<(GlesTexture, Vec<u8>, (usize, usize))> {
    let size = (257, 129);
    let (texture, bytes) =
        upload(renderer, size, |x, y| if (x / 8 + y / 8) % 2 == 0 { RED } else { BLUE })?;
    Ok((texture, bytes, size))
}

/// **Case 12l: an instance keeps its targets between runs.** The `kawase`
/// plan at `passes = 2` over 257×129 draws 129×65, 65×33, 129×65 and
/// 257×129: its first run makes three targets, not four, since the second
/// 129×65 step draws into the first's once nothing reads it, and a second
/// run with the same keys makes none.
fn an_instance_keeps_its_targets_between_runs(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: an instance keeps its targets between runs ===");
    let (input, _, size) = checker(renderer)?;
    let (plan, programs) = build(renderer, kawase(2, 2.0))?;
    let (sizes, _) = plan.sizes((257, 129));
    let (_, slots) = Plan::slots(&plan.steps, &sizes);
    let mut pool = pool::Pool::new(0);
    let mut held = run::Held::default();
    let textures = [("self", input, run::BoxMap::WHOLE)];
    let inputs = whole(size, &textures);
    let mut made = Vec::new();
    for round in 1..=2 {
        let outcome = run_once(
            renderer,
            &mut pool,
            &|key| lookup(&programs, key),
            &plan,
            &mut held,
            &inputs,
        )?;
        if !matches!(outcome, run::Outcome::Done(..)) {
            return Err(anyhow!("run {round} of the kawase plan came to {outcome:?}"));
        }
        made.push(pool.made());
    }
    held.release(&mut pool);
    pool.sweep(renderer);
    free(renderer, programs)?;
    if made != [slots, slots] || slots != 3 {
        return Err(anyhow!(
            "the pool had made {made:?} targets after each run, not {slots} and none more ({} steps)",
            plan.steps.len()
        ));
    }
    println!("  four steps drawn into three targets, and a second run made none");
    Ok(())
}

/// The red of a 16×16 result's centre, 0 to 1.
fn centre_red(renderer: &mut GlesRenderer, texture: &GlesTexture) -> Result<f64> {
    let read = read_rgba(renderer, texture)?;
    let size = texture.size();
    let width = usize::try_from(size.w).unwrap_or(1);
    let height = usize::try_from(size.h).unwrap_or(1);
    let at = ((height / 2) * width + width / 2) * 4;
    read.get(at)
        .map(|red| f64::from(*red) / 255.0)
        .ok_or_else(|| anyhow!("no centre in {} bytes", read.len()))
}

/// **Case 12m: a state is rebuilt only when its depends changes.** The
/// `state-count` fixture, whose state `n` (`depends = "params"`) writes
/// `fract(sol_time)` into red: run at `time` 0.1 and 0.2 with `params` 1,
/// then 0.3 with `params` 2, its red is 0.1, 0.1 and 0.3; then at 0.4 with
/// `params` 2 over a box of another size, where the state it held no longer
/// fits, 0.4.
fn a_state_is_rebuilt_only_when_its_depends_changes(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: a state is made again only when what it depends on changes ===");
    let (plan, programs) = build(renderer, state_count())?;
    let mut pool = pool::Pool::new(0);
    let mut held = run::Held::default();
    let mut reds = Vec::new();
    for (time, params, side) in [(0.1, 1, 16), (0.2, 1, 16), (0.3, 2, 16), (0.4, 2, 24)] {
        let (input, _) = upload(renderer, (side, side), |_, _| RED)?;
        let textures = [("self", input, run::BoxMap::WHOLE)];
        let mut inputs = whole((side, side), &textures);
        inputs.time = time;
        let keys = run::Keys {
            params,
            ..run::Keys::default()
        };
        let outcome = run_keyed(
            renderer,
            &mut pool,
            &|key| lookup(&programs, key),
            &plan,
            &mut held,
            &inputs,
            &keys,
        )?;
        let run::Outcome::Done(result, _, _) = outcome else {
            return Err(anyhow!("the state-count run at {time} came to {outcome:?}"));
        };
        reds.push(centre_red(renderer, &result)?);
    }
    held.release(&mut pool);
    pool.sweep(renderer);
    free(renderer, programs)?;
    let want = [0.1, 0.1, 0.3, 0.4];
    if reds.iter().zip(want).any(|(got, want)| (got - want).abs() > 1.0 / 255.0) {
        return Err(anyhow!("the state's red over four runs was {reds:?}, not {want:?}"));
    }
    println!("  red {reds:.3?}: kept while the params held, made when they moved and when the box did");
    Ok(())
}

/// **Case 12n: a held instance dropped gives its targets back.** After a
/// run of the `kawase` plan, `Held::release` leaves the pool's free list
/// holding exactly the plan's slots: asked for each slot's size and format
/// the pool makes nothing, and asked for one more, it makes one.
fn a_held_instance_dropped_gives_its_targets_back(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: a held instance dropped gives its targets back ===");
    let (input, _, size) = checker(renderer)?;
    let (plan, programs) = build(renderer, kawase(2, 2.0))?;
    let (sizes, _) = plan.sizes((257, 129));
    let (slots, count) = Plan::slots(&plan.steps, &sizes);
    let mut pool = pool::Pool::new(64 << 20);
    let mut held = run::Held::default();
    let textures = [("self", input, run::BoxMap::WHOLE)];
    let outcome = run_once(
        renderer,
        &mut pool,
        &|key| lookup(&programs, key),
        &plan,
        &mut held,
        &whole(size, &textures),
    )?;
    if !matches!(outcome, run::Outcome::Done(..)) {
        return Err(anyhow!("the kawase run came to {outcome:?}"));
    }
    drop(outcome);
    held.release(&mut pool);
    let before = pool.made();
    let mut taken = Vec::new();
    for slot in 0..count {
        let step = slots
            .iter()
            .position(|each| *each == slot)
            .ok_or_else(|| anyhow!("slot {slot} has no step"))?;
        let (w, h) = sizes[step];
        let size = (i32::try_from(w)?, i32::try_from(h)?).into();
        taken.push(
            pool.target(&mut pool::Gl(renderer), size, plan.steps[step].format)
                .ok_or_else(|| anyhow!("no target for slot {slot}"))?,
        );
    }
    let from_the_free_list = pool.made() - before;
    taken.push(
        pool.target(&mut pool::Gl(renderer), (129, 65).into(), pool::Format::Rgba8)
            .ok_or_else(|| anyhow!("no target past the slots"))?,
    );
    let past = pool.made() - before;
    drop(taken);
    pool.sweep(renderer);
    free(renderer, programs)?;
    if from_the_free_list != 0 || past != 1 {
        return Err(anyhow!(
            "after the release the pool made {from_the_free_list} of the {count} slots' targets and {past} with one more"
        ));
    }
    println!("  {count} targets given back for {count} slots, and none more");
    Ok(())
}

/// **Case 12o: a chain feeds each link's result to the next one's first
/// input, on the GPU.** `chain([identity, tint])` over 12d's picture is
/// byte for byte `tint` run on it alone, and is not the picture.
fn a_chain_feeds_each_links_result_to_the_next(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: a chain feeds each link's result to the next, on the GPU ===");
    let (input, bytes, size) = quadrant(renderer)?;
    let (first, mut programs) = build(renderer, identity())?;
    let (second, tint_programs) = build(renderer, tint(0.5))?;
    programs.extend(tint_programs);
    let alone = second.clone();
    let chained = stage::chain(vec![first, second]);
    let mut pool = pool::Pool::new(0);
    let textures = [("self", input, run::BoxMap::WHOLE)];
    let inputs = whole(size, &textures);
    let mut reads = Vec::new();
    for plan in [&chained, &alone] {
        let mut held = run::Held::default();
        let outcome = run_once(
            renderer,
            &mut pool,
            &|key| lookup(&programs, key),
            plan,
            &mut held,
            &inputs,
        )?;
        let run::Outcome::Done(result, _, _) = outcome else {
            return Err(anyhow!("a run of {} steps came to {outcome:?}", plan.steps.len()));
        };
        reads.push(read_rgba(renderer, &result)?);
        drop(result);
        held.release(&mut pool);
    }
    pool.sweep(renderer);
    free(renderer, programs)?;
    let [chain, tint] = reads.as_slice() else {
        return Err(anyhow!("two runs, not {}", reads.len()));
    };
    if let Some(((x, y), got, want)) = first_difference(chain, tint, size.0) {
        return Err(anyhow!(
            "the chain drew {got:?} at ({x}, {y}) where tint alone drew {want:?}"
        ));
    }
    if first_difference(chain, &bytes, size.0).is_none() {
        return Err(anyhow!("the chain returned its input: the tint did not run"));
    }
    println!("  identity then tint, as one plan, is tint alone");
    Ok(())
}

/// **Case 12p: nothing is allocated while a result is drawn.** After a run
/// of the `kawase` plan, its result, `Held::output`, drawn by smithay as a
/// `TextureRenderElement` through `pool::paint` into a target taken before,
/// makes no target, and what is drawn is the result.
fn nothing_is_allocated_while_a_result_is_drawn(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: nothing is allocated while a result is drawn ===");
    let (input, _, size) = checker(renderer)?;
    let (plan, programs) = build(renderer, kawase(2, 2.0))?;
    let mut pool = pool::Pool::new(0);
    let mut held = run::Held::default();
    let textures = [("self", input, run::BoxMap::WHOLE)];
    let outcome = run_once(
        renderer,
        &mut pool,
        &|key| lookup(&programs, key),
        &plan,
        &mut held,
        &whole(size, &textures),
    )?;
    if !matches!(outcome, run::Outcome::Done(..)) {
        return Err(anyhow!("the kawase run came to {outcome:?}"));
    }
    drop(outcome);
    let result = held
        .output()
        .cloned()
        .ok_or_else(|| anyhow!("a run that drew holds no output"))?;
    let side = (i32::try_from(size.0)?, i32::try_from(size.1)?);
    let target = pool
        .target(&mut pool::Gl(renderer), side.into(), pool::Format::Rgba8)
        .ok_or_else(|| anyhow!("no pooled target"))?;
    let before = pool.made();
    let mut carrier = pool.carrier(renderer).ok_or_else(|| anyhow!("no carrier"))?;
    {
        use smithay::backend::renderer::Frame as _;
        let element = crate::element_for(renderer, result.clone(), side, side, 1.0);
        let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
        let mut frame =
            pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
        pool::paint(&mut frame, side.into(), &[element], 1.0).map_err(|err| anyhow!("{err}"))?;
        frame
            .finish()
            .map_err(|err| anyhow!("{err}"))?
            .wait()
            .map_err(|err| anyhow!("{err:?}"))?;
    }
    let made = pool.made() - before;
    let drawn = read_rgba(renderer, target.texture())?;
    let want = read_rgba(renderer, &result)?;
    drop(target);
    drop(result);
    held.release(&mut pool);
    pool.sweep(renderer);
    free(renderer, programs)?;
    if made != 0 {
        return Err(anyhow!("drawing a result made {made} targets"));
    }
    let off = drawn
        .iter()
        .zip(&want)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    if drawn.len() != want.len() || off > 1 {
        return Err(anyhow!("the result drawn differs from the result by {off}"));
    }
    println!("  the result drawn by smithay, with no target made");
    Ok(())
}

const GREEN: [u8; 4] = [0, 255, 0, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// **Case 12h: a result drawn through its mask: outside cut, inside exact.**
/// The compositor's own `EffectElement`, over a 148×98 box through
/// `MASKED_TEXTURE` compiled as `Programs::masked` compiles it, drawn by
/// `pool::paint` into a pooled target as captures draw: a solid green result
/// cut by the mask `(24, 24, 100, 50)` at radius 10 is green at (74, 49) and
/// (30, 49), and transparent at (10, 10) and at (25, 25), inside the rect past
/// a corner's arc. The same from a 74×49 result drawn over the 148×98 box,
/// because the mask is measured in the placement's pixels; and with no mask,
/// the result whole. **A crop under an off-centre mask** (a memo cropped to
/// one part, Task 42): the top-right quarter of a result whose other three
/// quarters are red, cropped and then placed, drawn 1:1 and at twice its
/// size under the mask `(10, 40, 90, 50)` at radius 10, is green at (75, 60)
/// and (95, 85), and transparent at (5, 94), where a mask not mapped through
/// the crop draws, at (11, 41), past the top-left arc, and at (120, 20).
/// Never red, so the crop is what is drawn. Its pixels are printed.
fn a_result_is_cut_by_its_mask(renderer: &mut GlesRenderer) -> Result<()> {
    use smithay::backend::renderer::Frame as _;
    use smithay::backend::renderer::element::Id;
    use smithay::backend::renderer::utils::CommitCounter;
    use smithay::utils::{Buffer, Physical};
    use solium_effects::fragment::{Corners, MASKED_TEXTURE};
    type Pixel = fn(usize, usize) -> [u8; 4];
    println!("\n=== FX2: a result drawn through its mask: outside cut, inside exact ===");
    let program = renderer
        .compile_custom_texture_shader(
            MASKED_TEXTURE,
            &crate::uniforms::registration(MASKED_TEXTURE),
        )
        .map_err(|err| anyhow!("MASKED_TEXTURE did not compile in every variant: {err}"))?;
    let side = (148, 98);
    let mask = (
        Rectangle::<f64, Physical>::new((24.0, 24.0).into(), (100.0, 50.0).into()),
        Corners::all(10.0),
    );
    let cut = [
        ((74, 49), GREEN),
        ((10, 10), CLEAR),
        ((25, 25), CLEAR),
        ((30, 49), GREEN),
    ];
    let whole = [((0, 0), GREEN), ((10, 10), GREEN), ((147, 97), GREEN)];
    let off_centre = (
        Rectangle::<f64, Physical>::new((10.0, 40.0).into(), (90.0, 50.0).into()),
        Corners::all(10.0),
    );
    let cropped = [
        ((75, 60), GREEN),
        ((95, 85), GREEN),
        ((5, 94), CLEAR),
        ((11, 41), CLEAR),
        ((120, 20), CLEAR),
    ];
    let green: Pixel = |_, _| GREEN;
    let quarter: Pixel = |x, y| if x >= 148 && y < 98 { GREEN } else { RED };
    let small_quarter: Pixel = |x, y| if x >= 74 && y < 49 { GREEN } else { RED };
    let top_right = |x: f64, w: f64, h: f64| {
        Some(Rectangle::<f64, Buffer>::new((x, 0.0).into(), (w, h).into()))
    };
    let mut pool = pool::Pool::new(0);
    let mut carrier = pool.carrier(renderer).ok_or_else(|| anyhow!("no carrier"))?;
    for (what, result, pixel, crop, mask, points) in [
        ("a 148×98 result", (148, 98), green, None, Some(mask), &cut[..]),
        (
            "a 74×49 result over the 148×98 box",
            (74, 49),
            green,
            None,
            Some(mask),
            &cut[..],
        ),
        ("a result with no mask", (148, 98), green, None, None, &whole[..]),
        (
            "a 296×196 result's top-right quarter, 1:1",
            (296, 196),
            quarter,
            top_right(148.0, 148.0, 98.0),
            Some(off_centre),
            &cropped[..],
        ),
        (
            "a 148×98 result's top-right quarter at twice its size",
            (148, 98),
            small_quarter,
            top_right(74.0, 74.0, 49.0),
            Some(off_centre),
            &cropped[..],
        ),
    ] {
        let (texture, _) = upload(renderer, result, pixel)?;
        let made =
            element::EffectElement::new(Id::new(), CommitCounter::default(), texture, program.clone());
        // Cropped, then placed, as the walk places a slot's result.
        let made = match crop {
            Some(crop) => made.cropped(crop),
            None => made,
        };
        let placed = made.at(Rectangle::from_size(side.into()), mask, 1.0);
        let target = pool
            .target(&mut pool::Gl(renderer), side.into(), pool::Format::Rgba8)
            .ok_or_else(|| anyhow!("no pooled target"))?;
        {
            let mut bound = renderer.bind(&mut carrier).map_err(|err| anyhow!("{err}"))?;
            let mut frame =
                pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
            pool::paint(&mut frame, side.into(), &[placed], 1.0)
                .map_err(|err| anyhow!("{err}"))?;
            frame
                .finish()
                .map_err(|err| anyhow!("{err}"))?
                .wait()
                .map_err(|err| anyhow!("{err:?}"))?;
        }
        let drawn = read_rgba(renderer, target.texture())?;
        drop(target);
        let mut read = Vec::with_capacity(points.len());
        for &((x, y), want) in points {
            let at = (y * usize::try_from(side.0)? + x) * 4;
            let got = drawn.get(at..at + 4).unwrap_or_default();
            if got != want {
                return Err(anyhow!("{what}: ({x}, {y}) is {got:?}, not {want:?}"));
            }
            read.push(format!("({x}, {y}) {got:?}"));
        }
        if crop.is_some() {
            println!("  {what}: {}", read.join(", "));
        }
    }
    pool.sweep(renderer);
    println!(
        "  inside exact, outside and past a corner's arc transparent, drawn 1:1 and at twice \
         its size; with no mask, whole; a crop under an off-centre mask, cut where the \
         placement says"
    );
    Ok(())
}

/// **Case 12r: a chain in targets with room draws what exact targets draw**
/// (#428). A part dragged wider and narrower changes size every frame; its
/// self input is drawn into the corner of a target with room and its chain's
/// steps into targets with room (`Inputs::room`), so the targets it has serve
/// the next size. Each fixture runs at a run of sizes, as a drag would,
/// twice: once on exact targets with its input a texture of exactly the
/// part's size, and once with room, its input in the corner of a larger
/// texture whose room is opaque magenta, which no read may reach. Then each
/// result is drawn by the compositor's own `EffectElement` (`in_corner`)
/// under a rounded mask at 0.75, as the walk draws a slot's result, plain and
/// with the first input clamped into a smaller part under radii (Ruling 6).
///
/// **Byte for byte where a chain reads at texel centres**: identity, tint,
/// three textures and a state, a state, read and drawn. **Within one where
/// it reads between texels** (a blur's taps): a linear read's sub-texel
/// weight is rounded on a grid of the texture's own texels, and the same
/// place in a larger texture is a different fraction of it, so a few bytes
/// round the other way (on 2026-10-30, 2 to 498 of 1,190,848 bytes, never
/// more than 1). A read reaching the magenta room would be off by far more.
/// The run with room makes far fewer targets.
fn a_chain_with_room_draws_what_exact_targets_draw(renderer: &mut GlesRenderer) -> Result<()> {
    use smithay::backend::renderer::Frame as _;
    use smithay::backend::renderer::element::Id;
    use smithay::backend::renderer::utils::CommitCounter;
    use smithay::utils::Physical;
    use solium_effects::fragment::{Corners, MASKED_TEXTURE};
    println!("\n=== FX2: a chain in targets with room draws what exact targets draw ===");
    let program = renderer
        .compile_custom_texture_shader(
            MASKED_TEXTURE,
            &crate::uniforms::registration(MASKED_TEXTURE),
        )
        .map_err(|err| anyhow!("MASKED_TEXTURE did not compile: {err}"))?;
    const MAGENTA: [u8; 4] = [255, 0, 255, 255];
    // A picture with something in every channel that moves across it, and
    // alpha that does too, so a read one texel off shows.
    #[allow(clippy::cast_possible_truncation, reason = "bytes of a test picture")]
    let picture = |x: usize, y: usize| {
        [
            (x * 7 + y) as u8,
            (y * 5 + x * 3) as u8,
            ((x ^ y) * 3) as u8,
            (128 + (x * y) % 128) as u8,
        ]
    };
    // Sizes a drag reaches: growing within one step of room, across it,
    // and back, odd sides included, as a blur's half scale rounds them.
    let sizes = [
        (120, 90),
        (121, 90),
        (133, 97),
        (127, 89),
        (150, 121),
        (118, 88),
    ];
    let fixtures: [(&str, fn() -> Fixture); 7] = [
        ("identity", identity),
        ("kawase at its own size", || {
            let mut flat = kawase(2, 1.5);
            for stage in &mut flat.stages {
                if let Stage::Pass { scale, .. } = stage {
                    *scale = 1.0;
                }
            }
            flat
        }),
        ("kawase", || kawase(2, 1.5)),
        ("the shipped blur", || shipped_blur(3, 4.0)),
        ("three textures and a state", three),
        ("a state", state_count),
        ("tint", || tint(0.5)),
    ];
    let mut carrier = pool::Pool::<GlesTexture>::new(0)
        .carrier(renderer)
        .ok_or_else(|| anyhow!("no carrier"))?;
    let (mut made_exact, mut made_room) = (0, 0);
    let mut draw_pool = pool::Pool::new(0);
    for &(name, fixture) in &fixtures {
        let (plan, programs) = build(renderer, fixture())?;
        let (mut worst, mut differing, mut bytes) = (0u8, 0usize, 0usize);
        for clamped in [false, true] {
            let mut exact_pool = pool::Pool::new(1 << 30);
            let mut room_pool = pool::Pool::new(1 << 30);
            let (mut exact_held, mut room_held) = (run::Held::default(), run::Held::default());
            for size in sizes {
                let (exact_input, _) = upload(renderer, size, picture)?;
                let room = pool::room_for((i32::try_from(size.0)?, i32::try_from(size.1)?).into());
                let padded = (usize::try_from(room.w)?, usize::try_from(room.h)?);
                let (room_input, _) = upload(renderer, padded, |x, y| {
                    if x < size.0 && y < size.1 {
                        picture(x, y)
                    } else {
                        MAGENTA
                    }
                })?;
                let used = (u32::try_from(size.0)?, u32::try_from(size.1)?);
                let exact_textures = [(plan.first_input.as_str(), exact_input, run::BoxMap::WHOLE)];
                let room_textures = [(
                    plan.first_input.as_str(),
                    room_input,
                    run::BoxMap::corner(used, (u32::try_from(room.w)?, u32::try_from(room.h)?)),
                )];
                let exact = run_once(
                    renderer,
                    &mut exact_pool,
                    &|key| lookup(&programs, key),
                    &plan,
                    &mut exact_held,
                    &dressed(whole(size, &exact_textures), false, clamped),
                )?;
                let with_room = run_once(
                    renderer,
                    &mut room_pool,
                    &|key| lookup(&programs, key),
                    &plan,
                    &mut room_held,
                    &dressed(whole(size, &room_textures), true, clamped),
                )?;
                let (
                    run::Outcome::Done(exact, exact_used, _),
                    run::Outcome::Done(roomy, room_used, _),
                ) = (exact, with_room)
                else {
                    return Err(anyhow!("{name} at {size:?}: a run did not finish"));
                };
                if exact_used != used || room_used != used {
                    return Err(anyhow!(
                        "{name} at {size:?}: drawn at {exact_used:?} exact and {room_used:?} with room"
                    ));
                }
                let want = read_rgba(renderer, &exact)?;
                let whole_room = read_rgba(renderer, &roomy)?;
                let room_width = usize::try_from(roomy.size().w)?;
                let got: Vec<u8> = (0..size.1)
                    .flat_map(|y| {
                        whole_room[y * room_width * 4..(y * room_width + size.0) * 4].to_vec()
                    })
                    .collect();
                let (off, count) = off_by(&got, &want);
                worst = worst.max(off);
                differing += count;
                bytes += want.len();
                if off > 1 || got.len() != want.len() {
                    let (at, g, w) = first_difference(&got, &want, size.0).unwrap_or_default();
                    return Err(anyhow!(
                        "{name} at {size:?}{}: the result with room differs from the exact one by \
                         {off}, first at {at:?}: {g:?}, not {w:?}",
                        if clamped { ", clamped" } else { "" }
                    ));
                }
                // Each drawn by the compositor's element, under a rounded
                // mask, as the walk draws a slot's result.
                let side = (i32::try_from(size.0)?, i32::try_from(size.1)?);
                let mask = Some((
                    Rectangle::<f64, Physical>::new(
                        (5.0, 3.0).into(),
                        (f64::from(side.0) - 11.0, f64::from(side.1) - 7.0).into(),
                    ),
                    Corners::all(9.5),
                ));
                let mut drawn = Vec::new();
                for (texture, corner) in [(exact, None), (roomy, Some(room_used))] {
                    let made = element::EffectElement::new(
                        Id::new(),
                        CommitCounter::default(),
                        texture,
                        program.clone(),
                    );
                    let made = match corner {
                        Some(corner) => made.in_corner(corner),
                        None => made,
                    };
                    let placed = made.at(Rectangle::from_size(side.into()), mask, 0.75);
                    let target = draw_pool
                        .target(&mut pool::Gl(renderer), side.into(), pool::Format::Rgba8)
                        .ok_or_else(|| anyhow!("no pooled target"))?;
                    {
                        let mut bound = renderer
                            .bind(&mut carrier)
                            .map_err(|err| anyhow!("{err}"))?;
                        let mut frame = pool::frame_for(renderer, &mut bound, &target)
                            .map_err(|err| anyhow!("{err}"))?;
                        pool::paint(&mut frame, side.into(), &[placed], 1.0)
                            .map_err(|err| anyhow!("{err}"))?;
                        frame
                            .finish()
                            .map_err(|err| anyhow!("{err}"))?
                            .wait()
                            .map_err(|err| anyhow!("{err:?}"))?;
                    }
                    drawn.push(read_rgba(renderer, target.texture())?);
                }
                let (off, count) = off_by(&drawn[1], &drawn[0]);
                worst = worst.max(off);
                differing += count;
                bytes += drawn[0].len();
                if off > 1 || drawn[1].len() != drawn[0].len() {
                    let (at, g, w) =
                        first_difference(&drawn[1], &drawn[0], size.0).unwrap_or_default();
                    return Err(anyhow!(
                        "{name} at {size:?}: the result with room, drawn in its slot, differs from \
                         the exact one by {off}, first at {at:?}: {g:?}, not {w:?}"
                    ));
                }
            }
            made_exact += exact_pool.made();
            made_room += room_pool.made();
            exact_held.release(&mut exact_pool);
            room_held.release(&mut room_pool);
            exact_pool.sweep(renderer);
            room_pool.sweep(renderer);
        }
        free(renderer, programs)?;
        draw_pool.sweep(renderer);
        #[allow(clippy::cast_precision_loss, reason = "a share of bytes, printed")]
        let share = differing as f64 / bytes.max(1) as f64 * 100.0;
        println!(
            "  {name}: every size, plain and clamped, read and drawn: at most {worst} off, \
             {differing} of {bytes} bytes ({share:.3}%)"
        );
    }
    renderer
        .with_context(|gl| unsafe { gl.Finish() })
        .map_err(|err| anyhow!("{err}"))?;
    println!(
        "  targets made over {} sizes of {} fixtures, plain and clamped: {made_exact} exact, \
         {made_room} with room",
        sizes.len(),
        fixtures.len()
    );
    if made_room * 2 > made_exact {
        return Err(anyhow!(
            "a chain with room made {made_room} targets against {made_exact}: room is not kept"
        ));
    }
    Ok(())
}

/// How far two pictures differ at worst, in one byte, and in how many bytes.
fn off_by(got: &[u8], want: &[u8]) -> (u8, usize) {
    got.iter()
        .zip(want)
        .map(|(a, b)| a.abs_diff(*b))
        .filter(|off| *off > 0)
        .fold((0, 0), |(worst, count), off| (worst.max(off), count + 1))
}

/// A run's inputs with room or not, and with its first input clamped into a
/// smaller part under a rounded mask or not: case 12r's two halves.
fn dressed(inputs: run::Inputs<'_>, room: bool, clamped: bool) -> run::Inputs<'_> {
    let inputs = run::Inputs { room, ..inputs };
    if clamped {
        run::Inputs {
            content: [0.125, 0.0625, 0.75, 0.875],
            radii: [12.0, 4.0, 0.0, 9.0],
            smoothing: 0.0,
            clamp_first: true,
            ..inputs
        }
    } else {
        inputs
    }
}

/// **Case 12k: a crossfade mixes two results in one draw** (#389). The
/// compositor's own `CrossfadeElement`, included by path, over two
/// 148×98 results of one green window, one at 0.95 of its opacity and one at
/// 0.80 (premultiplied), placed over the same box and drawn by
/// `pool::paint` into a transparent target: at shares 0, 0.5 and 1 its
/// centre is the first, their mix (0.875, 223) and the second, within 1, and
/// never below both, which one over the other at opposite weights would be
/// (0.69). Then the second result padded by 10 on every side, uncut, and
/// the first cut by the part's mask, square: half way, a pixel in the
/// padding is half the second alone (102), the first being nothing past its
/// own result there, and the centre still their mix. Last, three pictures,
/// the two results and the part's own pixels (solid green) at a quarter, a
/// quarter and a half, as a `replace` crossfading between two rules hands
/// its part back: the centre is 239.
fn a_crossfade_mixes_two_results_in_one_draw(renderer: &mut GlesRenderer) -> Result<()> {
    use smithay::backend::renderer::Frame as _;
    use smithay::backend::renderer::element::Id;
    use smithay::backend::renderer::utils::CommitCounter;
    use smithay::utils::Physical;
    use solium_effects::fragment::{CROSSFADE_TEXTURE, Corners, MASKED_TEXTURE};
    println!("\n=== FX2: a crossfade mixes two results in one draw ===");
    let compile = |renderer: &mut GlesRenderer, source: &str, what: &str| {
        renderer
            .compile_custom_texture_shader(source, &crate::uniforms::registration(source))
            .map_err(|err| anyhow!("{what} did not compile in every variant: {err}"))
    };
    let masked = compile(renderer, MASKED_TEXTURE, "MASKED_TEXTURE")?;
    let program = compile(renderer, CROSSFADE_TEXTURE, "CROSSFADE_TEXTURE")?;
    let (focused, unfocused) = ([0, 242, 0, 242], [0, 204, 0, 204]);
    let mut pool = pool::Pool::new(0);
    let mut carrier = pool
        .carrier(renderer)
        .ok_or_else(|| anyhow!("no carrier"))?;
    let mut drawn = |renderer: &mut GlesRenderer,
                     side: (i32, i32),
                     element: crossfade::CrossfadeElement|
     -> Result<Vec<u8>> {
        let target = pool
            .target(&mut pool::Gl(renderer), side.into(), pool::Format::Rgba8)
            .ok_or_else(|| anyhow!("no pooled target"))?;
        {
            let mut bound = renderer
                .bind(&mut carrier)
                .map_err(|err| anyhow!("{err}"))?;
            let mut frame =
                pool::frame_for(renderer, &mut bound, &target).map_err(|err| anyhow!("{err}"))?;
            pool::paint(&mut frame, side.into(), &[element], 1.0)
                .map_err(|err| anyhow!("{err}"))?;
            frame
                .finish()
                .map_err(|err| anyhow!("{err}"))?
                .wait()
                .map_err(|err| anyhow!("{err:?}"))?;
        }
        let read = read_rgba(renderer, target.texture())?;
        drop(target);
        Ok(read)
    };
    let green_at = |read: &[u8], side: (i32, i32), (x, y): (usize, usize)| -> Result<u8> {
        let at = (y * usize::try_from(side.0)? + x) * 4;
        let got = read.get(at..at + 4).unwrap_or_default();
        match got {
            [0, g, 0, a] if g == a => Ok(*g),
            other => Err(anyhow!(
                "({x}, {y}) is {other:?}, not a premultiplied green"
            )),
        }
    };
    let near = |got: u8, want: u8| got.abs_diff(want) <= 1;
    // One box, both whole.
    let side = (148, 98);
    let (from, _) = upload(renderer, (148, 98), |_, _| focused)?;
    let (to, _) = upload(renderer, (148, 98), |_, _| unfocused)?;
    let place = Rectangle::<i32, Physical>::from_size(side.into());
    let result = |texture: &GlesTexture,
                  at: Rectangle<i32, Physical>,
                  mask: Option<(Rectangle<f64, Physical>, Corners)>| {
        element::EffectElement::new(
            Id::new(),
            CommitCounter::default(),
            texture.clone(),
            masked.clone(),
        )
        .at(at, mask, 1.0)
    };
    let mut read = Vec::new();
    for (share, want) in [(0.0_f32, 242_u8), (0.5, 223), (1.0, 204)] {
        let element = crossfade::CrossfadeElement::new(
            &[
                (result(&from, place, None), 1.0 - share),
                (result(&to, place, None), share),
            ],
            program.clone(),
        )
        .ok_or_else(|| anyhow!("no crossfade made of two pictures"))?;
        let got = green_at(&drawn(renderer, side, element)?, side, (74, 49))?;
        if !near(got, want) {
            return Err(anyhow!(
                "crossfaded at {share}, the centre is {got}, not {want}: \
                 one result laid over the other, not mixed, reads 175 half way"
            ));
        }
        read.push(format!("{share}: {got}"));
    }
    println!("  one box: {}", read.join(", "));
    // The second padded by 10 and uncut; the first cut by the part.
    let side = (168, 118);
    let (padded, _) = upload(renderer, (168, 118), |_, _| unfocused)?;
    let part = Rectangle::<i32, Physical>::new((10, 10).into(), (148, 98).into());
    let mask = Some((
        Rectangle::<f64, Physical>::new((0.0, 0.0).into(), (148.0, 98.0).into()),
        Corners::all(0.0),
    ));
    let element = crossfade::CrossfadeElement::new(
        &[
            (result(&from, part, mask), 0.5),
            (result(&padded, Rectangle::from_size(side.into()), None), 0.5),
        ],
        program.clone(),
    )
    .ok_or_else(|| anyhow!("no crossfade made of two pictures"))?;
    let read = drawn(renderer, side, element)?;
    for ((x, y), want, what) in [
        ((5, 5), 102_u8, "in the padding"),
        ((84, 59), 223, "at the centre"),
    ] {
        let got = green_at(&read, side, (x, y))?;
        if !near(got, want) {
            return Err(anyhow!(
                "padded, half way, ({x}, {y}) {what} is {got}, not {want}"
            ));
        }
    }
    // Three: the two results and the part's own pixels (solid, 255), a
    // quarter, a quarter and a half, as a `replace` crossfading between two
    // rules hands its part back: 0.25 * 242 + 0.25 * 204 + 0.5 * 255 = 239.
    let side = (148, 98);
    let (own, _) = upload(renderer, (148, 98), |_, _| [0, 255, 0, 255])?;
    let element = crossfade::CrossfadeElement::new(
        &[
            (result(&to, place, None), 0.25),
            (result(&from, place, None), 0.25),
            (result(&own, place, None), 0.5),
        ],
        program.clone(),
    )
    .ok_or_else(|| anyhow!("no crossfade made of three pictures"))?;
    let got = green_at(&drawn(renderer, side, element)?, side, (74, 49))?;
    if !near(got, 239) {
        return Err(anyhow!(
            "two results and the part's own pixels, a quarter, a quarter and a half: \
             the centre is {got}, not 239"
        ));
    }
    pool.sweep(renderer);
    println!(
        "  mixed before it is laid over anything: no dip half way; past a result, nothing of \
         it; with the part's own pixels, {got}"
    );
    Ok(())
}

/// **Case 12j: a warp drawn through a folder's frag.** The warp's two
/// triangles over a 64×64 target, through a pixel program built as the
/// compositor's host builds a geometry's pixels (`glsl::WARP_VERTEX`, the
/// prelude for `Host::Warp`, the warp's epilogue) from
/// `return sol_tex(uv) * 0.5;` and drawn by `effect/gl.rs`'s `draw_warp`,
/// sampling a solid white capture: every pixel reads half of what the plain
/// warp (`warp/gl.rs`'s program) draws from it, within 1. Then one built
/// from `return vec4(sol_direction < 0.0 ? 1.0 : 0.0);` drawn with
/// `direction = -1`: every pixel is 255. Then one reading a float, an int
/// and a `vec4` param, from slots named as the host names them (`p_a`,
/// `p_n`, four of `p_v`) and packed as `Params` packs them: every pixel is
/// `(a, n / 4, v.z, 1)`, so each is set by its own type from its own slots.
fn a_warp_drawn_through_a_folders_frag(renderer: &mut GlesRenderer) -> Result<()> {
    println!("\n=== FX2: a warp drawn through a folder's frag ===");
    let side = 64;
    let (capture, _) = upload(renderer, (64, 64), |_, _| [255, 255, 255, 255])?;
    let edge = 64.0_f32;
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
    let name = capture.tex_id();
    // SAFETY: `with_context` makes the context current.
    let plain = renderer
        .with_context(|gl| unsafe { warp::Program::compile(gl) })
        .map_err(|err| anyhow!("{err}"))?
        .map_err(|why| anyhow!("{why}"))?;
    let want = crate::fx0::drawn_alone(renderer, side, |frame| {
        let projection = *frame.projection();
        // SAFETY: inside the frame's context; the program and texture are its.
        frame.with_context(|gl| unsafe {
            plain.draw(gl, &projection, name, (&vertices).into(), 1.0, &[]);
        })
    })?;
    let pixels = |renderer: &mut GlesRenderer,
                  user: &str,
                  params: Vec<(String, ParamKind)>,
                  uniforms: gl::PixelUniforms,
                  names: &[String]|
     -> Result<Vec<u8>> {
        let signature = Signature {
            host: Host::Warp,
            params,
            uses: Vec::new(),
            known: Vec::new(),
        };
        let sources = glsl::assemble(&signature, user);
        // SAFETY: `with_context` makes the context current for the compile.
        let program = renderer
            .with_context(|gl| unsafe {
                gl::Program::compile(gl, glsl::WARP_VERTEX, sources.strings())
            })
            .map_err(|err| anyhow!("{err}"))?
            .map_err(|log| anyhow!("the pixel program's {} did not build: {}", log.stage, log.text))?;
        // `uvq` where the frag reads `uv`; a driver may drop it from one that
        // does not (NVIDIA does, from the direction case's), and the draw
        // goes on without it.
        let reads_uv = user.contains("(uv)");
        if program.attribute("position").is_none() || (reads_uv && program.attribute("uvq").is_none()) {
            return Err(anyhow!(
                "the pixel program's attributes are position {:?}, uvq {:?}, for a frag that {} `uv`",
                program.attribute("position"),
                program.attribute("uvq"),
                if reads_uv { "reads" } else { "does not read" }
            ));
        }
        let drawn = crate::fx0::drawn_alone(renderer, side, |frame| {
            let projection = *frame.projection();
            // SAFETY: inside the frame's context; the program and texture are its.
            frame.with_context(|gl| unsafe {
                program.draw_warp(gl, &projection, gl::Pictures { capture: name, old: None, beneath: None }, (&vertices).into(), 1.0, &uniforms, names, &[]);
            })
        });
        // SAFETY: the program was made in this renderer's context.
        renderer
            .with_context(|gl| unsafe { program.delete(gl) })
            .map_err(|err| anyhow!("{err}"))?;
        drawn
    };
    let half = pixels(
        renderer,
        "vec4 sol_effect(vec2 uv) { return sol_tex(uv) * 0.5; }\n",
        Vec::new(),
        gl::PixelUniforms::default(),
        &[],
    )?;
    let off = half
        .iter()
        .zip(&want)
        .map(|(got, plain)| got.abs_diff(plain / 2))
        .max()
        .unwrap_or(u8::MAX);
    if half.len() != want.len() || off > 1 || want.iter().any(|byte| *byte != 255) {
        return Err(anyhow!(
            "the folder's frag drew {:?} where the plain warp drew {:?}: off by {off}",
            half.get(..4),
            want.get(..4)
        ));
    }
    let leaving = pixels(
        renderer,
        "vec4 sol_effect(vec2 uv) { return vec4(sol_direction < 0.0 ? 1.0 : 0.0); }\n",
        Vec::new(),
        gl::PixelUniforms {
            scale: 1.0,
            direction: -1.0,
            ..Default::default()
        },
        &[],
    )?;
    if leaving.iter().any(|byte| *byte != 255) {
        return Err(anyhow!(
            "drawn with direction -1, a pixel read {:?}, not 255",
            leaving.chunks_exact(4).find(|pixel| pixel.iter().any(|byte| *byte != 255))
        ));
    }
    let names: Vec<String> = ["p_a", "p_n", "p_v", "p_v", "p_v", "p_v"]
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    let read = pixels(
        renderer,
        "vec4 sol_effect(vec2 uv) { return vec4(p_a, float(p_n) / 4.0, p_v.z, 1.0); }\n",
        vec![
            ("a".to_owned(), ParamKind::Float),
            ("n".to_owned(), ParamKind::Int),
            ("v".to_owned(), ParamKind::Vec4),
        ],
        gl::PixelUniforms {
            scale: 1.0,
            params: params::Params::pack(&[0.5, 2.0, 0.0, 0.0, 1.0, 0.0], 8)
                .map_err(|count| anyhow!("{count} params"))?,
            ..Default::default()
        },
        &names,
    )?;
    // Either byte order: red and green half, blue and alpha full.
    let wrong = read.chunks_exact(4).find(|pixel| {
        let halves = pixel.iter().filter(|byte| byte.abs_diff(128) <= 1).count();
        let fulls = pixel.iter().filter(|byte| **byte == 255).count();
        (halves, fulls) != (2, 2)
    });
    if let Some(pixel) = wrong {
        return Err(anyhow!(
            "a float, an int and a vec4 param read {pixel:?}, not (128, 128, 255, 255)"
        ));
    }
    println!(
        "  half of the plain warp's white, within 1; 255 with direction -1; a float, an int \
         and a vec4 param each set from its own slots"
    );
    Ok(())
}

/// **Case 12s: the genie's `.vert` lands where the Rust genie puts it.** The
/// shipped `genie/genie.vert`, compiled as the compositor compiles a mesh
/// (`gl::Program::compile_mesh`, the mesh prelude from
/// `solium_effects::mesh`) and run through `gl::Program::run_mesh`, whose
/// points come back through transform feedback: every point within 0.01 px
/// of `Deform::Genie`'s, on all four axes, at four spreads and six
/// progresses, over the window and over a part reaching past it, as a
/// window's shadow and menus do, with no framebuffer bound around it. The
/// bound the folder is held to (the spec's S3), and the proof that what the
/// GPU places is what the CPU reads.
fn the_genie_vert_lands_where_the_rust_genie_puts_it(renderer: &mut GlesRenderer) -> Result<()> {
    use solium_effects::{Axis, Deform, Rect};
    println!("\n=== FX2: the genie's .vert lands where the Rust genie puts it ===");
    let vert = include_str!("../../../crates/solium/effects/genie/genie.vert");
    let sources =
        solium_effects::mesh::assemble(&[("spread".to_owned(), ParamKind::Float)], vert);
    // SAFETY: `with_context` makes the context current for the compile.
    let program = renderer
        .with_context(|context| unsafe { gl::Program::compile_mesh(context, sources.strings()) })
        .map_err(|err| anyhow!("{err}"))?
        .map_err(|log| anyhow!("genie.vert did not compile ({}): {}", log.stage, log.text))?;
    // No framebuffer bound, as on a compile with nothing drawn yet, or in
    // `solium --check`: a run draws into its own, or GL refuses the draw
    // and the points come back as zeros.
    // SAFETY: `with_context` makes the context current.
    renderer
        .with_context(|context| unsafe { context.BindFramebuffer(ffi::FRAMEBUFFER, 0) })
        .map_err(|err| anyhow!("{err}"))?;
    let from = Rect::new(320.0, 180.0, 800.0, 600.0);
    let to = Rect::new(1400.0, 1040.0, 64.0, 32.0);
    let rect = |r: Rect| [r.x as f32, r.y as f32, r.w as f32, r.h as f32];
    let names = ["p_spread".to_owned()];
    let (mut worst, mut points_read) = (0.0_f64, 0_usize);
    for (name, axis) in Axis::all() {
        let (cols, rows) = Deform::Genie {
            progress: 0.0,
            spread: 1.0,
            axis,
        }
        .segments();
        for spread in [0.0_f32, 0.7, 1.4, 3.0] {
            for progress in [0.0_f32, 0.1, 0.37, 0.5, 0.83, 1.0] {
                for part in [[0.0_f32, 0.0, 1.0, 1.0], [-0.1, -0.25, 1.2, 1.5]] {
                    let uniforms = gl::MeshUniforms {
                        from: rect(from),
                        to: rect(to),
                        monitor: [0.0, 0.0, 1920.0, 1080.0],
                        part,
                        grid: [cols as f32, rows as f32],
                        progress,
                        clamped: progress,
                        direction: -1.0,
                        seed: 0.0,
                        scale: 1.0,
                        axis: solium_effects::mesh::axis_index(axis),
                        grab: [0.5, 0.5],
                        lag: [0.0, 0.0],
                    };
                    // SAFETY: the program was made in this context.
                    let placed = renderer
                        .with_context(|context| unsafe {
                            program.run_mesh(context, &uniforms, (&[spread], &names), (cols, rows))
                        })
                        .map_err(|err| anyhow!("{err}"))?
                        .map_err(|err| anyhow!("genie.vert did not run: {err}"))?;
                    let genie = Deform::Genie {
                        progress,
                        spread,
                        axis,
                    };
                    let mut at = placed.chunks_exact(2);
                    for r in 0..=rows {
                        for c in 0..=cols {
                            let u = f64::from(part[0])
                                + f64::from(part[2] - part[0]) * (f64::from(c) / f64::from(cols));
                            let v = f64::from(part[1])
                                + f64::from(part[3] - part[1]) * (f64::from(r) / f64::from(rows));
                            let (x, y) = genie.place(from, to, u, v);
                            let Some([px, py]) = at.next().map(|pair| [pair[0], pair[1]]) else {
                                return Err(anyhow!(
                                    "{name}, spread {spread}, progress {progress}: {} points, too few",
                                    placed.len() / 2
                                ));
                            };
                            let off = (f64::from(px) - x).abs().max((f64::from(py) - y).abs());
                            if !(off <= 0.01) {
                                return Err(anyhow!(
                                    "{name}, spread {spread}, progress {progress}, part {part:?}, point ({c}, {r}): the GPU put it at ({px}, {py}), the Rust genie at ({x}, {y})"
                                ));
                            }
                            worst = worst.max(off);
                            points_read += 1;
                        }
                    }
                }
            }
        }
    }
    // SAFETY: the program was made in this context.
    renderer
        .with_context(|context| unsafe { program.delete(context) })
        .map_err(|err| anyhow!("{err}"))?;
    println!("  {points_read} points, the furthest {worst:.5} px from the Rust genie's");
    Ok(())
}
