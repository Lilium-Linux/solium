//! An HDR monitor's frame: drawn in 16-bit float in the space everything is
//! already drawn in (`curves`), then encoded for the display in one pass.
//!
//! The elements are the ones any monitor is given, drawn by smithay's own
//! damage tracker into one texture that is kept, so a frame redraws and
//! encodes only what changed (`tests::only_what_changed_is_encoded`).
//! What comes out is one opaque element as large as the monitor, which the
//! `DrmCompositor` puts in its ten-bit buffer. The pointer is in it: a
//! cursor plane would show its sRGB values as PQ.
//!
//! In the monitor's own orientation, unturned: the rotation is the
//! `DrmCompositor`'s, as for any element.

use anyhow::{Context as _, Result, anyhow};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind as _, Color32F, Offscreen as _,
            damage::OutputDamageTracker,
            element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
            gles::{
                GlesError, GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform,
                UniformValue,
            },
            utils::{CommitCounter, DamageBag, DamageSet, DamageSnapshot, OpaqueRegions},
        },
    },
    utils::{Buffer as BufferCoords, Physical, Rectangle, Scale, Size, Transform},
};

use super::curves;

/// How many frames of damage are remembered: a scanout buffer older than
/// that is encoded whole.
const REMEMBERED: usize = 8;

/// One HDR monitor's frame.
#[derive(Debug)]
pub(crate) struct Canvas {
    texture: GlesTexture,
    size: Size<i32, Physical>,
    scale: f64,
    tracker: OutputDamageTracker,
    /// Nothing in the texture can be relied on: the next frame is drawn
    /// whole.
    stale: bool,
    id: Id,
    damage: DamageBag<i32, Physical>,
    program: GlesTexProgram,
    white: f64,
}

/// A float target of `size`, and whether this renderer can draw into one.
fn target(renderer: &mut GlesRenderer, size: Size<i32, Physical>) -> Result<GlesTexture> {
    let mut texture: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr16161616f, (size.w, size.h).into())
        .context("no 16-bit float texture")?;
    drop(
        renderer
            .bind(&mut texture)
            .context("a 16-bit float texture cannot be drawn into")?,
    );
    crate::warp::release_framebuffer(renderer);
    Ok(texture)
}

impl Canvas {
    /// Everything a frame needs, made before the display is told anything,
    /// so a renderer that cannot do it leaves the monitor SDR.
    pub(crate) fn new(renderer: &mut GlesRenderer, size: Size<i32, Physical>) -> Result<Self> {
        let source = curves::encode_source();
        let program = renderer
            .compile_custom_texture_shader(&source, &crate::pass::registration(&source))
            .context("the HDR encoding shader did not compile")?;
        Ok(Self {
            texture: target(renderer, size)?,
            size,
            scale: 1.0,
            tracker: OutputDamageTracker::new(size, 1.0, Transform::Normal),
            stale: true,
            id: Id::new(),
            damage: DamageBag::new(REMEMBERED),
            program,
            white: super::SDR_WHITE,
        })
    }

    /// Trust nothing that is in the texture.
    pub(crate) fn forget(&mut self) {
        self.stale = true;
    }

    /// Draw `elements` and hand back the frame, encoded with white at
    /// `white` nits and nothing over `peak`.
    pub(crate) fn compose<E: RenderElement<GlesRenderer>>(
        &mut self,
        renderer: &mut GlesRenderer,
        elements: &[E],
        (size, scale): (Size<i32, Physical>, f64),
        backdrop: impl Into<Color32F>,
        (white, peak): (f64, f64),
    ) -> Result<Encoded> {
        if size != self.size {
            self.texture = target(renderer, size)?;
            self.size = size;
            self.scale = 0.0;
        }
        #[expect(clippy::float_cmp, reason = "the same number, or a new one")]
        if scale != self.scale {
            self.tracker = OutputDamageTracker::new(size, scale, Transform::Normal);
            self.scale = scale;
            self.stale = true;
        }
        let age = usize::from(!self.stale);
        let drawn = {
            let mut framebuffer = renderer
                .bind(&mut self.texture)
                .context("binding the HDR frame")?;
            self.tracker
                .render_output(renderer, &mut framebuffer, age, elements, backdrop)
                .map(|drawn| drawn.damage.cloned())
                .map_err(|err| anyhow!("drawing the HDR frame: {err}"))
        };
        crate::warp::release_framebuffer(renderer);
        // Half drawn, should it have failed.
        self.stale = drawn.is_err();
        if let Some(damage) = drawn? {
            self.damage.add(damage);
        }
        #[expect(clippy::float_cmp, reason = "the same number, or a new one")]
        if white != self.white {
            self.white = white;
            self.damage.add([Rectangle::from_size(size)]);
        }
        Ok(Encoded {
            id: self.id.clone(),
            damage: self.damage.snapshot(),
            texture: self.texture.clone(),
            size,
            program: self.program.clone(),
            uniforms: vec![
                Uniform::new(
                    "to_display",
                    UniformValue::Matrix3x3 {
                        matrices: vec![curves::columns(&curves::SRGB_TO_BT2020)],
                        transpose: false,
                    },
                ),
                Uniform::new("white", share(white)),
                Uniform::new("peak", share(peak)),
            ],
        })
    }
}

/// Nits as PQ counts them.
fn share(nits: f64) -> f32 {
    #[expect(clippy::cast_possible_truncation, reason = "a GL uniform")]
    let share = (nits / 10_000.0) as f32;
    share
}

/// A whole frame, encoded as it is drawn.
#[derive(Debug)]
pub(crate) struct Encoded {
    id: Id,
    damage: DamageSnapshot<i32, Physical>,
    texture: GlesTexture,
    size: Size<i32, Physical>,
    program: GlesTexProgram,
    uniforms: Vec<Uniform<'static>>,
}

impl Element for Encoded {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.damage.current_commit()
    }
    fn src(&self) -> Rectangle<f64, BufferCoords> {
        Rectangle::from_size((f64::from(self.size.w), f64::from(self.size.h)).into())
    }
    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        Rectangle::from_size(self.size)
    }
    fn damage_since(
        &self,
        _scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        self.damage
            .damage_since(commit)
            .unwrap_or_else(|| DamageSet::from_slice(&[Rectangle::from_size(self.size)]))
    }
    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::from_slice(&[Rectangle::from_size(self.size)])
    }
    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for Encoded {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        frame.render_texture_from_to(
            &self.texture,
            src,
            dst,
            damage,
            opaque_regions,
            Transform::Normal,
            1.0,
            Some(&self.program),
            &self.uniforms,
        )
    }

    /// Nothing a plane could show: the texture is not encoded.
    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

/// These need a GPU, and pass having proved nothing where there is none (the
/// gate's container); each says so.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        colour::{
            description::{Description, Named, Transfer},
            draw::tests::program,
        },
        hdr::curves::reference,
    };
    use smithay::{
        backend::renderer::{
            ExportMem as _, Frame as _, ImportMem as _, Renderer as _,
            element::solid::{SolidColorBuffer, SolidColorRenderElement},
        },
        utils::Point,
    };

    const SIDE: i32 = 8;
    const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

    fn gpu() -> Option<GlesRenderer> {
        let gpu = crate::check::render_node();
        if gpu.is_none() {
            eprintln!("no GPU here: nothing was proved");
        }
        gpu
    }

    /// One 8x8 patch a colour, left to right.
    fn patches(buffers: &[SolidColorBuffer]) -> Vec<SolidColorRenderElement> {
        buffers
            .iter()
            .zip(0..)
            .map(|(buffer, index)| {
                let at = Point::from((index * SIDE, 0));
                SolidColorRenderElement::from_buffer(buffer, at, 1.0, 1.0, Kind::Unspecified)
            })
            .collect()
    }

    fn solid(colour: [f32; 4]) -> SolidColorBuffer {
        SolidColorBuffer::new((SIDE, SIDE), colour)
    }

    /// The middle of each patch of `frame`, in ten bits, as a display
    /// would be sent it.
    fn shown(renderer: &mut GlesRenderer, frame: &Encoded) -> Vec<[u32; 3]> {
        let size = frame.size;
        let mut screen: GlesTexture = renderer
            .create_buffer(Fourcc::Abgr2101010, (size.w, size.h).into())
            .expect("a ten-bit target");
        let mut bound = renderer.bind(&mut screen).expect("binding it");
        let whole = Rectangle::from_size(size);
        {
            let mut drawing = renderer
                .render(&mut bound, size, Transform::Normal)
                .expect("a frame");
            RenderElement::<GlesRenderer>::draw(
                frame,
                &mut drawing,
                frame.src(),
                whole,
                &[whole],
                &[],
            )
            .expect("drawing it");
            let _ = drawing.finish().expect("finishing it");
        }
        let mapping = renderer
            .copy_framebuffer(
                &bound,
                Rectangle::from_size((size.w, size.h).into()),
                Fourcc::Abgr2101010,
            )
            .expect("reading it back");
        let bytes = renderer.map_texture(&mapping).expect("mapping it").to_vec();
        let row = usize::try_from(size.w * SIDE / 2).expect("small");
        let pixels: Vec<u32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| u32::from_le_bytes(*pixel))
            .collect();
        (0..usize::try_from(size.w / SIDE).expect("small"))
            .map(|patch| pixels[row + patch * 8 + 4])
            .map(|pixel| [pixel & 1023, (pixel >> 10) & 1023, (pixel >> 20) & 1023])
            .collect()
    }

    fn near(shown: [u32; 3], wanted: [f64; 3], within: f64, what: &str) {
        for (code, wanted) in shown.into_iter().zip(wanted) {
            let wanted = wanted * 1023.0;
            assert!(
                (f64::from(code) - wanted).abs() <= within,
                "{what}: {shown:?}, and {wanted:.1} was wanted"
            );
        }
    }

    #[test]
    fn a_frame_is_encoded_as_the_standards_say() {
        let Some(mut renderer) = gpu() else { return };
        // White, grey, sRGB's red, black, and light past white: 2.0 is
        // 203 * 2^2.2 nits, 933. The last is past the 1000 nit panel.
        let colours: [[f32; 4]; 6] = [
            [1.0, 1.0, 1.0, 1.0],
            [0.5, 0.5, 0.5, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0, 1.0],
            [2.0, 2.0, 2.0, 1.0],
            [3.0, 3.0, 3.0, 1.0],
        ];
        let size = Size::from((SIDE * 6, SIDE));
        let buffers = colours.map(solid);
        let mut canvas = Canvas::new(&mut renderer, size).expect("an HDR frame");
        let frame = canvas
            .compose(
                &mut renderer,
                &patches(&buffers),
                (size, 1.0),
                BLACK,
                (203.0, 1000.0),
            )
            .expect("drawing it");
        for (code, colour) in shown(&mut renderer, &frame).into_iter().zip(colours) {
            let light =
                [colour[0], colour[1], colour[2]].map(|v| reference::shown(f64::from(v)) * 203.0);
            let wanted = reference::times(&curves::SRGB_TO_BT2020, light)
                .map(|nits| reference::pq(nits.clamp(0.0, 1000.0)));
            near(code, wanted, 1.5, &format!("{colour:?}"));
        }
    }

    /// A client's surface as `colour::draw::Described` draws one.
    struct Picture {
        id: Id,
        texture: GlesTexture,
        size: Size<i32, Physical>,
        drawn: (GlesTexProgram, Vec<Uniform<'static>>),
    }

    impl Element for Picture {
        fn id(&self) -> &Id {
            &self.id
        }
        fn current_commit(&self) -> CommitCounter {
            CommitCounter::default()
        }
        fn src(&self) -> Rectangle<f64, BufferCoords> {
            Rectangle::from_size((f64::from(self.size.w), f64::from(self.size.h)).into())
        }
        fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
            Rectangle::from_size(self.size)
        }
    }

    impl RenderElement<GlesRenderer> for Picture {
        fn draw(
            &self,
            frame: &mut GlesFrame<'_, '_>,
            src: Rectangle<f64, BufferCoords>,
            dst: Rectangle<i32, Physical>,
            damage: &[Rectangle<i32, Physical>],
            opaque: &[Rectangle<i32, Physical>],
        ) -> Result<(), GlesError> {
            frame.override_default_tex_program(self.drawn.0.clone(), self.drawn.1.clone());
            let drawn = frame.render_texture_from_to(
                &self.texture,
                src,
                dst,
                damage,
                opaque,
                Transform::Normal,
                1.0,
                None,
                &[],
            );
            frame.clear_tex_program_override();
            drawn
        }
    }

    /// PQ in, PQ out: a surface described in the monitor's own terms is
    /// shown with the values it has, through both conversions.
    #[test]
    fn a_pq_surface_is_shown_at_the_light_it_asked_for() {
        let Some(mut renderer) = gpu() else { return };
        // Black, a shadow, white at 203 nits, 600 nits, a BT.2020 red.
        let codes: [[u32; 3]; 5] = [
            [0, 0, 0],
            [200, 200, 200],
            [594, 594, 594],
            [713, 713, 713],
            [500, 100, 100],
        ];
        let size = Size::from((SIDE * 5, SIDE));
        let mut bytes = Vec::new();
        for _ in 0..SIDE {
            for [r, g, b] in codes {
                for _ in 0..SIDE {
                    bytes.extend((r | (g << 10) | (b << 20) | (3 << 30)).to_le_bytes());
                }
            }
        }
        let texture = renderer
            .import_memory(&bytes, Fourcc::Abgr2101010, (size.w, size.h).into(), false)
            .expect("a ten-bit texture");
        let pq = Description::plain(Transfer::Pq, Named::Bt2020);
        let picture = Picture {
            id: Id::new(),
            texture,
            size,
            drawn: program(&mut renderer, &pq),
        };
        let mut canvas = Canvas::new(&mut renderer, size).expect("an HDR frame");
        let frame = canvas
            .compose(
                &mut renderer,
                &[picture],
                (size, 1.0),
                BLACK,
                (203.0, 10_000.0),
            )
            .expect("drawing it");
        for (code, sent) in shown(&mut renderer, &frame).into_iter().zip(codes) {
            let sent_as = sent.map(|code| f64::from(code) / 1023.0);
            near(code, sent_as, 2.5, &format!("{sent:?}"));
        }
    }

    #[test]
    fn only_what_changed_is_encoded() {
        let Some(mut renderer) = gpu() else { return };
        let size = Size::from((SIDE * 3, SIDE));
        let mut buffers = [
            [1.0, 1.0, 1.0, 1.0],
            [0.5, 0.5, 0.5, 1.0],
            [0.2, 0.2, 0.2, 1.0],
        ]
        .map(solid);
        let mut canvas = Canvas::new(&mut renderer, size).expect("an HDR frame");
        let mut draw = |canvas: &mut Canvas, buffers: &[SolidColorBuffer], white: f64| {
            canvas
                .compose(
                    &mut renderer,
                    &patches(buffers),
                    (size, 1.0),
                    BLACK,
                    (white, 1000.0),
                )
                .expect("drawing it")
        };
        let since = |frame: &Encoded, before: &Encoded| {
            frame
                .damage_since(Scale::from(1.0), Some(before.current_commit()))
                .to_vec()
        };
        let first = draw(&mut canvas, &buffers, 203.0);
        let still = draw(&mut canvas, &buffers, 203.0);
        assert!(since(&still, &first).is_empty(), "nothing moved");
        buffers[1].set_color([0.9, 0.1, 0.1, 1.0]);
        let changed = draw(&mut canvas, &buffers, 203.0);
        assert_eq!(
            since(&changed, &still),
            [Rectangle::new((SIDE, 0).into(), (SIDE, SIDE).into())]
        );
        let brighter = draw(&mut canvas, &buffers, 300.0);
        assert_eq!(since(&brighter, &changed), [Rectangle::from_size(size)]);
    }
}
