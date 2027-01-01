#![expect(
    unsafe_code,
    reason = "the warp makes GL calls itself: Smithay's traits \
              cannot place four corners independently -- see \
              docs/spikes/2026-09-06-3d-presentation.md"
)]

//! Drawing a texture through arbitrary corners, with raw GL calls: the program
//! and its draw are in `warp/gl.rs`.
//!
//! Nothing in Smithay's renderer traits can place a texture's four corners
//! independently, and without that there is no perspective, no genie and no
//! fold — so this module draws with GL itself, through `with_context`. It is not
//! the only GLES in the renderer: the element set, the rounded-corner pass and
//! QML on the GPU are GLES too, and
//! `docs/spikes/2026-08-27-vulkan-on-smithay.md` lists what a Vulkan backend
//! would have to replace. See `docs/spikes/2026-09-06-3d-presentation.md` for
//! why this file exists.
//!
//! Deliberately knows nothing about windows. It takes a texture and four
//! corners, which is what a tilted window, a Stage Manager card, an overview
//! thumbnail and a folding panel all reduce to.
//!
//! The interpolation is projective, not affine. Two triangles with plain UVs
//! would sample correctly at the corners and wrongly everywhere else, with a
//! visible crease along the shared diagonal — the classic wrong-looking
//! perspective. Each corner carries `q = 1/w` and the fragment shader divides,
//! which is what makes a receding edge compress its texture the way it should.

use std::rc::Rc;

use smithay::{
    backend::renderer::{
        Texture,
        element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
        gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture, ffi},
        utils::CommitCounter,
        utils::OpaqueRegions,
    },
    utils::{Buffer as BufferCoords, Physical, Point, Rectangle, Scale, Size, Transform},
};

use crate::mat4::Mat4;

mod gl;
pub(crate) use gl::{
    BeneathProgram, Body, BodyProgram, Draw, Lies, PictureProgram, Program, Vertices, bind_texture,
    link, scissor_box, triangles,
};

/// One corner: where it lands, and its projective weight.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Corner {
    /// Position in physical output pixels.
    pub(crate) x: f32,
    pub(crate) y: f32,
    /// Texture coordinate, 0..1.
    pub(crate) u: f32,
    pub(crate) v: f32,
    /// `1/w` from the projection, for perspective-correct sampling.
    pub(crate) q: f32,
    /// How near the viewer, higher nearer, in logical pixels after the
    /// divide: linear across a triangle on the screen, as a depth buffer
    /// wants it.
    pub(crate) z: f32,
}

/// What a point on the screen is of a mesh: where on its texture, 0 to 1
/// across it each way, how near the viewer, as [`Corner::z`], and whether it
/// is seen from behind, its picture mirrored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Touched {
    pub(crate) uv: (f64, f64),
    pub(crate) near: f64,
    pub(crate) back: bool,
}

/// What a warp draws its texture through in place of its plain program: a
/// folder's frag compiled for the warp, what it reads, and the names of its
/// params' slots (Task 29).
pub(crate) type Pixels = (
    crate::effect::gl::Program,
    crate::effect::gl::PixelUniforms,
    std::rc::Rc<[String]>,
);

/// A texture drawn through four corners.
#[derive(Clone, Debug)]
pub(crate) struct Warp {
    id: Id,
    commit: CommitCounter,
    texture: GlesTexture,
    mesh: Mesh,
    bounds: Rectangle<i32, Physical>,
    alpha: f32,
    program: Program,
    /// A folder's pixels, drawn instead of `program` when there are some.
    pixels: Option<Pixels>,
    /// The picture from before, `sol_old`, for pixels that read one: a size
    /// change's (`effects.on.resize`).
    old: Option<GlesTexture>,
    /// The effects that move on their own in its texture, marked as it is
    /// drawn (#210).
    seen: crate::effect::element::Watch,
    /// What its back shows, and the pixels it is drawn through when they are
    /// another effect's.
    back: (crate::present::Back, Option<Pixels>),
    /// What it brings to a scene with depth, if it may be in one.
    share: Option<crate::scene3d::Share>,
}

impl Warp {
    /// The same warp, which may share a scene with depth (`crate::scene3d`).
    pub(crate) fn sharing(self, share: crate::scene3d::Share) -> Self {
        Self {
            share: Some(share),
            ..self
        }
    }

    pub(crate) const fn share(&self) -> Option<crate::scene3d::Share> {
        self.share
    }

    pub(crate) const fn mesh(&self) -> &Mesh {
        &self.mesh
    }

    /// Draw `texture` through `mesh`, with `program`.
    pub(crate) fn new(
        id: Id,
        commit: CommitCounter,
        texture: GlesTexture,
        mesh: Mesh,
        alpha: f32,
        program: Program,
    ) -> Self {
        // The bounding box is what the damage tracker reasons about: a warped
        // texture can land anywhere, and claiming a smaller area than it
        // covers leaves the difference undrawn until something else damages it.
        let bounds = mesh.bounds();
        Self {
            id,
            commit,
            texture,
            mesh,
            bounds,
            alpha,
            program,
            pixels: None,
            old: None,
            seen: crate::effect::element::Watch::default(),
            back: (crate::present::Back::Mirrored, None),
            share: None,
        }
    }

    /// The same warp of a capture holding `seen`, which it marks as it is
    /// drawn.
    pub(crate) fn holding(self, seen: crate::effect::element::Watch) -> Self {
        Self { seen, ..self }
    }

    /// The same warp drawn through `pixels`, a folder's frag, when there
    /// are some: `render::present_pixels`.
    pub(crate) fn with_pixels(self, pixels: Option<Pixels>) -> Self {
        Self { pixels, ..self }
    }

    /// The same warp whose back shows `back`, drawn through `pixels` when they
    /// are another effect's. A back that shows nothing is no part of its mesh
    /// (`crate::render::warp_mesh_on`).
    pub(crate) fn with_back(self, back: crate::present::Back, pixels: Option<Pixels>) -> Self {
        Self {
            back: (back, pixels),
            ..self
        }
    }

    /// The same warp with `old` for its pixels' `sol_old`; without one they
    /// read the capture itself there.
    pub(crate) fn with_old(self, old: Option<GlesTexture>) -> Self {
        Self { old, ..self }
    }
}

/// The share of each of a triangle's corners in the point `at`, negative past
/// an edge, and twice its signed area, negative for one seen from behind;
/// `None` for one with no area.
fn shares(&[a, b, c]: &[Corner; 3], at: (f64, f64)) -> Option<([f64; 3], f64)> {
    let place = |corner: Corner| (f64::from(corner.x), f64::from(corner.y));
    let (pa, pb, pc) = (place(a), place(b), place(c));
    // Twice the area of the triangle a point makes with an edge.
    let cross = |from: (f64, f64), to: (f64, f64), point: (f64, f64)| {
        (to.0 - from.0) * (point.1 - from.1) - (to.1 - from.1) * (point.0 - from.0)
    };
    let whole = cross(pa, pb, pc);
    (whole.abs() >= 1e-9).then(|| {
        (
            [
                cross(pb, pc, at) / whole,
                cross(pc, pa, at) / whole,
                cross(pa, pb, at) / whole,
            ],
            whole,
        )
    })
}

/// Whether a triangle is seen from behind.
fn from_behind(triangle: &[Corner; 3]) -> bool {
    shares(triangle, (0.0, 0.0)).is_some_and(|(_, whole)| whole < 0.0)
}

/// A triangle's corners mixed by `shares`, the perspective undone.
fn mixed(triangle: &[Corner; 3], shares: [f64; 3], whole: f64) -> Option<Touched> {
    let (mut u, mut v, mut q, mut near) = (0.0, 0.0, 0.0, 0.0);
    for (share, corner) in shares.iter().zip(triangle) {
        let weight = share * f64::from(corner.q);
        u += weight * f64::from(corner.u);
        v += weight * f64::from(corner.v);
        q += weight;
        near += share * f64::from(corner.z);
    }
    (q > 0.0).then(|| Touched {
        uv: (u / q, v / q),
        near,
        back: whole < 0.0,
    })
}

/// How far `at` is from the edge between two corners.
fn away_from(from: Corner, to: Corner, at: (f64, f64)) -> f64 {
    let (fx, fy) = (f64::from(from.x), f64::from(from.y));
    let (dx, dy) = (f64::from(to.x) - fx, f64::from(to.y) - fy);
    let (px, py) = (at.0 - fx, at.1 - fy);
    let long = dx * dx + dy * dy;
    let along = if long > 0.0 {
        ((px * dx + py * dy) / long).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (px - along * dx).hypot(py - along * dy)
}

/// A deformed window as triangles, in physical pixels.
///
/// Built per frame: the whole point is that it moves. A flat window never
/// reaches here -- it stays a rectangle and costs a rectangle.
///
/// Cheap to clone: a ball is fifteen thousand vertices, asked for by what
/// draws it, by what is under it and by the pointer ([`mesh_grid`]).
#[derive(Clone, Debug)]
pub(crate) struct Mesh {
    of: Rc<Triangles>,
}

#[derive(Debug)]
struct Triangles {
    /// A triangle list, three vertices per triangle.
    vertices: Vec<Corner>,
    /// The same as a draw reads them, made by the first.
    woven: std::cell::OnceCell<Vec<f32>>,
    /// The buffer that holds them once a large one has been drawn.
    held: std::cell::OnceCell<Held>,
}

/// A buffer, in the context it was made in.
type Held = (
    smithay::backend::renderer::ContextId<GlesTexture>,
    ffi::types::GLuint,
);

/// How many vertices a mesh has before it is worth a buffer of its own: a
/// ball is drawn twice by a scene with depth and again by its glass.
const HELD: usize = 1024;

impl Drop for Triangles {
    fn drop(&mut self) {
        if let Some(held) = self.held.take() {
            // No context is current here: the next large mesh drawn is in one.
            let _ = LEFT.try_with(|left| left.borrow_mut().push(held));
        }
    }
}

impl From<Vec<Corner>> for Mesh {
    fn from(vertices: Vec<Corner>) -> Self {
        Self {
            of: Rc::new(Triangles {
                vertices,
                woven: std::cell::OnceCell::new(),
                held: std::cell::OnceCell::new(),
            }),
        }
    }
}

/// A mesh already made, and what it was made of.
struct Made {
    grid: Grid,
    drawn: Drawn,
    mesh: Mesh,
    /// How many passes ago it was last asked for.
    idle: u8,
}

/// Where a grid is drawn: [`mesh_grid`]'s other arguments.
#[derive(Clone, Copy, PartialEq)]
struct Drawn {
    shift: Point<f64, smithay::utils::Logical>,
    rect: Rectangle<f64, smithay::utils::Logical>,
    matrix: Mat4,
    pivot: (f32, f32),
    scale: f64,
}

/// How many meshes are kept between the times they are asked for, and for how
/// many passes: each window's in turn on two monitors, and no more of one that
/// moves than it was just drawn with.
const KEPT: usize = 64;
const IDLE: u8 = 2;

thread_local! {
    /// The buffers of meshes that are gone.
    static LEFT: std::cell::RefCell<Vec<Held>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The meshes with a depth the last passes drew: every other grid is a
    /// few triangles, made where it is asked for.
    static MADE: std::cell::RefCell<Vec<Made>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A pass begins: what the last ones did not draw is let go of.
/// `tests::a_mesh_is_made_once_for_all_who_ask`.
pub(crate) fn sweep() {
    MADE.with_borrow_mut(|made| {
        made.retain_mut(|each| {
            each.idle += 1;
            each.idle <= IDLE
        });
    });
}

impl Mesh {
    /// What the point drawn at `at` is, with the perspective undone: of the
    /// nearest triangle that covers it, and of several as near, the last,
    /// which is the one drawn over the others. `None` where it draws nothing.
    /// What a press on a bent window is taken by.
    /// `tests::a_point_on_a_bent_window_is_found_where_it_was_drawn`.
    pub(crate) fn touched(&self, at: (f64, f64)) -> Option<Touched> {
        let mut found: Option<Touched> = None;
        for triangle in self.of.vertices.as_chunks::<3>().0.iter().rev() {
            // A hair of tolerance, so a point on the edge two triangles
            // share is in one of them.
            if let Some((shares, whole)) = shares(triangle, at)
                && shares.iter().all(|share| *share >= -1e-6)
                && let Some(touched) = mixed(triangle, shares, whole)
                && found.is_none_or(|nearest| touched.near > nearest.near + 1e-3)
            {
                found = Some(touched);
            }
        }
        found
    }

    /// The point of the picture nearest the viewer, the middle of it where
    /// several are as near as one another: along the front of a drum.
    /// `tests::the_front_of_a_drum_is_the_middle_of_its_nearest_line`.
    pub(crate) fn nearest(&self) -> Option<(f64, f64)> {
        let near = self
            .of
            .vertices
            .iter()
            .map(|corner| corner.z)
            .fold(f32::MIN, f32::max);
        let (mut u, mut v) = ((f64::MAX, f64::MIN), (f64::MAX, f64::MIN));
        for corner in self.of.vertices.iter().filter(|each| each.z >= near - 1e-3) {
            let (at_u, at_v) = (f64::from(corner.u), f64::from(corner.v));
            u = (u.0.min(at_u), u.1.max(at_u));
            v = (v.0.min(at_v), v.1.max(at_v));
        }
        (u.0 <= u.1).then(|| ((u.0 + u.1) / 2.0, (v.0 + v.1) / 2.0))
    }

    /// How many times its own size it is drawn at, where it is drawn largest:
    /// each edge of a triangle against what it spans of a `size` picture,
    /// where the perspective makes the nearer end of it the larger.
    /// `render::tests::what_is_far_and_what_is_near_is_measured_through_its_matrix`.
    pub(crate) fn magnification(&self, size: (f64, f64)) -> f64 {
        let uv = |corner: &Corner| (f64::from(corner.u), f64::from(corner.v));
        let mut most: f64 = 0.0;
        for triangle in self.of.vertices.as_chunks::<3>().0 {
            for (from, to) in [(0, 1), (1, 2), (2, 0)] {
                let (Some(from), Some(to)) = (triangle.get(from), triangle.get(to)) else {
                    continue;
                };
                let ((fu, fv), (tu, tv)) = (uv(from), uv(to));
                let spans = ((tu - fu) * size.0).hypot((tv - fv) * size.1);
                let drawn = f64::from(to.x - from.x).hypot(f64::from(to.y - from.y));
                let (near, far) = (f64::from(from.q.max(to.q)), f64::from(from.q.min(to.q)));
                if spans > 0.0 && far > 0.0 {
                    most = most.max(drawn / spans * near / far);
                }
            }
        }
        most
    }

    /// [`Self::touched`], and past the mesh's edge the nearest triangle
    /// carried on in its own plane, as far as `within` pixels off: a resize
    /// border hanging outside a bent window, or a press dragged off one.
    /// `tests::past_its_edge_a_mesh_goes_on_as_it_was_going`.
    pub(crate) fn touched_within(&self, at: (f64, f64), within: f64) -> Option<Touched> {
        if let Some(touched) = self.touched(at) {
            return Some(touched);
        }
        let mut best: Option<(f64, &[Corner; 3])> = None;
        for triangle in self.of.vertices.as_chunks::<3>().0 {
            let away = (0..3)
                .map(|from| away_from(triangle[from], triangle[(from + 1) % 3], at))
                .fold(f64::MAX, f64::min);
            if away <= within && best.is_none_or(|(least, _)| away < least) {
                best = Some((away, triangle));
            }
        }
        let (_, triangle) = best?;
        let (shares, whole) = shares(triangle, at)?;
        mixed(triangle, shares, whole)
    }

    /// Its bounding box, whole pixels around every vertex: what a warp's
    /// and a beneath draw's damage is reckoned over.
    /// `tests::a_parts_bounds_on_a_mesh_are_its_cells`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "output coordinates are small integers"
    )]
    pub(crate) fn bounds(&self) -> Rectangle<i32, Physical> {
        // Nothing in front of the viewer covers nothing.
        if self.of.vertices.is_empty() {
            return Rectangle::default();
        }
        let (mut left, mut right, mut top, mut bottom) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for corner in &self.of.vertices {
            left = left.min(corner.x);
            right = right.max(corner.x);
            top = top.min(corner.y);
            bottom = bottom.max(corner.y);
        }
        Rectangle::new(
            (left.floor() as i32, top.floor() as i32).into(),
            (
                ((right.ceil() - left.floor()) as i32).max(1),
                ((bottom.ceil() - top.floor()) as i32).max(1),
            )
                .into(),
        )
    }

    /// The bounding box, in the mesh's own pixels, of every triangle whose
    /// texture rectangle (the least and greatest `u` and `v` of its three
    /// vertices) overlaps `part` with a positive area; `None` when none
    /// does. Cell-grained: a part that ends inside a cell takes the whole
    /// cell (Ruling F37, amended 2026-10-14, live under motion and warps).
    /// `tests::a_parts_bounds_on_a_mesh_are_its_cells`.
    pub(crate) fn part_bounds(&self, part: UnitRect) -> Option<Rectangle<f64, Physical>> {
        let mut found: Option<(f64, f64, f64, f64)> = None;
        for triangle in self.of.vertices.as_chunks::<3>().0 {
            let each = |pick: fn(&Corner) -> f32| {
                triangle.iter().map(move |corner| f64::from(pick(corner)))
            };
            let least = |pick: fn(&Corner) -> f32| each(pick).fold(f64::MAX, f64::min);
            let most = |pick: fn(&Corner) -> f32| each(pick).fold(f64::MIN, f64::max);
            let (u0, u1) = (least(|c| c.u), most(|c| c.u));
            let (v0, v1) = (least(|c| c.v), most(|c| c.v));
            if u1.min(part.u1) <= u0.max(part.u0) || v1.min(part.v1) <= v0.max(part.v0) {
                continue;
            }
            let (x0, x1) = (least(|c| c.x), most(|c| c.x));
            let (y0, y1) = (least(|c| c.y), most(|c| c.y));
            found = Some(match found {
                None => (x0, y0, x1, y1),
                Some((l, t, r, b)) => (l.min(x0), t.min(y0), r.max(x1), b.max(y1)),
            });
        }
        let (left, top, right, bottom) = found?;
        Some(Rectangle::new(
            (left, top).into(),
            (right - left, bottom - top).into(),
        ))
    }

    /// Two triangles over `rect`, the texture's 0 to 1 across it, `q` = 1:
    /// what a capture's hole is drawn through (`effect::beneath::Hole`).
    #[expect(clippy::cast_possible_truncation, reason = "capture-sized floats")]
    pub(crate) fn quad(rect: Rectangle<f64, Physical>) -> Self {
        let (x0, y0) = (rect.loc.x as f32, rect.loc.y as f32);
        let (x1, y1) = (
            (rect.loc.x + rect.size.w) as f32,
            (rect.loc.y + rect.size.h) as f32,
        );
        let at = |x: f32, y: f32, u: f32, v: f32| Corner {
            x,
            y,
            u,
            v,
            q: 1.0,
            z: 0.0,
        };
        Self::from(vec![
            at(x0, y0, 0.0, 0.0),
            at(x1, y0, 1.0, 0.0),
            at(x1, y1, 1.0, 1.0),
            at(x0, y0, 0.0, 0.0),
            at(x1, y1, 1.0, 1.0),
            at(x0, y1, 0.0, 1.0),
        ])
    }

    /// Only what is turned to the viewer.
    /// `tests::a_back_is_cut_out_coloured_or_left_as_it_is`.
    pub(crate) fn without_backs(&self) -> Self {
        let mut fronts = Vec::with_capacity(self.of.vertices.len());
        for triangle in self.of.vertices.as_chunks::<3>().0 {
            if !from_behind(triangle) {
                fronts.extend_from_slice(triangle);
            }
        }
        Self::from(fronts)
    }

    /// `sol_behind` of every vertex: `front` for a triangle turned to the
    /// viewer and `back` for one turned from them.
    fn behind(&self, front: [f32; 4], back: [f32; 4]) -> Vec<f32> {
        self.of
            .vertices
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|triangle| {
                let side = if from_behind(triangle) { back } else { front };
                [side; 3].into_iter().flatten()
            })
            .collect()
    }

    /// Two triangles over the four corners a rectangle is drawn at, the
    /// texture's 0 to 1 across it: top-left, top-right, bottom-right and
    /// bottom-left. Each corner's weight is how far along its diagonal the two
    /// cross, which is what a rectangle seen at an angle has, and 1 for one
    /// that is only turned, sheared or scaled; 1 too where the corners are no
    /// rectangle's. `tests::a_mesh_between_corners_keeps_its_middle`.
    #[expect(clippy::cast_possible_truncation, reason = "screen-sized floats")]
    pub(crate) fn between(corners: [Point<f64, Physical>; 4]) -> Self {
        let [a, b, c, d] = corners;
        // Where the diagonals a to c and b to d cross, along each.
        let (ac, bd) = (c - a, d - b);
        let cross = ac.x * bd.y - ac.y * bd.x;
        let ab = b - a;
        let along = (cross.abs() > f64::EPSILON).then(|| {
            (
                (ab.x * bd.y - ab.y * bd.x) / cross,
                (ab.x * ac.y - ab.y * ac.x) / cross,
            )
        });
        let inside = |at: f64| at > 0.0 && at < 1.0;
        let weights = match along {
            Some((s, t)) if inside(s) && inside(t) => {
                [1.0 - s, 1.0 - t, s, t].map(|share| 0.5 / share)
            }
            _ => [1.0; 4],
        };
        let corner = |at: Point<f64, Physical>, (u, v): (f32, f32), q: f64| Corner {
            x: at.x as f32,
            y: at.y as f32,
            u,
            v,
            q: q as f32,
            z: 0.0,
        };
        let [qa, qb, qc, qd] = weights;
        let (a, b, c, d) = (
            corner(a, (0.0, 0.0), qa),
            corner(b, (1.0, 0.0), qb),
            corner(c, (1.0, 1.0), qc),
            corner(d, (0.0, 1.0), qd),
        );
        Self::from(vec![a, b, c, a, c, d])
    }

    /// The mesh of a part of `size` pixels a pixel larger all round, its
    /// texture coordinates going on past 0 and 1: for what smooths the part's
    /// edge itself, over the pixels that are less than half in it as well.
    /// One that is no flat rectangle's is as it was.
    /// `tests::a_mesh_with_room_reaches_a_pixel_past_its_part`.
    pub(crate) fn with_room(self, size: [f32; 2]) -> Self {
        let flat = self
            .of
            .vertices
            .iter()
            .all(|each| (each.q - 1.0).abs() < 1e-6);
        let [a, b, _, _, _, d] = self.of.vertices[..] else {
            return self;
        };
        if !flat || size.iter().any(|side| *side < 1.0) {
            return self;
        }
        let [w, h] = size;
        let (across, down) = (
            ((b.x - a.x) / w, (b.y - a.y) / w),
            ((d.x - a.x) / h, (d.y - a.y) / h),
        );
        let mut roomy = self.of.vertices.clone();
        for each in &mut roomy {
            let (right, below) = (
                if each.u > 0.5 { 1.0 } else { -1.0 },
                if each.v > 0.5 { 1.0 } else { -1.0 },
            );
            each.x += right * across.0 + below * down.0;
            each.y += right * across.1 + below * down.1;
            each.u += right / w;
            each.v += below / h;
        }
        Self::from(roomy)
    }

    /// Whether nothing of it is in front of the viewer, so nothing is drawn.
    pub(crate) fn is_empty(&self) -> bool {
        self.of.vertices.is_empty()
    }

    /// Five floats a vertex, as the program reads them: x, y, u·q, v·q, q.
    pub(crate) fn interleaved(&self) -> &[f32] {
        self.of.woven.get_or_init(|| {
            let mut vertices = Vec::with_capacity(self.of.vertices.len() * 5);
            for corner in &self.of.vertices {
                vertices.extend_from_slice(&[
                    corner.x,
                    corner.y,
                    corner.u * corner.q,
                    corner.v * corner.q,
                    corner.q,
                ]);
            }
            vertices
        })
    }
}

impl Mesh {
    /// Its vertices for a draw in `context`: sent with it, or from a buffer a
    /// large mesh is sent to once.
    ///
    /// # Safety
    /// `context` is current, and `gl` is its.
    pub(crate) unsafe fn held(
        &self,
        gl: &ffi::Gles2,
        context: &smithay::backend::renderer::ContextId<GlesTexture>,
    ) -> Vertices<'_> {
        let woven = self.interleaved();
        if self.of.vertices.len() < HELD {
            return Vertices::Sent(woven);
        }
        let (of, buffer) = self.of.held.get_or_init(|| {
            let mut buffer = 0;
            LEFT.with_borrow_mut(|left| {
                for (of, gone) in left.drain(..) {
                    if of == *context {
                        // SAFETY: a name of this context's, and its mesh is gone.
                        unsafe { gl.DeleteBuffers(1, &raw const gone) };
                    }
                }
            });
            // SAFETY: the caller's contract; the vertices outlive the call.
            unsafe {
                gl.GenBuffers(1, &raw mut buffer);
                gl.BindBuffer(ffi::ARRAY_BUFFER, buffer);
                gl.BufferData(
                    ffi::ARRAY_BUFFER,
                    isize::try_from(std::mem::size_of_val(woven)).unwrap_or_default(),
                    woven.as_ptr().cast(),
                    ffi::STATIC_DRAW,
                );
                gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
            }
            (context.clone(), buffer)
        });
        match i32::try_from(self.of.vertices.len()) {
            Ok(count) if of == context && *buffer != 0 => Vertices::Held(*buffer, count),
            _ => Vertices::Sent(woven),
        }
    }

    pub(crate) fn vertices(&self) -> &[Corner] {
        &self.of.vertices
    }
}

/// A part of a pane's unit square: (0,0)-(1,1) is the pane, and a popup may
/// reach past it. `tests::a_part_of_the_pane_lands_where_the_whole_pane_puts_those_points`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct UnitRect {
    pub(crate) u0: f64,
    pub(crate) v0: f64,
    pub(crate) u1: f64,
    pub(crate) v1: f64,
}

impl UnitRect {
    pub(crate) const WHOLE: Self = Self {
        u0: 0.0,
        v0: 0.0,
        u1: 1.0,
        v1: 1.0,
    };

    /// This rectangle of the pane's unit square in the texture coordinates
    /// of a capture of `part`, which run 0 to 1 across the part: what a
    /// mesh drawn over `part` calls it. Itself in a capture of
    /// [`Self::WHOLE`], and unchanged against a part with no area, which
    /// nothing makes.
    /// `tests::a_rectangle_inside_a_part_is_measured_across_the_part`.
    pub(crate) fn in_part(self, part: Self) -> Self {
        let (across, down) = (part.u1 - part.u0, part.v1 - part.v0);
        if across <= 0.0 || down <= 0.0 {
            return self;
        }
        Self {
            u0: (self.u0 - part.u0) / across,
            v0: (self.v0 - part.v0) / down,
            u1: (self.u1 - part.u0) / across,
            v1: (self.v1 - part.v0) / down,
        }
    }
}

/// A grid of points over `part` of a pane's unit square, in global logical
/// pixels: `(cols + 1) × (rows + 1)` of them, x and y each, row by row from
/// the top-left, as a geometry effect's `.vert` places them
/// (`effect::geometry::run`). What [`mesh_grid`] projects.
/// `tests::a_genie_grid_lands_where_the_rust_genie_put_it`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Grid {
    pub(crate) cols: u32,
    pub(crate) rows: u32,
    pub(crate) part: UnitRect,
    pub(crate) points: Vec<f64>,
    /// Each point's depth, logical pixels toward the viewer, when the mesh
    /// answered a `vec3`; empty for a flat one, whose mesh is then exactly
    /// what it was before depths
    /// (`tests::a_grid_of_no_depth_is_the_flat_grid`).
    pub(crate) depths: Vec<f64>,
    /// How far the viewer is, logical pixels: what a depth is foreshortened
    /// by, where the window's own matrix brings no perspective.
    /// `tests::a_point_nearer_the_viewer_is_drawn_larger`.
    pub(crate) lens: f64,
}

impl Grid {
    /// `part` of `rect` where it is: one cell, the rectangle's own corners,
    /// which is every flat and every tilted window's grid.
    /// `tests::the_whole_part_is_the_whole_mesh`.
    pub(crate) fn identity(rect: Rectangle<f64, smithay::utils::Logical>, part: UnitRect) -> Self {
        let from = crate::present::for_effects(rect);
        let mut points = Vec::with_capacity(8);
        for (u, v) in [
            (part.u0, part.v0),
            (part.u1, part.v0),
            (part.u0, part.v1),
            (part.u1, part.v1),
        ] {
            let (x, y) = from.at(u, v);
            points.extend_from_slice(&[x, y]);
        }
        Self {
            cols: 1,
            rows: 1,
            part,
            points,
            depths: Vec::new(),
            lens: 0.0,
        }
    }

    /// Where its point `at` is seen from in front of `centre`, the place its
    /// perspective is measured from: itself for a flat grid. None for a
    /// point it does not have.
    /// `render::tests::a_grid_near_the_viewer_is_captured_for_its_size_there`.
    pub(crate) fn seen(&self, at: usize, (cx, cy): (f64, f64)) -> Option<(f64, f64)> {
        let (x, y) = (*self.points.get(2 * at)?, *self.points.get(2 * at + 1)?);
        let Some(depth) = self.depths.get(at).filter(|_| self.lens > 0.0) else {
            return Some((x, y));
        };
        let w = (1.0 - depth / self.lens).max(f64::from(NEAR));
        Some((cx + (x - cx) / w, cy + (y - cy) / w))
    }
}

/// [`mesh_part`] over the whole pane, which is the mesh as it was before parts:
/// the tests' way of saying "the whole window".
/// `tests::the_whole_part_is_the_whole_mesh`.
#[cfg(test)]
pub(crate) fn mesh(
    rect: Rectangle<f64, smithay::utils::Logical>,
    matrix: Mat4,
    pivot: (f32, f32),
    scale: f64,
) -> Option<Mesh> {
    mesh_part(rect, UnitRect::WHOLE, matrix, pivot, scale)
}

/// Cut `part` of a rectangle into a mesh and project it, about `pivot`: the
/// identity grid, the rectangle where it is, through [`mesh_grid`]. A
/// geometry effect's own grid goes to [`mesh_grid`] itself.
///
/// `pivot` is a fraction of `rect`, not pixels: `(0.5, 0.5)` is its centre and
/// `(0.0, 0.0)` its top-left corner. It is the one point the matrix leaves
/// alone, which is what separates a card flipping on its own spine from a card
/// flipping about the middle of itself.
///
/// `part` is a piece of the rectangle's unit square, [`UnitRect::WHOLE`] for
/// the whole window: each point lands where the whole window's mesh puts it --
/// the same rect, matrix and pivot -- and the texture's 0..1 runs across the
/// part, so a texture of the part alone is drawn through it. A part past the
/// window is extrapolated, not clamped.
/// `tests::a_part_of_the_pane_lands_where_the_whole_pane_puts_those_points`;
/// the whole part is the mesh before parts bit for bit,
/// `tests::the_whole_part_is_the_whole_mesh`.
///
/// What reaches behind the viewer is cut away before the divide, as
/// [`mesh_grid`] cuts it: a shape with a vertex projected from behind is not
/// that shape any more, and drawing it anyway folds the texture across the
/// screen.
pub(crate) fn mesh_part(
    rect: Rectangle<f64, smithay::utils::Logical>,
    part: UnitRect,
    matrix: Mat4,
    pivot: (f32, f32),
    scale: f64,
) -> Option<Mesh> {
    mesh_grid(
        &Grid::identity(rect, part),
        Point::from((0.0, 0.0)),
        rect,
        matrix,
        pivot,
        scale,
    )
}

/// Project a grid of points, each moved by `shift` (global to the screen's
/// logical space), through `matrix` about `pivot` of `rect` (the window's
/// rectangle on that screen), and cut it into triangles: what a geometry
/// effect's `mesh` placed (`effect::geometry::mesh`), drawn.
///
/// The grid places points around inside the window's own space; the matrix
/// then places that in 3D. They compose, which is what lets a genie happen
/// to a window that is also tilted. Each point's texture coordinate is where
/// it is in the grid, `(c / cols, r / rows)`, across the part's capture.
/// `tests::a_genie_grid_lands_where_the_rust_genie_put_it`.
///
/// Returns `None` when the grid has not as many points as its size says.
/// What reaches nearer the viewer than [`NEAR`] is cut away there, triangle by
/// triangle, and the rest drawn: a floor that runs under the viewer is drawn
/// up to their feet, and a shape wholly behind them is an empty mesh, which
/// draws nothing. `tests::a_quad_reaching_behind_the_viewer_is_cut_at_the_near_plane`.
///
/// A grid with a depth is made once for all who ask in the same pass and
/// while it stands still: `tests::a_mesh_is_made_once_for_all_who_ask`.
pub(crate) fn mesh_grid(
    grid: &Grid,
    shift: Point<f64, smithay::utils::Logical>,
    rect: Rectangle<f64, smithay::utils::Logical>,
    matrix: Mat4,
    pivot: (f32, f32),
    scale: f64,
) -> Option<Mesh> {
    let drawn = Drawn {
        shift,
        rect,
        matrix,
        pivot,
        scale,
    };
    if grid.depths.is_empty() {
        return projected(grid, drawn);
    }
    let found = MADE.with_borrow_mut(|made| {
        let each = made
            .iter_mut()
            .rev()
            .find(|each| each.drawn == drawn && each.grid == *grid)?;
        each.idle = 0;
        Some(each.mesh.clone())
    });
    if found.is_some() {
        return found;
    }
    let mesh = projected(grid, drawn)?;
    MADE.with_borrow_mut(|made| {
        if made.len() >= KEPT {
            made.remove(0);
        }
        made.push(Made {
            grid: grid.clone(),
            drawn,
            mesh: mesh.clone(),
            idle: 0,
        });
    });
    Some(mesh)
}

fn projected(
    grid: &Grid,
    Drawn {
        shift,
        rect,
        matrix,
        pivot,
        scale,
    }: Drawn,
) -> Option<Mesh> {
    let (columns, rows) = (grid.cols.max(1), grid.rows.max(1));
    if grid.points.len() != crate::effect::geometry::numbers(columns, rows) {
        return None;
    }
    let deep = !grid.depths.is_empty();
    if deep && grid.depths.len() * 2 != grid.points.len() {
        return None;
    }
    // The mesh's own perspective, as much of it as the window's matrix does
    // not bring: two would foreshorten it twice, and one that stopped at the
    // first hint of the other would flatten the bend as a tilt begins.
    // `tests::a_tilt_coming_or_going_does_not_pop_a_bent_window`.
    #[expect(clippy::cast_possible_truncation, reason = "a distance in pixels")]
    let lens = if grid.lens > 0.0 {
        (1.0 / grid.lens as f32 - matrix.foreshortening()).max(0.0)
    } else {
        0.0
    };
    // The point the matrix turns about, and the point the projection is
    // measured from. `(0.5, 0.5)` is the rect's centre, which is what this
    // computed before `pivot` existed and is what every flat window still
    // passes -- so the default is not a special case, it is the same two
    // multiplications with a 0.5 that used to be spelled `/ 2.0`.
    let (centre_x, centre_y) = (
        rect.loc.x + rect.size.w * f64::from(pivot.0),
        rect.loc.y + rect.size.h * f64::from(pivot.1),
    );
    #[expect(clippy::cast_possible_truncation, reason = "screen-sized floats")]
    let place = Place {
        origin: ((centre_x * scale) as f32, (centre_y * scale) as f32),
        scale: scale as f32,
    };

    let mut points = Vec::with_capacity(grid.points.len() / 2);
    for row in 0..=rows {
        let along_v = f64::from(row) / f64::from(rows);
        for column in 0..=columns {
            let along_u = f64::from(column) / f64::from(columns);
            let at = 2 * (row as usize * (columns as usize + 1) + column as usize);
            let (x, y) = (
                grid.points.get(at)? + shift.x,
                grid.points.get(at + 1)? + shift.y,
            );
            #[expect(clippy::cast_possible_truncation, reason = "screen-sized floats")]
            let (x, y) = ((x - centre_x) as f32, (y - centre_y) as f32);
            #[expect(clippy::cast_possible_truncation, reason = "a depth in pixels")]
            let z = grid.depths.get(at / 2).map_or(0.0, |depth| *depth as f32);
            let near = if deep {
                // The bend's depth alone. The tilt's is its matrix's to
                // foreshorten or not, as it is for a flat window.
                (matrix.depth(x, y, z) - matrix.depth(x, y, 0.0)) * lens
            } else {
                0.0
            };
            let toward = matrix.depth(x, y, z);
            let [x, y, w] = matrix.homogeneous(x, y, z);
            let w = w - near;
            #[expect(clippy::cast_possible_truncation, reason = "unit square floats")]
            points.push(Unseen {
                x,
                y,
                z: toward,
                w,
                u: along_u as f32,
                v: along_v as f32,
            });
        }
    }

    // Two triangles per cell. Indices would save a third of the upload, but
    // this is a few thousand floats a frame at most and a flat list is one
    // less thing to get wrong.
    let at = |column: u32, row: u32| points.get((row * (columns + 1) + column) as usize).copied();
    let mut vertices = Vec::with_capacity((columns * rows * 6) as usize);
    let mut sorted: Vec<[Unseen; 3]> = Vec::with_capacity(if deep {
        (columns * rows * 2) as usize
    } else {
        0
    });
    for row in 0..rows {
        for column in 0..columns {
            let top_left = at(column, row)?;
            let top_right = at(column + 1, row)?;
            let bottom_right = at(column + 1, row + 1)?;
            let bottom_left = at(column, row + 1)?;
            for triangle in [
                [top_left, top_right, bottom_right],
                [top_left, bottom_right, bottom_left],
            ] {
                if deep {
                    sorted.push(triangle);
                } else {
                    in_front(triangle, place, &mut vertices);
                }
            }
        }
    }
    // A window folded over itself: what is farther from the viewer first, so
    // what is nearer is drawn over it, as there is no depth buffer. Equal
    // ones keep the grid's order.
    // `tests::what_is_nearer_the_viewer_is_drawn_last`.
    let away = |triangle: &[Unseen; 3]| triangle.iter().map(|point| point.w).sum::<f32>();
    let mut order: Vec<(f32, usize)> = sorted
        .iter()
        .enumerate()
        .map(|(at, triangle)| (away(triangle), at))
        .collect();
    order.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, at) in order {
        if let Some(triangle) = sorted.get(at) {
            in_front(*triangle, place, &mut vertices);
        }
    }
    Some(Mesh::from(vertices))
}

/// How near the viewer a point may come and still be drawn: `w`, the share
/// of the distance from the viewer to the screen it is at. A fiftieth of the
/// way, where anything with any size is already far past the screen's edge.
pub(crate) const NEAR: f32 = 0.02;

/// A point of a mesh through its matrix, before the divide, with its texture
/// coordinate: what a triangle is cut at [`NEAR`] in, where every point of
/// an edge is still on a straight line between its ends.
#[derive(Clone, Copy, Debug)]
struct Unseen {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
    u: f32,
    v: f32,
}

/// Where a mesh's projected points go on the target: the pivot's place in its
/// pixels, and the scale.
#[derive(Clone, Copy, Debug)]
struct Place {
    origin: (f32, f32),
    scale: f32,
}

impl Unseen {
    /// The point `t` of the way from this one to `to`.
    fn toward(self, to: Self, t: f32) -> Self {
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        Self {
            x: lerp(self.x, to.x),
            y: lerp(self.y, to.y),
            z: lerp(self.z, to.z),
            w: lerp(self.w, to.w),
            u: lerp(self.u, to.u),
            v: lerp(self.v, to.v),
        }
    }

    /// Divided through and placed: a corner of what is drawn.
    fn corner(self, place: Place) -> Corner {
        Corner {
            x: place.origin.0 + self.x / self.w * place.scale,
            y: place.origin.1 + self.y / self.w * place.scale,
            u: self.u,
            v: self.v,
            q: 1.0 / self.w,
            z: self.z / self.w,
        }
    }
}

/// What of `triangle` is in front of [`NEAR`], as triangles pushed onto
/// `vertices` in its own winding: itself, nothing, or the one or two a cut
/// across it leaves.
fn in_front(triangle: [Unseen; 3], place: Place, vertices: &mut Vec<Corner>) {
    if triangle.iter().all(|point| point.w >= NEAR) {
        vertices.extend(triangle.map(|point| point.corner(place)));
        return;
    }
    // Each edge's start, if it is in front, and where the edge crosses the
    // plane, if it does: at most four points, in order round the triangle.
    let mut kept: [Option<Unseen>; 4] = [None; 4];
    let mut count = 0;
    for at in 0..3 {
        let (from, to) = (triangle[at], triangle[(at + 1) % 3]);
        let mut keep = |point: Unseen| {
            if let Some(slot) = kept.get_mut(count) {
                *slot = Some(point);
                count += 1;
            }
        };
        if from.w >= NEAR {
            keep(from);
        }
        if (from.w >= NEAR) != (to.w >= NEAR) {
            keep(from.toward(to, (NEAR - from.w) / (to.w - from.w)));
        }
    }
    let kept: Vec<Corner> = kept
        .into_iter()
        .flatten()
        .map(|point| point.corner(place))
        .collect();
    for at in 1..kept.len().saturating_sub(1) {
        if let (Some(first), Some(second), Some(third)) =
            (kept.first(), kept.get(at), kept.get(at + 1))
        {
            vertices.extend_from_slice(&[*first, *second, *third]);
        }
    }
}

/// The Rust genie's grid: `deform` placed at every point of its own grid
/// (`Deform::segments`) over `part`, from `from` toward `to`, global
/// logical. The oracle the `genie` folder is held to, in the tests and,
/// through `SOLIUM_GEOMETRY_ORACLE`, in a debug build only (Rulings 19, 23):
/// a release build has no code that draws an effect from Rust.
/// `tests::a_genie_grid_lands_where_the_rust_genie_put_it`.
#[cfg(any(test, debug_assertions))]
pub(crate) fn oracle_grid(
    from: Rectangle<f64, smithay::utils::Logical>,
    to: Rectangle<f64, smithay::utils::Logical>,
    deform: solium_effects::Deform,
    part: UnitRect,
) -> Grid {
    let (from, to) = (
        crate::present::for_effects(from),
        crate::present::for_effects(to),
    );
    let (cols, rows) = deform.segments();
    let mut points = Vec::with_capacity(crate::effect::geometry::numbers(cols, rows));
    for row in 0..=rows {
        let v = part.v0 + (part.v1 - part.v0) * (f64::from(row) / f64::from(rows));
        for column in 0..=cols {
            let u = part.u0 + (part.u1 - part.u0) * (f64::from(column) / f64::from(cols));
            let (x, y) = deform.place(from, to, u, v);
            points.extend_from_slice(&[x, y]);
        }
    }
    Grid {
        cols,
        rows,
        part,
        points,
        depths: Vec::new(),
        lens: 0.0,
    }
}

impl Element for Warp {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, BufferCoords> {
        Rectangle::from_size(self.texture.size().to_f64())
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.bounds
    }

    /// None. A warped texture's edges are antialiased against whatever is
    /// behind them, and claiming any of it opaque would leave the background
    /// undrawn under a rotated edge.
    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::default()
    }

    fn alpha(&self) -> f32 {
        self.alpha
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for Warp {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        _src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        if damage.is_empty() {
            return Ok(());
        }
        self.seen.mark();
        let projection = *frame.projection();
        let texture = self.texture.tex_id();
        let old = self.old.as_ref().map(GlesTexture::tex_id);
        let (mesh, context) = (
            &self.mesh,
            smithay::backend::renderer::Frame::context_id(frame),
        );
        let (program, alpha) = (self.program, self.alpha);
        // Its back: a colour on those triangles, or a second draw of them
        // alone through the other pixels, and the front alone after it.
        const WHOLE: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
        const LEFT_OUT: [f32; 4] = [0.0, 0.0, 0.0, 2.0];
        type Pass<'a> = (Option<Vec<f32>>, Option<&'a Pixels>);
        let passes: [Option<Pass<'_>>; 2] = match &self.back {
            (crate::present::Back::Colour([r, g, b, covers]), _) => [
                Some((
                    Some(self.mesh.behind(WHOLE, [*r, *g, *b, 1.0 - covers])),
                    self.pixels.as_ref(),
                )),
                None,
            ],
            (crate::present::Back::Pixels, Some(back)) => [
                Some((Some(self.mesh.behind(LEFT_OUT, WHOLE)), Some(back))),
                Some((
                    Some(self.mesh.behind(WHOLE, LEFT_OUT)),
                    self.pixels.as_ref(),
                )),
            ],
            _ => [Some((None, self.pixels.as_ref())), None],
        };
        // Only the damage, each rectangle under its own scissor: the damage is
        // relative to `dst`, the mesh is in the frame's pixels. A warp kept
        // across passes (its id is its capture's) is handed partial damage,
        // and the whole mesh drawn under it would blend its translucent edge
        // twice: wirecheck case 11g,
        // `tests::a_damage_rectangle_scissors_where_the_projection_puts_it`.
        let rects: Vec<Rectangle<i32, Physical>> = damage
            .iter()
            .map(|rect| Rectangle::new(dst.loc + rect.loc, rect.size))
            .collect();
        // A program compiled between frames and carried here, so a warp cannot
        // fail to draw for want of one: `pass::tests::a_program_that_will_not_compile_is_tried_once`.
        frame.with_context(|gl| {
            let mut viewport = [0_i32; 4];
            // SAFETY: a context is current inside `with_context`; the program's
            // names were made against this renderer's context.
            unsafe {
                gl.GetIntegerv(ffi::VIEWPORT, viewport.as_mut_ptr());
                let scissors: Vec<[i32; 4]> = rects
                    .iter()
                    .map(|rect| self::gl::scissor_box(&projection, viewport, *rect))
                    .collect();
                // A folder's pixels, or the plain warp: one pass either way
                // (wirecheck case 12j).
                let vertices = mesh.held(gl, &context);
                for (behind, pixels) in passes.into_iter().flatten() {
                    let side = behind.map(|behind| self::gl::Behind::give(gl, &behind));
                    match pixels {
                        Some((pixels, uniforms, names)) => pixels.draw_warp(
                            gl,
                            &projection,
                            crate::effect::gl::Pictures {
                                capture: texture,
                                old,
                                beneath: None,
                            },
                            vertices,
                            alpha,
                            uniforms,
                            names,
                            &scissors,
                        ),
                        None => {
                            program.draw(gl, &projection, texture, vertices, alpha, &scissors);
                        }
                    }
                    if let Some(side) = side {
                        side.take(gl);
                    }
                }
            }
        })
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        // Never a scanout candidate: the point of this element is that it is
        // not a rectangle, and a plane can only show a rectangle.
        None
    }
}

/// Unused, but part of the element contract for a texture-backed element.
#[expect(dead_code, reason = "kept beside src() for whoever needs the size")]
pub(crate) fn texture_size(texture: &GlesTexture) -> Size<i32, BufferCoords> {
    let _ = Transform::Normal;
    texture.size()
}

/// Point GL back at the window system's framebuffer.
///
/// An offscreen pass binds a framebuffer object of its own. On a backend that
/// renders into an EGL surface rather than an FBO -- winit is one -- nothing
/// ever binds FBO 0 again, so that object stays current and every later frame
/// is drawn into a texture nobody shows. The compositor looks frozen while
/// happily reporting successful frames. So whoever binds an FBO puts this
/// back.
pub(crate) fn release_framebuffer(renderer: &mut GlesRenderer) {
    // SAFETY: `with_context` makes the renderer's context current for the
    // call, and 0 is always a valid framebuffer name.
    let restored = unsafe { renderer.with_context(|gl| gl.BindFramebuffer(ffi::FRAMEBUFFER, 0)) };
    if let Err(err) = restored {
        tracing::warn!(?err, "could not release the offscreen framebuffer");
    }
}

#[cfg(test)]
mod tests {
    use smithay::utils::{Logical, Rectangle};

    use super::mesh;
    use crate::mat4::Mat4;

    /// smithay's projection for an output of `w`x`h` under `transform`
    /// (`gles/mod.rs:2065-2090`), column-major as `frame.projection()` gives it.
    fn projection(w: i32, h: i32, transform: smithay::utils::Transform) -> [f32; 9] {
        let (mut w, mut h) = (w as f32, h as f32);
        if matches!(
            transform,
            smithay::utils::Transform::_90
                | smithay::utils::Transform::_270
                | smithay::utils::Transform::Flipped90
                | smithay::utils::Transform::Flipped270
        ) {
            std::mem::swap(&mut w, &mut h);
        }
        let ortho = [2.0 / w, 0.0, 0.0, 0.0, -2.0 / h, 0.0, -1.0, 1.0, 1.0];
        let turn: [f32; 9] = *AsRef::<[f32; 9]>::as_ref(&transform.matrix());
        let flip = [1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0];
        let times = |a: &[f32; 9], b: &[f32; 9]| {
            let mut out = [0.0; 9];
            for column in 0..3 {
                for row in 0..3 {
                    out[column * 3 + row] =
                        (0..3).map(|k| a[k * 3 + row] * b[column * 3 + k]).sum();
                }
            }
            out
        };
        times(&times(&flip, &turn), &ortho)
    }

    /// **A damage rectangle scissors where the projection puts it.** Under no
    /// transform the box is the rectangle; under a quarter turn or a flip it
    /// keeps its area.
    #[test]
    fn a_damage_rectangle_scissors_where_the_projection_puts_it() {
        use smithay::utils::{Rectangle, Transform};
        let rect = Rectangle::new((100, 50).into(), (200, 100).into());
        let normal = super::gl::scissor_box(
            &projection(1920, 1080, Transform::Normal),
            [0, 0, 1920, 1080],
            rect,
        );
        assert_eq!(normal, [100, 50, 200, 100]);
        for transform in [Transform::_90, Transform::Flipped180] {
            let [_, _, w, h] = super::gl::scissor_box(
                &projection(1920, 1080, transform),
                [0, 0, 1920, 1080],
                rect,
            );
            assert_eq!(w * h, 200 * 100, "{transform:?} changed the area");
        }
    }

    /// A quarter turn about the centre moves every corner. The same turn about
    /// the top-left corner leaves that corner exactly where it was -- which is
    /// the whole difference, and the reason a card stack needs this.
    ///
    /// **Size, location and pivot each carry two different numbers**, because a
    /// pair that reads the same both ways round cannot see the components of
    /// that pair being swapped. A square rect hides a transposed size; an
    /// origin at `(100, 100)` hides a transposed location; and `(0.5, 0.5)` and
    /// `(0.0, 0.0)` are their own transpositions, so `(1.0, 0.0)` is here to be
    /// the pivot that is not. Three symmetries, three swaps, one rule.
    #[test]
    fn a_pivot_is_the_point_the_matrix_leaves_alone() {
        let rect = Rectangle::<f64, Logical>::new((40.0, 90.0).into(), (200.0, 100.0).into());
        let turn = Mat4::rotate_z(std::f32::consts::FRAC_PI_2);

        let centred = mesh(rect, turn, (0.5, 0.5), 1.0).expect("a mesh");
        let cornered = mesh(rect, turn, (0.0, 0.0), 1.0).expect("a mesh");

        // Vertex 0 is (u, v) = (0, 0): the rect's top-left, at (40, 90).
        let (cx, cy) = (cornered.of.vertices[0].x, cornered.of.vertices[0].y);
        assert!(
            (cx - 40.0).abs() < 0.01 && (cy - 90.0).abs() < 0.01,
            "a turn about the top-left leaves the top-left alone, got ({cx}, {cy})"
        );
        // A negative control, and only that: about the centre the top-left
        // moves. It is satisfied by almost any wrong pivot, so it catches
        // nothing on its own -- it is here so the assertion above cannot be
        // passed by a `mesh` that simply never moves anything.
        let (mx, my) = (centred.of.vertices[0].x, centred.of.vertices[0].y);
        assert!(
            (mx - 40.0).abs() > 1.0 || (my - 90.0).abs() > 1.0,
            "a turn about the centre moves the top-left, got ({mx}, {my})"
        );

        // `(1.0, 0.0)` is the top-right corner, at (240, 90). Read the pair the
        // other way round and the pivot is (40, 190) instead -- the mistake a
        // square window would hide.
        let top_right = mesh(rect, turn, (1.0, 0.0), 1.0).expect("a mesh");
        // Vertex 1 is (u, v) = (1, 0): the rect's top-right.
        let (tx, ty) = (top_right.of.vertices[1].x, top_right.of.vertices[1].y);
        assert!(
            (tx - 240.0).abs() < 0.01 && (ty - 90.0).abs() < 0.01,
            "a turn about the top-right leaves the top-right alone, got ({tx}, {ty})"
        );
    }

    /// And the default is the centre it replaced. Every unanimated window on
    /// the machine takes this path.
    ///
    /// Checked as a property, not against a second copy of the old arithmetic.
    /// A point reflection -- `scale(-1, -1, 1)` -- sends every point to its
    /// opposite through the pivot, so it maps the rect onto itself exactly when
    /// the pivot is the rect's centre. That is **one** equation, `2P = TL + BR`,
    /// asserted from both ends because the pair reads better than the half; it
    /// is not two independent checks, and dropping either loses nothing.
    ///
    /// There is no trigonometry in a point reflection and `scale` leaves the
    /// bottom row of the matrix at `0, 0, 0, 1`, so `w` is exactly 1, the
    /// perspective divide is exact, and every value involved is a small
    /// integer. Hence `assert_eq!` on f32 rather than an epsilon.
    ///
    /// The rect's origin is asymmetric for the reason the test above gives.
    #[test]
    fn the_default_pivot_is_the_centre_it_replaced() {
        let rect = Rectangle::<f64, Logical>::new((40.0, 70.0).into(), (300.0, 200.0).into());
        let through = mesh(rect, Mat4::scale(-1.0, -1.0, 1.0), (0.5, 0.5), 1.0).expect("a mesh");

        // Vertices 0 and 2 are (u, v) = (0, 0) and (1, 1): the rect's top-left
        // at (40, 70) and its bottom-right at (340, 270), which it exchanges.
        assert_eq!(
            (through.of.vertices[0].x, through.of.vertices[0].y),
            (340.0, 270.0),
            "the top-left reflects onto the bottom-right"
        );
        assert_eq!(
            (through.of.vertices[2].x, through.of.vertices[2].y),
            (40.0, 70.0),
            "and the bottom-right back onto the top-left: the same equation"
        );

        // A second pin on the pivot, through a matrix with trigonometry in it.
        //
        // **This says nothing about the rotation** -- it would pass identically
        // with `Mat4::IDENTITY`, and that is the point rather than a weakness.
        // The six offsets of the triangle list `[TL, TR, BR, TL, BR, BL]` sum
        // to exactly zero about the pivot, so for *any* linear map the mesh's
        // mean lands back on the pivot itself. Asserting it lands on the rect's
        // centre therefore pins the pivot there whatever matrix a window
        // carries -- which is the one thing this test is about. The finiteness
        // check is along for the ride.
        let turned = mesh(rect, Mat4::rotate_y(0.3), (0.5, 0.5), 1.0).expect("a mesh");
        let (mut sum_x, mut sum_y) = (0.0_f32, 0.0_f32);
        for corner in &turned.of.vertices {
            assert!(corner.x.is_finite() && corner.y.is_finite());
            sum_x += corner.x;
            sum_y += corner.y;
        }
        #[expect(clippy::cast_precision_loss, reason = "six vertices")]
        let count = turned.of.vertices.len() as f32;
        let (average_x, average_y) = (sum_x / count, sum_y / count);
        assert!(
            (average_x - 190.0).abs() < 0.001 && (average_y - 170.0).abs() < 0.001,
            "the mesh's mean is the pivot, which is the centre, got ({average_x}, {average_y})"
        );
    }

    /// Three columns folded back on themselves: the middle one is seen from
    /// behind, and nearest.
    fn folded() -> super::Mesh {
        let xs = [0.0, 60.0, 30.0, 90.0];
        let grid = super::Grid {
            cols: 3,
            rows: 1,
            part: super::UnitRect::WHOLE,
            points: [0.0, 50.0]
                .iter()
                .flat_map(|y| xs.iter().flat_map(move |x| [*x, *y]))
                .collect(),
            depths: [[0.0, 10.0, 10.0, 0.0]; 2].concat(),
            lens: 1.0e6,
        };
        let rect = Rectangle::new((0.0, 0.0).into(), (90.0, 50.0).into());
        super::mesh_grid(
            &grid,
            (0.0, 0.0).into(),
            rect,
            Mat4::IDENTITY,
            (0.5, 0.5),
            1.0,
        )
        .expect("a mesh")
    }

    /// **A back is cut out, coloured, or left as it is**: cut out, it is
    /// neither drawn nor touched; coloured, its triangles alone are told.
    #[test]
    fn a_back_is_cut_out_coloured_or_left_as_it_is() {
        let mesh = folded();
        let (front, back) = ([0.0, 0.0, 0.0, 1.0], [0.9, 0.1, 0.2, 0.0]);
        let told = mesh.behind(front, back);
        assert_eq!(told.len(), mesh.vertices().len() * 4);
        let backs = told.chunks(4).filter(|each| *each == back).count();
        assert_eq!(backs, 6, "the middle column's two triangles");
        let touched = mesh.touched((45.0, 25.0)).expect("drawn there");
        assert!(touched.back && (touched.uv.0 - 0.5).abs() < 1e-3);
        let cut = mesh.without_backs();
        assert_eq!(cut.vertices().len(), 12);
        let touched = cut.touched((45.0, 25.0)).expect("what was behind it");
        assert!(!touched.back && (touched.uv.0 - 0.5).abs() > 0.1);
    }

    /// **The front of a drum is the middle of its nearest line.**
    #[test]
    fn the_front_of_a_drum_is_the_middle_of_its_nearest_line() {
        let (u, v) = folded().nearest().expect("some of it");
        assert!((u - 0.5).abs() < 1e-3 && (v - 0.5).abs() < 1e-3, "{u} {v}");
    }

    /// **A mesh is made once for all who ask**, in a pass and while it stands
    /// still, another for another place, and none is kept once it is not
    /// drawn.
    #[test]
    fn a_mesh_is_made_once_for_all_who_ask() {
        let made = || super::MADE.with_borrow(Vec::len);
        let one = folded();
        let two = folded();
        assert!(std::rc::Rc::ptr_eq(&one.of, &two.of));
        assert_eq!(made(), 1);
        super::sweep();
        assert!(std::rc::Rc::ptr_eq(&one.of, &folded().of), "a pass later");
        for _ in 0..=super::IDLE {
            super::sweep();
        }
        assert_eq!(made(), 0);
        assert!(!std::rc::Rc::ptr_eq(&one.of, &folded().of));
    }

    /// The whole pane, as a part, is exactly the old mesh, bit for bit.
    #[test]
    fn the_whole_part_is_the_whole_mesh() {
        use super::{UnitRect, mesh_part};
        let rect = Rectangle::<f64, Logical>::new((40.0, 90.0).into(), (200.0, 100.0).into());
        let whole = mesh(rect, Mat4::rotate_y(0.3), (0.5, 0.5), 1.0).expect("a mesh");
        let part =
            mesh_part(rect, UnitRect::WHOLE, Mat4::rotate_y(0.3), (0.5, 0.5), 1.0).expect("a mesh");
        assert!(
            whole
                .of
                .vertices
                .iter()
                .zip(&part.of.vertices)
                .all(|(a, b)| a.x == b.x && a.y == b.y && a.u == b.u && a.v == b.v && a.q == b.q)
        );
    }

    /// **A genie grid lands where the Rust genie put it**: a grid of points,
    /// as a geometry's `.vert` places them (the genie's, which wirecheck
    /// holds to the Rust genie on a GPU), through `mesh_grid`, against the
    /// Rust genie's own grid through the same,
    /// through `rotate_y(0.3)` about a pivot of (1, 0), on a screen at
    /// x = 1920, which the shift moves both onto: every vertex within 1e-3
    /// physical px.
    #[test]
    fn a_genie_grid_lands_where_the_rust_genie_put_it() {
        let rect = Rectangle::new((2020.0, 100.0).into(), (800.0, 600.0).into());
        let to = Rectangle::new((2520.0, 1040.0).into(), (64.0, 32.0).into());
        let shift = (-1920.0, 0.0).into();
        let on_screen = Rectangle::new((100.0, 100.0).into(), (800.0, 600.0).into());
        let rust = solium_effects::Deform::Genie {
            progress: 0.37,
            spread: 1.4,
            axis: solium_effects::Axis::Down,
        };
        let oracle = super::oracle_grid(rect, to, rust, super::UnitRect::WHOLE);
        let expected = super::mesh_grid(
            &oracle,
            shift,
            on_screen,
            Mat4::rotate_y(0.3),
            (1.0, 0.0),
            1.0,
        )
        .expect("a mesh");
        let grid = crate::effect::geometry::tests::genie_grid(rect, to, 0.37, 1.4);
        assert_eq!((grid.cols, grid.rows), (oracle.cols, oracle.rows));
        let got = super::mesh_grid(
            &grid,
            shift,
            on_screen,
            Mat4::rotate_y(0.3),
            (1.0, 0.0),
            1.0,
        )
        .expect("a mesh");
        assert_eq!(expected.vertices().len(), got.vertices().len());
        for (a, b) in expected.vertices().iter().zip(got.vertices()) {
            assert!(
                (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3,
                "{a:?} {b:?}"
            );
        }
        // Moved onto the screen: the first point is the window's top-left
        // at progress 0.37 (the top row has not started), 100 px in.
        let flat = super::mesh_grid(&grid, shift, on_screen, Mat4::IDENTITY, (0.5, 0.5), 1.0)
            .expect("a mesh");
        assert!(
            (flat.vertices()[0].x - 100.0).abs() < 1e-3,
            "{:?}",
            flat.vertices()[0]
        );
    }

    /// **A quad reaching behind the viewer is cut at the near plane**, and
    /// the rest of it drawn: a floor laid below the eye and running under
    /// it, toward and past the viewer, keeps triangles, none of them nearer
    /// than `NEAR`, and the far edge where it was; moved wholly behind the
    /// viewer it is an empty mesh, which draws nothing.
    #[test]
    fn a_quad_reaching_behind_the_viewer_is_cut_at_the_near_plane() {
        use super::{NEAR, UnitRect, mesh_part};
        let rect = Rectangle::<f64, Logical>::new((0.0, 0.0).into(), (800.0, 2000.0).into());
        // Laid flat about its centre (x = 400, y = 1000), its top edge away
        // from the viewer, 300 px below the eye, its middle at the screen:
        // the near half reaches 1000 px toward a viewer 800 px away.
        let floor = Mat4::rotate_x(std::f32::consts::FRAC_PI_2)
            .then(Mat4::translate(0.0, 300.0, 0.0))
            .then(Mat4::perspective(800.0));
        let mesh = mesh_part(rect, UnitRect::WHOLE, floor, (0.5, 0.5), 1.0).expect("a mesh");
        assert!(!mesh.is_empty(), "what is in front of the viewer is drawn");
        for corner in mesh.vertices() {
            assert!(
                corner.q <= 1.0 / NEAR + 1e-3,
                "{corner:?} is nearer than the cut"
            );
            assert!(corner.q > 0.0, "{corner:?} is behind the viewer");
        }
        // Its far corners, where the texture's top is, are untouched: the
        // far edge 1000 px into the screen, w = 2.25, drawn 300 / 2.25
        // below the eye.
        let far = mesh
            .vertices()
            .iter()
            .find(|corner| corner.u == 0.0 && corner.v == 0.0)
            .expect("the far corner is kept");
        assert!((1.0 / far.q - 2.25).abs() < 1e-4, "{far:?}");
        assert!((far.y - (1000.0 + 300.0 / 2.25)).abs() < 1e-2, "{far:?}");
        // Nothing of the near edge (v = 1) survives: it is behind the viewer.
        assert!(mesh.vertices().iter().all(|corner| corner.v < 1.0));

        let behind = Mat4::translate(0.0, 0.0, 2000.0).then(Mat4::perspective(800.0));
        let gone = mesh_part(rect, UnitRect::WHOLE, behind, (0.5, 0.5), 1.0).expect("a mesh");
        assert!(gone.is_empty());
        assert_eq!(gone.bounds().size.w * gone.bounds().size.h, 0);
    }

    /// A 200 by 100 window at (300, 400) in cells of 2 by 1, its columns at
    /// these depths, seen from 1000 away.
    fn leaning(depths: [f64; 3]) -> super::Grid {
        let mut points = Vec::new();
        for y in [400.0, 500.0] {
            for x in [300.0, 400.0, 500.0] {
                points.extend([x, y]);
            }
        }
        super::Grid {
            cols: 2,
            rows: 1,
            part: super::UnitRect::WHOLE,
            points,
            depths: [depths, depths].concat(),
            lens: 1000.0,
        }
    }

    /// `grid` on a screen at the origin, its window leaning by `matrix`.
    fn drawn(grid: &super::Grid, matrix: Mat4) -> super::Mesh {
        let rect = Rectangle::<f64, Logical>::new((300.0, 400.0).into(), (200.0, 100.0).into());
        super::mesh_grid(grid, (0.0, 0.0).into(), rect, matrix, (0.5, 0.5), 1.0).expect("a mesh")
    }

    /// **A point on a bent window is found where it was drawn** (#197): every
    /// grid point of a window leaning back is found at its own place in the
    /// texture, the middle of a cell by the perspective and not by halves, a
    /// point past the shape is on nothing, and where the window is folded
    /// over itself what is nearer the viewer has the point.
    #[test]
    fn a_point_on_a_bent_window_is_found_where_it_was_drawn() {
        use super::{Grid, UnitRect, mesh_grid};
        let leaning = Grid {
            cols: 1,
            rows: 1,
            part: UnitRect::WHOLE,
            points: vec![100.0, 100.0, 300.0, 100.0, 100.0, 300.0, 300.0, 300.0],
            depths: vec![-1000.0, -1000.0, 0.0, 0.0],
            lens: 1000.0,
        };
        let rect = Rectangle::new((100.0, 100.0).into(), (200.0, 200.0).into());
        let mesh = mesh_grid(
            &leaning,
            (0.0, 0.0).into(),
            rect,
            Mat4::IDENTITY,
            (0.5, 0.5),
            1.0,
        )
        .expect("a mesh");
        // The top edge is twice as far away, so half as wide and half as far
        // from the middle: drawn from (150, 150) to (250, 150).
        let near = |got: Option<(f64, f64)>, want: (f64, f64)| {
            let (u, v) = got.expect("on the window");
            assert!(
                (u - want.0).abs() < 1e-4 && (v - want.1).abs() < 1e-4,
                "({u}, {v}) for {want:?}"
            );
        };
        let texture_at = |mesh: &super::Mesh, at| mesh.touched(at).map(|touched| touched.uv);
        near(texture_at(&mesh, (150.5, 150.0)), (0.005, 0.0));
        near(texture_at(&mesh, (200.0, 299.99)), (0.5, 0.99997));
        // Two thirds of the way down the picture is half way down the window.
        near(texture_at(&mesh, (200.0, 200.0)), (0.5, 0.5));
        assert_eq!(mesh.touched((110.0, 160.0)), None, "beside it");
        assert_eq!(mesh.touched((200.0, 140.0)), None, "above it");

        let folded = Grid {
            cols: 2,
            rows: 1,
            part: UnitRect::WHOLE,
            points: vec![
                0.0, 0.0, 100.0, 0.0, 0.0, 0.0, 0.0, 100.0, 100.0, 100.0, 0.0, 100.0,
            ],
            depths: vec![10.0, 5.0, 0.0, 10.0, 5.0, 0.0],
            lens: 1.0e5,
        };
        let mesh = mesh_grid(
            &folded,
            (0.0, 0.0).into(),
            Rectangle::new((0.0, 0.0).into(), (200.0, 100.0).into()),
            Mat4::IDENTITY,
            (0.5, 0.5),
            1.0,
        )
        .expect("a mesh");
        let on = mesh.touched((40.0, 50.0)).expect("on it");
        assert!(
            (on.uv.0 - 0.2).abs() < 1e-3,
            "the nearer half has it: {on:?}"
        );
        assert!(!on.back && on.near > 0.0);
    }

    /// **Past its edge a mesh goes on as it was going**, as far as is asked
    /// and no further: a resize border hangs outside a bent window, and a
    /// press dragged off one goes on being heard.
    #[test]
    fn past_its_edge_a_mesh_goes_on_as_it_was_going() {
        let rect = Rectangle::new((100.0, 100.0).into(), (200.0, 100.0).into());
        let mesh = mesh(rect, Mat4::IDENTITY, (0.5, 0.5), 1.0).expect("a mesh");
        assert_eq!(mesh.touched((304.0, 150.0)), None);
        let past = mesh
            .touched_within((304.0, 150.0), 8.0)
            .expect("the border");
        assert!((past.uv.0 - 1.02).abs() < 1e-4 && (past.uv.1 - 0.5).abs() < 1e-4);
        assert_eq!(mesh.touched_within((304.0, 150.0), 3.0), None);
        // Turned over, it is seen from behind, and the same point of it is
        // on the other side.
        let over = super::mesh(rect, Mat4::rotate_y(std::f32::consts::PI), (0.5, 0.5), 1.0)
            .expect("a mesh");
        let back = over.touched((120.0, 150.0)).expect("its back");
        assert!(back.back && (back.uv.0 - 0.9).abs() < 1e-4, "{back:?}");
    }

    /// **A grid of no depth is the flat grid**, vertex for vertex, whatever
    /// the lens, and one that answers depths of nothing is where it is.
    #[test]
    fn a_grid_of_no_depth_is_the_flat_grid() {
        let flat = super::Grid {
            depths: Vec::new(),
            lens: 0.0,
            ..leaning([0.0; 3])
        };
        let plain = drawn(&flat, Mat4::IDENTITY);
        let lensed = drawn(
            &super::Grid {
                lens: 1000.0,
                ..flat.clone()
            },
            Mat4::IDENTITY,
        );
        assert_eq!(plain.interleaved(), lensed.interleaved());
        assert_eq!(
            plain.interleaved(),
            drawn(&leaning([0.0; 3]), Mat4::IDENTITY).interleaved()
        );
    }

    /// **A point nearer the viewer is drawn larger**: 200 of the 1000 to the
    /// viewer is a fifth farther from the middle for four fifths of the way,
    /// its texture foreshortened with it, and `Grid::seen` says the same.
    #[test]
    fn a_point_nearer_the_viewer_is_drawn_larger() {
        let grid = leaning([200.0, 0.0, -250.0]);
        let mesh = drawn(&grid, Mat4::IDENTITY);
        let at = |u: f32| {
            mesh.vertices()
                .iter()
                .find(|corner| (corner.u - u).abs() < 1e-6 && corner.v == 0.0)
                .copied()
                .expect("a corner")
        };
        // The middle is (400, 450): 100 / 0.8 out to the left, 100 / 1.25 to
        // the right.
        let (near, far) = (at(0.0), at(1.0));
        assert!((near.x - 275.0).abs() < 1e-3 && (near.y - 387.5).abs() < 1e-3);
        assert!((far.x - 480.0).abs() < 1e-3 && (far.y - 410.0).abs() < 1e-3);
        assert!((near.q - 1.25).abs() < 1e-5 && (far.q - 0.8).abs() < 1e-5);
        assert_eq!(grid.seen(0, (400.0, 450.0)), Some((275.0, 387.5)));
        // Under a matrix with a perspective of its own, that one is it.
        let turned = drawn(&grid, Mat4::perspective(1000.0));
        for (a, b) in turned.vertices().iter().zip(mesh.vertices()) {
            assert!((a.x - b.x).abs() < 1e-2 && (a.y - b.y).abs() < 1e-2);
        }
    }

    /// **A tilt coming or going does not pop a bent window**: a matrix whose
    /// perspective has all but gone draws the bend as no matrix does, and a
    /// bend that has all but gone is drawn as the tilt alone is.
    #[test]
    fn a_tilt_coming_or_going_does_not_pop_a_bent_window() {
        let near = |a: &super::Mesh, b: &super::Mesh, what: &str| {
            // By their place on the window: a deep mesh is sorted.
            for a in a.vertices() {
                let b = b
                    .vertices()
                    .iter()
                    .find(|b| (b.u - a.u).abs() + (b.v - a.v).abs() < 1e-6)
                    .expect("the same point");
                assert!(
                    (a.x - b.x).abs() < 0.1 && (a.y - b.y).abs() < 0.1,
                    "{what}: ({}, {}) for ({}, {})",
                    a.x,
                    a.y,
                    b.x,
                    b.y
                );
            }
        };
        let bent = leaning([200.0, 0.0, -250.0]);
        near(
            &drawn(&bent, Mat4::perspective(1.0e8)),
            &drawn(&bent, Mat4::IDENTITY),
            "a perspective all but gone",
        );
        let flat = super::Grid {
            depths: Vec::new(),
            lens: 0.0,
            ..bent
        };
        for tilt in [
            Mat4::rotate_y(0.6),
            Mat4::rotate_y(0.6).then(Mat4::perspective(5000.0)),
        ] {
            near(
                &drawn(&leaning([0.001, 0.0, 0.001]), tilt),
                &drawn(&flat, tilt),
                "a bend all but gone",
            );
        }
    }

    /// **What is nearer the viewer is drawn last**, over what is behind it: a
    /// window folded in two has no depth buffer to say so.
    #[test]
    fn what_is_nearer_the_viewer_is_drawn_last() {
        let first = |depths| {
            let mesh = drawn(&leaning(depths), Mat4::IDENTITY);
            mesh.vertices()[..3]
                .iter()
                .map(|corner| corner.u)
                .fold(0.0_f32, f32::max)
        };
        assert!(first([0.0, 0.0, 300.0]) <= 0.5 + 1e-6, "the left is behind");
        assert!(first([300.0, 0.0, 0.0]) > 0.5, "the right is behind");
    }

    /// **A grid short of its points draws nothing**, rather than a mesh
    /// that reads past what was written.
    #[test]
    fn a_grid_short_of_its_points_draws_nothing() {
        let rect = Rectangle::<f64, Logical>::new((0.0, 0.0).into(), (100.0, 100.0).into());
        let short = super::Grid {
            cols: 2,
            rows: 2,
            part: super::UnitRect::WHOLE,
            points: vec![0.0; 16],
            depths: Vec::new(),
            lens: 0.0,
        };
        assert!(
            super::mesh_grid(
                &short,
                (0.0, 0.0).into(),
                rect,
                Mat4::IDENTITY,
                (0.5, 0.5),
                1.0
            )
            .is_none()
        );
    }

    /// **A part of the pane lands where the whole pane puts those points**: a
    /// menu turns and folds with its window, about the window's own pivot.
    #[test]
    fn a_part_of_the_pane_lands_where_the_whole_pane_puts_those_points() {
        use super::{UnitRect, mesh_part};
        let rect = Rectangle::<f64, Logical>::new((40.0, 90.0).into(), (200.0, 100.0).into());
        let turn = Mat4::rotate_y(0.3);
        let whole = mesh(rect, turn, (0.5, 0.5), 1.0).expect("a mesh");
        let right = mesh_part(
            rect,
            UnitRect {
                u0: 0.5,
                v0: 0.0,
                u1: 1.0,
                v1: 1.0,
            },
            turn,
            (0.5, 0.5),
            1.0,
        )
        .expect("a mesh");
        // One cell each: whole is (0,0) (1,0) (1,1) …; the right half's (1,0)
        // corner is the whole's (1,0) corner.
        let (a, b) = (whole.of.vertices[1], right.of.vertices[1]);
        assert!((a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3);
        assert!(
            (right.of.vertices[1].u - 1.0).abs() < 1e-6,
            "texture coordinates run 0..1 across the part"
        );
        // A part reaching past the pane is extrapolated, not clamped.
        let past = mesh_part(
            rect,
            UnitRect {
                u0: 0.8,
                v0: 0.8,
                u1: 1.3,
                v1: 1.4,
            },
            Mat4::IDENTITY,
            (0.5, 0.5),
            1.0,
        )
        .expect("a mesh");
        assert!((past.of.vertices[2].x - (40.0 + 200.0 * 1.3)).abs() < 1e-3);
    }

    /// **A rectangle inside a part is measured across the part**: the pane
    /// inside a capture reaching a quarter past it on the left and half past
    /// it at the bottom, and the pane itself in a capture of the pane.
    #[test]
    fn a_rectangle_inside_a_part_is_measured_across_the_part() {
        use super::UnitRect;
        let part = UnitRect {
            u0: -0.25,
            v0: 0.0,
            u1: 1.0,
            v1: 1.5,
        };
        assert_eq!(
            UnitRect::WHOLE.in_part(part),
            UnitRect {
                u0: 0.2,
                v0: 0.0,
                u1: 1.0,
                v1: 1.0 / 1.5,
            }
        );
        assert_eq!(UnitRect::WHOLE.in_part(UnitRect::WHOLE), UnitRect::WHOLE);
    }

    /// **A part's bounds on a mesh are its cells'**: the whole mesh's for
    /// the whole pane, the bottom row's for the bottom of the pane, none
    /// for a part off the mesh (amended 2026-10-14, live under motion and
    /// warps).
    #[test]
    fn a_parts_bounds_on_a_mesh_are_its_cells() {
        use super::{Grid, UnitRect, mesh_grid};
        // A 2 by 2 funnel: the top row 400 wide, the bottom pulled in to 200.
        let grid = Grid {
            cols: 2,
            rows: 2,
            part: UnitRect::WHOLE,
            depths: Vec::new(),
            lens: 0.0,
            points: vec![
                0.0, 0.0, 200.0, 0.0, 400.0, 0.0, //
                50.0, 100.0, 200.0, 100.0, 350.0, 100.0, //
                100.0, 300.0, 200.0, 300.0, 300.0, 300.0,
            ],
        };
        let rect = Rectangle::<f64, Logical>::new((0.0, 0.0).into(), (400.0, 300.0).into());
        let mesh = mesh_grid(
            &grid,
            smithay::utils::Point::from((0.0, 0.0)),
            rect,
            Mat4::IDENTITY,
            (0.5, 0.5),
            1.0,
        )
        .expect("a mesh");
        let whole = mesh.part_bounds(UnitRect::WHOLE).expect("bounds");
        assert_eq!(
            (whole.loc.x, whole.loc.y, whole.size.w, whole.size.h),
            (0.0, 0.0, 400.0, 300.0)
        );
        let low = mesh
            .part_bounds(UnitRect {
                u0: 0.0,
                v0: 0.6,
                u1: 1.0,
                v1: 1.0,
            })
            .expect("bounds");
        assert_eq!(
            (low.loc.x, low.loc.y, low.size.w, low.size.h),
            (50.0, 100.0, 300.0, 200.0)
        );
        assert!(
            mesh.part_bounds(UnitRect {
                u0: 1.2,
                v0: 0.0,
                u1: 1.4,
                v1: 1.0,
            })
            .is_none()
        );
        assert_eq!(
            mesh.bounds(),
            Rectangle::new((0, 0).into(), (400, 300).into())
        );
    }

    /// **A mesh with room reaches a pixel past its part** on every side, turned
    /// or not, and the part is where it was in it.
    #[test]
    fn a_mesh_with_room_reaches_a_pixel_past_its_part() {
        let rect = Rectangle::new((10.0, 20.0).into(), (40.0, 20.0).into());
        let room = super::Mesh::quad(rect).with_room([40.0, 20.0]);
        assert_eq!(
            room.bounds(),
            Rectangle::new((9, 19).into(), (42, 22).into())
        );
        let first = room.vertices()[0];
        assert!((first.u + 0.025).abs() < 1e-6 && (first.v + 0.05).abs() < 1e-6);
        // A quarter turn: across is down the screen.
        let turned = super::Mesh::between([
            (30.0, 0.0).into(),
            (30.0, 40.0).into(),
            (10.0, 40.0).into(),
            (10.0, 0.0).into(),
        ])
        .with_room([40.0, 20.0]);
        assert_eq!(
            turned.bounds(),
            Rectangle::new((9, -1).into(), (22, 42).into())
        );
    }

    /// **A mesh between four corners keeps its middle**: a rectangle only
    /// turned has every weight 1, and one seen at an angle has its texture's
    /// middle where its diagonals cross, not half way along them.
    #[test]
    fn a_mesh_between_corners_keeps_its_middle() {
        let turned = super::Mesh::between([
            (10.0, 0.0).into(),
            (20.0, 10.0).into(),
            (10.0, 20.0).into(),
            (0.0, 10.0).into(),
        ]);
        assert!(
            turned
                .vertices()
                .iter()
                .all(|each| (each.q - 1.0).abs() < 1e-6)
        );
        let away = super::Mesh::between([
            (25.0, 0.0).into(),
            (75.0, 0.0).into(),
            (100.0, 100.0).into(),
            (0.0, 100.0).into(),
        ]);
        let [a, _, c, ..] = away.vertices() else {
            panic!("two triangles");
        };
        // Half way through the texture along a to c, in perspective.
        let y = a.y + (c.y - a.y) * a.q / (a.q + c.q);
        assert!((y - 100.0 / 3.0).abs() < 1e-3, "{y}");
    }
}
