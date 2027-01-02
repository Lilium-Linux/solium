//! A pane's captures, each kept in a pooled target between passes.
//!
//! Each records what it was drawn from ([`Inputs`]) and is drawn again only
//! when that differs (Ruling 9); it keeps one id for life and moves its commit
//! only when redrawn, so a capture of a still window is neither drawn nor
//! damaged. `tests::a_redrawn_capture_moves_its_commit_and_keeps_its_id`,
//! `state::tests::real_client::a_capture_whose_surface_tree_has_not_committed_is_not_drawn_again`.
//! A pane's warp carries its pane capture's id and a commit of its own, which
//! moves when that capture is redrawn and when the warp's mesh changes shape:
//! `tests::a_warp_whose_mesh_moves_inside_the_same_bounds_is_given_a_new_commit`.
//! Its popups' warp, drawn in front of it, does the same with the popups'
//! capture, apart from the pane's:
//! `tests::the_popups_warp_commits_apart_from_the_panes`.

use smithay::{
    backend::renderer::{
        element::{Element, Id},
        gles::GlesTexture,
        utils::CommitCounter,
    },
    utils::{Logical, Physical, Rectangle, Scale, Size, Transform},
};

use crate::pool::{Alloc, Pool, Target};

/// What a capture is of. Two kinds never share a texture: a pane and its
/// popups want different sizes.
/// `tests::a_capture_of_another_kind_at_the_same_size_is_stale`,
/// `tests::a_warped_pane_keeps_its_popups_capture`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The whole pane, frame included: a warp's picture.
    Pane,
    /// A warped pane's popups, drawn in front of its warp:
    /// `render::tests::a_warped_panes_popups_are_in_front_of_it`.
    Over,
    /// A pane as it was before its size changed (`offscreen::old_job`).
    Old,
    /// A monitor's xray cut, Ruling F29, held in `effect::xray::Xrays` and
    /// never by a pane: `tests::a_pane_holds_no_xray_capture`.
    Xray,
    /// A scene posed in three dimensions, held in [`Scenes`] and never by a
    /// pane: what its warp draws.
    Scene,
    /// What a thumbnail shows, held in `thumbnail::Thumbnails` and never by a
    /// pane.
    Thumbnail,
}

/// One element a capture was drawn from: what the damage tracker itself
/// compares (smithay `damage/mod.rs`), so this asks the tracker's question.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    id: Id,
    commit: CommitCounter,
    geometry: Rectangle<i32, Physical>,
    /// The source rectangle's four floats, as bits: a crop that moves by a
    /// fraction is a change.
    src: [u64; 4],
    alpha: u32,
    transform: Transform,
}

/// What a capture was drawn from: enough to know that drawing it again would
/// change no pixel. `tests::a_capture_of_another_kind_at_the_same_size_is_stale`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Inputs {
    kind: Kind,
    size: Size<i32, Physical>,
    scale: u64,
    seen: Vec<Seen>,
}

impl Inputs {
    /// The scale it was drawn at.
    pub(crate) fn scale(&self) -> f64 {
        f64::from_bits(self.scale)
    }

    pub(crate) fn of<E: Element>(
        kind: Kind,
        size: Size<i32, Physical>,
        scale: f64,
        elements: &[E],
    ) -> Self {
        let output = Scale::from(scale);
        let seen = elements
            .iter()
            .map(|element| {
                let src = element.src();
                Seen {
                    id: element.id().clone(),
                    commit: element.current_commit(),
                    geometry: element.geometry(output),
                    src: [
                        src.loc.x.to_bits(),
                        src.loc.y.to_bits(),
                        src.size.w.to_bits(),
                        src.size.h.to_bits(),
                    ],
                    alpha: element.alpha().to_bits(),
                    transform: element.transform(),
                }
            })
            .collect();
        Self {
            kind,
            size,
            scale: scale.to_bits(),
            seen,
        }
    }
}

/// One capture a pane keeps: a target, the id and commit the element drawn
/// from it carries, and what it was last drawn from.
#[derive(Debug)]
pub(crate) struct Capture<T = Target> {
    id: Id,
    commit: CommitCounter,
    target: Option<T>,
    drawn_from: Option<Inputs>,
}

impl<T> Default for Capture<T> {
    fn default() -> Self {
        Self {
            id: Id::new(),
            commit: CommitCounter::default(),
            target: None,
            drawn_from: None,
        }
    }
}

impl<T> Capture<T> {
    /// Whether drawing it now could change a pixel. `tests::a_capture_never_drawn_is_stale`.
    pub(crate) fn stale(&self, inputs: &Inputs) -> bool {
        self.target.is_none() || self.drawn_from.as_ref() != Some(inputs)
    }

    /// It was drawn into `target` from `inputs`.
    /// `tests::a_redrawn_capture_moves_its_commit_and_keeps_its_id`.
    pub(crate) fn drawn(&mut self, target: T, inputs: Inputs) {
        self.target = Some(target);
        self.drawn_from = Some(inputs);
        self.commit.increment();
    }

    pub(crate) fn id(&self) -> &Id {
        &self.id
    }

    pub(crate) fn commit(&self) -> CommitCounter {
        self.commit
    }

    /// How big what was last drawn into it is: the target's top-left corner
    /// of that size, and not the whole of one with room
    /// ([`Self::target_with_room`]).
    /// `tests::a_capture_with_room_says_how_big_its_picture_is`.
    pub(crate) fn drawn_size(&self) -> Option<Size<i32, Physical>> {
        self.drawn_from.as_ref().map(|inputs| inputs.size)
    }

    /// What it was last drawn from: the same again, and not a pixel of it is
    /// another.
    pub(crate) fn drawn_from(&self) -> Option<&Inputs> {
        self.drawn_from.as_ref()
    }

    pub(crate) fn target(&self) -> Option<&T> {
        self.target.as_ref()
    }
}

impl<T: Clone> Capture<Target<T>> {
    /// The target to draw this capture into at `size`: its own when it is that
    /// size, otherwise its own goes back to the pool and the pool's is taken.
    /// `tests::a_genie_costs_one_texture_and_not_one_a_frame`,
    /// `tests::a_resized_window_replaces_its_texture_rather_than_keeping_both`.
    pub(crate) fn target_for<A: Alloc<Tex = T>>(
        &mut self,
        pool: &mut Pool<T>,
        alloc: &mut A,
        size: Size<i32, Physical>,
    ) -> Option<Target<T>> {
        if let Some(held) = self.target.as_ref()
            && held.size() == size
        {
            return Some(held.clone());
        }
        if let Some(old) = self.target.take() {
            pool.give_back(old);
        }
        // A capture is the window's own pixels: always 8 bits a channel.
        pool.target(alloc, size, crate::pool::Format::Rgba8)
    }

    /// The target to draw this capture into at `size`, with room
    /// (`Pool::target_with_room`): its own while it has room for `size`,
    /// otherwise its own goes back to the pool and one with room is taken.
    /// Drawn into its top-left `size` corner (`pool::frame_in`) and read
    /// through that corner (`effect::run::BoxMap::corner`), so a part that
    /// changes size on every frame of a drag keeps its target (#428).
    /// `tests::a_capture_with_room_keeps_its_target_while_a_window_is_dragged_wider`.
    pub(crate) fn target_with_room<A: Alloc<Tex = T>>(
        &mut self,
        pool: &mut Pool<T>,
        alloc: &mut A,
        size: Size<i32, Physical>,
    ) -> Option<Target<T>> {
        if let Some(held) = self.target.as_ref()
            && crate::pool::has_room_for(held.size(), size)
        {
            return Some(held.clone());
        }
        if let Some(old) = self.target.take() {
            pool.give_back(old);
        }
        pool.target_with_room(alloc, size, crate::pool::Format::Rgba8)
    }

    /// Give the target back. `tests::a_pane_that_stops_warping_gives_the_texture_back`.
    pub(crate) fn release(&mut self, pool: &mut Pool<T>) {
        if let Some(target) = self.target.take() {
            pool.give_back(target);
        }
        self.drawn_from = None;
    }

    /// Said to be drawn from `inputs`, where no GPU can draw it.
    #[cfg(test)]
    pub(crate) fn say_drawn_from(&mut self, inputs: Inputs) {
        self.drawn_from = Some(inputs);
    }

    /// Whether it holds something drawn and not given back.
    #[cfg(test)]
    pub(crate) const fn holds(&self) -> bool {
        self.drawn_from.is_some()
    }
}

/// A picture kept to mix the next from: how much of it was still shown, and
/// the size it was taken at.
type Before<T> = (Capture<Target<T>>, f32, Size<i32, Logical>);

/// The same, lent, with its capture's id.
type Mixed<'a, T> = (&'a Target<T>, &'a Id, f32, Size<i32, Logical>);

/// Every capture one pane keeps, by kind, and the commit each of its warps
/// carries. Owned by the pane, as `offscreen::Scratch` was.
/// `tests::a_warped_pane_keeps_its_popups_capture`,
/// `tests::a_warp_at_rest_keeps_its_commit`.
#[derive(Debug)]
pub(crate) struct Captures<T = GlesTexture> {
    pub(crate) pane: Capture<Target<T>>,
    /// A warped pane's popups, at the rectangle they cover, kept with the
    /// pane's while they are open: `tests::a_warped_pane_keeps_its_popups_capture`,
    /// `tests::a_warped_pane_whose_popups_close_gives_their_capture_back`.
    pub(crate) over: Capture<Target<T>>,
    /// The pane as it was before its size changed, drawn once and kept while
    /// the change is crossfaded (`crate::transition::Swap`).
    pub(crate) old: Capture<Target<T>>,
    /// What a change that caught another part of the way mixes its picture
    /// from: the one before that, how much of it was still shown, and the
    /// size it was taken at.
    before: Option<Before<T>>,
    /// The slots its last capture holed, for a pane whose client has gone.
    holes: Vec<(crate::effect::plan::Owner, crate::effect::rules::Slot)>,
    /// Each warp's shape and commit: the pane's and its popups'. A warp's id
    /// is its capture's. `tests::the_popups_warp_commits_apart_from_the_panes`.
    warps: [(Option<crate::render::Shape>, CommitCounter); 2],
}

impl<T> Default for Captures<T> {
    fn default() -> Self {
        Self {
            pane: Capture::default(),
            over: Capture::default(),
            old: Capture::default(),
            before: None,
            holes: Vec::new(),
            warps: [(None, CommitCounter::default()); 2],
        }
    }
}

impl<T> Captures<T> {
    /// The commit `kind`'s warp carries this pass, the pane's or its popups':
    /// moved when its capture was redrawn or its shape changed, and only then.
    /// `tests::a_warp_at_rest_keeps_its_commit`,
    /// `tests::a_warp_whose_mesh_moves_inside_the_same_bounds_is_given_a_new_commit`,
    /// `tests::the_popups_warp_commits_apart_from_the_panes`.
    pub(crate) fn warp_commit_for(
        &mut self,
        kind: Kind,
        shape: crate::render::Shape,
        redrawn: bool,
    ) -> CommitCounter {
        let (held, commit) = &mut self.warps[usize::from(kind == Kind::Over)];
        if redrawn || *held != Some(shape) {
            commit.increment();
            *held = Some(shape);
        }
        *commit
    }
}

impl<T: Clone> Captures<T> {
    /// The pane's capture of `kind`; none of an xray, which a monitor holds
    /// (`effect::xray::Xrays`). `tests::a_pane_holds_no_xray_capture`.
    pub(crate) fn get_mut(&mut self, kind: Kind) -> Option<&mut Capture<Target<T>>> {
        match kind {
            Kind::Pane => Some(&mut self.pane),
            Kind::Over => Some(&mut self.over),
            Kind::Old => Some(&mut self.old),
            Kind::Xray | Kind::Scene | Kind::Thumbnail => None,
        }
    }

    /// Give back every capture but those of `kinds`, the ones it captures this
    /// pass: a pane that captures nothing holds nothing, and a warped pane
    /// keeps its popups' capture only while it has popups open.
    /// `tests::keep_holds_every_kind_it_is_given_and_gives_back_the_rest`,
    /// `tests::a_pane_that_stops_warping_gives_the_texture_back`,
    /// `tests::a_warped_pane_keeps_its_popups_capture`,
    /// `tests::a_warped_pane_whose_popups_close_gives_their_capture_back`.
    pub(crate) fn keep(&mut self, kinds: &[Kind], pool: &mut Pool<T>) {
        for each in [Kind::Pane, Kind::Over, Kind::Old] {
            if !kinds.contains(&each)
                && let Some(capture) = self.get_mut(each)
            {
                capture.release(pool);
            }
        }
        if !kinds.contains(&Kind::Old) {
            self.mixed(pool);
        }
    }

    /// Its size changes again `share` of the way out of the picture it had at
    /// size `was`: the next picture from before is mixed from that one.
    /// `tests::a_change_that_catches_another_keeps_its_picture_to_mix`.
    pub(crate) fn caught(&mut self, share: f32, was: Size<i32, Logical>) {
        if self.old.target.is_some() && self.before.is_none() {
            self.before = Some((std::mem::take(&mut self.old), share, was));
        }
    }

    /// The picture to mix the next one from, if any, how much of it, and the
    /// size it was taken at.
    pub(crate) fn before(&self) -> Option<Mixed<'_, T>> {
        let (capture, share, was) = self.before.as_ref()?;
        Some((capture.target()?, capture.id(), *share, *was))
    }

    /// Done with what the last was mixed from.
    pub(crate) fn mixed(&mut self, pool: &mut Pool<T>) {
        if let Some((mut capture, ..)) = self.before.take() {
            capture.release(pool);
        }
    }

    /// The slots the pane's capture holes this pass.
    pub(crate) fn holed(
        &mut self,
        holes: &[(crate::effect::plan::Owner, crate::effect::rules::Slot)],
    ) {
        self.holes.clear();
        self.holes.extend_from_slice(holes);
    }
}

/// What a pane's last capture is drawn from once its client has gone.
type Last = (
    GlesTexture,
    Id,
    Vec<(crate::effect::plan::Owner, crate::effect::rules::Slot)>,
);

impl Captures {
    /// The picture from before its size changed, once it is drawn.
    pub(crate) fn earlier(&self) -> Option<GlesTexture> {
        self.old.target().map(|target| target.texture().clone())
    }

    /// The pane's last capture, and the slots it holes.
    pub(crate) fn last_picture(&self) -> Option<Last> {
        Some((
            self.pane.target()?.texture().clone(),
            self.pane.id().clone(),
            self.holes.clone(),
        ))
    }
}

/// One scene posed in three dimensions on one monitor: its capture, and the
/// shape and commit of the warp that draws it.
#[derive(Debug)]
pub(crate) struct Scene<T = GlesTexture> {
    pub(crate) capture: Capture<Target<T>>,
    warp: (Option<crate::render::Shape>, CommitCounter),
}

impl<T> Default for Scene<T> {
    fn default() -> Self {
        Self {
            capture: Capture::default(),
            warp: (None, CommitCounter::default()),
        }
    }
}

impl<T> Scene<T> {
    /// The commit its warp carries this pass: moved when its capture was
    /// redrawn or its shape changed, and only then.
    /// `tests::a_posed_scenes_warp_keeps_its_commit_at_rest`.
    pub(crate) fn warp_commit(
        &mut self,
        shape: crate::render::Shape,
        redrawn: bool,
    ) -> CommitCounter {
        let (held, commit) = &mut self.warp;
        if redrawn || *held != Some(shape) {
            commit.increment();
            *held = Some(shape);
        }
        *commit
    }
}

/// Every scene a group poses, by the scripted surface and the monitor its
/// instance is on: drawn through a capture and a warp as a window is, since
/// a scene on the software path is pixels in memory, with no texture to bend
/// until it is drawn into one. A scene posed no longer gives its target back
/// ([`Scenes::keep`]).
#[derive(Debug)]
pub(crate) struct Scenes<T = GlesTexture> {
    held: Vec<((crate::scripted::SurfaceId, String), Scene<T>)>,
}

impl<T> Default for Scenes<T> {
    fn default() -> Self {
        Self { held: Vec::new() }
    }
}

impl<T: Clone> Scenes<T> {
    /// The capture of `id`'s instance on `monitor`, made when first asked.
    pub(crate) fn capture_mut(
        &mut self,
        id: crate::scripted::SurfaceId,
        monitor: &str,
    ) -> Option<&mut Capture<Target<T>>> {
        self.scene_mut(id, monitor).map(|scene| &mut scene.capture)
    }

    /// The scene held for `id` on `monitor`, made when first asked: never
    /// `None`, and an `Option` rather than an index that could panic.
    fn scene_mut(
        &mut self,
        id: crate::scripted::SurfaceId,
        monitor: &str,
    ) -> Option<&mut Scene<T>> {
        let found = self
            .held
            .iter()
            .position(|((each, on), _)| *each == id && on == monitor);
        let held = match found {
            Some(at) => self.held.get_mut(at),
            None => {
                self.held.push(((id, monitor.to_owned()), Scene::default()));
                self.held.last_mut()
            }
        };
        held.map(|(_, scene)| scene)
    }

    /// The commit the warp of `id` on `monitor` carries this pass: moved
    /// when its capture was redrawn or its shape changed, and only then, as
    /// a window's warp is ([`Captures::warp_commit_for`]).
    /// `tests::a_posed_scenes_warp_keeps_its_commit_at_rest`.
    pub(crate) fn warp_commit(
        &mut self,
        id: crate::scripted::SurfaceId,
        monitor: &str,
        shape: crate::render::Shape,
        redrawn: bool,
    ) -> CommitCounter {
        self.scene_mut(id, monitor)
            .map(|scene| scene.warp_commit(shape, redrawn))
            .unwrap_or_default()
    }

    /// Give back every scene's target but those posed this pass.
    /// `tests::a_scene_posed_no_longer_gives_its_target_back`.
    pub(crate) fn keep(
        &mut self,
        posed: &[(crate::scripted::SurfaceId, String)],
        pool: &mut Pool<T>,
    ) {
        self.held.retain_mut(|(key, scene)| {
            let kept = posed.contains(key);
            if !kept {
                scene.capture.release(pool);
            }
            kept
        });
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use smithay::backend::renderer::element::solid::SolidColorRenderElement;
    use smithay::utils::{Physical, Size};

    use super::{Capture, Captures, Inputs, Kind};
    use crate::pool::{Alloc, Pool};

    fn nothing(kind: Kind) -> Inputs {
        Inputs::of::<SolidColorRenderElement>(kind, size(1150, 850), 1.0, &[])
    }

    /// The kind is in the key: a pane's capture and its popups' at the same
    /// size do not reuse each other's picture.
    #[test]
    fn a_capture_of_another_kind_at_the_same_size_is_stale() {
        let mut capture = Capture::<u32>::default();
        capture.drawn(1, nothing(Kind::Pane));
        assert!(!capture.stale(&nothing(Kind::Pane)));
        assert!(capture.stale(&nothing(Kind::Over)));
    }

    /// **A redrawn capture moves its commit and keeps its id**, which is what
    /// lets the damage tracker skip one that did not change.
    #[test]
    fn a_redrawn_capture_moves_its_commit_and_keeps_its_id() {
        let mut capture = Capture::<u32>::default();
        let (id, before) = (capture.id().clone(), capture.commit());
        capture.drawn(1, nothing(Kind::Pane));
        assert_eq!(capture.id(), &id);
        assert_ne!(capture.commit(), before);
    }

    /// A capture with nothing in it is stale, whatever it is asked.
    #[test]
    fn a_capture_never_drawn_is_stale() {
        assert!(Capture::<u32>::default().stale(&nothing(Kind::Pane)));
    }

    /// **A pane holds no xray capture**: a monitor's cuts are held in
    /// `effect::xray::Xrays`, so a pane asked for one answers none, and an
    /// xray's key is never a pane's.
    #[test]
    fn a_pane_holds_no_xray_capture() {
        let mut captures = Captures::<u32>::default();
        assert!(captures.get_mut(Kind::Xray).is_none());
        assert!(captures.get_mut(Kind::Pane).is_some());
        let mut capture = Capture::<u32>::default();
        capture.drawn(1, nothing(Kind::Pane));
        assert!(capture.stale(&nothing(Kind::Xray)));
    }

    fn shape(turn: f32) -> crate::render::Shape {
        let frame = crate::present::Frame {
            matrix: crate::mat4::Mat4::rotate_z(turn),
            ..crate::present::Frame::real(smithay::utils::Rectangle::new(
                (100, 100).into(),
                (400, 400).into(),
            ))
        };
        crate::render::Shape::of(&frame, None, 1.0)
    }

    /// **A warp whose mesh moves inside the same bounds is given a new
    /// commit**: a square turned a quarter has the same box and another mesh.
    #[test]
    fn a_warp_whose_mesh_moves_inside_the_same_bounds_is_given_a_new_commit() {
        let mut captures = Captures::<u32>::default();
        let first = captures.warp_commit_for(Kind::Pane, shape(0.0), false);
        let turned =
            captures.warp_commit_for(Kind::Pane, shape(std::f32::consts::FRAC_PI_2), false);
        assert_ne!(first, turned);
    }

    /// A warp at rest keeps its commit, and one whose capture was redrawn does not.
    #[test]
    fn a_warp_at_rest_keeps_its_commit() {
        let mut captures = Captures::<u32>::default();
        let first = captures.warp_commit_for(Kind::Pane, shape(0.3), false);
        assert_eq!(
            captures.warp_commit_for(Kind::Pane, shape(0.3), false),
            first
        );
        assert_ne!(
            captures.warp_commit_for(Kind::Pane, shape(0.3), true),
            first
        );
    }

    /// The popups' warp has a commit of its own: a menu that commits does not
    /// make the window under it redraw, nor the other way round.
    #[test]
    fn the_popups_warp_commits_apart_from_the_panes() {
        let mut captures = Captures::<u32>::default();
        let pane = captures.warp_commit_for(Kind::Pane, shape(0.3), false);
        let _over = captures.warp_commit_for(Kind::Over, shape(0.3), true);
        assert_eq!(
            captures.warp_commit_for(Kind::Pane, shape(0.3), false),
            pane
        );
    }

    /// **A pixels-only warp moves its commit with progress**: two `Shape`s
    /// with the same mesh and different progress give different commits.
    /// Against Phase 0 Task 18's `Shape`, this fails: a burn would freeze on
    /// its first frame.
    #[test]
    fn a_pixels_only_warp_moves_its_commit_with_progress() {
        let mut captures = Captures::<u32>::default();
        let still = |progress: f32| {
            let frame = crate::present::Frame::real(smithay::utils::Rectangle::new(
                (100, 100).into(),
                (400, 400).into(),
            ));
            crate::render::Shape::of(&frame, None, 1.0).with_pixels(
                crate::effect::gl::PixelUniforms {
                    scale: 1.0,
                    progress,
                    ..Default::default()
                },
            )
        };
        let first = captures.warp_commit_for(crate::keyed::Kind::Pane, still(0.2), false);
        let second = captures.warp_commit_for(crate::keyed::Kind::Pane, still(0.3), false);
        assert_ne!(first, second);
    }

    /// A GBM buffer freed when its last handle goes, as `offscreen`'s tests
    /// modelled it: a `GlesTexture` is an `Arc`, and the memory comes back
    /// when every handle is gone.
    struct Buffer(Rc<Cell<u32>>);
    impl Drop for Buffer {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    impl std::fmt::Debug for Buffer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Buffer")
        }
    }
    /// A handle on one. Cloning is a refcount, exactly as `GlesTexture`'s is.
    #[derive(Clone, Debug)]
    struct Handle(
        #[expect(dead_code, reason = "held only for its drop, which counts the free")] Rc<Buffer>,
    );

    /// An allocator that counts what it makes and whose buffers count their frees.
    #[derive(Debug)]
    struct Counting {
        made: u32,
        freed: Rc<Cell<u32>>,
    }
    impl Alloc for Counting {
        type Tex = Handle;
        fn make(
            &mut self,
            _size: Size<i32, Physical>,
            _format: crate::pool::Format,
        ) -> Option<Handle> {
            self.made += 1;
            Some(Handle(Rc::new(Buffer(Rc::clone(&self.freed)))))
        }
        fn fbo(&mut self, _texture: &Handle) -> Option<u32> {
            Some(self.made)
        }
    }

    fn counting() -> Counting {
        Counting {
            made: 0,
            freed: Rc::new(Cell::new(0)),
        }
    }

    fn size(w: i32, h: i32) -> Size<i32, Physical> {
        (w, h).into()
    }

    /// **A genie costs one texture, not one a frame.**
    ///
    /// The defect this exists for. `render::prepare` captures each warped pane
    /// once a frame, and the capture once called `create_buffer` every time,
    /// unconditionally — forty lines above a comment saying that allocating a
    /// texture per frame is hundreds of megabytes a second, which was written
    /// about `offscreen::Screens` and never applied to the window path beside
    /// it. At the 3.9 MB of an ordinary 1150x850 window, a 60-frame genie was
    /// 234 MB of GBM churned for one animation of one window, and every mode
    /// that deforms windows deforms *every* window on screen.
    ///
    /// A warped window holds still long enough for its target to be reused
    /// because the size a capture asks for is the window's own
    /// (`offscreen::pixels`), never anything the warp does: a transform is
    /// applied to the texture afterwards, by `warp::mesh_part`, and
    /// `present.rs`'s first rule is that it never changes the geometry the
    /// texture is sized from. So sixty frames ask for one size, and get one
    /// target.
    ///
    /// Arithmetic, and it needs neither Qt nor a GPU — which is the only
    /// reason there is any coverage of this at all. `cargo test` runs in a
    /// container with no render node, so no test can hold a real
    /// `GlesTexture`.
    #[test]
    fn a_genie_costs_one_texture_and_not_one_a_frame() {
        let (mut captures, mut pool, mut alloc) = (
            Captures::<Handle>::default(),
            Pool::new(64 << 20),
            counting(),
        );
        for _ in 0..60 {
            let target = captures
                .get_mut(Kind::Pane)
                .expect("a pane's capture")
                .target_for(&mut pool, &mut alloc, size(1150, 850))
                .expect("a target");
            captures
                .get_mut(Kind::Pane)
                .expect("a pane's capture")
                .drawn(target, nothing(Kind::Pane));
        }
        assert_eq!(
            alloc.made, 1,
            "sixty frames of one window made {} textures",
            alloc.made
        );
    }

    /// **A capture with room keeps its target while a window is dragged
    /// wider** (#428): a slot's self input widened a pixel a frame from 1150
    /// to 1300 makes three targets (at 1152, 1280 and 1408 wide: the first,
    /// and one at each step it grows past), where one made at exactly each
    /// size made 151.
    #[test]
    fn a_capture_with_room_keeps_its_target_while_a_window_is_dragged_wider() {
        let (mut capture, mut pool, mut alloc) = (
            Capture::<crate::pool::Target<Handle>>::default(),
            Pool::new(64 << 20),
            counting(),
        );
        for width in 1150..=1300 {
            let target = capture
                .target_with_room(&mut pool, &mut alloc, size(width, 850))
                .expect("a target");
            assert!(target.size().w >= width, "a target with room for {width}");
            capture.drawn(target, nothing(Kind::Pane));
        }
        assert_eq!(alloc.made, 3, "one target a step, not one a frame");
    }

    /// **What is read back out of a target with room is the picture, not the
    /// room**: a slot crossfading with its part's own pixels read the whole
    /// target, and drew a 193 by 64 icon small in its own corner for as long
    /// as the fade took (`render::part_picture`).
    #[test]
    fn a_capture_with_room_says_how_big_its_picture_is() {
        let (mut capture, mut pool, mut alloc) = (
            Capture::<crate::pool::Target<Handle>>::default(),
            Pool::new(64 << 20),
            counting(),
        );
        assert_eq!(capture.drawn_size(), None, "nothing drawn yet");
        let target = capture
            .target_with_room(&mut pool, &mut alloc, size(193, 64))
            .expect("a target");
        let whole = target.size();
        let inputs = Inputs {
            size: size(193, 64),
            ..nothing(Kind::Pane)
        };
        capture.drawn(target, inputs);
        assert!(whole.w > 193, "the premise: a target with room, {whole:?}");
        assert_eq!(capture.drawn_size(), Some(size(193, 64)));
    }

    /// A window that changes size gives its old target back and holds one.
    #[test]
    fn a_resized_window_replaces_its_texture_rather_than_keeping_both() {
        let (mut captures, mut pool, mut alloc) =
            (Captures::<Handle>::default(), Pool::new(0), counting());
        let first = captures
            .get_mut(Kind::Pane)
            .expect("a pane's capture")
            .target_for(&mut pool, &mut alloc, size(1150, 850))
            .expect("a target");
        captures
            .get_mut(Kind::Pane)
            .expect("a pane's capture")
            .drawn(first, nothing(Kind::Pane));
        let second = captures
            .get_mut(Kind::Pane)
            .expect("a pane's capture")
            .target_for(&mut pool, &mut alloc, size(1200, 850))
            .expect("a target");
        captures
            .get_mut(Kind::Pane)
            .expect("a pane's capture")
            .drawn(second, nothing(Kind::Pane));
        assert_eq!(
            alloc.freed.get(),
            1,
            "with no budget the old one is freed, not kept beside the new"
        );
    }

    /// **A posed scene's warp keeps its commit at rest**, moves it when the
    /// pose moves or its capture is redrawn, and two scenes, or one scene on
    /// two monitors, commit apart.
    #[test]
    fn a_posed_scenes_warp_keeps_its_commit_at_rest() {
        let mut scenes = super::Scenes::<u32>::default();
        let wall = crate::scripted::SurfaceId::from_raw(4);
        let floor = crate::scripted::SurfaceId::from_raw(5);
        let first = scenes.warp_commit(wall, "DP-1", shape(0.3), false);
        assert_eq!(scenes.warp_commit(wall, "DP-1", shape(0.3), false), first);
        let floor_first = scenes.warp_commit(floor, "DP-1", shape(0.3), false);
        let other_monitor = scenes.warp_commit(wall, "DP-2", shape(0.3), false);
        assert_eq!(scenes.warp_commit(wall, "DP-1", shape(0.3), false), first);
        let turned = scenes.warp_commit(wall, "DP-1", shape(0.4), false);
        assert_ne!(turned, first);
        assert_ne!(scenes.warp_commit(wall, "DP-1", shape(0.4), true), turned);
        assert_eq!(
            scenes.warp_commit(floor, "DP-1", shape(0.3), false),
            floor_first
        );
        assert_eq!(
            scenes.warp_commit(wall, "DP-2", shape(0.3), false),
            other_monitor
        );
    }

    /// **A scene posed no longer gives its target back**, and one still
    /// posed keeps its own.
    #[test]
    fn a_scene_posed_no_longer_gives_its_target_back() {
        let (mut scenes, mut pool, mut alloc) =
            (super::Scenes::<Handle>::default(), Pool::new(0), counting());
        let (wall, floor) = (
            crate::scripted::SurfaceId::from_raw(4),
            crate::scripted::SurfaceId::from_raw(5),
        );
        for id in [wall, floor] {
            let capture = scenes.capture_mut(id, "DP-1").expect("a scene's capture");
            let target = capture
                .target_for(&mut pool, &mut alloc, size(800, 600))
                .expect("a target");
            capture.drawn(target, nothing(Kind::Scene));
        }
        scenes.keep(&[(floor, "DP-1".to_owned())], &mut pool);
        assert_eq!(alloc.freed.get(), 1, "the wall's target, and only it");
        assert!(
            scenes
                .capture_mut(floor, "DP-1")
                .expect("a scene's capture")
                .target()
                .is_some()
        );
        assert!(
            scenes
                .capture_mut(wall, "DP-1")
                .expect("a scene's capture")
                .target()
                .is_none(),
            "asked again, it is a new capture with nothing drawn"
        );
    }

    /// A pane that stops warping gives its texture back.
    #[test]
    fn a_pane_that_stops_warping_gives_the_texture_back() {
        let (mut captures, mut pool, mut alloc) =
            (Captures::<Handle>::default(), Pool::new(0), counting());
        let target = captures
            .get_mut(Kind::Pane)
            .expect("a pane's capture")
            .target_for(&mut pool, &mut alloc, size(1150, 850))
            .expect("a target");
        captures
            .get_mut(Kind::Pane)
            .expect("a pane's capture")
            .drawn(target, nothing(Kind::Pane));
        captures.keep(&[], &mut pool);
        assert_eq!(alloc.freed.get(), 1);
        assert!(
            captures
                .get_mut(Kind::Pane)
                .expect("a pane's capture")
                .target()
                .is_none()
        );
    }

    /// **A window both warped and self-ruled keeps both captures**: `keep`
    /// with a set, every kind in it held and the rest given back.
    #[test]
    fn keep_holds_every_kind_it_is_given_and_gives_back_the_rest() {
        let (mut captures, mut pool, mut alloc) = (
            Captures::<Handle>::default(),
            Pool::new(64 << 20),
            counting(),
        );
        for kind in [Kind::Pane, Kind::Over] {
            let target = captures
                .get_mut(kind)
                .expect("a pane's capture")
                .target_for(&mut pool, &mut alloc, size(8, 8))
                .expect("a target");
            captures
                .get_mut(kind)
                .expect("a pane's capture")
                .drawn(target, nothing(kind));
        }
        captures.keep(&[Kind::Pane, Kind::Over], &mut pool);
        assert!(captures.pane.target().is_some() && captures.over.target().is_some());
        captures.keep(&[Kind::Pane], &mut pool);
        assert!(captures.pane.target().is_some() && captures.over.target().is_none());
    }

    /// **A change that catches another keeps its picture to mix** the next
    /// one from: the picture from before, drawn, is put aside with how much
    /// of it was shown, a third change before that is drawn mixes from the
    /// same one, and both targets are given back once nothing is crossfaded.
    #[test]
    fn a_change_that_catches_another_keeps_its_picture_to_mix() {
        let (mut captures, mut pool, mut alloc) =
            (Captures::<Handle>::default(), Pool::new(0), counting());
        captures.caught(0.5, (400, 300).into());
        assert!(captures.before().is_none(), "nothing was drawn to keep");
        let target = captures
            .old
            .target_for(&mut pool, &mut alloc, size(400, 300))
            .expect("a target");
        captures.old.drawn(target, nothing(Kind::Old));
        captures.caught(0.5, (400, 300).into());
        captures.caught(0.9, (10, 10).into());
        let (_, _, share, was) = captures.before().expect("kept to mix from");
        assert_eq!((share, was), (0.5, (400, 300).into()));
        assert!(captures.old.target().is_none(), "the next has its own");
        let target = captures
            .old
            .target_for(&mut pool, &mut alloc, size(500, 300))
            .expect("a target");
        captures.old.drawn(target, nothing(Kind::Old));
        captures.keep(&[Kind::Pane, Kind::Old], &mut pool);
        assert!(captures.before().is_some() && captures.old.target().is_some());
        captures.keep(&[Kind::Pane], &mut pool);
        assert!(captures.before().is_none() && captures.old.target().is_none());
        assert_eq!(alloc.freed.get(), 2);
    }

    /// A warped pane with popups open keeps their capture with its own, and
    /// gives it back with the rest when it stops warping.
    #[test]
    fn a_warped_pane_keeps_its_popups_capture() {
        let (mut captures, mut pool, mut alloc) =
            (Captures::<Handle>::default(), Pool::new(0), counting());
        for kind in [Kind::Pane, Kind::Over] {
            let target = captures
                .get_mut(kind)
                .expect("a pane's capture")
                .target_for(&mut pool, &mut alloc, size(400, 300))
                .expect("a target");
            captures
                .get_mut(kind)
                .expect("a pane's capture")
                .drawn(target, nothing(kind));
        }
        captures.keep(&[Kind::Pane, Kind::Over], &mut pool);
        assert!(
            captures
                .get_mut(Kind::Over)
                .expect("a pane's capture")
                .target()
                .is_some(),
            "a warped pane let its popups' capture go"
        );
        captures.keep(&[], &mut pool);
        assert!(
            captures
                .get_mut(Kind::Over)
                .expect("a pane's capture")
                .target()
                .is_none()
        );
        assert_eq!(alloc.freed.get(), 2);
    }

    /// **A warped pane whose popups close gives their capture back**: it holds
    /// only what it captured this pass, so a menu closed during a flight does
    /// not keep its texture for as long as the window goes on warping.
    #[test]
    fn a_warped_pane_whose_popups_close_gives_their_capture_back() {
        let (mut captures, mut pool, mut alloc) =
            (Captures::<Handle>::default(), Pool::new(0), counting());
        for kind in [Kind::Pane, Kind::Over] {
            let target = captures
                .get_mut(kind)
                .expect("a pane's capture")
                .target_for(&mut pool, &mut alloc, size(400, 300))
                .expect("a target");
            captures
                .get_mut(kind)
                .expect("a pane's capture")
                .drawn(target, nothing(kind));
        }
        captures.keep(&[Kind::Pane], &mut pool);
        assert!(
            captures
                .get_mut(Kind::Over)
                .expect("a pane's capture")
                .target()
                .is_none(),
            "the menu closed and the pane kept its capture"
        );
        assert!(
            captures
                .get_mut(Kind::Pane)
                .expect("a pane's capture")
                .target()
                .is_some()
        );
        assert_eq!(alloc.freed.get(), 1);
    }
}
