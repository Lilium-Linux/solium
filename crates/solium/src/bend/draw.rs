//! A menu and a layer surface that stand bent, drawn: each captured by itself
//! once, until its client draws again, and that picture put through the mesh
//! it stands bent on this pass, as a bent window's is. A scripted surface is
//! drawn by what draws a posed one (`render::Posed`) and a drag by
//! `crate::drag::draw`, each with the same mesh.
//!
//! Nothing is captured for a part that stands flat, which is drawn as it
//! always was.

use smithay::{
    backend::renderer::{
        element::{Id, Kind, surface::render_elements_from_surface_tree},
        gles::{GlesRenderer, GlesTexture},
        utils::CommitCounter,
    },
    desktop::{PopupManager, Window, utils::bbox_from_surface_tree},
    reexports::wayland_server::{Resource as _, protocol::wl_surface::WlSurface},
    utils::{Logical, Physical, Point, Rectangle, Scale, Size},
};

use super::Key;
use crate::{
    keyed,
    offscreen::{HeldIn, Job},
    present,
    render::{Element, Shape, Through},
    state::Solium,
    warp::UnitRect,
};

/// A menu of a window's, where it is on the desktop while its window is flat.
#[derive(Clone, Debug)]
pub(crate) struct Menu {
    pub(crate) surface: WlSurface,
    pub(crate) rect: Rectangle<f64, Logical>,
}

/// The menus `window` has open, the topmost first, each with everything it
/// draws: a shadow past its geometry is on the mesh with it.
pub(crate) fn menus(state: &Solium, window: &Window) -> Vec<Menu> {
    let Some(toplevel) = window.toplevel() else {
        return Vec::new();
    };
    let mut popups = PopupManager::popups_for_surface(toplevel.wl_surface()).peekable();
    if popups.peek().is_none() {
        return Vec::new();
    }
    let Some(pane) = state.panes.of(window) else {
        return Vec::new();
    };
    let outer = state.pane_outer(pane);
    let frame = state.drawn_at(pane, outer, state.pass_time());
    let placed =
        crate::render::place_client(state, pane, &frame, outer.size, window.geometry().size);
    let factor = placed.fit.factor;
    popups
        .filter_map(|(popup, offset)| {
            let bounds = bbox_from_surface_tree(popup.wl_surface(), offset - popup.geometry().loc);
            if bounds.is_empty() {
                return None;
            }
            Some(Menu {
                surface: popup.wl_surface().clone(),
                rect: Rectangle::new(
                    (
                        placed.origin.x + f64::from(bounds.loc.x) * factor.x,
                        placed.origin.y + f64::from(bounds.loc.y) * factor.y,
                    )
                        .into(),
                    (
                        f64::from(bounds.size.w) * factor.x,
                        f64::from(bounds.size.h) * factor.y,
                    )
                        .into(),
                ),
            })
        })
        .collect()
}

/// One part, ready to be drawn through its mesh.
#[derive(Clone, Debug)]
pub(crate) struct Drawn {
    pub(crate) key: Key,
    pub(crate) shape: Shape,
    through: Through,
    program: crate::warp::Program,
    pub(crate) drawn: Option<(GlesTexture, Id, CommitCounter)>,
}

impl Drawn {
    /// Its picture through its mesh on `screen`, at `alpha`.
    pub(crate) fn element(
        &self,
        screen: Rectangle<i32, Logical>,
        scale: f64,
        alpha: f32,
    ) -> Option<Element> {
        let (texture, id, commit) = self.drawn.as_ref()?;
        let mesh = crate::render::warp_mesh_on(
            screen,
            &self.through.frame,
            Some(&self.through.grid),
            UnitRect::WHOLE,
            scale,
        )
        .filter(|mesh| !mesh.is_empty())?;
        Some(Element::Warped(
            crate::warp::Warp::new(
                id.clone(),
                *commit,
                texture.clone(),
                mesh,
                alpha,
                self.program,
            )
            .with_pixels(self.through.pixels.clone())
            .with_back(self.through.frame.back(), self.through.back.clone()),
        ))
    }
}

/// A surface tree drawn alone, its bounds' corner at the capture's.
fn picture(
    renderer: &mut GlesRenderer,
    surface: &WlSurface,
    scale: f64,
) -> Option<(Size<i32, Physical>, Vec<Element>)> {
    let bounds = bbox_from_surface_tree(surface, (0, 0));
    let size: Size<i32, Physical> = bounds.size.to_physical_precise_round(scale);
    let at: Point<i32, Physical> =
        (Point::<i32, Logical>::from((0, 0)) - bounds.loc).to_physical_precise_round(scale);
    let drawn = render_elements_from_surface_tree(
        renderer,
        surface,
        at,
        Scale::from(scale),
        1.0,
        Kind::Unspecified,
    );
    (size.w > 0 && size.h > 0 && !drawn.is_empty())
        .then(|| (size, drawn.into_iter().map(Element::Window2).collect()))
}

/// This pass's bent menus and layer surfaces: those whose picture is kept as
/// it was, ready, and a job pushed for each that has to be drawn again.
pub(crate) fn jobs(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    mut push: impl FnMut(Job, Drawn),
) -> Vec<Drawn> {
    if state.parts.is_empty() {
        return Vec::new();
    }
    let Some(program) = state.programs.warp(renderer) else {
        return Vec::new();
    };
    let mut ready = Vec::new();
    for (key, surface, rect) in standing(state) {
        let scale = state.scale_of(rect.to_i32_round());
        let Some((size, elements)) = picture(renderer, &surface, scale) else {
            continue;
        };
        let frame = present::Frame {
            rect,
            ..present::Frame::real(Rectangle::default())
        };
        let monitor = state
            .output_of(rect.to_i32_round())
            .and_then(|output| state.space.output_geometry(&output))
            .map_or(rect, |area| area.to_f64());
        let Some(through) = crate::render::bend_part(
            state,
            &mut crate::effect::GlCompiler(renderer),
            &key,
            frame,
            (UnitRect::WHOLE, size),
            (monitor, scale),
        ) else {
            continue;
        };
        let shape = crate::render::through_shape(&frame, Some(&through), scale);
        let inputs = keyed::Inputs::of(keyed::Kind::Scene, size, scale, &elements);
        let job = Job {
            into: HeldIn::Part(key.clone()),
            size,
            scale,
            elements,
            inputs,
        };
        let mut drawn = Drawn {
            key,
            shape,
            through,
            program,
            drawn: None,
        };
        match crate::offscreen::kept(state, &job) {
            Some((texture, id, _commit)) => {
                let commit = state.parts.warp_commit(&drawn.key, shape, false);
                drawn.drawn = Some((texture, id, commit));
                ready.push(drawn);
            }
            None => push(job, drawn),
        }
    }
    ready
}

/// Every menu and layer surface bent at all now, and where it is flat.
fn standing(state: &Solium) -> Vec<(Key, WlSurface, Rectangle<f64, Logical>)> {
    let bent = |key: &Key| {
        state
            .parts
            .get(key)
            .is_some_and(|held| held.bending.geometry().is_some())
    };
    let mut standing = Vec::new();
    if state
        .parts
        .iter()
        .any(|part| matches!(part.key, Key::Popup(_)))
    {
        for (_, window) in state.on_screen() {
            for menu in window.iter().flat_map(|window| menus(state, window)) {
                let key = Key::Popup(menu.surface.id());
                if bent(&key) {
                    standing.push((key, menu.surface, menu.rect));
                }
            }
        }
    }
    if state
        .parts
        .iter()
        .any(|part| matches!(part.key, Key::LayerShell(_)))
    {
        for output in state.space.outputs() {
            let Some(area) = state.space.output_geometry(output) else {
                continue;
            };
            let map = smithay::desktop::layer_map_for_output(output);
            for layer in map.layers() {
                let key = Key::LayerShell(layer.wl_surface().id());
                let Some(geometry) = map.layer_geometry(layer).filter(|_| bent(&key)) else {
                    continue;
                };
                let bounds = bbox_from_surface_tree(layer.wl_surface(), (0, 0));
                let rect = Rectangle::new(geometry.loc + bounds.loc + area.loc, bounds.size);
                standing.push((key, layer.wl_surface().clone(), rect.to_f64()));
            }
        }
    }
    standing
}
