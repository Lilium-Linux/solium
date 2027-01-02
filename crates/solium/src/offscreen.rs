//! Rendering a window to a texture, so it can be deformed as one thing.
//!
//! A warp needs a single texture. Take the client's surface directly and two
//! things go wrong: the frame the compositor drew stays a flat rectangle
//! beside a tilted window, and a window with subsurfaces or a popup comes
//! apart along its own seams, each piece deformed about its own centre.
//!
//! So the window is drawn once, flat, at its real size, into a texture of its
//! own — frame included — and that texture is what gets bent. It costs a pass
//! and a texture per deformed window, which is why only deformed windows pay
//! it.
//!
//! The pass is per frame and the texture is not. A window's size does not
//! change because it is being warped — `present.rs`'s first rule — so the
//! texture is a target from the renderer's pool (`pool.rs`), made once with
//! its framebuffer object, kept on the pane (`keyed::Captures`) and drawn into
//! again on every frame of the animation:
//! `keyed::tests::a_genie_costs_one_texture_and_not_one_a_frame`.
//!
//! **Built first, drawn after.** `render::prepare` builds every capture's
//! element list first ([`pane_job`], [`over_job`]), which can run Qt, and
//! then [`draw`] binds a 1x1 carrier once and draws each capture into its own
//! target, a frame each, which must not run Qt.
//! `render::tests::a_pane_neither_warped_nor_styled_wants_no_capture`.

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, Color32F, Frame as _, ImportAll, Offscreen, Renderer,
            damage::OutputDamageTracker,
            element::{AsRenderElements, Id, surface::WaylandSurfaceRenderElement},
            gles::{GlesRenderer, GlesTexture},
            utils::CommitCounter,
        },
    },
    desktop::Window,
    utils::{Buffer as BufferCoords, Logical, Physical, Point, Rectangle, Scale, Size, Transform},
};

use crate::{pane::PaneId, state::Solium};

/// The pixel size a window's capture needs, at `scale`.
///
/// **Read from the window's own geometry and from nothing the warp is doing**,
/// which is the whole reason a cache keyed on it ever hits. `present.rs`'s
/// first rule is that a transform never changes real geometry: the matrix, the
/// deform and the animated `Frame::rect` are applied to this texture
/// afterwards, by `warp::mesh_part`, and not one of them is read here. So a
/// window bending through a genie is captured at the same size on every frame
/// of it.
///
/// The sizes that do change it are all one-offs — the client actually resizing,
/// its frame's insets changing, the window crossing onto a monitor at another
/// scale — and each costs exactly the one allocation it used to cost every
/// frame.
fn pixels(outer: Size<i32, Logical>, scale: f64) -> Size<i32, Physical> {
    (
        ((f64::from(outer.w) * scale).ceil() as i32).max(1),
        ((f64::from(outer.h) * scale).ceil() as i32).max(1),
    )
        .into()
}

/// A warped pane's capture at `scale` (#312): its target's size, the pane's
/// `outer` grown by its layers' `bleed` (`render::bled`), and where the
/// pane's corner is in it, the bleed's top-left in physical pixels, which
/// its elements are drawn from (`render::pane_drawing_at`). With no bleed,
/// [`pixels`]' size and the origin, as a warp's capture always was.
/// `render::tests::a_warped_panes_part_reaches_past_it_by_its_bleed`,
/// `render::tests::a_pane_that_bleeds_nothing_is_captured_as_it_always_was`.
pub(crate) fn pane_capture(
    outer: Size<i32, Logical>,
    bleed: crate::style::Bleed,
    scale: f64,
) -> (Size<i32, Physical>, Point<i32, Physical>) {
    let grown = crate::render::bled(Rectangle::from_size(outer), bleed);
    let corner = (Point::<i32, Logical>::from((0, 0)) - grown.loc).to_physical_precise_round(scale);
    (pixels(grown.size, scale), corner)
}

/// The pixel size a client's self capture holds, at `scale`: rounded, as a
/// surface measures itself, and at least one pixel.
///
/// A capture sized with `ceil` is, at a fractional scale, one pixel wider than
/// the surfaces drawn into it -- 1149 logical at 1.25 is 1437 against 1436 --
/// and that last column is one no surface ever claims and no surface ever
/// draws into: `WaylandSurfaceRenderElement::opaque_regions` and
/// `render::elements` both round. Rounding here makes all of them
/// `round(logical * scale)`, the same function of the same numbers.
/// `.max(1)` for [`pixels`]' reason: a driver refuses a zero-sized
/// allocation, and `round` reaches zero half a pixel sooner than `ceil` does.
/// `tests::the_client_capture_is_measured_the_way_a_surface_measures_itself`.
pub(crate) fn client_pixels(outer: Size<i32, Logical>, scale: f64) -> Size<i32, Physical> {
    let rounded: Size<i32, Physical> = outer.to_physical_precise_round(scale);
    (rounded.w.max(1), rounded.h.max(1)).into()
}

/// What a slot's self input is a capture of.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PartSource<'a> {
    /// The client's own surface tree, no popups, no frame.
    Client(&'a Window),
    /// A window's popups, at the rectangle they cover.
    Popups(&'a Window),
    /// One of a pane style's layers, at its canvas: the pane grown by its
    /// bleed.
    Layer(PaneId, usize),
    /// A pane's titlebar: the band of the layer that draws it
    /// (`render::titlebar_layer`), with what that layer draws round it.
    /// `state::tests::real_client::a_titlebars_own_pixels_are_its_band_of_its_layer`.
    Titlebar(PaneId),
    /// The whole pane, frame and client, no popups.
    Pane(&'a Window),
    /// A scripted surface's instance on one monitor.
    Surface(crate::scripted::SurfaceId, &'a smithay::output::Output),
    /// One item of a scripted surface's instance (#199): its rectangle out of
    /// the scene that draws it.
    Region(crate::scripted::SurfaceId, &'a smithay::output::Output, u32),
    /// A client's layer surface.
    LayerShell(&'a smithay::desktop::LayerSurface),
    /// What a drag and drop carries: its icon, or the scene in its place.
    Drag,
}

/// Where a job's target is held: a pane's capture of a kind, a slot's
/// self input in the effect store (Ruling 16), or a monitor's xray cut,
/// by the output's name (Ruling F29).
/// `tests::a_slots_capture_is_held_in_the_store`,
/// `tests::an_xrays_capture_is_held_in_xrays`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HeldIn {
    Pane(PaneId, crate::keyed::Kind),
    Slot(crate::effect::plan::Owner, crate::effect::rules::Slot),
    Xray(String, crate::effect::xray::Cut),
    /// A scene posed in three dimensions, by its monitor's name
    /// ([`scene_job`]).
    Scene(crate::scripted::SurfaceId, String),
    /// A leaning drag, by its monitor's name (`crate::drag::draw`).
    Drag(String),
    /// A menu or a layer surface that stands bent (`crate::bend::draw`).
    Part(crate::bend::Key),
    /// What a thumbnail shows ([`thumbnail_job`]).
    Thumbnail(crate::thumbnail::Subject),
}

/// One part, padded by `pad` physical pixels on every side, for a slot's
/// self input: drawn from the elements its part is drawn from, moved so the
/// part's corner is at `(pad, pad)`, and keyed on them, so it is drawn again
/// only when the part commits (Ruling 16). `None` when the part has nothing
/// to draw, as a client with no buffer yet. A whole pane's holds its inner
/// parts' results ready in `slots` (Ruling 17).
/// `state::tests::real_client::the_self_capture_is_padded_by_the_effects_reach`,
/// `state::tests::real_client::a_self_rule_captures_the_client_once_until_it_commits`,
/// `render::tests::a_whole_panes_capture_walks_its_inner_slots_and_not_its_own`.
#[expect(
    clippy::too_many_arguments,
    reason = "one part's capture: whose, which slot, of what, at what scale and pad, with what the walk holds"
)]
pub(crate) fn part_job(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    owner: crate::effect::plan::Owner,
    slot: crate::effect::rules::Slot,
    source: PartSource<'_>,
    scale: f64,
    pad: i32,
    slots: &crate::effect::plan::Slots,
) -> Option<Job> {
    let size = part_size(state, &source, scale, pad)?;
    let corner: Point<i32, Physical> = (pad, pad).into();
    let elements: Vec<crate::render::Element> = match source {
        PartSource::Client(_) | PartSource::Popups(_) | PartSource::LayerShell(_) => {
            part_elements(renderer, &source, pad, scale)
                .into_iter()
                .map(crate::render::Element::Window2)
                .collect()
        }
        PartSource::Layer(pane, index) => {
            vec![crate::render::one_layer(
                state, renderer, pane, index, corner, scale,
            )?]
        }
        PartSource::Titlebar(pane) => {
            // The layer placed so its band's corner is at the pad: what it
            // draws past the band within the pad is what is really there.
            let (index, at) = crate::render::titlebar_capture(state, pane, corner, scale)?;
            vec![crate::render::one_layer(
                state, renderer, pane, index, at, scale,
            )?]
        }
        PartSource::Pane(window) => {
            crate::render::flat_window_elements_at(state, renderer, window, scale, corner, slots)
        }
        PartSource::Surface(id, output) => {
            vec![crate::render::scripted_instance(
                state, renderer, id, output, corner, scale,
            )?]
        }
        PartSource::Drag => {
            let placed = state.drag_placed()?;
            let at = f64::from(pad) / scale;
            let rect = Rectangle::new((at, at).into(), crate::drag::draw::own_size(&placed));
            crate::drag::draw::body(state, renderer, rect, scale, 1.0)
        }
        // The item's rectangle out of its scene, with what the scene draws
        // round it within the pad.
        PartSource::Region(id, output, item) => {
            vec![crate::render::scripted_region(
                state, renderer, id, output, item, corner, scale,
            )?]
        }
    };
    if elements.is_empty() {
        // Debug and not warn: a client with nothing mapped yet is ordinary.
        tracing::debug!(?source, "a part with a self effect had nothing to capture");
        return None;
    }
    let inputs = crate::keyed::Inputs::of(crate::keyed::Kind::Pane, size, scale, &elements);
    Some(Job {
        into: HeldIn::Slot(owner, slot),
        size,
        scale,
        elements,
        inputs,
    })
}

/// A scene a group poses in three dimensions, on `output`: its instance drawn
/// flat at its own area, at `scale`, its corner at the target's, which its
/// warp then bends (`render::Gpu::warps`). Held in
/// [`crate::keyed::Scenes`] and drawn again only when Qt draws the scene a
/// new picture, as a window's capture is when its client commits. `None`
/// with no instance there or nothing drawn yet.
/// `tests::a_posed_scenes_capture_is_held_in_scenes`.
pub(crate) fn scene_job(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    id: crate::scripted::SurfaceId,
    output: &smithay::output::Output,
    scale: f64,
) -> Option<Job> {
    let area = crate::render::instance_area(state, id, output)?;
    let size = client_pixels(area.size, scale);
    let mut elements = vec![crate::render::scripted_instance(
        state,
        renderer,
        id,
        output,
        (0, 0).into(),
        scale,
    )?];
    // What its thumbnails show, beneath it here as it is on the desktop.
    if let Some((drawn, alpha)) = crate::render::surface_drawn_at(state, id, output)
        && let Some(corner) = state.on_a_pixel(output, drawn.loc)
    {
        let plain = if alpha > 0.0 { 1.0 / alpha } else { 0.0 };
        crate::render::picture_elements(
            state,
            id,
            output,
            (corner, scale),
            plain,
            crate::render::Pictures::All,
            &mut elements,
        );
    }
    let inputs = crate::keyed::Inputs::of(crate::keyed::Kind::Scene, size, scale, &elements);
    Some(Job {
        into: HeldIn::Scene(id, output.name()),
        size,
        scale,
        elements,
        inputs,
    })
}

/// The padded target's size: the part's own pixels plus `pad` each side.
/// `state::tests::real_client::the_self_capture_is_padded_by_the_effects_reach`.
pub(crate) fn part_size(
    state: &Solium,
    source: &PartSource<'_>,
    scale: f64,
    pad: i32,
) -> Option<Size<i32, Physical>> {
    let own = part_pixels(state, source, scale)?;
    Some((own.w + 2 * pad, own.h + 2 * pad).into())
}

/// The part's own pixels, unpadded: the client's hole in its pane (its
/// tile's share for a client that committed more, #133), the popups'
/// rectangle, a layer's canvas, the pane's outer rectangle as a warp's
/// capture measures it, a scripted surface's area, a layer surface's
/// geometry. `state::tests::real_client::the_self_capture_is_padded_by_the_effects_reach`.
fn part_pixels(state: &Solium, source: &PartSource<'_>, scale: f64) -> Option<Size<i32, Physical>> {
    Some(match source {
        PartSource::Client(window) => {
            client_pixels(crate::render::flat(state, window)?.client.size, scale)
        }
        PartSource::Popups(window) => {
            client_pixels(crate::render::popups_covered(window)?.size, scale)
        }
        PartSource::Pane(window) => pixels(crate::render::flat(state, window)?.outer, scale),
        PartSource::Layer(pane, index) => client_pixels(
            crate::render::layer_canvas(state, *pane, *index)?.size,
            scale,
        ),
        PartSource::Titlebar(pane) => {
            client_pixels(crate::render::titlebar_band(state, *pane)?.0.size, scale)
        }
        PartSource::Surface(id, output) => client_pixels(
            crate::render::instance_area(state, *id, output)?.size,
            scale,
        ),
        PartSource::Region(id, output, item) => state
            .region_at(*id, output, *item)?
            .bounds
            .size
            .to_physical_precise_round(scale),
        PartSource::LayerShell(surface) => client_pixels(
            crate::render::layer_shell_geometry(state, surface)?.size,
            scale,
        ),
        PartSource::Drag => crate::drag::draw::own_pixels(&state.drag_placed()?, scale),
    })
}

/// The padded box a slot's run reads: [`part_size`]'s, the part inside it,
/// its mask's radii, and the reach that padded it. GPU-free, so the runs
/// have it whether or not a capture was drawn this pass.
/// `state::tests::real_client::every_wanted_slot_has_its_part_box_padded_by_its_reach`.
pub(crate) fn part_box(
    state: &Solium,
    source: &PartSource<'_>,
    scale: f64,
    pad: i32,
) -> Option<crate::effect::plan::PartBox> {
    let own = part_pixels(state, source, scale)?;
    Some(crate::effect::plan::PartBox::around(
        own,
        pad,
        crate::render::part_radii(state, source, scale),
    ))
}

/// The surface-backed parts' elements, their part's corner at `(pad, pad)`,
/// generic over the renderer so a key can be built on smithay's
/// `DummyRenderer` in a test: the client's own tree through
/// `render::client_piece`, its window geometry's corner at the pad, so a
/// client that draws its own shadow has it cut off, as the capture before
/// Phase 0's Task 23b did, and not rounded (`Clipped`: the mask rounds the
/// result, Ruling 16); the popups through `render::popup_elements`, the
/// corner of the rectangle they cover at the pad; a layer surface through its
/// own `render_elements`. Empty for the others.
/// `state::tests::real_client::a_self_rule_captures_the_client_once_until_it_commits`,
/// `state::tests::real_client::a_subsurface_commit_recaptures_its_client`.
pub(crate) fn part_elements<R>(
    renderer: &mut R,
    source: &PartSource<'_>,
    pad: i32,
    scale: f64,
) -> Vec<WaylandSurfaceRenderElement<R>>
where
    R: Renderer + ImportAll,
    R::TextureId: Clone + 'static,
{
    let corner: Point<i32, Physical> = (pad, pad).into();
    let output_scale = Scale::from(scale);
    match source {
        PartSource::Client(window) => {
            // The same `window_surface_origin` every other client piece is
            // placed by (#232), so a self capture cannot drift from them.
            let origin = crate::render::window_surface_origin(corner, window, scale);
            // Unfaded: a slot's result is faded where it is placed.
            crate::render::client_piece(renderer, window, origin, output_scale, 1.0)
        }
        PartSource::Popups(window) => {
            let Some(covered) = crate::render::popups_covered(window) else {
                return Vec::new();
            };
            let origin = corner - covered.loc.to_physical_precise_round(scale);
            crate::render::popup_elements(renderer, window, origin, output_scale, 1.0).0
        }
        PartSource::LayerShell(surface) => {
            AsRenderElements::render_elements(*surface, renderer, corner, output_scale, 1.0)
        }
        PartSource::Layer(..)
        | PartSource::Titlebar(_)
        | PartSource::Pane(_)
        | PartSource::Surface(..)
        | PartSource::Region(..)
        | PartSource::Drag => Vec::new(),
    }
}

/// One capture to draw: what, into which capture, how big.
///
/// Built by [`pane_job`], [`over_job`] or [`part_job`] while `render::prepare`
/// walks the panes and the slots, which can run Qt, and drawn by [`draw`] once
/// every job is built, which must not. `dev/fence-check.sh` draws two warps in
/// one pass, and `dev/present-check.sh` every warp it measures, a menu's among
/// them.
pub(crate) struct Job {
    /// Where the capture's target is held: on a pane, or in a slot's state in
    /// the effect store (Ruling 16).
    pub(crate) into: HeldIn,
    pub(crate) size: Size<i32, Physical>,
    pub(crate) scale: f64,
    pub(crate) elements: Vec<crate::render::Element>,
    /// What the capture is drawn from, built from `elements`: a capture that
    /// was last drawn from exactly this is kept ([`kept`]).
    pub(crate) inputs: crate::keyed::Inputs,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job")
            .field("into", &self.into)
            .field("size", &self.size)
            .field("scale", &self.scale)
            .field("elements", &self.elements.len())
            .finish()
    }
}

/// `window` flat at its pane's size, frame and all: a warp's capture.
///
/// The job's size is what a caller maps texture coordinates back onto the
/// window's own rectangle with. It is [`crate::render::flat`]'s -- the pane's
/// outer rectangle, which for a tiled client that committed more than its
/// tile is the tile (#133) -- grown by what its style's layers paint past it
/// ([`pane_capture`]), the pane's corner that far in: the part of the pane's
/// unit square the warp's mesh is built over (`render::warp_part`, #312).
///
/// The target it is drawn into belongs to `pane` and outlives the frame; see
/// [`crate::keyed::Captures`]. The pane is passed in rather than looked up
/// with `Panes::id_of`, because the one caller is iterating panes and already
/// holds it — and because a capture with nowhere to keep its target would be
/// back to allocating one a frame, which is a case worth not having rather
/// than one worth handling.
///
/// With every slot `slots` holds ready, so a blurred window is captured
/// blurred (Ruling 17, `render::tests::a_warped_panes_capture_walks_its_client_slot`),
/// and its client at `client_opacity` inside it (#296), which the capture's
/// key then holds, so a client fading under a warp is captured again.
pub(crate) fn pane_job(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    pane: PaneId,
    window: &Window,
    scale: f64,
    slots: &crate::effect::plan::Slots,
    client_opacity: f32,
) -> Option<Job> {
    let outer = crate::render::flat(state, window)?.outer;
    let (size, corner) = pane_capture(outer, crate::render::capture_bleed(state, pane), scale);

    // Built at its bleed from the origin rather than at the window's
    // position: the texture is the window's own space, and where it ends up
    // on screen is the warp's business. The scene still dissolving off a
    // window that has just arrived first, in front of it as the walk draws
    // it, so the two bend as one (#302); both at the client's opacity in the
    // pane (#296).
    let mut elements = crate::render::scene_in_capture(
        state,
        renderer,
        pane,
        (outer, corner),
        scale,
        client_opacity,
    );
    let client = crate::render::flat_window_elements(
        state,
        renderer,
        window,
        scale,
        corner,
        slots,
        client_opacity,
    );
    if client.is_empty() {
        tracing::warn!("a warped window had nothing to draw offscreen");
        return None;
    }
    elements.extend(client);
    let kind = crate::keyed::Kind::Pane;
    let inputs = crate::keyed::Inputs::of(kind, size, scale, &elements);
    Some(Job {
        into: HeldIn::Pane(pane, kind),
        size,
        scale,
        elements,
        inputs,
    })
}

/// A window still loading, flat at its pane's size and grown by its layers'
/// bleed ([`pane_capture`]): its warp's capture (#302), as [`pane_job`] is
/// an arrived window's. Its standing-in scene in
/// the client's place and the style's layers when `loading.decorated` draws
/// them (`render::standing_elements`), kept on the pane like any capture and
/// drawn again when they change: the scene's element moves its commit each
/// time Qt draws it a new picture, so its own animation restales the
/// capture through [`crate::keyed::Inputs`] as a client's commit does.
pub(crate) fn standing_job(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    pane: PaneId,
    scale: f64,
    slots: &crate::effect::plan::Slots,
    client_opacity: f32,
) -> Option<Job> {
    let outer = state.pane_outer_of(pane)?.size;
    let (size, corner) = pane_capture(outer, crate::render::capture_bleed(state, pane), scale);
    let elements = crate::render::standing_elements(
        state,
        renderer,
        pane,
        corner,
        scale,
        slots,
        client_opacity,
    );
    if elements.is_empty() {
        return None;
    }
    let kind = crate::keyed::Kind::Pane;
    let inputs = crate::keyed::Inputs::of(kind, size, scale, &elements);
    Some(Job {
        into: HeldIn::Pane(pane, kind),
        size,
        scale,
        elements,
        inputs,
    })
}

/// The job for a window whose client went while an effect plays it out and
/// that was never captured alive: one that closed itself, drawn from its last
/// picture (`render::remains_in_capture`) into the pane's own capture, where
/// it stays for the rest of the effect.
/// `state::tests::real_client::reflow_on_close::transitions::a_window_that_closes_itself_plays_its_closing`.
pub(crate) fn remains_job(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    pane: PaneId,
    scale: f64,
    slots: &crate::effect::plan::Slots,
    client_opacity: f32,
) -> Option<Job> {
    let outer = state.pane_outer_of(pane)?.size;
    let (size, corner) = pane_capture(outer, crate::render::capture_bleed(state, pane), scale);
    let elements = crate::render::remains_in_capture(
        state,
        renderer,
        pane,
        corner,
        scale,
        slots,
        client_opacity,
    );
    if elements.is_empty() {
        return None;
    }
    let kind = crate::keyed::Kind::Pane;
    let inputs = crate::keyed::Inputs::of(kind, size, scale, &elements);
    Some(Job {
        into: HeldIn::Pane(pane, kind),
        size,
        scale,
        elements,
        inputs,
    })
}

/// The job for a pane's picture from before its size changed: the window as
/// it `was`, and over it, when the change caught another part of the way,
/// what of the picture before that one was still shown, so what is on screen
/// is what the next crossfade starts from and not the window without it.
/// `state::tests::real_client::reflow_on_close::transitions::a_size_change_crossfades_and_waits_for_no_commit`.
pub(crate) fn old_job(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    pane: PaneId,
    window: &Window,
    was: Size<i32, Logical>,
    scale: f64,
) -> Option<Job> {
    let bleed = crate::render::capture_bleed(state, pane);
    let (size, corner) = pane_capture(was, bleed, scale);
    let mut elements: Vec<crate::render::Element> = state
        .panes
        .get(pane)
        .and_then(|held| held.captures().before())
        .map(|(target, id, share, earlier)| {
            let (at, drawn) = laid_over(earlier, was, bleed);
            let texture = target.size();
            crate::render::Element::Screen(
                smithay::backend::renderer::element::texture::TextureRenderElement::from_static_texture(
                    id.clone(),
                    renderer.context_id(),
                    (
                        f64::from(corner.x) + at.x * scale,
                        f64::from(corner.y) + at.y * scale,
                    ),
                    target.texture().clone(),
                    1,
                    Transform::Normal,
                    Some(share),
                    Some(Rectangle::from_size(
                        (f64::from(texture.w), f64::from(texture.h)).into(),
                    )),
                    Some(drawn),
                    None,
                    smithay::backend::renderer::element::Kind::Unspecified,
                ),
            )
        })
        .into_iter()
        .collect();
    let window = crate::render::window_as_it_was(state, renderer, window, scale, corner, was);
    if window.is_empty() {
        return None;
    }
    elements.extend(window);
    let kind = crate::keyed::Kind::Old;
    let inputs = crate::keyed::Inputs::of(kind, size, scale, &elements);
    Some(Job {
        into: HeldIn::Pane(pane, kind),
        size,
        scale,
        elements,
        inputs,
    })
}

/// Where a picture of a window of size `earlier`, its `bleed` around it, goes
/// from the corner of one of size `was`, logical pixels: window over window.
/// `tests::an_earlier_picture_is_laid_window_over_window`.
fn laid_over(
    earlier: Size<i32, Logical>,
    was: Size<i32, Logical>,
    bleed: crate::style::Bleed,
) -> (Point<f64, Logical>, Size<i32, Logical>) {
    let grown = crate::render::bled(Rectangle::from_size(earlier), bleed);
    let across = f64::from(was.w) / f64::from(earlier.w.max(1));
    let down = f64::from(was.h) / f64::from(earlier.h.max(1));
    (
        (
            f64::from(grown.loc.x) * across,
            f64::from(grown.loc.y) * down,
        )
            .into(),
        Size::<f64, Logical>::from((
            f64::from(grown.size.w) * across,
            f64::from(grown.size.h) * down,
        ))
        .to_i32_round(),
    )
}

/// A warped pane's popups, captured at the rectangle they cover, and their
/// part of the pane's unit square. `None` when it has none open.
///
/// The rectangle may reach past the window, so a menu is captured whole and
/// not cut at the window's edge (`state::tests::a_popup_past_the_window_is_captured_whole`);
/// it is keyed on the popups' own surfaces, so a menu that commits during a
/// flight is captured again
/// (`state::tests::a_commit_on_a_popup_makes_the_popups_capture_stale`).
/// `render::panes` draws it as a second warp in front of the pane's, through
/// the same matrix and deform, meshed over that part
/// (`render::tests::a_warped_panes_popups_are_in_front_of_it`,
/// `render::tests::the_popups_part_is_their_rectangle_over_the_pane`).
pub(crate) fn over_job(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    pane: PaneId,
    window: &Window,
    scale: f64,
) -> Option<(Job, crate::warp::UnitRect)> {
    let flat = crate::render::flat(state, window)?;
    let corner = Point::<i32, Logical>::from((flat.insets.left, flat.insets.top));
    let (_, covered) =
        crate::render::popup_elements(renderer, window, (0, 0).into(), Scale::from(scale), 1.0);
    let covered = covered?;
    // Drawn so the covered rectangle's corner is the texture's: a menu drawn
    // anywhere else is cut at the texture's edge, which
    // `dev/present-check.sh`'s `menu` case measures.
    let origin =
        (Point::<i32, Logical>::from((0, 0)) - covered.loc).to_physical_precise_round(scale);
    let (popups, _) =
        crate::render::popup_elements(renderer, window, origin, Scale::from(scale), 1.0);
    let elements: Vec<crate::render::Element> = popups
        .into_iter()
        .map(crate::render::Element::Window2)
        .collect();
    let (kind, size) = (crate::keyed::Kind::Over, pixels(covered.size, scale));
    let inputs = crate::keyed::Inputs::of(kind, size, scale, &elements);
    let part = crate::render::over_part(flat.outer, corner, covered);
    Some((
        Job {
            into: HeldIn::Pane(pane, kind),
            size,
            scale,
            elements,
            inputs,
        },
        part,
    ))
}

/// One monitor's xray cut: `source`'s entries drawn at their places, the
/// monitor's corner at (0, 0), at its scale times `xray.scale`, keyed on
/// what it is drawn from so it is redrawn only when that differs (\[fx0\]
/// Ruling 9). Each entry is drawn by `render::stacked_elements`, as
/// `render::elements` draws it; an xray holds no pane (Ruling F29), the
/// one entry a pass's `Prepared` is read for, so none is handed in.
/// `state::tests::real_client::the_xray_capture_is_stale_only_when_its_cut_changes`;
/// `render`'s `xray` phase draws each wanted cut through it.
pub(crate) fn xray_job(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    output: &smithay::output::Output,
    cut: crate::effect::xray::Cut,
    source: &dyn crate::effect::xray::XraySource,
) -> Option<Job> {
    let screen = state.space.output_geometry(output)?;
    let raster = xray_raster(state, output);
    let scale = raster.place;
    let size = xray_size(state, output);
    let now = state.clock.now();
    let none = crate::render::Prepared::default();
    let mut elements: Vec<crate::render::Element> = Vec::new();
    // Beneath an item of a scene are the pictures that scene paints under it,
    // over all that is beneath the scene.
    if let crate::effect::xray::Cut::Beneath(key) = cut
        && let Some(crate::effect::plan::Owner::Region(id, _, item)) =
            state.xrays.owner_beneath(key)
    {
        let (from, under) = (
            (screen.loc.to_f64(), scale),
            crate::render::Pictures::Under(*item),
        );
        crate::render::picture_elements(state, *id, output, from, 1.0, under, &mut elements);
    }
    for each in source.entries(state, output, cut) {
        let scene = match &each {
            crate::render::Stacked::Surface(id, ..) => Some(*id),
            _ => None,
        };
        crate::render::stacked_elements(
            state,
            renderer,
            &none,
            Some(output),
            each,
            screen,
            now,
            raster,
            &mut elements,
        );
        if let Some(id) = scene {
            let from = (screen.loc.to_f64(), scale);
            let windows = crate::render::Pictures::Windows;
            crate::render::picture_elements(state, id, output, from, 1.0, windows, &mut elements);
        }
    }
    let inputs = crate::keyed::Inputs::of(crate::keyed::Kind::Xray, size, scale, &elements);
    Some(Job {
        into: HeldIn::Xray(output.name(), cut),
        size,
        scale,
        elements,
        inputs,
    })
}

/// What a thumbnail shows, at its own size (`crate::thumbnail`): a window flat
/// with its frame and no popups, as it is captured for a warp; a monitor as it
/// is drawn, less the scenes that picture one and the windows kept private; or
/// a workspace, its windows where their layout has them over its monitors'
/// background, in view or not. At its monitor's own scale, so every scene and
/// frame in it is the picture already drawn. `None` with nothing to draw.
pub(crate) fn thumbnail_job(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    prepared: &crate::render::Prepared,
    subject: &crate::thumbnail::Subject,
) -> Option<Job> {
    use crate::thumbnail::Subject;
    let of = state.pictured(subject)?;
    let (elements, size, scale) = match subject {
        Subject::Window(id) => {
            let pane = state.panes.by_script_id(*id)?;
            let (id, window) = (pane.id(), pane.client().cloned());
            let scale = state.scale_of(state.pane_outer_of(id)?);
            let ready = window.filter(|window| state.client_ready(window));
            let elements = match ready {
                // The loading scene still going from a window that has just
                // arrived is over it, as it is where the window is drawn.
                Some(window) => {
                    let mut elements = crate::render::scene_in_capture(
                        state,
                        renderer,
                        id,
                        (of, (0, 0).into()),
                        scale,
                        1.0,
                    );
                    elements.extend(crate::render::flat_window_elements_at(
                        state,
                        renderer,
                        &window,
                        scale,
                        (0, 0).into(),
                        &prepared.slots,
                    ));
                    elements
                }
                None => crate::render::standing_elements(
                    state,
                    renderer,
                    id,
                    (0, 0).into(),
                    scale,
                    &prepared.slots,
                    1.0,
                ),
            };
            (elements, pixels(of, scale), scale)
        }
        Subject::Monitor(name) => {
            let output = state
                .space
                .outputs()
                .find(|output| output.name() == *name)?
                .clone();
            let screen = state.space.output_geometry(&output)?;
            let scale = output.current_scale().fractional_scale();
            let elements =
                desktop_elements(state, renderer, prepared, &output, (screen, scale), true);
            (elements, client_pixels(of, scale), scale)
        }
        Subject::Workspace(id) => {
            let outputs = state.workspace_outputs(id);
            let spans = state.workspace_spans(id)?;
            let scale = outputs
                .iter()
                .map(|output| output.current_scale().fractional_scale())
                .fold(0.0, f64::max);
            let mut elements = Vec::new();
            for pane in state.workspace_panes(id) {
                let (Some(outer), Some(window)) = (
                    state.pane_outer_of(pane),
                    state
                        .panes
                        .get(pane)
                        .and_then(crate::pane::Pane::client)
                        .cloned(),
                ) else {
                    continue;
                };
                elements.extend(crate::render::flat_window_elements_at(
                    state,
                    renderer,
                    &window,
                    scale,
                    (outer.loc - spans.loc).to_physical_precise_round(scale),
                    &prepared.slots,
                ));
            }
            for output in &outputs {
                elements.extend(desktop_elements(
                    state,
                    renderer,
                    prepared,
                    output,
                    (spans, scale),
                    false,
                ));
            }
            (elements, client_pixels(of, scale), scale)
        }
    };
    if elements.is_empty() {
        return None;
    }
    let inputs = crate::keyed::Inputs::of(crate::keyed::Kind::Thumbnail, size, scale, &elements);
    Some(Job {
        into: HeldIn::Thumbnail(subject.clone()),
        size,
        scale,
        elements,
        inputs,
    })
}

/// What `output` draws, for a picture of it, topmost first, `area` of the
/// desktop's corner at the target's; `windows` false for what is below the
/// windows alone.
fn desktop_elements(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    prepared: &crate::render::Prepared,
    output: &smithay::output::Output,
    (area, scale): (Rectangle<i32, Logical>, f64),
    windows: bool,
) -> Vec<crate::render::Element> {
    use crate::render::Stacked;
    use crate::{scripted::Layer, stack::Band};
    let Some(screen) = state.space.output_geometry(output) else {
        return Vec::new();
    };
    let now = state.clock.now();
    let mut elements = Vec::new();
    for mut each in crate::render::on_screen(state, screen, now) {
        let scene = match &mut each {
            Stacked::Surface(id, ..) if state.pictures_a_monitor(*id, output) => continue,
            Stacked::Surface(id, ..) => Some(*id),
            Stacked::Panes(nodes) => {
                nodes.retain(|((pane, ..), _)| !state.private.contains(&pane.get()));
                None
            }
            Stacked::Layer(..) => None,
        };
        let below = matches!(
            crate::render::band_of(state, &each),
            Band::Layer(Layer::Background | Layer::Bottom, _)
        );
        if !windows && !below {
            continue;
        }
        crate::render::stacked_elements(
            state,
            renderer,
            prepared,
            Some(output),
            each,
            area,
            now,
            crate::surface::Raster::at(scale),
            &mut elements,
        );
        if let Some(id) = scene {
            crate::render::picture_elements(
                state,
                id,
                output,
                (area.loc.to_f64(), scale),
                1.0,
                crate::render::Pictures::Windows,
                &mut elements,
            );
        }
    }
    elements
}

/// How an xray cut is drawn: at its monitor's scale times `xray.scale`, a
/// hosted scene in it rasterised at the monitor's own scale, the picture the
/// `scenes` phase rendered for the frame this pass, and only its element
/// placed at the cut's (`surface::Raster`).
/// `state::tests::real_client::the_xray_rasterises_its_scenes_at_the_monitors_scale`
/// pins this answer; its use by `xray_job`, `render::stacked_elements` and
/// `ShellSurface::element` needs a renderer, and `dev/effects-check.sh
/// xray`'s `xray-half` and `xray-half-anim` pin it there (one render a pass,
/// a still cut built once).
pub(crate) fn xray_raster(
    state: &Solium,
    output: &smithay::output::Output,
) -> crate::surface::Raster {
    crate::surface::Raster::xray(
        output.current_scale().fractional_scale(),
        state.effect_settings.xray.scale,
    )
}

/// The xray target's size: the monitor's mode, transformed as its elements
/// are placed, times `effects.xray.scale`.
/// `state::tests::real_client::the_xray_target_is_the_monitor_at_its_scale_times_xray_scale`.
pub(crate) fn xray_size(state: &Solium, output: &smithay::output::Output) -> Size<i32, Physical> {
    let mode = output
        .current_mode()
        .map_or_else(|| (1, 1).into(), |mode| mode.size);
    xray_size_of(
        mode,
        output.current_transform(),
        state.effect_settings.xray.scale,
    )
}

/// A mode's pixels turned by the monitor's transform, as its elements are
/// placed (smithay's `Transform::transform_size` swaps the sides at 90° and
/// 270°, flipped or not), times `scale`, each side at least one pixel.
/// `tests::the_xray_target_follows_the_monitors_transform`.
pub(crate) fn xray_size_of(
    mode: Size<i32, Physical>,
    transform: Transform,
    scale: f64,
) -> Size<i32, Physical> {
    let turned = transform.transform_size(mode);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a texture side, far below i32::MAX"
    )]
    let side = |n: i32| ((f64::from(n) * scale).ceil() as i32).max(1);
    (side(turned.w), side(turned.h)).into()
}

/// Draw every job into its pane's capture: the carrier bound once, a frame per
/// capture, every element list already built so nothing here runs Qt.
///
/// Each job comes with what it becomes once drawn (`then`), handed back beside
/// its texture and the capture's id and commit, the commit moved by this draw;
/// a job that could not be drawn is left out, and its window is drawn the way
/// it would be with no capture at all. `dev/fence-check.sh`
/// checks the pictures, two warps on one carrier, byte for byte with the
/// fence wait on and off.
pub(crate) fn draw<T>(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    jobs: Vec<(Job, T)>,
) -> Vec<(T, GlesTexture, Id, CommitCounter)> {
    // Nothing captured this pass, which is every pass of an unstyled,
    // unwarped desktop: no carrier bound, no framebuffer released, no context
    // made current, as before captures went through the pool. The pool is
    // swept once, at the end of `prepare`, not here: up to three draws a pass
    // (Ruling 17, `render::tests::prepare_compiles_first_and_builds_the_warps_after_the_chains`).
    // `render::tests::a_pane_neither_warped_nor_styled_wants_no_capture`.
    if jobs.is_empty() {
        return Vec::new();
    }
    let mut done = Vec::with_capacity(jobs.len());
    match state.pool.carrier(renderer) {
        None => tracing::warn!("no carrier to draw this pass's captures on"),
        Some(mut carrier) => {
            let wait = crate::dev::fence_wait();
            match renderer.bind(&mut carrier) {
                Err(err) => tracing::warn!(?err, "could not bind the capture carrier"),
                Ok(mut bound) => {
                    // Nothing that touches a QML scene may run in here; every
                    // list was built before it. See `qml::no_frame_in_flight`.
                    let _frame = crate::qml::frame_in_flight();
                    for (mut job, then) in jobs {
                        job.elements = state.colour.described(job.elements);
                        let target = {
                            let (panes, store, xrays, scenes, drag, parts, thumbnails, pool) = (
                                &mut state.panes,
                                &mut state.store,
                                &mut state.xrays,
                                &mut state.scene_captures,
                                &mut state.drag.captures,
                                &mut state.parts,
                                &mut state.thumbnails,
                                &mut state.pool,
                            );
                            // A slot's self input changes size with its part on
                            // every frame of a drag on the part's edge, so it is
                            // drawn into a target with room, in its corner, and
                            // read through that corner (#428). A warp's capture
                            // and a monitor's xray cut are read whole.
                            let room = matches!(job.into, HeldIn::Slot(..));
                            capture_in(
                                (panes, store, xrays, scenes, drag, parts, thumbnails),
                                &job.into,
                            )
                            .and_then(|capture| {
                                let alloc = &mut crate::pool::Gl(renderer);
                                if room {
                                    capture.target_with_room(pool, alloc, job.size)
                                } else {
                                    capture.target_for(pool, alloc, job.size)
                                }
                            })
                        };
                        let Some(target) = target else {
                            tracing::warn!(size = ?job.size, "no target for a capture");
                            continue;
                        };
                        let drawn =
                            match crate::pool::frame_in(renderer, &mut bound, &target, job.size) {
                                Err(err) => {
                                    tracing::warn!(?err, "could not open a capture's frame");
                                    false
                                }
                                Ok(mut frame) => {
                                    let stamp = state.timer.as_mut().map(|timer| {
                                        timer.open_in(&mut frame, crate::gputime::Region::Capture)
                                    });
                                    if let Err(err) = crate::pool::paint(
                                        &mut frame,
                                        job.size,
                                        &job.elements,
                                        job.scale,
                                    ) {
                                        tracing::warn!(?err, "a window did not render offscreen");
                                    }
                                    if let (Some(timer), Some(stamp)) =
                                        (state.timer.as_mut(), stamp)
                                    {
                                        timer.close_in(&mut frame, stamp);
                                    }
                                    // See `settle`: waited on by default, and the
                                    // window full of garbage that sampling an
                                    // unfinished texture can show is why.
                                    settle(frame.finish(), wait, "a capture")
                                }
                            };
                        if drawn {
                            crate::pacing::captured();
                            if let Some(capture) = capture_in(held(state), &job.into) {
                                capture.drawn(target.clone(), job.inputs);
                                done.push((
                                    then,
                                    target.texture().clone(),
                                    capture.id().clone(),
                                    capture.commit(),
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    // The carrier's framebuffer, or a target's, is still bound: on a backend
    // that renders into an EGL surface nothing binds 0 again, and every later
    // frame would land in a texture nobody shows. See `release_framebuffer`.
    crate::warp::release_framebuffer(renderer);
    done
}

/// The capture `job` would draw, when it is already drawn from exactly this:
/// no frame, no GPU work, and the same id and commit as last pass.
/// `keyed::tests::a_capture_never_drawn_is_stale` and
/// `state::tests::real_client::a_capture_whose_surface_tree_has_not_committed_is_not_drawn_again`
/// are the property; `SOLIUM_RECAPTURE=always` turns it off
/// (`dev::tests::recapture_always_is_asked_for_by_name`).
pub(crate) fn kept(state: &mut Solium, job: &Job) -> Option<(GlesTexture, Id, CommitCounter)> {
    if crate::dev::recapture_always() {
        return None;
    }
    let capture = capture_in(held(state), &job.into)?;
    if capture.stale(&job.inputs) {
        return None;
    }
    Some((
        capture.target()?.texture().clone(),
        capture.id().clone(),
        capture.commit(),
    ))
}

/// A pane capturing nothing this pass gives every capture back.
/// `keyed::tests::a_pane_that_stops_warping_gives_the_texture_back`.
pub(crate) fn release(state: &mut Solium, pane: PaneId) {
    let (panes, pool) = (&mut state.panes, &mut state.pool);
    if let Some(held) = panes.get_mut(pane) {
        held.captures_mut().keep(&[], pool);
    }
}

/// The capture a job is held in: a pane's of its kind, a slot's self input
/// in the effect store, made by `Store::slot_mut` before its job was built,
/// or a monitor's xray cut in `Xrays`, made when it is first asked for.
/// `None` for a pane that has gone, a kind a pane does not hold, or a slot
/// no longer in the store.
/// `tests::a_slots_capture_is_held_in_the_store`,
/// `tests::an_xrays_capture_is_held_in_xrays`.
fn capture_in<'s>(
    (panes, store, xrays, scenes, drag, parts, thumbnails): Held<'s>,
    into: &HeldIn,
) -> Option<&'s mut crate::keyed::Capture> {
    match into {
        HeldIn::Pane(pane, kind) => panes
            .get_mut(*pane)
            .and_then(|held| held.captures_mut().get_mut(*kind)),
        HeldIn::Slot(owner, slot) => store.get_mut(owner, *slot).map(|state| &mut state.input),
        HeldIn::Xray(output, cut) => Some(xrays.capture_mut(output, *cut)),
        HeldIn::Scene(id, monitor) => scenes.capture_mut(*id, monitor),
        HeldIn::Drag(monitor) => drag.capture_mut(monitor),
        HeldIn::Part(key) => parts.capture_mut(key),
        HeldIn::Thumbnail(subject) => thumbnails.capture_mut(subject),
    }
}

/// Everything a capture can be held in, borrowed together from the state.
type Held<'s> = (
    &'s mut crate::pane::Panes,
    &'s mut crate::effect::store::Store,
    &'s mut crate::effect::xray::Xrays,
    &'s mut crate::keyed::Scenes,
    &'s mut crate::drag::draw::Captures,
    &'s mut crate::bend::Parts,
    &'s mut crate::thumbnail::Thumbnails,
);

/// [`Held`], from the state.
fn held(state: &mut Solium) -> Held<'_> {
    (
        &mut state.panes,
        &mut state.store,
        &mut state.xrays,
        &mut state.scene_captures,
        &mut state.drag.captures,
        &mut state.parts,
        &mut state.thumbnails,
    )
}

/// Whether a finished offscreen frame may be sampled: the compositor's
/// `SyncPoint`, or a counting stand-in in the tests.
pub(crate) trait Finished {
    /// Wait for the GPU, and say whether that worked.
    fn waited(&self) -> bool;
}

impl Finished for smithay::backend::renderer::sync::SyncPoint {
    fn waited(&self) -> bool {
        match self.wait() {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(?err, "waiting for an offscreen draw failed");
                false
            }
        }
    }
}

/// Whether an offscreen draw that `finish` answered may be sampled.
///
/// **Not waited on, unless `SOLIUM_FENCE_WAIT=on`** (since #392). The fence
/// says when the GPU has finished drawing into the texture. Every reader of
/// a capture today is on the context that wrote it, where GL already orders
/// the read after the write, so the wait bought nothing the GPU does not do
/// anyway, and it held the main thread on the GPU in every pass that drew
/// one. wirecheck's cases 11c and 11d prove the order on the GPU, through
/// smithay and through raw GL.
/// `tests::a_capture_waits_on_the_cpu_only_when_asked`,
/// `tests::a_wait_that_fails_is_a_failed_capture`,
/// `tests::a_frame_that_did_not_finish_is_a_failed_capture_either_way`.
/// Dropping an `EGLFence` is `eglDestroySync`, not a wait.
pub(crate) fn settle<F: Finished, E: std::fmt::Debug>(
    finished: Result<F, E>,
    wait: crate::dev::FenceWait,
    what: &str,
) -> bool {
    match finished {
        Err(err) => {
            tracing::warn!(?err, what, "an offscreen draw did not finish");
            false
        }
        Ok(sync) => match wait {
            crate::dev::FenceWait::Cpu => sync.waited(),
            crate::dev::FenceWait::Skip => true,
        },
    }
}

/// One monitor's worth of picture, drawn into a texture of its own.
///
/// The nested backend's multi-monitor mode. On the hardware each output has its
/// own buffer and its own page flip; here there is one window, so each virtual
/// monitor is rendered into its own texture exactly as it would be into its own
/// buffer, and the window draws those side by side.
///
/// That is not a shortcut around the real thing — it is the real thing with the
/// scanout replaced. Every per-output path runs for each of them: its own
/// elements built at its own origin, its own layer map, its own work area. What
/// it cannot simulate is a second *pipeline*, which is `tty.rs`'s half of the
/// problem.
pub(crate) struct Screens {
    /// One texture per monitor, kept across frames. Allocating these per frame
    /// would be several hundred megabytes a second of texture churn on a
    /// development path, and would make the leak check in `dev/leak.sh` read
    /// like a leak.
    ///
    /// The same reasoning, and for a long time the only place it was written
    /// down: the pane's pooled captures (`keyed::Captures`) are it applied to
    /// the per-window path, where there is one per warped window rather than
    /// one per monitor.
    textures: Vec<Monitor>,
}

/// One virtual monitor's picture, and what was drawn of it last.
struct Monitor {
    size: Size<i32, Physical>,
    texture: GlesTexture,
    /// What it is drawn with, as `render_frame` draws a monitor of its own:
    /// only what changed, and nothing of a window that is hidden.
    tracker: OutputDamageTracker,
    /// Whether `tracker` has drawn into `texture`.
    drawn: bool,
}

impl Monitor {
    fn new(renderer: &mut GlesRenderer, size: Size<i32, Physical>, scale: f64) -> Option<Self> {
        let buffer: Size<i32, BufferCoords> = (size.w.max(1), size.h.max(1)).into();
        Some(Self {
            size,
            texture: renderer.create_buffer(Fourcc::Abgr8888, buffer).ok()?,
            tracker: OutputDamageTracker::new(size, scale, Transform::Normal),
            drawn: false,
        })
    }
}

impl std::fmt::Debug for Screens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Screens")
            .field("count", &self.textures.len())
            .finish()
    }
}

impl Screens {
    pub(crate) fn new() -> Self {
        Self {
            textures: Vec::new(),
        }
    }

    /// Monitor `index`, at `size`, made or made anew if the size is not what
    /// it was.
    fn monitor(
        &mut self,
        renderer: &mut GlesRenderer,
        index: usize,
        size: Size<i32, Physical>,
        scale: f64,
    ) -> Option<&mut Monitor> {
        while self.textures.len() <= index {
            self.textures.push(Monitor::new(renderer, size, scale)?);
        }
        let held = self.textures.get_mut(index)?;
        if held.size != size {
            *held = Monitor::new(renderer, size, scale)?;
        }
        Some(held)
    }

    /// Draw one monitor and hand back its texture.
    pub(crate) fn draw(
        &mut self,
        state: &mut Solium,
        renderer: &mut GlesRenderer,
        prepared: &crate::render::Prepared,
        index: usize,
        screen: Rectangle<i32, Logical>,
        scale: f64,
    ) -> Option<(GlesTexture, Size<i32, Physical>)> {
        let size: Size<i32, Physical> = (
            ((f64::from(screen.size.w) * scale).ceil() as i32).max(1),
            ((f64::from(screen.size.h) * scale).ceil() as i32).max(1),
        )
            .into();

        // Built before the texture is bound, because building can bind
        // framebuffers of its own -- the warp pass -- and a bind underneath a
        // bind redirects the whole picture. Same reason `Prepared` exists.
        let elements = crate::render::elements(
            state,
            renderer,
            prepared,
            crate::render::Picture::screen(screen, scale),
        );

        // Everything again while the session is locked, as the backends do:
        // nothing of the desktop is left where damage would leave it alone.
        let locked = state.lock.is_some();
        let monitor = self.monitor(renderer, index, size, scale)?;
        let age = usize::from(monitor.drawn && !locked);
        let mut texture = monitor.texture.clone();
        let region = crate::gputime::Region::Output(u8::try_from(index).unwrap_or(u8::MAX));
        let stamp = state
            .timer
            .as_mut()
            .map(|timer| timer.open(renderer, region));
        let drawn = match renderer.bind(&mut texture) {
            Err(err) => {
                tracing::warn!(?err, index, "could not bind a monitor's buffer");
                crate::warp::release_framebuffer(renderer);
                return None;
            }
            Ok(mut framebuffer) => {
                let _frame = crate::qml::frame_in_flight();
                // The same background the backends clear to, so an empty
                // monitor looks like an empty monitor rather than a hole.
                match monitor.tracker.render_output(
                    renderer,
                    &mut framebuffer,
                    age,
                    &elements,
                    Color32F::new(0.05, 0.05, 0.06, 1.0),
                ) {
                    Ok(result) => settle(
                        Ok::<_, std::convert::Infallible>(result.sync),
                        crate::dev::fence_wait(),
                        "a monitor",
                    ),
                    Err(err) => {
                        tracing::warn!(?err, index, "could not render a monitor");
                        false
                    }
                }
            }
        };
        monitor.drawn = drawn;
        if let (Some(timer), Some(stamp)) = (state.timer.as_mut(), stamp) {
            timer.close(renderer, stamp);
        }

        crate::warp::release_framebuffer(renderer);
        drawn.then_some((texture, size))
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use smithay::utils::{Logical, Physical, Size};

    use super::{Finished, settle};
    use super::{client_pixels, pixels};

    /// An ordinary window, the same one `qml::paint`'s tests measure and the
    /// one the pool's budget is argued from: 1150 x 850 x 4 = 3.9 MB.
    fn window() -> Size<i32, Logical> {
        (1150, 850).into()
    }

    /// What a texture costs, at four bytes a pixel.
    fn bytes(size: Size<i32, Physical>) -> i64 {
        i64::from(size.w) * i64::from(size.h) * 4
    }

    /// **An earlier picture is laid window over window**: one of 200 by 100
    /// with 10 around it, over a window of 400 by 50, begins two bleeds to
    /// the left of it and half of one above.
    #[test]
    fn an_earlier_picture_is_laid_window_over_window() {
        let bleed = crate::style::Bleed {
            top: 10,
            right: 10,
            bottom: 10,
            left: 10,
        };
        assert_eq!(
            super::laid_over((200, 100).into(), (400, 50).into(), bleed),
            ((-20.0, -5.0).into(), (440, 60).into())
        );
    }

    /// **The scale is not separately part of a target's size, and does not
    /// need to be.**
    ///
    /// `qml::paint`'s `Drawn` carries the pixels *and* the scale because one
    /// buffer size holds two different pictures at two scales — the host is
    /// handed both and lays the scene out from the pair. A target a pane's
    /// capture holds (`keyed::Captures`) is not a picture: `draw` clears and
    /// redraws the whole target whenever it draws it, so a buffer with the
    /// right number of pixels is the right buffer whatever last drew into it.
    /// Whether it is drawn again at all is `keyed::Inputs`' question
    /// (`keyed::tests::a_capture_of_another_kind_at_the_same_size_is_stale`).
    ///
    /// The scale still decides the target, through the size it multiplies,
    /// which is what makes a window crossing to a 2x monitor a miss rather
    /// than a window drawn at half its resolution.
    #[test]
    fn a_window_crossing_to_a_2x_monitor_asks_for_a_different_buffer() {
        let outer = window();
        assert_eq!(pixels(outer, 1.0), Size::from((1150, 850)));
        assert_eq!(pixels(outer, 2.0), Size::from((2300, 1700)));
        // A fractional scale rounds up, so the texture is never short of a row.
        assert_eq!(pixels(outer, 1.5), Size::from((1725, 1275)));

        // The numbers the pool's budget is argued from.
        assert_eq!(bytes(pixels(outer, 1.0)), 3_910_000);
        assert_eq!(bytes(pixels(outer, 2.0)), 15_640_000);

        /// Counts the textures it makes.
        #[derive(Debug)]
        struct Made(u32);
        impl crate::pool::Alloc for Made {
            type Tex = u32;
            fn make(
                &mut self,
                _size: Size<i32, Physical>,
                _format: crate::pool::Format,
            ) -> Option<u32> {
                self.0 += 1;
                Some(self.0)
            }
            fn fbo(&mut self, _texture: &u32) -> Option<u32> {
                Some(self.0)
            }
        }

        let kind = crate::keyed::Kind::Pane;
        let mut captures = crate::keyed::Captures::<u32>::default();
        let (mut pool, mut made) = (crate::pool::Pool::new(0), Made(0));
        for scale in [1.0, 1.0, 2.0, 2.0] {
            let target = captures
                .get_mut(kind)
                .expect("a pane's capture")
                .target_for(&mut pool, &mut made, pixels(outer, scale))
                .expect("a counting allocator cannot fail");
            let inputs = crate::keyed::Inputs::of::<
                smithay::backend::renderer::element::solid::SolidColorRenderElement,
            >(kind, pixels(outer, scale), scale, &[]);
            captures
                .get_mut(kind)
                .expect("a pane's capture")
                .drawn(target, inputs);
        }
        assert_eq!(
            made.0, 2,
            "the two monitors did not each get a buffer of their own"
        );
    }

    /// A window of no size is still given a texture rather than a zero-sized
    /// allocation the driver would refuse.
    #[test]
    fn a_window_with_no_size_still_asks_for_a_pixel() {
        assert_eq!(pixels((0, 0).into(), 1.0), Size::from((1, 1)));
        assert_eq!(pixels((1, 1).into(), 0.1), Size::from((1, 1)));
    }

    /// **The client capture rounds, and the warp still ceils.**
    ///
    /// Not a preference between two roundings: `pass::covers` asks whether the
    /// client's surfaces covered the capture, and a surface's opaque region is
    /// sized with `to_i32_round` (`element/surface.rs:353-356`). A capture one
    /// pixel wider than that has a column no surface claims and no surface
    /// draws into, so `covers` is false, `opaque_of` is `None`, and every
    /// rounded window on a fractional-scale output gives up its opaque region
    /// permanently -- back to claiming none of it, with nothing on screen to
    /// say so.
    ///
    /// 1149 at 1.25 is the case `render::elements` records: 1436.25, which
    /// ceils to 1437 and rounds to 1436. Both are asserted, in one test,
    /// because the bug is the *difference* between them and a test of either
    /// alone would not have caught it.
    ///
    /// What this cannot check is the thing that matters: whether a real
    /// client's real opaque regions then cover a real capture. Nothing here
    /// can build one. It pins that the two functions agree on the number, which
    /// is the half that was wrong.
    #[test]
    fn the_client_capture_is_measured_the_way_a_surface_measures_itself() {
        let width: Size<i32, Logical> = (1149, 850).into();
        assert_eq!(pixels(width, 1.25).w, 1437, "the warp still ceils");
        assert_eq!(
            client_pixels(width, 1.25).w,
            1436,
            "and the client capture rounds, as `render::elements` and \
             `WaylandSurfaceRenderElement::opaque_regions` both do"
        );
        // And a fraction on the OTHER side of a half, because 1149 x 1.25 is
        // 1436.25 and truncating gives 1436 too -- so the case above cannot
        // tell rounding from flooring, and a later "simplification" to
        // `to_i32_floor` would pass it while re-opening the one-pixel
        // disagreement in the other direction.
        let over: Size<i32, Logical> = (1151, 850).into();
        assert_eq!(
            client_pixels(over, 1.25).w,
            1439,
            "1151 x 1.25 is 1438.75, which rounds up -- flooring gives 1438 \
             and puts the capture a pixel inside `dst` again"
        );

        // Where there is nothing to disagree about, they agree.
        for scale in [1.0, 2.0] {
            assert_eq!(pixels(width, scale), client_pixels(width, scale));
        }
    }

    /// **A slot's capture is held in the store**, in the state its slot
    /// was given this pass; a slot not in the store, or a pane that has
    /// gone, holds none.
    #[test]
    fn a_slots_capture_is_held_in_the_store() {
        use crate::effect::plan::{Owner, PaneSlot};
        use crate::effect::rules::{Origin, RuleKey, Slot};
        use crate::effect::store::Store;
        let owner = Owner::Pane(crate::pane::PaneId::from_raw(3), PaneSlot::Client);
        let rule = RuleKey {
            origin: Origin::User,
            index: 0,
            generation: 1,
        };
        let mut thumbnails = crate::thumbnail::Thumbnails::default();
        let (mut panes, mut store, mut xrays, mut scenes) = (
            crate::pane::Panes::default(),
            Store::default(),
            crate::effect::xray::Xrays::default(),
            crate::keyed::Scenes::default(),
        );
        let into = super::HeldIn::Slot(owner.clone(), Slot::Replace);
        assert!(
            super::capture_in(
                (
                    &mut panes,
                    &mut store,
                    &mut xrays,
                    &mut scenes,
                    &mut crate::drag::draw::Captures::default(),
                    &mut crate::bend::Parts::default(),
                    &mut thumbnails,
                ),
                &into
            )
            .is_none()
        );
        let id = store
            .slot_mut(&owner, Slot::Replace, rule)
            .input
            .id()
            .clone();
        assert_eq!(
            super::capture_in(
                (
                    &mut panes,
                    &mut store,
                    &mut xrays,
                    &mut scenes,
                    &mut crate::drag::draw::Captures::default(),
                    &mut crate::bend::Parts::default(),
                    &mut thumbnails,
                ),
                &into
            )
            .map(|capture| capture.id().clone()),
            Some(id)
        );
        let pane = super::HeldIn::Pane(crate::pane::PaneId::from_raw(3), crate::keyed::Kind::Pane);
        assert!(
            super::capture_in(
                (
                    &mut panes,
                    &mut store,
                    &mut xrays,
                    &mut scenes,
                    &mut crate::drag::draw::Captures::default(),
                    &mut crate::bend::Parts::default(),
                    &mut thumbnails,
                ),
                &pane
            )
            .is_none()
        );
    }

    /// **An xray's capture is held in `Xrays`**, by its monitor and cut,
    /// the same one each time it is asked for (that a pane holds none is
    /// `keyed::tests::a_pane_holds_no_xray_capture`).
    #[test]
    fn an_xrays_capture_is_held_in_xrays() {
        use crate::effect::store::Store;
        use crate::effect::xray::{Cut, Xrays};
        let mut thumbnails = crate::thumbnail::Thumbnails::default();
        let (mut panes, mut store, mut xrays, mut scenes) = (
            crate::pane::Panes::default(),
            Store::default(),
            Xrays::default(),
            crate::keyed::Scenes::default(),
        );
        let into = super::HeldIn::Xray("DP-1".to_owned(), Cut::Background);
        let id = super::capture_in(
            (
                &mut panes,
                &mut store,
                &mut xrays,
                &mut scenes,
                &mut crate::drag::draw::Captures::default(),
                &mut crate::bend::Parts::default(),
                &mut thumbnails,
            ),
            &into,
        )
        .map(|capture| capture.id().clone());
        assert!(id.is_some());
        assert_eq!(
            super::capture_in(
                (
                    &mut panes,
                    &mut store,
                    &mut xrays,
                    &mut scenes,
                    &mut crate::drag::draw::Captures::default(),
                    &mut crate::bend::Parts::default(),
                    &mut thumbnails,
                ),
                &into
            )
            .map(|capture| capture.id().clone()),
            id
        );
        assert_eq!(
            id.as_ref(),
            Some(xrays.capture_mut("DP-1", Cut::Background).id())
        );
        assert_ne!(
            super::capture_in(
                (
                    &mut panes,
                    &mut store,
                    &mut xrays,
                    &mut scenes,
                    &mut crate::drag::draw::Captures::default(),
                    &mut crate::bend::Parts::default(),
                    &mut thumbnails,
                ),
                &super::HeldIn::Xray("DP-1".to_owned(), Cut::Bottom)
            )
            .map(|capture| capture.id().clone()),
            id,
            "the other cut is a capture of its own"
        );
    }

    /// **A posed scene's capture is held in `Scenes`**, by its surface and
    /// monitor, the same one each time it is asked for, and apart from the
    /// same scene's on another monitor.
    #[test]
    fn a_posed_scenes_capture_is_held_in_scenes() {
        let mut thumbnails = crate::thumbnail::Thumbnails::default();
        let (mut panes, mut store, mut xrays, mut scenes) = (
            crate::pane::Panes::default(),
            crate::effect::store::Store::default(),
            crate::effect::xray::Xrays::default(),
            crate::keyed::Scenes::default(),
        );
        let wall = crate::scripted::SurfaceId::from_raw(4);
        let mut id_of = |monitor: &str| {
            super::capture_in(
                (
                    &mut panes,
                    &mut store,
                    &mut xrays,
                    &mut scenes,
                    &mut crate::drag::draw::Captures::default(),
                    &mut crate::bend::Parts::default(),
                    &mut thumbnails,
                ),
                &super::HeldIn::Scene(wall, monitor.to_owned()),
            )
            .map(|capture| capture.id().clone())
        };
        let first = id_of("DP-1");
        assert!(first.is_some());
        assert_eq!(id_of("DP-1"), first);
        assert_ne!(id_of("DP-2"), first, "another monitor's is its own");
    }

    /// **A rotated monitor's xray has the rotated shape**: a 2560×1440 mode
    /// turned 90°, or flipped and turned 270°, is a 1440×2560 target, the
    /// space its elements are placed in; at `xray.scale` 0.5 half of that.
    #[test]
    fn the_xray_target_follows_the_monitors_transform() {
        use smithay::utils::Transform;
        let mode = (2560, 1440).into();
        assert_eq!(
            super::xray_size_of(mode, Transform::Normal, 1.0),
            (2560, 1440).into()
        );
        assert_eq!(
            super::xray_size_of(mode, Transform::_90, 1.0),
            (1440, 2560).into()
        );
        assert_eq!(
            super::xray_size_of(mode, Transform::Flipped270, 1.0),
            (1440, 2560).into()
        );
        assert_eq!(
            super::xray_size_of(mode, Transform::_90, 0.5),
            (720, 1280).into()
        );
    }

    /// A fence that counts how often it is waited on, and answers as told.
    #[derive(Debug)]
    struct Counted {
        waits: Rc<Cell<u32>>,
        answer: bool,
    }

    impl Finished for Counted {
        fn waited(&self) -> bool {
            self.waits.set(self.waits.get() + 1);
            self.answer
        }
    }

    /// **A capture waits on the CPU only when asked to.** Skipped, the fence is
    /// dropped unwaited and the capture is still sampleable: GL orders the
    /// reads after the writes on the one context (wirecheck's cases 11c and
    /// 11d, Task 9).
    #[test]
    fn a_capture_waits_on_the_cpu_only_when_asked() {
        use crate::dev::FenceWait;
        let waits = Rc::new(Cell::new(0));
        let fence = || Counted {
            waits: Rc::clone(&waits),
            answer: true,
        };
        assert!(settle::<_, ()>(Ok(fence()), FenceWait::Cpu, "a test"));
        assert_eq!(waits.get(), 1, "the default waits");
        assert!(settle::<_, ()>(Ok(fence()), FenceWait::Skip, "a test"));
        assert_eq!(waits.get(), 1, "switched off, nothing waits");
    }

    /// A wait that fails is a failed capture, as it was before both waits went
    /// through `settle`.
    #[test]
    fn a_wait_that_fails_is_a_failed_capture() {
        let waits = Rc::new(Cell::new(0));
        let failing = Counted {
            waits: Rc::clone(&waits),
            answer: false,
        };
        assert!(!settle::<_, ()>(
            Ok(failing),
            crate::dev::FenceWait::Cpu,
            "a test"
        ));
    }

    /// And a frame that did not finish is a failed capture either way.
    #[test]
    fn a_frame_that_did_not_finish_is_a_failed_capture_either_way() {
        use crate::dev::FenceWait;
        assert!(!settle::<Counted, &str>(
            Err("no"),
            FenceWait::Cpu,
            "a test"
        ));
        assert!(!settle::<Counted, &str>(
            Err("no"),
            FenceWait::Skip,
            "a test"
        ));
    }
}
