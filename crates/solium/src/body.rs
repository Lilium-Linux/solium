#![expect(
    unsafe_code,
    reason = "a body makes its GL calls itself, as the warp does"
)]

//! A window drawn as one body with the item of a scene it comes out of
//! (`crate::flight`): what is beneath the window, its picture, the item's,
//! and the parts both have, each through the one lean.

use smithay::{
    backend::renderer::{
        element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
        gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture, ffi},
        utils::{CommitCounter, OpaqueRegions},
    },
    utils::{Buffer, Logical, Physical, Rectangle, Scale},
};

use crate::effect::beneath::{Over, ScreenMap, Under};
use crate::flight::{
    blend, eased, fade, item_lies, item_within, lain, lies, mix, part_between, rim, settled,
    window_lies,
};
use crate::mat4::Mat4;
use crate::qml::flight::{Fit, Lifted};
use crate::warp::{Body as What, BodyProgram, Lies, Mesh, UnitRect};

/// How far in from its edge a window's picture is read along the edge, in
/// logical pixels: a border drawn inside it.
const EDGE: f64 = 3.0;

/// A scene's whole picture, and the scale it is drawn at.
#[derive(Clone, Debug)]
pub(crate) struct Sheet {
    pub(crate) texture: GlesTexture,
    pub(crate) size: (i32, i32),
    pub(crate) scale: f64,
}

/// Where a part is from the corner of its end, the item or the window, both at
/// rest, and its picture.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Piece {
    pub(crate) at: Rectangle<f64, Logical>,
    pub(crate) lifted: Lifted,
}

/// A body as this pass draws it, in the compositor's space.
#[derive(Clone, Debug)]
pub(crate) struct Body {
    pub(crate) id: Id,
    pub(crate) commit: CommitCounter,
    pub(crate) program: BodyProgram,
    pub(crate) way: f64,
    pub(crate) blend: (f64, f64),
    pub(crate) whole: Option<f64>,
    pub(crate) lead: f64,
    pub(crate) rect: Rectangle<f64, Logical>,
    /// Top-left, top-right, bottom-left and bottom-right.
    pub(crate) radii: [f64; 4],
    /// How far they ease into its sides (`Solium.smoothing`).
    pub(crate) smoothing: f64,
    pub(crate) matrix: Mat4,
    pub(crate) opacity: f32,
    /// The window: its size and corners, its capture, the part of its unit
    /// square that holds, and what is beneath it on each monitor.
    pub(crate) pane: (f64, f64),
    pub(crate) pane_radii: [f64; 4],
    pub(crate) capture: Option<(GlesTexture, UnitRect, Vec<Under>)>,
    /// The item, while there is one, and both ends of every part.
    pub(crate) item: Option<(Sheet, Lifted)>,
    /// Whether the window is a scene's too, and not an application's.
    pub(crate) hosts: bool,
    pub(crate) parts: Vec<(Piece, Sheet, Piece, Sheet)>,
}

/// One draw: its mesh, the span its texture coordinates run over, the size
/// and corners of its place and how far those ease, what it is, its textures
/// and its opacity.
#[derive(Clone, Debug)]
struct Layer {
    mesh: Mesh,
    span: [f32; 4],
    size: [f32; 2],
    radii: [f32; 4],
    smoothing: f32,
    what: What,
    textures: (GlesTexture, Option<GlesTexture>),
    alpha: f32,
}

#[expect(clippy::cast_possible_truncation, reason = "pixels, given to GL")]
fn given<const N: usize>(of: [f64; N]) -> [f32; N] {
    of.map(|each| each as f32)
}

/// A lifted picture lying as `place` has it, in its sheet.
fn lying(sheet: &Sheet, lifted: &Lifted, place: [f64; 4]) -> Lies {
    Lies {
        sheet: given([f64::from(sheet.size.0), f64::from(sheet.size.1)]),
        tile: given(lifted.tile),
        inner: given(lifted.inner),
        lies: given(place),
    }
}

/// An item's own pixels in its sheet.
fn pixels(sheet: &Sheet, lifted: &Lifted) -> (f64, f64) {
    (
        lifted.rect.size.w * sheet.scale,
        lifted.rect.size.h * sheet.scale,
    )
}

/// Where a part is at either end, and whether it is a text.
type Ends = (Rectangle<f64, Logical>, Rectangle<f64, Logical>, bool);

/// The parts from the lowest up, by their places in the list. A text that is
/// clear of every picture at both ends comes out from under them where their
/// ways cross, and is not written over one; the rest is as the scene has it.
/// `tests::a_text_passes_under_the_pictures_it_is_clear_of`.
fn lowest_first(parts: &[Ends]) -> Vec<usize> {
    let over = |index: &usize| {
        let Some((small, large, text)) = parts.get(*index) else {
            return true;
        };
        !text
            || parts
                .iter()
                .any(|(a, b, text)| !text && (a.overlaps(*small) || b.overlaps(*large)))
    };
    let mut order: Vec<usize> = (0..parts.len()).collect();
    // Stable, and false before true.
    order.sort_by_key(over);
    order
}

impl Body {
    /// The element that draws it on `screen`, of the monitor `monitor`, at
    /// `scale`. `None` with nothing of it there.
    /// `state::tests::real_client::reflow_on_close::flights::the_last_frame_of_a_flight_is_the_first_at_rest`.
    pub(crate) fn element(
        &self,
        screen: Rectangle<i32, Logical>,
        monitor: &str,
        scale: f64,
    ) -> Option<Drawn> {
        let on = Rectangle::new(self.rect.loc - screen.loc.to_f64(), self.rect.size);
        let (w, h) = (on.size.w.max(1e-3), on.size.h.max(1e-3));
        // A quad over `of`, in the body's own logical pixels, leaning with it.
        let quad = |of: Rectangle<f64, Logical>| {
            crate::warp::mesh_part(
                on,
                UnitRect {
                    u0: of.loc.x / w,
                    v0: of.loc.y / h,
                    u1: (of.loc.x + of.size.w) / w,
                    v1: (of.loc.y + of.size.h) / h,
                },
                self.matrix,
                (0.5, 0.5),
                scale,
            )
            .filter(|mesh| !mesh.is_empty())
        };
        let grown = |of: Rectangle<f64, Logical>, by: [f64; 4]| {
            Rectangle::<f64, Logical>::new(
                (of.loc.x - by[0], of.loc.y - by[1]).into(),
                (of.size.w + by[0] + by[2], of.size.h + by[1] + by[3]).into(),
            )
        };
        let size = (w * scale, h * scale);
        let radii = self.radii.map(|each| each * scale);
        #[expect(clippy::cast_possible_truncation, reason = "0 to 1, given to GL")]
        let smoothing = self.smoothing as f32;
        let whole = Rectangle::<f64, Logical>::from_size((w, h).into());
        let over = |of: Rectangle<f64, Logical>| {
            given([of.loc.x, of.loc.y, of.size.w, of.size.h].map(|each| each * scale))
        };
        let pixel = 1.0 / scale;
        let (mut window, mut item) = blend(self.blend, self.whole, self.way);
        // One end gone: what there is of the other is all there is.
        if self.item.is_none() {
            window = 1.0;
        }
        if self.capture.is_none() {
            item = 1.0;
        }
        let mut layers = Vec::new();
        let mut push = |of: Rectangle<f64, Logical>,
                        (size, radii, smoothing): ((f64, f64), [f64; 4], f32),
                        span: [f32; 4],
                        what: What,
                        textures: (GlesTexture, Option<GlesTexture>),
                        alpha: f64| {
            if let Some(mesh) = quad(of).filter(|_| alpha > 0.0) {
                layers.push(Layer {
                    mesh,
                    span,
                    size: given([size.0, size.1]),
                    radii: given(radii),
                    smoothing,
                    what,
                    textures,
                    #[expect(clippy::cast_possible_truncation, reason = "an opacity")]
                    alpha: alpha as f32 * self.opacity,
                });
            }
        };
        if let Some((texture, part, under)) = &self.capture {
            for each in under.iter().filter(|each| each.monitor == monitor) {
                let to = match each.over {
                    Over::Monitor => ScreenMap::monitor(screen.size, scale),
                    Over::Box(at) => ScreenMap::of_box(at),
                };
                let (mul, add) = (to.mul.map(f64::from), to.add.map(f64::from));
                let map = given([
                    mul[0],
                    mul[1],
                    on.loc.x * scale * mul[0] + add[0],
                    on.loc.y * scale * mul[1] + add[1],
                ]);
                if let Some(seen) = &each.seen {
                    seen.mark();
                }
                let area = grown(whole, [pixel; 4]);
                push(
                    area,
                    (size, radii, smoothing),
                    over(area),
                    What::Glass { map },
                    (each.texture.clone(), None),
                    window * f64::from(each.opacity),
                );
            }
            let pane = (self.pane.0 * scale, self.pane.1 * scale);
            let (across, down) = (part.u1 - part.u0, part.v1 - part.v0);
            // With a pixel and a half past what it holds, in which its own
            // edge is softened: cut by the mesh it would go in steps.
            let soft = 1.5 * pixel;
            let area = grown(
                whole,
                [
                    soft - part.u0 * self.pane.0,
                    soft - part.v0 * self.pane.1,
                    soft + (part.u1 - 1.0) * self.pane.0,
                    soft + (part.v1 - 1.0) * self.pane.1,
                ],
            );
            push(
                area,
                (size, radii, smoothing),
                over(area),
                What::Window {
                    pane: given([pane.0, pane.1]),
                    radii: given(self.pane_radii.map(|each| each * scale)),
                    lies: given(window_lies(pane, size)),
                    map: given([
                        1.0 / (pane.0 * across).max(1e-3),
                        1.0 / (pane.1 * down).max(1e-3),
                        -part.u0 / across.max(1e-6),
                        -part.v0 / down.max(1e-6),
                    ]),
                    #[expect(clippy::cast_possible_truncation, reason = "a few pixels")]
                    edge: mix(-0.5, EDGE * scale, rim(self.way)) as f32,
                },
                (texture.clone(), None),
                window,
            );
        }
        // At an end each picture has its own edge, to the pixel, and is not
        // cut by the body's again.
        let near = |way: f64| 1.5 * (1.0 - eased(0.0, 0.1, way));
        if let Some((sheet, lifted)) = &self.item {
            let area = grown(whole, [2.0 * pixel; 4]);
            let lies_at = if self.hosts {
                item_lies(pixels(sheet, lifted), size)
            } else {
                item_within(pixels(sheet, lifted), size, self.way)
            };
            push(
                area,
                (size, radii, smoothing),
                over(area),
                What::Item {
                    of: lying(sheet, lifted, lies_at),
                    fill: given(lifted.fill.map(|each| each * eased(0.0, 0.01, self.way))),
                    #[expect(clippy::cast_possible_truncation, reason = "a pixel and a half")]
                    slack: near(self.way) as f32,
                },
                (sheet.texture.clone(), None),
                item * lifted.opacity,
            );
        }
        let ends: Vec<Ends> = self
            .parts
            .iter()
            .map(|(small, _, large, _)| (small.at, large.at, large.lifted.fit == Fit::Start))
            .collect();
        // Each from where it is in the one picture to where it is in the other,
        // both as they lie in the body now.
        let there = settled(self.way, self.blend.1);
        let held = self
            .item
            .as_ref()
            .map_or((w, h), |(_, item)| (item.rect.size.w, item.rect.size.h));
        let [from_x, from_y, from_by, _] = item_lies(held, (w, h));
        let [to_x, to_y, to_by] = window_lies(self.pane, (w, h));
        for (small, small_sheet, large, large_sheet) in lowest_first(&ends)
            .into_iter()
            .filter_map(|index| self.parts.get(index))
        {
            let place = part_between(
                lain(small.at, (from_x, from_y), from_by),
                lain(large.at, (to_x, to_y), to_by),
                there,
                self.lead,
            );
            // The room a text draws in past its own box.
            let area = grown(place, [3.0; 4]);
            let own = (place.size.w * scale, place.size.h * scale);
            let starts = large.lifted.fit == Fit::Start;
            let span = given([
                -3.0 * scale,
                -3.0 * scale,
                area.size.w * scale,
                area.size.h * scale,
            ]);
            let mut corners = [0.0; 4];
            for (corner, (from, to)) in corners
                .iter_mut()
                .zip(small.lifted.radii.iter().zip(large.lifted.radii))
            {
                *corner = mix(*from * from_by, to * to_by, there) * scale;
            }
            let [tl, tr, br, bl] = corners;
            #[expect(clippy::cast_possible_truncation, reason = "0 to 1, given to GL")]
            let eases = mix(small.lifted.smoothing, large.lifted.smoothing, there) as f32;
            let fit = |sheet: &Sheet, lifted: &Lifted| {
                lying(sheet, lifted, lies(lifted.fit, pixels(sheet, lifted), own))
            };
            let fades = |sheet: &Sheet, lifted: &Lifted| {
                let picture = pixels(sheet, lifted);
                let by = lies(lifted.fit, picture, own)[2];
                if starts {
                    fade(picture.0 * by - own.0, scale)
                } else {
                    0.0
                }
            };
            push(
                area,
                (own, [tl, tr, bl, br], eases),
                span,
                What::Part {
                    small: fit(small_sheet, &small.lifted),
                    large: fit(large_sheet, &large.lifted),
                    fades: given([
                        fades(small_sheet, &small.lifted),
                        fades(large_sheet, &large.lifted),
                    ]),
                    body: given([size.0, size.1]),
                    radii: given(radii),
                    smoothing,
                    corner: given([place.loc.x * scale, place.loc.y * scale]),
                    #[expect(clippy::cast_possible_truncation, reason = "a share")]
                    mixed: if starts {
                        // Letters of two sizes lie on each other only in
                        // part: the one line is the other in a moment.
                        let (from, to) = self.blend;
                        eased(from, from + (to - from) / 4.0, self.way)
                    } else {
                        eased(0.0, self.blend.1.max(0.05), self.way)
                    } as f32,
                    #[expect(clippy::cast_possible_truncation, reason = "a few pixels")]
                    slack: if starts {
                        3.0 * scale
                    } else {
                        near(self.way.min(1.0 - self.way))
                    } as f32,
                },
                (
                    small_sheet.texture.clone(),
                    Some(large_sheet.texture.clone()),
                ),
                mix(small.lifted.opacity, large.lifted.opacity, self.way),
            );
        }
        let bounds = layers
            .iter()
            .map(|layer| layer.mesh.bounds())
            .reduce(Rectangle::merge)?;
        Some(Drawn {
            id: self.id.clone(),
            commit: self.commit,
            program: self.program,
            layers,
            bounds,
        })
    }
}

/// A [`Body`] on one monitor.
#[derive(Clone, Debug)]
pub(crate) struct Drawn {
    id: Id,
    commit: CommitCounter,
    program: BodyProgram,
    layers: Vec<Layer>,
    bounds: Rectangle<i32, Physical>,
}

impl Element for Drawn {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size((1.0, 1.0).into())
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.bounds
    }

    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::default()
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for Drawn {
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
        let projection = *frame.projection();
        let rects: Vec<Rectangle<i32, Physical>> = damage
            .iter()
            .map(|rect| Rectangle::new(dst.loc + rect.loc, rect.size))
            .collect();
        frame.with_context(|gl| {
            let mut viewport = [0_i32; 4];
            // SAFETY: a context is current inside `with_context`; the
            // program's names and the textures are this renderer's.
            unsafe {
                gl.GetIntegerv(ffi::VIEWPORT, viewport.as_mut_ptr());
                let scissors: Vec<[i32; 4]> = rects
                    .iter()
                    .map(|rect| crate::warp::scissor_box(&projection, viewport, *rect))
                    .collect();
                for layer in &self.layers {
                    self.program.draw(
                        gl,
                        &projection,
                        (
                            layer.textures.0.tex_id(),
                            layer.textures.1.as_ref().map(GlesTexture::tex_id),
                        ),
                        layer.mesh.interleaved(),
                        (layer.span, layer.size, layer.radii, layer.smoothing),
                        (&layer.what, layer.alpha),
                        &scissors,
                    );
                }
            }
        })
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use smithay::utils::Rectangle;

    use super::lowest_first;

    #[test]
    fn a_text_passes_under_the_pictures_it_is_clear_of() {
        let rect = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
        let cover = (
            rect(6.0, 4.0, 24.0, 24.0),
            rect(20.0, 20.0, 260.0, 260.0),
            false,
        );
        let beside = (
            rect(38.0, 8.0, 90.0, 17.0),
            rect(60.0, 300.0, 180.0, 28.0),
            true,
        );
        let on_it = (
            rect(8.0, 8.0, 10.0, 10.0),
            rect(40.0, 200.0, 90.0, 20.0),
            true,
        );
        let button = (
            rect(140.0, 8.0, 16.0, 16.0),
            rect(130.0, 350.0, 40.0, 40.0),
            false,
        );
        assert_eq!(lowest_first(&[cover, beside, on_it, button]), [1, 0, 2, 3]);
        assert_eq!(lowest_first(&[beside, cover]), [0, 1]);
        assert_eq!(lowest_first(&[]), [0_usize; 0]);
    }
}
