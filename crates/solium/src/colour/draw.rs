//! Drawing a described surface: its element, wrapped, through a program that
//! converts what it reads (`hdr::curves::converted`). The same on every
//! monitor and in every capture, since all of them are drawn in one space.

use smithay::{
    backend::renderer::{
        element::{Element as _, Id, Kind, RenderElement, UnderlyingStorage},
        gles::{GlesError, GlesFrame, GlesRenderer, GlesTexProgram, Uniform, UniformValue},
        utils::{CommitCounter, DamageSet, OpaqueRegions},
    },
    utils::{Buffer as BufferCoords, Physical, Rectangle, Scale, Size, Transform},
};

use super::{Colour, Description, description::Transfer};
use crate::{hdr::curves, render::Element};

/// What a described surface is drawn through: straight, and cut at its
/// client's rounded corners (`crate::clip`).
#[derive(Clone, Debug)]
pub(crate) struct Programs {
    plain: GlesTexProgram,
    clipped: GlesTexProgram,
}

impl Programs {
    pub(super) fn compile(renderer: &mut GlesRenderer) -> Result<Self, String> {
        let mut compile = |source: &str| {
            let source = curves::converted(source).ok_or("a program reads no texture")?;
            renderer
                .compile_custom_texture_shader(&source, &crate::pass::registration(&source))
                .map_err(|err| err.to_string())
        };
        Ok(Self {
            plain: compile(&curves::plain_source())?,
            clipped: compile(solium_effects::fragment::CLIPPED_SURFACE)?,
        })
    }
}

/// How one described surface is drawn.
#[derive(Clone, Debug)]
pub(crate) struct Lens {
    description: Description,
    programs: Programs,
    id: Id,
}

impl Lens {
    /// The id its element goes by: see `super::Surface::id`.
    pub(crate) const fn id(&self) -> &Id {
        &self.id
    }

    /// The program that cuts the client's corners too.
    pub(crate) const fn clipped(&self) -> &GlesTexProgram {
        &self.programs.clipped
    }

    /// What either program is told of the surface.
    pub(crate) fn uniforms(&self) -> Vec<Uniform<'static>> {
        uniforms(&self.description)
    }
}

fn uniforms(description: &Description) -> Vec<Uniform<'static>> {
    #[expect(clippy::cast_possible_truncation, reason = "GL uniforms")]
    let gain = description.gain() as f32;
    let (transfer, exponent) = match description.transfer {
        #[expect(clippy::cast_possible_truncation, reason = "a GL uniform")]
        Transfer::Power(by) => (0.0f32, (f64::from(by) / 10_000.0) as f32),
        Transfer::Pq => (1.0, 1.0),
        Transfer::Linear => (2.0, 1.0),
        Transfer::Compound => (3.0, 1.0),
    };
    vec![
        Uniform::new("transfer", transfer),
        Uniform::new("exponent", exponent),
        Uniform::new("gain", gain),
        Uniform::new(
            "to_frame",
            UniformValue::Matrix3x3 {
                matrices: vec![curves::columns(&description.into_srgb())],
                transpose: false,
            },
        ),
    ]
}

impl Colour {
    /// How the surface whose element is `id` is drawn, or `None` for one
    /// that is sRGB, which is every one while no client described any.
    pub(crate) fn lens(&self, id: &Id) -> Option<Lens> {
        if !self.in_use() {
            return None;
        }
        let programs = self.programs.as_ref()?;
        let held = self.surfaces.iter().find(|each| each.drawn_as == *id)?;
        Some(Lens {
            description: held.described?,
            programs: programs.clone(),
            id: held.id.clone(),
        })
    }

    /// `elements` with each described client's surface converted as it is
    /// drawn. The very list it was given while no client described one.
    pub(crate) fn described(&self, elements: Vec<Element>) -> Vec<Element> {
        if !self.in_use() || self.programs.is_none() {
            return elements;
        }
        elements
            .into_iter()
            .map(|element| {
                let lens = match &element {
                    Element::Window(_) | Element::Tiled(_) | Element::Window2(_) => {
                        self.lens(element.id())
                    }
                    _ => None,
                };
                match lens {
                    Some(lens) => Element::Described(Described {
                        inner: Box::new(element),
                        lens,
                    }),
                    None => element,
                }
            })
            .collect()
    }
}

/// A client's surface that said what its values are.
pub(crate) struct Described {
    inner: Box<Element>,
    lens: Lens,
}

impl std::fmt::Debug for Described {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Described")
            .field("lens", &self.lens)
            .finish_non_exhaustive()
    }
}

/// `elements`, front to back, as they can go to a monitor in HDR with
/// nothing converted: the topmost alone, when [`covers`] says its values are
/// already that monitor's. Otherwise the list, unchanged.
pub(crate) fn untouched(
    mut elements: Vec<Element>,
    size: Size<i32, Physical>,
    scale: f64,
    sdr_white: f64,
) -> Result<Element, Vec<Element>> {
    let scale = Scale::from(scale);
    let fits = match elements.first() {
        Some(Element::Described(top)) => covers(
            &top.lens.description,
            (top.inner.geometry(scale), &top.inner.opaque_regions(scale)),
            top.inner.alpha(),
            size,
            sdr_white,
        ),
        _ => false,
    };
    if !fits {
        return Err(elements);
    }
    match elements.swap_remove(0) {
        Element::Described(top) => Ok(*top.inner),
        other => Ok(other),
    }
}

/// Whether a surface on top of everything is all a monitor in HDR shows, and
/// holds what that monitor is sent, value for value.
///
/// Whatever is beneath it is not seen, and whatever is over it, a pointer
/// included, is not in the monitor's space, so then it is not on top and
/// everything is drawn. Scanned out directly or copied, its values arrive as
/// they are. `tests::only_a_matching_surface_over_the_whole_monitor_goes_unconverted`.
fn covers(
    description: &Description,
    (geometry, opaque): (Rectangle<i32, Physical>, &[Rectangle<i32, Physical>]),
    alpha: f32,
    size: Size<i32, Physical>,
    sdr_white: f64,
) -> bool {
    let whole = Rectangle::from_size(size);
    description.is_what_is_sent(sdr_white)
        && geometry == whole
        && alpha >= 1.0
        && whole.subtract_rects(opaque.iter().copied()).is_empty()
}

impl smithay::backend::renderer::element::Element for Described {
    fn id(&self) -> &Id {
        self.lens.id()
    }
    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }
    fn location(&self, scale: Scale<f64>) -> smithay::utils::Point<i32, Physical> {
        self.inner.location(scale)
    }
    fn src(&self) -> Rectangle<f64, BufferCoords> {
        self.inner.src()
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.inner.geometry(scale)
    }
    fn damage_since(
        &self,
        scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        self.inner.damage_since(scale, commit)
    }
    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.inner.opaque_regions(scale)
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl RenderElement<GlesRenderer> for Described {
    /// Through the frame's default program, which the surface's own element
    /// draws with, and which is put back whatever it answered. A single
    /// pixel's colour is drawn by no texture program and stays as it is.
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        frame.override_default_tex_program(self.lens.programs.plain.clone(), self.lens.uniforms());
        let drawn = RenderElement::<GlesRenderer>::draw(
            self.inner.as_ref(),
            frame,
            src,
            dst,
            damage,
            opaque_regions,
        );
        frame.clear_tex_program_override();
        drawn
    }

    /// Never a plane's: it would show the buffer unconverted.
    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::colour::description::Named;

    /// The uniforms and program `description` is drawn with, for the tests
    /// that draw one (`hdr::canvas::tests`).
    pub(crate) fn program(
        renderer: &mut GlesRenderer,
        description: &Description,
    ) -> (GlesTexProgram, Vec<Uniform<'static>>) {
        let programs = Programs::compile(renderer).expect("the shaders compile");
        (programs.plain, uniforms(description))
    }

    /// Every window's elements are moved several times a frame, so what
    /// describes the few is held outside them: a pointer in `Clipped`, which
    /// is all it gained, and wrappers no bigger than a plain surface.
    #[test]
    fn an_element_is_no_bigger_for_it() {
        use smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement;
        use std::mem::size_of;
        type Plain = WaylandSurfaceRenderElement<GlesRenderer>;
        struct Before {
            _inner: Plain,
            _clip: crate::clip::Clip,
            _programs: crate::pass::ClipPrograms,
        }
        assert!(size_of::<crate::clip::Clipped>() <= size_of::<Before>() + size_of::<usize>());
        assert!(size_of::<Described>() <= size_of::<Plain>());
        assert!(size_of::<crate::hdr::canvas::Encoded>() <= size_of::<Plain>());
    }

    #[test]
    fn only_a_matching_surface_over_the_whole_monitor_goes_unconverted() {
        let pq = Description::plain(Transfer::Pq, Named::Bt2020);
        let size = Size::from((1920, 1080));
        let whole = Rectangle::from_size(size);
        let part = Rectangle::new((0, 0).into(), (1920, 1000).into());
        assert!(covers(&pq, (whole, &[whole]), 1.0, size, 203.0));
        for (why, sent) in [
            (
                "another white",
                covers(&pq, (whole, &[whole]), 1.0, size, 250.0),
            ),
            (
                "sRGB",
                covers(&Description::SDR, (whole, &[whole]), 1.0, size, 203.0),
            ),
            ("a part", covers(&pq, (part, &[part]), 1.0, size, 203.0)),
            (
                "see-through in part",
                covers(&pq, (whole, &[part]), 1.0, size, 203.0),
            ),
            ("fading", covers(&pq, (whole, &[whole]), 0.5, size, 203.0)),
        ] {
            assert!(!sent, "{why}");
        }
    }
}
