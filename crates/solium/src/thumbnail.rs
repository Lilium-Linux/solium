//! A window, a monitor or a workspace, live, beneath an item of a hosted
//! scene: `Thumbnail` (`qml/thumbnail.h`).
//!
//! The picture is a capture, kept as a warp's is ([`crate::keyed`]): drawn
//! again only when what it is drawn from commits, once however many items show
//! it. It is drawn into the frame beneath the scene, through the hole its item
//! keeps there, where the item is this frame, so a window that draws costs its
//! thumbnails one capture and Qt nothing. What may be pictured, and which
//! items ask, is `state/thumbnails.rs`.

use smithay::{
    backend::renderer::{
        Texture as _,
        element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
        gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture, ffi},
        utils::{CommitCounter, OpaqueRegions},
    },
    utils::{Buffer, Logical, Physical, Rectangle, Scale, Size},
};

use crate::{
    effect::beneath::Shape,
    keyed::Capture,
    pool::{Pool, Target},
    scripted::SurfaceId,
    warp::{Mesh, PictureProgram},
};

/// What a thumbnail is a picture of.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Subject {
    /// A window, by its id, its frame with it.
    Window(u64),
    /// A monitor, by its name.
    Monitor(String),
    /// A workspace, by the id it was declared with.
    Workspace(String),
}

impl Subject {
    /// As `SoliumQmlRegion.picture` says it.
    /// `tests::a_subject_is_read_from_what_the_item_says`.
    pub(crate) fn read(said: &str) -> Option<Self> {
        let (kind, of) = said.split_once(':')?;
        match kind {
            "window" => of.parse().ok().map(Self::Window),
            "monitor" => Some(Self::Monitor(of.to_owned())),
            "workspace" => Some(Self::Workspace(of.to_owned())),
            _ => None,
        }
    }
}

/// An item that shows one: its surface, the monitor of its instance, and its
/// region's number.
pub(crate) type Shower = (SurfaceId, String, u32);

/// Every picture there is, and the id each item's is drawn under.
#[derive(Debug)]
pub(crate) struct Thumbnails<T = GlesTexture> {
    held: Vec<(Subject, Capture<Target<T>>)>,
    drawn: Vec<(Shower, Id)>,
}

impl<T> Default for Thumbnails<T> {
    fn default() -> Self {
        Self {
            held: Vec::new(),
            drawn: Vec::new(),
        }
    }
}

impl<T: Clone> Thumbnails<T> {
    /// The capture of `subject`, made when it is first asked for: never
    /// `None`, and an `Option` rather than an index that could panic.
    pub(crate) fn capture_mut(&mut self, subject: &Subject) -> Option<&mut Capture<Target<T>>> {
        let at = self.held.iter().position(|(each, _)| each == subject);
        let held = match at {
            Some(at) => self.held.get_mut(at),
            None => {
                self.held.push((subject.clone(), Capture::default()));
                self.held.last_mut()
            }
        };
        held.map(|(_, capture)| capture)
    }

    /// What `subject` was last drawn as.
    pub(crate) fn picture(&self, subject: &Subject) -> Option<&Capture<Target<T>>> {
        self.held
            .iter()
            .find(|(each, capture)| each == subject && capture.target().is_some())
            .map(|(_, capture)| capture)
    }

    /// The id an item's is drawn under, the same from frame to frame.
    pub(crate) fn id_of(&self, shower: &Shower) -> Option<Id> {
        self.drawn
            .iter()
            .find(|(each, _)| each == shower)
            .map(|(_, id)| id.clone())
    }

    /// Keep the pictures of `showing` and give the others' targets back.
    /// `tests::a_picture_nothing_shows_gives_its_target_back`.
    pub(crate) fn keep(&mut self, showing: &[(Shower, Subject)], pool: &mut Pool<T>) {
        self.held.retain_mut(|(subject, capture)| {
            let kept = showing.iter().any(|(_, each)| each == subject);
            if !kept {
                capture.release(pool);
            }
            kept
        });
        self.drawn
            .retain(|(shower, _)| showing.iter().any(|(each, _)| each == shower));
        for (shower, _) in showing {
            if !self.drawn.iter().any(|(each, _)| each == shower) {
                self.drawn.push((shower.clone(), Id::new()));
            }
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.held.is_empty() && self.drawn.is_empty()
    }
}

/// How opaque the picture is drawn beneath a scene drawn at `surface`, for an
/// item at `own` under ancestors at `inherited`, so that through its hole it
/// shows as much as an item drawn in the scene would.
///
/// The hole takes the item's share out of what the scene drew under it, and
/// what is left of that covers the picture: so the picture is drawn by that
/// much more opaque than the item is. What the scene drew there is not known
/// here. It is taken to fade as the item's ancestors do, which is a card that
/// fades with the thumbnail on it.
/// `tests::a_picture_fades_with_the_card_it_is_on`.
#[expect(clippy::cast_possible_truncation, reason = "an opacity, given to GL")]
fn weight(own: f64, inherited: f64, surface: f64) -> f32 {
    let shown = own * inherited;
    let left = 1.0 - surface * (1.0 - shown) * inherited * own;
    (surface * shown / left.max(1e-3)).clamp(0.0, 1.0) as f32
}

/// How opaque a picture is drawn, pixel by pixel.
///
/// Through a hole that takes `s` out of a card as opaque as `card`, the
/// picture shows as `s` of what is there when it is drawn `s` over what the
/// card then leaves uncovered. On an opaque card that is whole wherever the
/// hole is at all, its smoothed edge with it: any less, and a line of the
/// desktop showed round every thumbnail. A card there may be and none is known
/// of is [`weight`]'s, and the larger of the two is drawn.
/// `tests::nothing_of_the_desktop_shows_round_a_picture_on_an_opaque_card`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Share {
    weight: f32,
    /// How much of the item there is, the card's opacity, and the surface's.
    card: [f32; 3],
}

impl Share {
    /// Of an item at `own` under ancestors at `inherited`, in a scene drawn
    /// at `surface`.
    #[expect(clippy::cast_possible_truncation, reason = "opacities, given to GL")]
    pub(crate) fn of((own, inherited, surface): (f64, f64, f64), card: f64) -> Self {
        Self {
            weight: weight(own, inherited, surface),
            card: [(own * inherited) as f32, card as f32, surface as f32],
        }
    }

    /// What the program draws where `coverage` of the pixel is the item's.
    #[cfg(test)]
    fn at(self, coverage: f32) -> f32 {
        let [shown, card, surface] = self.card;
        let shown = shown * coverage;
        let on_card = surface * shown / (1.0 - surface * card * (1.0 - shown)).max(1e-3);
        (self.weight * coverage).max(on_card).clamp(0.0, 1.0)
    }

    fn numbers(self) -> [f32; 4] {
        [self.weight, self.card[0], self.card[1], self.card[2]]
    }
}

/// How many samples a picture is read with along a side that is `from` pixels
/// and is drawn over `over`: each covers two, so the whole of it counts and a
/// window drawn small does not shimmer as it moves.
/// `tests::a_picture_drawn_small_is_read_whole`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a handful of samples, given to GL"
)]
pub(crate) fn samples(from: f64, over: f64) -> f32 {
    (from / over.max(1.0) / 2.0).ceil().clamp(1.0, 8.0) as f32
}

/// The part of a picture of `from` that an item of `over` shows when the
/// picture keeps its own shape and covers the item: its corner and its size,
/// as shares of the picture. From the top, where a window has its header, and
/// of the middle across.
/// `tests::a_picture_that_covers_its_item_keeps_its_shape`.
#[expect(clippy::cast_possible_truncation, reason = "shares, given to GL")]
pub(crate) fn covering(from: (f64, f64), over: (f64, f64)) -> [f32; 4] {
    let wide = from.0 * over.1;
    let tall = from.1 * over.0;
    if wide <= 0.0 || tall <= 0.0 {
        return WHOLE;
    }
    let (across, down) = ((tall / wide).min(1.0), (wide / tall).min(1.0));
    [
        ((1.0 - across) / 2.0) as f32,
        0.0,
        across as f32,
        down as f32,
    ]
}

/// How much of a picture an item shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Showing {
    Whole,
    /// As much as [`covering`] says.
    Covering,
    /// Its corner and its size, as shares of the picture.
    Part([f32; 4]),
}

impl Showing {
    /// `part` of something of `of`, both in its logical pixels.
    /// `tests::an_item_shows_the_part_of_its_window_it_is_given`.
    #[expect(clippy::cast_possible_truncation, reason = "shares, given to GL")]
    pub(crate) fn of(
        part: Option<Rectangle<f64, Logical>>,
        of: Size<i32, Logical>,
        covers: bool,
    ) -> Self {
        match part {
            Some(part) if of.w > 0 && of.h > 0 => {
                let (w, h) = (f64::from(of.w), f64::from(of.h));
                Self::Part([
                    (part.loc.x / w) as f32,
                    (part.loc.y / h) as f32,
                    (part.size.w / w) as f32,
                    (part.size.h / h) as f32,
                ])
            }
            _ if covers => Self::Covering,
            _ => Self::Whole,
        }
    }

    fn numbers(self) -> [f32; 5] {
        match self {
            Self::Whole => [0.0; 5],
            Self::Covering => [1.0, 0.0, 0.0, 0.0, 0.0],
            Self::Part([x, y, w, h]) => [2.0, x, y, w, h],
        }
    }
}

/// All of a picture.
pub(crate) const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// What of how a picture is drawn moves its commit: where its corners are,
/// what it is cut to, and what of the capture is shown, over what.
/// `tests::a_pictures_look_moves_with_its_smoothing_alone`.
fn look_of(
    vertices: &[f32],
    shape: &Shape,
    (share, under, showing): (Share, [f32; 4], Showing),
) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for value in vertices
        .iter()
        .chain(&shape.radii)
        .chain(std::iter::once(&shape.smoothing))
        .chain(&share.numbers())
        .chain(&under)
        .chain(&showing.numbers())
    {
        value.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

/// One item's picture in a frame: the capture through the item's mesh, cut to
/// its rounded shape.
#[derive(Clone, Debug)]
pub(crate) struct Picture {
    id: Id,
    commit: CommitCounter,
    texture: GlesTexture,
    mesh: Mesh,
    shape: Shape,
    share: Share,
    under: [f32; 4],
    samples: [f32; 2],
    part: [f32; 4],
    program: PictureProgram,
    bounds: Rectangle<i32, Physical>,
}

impl Picture {
    /// `capture` under `id`, drawn as `mesh`, an item's corners in the frame's
    /// pixels, and only inside `clip`, over `under` where it is see-through.
    /// Its commit moves with the capture's and with how it is drawn.
    pub(crate) fn new(
        id: Id,
        capture: &Capture<Target<GlesTexture>>,
        (mesh, shape, clip): (Mesh, Shape, Option<Rectangle<i32, Physical>>),
        (share, under, showing): (Share, [f32; 4], Showing),
        program: PictureProgram,
    ) -> Option<Self> {
        let texture = capture.target()?.texture().clone();
        let mesh = mesh.with_room(shape.size);
        let bounds = match clip {
            Some(clip) => mesh.bounds().intersection(clip)?,
            None => mesh.bounds(),
        };
        let look = look_of(mesh.interleaved(), &shape, (share, under, showing));
        let size = texture.size();
        let (from, over) = (
            (f64::from(size.w), f64::from(size.h)),
            (f64::from(shape.size[0]), f64::from(shape.size[1])),
        );
        let part = match showing {
            Showing::Whole => WHOLE,
            Showing::Covering => covering(from, over),
            Showing::Part(part) => part,
        };
        Some(Self {
            id,
            commit: crate::effect::element::looked(capture.commit(), look),
            samples: [
                samples(from.0 * f64::from(part[2]), over.0),
                samples(from.1 * f64::from(part[3]), over.1),
            ],
            part,
            texture,
            mesh,
            shape,
            share,
            under,
            program,
            bounds,
        })
    }
}

impl Element for Picture {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size(self.texture.size().to_f64())
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.bounds
    }

    /// None: its edge is smoothed, and a window may be see-through.
    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::default()
    }

    fn alpha(&self) -> f32 {
        self.share.weight
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

#[expect(unsafe_code, reason = "it makes its GL calls itself, as the warp does")]
impl RenderElement<GlesRenderer> for Picture {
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
        let vertices = self.mesh.interleaved();
        frame.with_context(|gl| {
            let mut viewport = [0_i32; 4];
            // SAFETY: a context is current inside `with_context`; the
            // program's names and the texture were made against this
            // renderer's context, between frames.
            unsafe {
                gl.GetIntegerv(ffi::VIEWPORT, viewport.as_mut_ptr());
                let scissors: Vec<[i32; 4]> = damage
                    .iter()
                    .map(|rect| Rectangle::new(dst.loc + rect.loc, rect.size))
                    .map(|rect| crate::warp::scissor_box(&projection, viewport, rect))
                    .collect();
                self.program.draw(
                    gl,
                    &projection,
                    self.texture.tex_id(),
                    vertices,
                    (self.shape.size, self.shape.radii, self.shape.smoothing),
                    ((self.share.weight, self.share.card), self.under),
                    (self.samples, self.part),
                    &scissors,
                );
            }
        })
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        // Never a plane: it is not a rectangle.
        None
    }
}

#[cfg(test)]
mod tests {
    /// An item whose smoothing alone changes is drawn again.
    #[test]
    fn a_pictures_look_moves_with_its_smoothing_alone() {
        let shape = crate::effect::beneath::Shape::of_part((100.0, 50.0).into(), [8.0; 4]);
        let look = |smoothing| {
            let shape = crate::effect::beneath::Shape { smoothing, ..shape };
            let showing = (
                super::Share::of((1.0, 1.0, 1.0), 0.0),
                [0.0; 4],
                super::Showing::Whole,
            );
            super::look_of(&[0.0, 1.0], &shape, showing)
        };
        assert_eq!(look(0.0), look(0.0));
        assert_ne!(look(0.0), look(0.5));
    }

    use super::{Share, Subject, Thumbnails, WHOLE, covering, samples, weight};
    use crate::pool::Pool;

    #[test]
    fn a_subject_is_read_from_what_the_item_says() {
        assert_eq!(Subject::read("window:12"), Some(Subject::Window(12)));
        assert_eq!(
            Subject::read("monitor:DP-1"),
            Some(Subject::Monitor("DP-1".to_owned()))
        );
        assert_eq!(
            Subject::read("workspace:DP-1:2"),
            Some(Subject::Workspace("DP-1:2".to_owned())),
            "an id may hold a colon"
        );
        for not in ["", "window:", "window:x", "screen:1"] {
            assert_eq!(Subject::read(not), None, "{not:?}");
        }
    }

    /// **A picture fades with the card it is on**: through the hole it shows
    /// its item's share of the frame, whole at rest, nothing at 0, and half
    /// way through a fade what Qt would have drawn of an item on that card.
    #[test]
    fn a_picture_fades_with_the_card_it_is_on() {
        assert!((weight(1.0, 1.0, 1.0) - 1.0).abs() < 1e-6);
        assert!(weight(1.0, 0.0, 1.0).abs() < 1e-6);
        let faded = f64::from(weight(1.0, 0.5, 1.0));
        // The card is half there, and half of it is taken out.
        let through = 1.0 - 0.5 * 0.5;
        assert!((faded * through - 0.5).abs() < 1e-6, "{faded}");
        // The same as the whole surface fades.
        let faded = f64::from(weight(1.0, 1.0, 0.5));
        assert!((faded - 0.5).abs() < 1e-6, "{faded}");
        let mut last = 0.0;
        for step in 0..=20 {
            let now = weight(1.0, f64::from(step) / 20.0, 1.0);
            assert!(now >= last, "a fade never turns back: {now} after {last}");
            last = now;
        }
    }

    /// **A picture that covers its item keeps its shape**: it loses its
    /// sides in an item that is narrower than it, and its foot in one that is
    /// wider, and nothing in one of its own shape.
    #[test]
    fn a_picture_that_covers_its_item_keeps_its_shape() {
        assert_eq!(covering((1600.0, 800.0), (400.0, 200.0)), WHOLE);
        assert_eq!(
            covering((1600.0, 800.0), (50.0, 50.0)),
            [0.25, 0.0, 0.5, 1.0]
        );
        assert_eq!(
            covering((800.0, 800.0), (400.0, 100.0)),
            [0.0, 0.0, 1.0, 0.25]
        );
        assert_eq!(covering((800.0, 800.0), (0.0, 100.0)), WHOLE);
    }

    /// **Nothing of the desktop shows round a picture on an opaque card**:
    /// in the smoothed edge of its hole, and through an item that is itself
    /// see-through, all that is not the card's is the picture's. On no card
    /// the edge is as smooth as it was.
    #[test]
    fn nothing_of_the_desktop_shows_round_a_picture_on_an_opaque_card() {
        for (own, coverage) in [(1.0, 0.5), (1.0, 0.1), (1.0, 1.0), (0.4, 1.0), (0.4, 0.5)] {
            let drawn = Share::of((own, 1.0, 1.0), 1.0).at(coverage);
            assert!((drawn - 1.0).abs() < 1e-5, "{own} {coverage}: {drawn}");
        }
        let bare = Share::of((1.0, 1.0, 1.0), 0.0);
        assert!((bare.at(0.5) - 0.5).abs() < 1e-6 && bare.at(0.0).abs() < 1e-6);
        // Half way through a fade, as the card's own fade has it.
        let (fading, faded) = (Share::of((1.0, 0.5, 1.0), 0.5), weight(1.0, 0.5, 1.0));
        assert!((fading.at(1.0) - faded).abs() < 1e-6);
    }

    #[test]
    fn a_picture_drawn_small_is_read_whole() {
        assert!((samples(300.0, 300.0) - 1.0).abs() < f32::EPSILON);
        assert!((samples(300.0, 600.0) - 1.0).abs() < f32::EPSILON);
        assert!((samples(2400.0, 300.0) - 4.0).abs() < f32::EPSILON);
        assert!((samples(9000.0, 10.0) - 8.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_picture_nothing_shows_gives_its_target_back() {
        let mut held = Thumbnails::<u32>::default();
        let mut pool = Pool::new(0);
        let shower = (
            crate::scripted::SurfaceId::from_raw(1),
            "DP-1".to_owned(),
            3,
        );
        let showing = [(shower.clone(), Subject::Window(1))];
        assert!(held.capture_mut(&Subject::Window(1)).is_some());
        held.keep(&showing, &mut pool);
        let id = held.id_of(&shower).expect("the item has an id");
        held.keep(&showing, &mut pool);
        assert_eq!(
            held.id_of(&shower),
            Some(id),
            "the same from frame to frame"
        );
        held.keep(&[], &mut pool);
        assert!(held.is_empty());
    }

    /// **An item shows the part of its window it is given**, and one given
    /// none shows all of it or as much as covers it.
    #[test]
    fn an_item_shows_the_part_of_its_window_it_is_given() {
        use super::Showing;
        let part = smithay::utils::Rectangle::new((40.0, 300.0).into(), (200.0, 100.0).into());
        assert_eq!(
            Showing::of(Some(part), (800, 400).into(), true),
            Showing::Part([0.05, 0.75, 0.25, 0.25])
        );
        assert_eq!(
            Showing::of(None, (800, 400).into(), true),
            Showing::Covering
        );
        assert_eq!(Showing::of(None, (800, 400).into(), false), Showing::Whole);
    }
}
