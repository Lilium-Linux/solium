//! A band cut out of a layer's picture, in whole physical pixels: what is
//! left of a style's bar layer when an effect takes its titlebar's place
//! (`region:titlebar`, `slot = "replace"`). The effect's result is drawn cut
//! by the band's corners with soft edges, so a pixel its corner only partly
//! covers keeps the layer under it, and a pixel it covers whole loses it: a
//! see-through result then shows what is behind the window, not the bar it
//! replaced, and a shadow outside a round corner stays.

use smithay::backend::renderer::{
    element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
    gles::{GlesError, GlesFrame, GlesRenderer},
    utils::{CommitCounter, DamageSet, OpaqueRegions},
};
use smithay::utils::{Buffer, Physical, Rectangle, Scale, Transform};
use solium_effects::fragment::Corners;

use crate::effect::element::damage_in;

/// An element drawn only round a band: itself in every other way, so it is
/// one element to the damage tracker as it is without the cut. What changes
/// the cut is the effect's own element in the band coming, going or moving,
/// which damages the band.
#[derive(Debug)]
pub(crate) struct Round<E> {
    inner: E,
    /// What is drawn, in the element's physical pixels from its corner.
    kept: Vec<Rectangle<i32, Physical>>,
}

impl<E: Element> Round<E> {
    /// `inner`, an element of an output at `scale`, without `band`.
    pub(crate) fn of(inner: E, band: Rectangle<i32, Physical>, radii: Corners, scale: f64) -> Self {
        let at = inner.geometry(Scale::from(scale));
        let band = Rectangle::new(band.loc - at.loc, band.size);
        let kept = outside(Rectangle::from_size(at.size), band, radii);
        Self { inner, kept }
    }
}

impl<E: Element> Element for Round<E> {
    fn id(&self) -> &Id {
        self.inner.id()
    }

    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }

    fn location(&self, scale: Scale<f64>) -> smithay::utils::Point<i32, Physical> {
        self.inner.location(scale)
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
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
        damage_in(&self.inner.opaque_regions(scale), &self.kept)
            .into_iter()
            .collect()
    }

    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }

    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl<E: RenderElement<GlesRenderer>> RenderElement<GlesRenderer> for Round<E> {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let damage = damage_in(damage, &self.kept);
        if damage.is_empty() {
            return Ok(());
        }
        self.inner.draw(frame, src, dst, &damage, opaque_regions)
    }

    /// Never scanned out whole: the band would be in it.
    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

/// The pixels a band covers whole. At a fractional scale its edges fall
/// inside a pixel, which the effect then covers in part, and which would show
/// what is behind the window as a line along the bar if the layer lost it.
/// `tests::a_band_ending_inside_a_pixel_leaves_it_to_the_layer`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a place on a monitor, in its pixels"
)]
pub(crate) fn covered_whole(band: Rectangle<f64, Physical>) -> Rectangle<i32, Physical> {
    // An edge on a pixel's own, but for what the scale's arithmetic leaves.
    const ON_IT: f64 = 1.0 / 64.0;
    let (x0, y0) = (
        (band.loc.x - ON_IT).ceil() as i32,
        (band.loc.y - ON_IT).ceil() as i32,
    );
    let (x1, y1) = (
        (band.loc.x + band.size.w + ON_IT).floor() as i32,
        (band.loc.y + band.size.h + ON_IT).floor() as i32,
    );
    Rectangle::new((x0, y0).into(), ((x1 - x0).max(0), (y1 - y0).max(0)).into())
}

/// What of `layer` lies outside `band`, its corners rounded by `radii`:
/// disjoint rectangles covering every pixel the band does not cover whole,
/// and none that it does. One strip for each run of rows a corner insets
/// alike, so a radius of 12 is a dozen strips and a square band four.
/// `tests::every_pixel_is_kept_or_covered_by_the_band_and_never_both`.
pub(crate) fn outside(
    layer: Rectangle<i32, Physical>,
    band: Rectangle<i32, Physical>,
    radii: Corners,
) -> Vec<Rectangle<i32, Physical>> {
    let Some(cut) = band.intersection(layer).filter(|cut| !cut.is_empty()) else {
        return vec![layer];
    };
    let (left, top) = (layer.loc.x, layer.loc.y);
    let (right, bottom) = (left + layer.size.w, top + layer.size.h);
    let mut kept = Vec::new();
    let mut keep = |x0: i32, y0: i32, x1: i32, y1: i32| {
        if x1 > x0 && y1 > y0 {
            kept.push(Rectangle::new((x0, y0).into(), (x1 - x0, y1 - y0).into()));
        }
    };
    keep(left, top, right, cut.loc.y);
    // The rows of the band, each run of them inset alike as one.
    let mut from = cut.loc.y;
    let mut run = covered(band, radii, from);
    for row in cut.loc.y + 1..=cut.loc.y + cut.size.h {
        let next = (row < cut.loc.y + cut.size.h).then(|| covered(band, radii, row));
        if next == Some(run) {
            continue;
        }
        let (x0, x1) = (run.0.clamp(left, right), run.1.clamp(left, right));
        if x1 > x0 {
            keep(left, from, x0, row);
            keep(x1, from, right, row);
        } else {
            keep(left, from, right, row);
        }
        from = row;
        run = next.unwrap_or(run);
    }
    keep(left, cut.loc.y + cut.size.h, right, bottom);
    kept
}

/// The pixels of `row` a rounded `band` covers whole, from the first to past
/// the last.
fn covered(band: Rectangle<i32, Physical>, radii: Corners, row: i32) -> (i32, i32) {
    let (above, below) = (row - band.loc.y, band.loc.y + band.size.h - 1 - row);
    let inset = |upper: f64, lower: f64| corner_inset(upper, above).max(corner_inset(lower, below));
    (
        band.loc.x + inset(radii.top_left, radii.bottom_left),
        band.loc.x + band.size.w - inset(radii.top_right, radii.bottom_right),
    )
}

/// How many pixels of the row `into` the band from an edge a corner of
/// `radius` leaves not wholly covered: as far as its arc is at the row's
/// outer side, and a pixel, which its soft edge reaches.
#[expect(
    clippy::cast_possible_truncation,
    reason = "an inset under a corner's radius"
)]
fn corner_inset(radius: f64, into: i32) -> i32 {
    let up = radius - f64::from(into);
    if radius <= 0.0 || up <= 0.0 {
        return 0;
    }
    (radius - (radius * radius - up * up).max(0.0).sqrt() + 0.5).ceil() as i32
}

#[cfg(test)]
mod tests {
    use smithay::utils::{Physical, Point, Rectangle};
    use solium_effects::fragment::Corners;

    use super::outside;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Physical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    /// **Every pixel of the layer is kept once, or covered whole by the
    /// band**: none twice, which a see-through layer would show darker, and
    /// none under a soft corner lost, which would show as a notch.
    #[test]
    fn every_pixel_is_kept_or_covered_by_the_band_and_never_both() {
        let layer = rect(-10, -10, 90, 70);
        for (band, radius) in [
            (rect(0, 0, 70, 20), 0.0),
            (rect(0, 0, 70, 20), 12.0),
            (rect(0, 0, 70, 20), 7.5),
            (rect(0, 30, 70, 20), 10.0),
            (rect(-20, -20, 200, 200), 0.0),
            (rect(-20, -15, 60, 30), 9.0),
        ] {
            let radii = Corners::all(radius);
            let kept = outside(layer, band, radii);
            for y in layer.loc.y..layer.loc.y + layer.size.h {
                for x in layer.loc.x..layer.loc.x + layer.size.w {
                    let at: Point<i32, Physical> = (x, y).into();
                    let times = kept.iter().filter(|each| each.contains(at)).count();
                    assert!(times <= 1, "{at:?} is drawn {times} times");
                    // How far the pixel's furthest corner is outside the
                    // band's outline, 0 or less inside it.
                    let past = [(0, 0), (1, 0), (0, 1), (1, 1)]
                        .map(|(dx, dy)| distance(band, radius, x + dx, y + dy))
                        .into_iter()
                        .fold(f64::MIN, f64::max);
                    if past > 1e-9 {
                        assert_eq!(times, 1, "{at:?}, past {band:?} at {radius}, is lost");
                    }
                    if past < -2.5 {
                        assert_eq!(times, 0, "{at:?}, well inside {band:?}, is kept");
                    }
                }
            }
        }
    }

    /// **A band ending inside a pixel leaves it to the layer**: a bar 48
    /// pixels high from 76.5 at a scale of 1.5 covers 47 rows whole, and one
    /// on the pixels' own edges, within rounding, every one it has.
    #[test]
    fn a_band_ending_inside_a_pixel_leaves_it_to_the_layer() {
        let at = |x: f64, y: f64, w: f64, h: f64| {
            super::covered_whole(Rectangle::new((x, y).into(), (w, h).into()))
        };
        assert_eq!(at(61.5, 76.5, 601.5, 48.0), rect(62, 77, 601, 47));
        assert_eq!(at(61.0, 76.000_001, 600.0, 48.0), rect(61, 76, 600, 48));
    }

    /// The signed distance of a point to a rounded rectangle's outline.
    fn distance(band: Rectangle<i32, Physical>, radius: f64, x: i32, y: i32) -> f64 {
        let half = (f64::from(band.size.w) / 2.0, f64::from(band.size.h) / 2.0);
        let (dx, dy) = (
            (f64::from(x - band.loc.x) - half.0).abs() - half.0 + radius,
            (f64::from(y - band.loc.y) - half.1).abs() - half.1 + radius,
        );
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
    }

    /// **A square band costs at most four strips**, and a layer the band does
    /// not touch is kept as the one rectangle it was.
    #[test]
    fn a_square_band_leaves_what_is_round_it_in_few_strips() {
        let layer = rect(0, 0, 100, 80);
        let square = Corners::all(0.0);
        assert_eq!(
            outside(layer, rect(0, 0, 100, 30), square),
            [rect(0, 30, 100, 50)]
        );
        assert_eq!(outside(layer, rect(10, 10, 20, 20), square).len(), 4);
        assert_eq!(outside(layer, rect(0, 90, 20, 20), square), [layer]);
    }
}
