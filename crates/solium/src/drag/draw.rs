//! A drag on screen: its icon or the scene in its place, the scenes before
//! and behind it, and the effects its rules fill its slots with
//! (`part = "drag"`), topmost first:
//!
//! 1. the scene in front,
//! 2. the `front` slot,
//! 3. the `replace` slot's result, or the scene in the icon's place, or the
//!    icon,
//! 4. the `behind` slot,
//! 5. the scene behind.
//!
//! Flat, they are drawn straight into the frame, as the icon always was.
//! Leaning, or fading as more than one picture, they are drawn into one
//! texture first and that is bent, by the warp a window is bent by, so the
//! whole leans and fades as one thing ([`jobs`]). The texture is drawn again
//! only when something in it changed, so a still icon is captured once
//! however it swings
//! (`tests::a_leaning_icon_is_captured_with_all_that_is_round_it`).
//!
//! Only on the monitors it reaches, and never while the session is locked:
//! [`elements`] is called below the lock's own return in `render::elements`,
//! and [`jobs`] makes nothing then.

use smithay::{
    backend::renderer::{
        element::{
            Kind,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            utils::RescaleRenderElement,
        },
        gles::{GlesRenderer, GlesTexture},
        utils::CommitCounter,
    },
    output::Output,
    utils::{Logical, Physical, Point, Rectangle, Scale, Size},
};

use solium_effects::fragment::Corners;

use super::{Placed, scene::Place};
use crate::{
    effect::{
        mask::Mask,
        plan::{Owner, Slots},
        rules::Slot,
    },
    keyed,
    offscreen::{HeldIn, Job},
    pool::Pool,
    present,
    render::{Element, Shape, Within},
    state::Solium,
    warp::UnitRect,
};

/// A leaning drag's captures, one per monitor it is on, each given back when
/// it no longer leans there.
#[derive(Debug, Default)]
pub(crate) struct Captures {
    held: Vec<(String, keyed::Scene<GlesTexture>)>,
}

impl Captures {
    fn held_mut(&mut self, monitor: &str) -> Option<&mut keyed::Scene<GlesTexture>> {
        if !self.held.iter().any(|(on, _)| on == monitor) {
            self.held
                .push((monitor.to_owned(), keyed::Scene::default()));
        }
        self.held
            .iter_mut()
            .find(|(on, _)| on == monitor)
            .map(|(_, held)| held)
    }

    pub(crate) fn capture_mut(
        &mut self,
        monitor: &str,
    ) -> Option<&mut keyed::Capture<crate::pool::Target<GlesTexture>>> {
        self.held_mut(monitor).map(|held| &mut held.capture)
    }

    pub(crate) fn warp_commit(
        &mut self,
        monitor: &str,
        shape: Shape,
        redrawn: bool,
    ) -> CommitCounter {
        self.held_mut(monitor)
            .map(|held| held.warp_commit(shape, redrawn))
            .unwrap_or_default()
    }

    fn keep(&mut self, wanted: &[String], pool: &mut Pool<GlesTexture>) {
        self.held.retain_mut(|(on, held)| {
            let kept = wanted.contains(on);
            if !kept {
                held.capture.release(pool);
            }
            kept
        });
    }
}

/// A leaning drag on one monitor, ready to be drawn through its frame.
#[derive(Clone, Debug)]
pub(crate) struct Bent {
    pub(crate) monitor: String,
    pub(crate) frame: present::Frame,
    pub(crate) part: UnitRect,
    pub(crate) program: crate::warp::Program,
    pub(crate) shape: Shape,
    /// What it stands bent through, if it does (`crate::bend`).
    pub(crate) through: Option<crate::render::Through>,
    /// The effects that move on their own in its capture, seen when it is
    /// (#210).
    pub(crate) seen: crate::effect::element::Watch,
    pub(crate) drawn: Option<(
        GlesTexture,
        smithay::backend::renderer::element::Id,
        CommitCounter,
    )>,
}

impl Bent {
    fn element(&self, screen: Rectangle<i32, Logical>, scale: f64) -> Option<Element> {
        let (texture, id, commit) = self.drawn.as_ref()?;
        let (grid, pixels, back) = self.through.as_ref().map_or((None, None, None), |through| {
            (
                Some(&through.grid),
                through.pixels.clone(),
                through.back.clone(),
            )
        });
        let mesh = crate::render::warp_mesh_on(screen, &self.frame, grid, self.part, scale)
            .filter(|mesh| !mesh.is_empty())?;
        Some(Element::Warped(
            crate::warp::Warp::new(
                id.clone(),
                *commit,
                texture.clone(),
                mesh,
                self.frame.opacity,
                self.program,
            )
            .with_pixels(pixels)
            .with_back(self.frame.back(), back)
            .holding(self.seen.clone()),
        ))
    }
}

/// A rectangle grown by `by` on every side.
fn grown(rect: Rectangle<f64, Logical>, by: f64) -> Rectangle<f64, Logical> {
    Rectangle::new(
        (rect.loc.x - by, rect.loc.y - by).into(),
        (rect.size.w + 2.0 * by, rect.size.h + 2.0 * by).into(),
    )
}

/// Whether a drag placed so reaches `screen`, its scenes reaching `margin`
/// past it: for a leaning one, where its warp puts that box, a corner far
/// from the point it turns about swinging far past the flat one.
/// `tests::a_drag_is_drawn_only_on_the_monitors_it_reaches`.
fn reaches(placed: &Placed, margin: f64, screen: Rectangle<i32, Logical>) -> bool {
    if placed.matrix == crate::mat4::Mat4::IDENTITY {
        return grown(placed.rect, margin * placed.scale).overlaps(screen.to_f64());
    }
    let (across, down) = (
        margin / f64::from(placed.size.w.max(1)),
        margin / f64::from(placed.size.h.max(1)),
    );
    let part = UnitRect {
        u0: -across,
        v0: -down,
        u1: 1.0 + across,
        v1: 1.0 + down,
    };
    crate::warp::mesh_part(placed.rect, part, placed.matrix, placed.pivot, 1.0)
        .filter(|mesh| !mesh.is_empty())
        .is_some_and(|mesh| {
            let bounds = mesh.bounds();
            Rectangle::<i32, Logical>::new(
                (bounds.loc.x, bounds.loc.y).into(),
                (bounds.size.w, bounds.size.h).into(),
            )
            .overlaps(screen)
        })
}

/// The monitors the drag is drawn on, for its slots; none with no drag, or
/// while the session is locked.
pub(crate) fn monitors(state: &Solium) -> Vec<Output> {
    if state.lock.is_some() {
        return Vec::new();
    }
    let Some(placed) = state.drag_placed() else {
        return Vec::new();
    };
    let margin = state.drag.hosted.margin();
    state
        .space
        .outputs()
        .filter(|output| {
            state
                .space
                .output_geometry(output)
                .is_some_and(|screen| reaches(&placed, margin, screen))
        })
        .cloned()
        .collect()
}

/// The drag's own box at the size its effects are made at, in logical pixels.
pub(crate) fn own_size(placed: &Placed) -> Size<f64, Logical> {
    (
        f64::from(placed.size.w) * placed.settled,
        f64::from(placed.size.h) * placed.settled,
    )
        .into()
}

/// [`own_size`] in physical pixels at `scale`.
pub(crate) fn own_pixels(placed: &Placed, scale: f64) -> Size<i32, Physical> {
    let own: Size<i32, Physical> = own_size(placed).to_physical_precise_round(scale);
    (own.w.max(1), own.h.max(1)).into()
}

/// What sits where the icon is: the scene in its place, or the icon's own
/// surfaces, drawn over `rect` of the target at `alpha`. Nothing for a drag
/// with neither.
pub(crate) fn body(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    rect: Rectangle<f64, Logical>,
    scale: f64,
    alpha: f32,
) -> Vec<Element> {
    if state.drag.hosted.has(Place::Replace) {
        return hosted(state, renderer, Place::Replace, rect, scale, alpha)
            .into_iter()
            .collect();
    }
    let Some(placed) = state.drag_placed() else {
        return Vec::new();
    };
    let Some(drag) = state.drag.drag() else {
        return Vec::new();
    };
    if drag.icon_size().is_none() {
        return Vec::new();
    }
    let factor = rect.size.w / f64::from(placed.size.w.max(1));
    let origin = Point::<f64, Logical>::from((
        rect.loc.x - f64::from(drag.bounds.loc.x) * factor,
        rect.loc.y - f64::from(drag.bounds.loc.y) * factor,
    ))
    .to_physical_precise_round(scale);
    let own_size = (factor - 1.0).abs() < 1e-9;
    // Offered to no plane: `Kind::Cursor` is what offers an element to the
    // DRM cursor plane, there is one such plane, and the pointer itself is
    // already on it.
    if let Some(icon) = drag.surface() {
        let drawn: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            render_elements_from_surface_tree(
                renderer,
                icon,
                origin,
                Scale::from(scale),
                alpha,
                Kind::Unspecified,
            );
        if !drawn.is_empty() {
            state.drag_drawn();
            return drawn
                .into_iter()
                .map(|element| {
                    if own_size {
                        Element::Window2(element)
                    } else {
                        Element::Window(RescaleRenderElement::from_element(element, origin, factor))
                    }
                })
                .collect();
        }
    }
    // Let go, and its surface taken down: as it was when it was.
    drag.picture.as_ref().map_or_else(Vec::new, |picture| {
        picture
            .elements(origin, scale, alpha)
            .map(|element| {
                Element::Remains(RescaleRenderElement::from_element(element, origin, factor))
            })
            .collect()
    })
}

/// One of the drag's scenes, laid out at the icon's own size and the margin
/// round it, and drawn as far round `rect`.
fn hosted(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    place: Place,
    rect: Rectangle<f64, Logical>,
    scale: f64,
    alpha: f32,
) -> Option<Element> {
    let size = state.drag_placed()?.size;
    let margin = state.drag.hosted.margin();
    let factor = rect.size.w / f64::from(size.w.max(1));
    #[expect(clippy::cast_possible_truncation, reason = "at most 1024")]
    let round = margin.round() as i32;
    let now = state.clock.now();
    let painted = state.drag.hosted.scene(place)?.element_over(
        renderer,
        (size.w + 2 * round, size.h + 2 * round).into(),
        grown(rect, f64::from(round) * factor),
        now,
        alpha,
        crate::surface::Raster::at(scale),
    );
    if painted.animating {
        state.redraw = true;
    }
    painted.element
}

/// Everything of the drag over `rect` of a target at `scale`, topmost first.
fn pieces(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    slots: &Slots,
    monitor: &str,
    rect: Rectangle<f64, Logical>,
    scale: f64,
    alpha: f32,
) -> Vec<Element> {
    let owner = Owner::Drag(monitor.to_owned());
    let slot = |state: &Solium, slot: Slot| {
        slots.is_ready_on(&owner, slot, monitor).then(|| {
            crate::render::slot_element(
                state,
                slots,
                &owner,
                slot,
                Mask::Rect {
                    rect,
                    radii: Corners::all(0.0),
                },
                scale,
                alpha,
                (Some(monitor), Within::Screen),
            )
        })?
    };
    let mut pieces = Vec::new();
    pieces.extend(hosted(state, renderer, Place::Front, rect, scale, alpha));
    pieces.extend(slot(state, Slot::Front));
    match slot(state, Slot::Replace) {
        Some(instead) => pieces.push(instead),
        None => pieces.extend(body(state, renderer, rect, scale, alpha)),
    }
    pieces.extend(slot(state, Slot::Behind));
    pieces.extend(hosted(state, renderer, Place::Behind, rect, scale, alpha));
    pieces
}

/// How far past its box the drag draws, in its settled scale's logical
/// pixels: its scenes' margin, or as far as an effect's result reaches.
fn bleed(state: &Solium, placed: &Placed, slots: &Slots, monitor: &str, scale: f64) -> f64 {
    let owner = Owner::Drag(monitor.to_owned());
    [Slot::Behind, Slot::Front, Slot::Replace]
        .into_iter()
        .flat_map(|slot| [slot, slot.leaving()])
        .filter_map(|slot| slots.boxed(&owner, slot))
        .map(|boxed| f64::from(boxed.reach) / scale)
        .fold(state.drag.hosted.margin() * placed.settled, f64::max)
}

/// Whether the drag goes through a capture: it leans, or it fades and is
/// more than one picture, each of which would show the next through it.
/// `tests::only_a_leaning_or_a_composed_fading_drag_is_captured`.
fn captured(placed: &Placed, pictures: usize) -> bool {
    placed.matrix != crate::mat4::Mat4::IDENTITY || (placed.opacity < 1.0 && pictures > 1)
}

/// Whether what the drag carries stands bent at all now.
fn stands_bent(state: &Solium) -> bool {
    state
        .parts
        .get(&crate::bend::Key::Drag)
        .is_some_and(|part| part.bending.geometry().is_some())
}

/// How many pictures a drag is made of on `monitor`, at most.
fn pictures(state: &Solium, slots: &Slots, monitor: &str) -> usize {
    let owner = Owner::Drag(monitor.to_owned());
    let drawn = [
        true,
        state.drag.hosted.has(Place::Front),
        state.drag.hosted.has(Place::Behind),
        slots.is_ready_on(&owner, Slot::Front, monitor),
        slots.is_ready_on(&owner, Slot::Behind, monitor),
    ];
    drawn.into_iter().filter(|drawn| *drawn).count()
}

/// Where in a capture at `scale` a box of `own` pixels is, drawing `bleed`
/// past it: the capture's size, the box's corner in it, and the part of the
/// box's unit square it covers.
/// `tests::a_leaning_icon_is_captured_with_all_that_is_round_it`.
fn capture_of(
    own: Size<i32, Physical>,
    bleed: f64,
    scale: f64,
) -> (Size<i32, Physical>, i32, UnitRect) {
    #[expect(clippy::cast_possible_truncation, reason = "pixels on a screen")]
    let pad = (bleed * scale).ceil() as i32;
    let size: Size<i32, Physical> = (own.w + 2 * pad, own.h + 2 * pad).into();
    let (across, down) = (
        f64::from(pad) / f64::from(own.w.max(1)),
        f64::from(pad) / f64::from(own.h.max(1)),
    );
    (
        size,
        pad,
        UnitRect {
            u0: -across,
            v0: -down,
            u1: 1.0 + across,
            v1: 1.0 + down,
        },
    )
}

/// The drag's captures this pass: those kept as they are, ready, and a job
/// pushed through `push` for each that has to be drawn. None while it is
/// flat, and then what was held is given back.
pub(crate) fn jobs(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    slots: &Slots,
    mut push: impl FnMut(Job, Bent),
) -> Vec<Bent> {
    if state.drag.drag().is_none() && state.drag.captures.held.is_empty() {
        return Vec::new();
    }
    let placed = state.drag_placed();
    let on: Vec<Output> = match &placed {
        Some(placed) => monitors(state)
            .into_iter()
            .filter(|output| {
                captured(placed, pictures(state, slots, &output.name())) || stands_bent(state)
            })
            .collect(),
        None => Vec::new(),
    };
    let names: Vec<String> = on.iter().map(Output::name).collect();
    state.drag.captures.keep(&names, &mut state.pool);
    let (Some(placed), false) = (placed, on.is_empty()) else {
        return Vec::new();
    };
    // With no program to bend it through it is drawn flat.
    let Some(program) = state.programs.warp(renderer) else {
        return Vec::new();
    };
    let frame = present::Frame {
        rect: placed.rect,
        pivot: placed.pivot,
        ..present::Frame::real(Rectangle::default())
            .with_opacity(placed.opacity)
            .with_matrix(placed.matrix)
    };
    let mut ready = Vec::new();
    for output in on {
        let monitor = output.name();
        let scale = output.current_scale().fractional_scale();
        let own = own_pixels(&placed, scale);
        let past = bleed(state, &placed, slots, &monitor, scale);
        let (size, pad, part) = capture_of(own, past, scale);
        let corner = f64::from(pad) / scale;
        let rect = Rectangle::new((corner, corner).into(), own_size(&placed));
        let mut elements = pieces(state, renderer, slots, &monitor, rect, scale, 1.0);
        let screen = state
            .space
            .output_geometry(&output)
            .map_or(placed.rect, |screen| screen.to_f64());
        let through = crate::render::bend_part(
            state,
            &mut crate::effect::GlCompiler(renderer),
            &crate::bend::Key::Drag,
            frame,
            (part, size),
            (screen, scale),
        );
        let shape = crate::render::through_shape(&frame, through.as_ref(), scale);
        let mut bent = Bent {
            monitor: monitor.clone(),
            frame: through.as_ref().map_or(frame, |through| through.frame),
            through,
            part,
            program,
            shape,
            seen: crate::render::take_seen(&mut elements),
            drawn: None,
        };
        if elements.is_empty() {
            ready.push(bent);
            continue;
        }
        let inputs = keyed::Inputs::of(keyed::Kind::Scene, size, scale, &elements);
        let job = Job {
            into: HeldIn::Drag(monitor.clone()),
            size,
            scale,
            elements,
            inputs,
        };
        match crate::offscreen::kept(state, &job) {
            Some((texture, id, _commit)) => {
                let commit = state.drag.captures.warp_commit(&monitor, shape, false);
                bent.drawn = Some((texture, id, commit));
                ready.push(bent);
            }
            None => push(job, bent),
        }
    }
    ready
}

/// The drag on `output`'s `screen`, above everything of the session and below
/// only the pointer.
pub(crate) fn elements(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    (bent, slots): (&[Bent], &Slots),
    output: &Output,
    screen: Rectangle<i32, Logical>,
    scale: f64,
) -> Vec<Element> {
    let Some(placed) = state.drag_placed() else {
        return Vec::new();
    };
    if !reaches(&placed, state.drag.hosted.margin(), screen) {
        return Vec::new();
    }
    let monitor = output.name();
    if let Some(bent) = bent.iter().find(|bent| bent.monitor == monitor) {
        return bent.element(screen, scale).into_iter().collect();
    }
    let rect = Rectangle::new(placed.rect.loc - screen.loc.to_f64(), placed.rect.size);
    pieces(
        state,
        renderer,
        slots,
        &monitor,
        rect,
        scale,
        placed.opacity,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mat4::Mat4;

    fn placed(x: f64, matrix: Mat4, opacity: f32) -> Placed {
        Placed {
            rect: Rectangle::new((x, 100.0).into(), (40.0, 40.0).into()),
            size: (40, 40).into(),
            scale: 1.0,
            settled: 1.0,
            opacity,
            matrix,
            pivot: (0.5, 0.5),
        }
    }

    #[test]
    fn a_drag_is_drawn_only_on_the_monitors_it_reaches() {
        let (left, right) = (
            Rectangle::new((0, 0).into(), (1000, 800).into()),
            Rectangle::new((1000, 0).into(), (1000, 800).into()),
        );
        let on = |placed: &Placed, margin: f64| {
            (
                reaches(placed, margin, left),
                reaches(placed, margin, right),
            )
        };
        let flat = Mat4::IDENTITY;
        assert_eq!(on(&placed(100.0, flat, 1.0), 0.0), (true, false));
        assert_eq!(on(&placed(980.0, flat, 1.0), 0.0), (true, true));
        assert_eq!(on(&placed(950.0, flat, 1.0), 0.0), (true, false));
        assert_eq!(
            on(&placed(950.0, flat, 1.0), 24.0),
            (true, true),
            "its scene reaches over the edge though the icon does not"
        );
        assert_eq!(
            on(&placed(950.0, Mat4::rotate_z(0.5), 1.0), 0.0),
            (true, false),
            "a little of a lean does not reach over"
        );
        let swung = placed(790.0, Mat4::rotate_z(std::f32::consts::FRAC_PI_4), 1.0);
        assert_eq!(on(&swung, 0.0), (true, false));
        assert_eq!(on(&placed(790.0, flat, 1.0), 120.0), (true, false));
        assert_eq!(
            on(&swung, 120.0),
            (true, true),
            "the corner of its scene swings past where either of its sides reach"
        );
    }

    #[test]
    fn only_a_leaning_or_a_composed_fading_drag_is_captured() {
        let flat = Mat4::IDENTITY;
        assert!(!captured(&placed(0.0, flat, 1.0), 4));
        assert!(!captured(&placed(0.0, flat, 0.5), 1));
        assert!(captured(&placed(0.0, flat, 0.5), 2));
        assert!(captured(&placed(0.0, Mat4::rotate_y(0.1), 1.0), 1));
    }

    /// The capture holds the box and what is drawn round it on every side,
    /// and its part of the box's unit square puts the box's own corners back
    /// on the box.
    #[test]
    fn a_leaning_icon_is_captured_with_all_that_is_round_it() {
        let (size, pad, part) = capture_of((60, 30).into(), 10.1, 1.5);
        assert_eq!((size.w, size.h, pad), (92, 62, 16));
        let u = |pixel: f64| part.u0 + (part.u1 - part.u0) * pixel / 92.0;
        let v = |pixel: f64| part.v0 + (part.v1 - part.v0) * pixel / 62.0;
        assert!(u(16.0).abs() < 1e-9 && (u(76.0) - 1.0).abs() < 1e-9);
        assert!(v(16.0).abs() < 1e-9 && (v(46.0) - 1.0).abs() < 1e-9);
    }
}
