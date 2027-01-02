#![expect(
    unsafe_code,
    reason = "a depth buffer is raw GL: Smithay's frames have none"
)]

//! One scene in three dimensions: what is drawn through a matrix or a mesh
//! on one monitor, one after another with nothing flat between, covering
//! each other pixel by pixel (`effects.depth`).
//!
//! Without it each window is drawn whole over the one behind it, which is
//! right until two of them cross, or one is a ball in front of another's
//! middle. With it the run is one element, which draws its members into a
//! picture of its own with a depth buffer, and the picture where they were:
//! first every solid pixel, the nearest winning whatever the order, then
//! every see-through one over them, the farthest member first. A window's
//! glass is solid in the window's shape, so a window of glass covers, and is
//! covered, as a solid one is.
//!
//! The members are drawn by their own code and programs, a folder's `.frag`
//! included, which take their depth and their half of the pixels from three
//! vertex attributes that are nothing anywhere else
//! (`solium_effects::glsl::SCENE_ATTRIBUTES`).
//!
//! Nothing is made while no monitor has such a run, and what was made goes at
//! the pass after the last one does ([`Scenes::begin`]).

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use smithay::{
    backend::renderer::{
        element::{Element as _, Id, Kind, RenderElement, UnderlyingStorage},
        gles::{GlesError, GlesFrame, GlesRenderer, ffi},
        utils::{CommitCounter, DamageBag, DamageSet, DamageSnapshot, OpaqueRegions},
    },
    utils::{Buffer, Physical, Rectangle, Scale},
};

use crate::{
    effect::beneath::Beneath,
    render::Element,
    warp::{Mesh, Warp, scissor_box},
};

/// What a warp brings to a scene it may be a member of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Share {
    /// Whose it is: a window's menus and its glass are the window's.
    pub(crate) owner: u64,
    /// How far it is lifted toward the viewer past where its mesh has it: a
    /// present's `z`, logical pixels.
    pub(crate) lift: f32,
    /// Whether its mesh has depths of its own, and may cross itself.
    pub(crate) deep: bool,
}

/// How much nearer each member is than the one it is drawn over, logical
/// pixels: two on one plane keep the order they are drawn in.
const STEP: f32 = 0.04;

/// The attributes a scene gives, by `SCENE_ATTRIBUTES`' places.
const NEAR: u32 = 7;
const CUT: u32 = 6;

/// One thing drawn in a scene.
#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "a handful held for one frame, nearly all of them pictures"
)]
pub(crate) enum Member {
    Picture(Warp),
    Glass(Beneath),
}

impl Member {
    fn mesh(&self) -> &Mesh {
        match self {
            Self::Picture(warp) => warp.mesh(),
            Self::Glass(beneath) => beneath.mesh(),
        }
    }

    fn share(&self) -> Option<Share> {
        match self {
            Self::Picture(warp) => warp.share(),
            Self::Glass(beneath) => beneath.share(),
        }
    }

    fn seen(&self) -> Seen {
        let (id, commit, bounds, alpha) = match self {
            Self::Picture(warp) => (
                warp.id(),
                warp.current_commit(),
                warp.geometry(Scale::from(1.0)),
                warp.alpha(),
            ),
            Self::Glass(beneath) => (
                beneath.id(),
                beneath.current_commit(),
                beneath.geometry(Scale::from(1.0)),
                beneath.alpha(),
            ),
        };
        Seen {
            id: id.clone(),
            commit,
            bounds,
            alpha,
            lift: self.share().map_or(0.0, |share| share.lift),
        }
    }

    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        rects: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        // Its rectangles are measured from the frame's own corner here, as
        // `dst` is that.
        let whole = Rectangle::default();
        match self {
            Self::Picture(warp) => warp.draw(frame, warp.src(), whole, rects, &[]),
            Self::Glass(beneath) => beneath.draw(frame, beneath.src(), whole, rects, &[]),
        }
    }
}

/// A member as a monitor's last frame had it: what says where the scene
/// changed.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    id: Id,
    commit: CommitCounter,
    bounds: Rectangle<i32, Physical>,
    alpha: f32,
    lift: f32,
}

/// Where a scene that was `was` and is `now` has changed: where whatever
/// came, went, moved or was drawn anew is, and was. All of it when what
/// stayed changed its order.
/// `tests::only_what_changed_is_drawn_again`.
fn changed(was: &[Seen], now: &[Seen]) -> Vec<Rectangle<i32, Physical>> {
    let mut damage = Vec::new();
    let mut kept = Vec::new();
    for each in was {
        match now.iter().position(|other| other == each) {
            Some(at) => kept.push(at),
            None => damage.push(each.bounds),
        }
    }
    damage.extend(
        now.iter()
            .filter(|each| !was.contains(each))
            .map(|each| each.bounds),
    );
    if !kept.is_sorted() {
        damage.extend(now.iter().map(|each| each.bounds));
    }
    damage
}

/// One run on one monitor, from frame to frame.
#[derive(Debug)]
struct Kept {
    id: Id,
    bag: DamageBag<i32, Physical>,
    members: Vec<Seen>,
    bounds: Rectangle<i32, Physical>,
    pass: u64,
}

/// Every monitor's scenes, and the one set of GL things they are drawn with.
#[derive(Debug, Default)]
pub(crate) struct Scenes {
    kept: HashMap<(String, usize), Kept>,
    canvas: Rc<RefCell<Canvas>>,
    pass: u64,
}

impl Scenes {
    /// A pass begins, with `effects.depth` `on` or not. Once no monitor's
    /// last frame had a scene in it ([`Self::gather`]), or it is turned off,
    /// the buffers go, so a desktop with nothing in three dimensions holds
    /// none.
    pub(crate) fn begin(&mut self, renderer: &mut GlesRenderer, on: bool) {
        if self.kept.is_empty() && self.canvas.borrow().size == (0, 0) {
            return;
        }
        let last = self.pass;
        self.pass += 1;
        // A monitor with nothing new to draw is not asked for its frame, and
        // keeps the scene in it; one not asked for so long is gone.
        self.kept.retain(|_, kept| on && kept.pass + 240 > last);
        if self.kept.is_empty() {
            let canvas = self.canvas.clone();
            let freed = renderer.with_context(|gl| {
                // SAFETY: a context is current inside `with_context`, and the
                // canvas's names were made against it.
                unsafe { canvas.borrow_mut().free(gl) }
            });
            if let Err(err) = freed {
                tracing::debug!(?err, "a scene's buffers were not freed");
            }
        }
    }

    /// `elements`, front to back, with each run of what is in three
    /// dimensions made one scene: on `monitor`, with `samples` of a pixel.
    /// A run where nothing can cross anything stays as it is, and costs
    /// nothing more. What the monitor's last frame had past this one's is
    /// let go of: `tests::a_monitor_without_a_scene_keeps_none`.
    pub(crate) fn gather(
        &mut self,
        elements: Vec<Element>,
        monitor: &str,
        samples: u8,
    ) -> Vec<Element> {
        if !elements.iter().any(|each| share_of(each).is_some()) {
            self.kept.retain(|(of, _), _| of != monitor);
            return elements;
        }
        let mut gathered = Vec::with_capacity(elements.len());
        let mut run: Vec<Element> = Vec::new();
        let mut at = 0;
        let mut close = |run: &mut Vec<Element>, gathered: &mut Vec<Element>| {
            if !crosses(run) {
                gathered.append(run);
                return;
            }
            let members: Vec<Member> = run
                .drain(..)
                .filter_map(|each| match each {
                    Element::Warped(warp) => Some(Member::Picture(warp)),
                    Element::Beneath(beneath) => Some(Member::Glass(beneath)),
                    _ => None,
                })
                .collect();
            gathered.push(Element::Scene(self.scene(members, (monitor, at), samples)));
            at += 1;
        };
        for each in elements {
            if share_of(&each).is_some() {
                run.push(each);
            } else {
                if !run.is_empty() {
                    close(&mut run, &mut gathered);
                }
                gathered.push(each);
            }
        }
        if !run.is_empty() {
            close(&mut run, &mut gathered);
        }
        self.kept
            .retain(|(of, index), _| of != monitor || *index < at);
        gathered
    }

    fn scene(&mut self, members: Vec<Member>, (monitor, at): (&str, usize), samples: u8) -> Scene {
        let now: Vec<Seen> = members.iter().map(Member::seen).collect();
        let bounds = now
            .iter()
            .map(|each| each.bounds)
            .reduce(Rectangle::merge)
            .unwrap_or_default();
        let pass = self.pass;
        let kept = self
            .kept
            .entry((monitor.to_owned(), at))
            .or_insert_with(|| Kept {
                id: Id::new(),
                bag: DamageBag::default(),
                members: Vec::new(),
                bounds,
                pass,
            });
        kept.pass = pass;
        // Measured from the scene's own corner; a corner that moved damages
        // all of it, as the tracker does for a geometry that changed.
        if kept.bounds != bounds {
            kept.bag.reset();
            kept.bag.add([Rectangle::from_size(bounds.size)]);
        } else {
            let damage = changed(&kept.members, &now);
            if !damage.is_empty() {
                kept.bag.add(
                    damage
                        .into_iter()
                        .map(|rect| Rectangle::new(rect.loc - bounds.loc, rect.size)),
                );
            }
        }
        kept.members = now;
        kept.bounds = bounds;
        Scene {
            id: kept.id.clone(),
            damage: kept.bag.snapshot(),
            bounds,
            members,
            samples,
            canvas: self.canvas.clone(),
        }
    }
}

/// What `element` brings to a scene, when it may be in one.
fn share_of(element: &Element) -> Option<Share> {
    match element {
        Element::Warped(warp) => warp.share(),
        Element::Beneath(beneath) => beneath.share(),
        _ => None,
    }
}

/// Whether anything of a run can be both in front of and behind another
/// thing of it: two owners' pictures that overlap, or one mesh that folds.
fn crosses(run: &[Element]) -> bool {
    let placed: Vec<(Share, Rectangle<i32, Physical>)> = run
        .iter()
        .filter_map(|each| Some((share_of(each)?, each.geometry(Scale::from(1.0)))))
        .collect();
    meet(&placed)
}

/// `tests::a_run_is_a_scene_only_where_something_can_cross`.
fn meet(placed: &[(Share, Rectangle<i32, Physical>)]) -> bool {
    placed.iter().enumerate().any(|(at, (share, rect))| {
        share.deep
            || placed
                .iter()
                .skip(at + 1)
                .any(|(other, beside)| other.owner != share.owner && rect.overlaps(*beside))
    })
}

/// How deep each corner of each member is, in clip space: -1 the nearest of
/// them all and 1 the farthest, each member `STEP` nearer than the one after
/// it, which it is drawn over.
/// `tests::on_one_plane_the_order_drawn_is_kept_and_nearer_is_less`.
fn depths<'a>(
    meshes: impl DoubleEndedIterator<Item = (&'a Mesh, f32)> + ExactSizeIterator,
) -> Vec<f32> {
    let count = meshes.len();
    let mut lowest = f32::MAX;
    let mut highest = f32::MIN;
    let mut depths = Vec::new();
    for (at, (mesh, lift)) in meshes.enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "a few dozen members")]
        let lift = lift + STEP * (count - at) as f32;
        for corner in mesh.vertices() {
            let near = corner.z + lift;
            lowest = lowest.min(near);
            highest = highest.max(near);
            depths.push(near);
        }
    }
    let over = (highest - lowest).max(f32::EPSILON);
    for depth in &mut depths {
        *depth = 1.0 - 2.0 * (*depth - lowest) / over;
    }
    depths
}

/// One run of a monitor's frame in three dimensions, drawn with a depth
/// buffer.
#[derive(Debug)]
pub(crate) struct Scene {
    id: Id,
    damage: DamageSnapshot<i32, Physical>,
    bounds: Rectangle<i32, Physical>,
    /// Front to back, as the run was.
    members: Vec<Member>,
    samples: u8,
    canvas: Rc<RefCell<Canvas>>,
}

impl smithay::backend::renderer::element::Element for Scene {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.damage.current_commit()
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size((f64::from(self.bounds.size.w), f64::from(self.bounds.size.h)).into())
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.bounds
    }

    fn damage_since(
        &self,
        _scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        self.damage
            .damage_since(commit)
            .unwrap_or_else(|| DamageSet::from_slice(&[Rectangle::from_size(self.bounds.size)]))
    }

    /// None, as none of its members claims any.
    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::default()
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for Scene {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        _src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        if damage.is_empty() {
            return Ok(());
        }
        let rects: Vec<Rectangle<i32, Physical>> = damage
            .iter()
            .map(|rect| Rectangle::new(dst.loc + rect.loc, rect.size))
            .collect();
        let projection = *frame.projection();
        let depths = depths(self.members.iter().map(|member| {
            (
                member.mesh(),
                member.share().map_or(0.0, |share| share.lift),
            )
        }));
        let mut canvas = self.canvas.borrow_mut();
        let begun = frame.with_context(|gl| {
            // SAFETY: a context is current inside `with_context`, and every
            // name of the canvas was made against it.
            unsafe { canvas.begin(gl, self.samples, &projection, &rects, &depths) }
        })?;
        let Some(held) = begun else {
            // No depth buffer to be had: in the order they came, as without.
            return self
                .members
                .iter()
                .rev()
                .try_for_each(|member| member.draw(frame, &rects));
        };
        let drawn = self.both(frame, &canvas, &rects);
        frame.with_context(|gl| {
            // SAFETY: as above.
            unsafe { canvas.end(gl, &held) };
        })?;
        drawn
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

impl Scene {
    /// Every solid pixel, nearest member first, as most of what is behind is
    /// then never drawn; then every see-through one, farthest first.
    fn both(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        canvas: &Canvas,
        rects: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let mut first = Vec::with_capacity(self.members.len());
        let mut count = 0;
        for member in &self.members {
            first.push(count);
            count += member.mesh().vertices().len();
        }
        let solid = self.members.iter().zip(&first).map(|each| (each, true));
        let clear = self
            .members
            .iter()
            .zip(&first)
            .rev()
            .map(|each| (each, false));
        for ((member, first), solid) in solid.chain(clear) {
            frame.with_context(|gl| {
                // SAFETY: a context is current, and the canvas began in it.
                unsafe { canvas.member(gl, *first, solid) };
            })?;
            member.draw(frame, rects)?;
        }
        Ok(())
    }
}

/// What the frame was drawing into when a scene began, put back as it ends.
#[derive(Debug)]
struct Held {
    framebuffer: [i32; 2],
    scissor: [i32; 4],
    scissored: bool,
    /// The damage, in window pixels.
    boxes: Vec<[i32; 4]>,
}

/// The GL things scenes are drawn with: a picture with a depth buffer, as
/// large as the largest monitor drawn with one, and the program that puts it
/// on the screen.
#[derive(Debug, Default)]
struct Canvas {
    size: (i32, i32),
    samples: u8,
    /// Where the members are drawn, and, with more samples than one, where
    /// they are brought down to one.
    drawn: u32,
    single: u32,
    /// The colour of `drawn` with more samples than one, and its depth.
    colour: u32,
    depth: u32,
    texture: u32,
    buffer: u32,
    corners: u32,
    program: u32,
    /// Not to be had on this GPU, said once.
    refused: bool,
}

const COPY_VERTEX: &str = r"
attribute vec2 position;
void main() { gl_Position = vec4(position, 0.0, 1.0); }
";

const COPY_FRAGMENT: &str = r"
precision highp float;
uniform sampler2D tex;
uniform vec2 texel;
void main() { gl_FragColor = texture2D(tex, gl_FragCoord.xy * texel); }
";

impl Canvas {
    /// # Safety
    /// The context the canvas was made in is current.
    unsafe fn free(&mut self, gl: &ffi::Gles2) {
        // SAFETY: the caller's contract; a name of 0 is ignored.
        unsafe {
            gl.DeleteFramebuffers(2, [self.drawn, self.single].as_ptr());
            gl.DeleteRenderbuffers(2, [self.colour, self.depth].as_ptr());
            gl.DeleteTextures(1, &raw const self.texture);
            gl.DeleteBuffers(2, [self.buffer, self.corners].as_ptr());
            gl.DeleteProgram(self.program);
        }
        *self = Self {
            refused: self.refused,
            ..Self::default()
        };
    }

    /// Make the canvas at least `size`, or say it cannot be had.
    ///
    /// # Safety
    /// A GL context is current: always the same one.
    unsafe fn make(&mut self, gl: &ffi::Gles2, size: (i32, i32), samples: u8) -> bool {
        if self.refused {
            return false;
        }
        if self.size.0 >= size.0 && self.size.1 >= size.1 && self.samples == samples {
            return true;
        }
        let size = (self.size.0.max(size.0), self.size.1.max(size.1));
        // SAFETY: the caller's contract.
        unsafe {
            self.free(gl);
            let mut most = 0;
            gl.GetIntegerv(ffi::MAX_SAMPLES, &raw mut most);
            let many = i32::from(samples).min(most);
            let (w, h) = size;
            let rgba = ffi::RGBA8;
            gl.GenTextures(1, &raw mut self.texture);
            gl.BindTexture(ffi::TEXTURE_2D, self.texture);
            gl.TexStorage2D(ffi::TEXTURE_2D, 1, rgba, w, h);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.GenFramebuffers(1, &raw mut self.single);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, self.single);
            gl.FramebufferTexture2D(
                ffi::FRAMEBUFFER,
                ffi::COLOR_ATTACHMENT0,
                ffi::TEXTURE_2D,
                self.texture,
                0,
            );
            gl.GenRenderbuffers(1, &raw mut self.depth);
            gl.BindRenderbuffer(ffi::RENDERBUFFER, self.depth);
            if many > 1 {
                gl.RenderbufferStorageMultisample(
                    ffi::RENDERBUFFER,
                    many,
                    ffi::DEPTH_COMPONENT24,
                    w,
                    h,
                );
                gl.GenRenderbuffers(1, &raw mut self.colour);
                gl.BindRenderbuffer(ffi::RENDERBUFFER, self.colour);
                gl.RenderbufferStorageMultisample(ffi::RENDERBUFFER, many, rgba, w, h);
                gl.GenFramebuffers(1, &raw mut self.drawn);
                gl.BindFramebuffer(ffi::FRAMEBUFFER, self.drawn);
                gl.FramebufferRenderbuffer(
                    ffi::FRAMEBUFFER,
                    ffi::COLOR_ATTACHMENT0,
                    ffi::RENDERBUFFER,
                    self.colour,
                );
            } else {
                gl.RenderbufferStorage(ffi::RENDERBUFFER, ffi::DEPTH_COMPONENT24, w, h);
            }
            gl.FramebufferRenderbuffer(
                ffi::FRAMEBUFFER,
                ffi::DEPTH_ATTACHMENT,
                ffi::RENDERBUFFER,
                self.depth,
            );
            gl.BindRenderbuffer(ffi::RENDERBUFFER, 0);
            let whole = gl.CheckFramebufferStatus(ffi::FRAMEBUFFER) == ffi::FRAMEBUFFER_COMPLETE;
            let program = crate::warp::link(gl, (COPY_VERTEX, COPY_FRAGMENT), ("", "", ""));
            self.refused = !whole || program.is_err();
            self.program = program.unwrap_or_default();
            gl.GenBuffers(1, &raw mut self.buffer);
            gl.GenBuffers(1, &raw mut self.corners);
            gl.BindBuffer(ffi::ARRAY_BUFFER, self.corners);
            // One triangle over everything, which the scissor cuts.
            let corners: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
            gl.BufferData(
                ffi::ARRAY_BUFFER,
                isize::try_from(std::mem::size_of_val(&corners)).unwrap_or_default(),
                corners.as_ptr().cast(),
                ffi::STATIC_DRAW,
            );
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
        }
        self.size = size;
        self.samples = samples;
        if self.refused {
            tracing::warn!("no depth buffer on this GPU: effects.depth does nothing");
        }
        !self.refused
    }

    /// Draw into the canvas from now on, cleared under `rects`. `None` when
    /// there is no canvas to be had, and then nothing has changed.
    ///
    /// # Safety
    /// A GL context is current: always the same one.
    unsafe fn begin(
        &mut self,
        gl: &ffi::Gles2,
        samples: u8,
        projection: &[f32; 9],
        rects: &[Rectangle<i32, Physical>],
        depths: &[f32],
    ) -> Option<Held> {
        let mut viewport = [0_i32; 4];
        let mut framebuffer = [0_i32; 2];
        let mut scissor = [0_i32; 4];
        // SAFETY: the caller's contract.
        unsafe {
            gl.GetIntegerv(ffi::VIEWPORT, viewport.as_mut_ptr());
            gl.GetIntegerv(ffi::DRAW_FRAMEBUFFER_BINDING, &raw mut framebuffer[0]);
            gl.GetIntegerv(ffi::READ_FRAMEBUFFER_BINDING, &raw mut framebuffer[1]);
            gl.GetIntegerv(ffi::SCISSOR_BOX, scissor.as_mut_ptr());
            let scissored = gl.IsEnabled(ffi::SCISSOR_TEST) == ffi::TRUE;
            let size = (viewport[0] + viewport[2], viewport[1] + viewport[3]);
            let held = Held {
                framebuffer,
                scissor,
                scissored,
                boxes: rects
                    .iter()
                    .map(|rect| scissor_box(projection, viewport, *rect))
                    .collect(),
            };
            if !self.make(gl, size, samples) {
                restore(gl, &held);
                return None;
            }
            gl.BindFramebuffer(ffi::FRAMEBUFFER, self.target());
            gl.Enable(ffi::SCISSOR_TEST);
            gl.DepthMask(ffi::TRUE);
            gl.ClearColor(0.0, 0.0, 0.0, 0.0);
            for [x, y, w, h] in &held.boxes {
                gl.Scissor(*x, *y, *w, *h);
                gl.Clear(ffi::COLOR_BUFFER_BIT | ffi::DEPTH_BUFFER_BIT);
            }
            gl.Enable(ffi::DEPTH_TEST);
            gl.DepthFunc(ffi::LEQUAL);
            gl.BindBuffer(ffi::ARRAY_BUFFER, self.buffer);
            gl.BufferData(
                ffi::ARRAY_BUFFER,
                isize::try_from(std::mem::size_of_val(depths)).unwrap_or_default(),
                depths.as_ptr().cast(),
                ffi::STREAM_DRAW,
            );
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
            Some(held)
        }
    }

    const fn target(&self) -> u32 {
        if self.drawn == 0 {
            self.single
        } else {
            self.drawn
        }
    }

    /// What is drawn next is the member whose first corner is the scene's
    /// `first`: its solid pixels, or its see-through ones.
    ///
    /// # Safety
    /// As [`Self::begin`], which was called.
    unsafe fn member(&self, gl: &ffi::Gles2, first: usize, solid: bool) {
        // SAFETY: the caller's contract; the buffer holds a float for every
        // corner of every member, and what is drawn next is this one's.
        unsafe {
            gl.DepthMask(if solid { ffi::TRUE } else { ffi::FALSE });
            gl.VertexAttrib1f(CUT, if solid { -1.0 } else { 1.0 });
            gl.BindBuffer(ffi::ARRAY_BUFFER, self.buffer);
            gl.EnableVertexAttribArray(NEAR);
            gl.VertexAttribPointer(
                NEAR,
                1,
                ffi::FLOAT,
                ffi::FALSE,
                0,
                (first * std::mem::size_of::<f32>()) as *const _,
            );
            gl.VertexAttribDivisor(NEAR, 0);
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
        }
    }

    /// Put the picture on the frame, and the frame back as it was.
    ///
    /// # Safety
    /// As [`Self::begin`], which was called.
    unsafe fn end(&self, gl: &ffi::Gles2, held: &Held) {
        // SAFETY: the caller's contract.
        unsafe {
            gl.DisableVertexAttribArray(NEAR);
            gl.VertexAttrib1f(NEAR, 0.0);
            gl.VertexAttrib1f(CUT, 0.0);
            gl.Disable(ffi::DEPTH_TEST);
            gl.DepthMask(ffi::TRUE);
            if self.drawn != 0 {
                gl.BindFramebuffer(ffi::READ_FRAMEBUFFER, self.drawn);
                gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, self.single);
                for [x, y, w, h] in &held.boxes {
                    gl.Scissor(*x, *y, *w, *h);
                    let (right, top) = (x + w, y + h);
                    gl.BlitFramebuffer(
                        *x,
                        *y,
                        right,
                        top,
                        *x,
                        *y,
                        right,
                        top,
                        ffi::COLOR_BUFFER_BIT,
                        ffi::NEAREST,
                    );
                }
            }
            gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, held.framebuffer[0].unsigned_abs());
            gl.BindFramebuffer(ffi::READ_FRAMEBUFFER, held.framebuffer[1].unsigned_abs());
            gl.UseProgram(self.program);
            crate::warp::bind_texture(gl, 0, self.texture);
            gl.Uniform1i(
                gl.GetUniformLocation(self.program, c"tex".as_ptr().cast()),
                0,
            );
            #[expect(clippy::cast_precision_loss, reason = "a monitor's pixels")]
            let texel = (1.0 / self.size.0 as f32, 1.0 / self.size.1 as f32);
            gl.Uniform2f(
                gl.GetUniformLocation(self.program, c"texel".as_ptr().cast()),
                texel.0,
                texel.1,
            );
            gl.Enable(ffi::BLEND);
            gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA);
            #[expect(clippy::cast_sign_loss, reason = "a located attribute")]
            let position = gl
                .GetAttribLocation(self.program, c"position".as_ptr().cast())
                .max(0) as u32;
            gl.BindBuffer(ffi::ARRAY_BUFFER, self.corners);
            gl.EnableVertexAttribArray(position);
            gl.VertexAttribPointer(position, 2, ffi::FLOAT, ffi::FALSE, 0, std::ptr::null());
            gl.VertexAttribDivisor(position, 0);
            for [x, y, w, h] in &held.boxes {
                gl.Scissor(*x, *y, *w, *h);
                gl.DrawArrays(ffi::TRIANGLES, 0, 3);
            }
            gl.DisableVertexAttribArray(position);
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.UseProgram(0);
            restore(gl, held);
        }
    }
}

/// # Safety
/// A GL context is current, `held` taken in it.
unsafe fn restore(gl: &ffi::Gles2, held: &Held) {
    // SAFETY: the caller's contract.
    unsafe {
        gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, held.framebuffer[0].unsigned_abs());
        gl.BindFramebuffer(ffi::READ_FRAMEBUFFER, held.framebuffer[1].unsigned_abs());
        let [x, y, w, h] = held.scissor;
        gl.Scissor(x, y, w, h);
        if held.scissored {
            gl.Enable(ffi::SCISSOR_TEST);
        } else {
            gl.Disable(ffi::SCISSOR_TEST);
        }
    }
}

#[cfg(test)]
mod tests {
    use smithay::{
        backend::renderer::{element::Id, utils::CommitCounter},
        utils::{Physical, Rectangle},
    };

    use super::{Kept, STEP, Scenes, Seen, Share, changed, depths, meet};
    use crate::warp::Mesh;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Physical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn a_run_is_a_scene_only_where_something_can_cross() {
        let share = |owner, deep| Share {
            owner,
            lift: 0.0,
            deep,
        };
        let (left, over, right) = (
            rect(0, 0, 100, 100),
            rect(50, 0, 100, 100),
            rect(200, 0, 100, 100),
        );
        assert!(!meet(&[(share(1, false), left), (share(2, false), right)]));
        assert!(meet(&[(share(1, false), left), (share(2, false), over)]));
        // A window and its own glass are on one plane.
        assert!(!meet(&[(share(1, false), left), (share(1, false), left)]));
        assert!(meet(&[(share(1, true), left)]));
    }

    #[test]
    fn on_one_plane_the_order_drawn_is_kept_and_nearer_is_less() {
        let quad = Mesh::quad(rect(0, 0, 100, 100).to_f64());
        let count = quad.vertices().len();
        let got = depths([(&quad, 0.0), (&quad, 0.0), (&quad, 500.0)].into_iter());
        assert_eq!(got.len(), 3 * count);
        assert!(got[0] < got[count], "the first is drawn over the second");
        assert!(got[2 * count] < got[0], "and the lifted one over both");
        assert!(got.iter().all(|depth| (-1.0..=1.0).contains(depth)));
        const { assert!(STEP * 100.0 < 5.0, "a hundred of them are nowhere far") };
    }

    /// **A monitor whose frame has no scene keeps none**, so the buffers go at
    /// the next pass, and another monitor's are its own.
    #[test]
    fn a_monitor_without_a_scene_keeps_none() {
        let mut scenes = Scenes::default();
        for monitor in ["DP-1", "DP-2"] {
            let kept = Kept {
                id: Id::new(),
                bag: smithay::backend::renderer::utils::DamageBag::default(),
                members: Vec::new(),
                bounds: rect(0, 0, 10, 10),
                pass: 0,
            };
            scenes.kept.insert((monitor.to_owned(), 0), kept);
        }
        assert!(scenes.gather(Vec::new(), "DP-1", 4).is_empty());
        let left: Vec<_> = scenes.kept.keys().map(|(of, _)| of.as_str()).collect();
        assert_eq!(left, ["DP-2"]);
    }

    #[test]
    fn only_what_changed_is_drawn_again() {
        let seen = |id: &Id, bounds| Seen {
            id: id.clone(),
            commit: CommitCounter::default(),
            bounds,
            alpha: 1.0,
            lift: 0.0,
        };
        let (a, b) = (Id::new(), Id::new());
        let (at, to) = (rect(0, 0, 10, 10), rect(5, 0, 10, 10));
        let was = [seen(&a, at), seen(&b, at)];
        assert!(changed(&was, &was).is_empty());
        assert_eq!(changed(&was, &[seen(&a, at), seen(&b, to)]), [at, to]);
        assert_eq!(changed(&was, &[seen(&a, at)]), [at]);
        let turned = [seen(&b, at), seen(&a, at)];
        assert_eq!(changed(&was, &turned).len(), 2, "the order is a change");
    }
}
