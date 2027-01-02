#![expect(
    unsafe_code,
    reason = "the warp's own GL: a program and a draw Smithay cannot make"
)]

//! The warp's program and its draw, in raw GL, and the program a backdrop
//! beneath a warp and a capture's hole are drawn with (Ruling F37, amended
//! 2026-10-14, live under motion and warps). Smithay and std only, so
//! `dev/wirecheck` compiles and draws them on a GPU (cases 11e, 11g and
//! 13i; 12j draws a folder's frag through [`triangles`] too, as
//! `effect::gl::Program::draw_warp`). Compiled between frames by `pass::Programs::warp` and
//! `pass::Programs::beneath`, latched there, and carried by each `Warp`,
//! `effect::beneath::Beneath` and `effect::beneath::Hole`.

use smithay::{
    backend::renderer::gles::ffi,
    utils::{Physical, Rectangle},
};

/// The warp's vertex shader: one text, in `solium_effects`, for this program
/// and for a folder's frag compiled into the warp (Task 29).
const VERTEX: &str = solium_effects::glsl::WARP_VERTEX;

const FRAGMENT: &str = r"
precision highp float;
uniform sampler2D tex;
uniform float alpha;
varying highp vec3 v_uvq;
varying highp float v_cut;
varying highp vec4 v_behind;
void main() {
    // The divide is the perspective correction: without it the texture is
    // interpolated affinely across each triangle and creases along the
    // diagonal they share.
    vec2 uv = v_uvq.xy / v_uvq.z;
    gl_FragColor = texture2D(tex, uv) * alpha;
    // Its back, where that is painted or not drawn (`Warp::draw`), and the
    // half of a scene's pixels this pass leaves to the other
    // (`scene3d::Scene`).
    if (v_behind.a < 1.0) {
        gl_FragColor.rgb = mix(v_behind.rgb * gl_FragColor.a, gl_FragColor.rgb, v_behind.a);
    }
    if (v_behind.a > 1.5 || (v_cut != 0.0 && (gl_FragColor.a >= 0.996) == (v_cut > 0.0))) {
        discard;
    }
}
";

/// The scissor box, in window pixels (`[x, y, w, h]` for `glScissor`), of a
/// rectangle in the frame's physical pixels: its corners through the frame's
/// projection (column-major, as `UniformMatrix3fv(…, FALSE, …)` takes it) to
/// clip space, then through the viewport, and their bounding box. Right for
/// every output transform, because the eight take axis-aligned rectangles to
/// axis-aligned ones. `warp::tests::a_damage_rectangle_scissors_where_the_projection_puts_it`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "window coordinates, rounded"
)]
pub(crate) fn scissor_box(
    projection: &[f32; 9],
    viewport: [i32; 4],
    rect: Rectangle<i32, Physical>,
) -> [i32; 4] {
    let corner = |x: i32, y: i32| {
        let (x, y) = (x as f32, y as f32);
        let clip_x = projection[0] * x + projection[3] * y + projection[6];
        let clip_y = projection[1] * x + projection[4] * y + projection[7];
        (
            viewport[0] as f32 + (clip_x + 1.0) / 2.0 * viewport[2] as f32,
            viewport[1] as f32 + (clip_y + 1.0) / 2.0 * viewport[3] as f32,
        )
    };
    let (x0, y0, x1, y1) = (
        rect.loc.x,
        rect.loc.y,
        rect.loc.x + rect.size.w,
        rect.loc.y + rect.size.h,
    );
    let points = [
        corner(x0, y0),
        corner(x1, y0),
        corner(x0, y1),
        corner(x1, y1),
    ];
    let left = points.iter().map(|p| p.0).fold(f32::MAX, f32::min).round();
    let right = points.iter().map(|p| p.0).fold(f32::MIN, f32::max).round();
    let bottom = points.iter().map(|p| p.1).fold(f32::MAX, f32::min).round();
    let top = points.iter().map(|p| p.1).fold(f32::MIN, f32::max).round();
    [
        left as i32,
        bottom as i32,
        (right - left) as i32,
        (top - bottom) as i32,
    ]
}

/// `sol_behind` of a mesh's vertices, given to whatever warp program draws it
/// next and taken from it again: with none given every program reads that
/// nothing is behind (`solium_effects::glsl::SCENE_ATTRIBUTES`).
#[must_use = "what is given is taken back"]
pub(crate) struct Behind(ffi::types::GLuint);

const BEHIND: ffi::types::GLuint = 5;

impl Behind {
    /// Four numbers a vertex, in the order the mesh is drawn in.
    ///
    /// # Safety
    /// A GL context is current.
    pub(crate) unsafe fn give(gl: &ffi::Gles2, behind: &[f32]) -> Self {
        let mut buffer = 0;
        // SAFETY: the caller's contract; the buffer is made here, and the
        // data is read while the slice is borrowed.
        unsafe {
            gl.GenBuffers(1, &raw mut buffer);
            gl.BindBuffer(ffi::ARRAY_BUFFER, buffer);
            gl.BufferData(
                ffi::ARRAY_BUFFER,
                isize::try_from(std::mem::size_of_val(behind)).unwrap_or(0),
                behind.as_ptr().cast(),
                ffi::STREAM_DRAW,
            );
            gl.EnableVertexAttribArray(BEHIND);
            gl.VertexAttribPointer(BEHIND, 4, ffi::FLOAT, ffi::FALSE, 0, std::ptr::null());
            gl.VertexAttribDivisor(BEHIND, 0);
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
        }
        Self(buffer)
    }

    /// # Safety
    /// The context it was given in is current.
    pub(crate) unsafe fn take(self, gl: &ffi::Gles2) {
        // SAFETY: the caller's contract; the name is `give`'s.
        unsafe {
            gl.DisableVertexAttribArray(BEHIND);
            gl.VertexAttrib4f(BEHIND, 0.0, 0.0, 0.0, 1.0);
            gl.DeleteBuffers(1, &raw const self.0);
        }
    }
}

/// The compiled warp program: GL names only, so `Copy`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Program {
    id: ffi::types::GLuint,
    projection: ffi::types::GLint,
    tex: ffi::types::GLint,
    alpha: ffi::types::GLint,
    position: ffi::types::GLuint,
    uvq: ffi::types::GLuint,
    buffer: ffi::types::GLuint,
}

impl Program {
    /// Compile and link, or say which stage failed.
    ///
    /// # Safety
    /// A GL context is current: inside `with_context`.
    pub(crate) unsafe fn compile(gl: &ffi::Gles2) -> Result<Self, &'static str> {
        // SAFETY: the caller's contract.
        unsafe {
            let id = link(
                gl,
                (VERTEX, FRAGMENT),
                (
                    "the warp's vertex shader did not compile",
                    "the warp's fragment shader did not compile",
                    "the warp program did not link",
                ),
            )?;
            let (position, uvq, buffer) = attributes(gl, id);
            Ok(Self {
                id,
                projection: gl.GetUniformLocation(id, c"projection".as_ptr().cast()),
                tex: gl.GetUniformLocation(id, c"tex".as_ptr().cast()),
                alpha: gl.GetUniformLocation(id, c"alpha".as_ptr().cast()),
                position,
                uvq,
                buffer,
            })
        }
    }

    /// Draw `vertices` (x, y, u·q, v·q, q per vertex, physical pixels) with
    /// `texture`, through `projection`: once, or with `scissors` (window
    /// boxes, from [`scissor_box`]) once under each.
    ///
    /// # Safety
    /// A GL context is current, and every name is this context's.
    pub(crate) unsafe fn draw(
        &self,
        gl: &ffi::Gles2,
        projection: &[f32; 9],
        texture: ffi::types::GLuint,
        vertices: Vertices<'_>,
        alpha: f32,
        scissors: &[[i32; 4]],
    ) {
        // SAFETY: the caller's contract.
        unsafe {
            gl.UseProgram(self.id);
            gl.UniformMatrix3fv(self.projection, 1, ffi::FALSE, projection.as_ptr());
            gl.Uniform1f(self.alpha, alpha);
            bind_texture(gl, 0, texture);
            gl.Uniform1i(self.tex, 0);

            gl.Enable(ffi::BLEND);
            gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA);

            triangles(
                gl,
                (self.buffer, self.position, Some(self.uvq)),
                vertices,
                scissors,
            );
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.UseProgram(0);
        }
    }
}

const BENEATH_VERTEX: &str = r"
precision highp float;
uniform mat3 projection;
attribute vec2 position;
attribute vec3 uvq;
varying highp vec3 v_uvq;
// Where the vertex is in the frame's own pixels: what the backdrop is
// sampled at, linear on the screen as it should be.
varying highp vec2 v_screen;
// As `solium_effects::glsl::WARP_VERTEX` has them.
attribute float sol_near;
attribute float sol_cut;
varying highp float v_cut;
void main() {
    vec3 clip = projection * vec3(position, 1.0);
    gl_Position = vec4(clip.xy, sol_near, 1.0);
    v_uvq = uvq;
    v_screen = position;
    v_cut = sol_cut;
}
";

const BENEATH_FRAGMENT: &str = concat!(
    r"
precision highp float;
uniform sampler2D tex;
uniform float alpha;
uniform vec4 screen_map;
uniform vec4 mask_rect;
uniform vec4 mask_radii;
uniform vec2 mask_size;
uniform float mask_smoothing;
uniform float erase;
varying highp vec3 v_uvq;
varying highp vec2 v_screen;
varying highp float v_cut;
",
    solium_effects::corner_glsl!(),
    r"void main() {
    // Where the fragment is in the pane's own capture: the mesh's texture
    // coordinate, divided for perspective as the warp divides it, then
    // MASKED_TEXTURE's rounded rectangle.
    vec2 px = (v_uvq.xy / v_uvq.z) * mask_size - mask_rect.xy;
    vec2 half_size = mask_rect.zw * 0.5;
    vec2 at = px - half_size;
    float picked = at.x < 0.0 ? (at.y < 0.0 ? mask_radii.x : mask_radii.z) : (at.y < 0.0 ? mask_radii.y : mask_radii.w);
    float r = min(picked, min(half_size.x, half_size.y));
    float away = solium_rounded(at, half_size, r, mask_smoothing);
    float coverage = clamp(0.5 - away, 0.0, 1.0);
    if (erase > 0.5) {
        // Blended ZERO, ONE_MINUS_SRC_ALPHA: what is below is taken out.
        gl_FragColor = vec4(coverage);
        return;
    }
    // The backdrop where the fragment itself is: a memo spans the monitor,
    // a T2 result its place's box (ScreenMap).
    gl_FragColor = texture2D(tex, v_screen * screen_map.xy + screen_map.zw) * (alpha * coverage);
    if (v_cut != 0.0 && (gl_FragColor.a >= 0.996) == (v_cut > 0.0)) {
        discard;
    }
}
",
);

/// What a [`BeneathProgram`] draws: a backdrop sampled where each fragment
/// is, `map` a `ScreenMap`'s `(mul, add)` and `alpha` the pane's opacity;
/// or a hole, what is below taken out in the mask's shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Draw {
    Backdrop { map: [f32; 4], alpha: f32 },
    Erase,
}

/// The compiled beneath program (Ruling F37): GL names only, so `Copy`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BeneathProgram {
    id: ffi::types::GLuint,
    projection: ffi::types::GLint,
    tex: ffi::types::GLint,
    alpha: ffi::types::GLint,
    screen_map: ffi::types::GLint,
    mask_rect: ffi::types::GLint,
    mask_radii: ffi::types::GLint,
    mask_smoothing: ffi::types::GLint,
    mask_size: ffi::types::GLint,
    erase: ffi::types::GLint,
    position: ffi::types::GLuint,
    uvq: ffi::types::GLuint,
    buffer: ffi::types::GLuint,
}

impl BeneathProgram {
    /// Compile and link, or say which stage failed.
    ///
    /// # Safety
    /// A GL context is current: inside `with_context`.
    pub(crate) unsafe fn compile(gl: &ffi::Gles2) -> Result<Self, &'static str> {
        // SAFETY: the caller's contract.
        unsafe {
            let id = link(
                gl,
                (BENEATH_VERTEX, BENEATH_FRAGMENT),
                (
                    "the beneath program's vertex shader did not compile",
                    "the beneath program's fragment shader did not compile",
                    "the beneath program did not link",
                ),
            )?;
            let (position, uvq, buffer) = attributes(gl, id);
            let at = |name: &std::ffi::CStr| gl.GetUniformLocation(id, name.as_ptr().cast());
            Ok(Self {
                id,
                projection: at(c"projection"),
                tex: at(c"tex"),
                alpha: at(c"alpha"),
                screen_map: at(c"screen_map"),
                mask_rect: at(c"mask_rect"),
                mask_radii: at(c"mask_radii"),
                mask_smoothing: at(c"mask_smoothing"),
                mask_size: at(c"mask_size"),
                erase: at(c"erase"),
                position,
                uvq,
                buffer,
            })
        }
    }

    /// Draw `vertices` (x, y, u·q, v·q, q per vertex, physical pixels)
    /// through `projection`, cut by `mask` (the rect, radii and size of
    /// `fragment::MASKED_TEXTURE`, in the texture coordinates' pixels):
    /// `texture` sampled at each fragment's own position for a backdrop,
    /// blended `ONE, ONE_MINUS_SRC_ALPHA`; for a hole no texture, blended
    /// `ZERO, ONE_MINUS_SRC_ALPHA`, then put back to what smithay expects.
    /// Once, or once under each of `scissors`.
    ///
    /// # Safety
    /// A GL context is current, and every name is this context's.
    #[expect(
        clippy::too_many_arguments,
        reason = "the warp's draw, and the mask and what is drawn"
    )]
    pub(crate) unsafe fn draw(
        &self,
        gl: &ffi::Gles2,
        projection: &[f32; 9],
        texture: ffi::types::GLuint,
        vertices: Vertices<'_>,
        draw: Draw,
        (rect, radii, size, smoothing): ([f32; 4], [f32; 4], [f32; 2], f32),
        scissors: &[[i32; 4]],
    ) {
        // SAFETY: the caller's contract.
        unsafe {
            gl.UseProgram(self.id);
            gl.UniformMatrix3fv(self.projection, 1, ffi::FALSE, projection.as_ptr());
            gl.Uniform4f(self.mask_rect, rect[0], rect[1], rect[2], rect[3]);
            gl.Uniform4f(self.mask_radii, radii[0], radii[1], radii[2], radii[3]);
            gl.Uniform2f(self.mask_size, size[0], size[1]);
            gl.Uniform1f(self.mask_smoothing, smoothing);
            gl.Enable(ffi::BLEND);
            match draw {
                Draw::Backdrop { map, alpha } => {
                    gl.Uniform1f(self.erase, 0.0);
                    gl.Uniform1f(self.alpha, alpha);
                    gl.Uniform4f(self.screen_map, map[0], map[1], map[2], map[3]);
                    bind_texture(gl, 0, texture);
                    gl.Uniform1i(self.tex, 0);
                    gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA);
                }
                Draw::Erase => {
                    gl.Uniform1f(self.erase, 1.0);
                    gl.BlendFunc(ffi::ZERO, ffi::ONE_MINUS_SRC_ALPHA);
                }
            }
            triangles(
                gl,
                (self.buffer, self.position, Some(self.uvq)),
                vertices,
                scissors,
            );
            gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.UseProgram(0);
        }
    }
}

/// An item's picture through its mesh, cut to its rounded rectangle and read
/// with `samples` along each side, so one drawn small is the mean of all of
/// it (`thumbnail::samples`).
const PICTURE_FRAGMENT: &str = concat!(
    r"
precision highp float;
uniform sampler2D tex;
uniform float alpha;
uniform vec4 mask_radii;
uniform vec2 mask_size;
uniform float mask_smoothing;
uniform vec2 samples;
uniform vec4 under;
uniform vec3 card;
uniform vec4 part;
varying highp vec3 v_uvq;
varying highp vec2 v_screen;
",
    solium_effects::corner_glsl!(),
    r"void main() {
    vec2 uv = v_uvq.xy / v_uvq.z;
    vec2 middle = mask_size * 0.5;
    vec2 at = uv * mask_size - middle;
    float picked = at.x < 0.0 ? (at.y < 0.0 ? mask_radii.x : mask_radii.z) : (at.y < 0.0 ? mask_radii.y : mask_radii.w);
    float r = min(picked, min(middle.x, middle.y));
    float away = solium_rounded(at, middle, r, mask_smoothing);
    float coverage = clamp(0.5 - away, 0.0, 1.0);
    vec2 apart = 1.0 / (mask_size * samples);
    vec2 first = uv - 0.5 / mask_size + 0.5 * apart;
    vec4 sum = vec4(0.0);
    for (int y = 0; y < 8; y++) {
        if (float(y) >= samples.y) break;
        for (int x = 0; x < 8; x++) {
            if (float(x) >= samples.x) break;
            sum += texture2D(tex, part.xy + (first + vec2(float(x), float(y)) * apart) * part.zw);
        }
    }
    vec4 picture = sum / (samples.x * samples.y);
    // As much as leaves nothing of the desktop in the smoothed edge of a hole
    // in the card the picture is on (`thumbnail::Share`).
    float shown = card.x * coverage;
    float on_card = card.z * shown / max(1.0 - card.z * card.y * (1.0 - shown), 1e-3);
    float share = clamp(max(alpha * coverage, on_card), 0.0, 1.0);
    gl_FragColor = (picture + under * (1.0 - picture.a)) * share;
}
",
);

/// The compiled program a thumbnail is drawn with: GL names only, so `Copy`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PictureProgram {
    id: ffi::types::GLuint,
    projection: ffi::types::GLint,
    tex: ffi::types::GLint,
    alpha: ffi::types::GLint,
    mask_radii: ffi::types::GLint,
    mask_smoothing: ffi::types::GLint,
    mask_size: ffi::types::GLint,
    samples: ffi::types::GLint,
    under: ffi::types::GLint,
    card: ffi::types::GLint,
    part: ffi::types::GLint,
    position: ffi::types::GLuint,
    uvq: ffi::types::GLuint,
    buffer: ffi::types::GLuint,
}

impl PictureProgram {
    /// Compile and link, or say which stage failed.
    ///
    /// # Safety
    /// A GL context is current: inside `with_context`.
    pub(crate) unsafe fn compile(gl: &ffi::Gles2) -> Result<Self, &'static str> {
        // SAFETY: the caller's contract.
        unsafe {
            let id = link(
                gl,
                (BENEATH_VERTEX, PICTURE_FRAGMENT),
                (
                    "the thumbnails' vertex shader did not compile",
                    "the thumbnails' fragment shader did not compile",
                    "the thumbnails' program did not link",
                ),
            )?;
            let (position, uvq, buffer) = attributes(gl, id);
            let at = |name: &std::ffi::CStr| gl.GetUniformLocation(id, name.as_ptr().cast());
            Ok(Self {
                id,
                projection: at(c"projection"),
                tex: at(c"tex"),
                alpha: at(c"alpha"),
                mask_radii: at(c"mask_radii"),
                mask_smoothing: at(c"mask_smoothing"),
                mask_size: at(c"mask_size"),
                samples: at(c"samples"),
                under: at(c"under"),
                card: at(c"card"),
                part: at(c"part"),
                position,
                uvq,
                buffer,
            })
        }
    }

    /// Draw `texture` over `vertices` (as [`BeneathProgram::draw`]'s), cut to
    /// the rounded rectangle of `size` and `radii`, as `thumbnail::Share` has
    /// it, under each of `scissors`.
    ///
    /// # Safety
    /// A GL context is current, and every name is this context's.
    #[expect(
        clippy::too_many_arguments,
        reason = "the warp's draw, its shape and how it is read"
    )]
    pub(crate) unsafe fn draw(
        &self,
        gl: &ffi::Gles2,
        projection: &[f32; 9],
        texture: ffi::types::GLuint,
        vertices: &[f32],
        (size, radii, smoothing): ([f32; 2], [f32; 4], f32),
        ((alpha, card), under): ((f32, [f32; 3]), [f32; 4]),
        (samples, part): ([f32; 2], [f32; 4]),
        scissors: &[[i32; 4]],
    ) {
        // SAFETY: the caller's contract.
        unsafe {
            gl.UseProgram(self.id);
            gl.UniformMatrix3fv(self.projection, 1, ffi::FALSE, projection.as_ptr());
            gl.Uniform4f(self.mask_radii, radii[0], radii[1], radii[2], radii[3]);
            gl.Uniform2f(self.mask_size, size[0], size[1]);
            gl.Uniform1f(self.mask_smoothing, smoothing);
            gl.Uniform2f(self.samples, samples[0], samples[1]);
            gl.Uniform1f(self.alpha, alpha);
            gl.Uniform4f(self.under, under[0], under[1], under[2], under[3]);
            gl.Uniform3f(self.card, card[0], card[1], card[2]);
            gl.Uniform4f(self.part, part[0], part[1], part[2], part[3]);
            bind_texture(gl, 0, texture);
            gl.Uniform1i(self.tex, 0);
            gl.Enable(ffi::BLEND);
            gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA);
            triangles(
                gl,
                (self.buffer, self.position, Some(self.uvq)),
                vertices.into(),
                scissors,
            );
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.UseProgram(0);
        }
    }
}

/// A window on its way out of an item of a scene or back into it
/// (`crate::body`), in the body's own pixels: one thing of it at a time, by
/// `kind`. Every rounded rectangle is measured as [`BENEATH_FRAGMENT`]
/// measures one.
///
/// The window's picture is laid to the body's width inside it, and its edge
/// with all that is past it (a border, a shadow) is read along the body's
/// own edge: each point through the nearest point of the edge, at the same
/// share of the same side or the same angle of the same corner. So a shadow
/// goes round a body of any shape and is not stretched with it, and a body
/// of the window's own shape reads every pixel where it is. The body's
/// corners ease into its sides as the item's do (`smoothing`); where they do,
/// the window's edge is read that much further out, `bend`.
const BODY_FRAGMENT: &str = concat!(
    r"
precision highp float;
uniform sampler2D tex;
uniform sampler2D other;
uniform float kind;
uniform float alpha;
uniform vec4 span;
uniform vec2 body;
uniform vec4 radii;
uniform vec2 pane;
uniform vec4 pane_radii;
uniform vec4 lies;
uniform vec4 map;
uniform vec4 tile;
uniform vec2 inner;
uniform vec4 second_lies;
uniform vec4 second_tile;
uniform vec2 second_inner;
uniform vec2 sheets;
uniform vec2 second_sheets;
uniform vec4 fill;
uniform float slack;
uniform float mixed;
uniform float edge;
varying highp vec3 v_uvq;
varying highp vec2 v_screen;
uniform float smoothing;
uniform float pane_smoothing;
",
    solium_effects::corner_glsl!(),
    r"
float corner(vec2 at, vec4 of) {
    return at.x < 0.0 ? (at.y < 0.0 ? of.x : of.z) : (at.y < 0.0 ? of.y : of.w);
}
float away(vec2 at, vec2 middle, vec4 of, float eases) {
    return solium_rounded(at, middle, min(corner(at, of), min(middle.x, middle.y)), eases);
}
// The mean over a fragment of a picture drawn `by` times its size. Each
// reading is the mean of two by two pixels already, so down to two fifths
// four of them leave none of the picture out.
vec4 capture(vec2 q, float by) {
    if (by > 0.75) return texture2D(tex, q * map.xy + map.zw);
    vec4 sum = vec4(0.0);
    if (by > 0.4) {
        vec2 off = vec2(0.25 / by, -0.25 / by);
        sum += texture2D(tex, (q + off.xx) * map.xy + map.zw);
        sum += texture2D(tex, (q + off.xy) * map.xy + map.zw);
        sum += texture2D(tex, (q + off.yx) * map.xy + map.zw);
        sum += texture2D(tex, (q + off.yy) * map.xy + map.zw);
        return sum * 0.25;
    }
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            vec2 off = (vec2(float(x), float(y)) - 1.5) / (4.0 * by);
            sum += texture2D(tex, (q + off) * map.xy + map.zw);
        }
    }
    return sum / 16.0;
}
// A lifted picture where `p` is in the place it lies in: nothing past its
// own pixels.
vec4 one(sampler2D from, vec2 w, vec4 on, vec2 whole) {
    vec2 inside = clamp(min(w, on.zw - w) + 0.5, 0.0, 1.0);
    vec2 at = clamp(w, vec2(0.5), on.zw - 0.5);
    return texture2D(from, (on.xy + at) / whole) * (inside.x * inside.y);
}
vec4 lifted(sampler2D from, vec2 p, vec4 lie, vec4 on, vec2 begins, vec2 whole) {
    vec2 w = (p - lie.xy) / lie.zw + begins;
    float by = min(lie.z, lie.w);
    if (by > 0.75) return one(from, w, on, whole);
    vec4 sum = vec4(0.0);
    if (by > 0.4) {
        vec4 off = vec4(0.25, 0.25, -0.25, -0.25) / lie.zwzw;
        sum += one(from, w + off.xy, on, whole);
        sum += one(from, w + off.xw, on, whole);
        sum += one(from, w + off.zy, on, whole);
        sum += one(from, w + off.zw, on, whole);
        return sum * 0.25;
    }
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            vec2 off = (vec2(float(x), float(y)) - 1.5) / (4.0 * lie.zw);
            sum += one(from, w + off, on, whole);
        }
    }
    return sum / 16.0;
}
void main() {
    vec2 p = span.xy + (v_uvq.xy / v_uvq.z) * span.zw;
    vec2 middle = body * 0.5;
    vec2 at = p - middle;
    float d = away(at, middle, radii, smoothing);
    if (kind < 0.5) {
        // The glass: a backdrop sampled where the body is, before it leans.
        gl_FragColor = texture2D(tex, p * map.xy + map.zw) * (alpha * clamp(0.5 - d, 0.0, 1.0));
        return;
    }
    if (kind < 1.5) {
        // Most of it is inside, where nothing of the edge is read.
        float along_edge = clamp(d + edge + 1.0, 0.0, 1.0);
        if (along_edge <= 0.0) {
            gl_FragColor = capture((p - lies.xy) / lies.z, lies.z) * alpha;
            return;
        }
        float r = min(corner(at, radii), min(middle.x, middle.y));
        vec2 half_pane = pane * 0.5;
        float to = min(corner(at, pane_radii), min(half_pane.x, half_pane.y));
        vec2 along = middle - vec2(r);
        vec2 along_pane = half_pane - vec2(to);
        vec2 past = abs(at) - along;
        float bend = smoothing > 0.0 ? d - away(at, middle, radii, 0.0) : 0.0;
        vec2 q;
        if (past.x > 0.0 && past.y > 0.0) {
            float far = length(past);
            q = along_pane + past / max(far, 1e-4) * max(to + far - r + bend, 0.0);
        } else if (past.x - r > past.y - r) {
            q = vec2(half_pane.x + abs(at.x) - middle.x + bend,
                     abs(at.y) * along_pane.y / max(along.y, 1e-4));
        } else {
            q = vec2(abs(at.x) * along_pane.x / max(along.x, 1e-4),
                     half_pane.y + abs(at.y) - middle.y + bend);
        }
        q = half_pane + sign(at) * q;
        // Softened where the capture ends, which for a window with nothing
        // past its edge is that edge.
        vec2 from = q * map.xy + map.zw;
        vec2 inside = clamp(min(from, 1.0 - from) / map.xy + 0.5, 0.0, 1.0);
        vec4 rim = texture2D(tex, from) * (inside.x * inside.y);
        vec4 within = capture((p - lies.xy) / lies.z, lies.z);
        gl_FragColor = mix(within, rim, along_edge) * alpha;
        return;
    }
    if (kind < 2.5) {
        vec4 picture = lifted(tex, p, lies, tile, inner, sheets)
            * clamp(0.5 + slack - d, 0.0, 1.0);
        vec4 rest = fill * clamp(0.5 - d, 0.0, 1.0);
        gl_FragColor = (picture + rest * (1.0 - picture.a)) * alpha;
        return;
    }
    // A part, over its own place: the one end's picture and the other's.
    vec4 small = mixed < 1.0 ? lifted(tex, p, lies, tile, inner, sheets) : vec4(0.0);
    vec4 large = mixed > 0.0 ? lifted(other, p, second_lies, second_tile, second_inner, second_sheets)
                             : vec4(0.0);
    // One that its place is too short for fades before its end (`map.zw`), and
    // none is drawn past the body, whose corner is `map.xy` from its own.
    if (map.z > 0.01) small *= clamp((body.x - p.x) / map.z, 0.0, 1.0);
    if (map.w > 0.01) large *= clamp((body.x - p.x) / map.w, 0.0, 1.0);
    vec2 half_pane = pane * 0.5;
    float past = away(p + map.xy - half_pane, half_pane, pane_radii, pane_smoothing);
    gl_FragColor = mix(small, large, mixed)
        * (alpha * clamp(0.5 + slack - d, 0.0, 1.0) * clamp(1.0 - past, 0.0, 1.0));
}
"
);

/// A picture in a scene's own, for [`Body`]: the sheet it is on with its size
/// in pixels, its tile there, where in the tile it begins, and where it lies
/// in the body: its corner and how many times its size it is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Lies {
    pub(crate) sheet: [f32; 2],
    pub(crate) tile: [f32; 4],
    pub(crate) inner: [f32; 2],
    pub(crate) lies: [f32; 4],
}

/// One thing drawn of a body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Body {
    /// A backdrop, sampled at `p * map.xy + map.zw`.
    Glass { map: [f32; 4] },
    /// The window's capture: the window's size and corners, where its picture
    /// lies inside, and the capture's map. `edge` is how many pixels in from
    /// its edge are read along it.
    Window {
        pane: [f32; 2],
        radii: [f32; 4],
        lies: [f32; 3],
        map: [f32; 4],
        edge: f32,
    },
    /// The item, with its colour round it.
    Item {
        of: Lies,
        fill: [f32; 4],
        slack: f32,
    },
    /// A part: the item's picture of it, the window's, and how much of the
    /// second.
    Part {
        small: Lies,
        large: Lies,
        /// How many pixels before the end of its place either is faded in.
        fades: [f32; 2],
        /// The body it is in, its size and corners, and where in it the part
        /// is: nothing of a part is drawn past the body.
        body: [f32; 2],
        radii: [f32; 4],
        smoothing: f32,
        corner: [f32; 2],
        mixed: f32,
        slack: f32,
    },
}

/// The names of [`BODY_FRAGMENT`]'s uniforms, in [`BodyProgram::at`]'s order.
const BODY_UNIFORMS: [&std::ffi::CStr; 25] = [
    c"projection",
    c"tex",
    c"other",
    c"kind",
    c"alpha",
    c"span",
    c"body",
    c"radii",
    c"pane",
    c"pane_radii",
    c"lies",
    c"map",
    c"tile",
    c"inner",
    c"second_lies",
    c"second_tile",
    c"second_inner",
    c"sheets",
    c"second_sheets",
    c"fill",
    c"slack",
    c"mixed",
    c"edge",
    c"smoothing",
    c"pane_smoothing",
];

/// The compiled body program: GL names only, so `Copy`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BodyProgram {
    id: ffi::types::GLuint,
    at: [ffi::types::GLint; BODY_UNIFORMS.len()],
    position: ffi::types::GLuint,
    uvq: ffi::types::GLuint,
    buffer: ffi::types::GLuint,
}

impl BodyProgram {
    /// Compile and link, or say which stage failed.
    ///
    /// # Safety
    /// A GL context is current: inside `with_context`.
    pub(crate) unsafe fn compile(gl: &ffi::Gles2) -> Result<Self, &'static str> {
        // SAFETY: the caller's contract.
        unsafe {
            let id = link(
                gl,
                (BENEATH_VERTEX, BODY_FRAGMENT),
                (
                    "the body's vertex shader did not compile",
                    "the body's fragment shader did not compile",
                    "the body's program did not link",
                ),
            )?;
            let (position, uvq, buffer) = attributes(gl, id);
            Ok(Self {
                id,
                at: BODY_UNIFORMS.map(|name| gl.GetUniformLocation(id, name.as_ptr().cast())),
                position,
                uvq,
                buffer,
            })
        }
    }

    /// Draw `what` over `vertices` (as [`BeneathProgram::draw`]'s), whose
    /// texture coordinates run over `span` of the body of `size` and `radii`,
    /// eased into its sides by `smoothing` (of the part's own place, for a
    /// part), at `alpha`, under each of `scissors`.
    ///
    /// # Safety
    /// A GL context is current, and every name is this context's.
    #[expect(
        clippy::too_many_arguments,
        reason = "the warp's draw, its shape and what is drawn"
    )]
    pub(crate) unsafe fn draw(
        &self,
        gl: &ffi::Gles2,
        projection: &[f32; 9],
        (texture, other): (ffi::types::GLuint, Option<ffi::types::GLuint>),
        vertices: &[f32],
        (span, size, radii, smoothing): ([f32; 4], [f32; 2], [f32; 4], f32),
        (what, alpha): (&Body, f32),
        scissors: &[[i32; 4]],
    ) {
        // SAFETY: the caller's contract.
        unsafe {
            gl.UseProgram(self.id);
            let [
                whole,
                tex,
                second,
                kind,
                opacity,
                over,
                body,
                corners,
                pane,
                pane_radii,
                lies,
                map,
                tile,
                inner,
                second_lies,
                second_tile,
                second_inner,
                sheets,
                second_sheets,
                fill,
                slack,
                mixed,
                edge,
                eases,
                pane_eases,
            ] = self.at;
            let four = |at, of: [f32; 4]| gl.Uniform4f(at, of[0], of[1], of[2], of[3]);
            let two = |at, of: [f32; 2]| gl.Uniform2f(at, of[0], of[1]);
            gl.UniformMatrix3fv(whole, 1, ffi::FALSE, projection.as_ptr());
            gl.Uniform1f(opacity, alpha);
            four(over, span);
            two(body, size);
            four(corners, radii);
            gl.Uniform1f(eases, smoothing);
            let first = |of: &Lies| {
                four(lies, of.lies);
                four(tile, of.tile);
                two(inner, of.inner);
                two(sheets, of.sheet);
            };
            match what {
                Body::Glass { map: to } => {
                    gl.Uniform1f(kind, 0.0);
                    four(map, *to);
                }
                Body::Window {
                    pane: own,
                    radii: own_radii,
                    lies: at,
                    map: to,
                    edge: band,
                } => {
                    gl.Uniform1f(kind, 1.0);
                    two(pane, *own);
                    four(pane_radii, *own_radii);
                    four(lies, [at[0], at[1], at[2], at[2]]);
                    four(map, *to);
                    gl.Uniform1f(edge, *band);
                }
                Body::Item {
                    of,
                    fill: colour,
                    slack: room,
                } => {
                    gl.Uniform1f(kind, 2.0);
                    first(of);
                    four(fill, *colour);
                    gl.Uniform1f(slack, *room);
                }
                Body::Part {
                    small,
                    large,
                    fades,
                    body: of,
                    radii: round,
                    smoothing: of_eases,
                    corner,
                    mixed: share,
                    slack: room,
                } => {
                    gl.Uniform1f(kind, 3.0);
                    first(small);
                    four(second_lies, large.lies);
                    four(second_tile, large.tile);
                    two(second_inner, large.inner);
                    two(second_sheets, large.sheet);
                    two(pane, *of);
                    four(pane_radii, *round);
                    gl.Uniform1f(pane_eases, *of_eases);
                    four(map, [corner[0], corner[1], fades[0], fades[1]]);
                    gl.Uniform1f(mixed, *share);
                    gl.Uniform1f(slack, *room);
                }
            }
            bind_texture(gl, 1, other.unwrap_or(texture));
            gl.Uniform1i(second, 1);
            bind_texture(gl, 0, texture);
            gl.Uniform1i(tex, 0);
            gl.Enable(ffi::BLEND);
            gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA);
            triangles(
                gl,
                (self.buffer, self.position, Some(self.uvq)),
                vertices.into(),
                scissors,
            );
            gl.ActiveTexture(ffi::TEXTURE1);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.ActiveTexture(ffi::TEXTURE0);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.UseProgram(0);
        }
    }
}

/// Bind `texture` on `unit`, clamped and linear, as every warp program
/// samples it, leaving `unit` active.
///
/// # Safety
/// A GL context is current, and `texture` is its.
pub(crate) unsafe fn bind_texture(gl: &ffi::Gles2, unit: u32, texture: ffi::types::GLuint) {
    // SAFETY: the caller's contract.
    unsafe {
        gl.ActiveTexture(ffi::TEXTURE0 + unit);
        gl.BindTexture(ffi::TEXTURE_2D, texture);
        // Clamped, so the divide landing a hair outside 0..1 at an edge
        // samples the edge rather than wrapping to the far side.
        gl.TexParameteri(
            ffi::TEXTURE_2D,
            ffi::TEXTURE_WRAP_S,
            i32::try_from(ffi::CLAMP_TO_EDGE).unwrap_or_default(),
        );
        gl.TexParameteri(
            ffi::TEXTURE_2D,
            ffi::TEXTURE_WRAP_T,
            i32::try_from(ffi::CLAMP_TO_EDGE).unwrap_or_default(),
        );
        // Linear, and explicitly: a texture whose min filter still wants
        // mipmaps -- the GL default, and what `create_buffer` hands back --
        // is incomplete, and an incomplete texture samples as opaque
        // black. That reads as "the capture drew nothing" and sends you
        // looking in entirely the wrong place.
        gl.TexParameteri(
            ffi::TEXTURE_2D,
            ffi::TEXTURE_MIN_FILTER,
            i32::try_from(ffi::LINEAR).unwrap_or_default(),
        );
        gl.TexParameteri(
            ffi::TEXTURE_2D,
            ffi::TEXTURE_MAG_FILTER,
            i32::try_from(ffi::LINEAR).unwrap_or_default(),
        );
    }
}

/// What a mesh is drawn from: its vertices, sent for this draw alone, or a
/// buffer that holds them already, and how many there are.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Vertices<'a> {
    Sent(&'a [f32]),
    Held(ffi::types::GLuint, i32),
}

impl<'a> From<&'a [f32]> for Vertices<'a> {
    fn from(vertices: &'a [f32]) -> Self {
        Self::Sent(vertices)
    }
}

impl<'a> From<&'a Vec<f32>> for Vertices<'a> {
    fn from(vertices: &'a Vec<f32>) -> Self {
        Self::Sent(vertices)
    }
}

/// Draw `vertices` (x, y, u·q, v·q, q per vertex) as triangles through the
/// bound program, from `buffer` into its `position` and `uvq` attributes,
/// `uvq` none for a program that reads no texture coordinate (a pixel
/// program whose frag reads no `uv`, which the driver drops it from,
/// wirecheck case 12j): once, or once under each of `scissors`; then put
/// back what smithay expects to find.
///
/// # Safety
/// A GL context is current, a program reading `position` (and `uvq`, when
/// given) is in use, and every name is this context's.
pub(crate) unsafe fn triangles(
    gl: &ffi::Gles2,
    (buffer, position, uvq): (
        ffi::types::GLuint,
        ffi::types::GLuint,
        Option<ffi::types::GLuint>,
    ),
    vertices: Vertices<'_>,
    scissors: &[[i32; 4]],
) {
    // SAFETY: the caller's contract.
    unsafe {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a mesh is thousands of vertices, not billions"
        )]
        let count = match vertices {
            Vertices::Sent(vertices) => {
                gl.BindBuffer(ffi::ARRAY_BUFFER, buffer);
                gl.BufferData(
                    ffi::ARRAY_BUFFER,
                    isize::try_from(std::mem::size_of_val(vertices)).unwrap_or_default(),
                    vertices.as_ptr().cast(),
                    ffi::STREAM_DRAW,
                );
                (vertices.len() / 5) as i32
            }
            Vertices::Held(held, count) => {
                gl.BindBuffer(ffi::ARRAY_BUFFER, held);
                count
            }
        };

        let stride = i32::try_from(5 * std::mem::size_of::<f32>()).unwrap_or_default();
        gl.EnableVertexAttribArray(position);
        gl.VertexAttribPointer(
            position,
            2,
            ffi::FLOAT,
            ffi::FALSE,
            stride,
            std::ptr::null(),
        );
        if let Some(uvq) = uvq {
            gl.EnableVertexAttribArray(uvq);
            gl.VertexAttribPointer(
                uvq,
                3,
                ffi::FLOAT,
                ffi::FALSE,
                stride,
                (2 * std::mem::size_of::<f32>()) as *const _,
            );
        }

        // Per vertex, not per instance. The divisor is state on the
        // attribute *index*, not on the program, and Smithay draws its own
        // elements instanced with a divisor of 1 on index 1 -- which is
        // where `uvq` happens to land. Inherit that and every vertex reads
        // corner 0's texture coordinate, so the whole quad samples one
        // texel: the window renders as a single flat colour, geometry
        // perfectly correct, which is a memorably confusing way to fail.
        gl.VertexAttribDivisor(position, 0);
        if let Some(uvq) = uvq {
            gl.VertexAttribDivisor(uvq, 0);
        }

        if scissors.is_empty() {
            gl.DrawArrays(ffi::TRIANGLES, 0, count);
        } else {
            // Once per damage rectangle: drawing the whole mesh under
            // partial damage blends its translucent pixels a second time
            // over the copy already there (wirecheck case 11g). The box
            // smithay left is put back: it leaves the scissor on at the
            // whole output (`gles/mod.rs:2058-2059`).
            let mut saved = [0_i32; 4];
            gl.GetIntegerv(ffi::SCISSOR_BOX, saved.as_mut_ptr());
            gl.Enable(ffi::SCISSOR_TEST);
            for [x, y, w, h] in scissors {
                gl.Scissor(*x, *y, *w, *h);
                gl.DrawArrays(ffi::TRIANGLES, 0, count);
            }
            gl.Scissor(saved[0], saved[1], saved[2], saved[3]);
        }

        // Put back what Smithay expects to find: it does not re-bind
        // everything per element, so leaving our buffer and attributes
        // enabled corrupts whatever draws next.
        gl.DisableVertexAttribArray(position);
        if let Some(uvq) = uvq {
            gl.DisableVertexAttribArray(uvq);
        }
        gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
    }
}

/// Compile both stages and link them, or say which failed, in `what`'s
/// words: (vertex, fragment, link).
///
/// # Safety
/// A GL context is current: inside `with_context`.
pub(crate) unsafe fn link(
    gl: &ffi::Gles2,
    (vertex, fragment): (&str, &str),
    what: (&'static str, &'static str, &'static str),
) -> Result<ffi::types::GLuint, &'static str> {
    // SAFETY: the caller's contract.
    unsafe {
        let vertex = compile_stage(gl, ffi::VERTEX_SHADER, vertex).ok_or(what.0)?;
        let fragment = compile_stage(gl, ffi::FRAGMENT_SHADER, fragment).ok_or(what.1)?;
        let id = gl.CreateProgram();
        gl.AttachShader(id, vertex);
        gl.AttachShader(id, fragment);
        for (at, name) in solium_effects::glsl::SCENE_ATTRIBUTES {
            gl.BindAttribLocation(id, at, name.as_ptr().cast());
        }
        gl.LinkProgram(id);
        gl.DeleteShader(vertex);
        gl.DeleteShader(fragment);

        let mut linked = 0;
        gl.GetProgramiv(id, ffi::LINK_STATUS, &raw mut linked);
        if linked == 0 {
            gl.DeleteProgram(id);
            return Err(what.2);
        }
        Ok(id)
    }
}

/// A linked program's `position` and `uvq` attributes, and a buffer of its
/// own for its vertices.
///
/// # Safety
/// A GL context is current, and `id` is a program linked in it.
unsafe fn attributes(
    gl: &ffi::Gles2,
    id: ffi::types::GLuint,
) -> (ffi::types::GLuint, ffi::types::GLuint, ffi::types::GLuint) {
    // SAFETY: the caller's contract.
    unsafe {
        let mut buffer = 0;
        gl.GenBuffers(1, &raw mut buffer);
        #[expect(
            clippy::cast_sign_loss,
            reason = "a located attribute is never negative"
        )]
        let position = gl.GetAttribLocation(id, c"position".as_ptr().cast()) as u32;
        #[expect(clippy::cast_sign_loss, reason = "as above")]
        let uvq = gl.GetAttribLocation(id, c"uvq".as_ptr().cast()) as u32;
        (position, uvq, buffer)
    }
}

/// One shader stage, or `None` if it did not compile.
///
/// # Safety
/// A GL context is current: inside `with_context`.
unsafe fn compile_stage(
    gl: &ffi::Gles2,
    kind: ffi::types::GLenum,
    source: &str,
) -> Option<ffi::types::GLuint> {
    // SAFETY: the caller's contract.
    unsafe {
        let shader = gl.CreateShader(kind);
        let length = i32::try_from(source.len()).unwrap_or_default();
        gl.ShaderSource(
            shader,
            1,
            [source.as_ptr().cast()].as_ptr(),
            &raw const length,
        );
        gl.CompileShader(shader);

        let mut compiled = 0;
        gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &raw mut compiled);
        if compiled == 0 {
            gl.DeleteShader(shader);
            return None;
        }
        Some(shader)
    }
}
