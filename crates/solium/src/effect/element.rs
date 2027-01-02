//! An effect's result in its slot: a texture over its padded box, cut by the
//! part's mask through `fragment::MASKED_TEXTURE` (\[16\] §2's last stage).
//!
//! `pass::Rounded` generalised (deleted by Phase 0 Task 23b). The program and
//! its uniforms are scoped to the one `render_texture_from_to` call, not set
//! as the frame's override, for the reason that element gave: an override
//! would reach every texture drawn after it in the frame.
//!
//! Smithay and `solium_effects` only, so `dev/wirecheck` includes this file
//! by `#[path]` and its case 12h draws this element on the GPU: the uniforms
//! `draw` hands the program, which no unit test can see drawn.

use smithay::backend::renderer::{
    Texture as _,
    element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
    gles::{GlesError, GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform},
    utils::{CommitCounter, OpaqueRegions},
};
use smithay::utils::{Buffer, Physical, Rectangle, Scale, Transform};
use solium_effects::fragment::{
    Corners, MASK_RADII_UNIFORM, MASK_RECT_UNIFORM, MASK_SIZE_UNIFORM, MASK_SMOOTHING_UNIFORM,
};

/// Where and how a result is placed: its padded box on the output, the
/// part's mask in that box's physical pixels from its corner, the part's
/// alpha, and the part of the texture drawn (`crop`, in its pixels; `None`
/// draws it whole). `tests::the_mask_is_measured_in_the_placements_own_pixels`,
/// `tests::a_cropped_placement_draws_only_its_crop`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placement {
    pub(crate) dst: Rectangle<i32, Physical>,
    pub(crate) mask: Option<(Rectangle<f64, Physical>, Corners)>,
    pub(crate) alpha: f32,
    pub(crate) crop: Option<Rectangle<f64, Buffer>>,
    /// How far the mask's corners ease into its sides (`Solium.smoothing`).
    pub(crate) smoothing: f32,
}

impl Placement {
    /// The whole texture at `dst`, cut by `mask`, at `alpha`.
    /// `tests::a_cropped_placement_draws_only_its_crop`.
    pub(crate) fn of(
        dst: Rectangle<i32, Physical>,
        mask: Option<(Rectangle<f64, Physical>, Corners)>,
        alpha: f32,
    ) -> Self {
        Self {
            dst,
            mask,
            alpha,
            crop: None,
            smoothing: 0.0,
        }
    }

    /// The same placement drawing only `crop` of its texture: a memo,
    /// cropped to one part's padded box (`render::run_slots`).
    /// `tests::a_cropped_placement_draws_only_its_crop`.
    pub(crate) fn cropped(self, crop: Rectangle<f64, Buffer>) -> Self {
        Self {
            crop: Some(crop),
            ..self
        }
    }

    /// The same result, its crop kept, at `dst`, cut by `mask`, at `alpha`:
    /// which part of the texture is the result is the result's own.
    /// `tests::a_cropped_result_placed_again_keeps_its_crop`.
    pub(crate) fn at(
        self,
        dst: Rectangle<i32, Physical>,
        mask: Option<(Rectangle<f64, Physical>, Corners)>,
        alpha: f32,
    ) -> Self {
        Self {
            dst,
            mask,
            alpha,
            ..self
        }
    }
}

/// What of a `size` texture a placement draws: its crop, or the whole
/// texture. `tests::a_cropped_placement_draws_only_its_crop`.
pub(crate) fn src_of(placement: Placement, size: (i32, i32)) -> Rectangle<f64, Buffer> {
    placement
        .crop
        .unwrap_or_else(|| Rectangle::from_size((f64::from(size.0), f64::from(size.1)).into()))
}

/// The `size` top-left corner of a texture, as a crop.
/// `tests::a_result_in_its_whole_texture_is_not_cropped`.
pub(crate) fn corner_crop(size: (u32, u32)) -> Rectangle<f64, Buffer> {
    Rectangle::from_size((f64::from(size.0), f64::from(size.1)).into())
}

/// The commit after this placement: moved when the chain re-ran or the
/// placement differs.
/// `tests::an_output_keeps_its_id_and_moves_its_commit_only_when_rerun_or_moved`.
pub(crate) fn commit_for(
    commit: &mut CommitCounter,
    was: Option<Placement>,
    now: Placement,
    rerun: bool,
) -> CommitCounter {
    if rerun || was != Some(now) {
        commit.increment();
    }
    *commit
}

/// What of a `shape`, a rounded rectangle in a box's pixels from its corner,
/// hides everything under it: three bands, the sides' whole height between
/// the corners' arcs and the two between the arcs themselves, each a pixel
/// inside the outline, whose own pixels are antialiased. So no pixel a
/// corner cuts, or an edge softens, is ever claimed.
/// `tests::a_rounded_shape_hides_what_is_well_inside_it`.
pub(crate) fn inside(
    (rect, radii): (Rectangle<f64, Physical>, Corners),
) -> Vec<Rectangle<i32, Physical>> {
    let (left, top) = (rect.loc.x.ceil() + 1.0, rect.loc.y.ceil() + 1.0);
    let right = (rect.loc.x + rect.size.w).floor() - 1.0;
    let bottom = (rect.loc.y + rect.size.h).floor() - 1.0;
    let over = radii.top_left.max(radii.top_right).max(0.0).ceil();
    let under = radii.bottom_left.max(radii.bottom_right).max(0.0).ceil();
    let band = |x0: f64, y0: f64, x1: f64, y1: f64| {
        (x1 > x0 && y1 > y0).then(|| {
            Rectangle::<f64, Physical>::new((x0, y0).into(), (x1 - x0, y1 - y0).into())
                .to_i32_round()
        })
    };
    let (upper, lower) = (top + over, bottom - under);
    if upper >= lower {
        return Vec::new();
    }
    [
        band(left, upper, right, lower),
        band(left + over, top, right - over, upper),
        band(left + under, lower, right - under, bottom),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// How far from its corners a shape whose `radii` ease into the sides by
/// `smoothing` is not straight: `1 + smoothing` radii, or less where a side
/// has no room, so no more than this is claimed beside them.
/// `tests::nothing_an_eased_corner_cuts_away_is_claimed`.
fn eased(radii: Corners, smoothing: f32) -> Corners {
    let reach = 1.0 + f64::from(smoothing);
    Corners {
        top_left: radii.top_left * reach,
        top_right: radii.top_right * reach,
        bottom_left: radii.bottom_left * reach,
        bottom_right: radii.bottom_right * reach,
    }
}

/// `MASKED_TEXTURE`'s three uniforms, as `draw` hands them over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MaskUniforms {
    pub(crate) rect: [f32; 4],
    /// `(tl, tr, bl, br)`, `Corners`' order and the order the program picks.
    pub(crate) radii: [f32; 4],
    pub(crate) size: [f32; 2],
    pub(crate) smoothing: f32,
}

/// The masked program's uniforms for a placement of a `texture`-sized
/// result, measured in the placement's box and not in the result's own
/// pixels, so a result drawn over a box of another size is cut where the
/// placement says; `None` with no mask, drawn by smithay's own texture
/// program. The program finds a pixel at `v_coords * mask_size -
/// mask_rect.xy`, and smithay gives the box's pixel `p` the coordinate
/// `(src.loc + p * src.size / dst) / texture`: with the whole texture as
/// `src`, `mask_size` is the box's size; through a crop, the texture's size
/// and the mask's corner are scaled by `dst / crop.size` and the corner
/// moved by the crop's, so `p` still lands at `p - mask.loc`.
/// `tests::the_mask_is_measured_in_the_placements_own_pixels`,
/// `tests::through_a_crop_the_mask_stays_in_the_placements_own_pixels`,
/// `tests::with_no_mask_the_result_is_drawn_whole` and wirecheck's case 12h.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a mask in a box's pixels, as the f32 the uniforms take"
)]
pub(crate) fn mask_uniforms(placement: Placement, texture: (i32, i32)) -> Option<MaskUniforms> {
    let (rect, radii) = placement.mask?;
    let dst = (
        f64::from(placement.dst.size.w),
        f64::from(placement.dst.size.h),
    );
    let (size, shift) = match placement.crop {
        None => (dst, (0.0, 0.0)),
        Some(crop) => (
            (
                f64::from(texture.0) * dst.0 / crop.size.w,
                f64::from(texture.1) * dst.1 / crop.size.h,
            ),
            (
                crop.loc.x * dst.0 / crop.size.w,
                crop.loc.y * dst.1 / crop.size.h,
            ),
        ),
    };
    Some(MaskUniforms {
        rect: [
            (rect.loc.x + shift.0) as f32,
            (rect.loc.y + shift.1) as f32,
            rect.size.w as f32,
            rect.size.h as f32,
        ],
        radii: [
            radii.top_left as f32,
            radii.top_right as f32,
            radii.bottom_left as f32,
            radii.bottom_right as f32,
        ],
        size: [size.0 as f32, size.1 as f32],
        smoothing: placement.smoothing,
    })
}

/// Whether the result of an effect that moves on its own (#210) has been
/// drawn since it was last run. An element the damage tracker finds hidden,
/// or on no monitor, is not drawn, so its effect is not run again and asks
/// for no frame; drawn, it asks for the next (`any`, which the state reads
/// once the frame is up, `Solium::follow_moving_effects`).
/// `region_tests::a_moving_effect_is_due_once_for_each_time_it_was_drawn`.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    slot: std::sync::Arc<std::sync::atomic::AtomicBool>,
    any: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Seen {
    pub(crate) fn new(any: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self {
            slot: std::sync::Arc::default(),
            any,
        }
    }

    pub(crate) fn mark(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        self.slot.store(true, Relaxed);
        self.any.store(true, Relaxed);
    }

    /// Whether it was drawn since this was last asked. Spends the answer.
    pub(crate) fn take(&self) -> bool {
        self.slot.swap(false, std::sync::atomic::Ordering::Relaxed)
    }
}

/// Every [`Seen`] one drawn element stands for: its own effect's, and those of
/// the effects inside the capture it is drawn from. An effect drawn into a
/// capture is seen when the capture is, and not as it is drawn into it: a
/// covered window whose picture was taken again for an effect inside it would
/// otherwise ask for every frame itself, for ever.
/// `region_tests::what_is_inside_a_capture_is_seen_only_when_the_capture_is`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Watch(Vec<Seen>);

impl Watch {
    /// Everything `other` stands for as well.
    pub(crate) fn add(&mut self, other: impl IntoIterator<Item = Seen>) {
        self.0.extend(other);
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn mark(&self) {
        for seen in &self.0 {
            seen.mark();
        }
    }

    /// What it stands for, which it no longer does: taken from an element
    /// that is drawn into a capture, for whatever draws the capture.
    pub(crate) fn take(&mut self) -> Self {
        std::mem::take(self)
    }
}

impl IntoIterator for Watch {
    type Item = Seen;
    type IntoIter = std::vec::IntoIter<Seen>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// A result texture placed in its slot, drawn through the masked program.
#[derive(Clone, Debug)]
pub(crate) struct EffectElement {
    id: Id,
    commit: CommitCounter,
    texture: GlesTexture,
    program: GlesTexProgram,
    placement: Placement,
    /// Where it is drawn at all, when its rule's `mask = "region"` says so
    /// (#78): the rectangles of the region its surface's client asked to be
    /// blurred, in `dst`'s physical pixels from its corner. `None` draws it
    /// wherever its mask lets it.
    region: Option<std::sync::Arc<[Rectangle<i32, Physical>]>>,
    /// Where it hides what is under it, in `dst`'s physical pixels from its
    /// corner: nowhere, unless its effect says it is opaque ([`inside`]).
    opaque: std::sync::Arc<[Rectangle<i32, Physical>]>,
    /// Marked as it is drawn: the effects that move on their own in it.
    seen: Watch,
}

/// `commit` and `look` as one commit, moved when either is.
/// `tests::a_look_moves_the_commit_and_back`.
pub(crate) fn looked(commit: CommitCounter, look: u64) -> CommitCounter {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    commit
        .distance(Some(CommitCounter::default()))
        .hash(&mut hasher);
    look.hash(&mut hasher);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a hash, of which any bits will do"
    )]
    let commit = hasher.finish() as usize;
    CommitCounter::from(commit)
}

/// Each damaged rectangle cut to `region`'s rectangles: what a result whose
/// rule asked for its region draws, each pixel of it once, since the region
/// is disjoint (`background_effect::disjoint`).
/// `tests::a_result_in_a_region_draws_only_the_damage_inside_it`.
pub(crate) fn damage_in(
    damage: &[Rectangle<i32, Physical>],
    region: &[Rectangle<i32, Physical>],
) -> Vec<Rectangle<i32, Physical>> {
    damage
        .iter()
        .flat_map(|damaged| {
            region
                .iter()
                .filter_map(|inside| damaged.intersection(*inside))
        })
        .collect()
}

impl EffectElement {
    pub(crate) fn new(
        id: Id,
        commit: CommitCounter,
        texture: GlesTexture,
        program: GlesTexProgram,
    ) -> Self {
        Self {
            id,
            commit,
            texture,
            program,
            placement: Placement::of(Rectangle::default(), None, 1.0),
            region: None,
            opaque: std::sync::Arc::default(),
            seen: Watch::default(),
        }
    }

    /// The same result, marking `seen` as it is drawn, beside what it marks
    /// already.
    pub(crate) fn watched(mut self, seen: impl IntoIterator<Item = Seen>) -> Self {
        self.seen.add(seen);
        self
    }

    /// What it marks as it is drawn, which it no longer does ([`Watch::take`]).
    pub(crate) fn take_seen(&mut self) -> Watch {
        self.seen.take()
    }

    /// What it marks as it is drawn.
    pub(crate) const fn seen(&self) -> &Watch {
        &self.seen
    }

    /// Mark it drawn: what a crossfade, which draws its pictures itself,
    /// says of each.
    pub(crate) fn mark_seen(&self) {
        self.seen.mark();
    }

    /// The same result drawn only inside `region`, rectangles in `dst`'s
    /// physical pixels from its corner (#78).
    pub(crate) fn in_region(self, region: Vec<Rectangle<i32, Physical>>) -> Self {
        Self {
            region: Some(region.into()),
            ..self
        }
    }

    /// The same result, hiding what is under it well inside `shape`, in
    /// `dst`'s physical pixels from its corner: what an effect that says
    /// `opaque` draws there. So the windows under a pane of glass are not
    /// drawn for nobody to see.
    /// `tests::a_rounded_shape_hides_what_is_well_inside_it`.
    pub(crate) fn hiding(self, (rect, radii): (Rectangle<f64, Physical>, Corners)) -> Self {
        Self {
            opaque: inside((rect, eased(radii, self.placement.smoothing))).into(),
            ..self
        }
    }

    /// The same result at `dst`, cut by `mask` (in `dst`'s physical pixels
    /// from its corner; `None` draws the texture whole), at `alpha`, its
    /// crop kept. `tests::a_cropped_result_placed_again_keeps_its_crop` and
    /// wirecheck's case 12h.
    pub(crate) fn at(
        &self,
        dst: Rectangle<i32, Physical>,
        mask: Option<(Rectangle<f64, Physical>, Corners)>,
        alpha: f32,
    ) -> Self {
        Self {
            placement: self.placement.at(dst, mask, alpha),
            ..self.clone()
        }
    }

    /// The same result, its mask's corners eased into its sides by
    /// `smoothing`, kept by every later [`Self::at`]. Before [`Self::hiding`].
    pub(crate) fn smoothed(self, smoothing: f32) -> Self {
        Self {
            placement: Placement {
                smoothing,
                ..self.placement
            },
            ..self
        }
    }

    /// The same result drawing only `crop` of its texture: a memo, cropped
    /// to one part's padded box (`render::run_slots`), the crop kept by
    /// every later [`Self::at`]. Wirecheck's case 12h.
    pub(crate) fn cropped(&self, crop: Rectangle<f64, Buffer>) -> Self {
        Self {
            placement: self.placement.cropped(crop),
            ..self.clone()
        }
    }

    /// The same result drawn in the `size` top-left corner of its texture,
    /// as a run with room draws it (`run::Inputs::room`, #428): cropped to
    /// that corner, and left whole when the corner is the whole texture, so
    /// a result in a texture of exactly its size is placed as it always was.
    /// `tests::a_result_in_its_whole_texture_is_not_cropped`, wirecheck's
    /// case 12r.
    pub(crate) fn in_corner(self, size: (u32, u32)) -> Self {
        let texture = self.texture.size();
        let (w, h) = (
            i32::try_from(size.0).unwrap_or(i32::MAX),
            i32::try_from(size.1).unwrap_or(i32::MAX),
        );
        if (w, h) == (texture.w, texture.h) {
            return self;
        }
        self.cropped(corner_crop(size))
    }

    /// The same result, its commit moved by `look` as well: for one whose cut
    /// may change with nothing run again and its box where it was, such as an
    /// item's radius (`render::region_elements`).
    /// `tests::a_look_moves_the_commit_and_back`.
    pub(crate) fn looking(self, look: u64) -> Self {
        Self {
            commit: looked(self.commit, look),
            ..self
        }
    }

    /// Its texture, which a crossfade reads it from (`effect::crossfade`).
    pub(crate) fn texture(&self) -> &GlesTexture {
        &self.texture
    }

    /// Where and how it is placed, which a crossfade places it by.
    pub(crate) fn placement(&self) -> Placement {
        self.placement
    }
}

impl Element for EffectElement {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        let size = self.texture.size();
        src_of(self.placement, (size.w, size.h))
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.placement.dst
    }

    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        if self.placement.alpha < 1.0 {
            return OpaqueRegions::default();
        }
        self.opaque.iter().copied().collect()
    }

    fn alpha(&self) -> f32 {
        self.placement.alpha
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for EffectElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        self.mark_seen();
        let alpha = self.placement.alpha;
        let size = self.texture.size();
        let inside;
        let damage = match self.region.as_deref() {
            Some(region) => {
                inside = damage_in(damage, region);
                if inside.is_empty() {
                    return Ok(());
                }
                inside.as_slice()
            }
            None => damage,
        };
        let Some(mask) = mask_uniforms(self.placement, (size.w, size.h)) else {
            return frame.render_texture_from_to(
                &self.texture,
                src,
                dst,
                damage,
                opaque_regions,
                Transform::Normal,
                alpha,
                None,
                &[],
            );
        };
        frame.render_texture_from_to(
            &self.texture,
            src,
            dst,
            damage,
            opaque_regions,
            Transform::Normal,
            alpha,
            Some(&self.program),
            &[
                Uniform::new(MASK_RECT_UNIFORM, mask.rect),
                Uniform::new(MASK_RADII_UNIFORM, mask.radii),
                Uniform::new(MASK_SIZE_UNIFORM, mask.size),
                Uniform::new(MASK_SMOOTHING_UNIFORM, mask.smoothing),
            ],
        )
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

#[cfg(test)]
mod region_tests {
    use smithay::utils::{Physical, Rectangle};

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Physical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    /// **A moving effect is due once for each time it was drawn** (#210):
    /// not before, not twice, and what draws it raises the one flag the next
    /// frame is asked by.
    #[test]
    fn a_moving_effect_is_due_once_for_each_time_it_was_drawn() {
        use std::sync::atomic::Ordering::Relaxed;
        let any = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (shown, hidden) = (
            super::Seen::new(std::sync::Arc::clone(&any)),
            super::Seen::new(std::sync::Arc::clone(&any)),
        );
        assert!(!shown.take() && !any.load(Relaxed));
        shown.clone().mark();
        assert!(any.load(Relaxed), "a frame is asked for");
        assert!(shown.take(), "the element drawn is the slot's own");
        assert!(!shown.take(), "spent");
        assert!(!hidden.take(), "another slot's says nothing of this one");
    }

    /// **What is inside a capture is seen only when the capture is** (#210):
    /// drawn into it, an effect marks nothing and asks for no frame; the
    /// element the capture is drawn by marks it with its own.
    #[test]
    fn what_is_inside_a_capture_is_seen_only_when_the_capture_is() {
        use std::sync::atomic::Ordering::Relaxed;
        let any = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let [inner, outer] = [(); 2].map(|()| super::Seen::new(std::sync::Arc::clone(&any)));
        let mut inside = super::Watch::default();
        inside.add([inner.clone()]);

        let taken = inside.take();
        inside.mark();
        assert!(
            !any.load(Relaxed) && !inner.take(),
            "drawn into the capture, it asked for a frame"
        );
        let mut drawn = super::Watch::default();
        drawn.add([outer.clone()]);
        drawn.add(taken);
        drawn.mark();
        assert!(any.load(Relaxed) && inner.take() && outer.take());
    }

    /// **A look moves a result's commit, and the same look does not**: a
    /// commit run again under one look is another, and so is one look after
    /// another under one commit.
    #[test]
    fn a_look_moves_the_commit_and_back() {
        let mut commit = smithay::backend::renderer::utils::CommitCounter::default();
        let first = super::looked(commit, 1);
        assert_eq!(first, super::looked(commit, 1));
        assert_ne!(first, super::looked(commit, 2));
        commit.increment();
        assert_ne!(first, super::looked(commit, 1));
    }

    #[test]
    fn a_result_in_a_region_draws_only_the_damage_inside_it() {
        let region = [rect(0, 0, 10, 10), rect(20, 0, 10, 10)];
        assert_eq!(
            super::damage_in(&[rect(5, 5, 20, 2)], &region),
            [rect(5, 5, 5, 2), rect(20, 5, 5, 2)]
        );
        assert!(super::damage_in(&[rect(12, 0, 6, 10)], &region).is_empty());
        assert!(super::damage_in(&[rect(0, 0, 30, 10)], &[]).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use smithay::backend::renderer::utils::CommitCounter;
    use smithay::utils::{Physical, Rectangle};
    use solium_effects::fragment::Corners;

    use super::{MaskUniforms, Placement};

    /// **A result in its whole texture is not cropped** (#428): a run with
    /// room draws in a texture's corner and is cropped to it; the corner as
    /// a crop is that many pixels from the texture's origin, and a result
    /// whose corner is its whole texture keeps the uncropped placement it
    /// always had (`EffectElement::in_corner`, which wirecheck's case 12r
    /// draws).
    #[test]
    fn a_result_in_its_whole_texture_is_not_cropped() {
        assert_eq!(
            super::corner_crop((1150, 850)),
            Rectangle::new((0.0, 0.0).into(), (1150.0, 850.0).into())
        );
        let whole = Placement::of(Rectangle::new((0, 0).into(), (1150, 850).into()), None, 1.0);
        assert_eq!(
            super::src_of(whole, (1150, 850)),
            super::corner_crop((1150, 850))
        );
        assert_eq!(
            super::src_of(whole.cropped(super::corner_crop((1150, 850))), (1280, 896)),
            super::corner_crop((1150, 850)),
            "the corner of a larger texture"
        );
    }

    /// **An output keeps its id, and moves its commit only when re-run or
    /// moved**: placing the same result at the same rect twice is no damage.
    #[test]
    fn an_output_keeps_its_id_and_moves_its_commit_only_when_rerun_or_moved() {
        let mut commit = CommitCounter::default();
        let rect: Rectangle<i32, Physical> = Rectangle::new((10, 10).into(), (100, 80).into());
        let a = Placement::of(rect, None, 1.0);
        let b = Placement::of(rect, None, 1.0);
        assert_eq!(
            super::commit_for(&mut commit, None, a, false),
            super::commit_for(&mut commit, Some(a), b, false),
            "nothing changed"
        );
        let moved = Placement::of(Rectangle::new((11, 10).into(), (100, 80).into()), None, 1.0);
        let before = commit;
        assert_ne!(
            super::commit_for(&mut commit, Some(b), moved, false),
            before,
            "moved"
        );
        let before = commit;
        assert_ne!(
            super::commit_for(&mut commit, Some(moved), moved, true),
            before,
            "re-run"
        );
    }

    /// **A rounded shape hides what is well inside it**: no pixel of an edge
    /// or a corner, where what is under it still shows.
    #[test]
    fn a_rounded_shape_hides_what_is_well_inside_it() {
        let shape = Rectangle::new((9.5, 10.0).into(), (200.0, 100.0).into());
        let radii = Corners {
            top_left: 16.0,
            top_right: 16.0,
            bottom_left: 0.0,
            bottom_right: 0.0,
        };
        let hidden = super::inside((shape, radii));
        let hides = |x: i32, y: i32| {
            hidden
                .iter()
                .any(|rect| rect.contains(smithay::utils::Point::from((x, y))))
        };
        assert!(hides(100, 60) && hides(100, 12) && hides(12, 60) && hides(12, 107));
        assert!(!hides(9, 60) && !hides(209, 60) && !hides(100, 10) && !hides(100, 109));
        assert!(!hides(12, 13) && !hides(206, 13), "the round corners show");
        let area: i32 = hidden.iter().map(|rect| rect.size.w * rect.size.h).sum();
        for y in 0..120 {
            for x in 0..220 {
                let times = hidden
                    .iter()
                    .filter(|rect| rect.contains(smithay::utils::Point::from((x, y))))
                    .count();
                assert!(times <= 1, "disjoint at {x}, {y}");
            }
        }
        assert!(area > 190 * 90, "nearly all of it: {area}");
        let pill = Corners {
            top_left: 50.0,
            top_right: 50.0,
            bottom_left: 50.0,
            bottom_right: 50.0,
        };
        assert!(super::inside((shape, pill)).is_empty(), "all of it round");
    }

    /// **Every pixel claimed inside an eased shape is wholly inside it**, at
    /// any smoothing, on long sides and on sides with no room.
    #[test]
    fn nothing_an_eased_corner_cuts_away_is_claimed() {
        for (w, h) in [(200_u32, 100_u32), (120, 240), (64, 64)] {
            let shape = Rectangle::new((0.0, 0.0).into(), (f64::from(w), f64::from(h)).into());
            let half = (f64::from(w) / 2.0, f64::from(h) / 2.0);
            for radius in [4.0, 24.0, 32.0] {
                for smoothing in [0.25, 0.8, 1.0] {
                    let radii = super::eased(Corners::all(radius), smoothing);
                    for rect in super::inside((shape, radii)) {
                        for y in rect.loc.y..rect.loc.y + rect.size.h {
                            for x in rect.loc.x..rect.loc.x + rect.size.w {
                                let at = (f64::from(x) + 0.5 - half.0, f64::from(y) + 0.5 - half.1);
                                let away = solium_effects::corner::away(
                                    at,
                                    half,
                                    radius,
                                    f64::from(smoothing),
                                );
                                assert!(away <= -0.5, "{w}x{h} {radius} {smoothing}: {x}, {y}");
                            }
                        }
                    }
                }
            }
        }
    }

    /// **The mask is measured in the placement's own pixels**, not the
    /// result's: a result drawn over a box of another size (a second monitor
    /// at another scale) is cut where the placement put the mask. The four
    /// radii keep `Corners`' order, the order `MASKED_TEXTURE` picks them in.
    #[test]
    fn the_mask_is_measured_in_the_placements_own_pixels() {
        let placement = Placement::of(
            Rectangle::new((10, 20).into(), (200, 100).into()),
            Some((
                Rectangle::new((8.0, 8.0).into(), (184.0, 84.0).into()),
                Corners {
                    top_left: 1.0,
                    top_right: 2.0,
                    bottom_left: 3.0,
                    bottom_right: 4.0,
                },
            )),
            1.0,
        );
        assert_eq!(
            super::mask_uniforms(placement, (100, 50)),
            Some(MaskUniforms {
                rect: [8.0, 8.0, 184.0, 84.0],
                radii: [1.0, 2.0, 3.0, 4.0],
                size: [200.0, 100.0],
                smoothing: 0.0,
            })
        );
    }

    /// **Through a crop, the mask stays in the placement's own pixels**:
    /// `MASKED_TEXTURE` finds a pixel at `v_coords * mask_size -
    /// mask_rect.xy`, and smithay's texture matrix gives the box's pixel `p`
    /// the coordinate `(crop.loc + p * crop.size / dst) / texture`, so the
    /// uniforms map the crop back out. For an off-centre mask, with a crop
    /// drawn 1:1 and one drawn at twice its size, `p` lands at `p - mask.loc`.
    #[test]
    fn through_a_crop_the_mask_stays_in_the_placements_own_pixels() {
        let mask = (
            Rectangle::new((10.0, 40.0).into(), (90.0, 50.0).into()),
            Corners::all(10.0),
        );
        for (texture, crop) in [
            (
                (296, 196),
                Rectangle::new((148.0, 0.0).into(), (148.0, 98.0).into()),
            ),
            (
                (148, 98),
                Rectangle::new((74.0, 0.0).into(), (74.0, 49.0).into()),
            ),
        ] {
            let placement = Placement::of(
                Rectangle::new((7, 9).into(), (148, 98).into()),
                Some(mask),
                1.0,
            )
            .cropped(crop);
            let uniforms = super::mask_uniforms(placement, texture).expect("a mask");
            assert_eq!(
                uniforms,
                MaskUniforms {
                    rect: [158.0, 40.0, 90.0, 50.0],
                    radii: [10.0; 4],
                    size: [296.0, 196.0],
                    smoothing: 0.0,
                }
            );
            for (x, y) in [(0.5, 0.5), (75.5, 60.5), (5.5, 94.5), (147.5, 97.5)] {
                let v = (
                    (crop.loc.x + x * crop.size.w / 148.0) / f64::from(texture.0),
                    (crop.loc.y + y * crop.size.h / 98.0) / f64::from(texture.1),
                );
                let at = (
                    v.0 * f64::from(uniforms.size[0]) - f64::from(uniforms.rect[0]),
                    v.1 * f64::from(uniforms.size[1]) - f64::from(uniforms.rect[1]),
                );
                assert!(
                    (at.0 - (x - 10.0)).abs() < 1e-3 && (at.1 - (y - 40.0)).abs() < 1e-3,
                    "{texture:?} {crop:?}: ({x}, {y}) lands at {at:?}"
                );
            }
        }
    }

    /// **With no mask the result is drawn whole**, by smithay's own texture
    /// program: an effect that reads `shape` owns its edges, and nothing
    /// stands in for "no mask" with a rectangle too big for `mediump`.
    #[test]
    fn with_no_mask_the_result_is_drawn_whole() {
        let placement = Placement::of(Rectangle::from_size((64, 32).into()), None, 0.5);
        assert_eq!(super::mask_uniforms(placement, (64, 32)), None);
    }

    /// **A cropped result placed again keeps its crop**: the walk places a
    /// slot's result at its part on every pass (`EffectElement::at`), and
    /// which part of the texture is the result is the result's own, not
    /// the place's.
    #[test]
    fn a_cropped_result_placed_again_keeps_its_crop() {
        let crop = Rectangle::new((200.0, 120.0).into(), (100.0, 40.0).into());
        let dst = Rectangle::new((5, 6).into(), (100, 40).into());
        let placed = Placement::of(Rectangle::from_size((100, 40).into()), None, 1.0)
            .cropped(crop)
            .at(dst, None, 0.5);
        assert_eq!(
            placed,
            Placement {
                dst,
                mask: None,
                alpha: 0.5,
                crop: Some(crop),
                smoothing: 0.0,
            }
        );
    }

    /// **A cropped placement draws only its crop**: `src` is the crop, and
    /// with none it is the whole texture, as before.
    #[test]
    fn a_cropped_placement_draws_only_its_crop() {
        let dst = Rectangle::new((0, 0).into(), (100, 40).into());
        let plain = Placement::of(dst, None, 1.0);
        assert_eq!(plain.crop, None);
        let crop = Rectangle::new((200.0, 120.0).into(), (100.0, 40.0).into());
        let cropped = plain.cropped(crop);
        assert_eq!(super::src_of(cropped, (2560, 1440)), crop);
        assert_eq!(
            super::src_of(plain, (2560, 1440)),
            Rectangle::from_size((2560.0, 1440.0).into())
        );
    }

    /// **A moved crop moves the commit**, so the damage under a window that
    /// moves over a memo is redrawn; an unmoved one keeps it.
    #[test]
    fn a_moved_crop_moves_the_commit() {
        let dst = Rectangle::new((0, 0).into(), (100, 40).into());
        let a = Placement::of(dst, None, 1.0)
            .cropped(Rectangle::new((0.0, 0.0).into(), (100.0, 40.0).into()));
        let b = a.cropped(Rectangle::new((4.0, 0.0).into(), (100.0, 40.0).into()));
        let mut commit = CommitCounter::default();
        let first = super::commit_for(&mut commit, None, a, false);
        assert_eq!(super::commit_for(&mut commit, Some(a), a, false), first);
        assert_ne!(super::commit_for(&mut commit, Some(a), b, false), first);
    }
}
