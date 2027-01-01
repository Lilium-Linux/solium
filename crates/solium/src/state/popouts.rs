//! The popouts hosted scenes open: where each goes, and the surface it is
//! (`qml::popout`).
//!
//! A popout is a surface like one a configuration declares, over every other,
//! exactly as large as what is in it. It is beside its anchor wherever that is
//! this frame, on the side it asks for while there is room there and on the
//! other when there is more there, and slides along the monitor's edges to be
//! on it whole.

use smithay::utils::{Logical, Point, Rectangle, Size};

use super::Solium;
use crate::qml::popout::{Align, Edge, Popout};

/// Where a popout of `size` goes beside `anchor` in `bounds`, and on which
/// side.
/// `tests::a_popout_flips_and_slides_to_stay_on_its_monitor`.
fn place(
    popout: &Popout,
    anchor: Rectangle<f64, Logical>,
    size: Size<i32, Logical>,
    bounds: Rectangle<i32, Logical>,
) -> (Rectangle<i32, Logical>, Edge) {
    let (bounds, own) = (bounds.to_f64(), size.to_f64());
    let (near, far) = (anchor.loc, anchor.loc + anchor.size);
    let (first, last) = (bounds.loc, bounds.loc + bounds.size);
    let gap = popout.gap;
    // How much there is between the anchor and each edge of the monitor.
    let room = |edge: Edge| {
        gap.mul_add(
            -1.0,
            match edge {
                Edge::Bottom => last.y - far.y,
                Edge::Top => near.y - first.y,
                Edge::Left => near.x - first.x,
                Edge::Right => last.x - far.x,
            },
        )
    };
    let (other, needs) = match popout.edge {
        Edge::Bottom => (Edge::Top, own.h),
        Edge::Top => (Edge::Bottom, own.h),
        Edge::Left => (Edge::Right, own.w),
        Edge::Right => (Edge::Left, own.w),
    };
    let flips = room(popout.edge) < needs && room(other) > room(popout.edge);
    let edge = if flips { other } else { popout.edge };
    let along = |near: f64, far: f64, size: f64| match popout.align {
        Align::Start => near,
        Align::Center => f64::midpoint(near, far) - size / 2.0,
        Align::End => far - size,
    };
    let at: Point<f64, Logical> = match edge {
        Edge::Bottom => (along(near.x, far.x, own.w), far.y + gap),
        Edge::Top => (along(near.x, far.x, own.w), near.y - gap - own.h),
        Edge::Left => (near.x - gap - own.w, along(near.y, far.y, own.h)),
        Edge::Right => (far.x + gap, along(near.y, far.y, own.h)),
    }
    .into();
    // Larger than the monitor, its first edge is the one that is on it.
    let slid = Point::<f64, Logical>::from((
        at.x.min(last.x - own.w).max(first.x),
        at.y.min(last.y - own.h).max(first.y),
    ));
    (Rectangle::new(slid.to_i32_round(), size), edge)
}

impl Solium {
    /// Open, move and close the popouts the scenes ask for. Each frame once
    /// the tick has moved their anchors, and whenever the scenes settle, so
    /// one opened by a press is there in the next frame. Nothing while none
    /// is open.
    /// `tests::real_client::reflow_on_close::hosted::a_popout_opens_beside_its_anchor_and_goes_when_it_closes`.
    pub(crate) fn settle_popouts(&mut self) {
        /// A popout may be opened in one just opened, no deeper than this in
        /// a pass.
        const DEEP: usize = 4;
        if !crate::qml::popout::any_open() && !self.has_popouts() {
            return;
        }
        for _ in 0..DEEP {
            let mut wanted = Vec::new();
            for surface in self.surfaces.iter_mut() {
                let of = surface.id();
                let open = surface.popouts().into_iter();
                wanted.extend(open.map(|(monitor, popout)| (of, monitor, popout)));
            }
            let gone = self.surfaces.close_popouts(|opened| {
                wanted.iter().any(|(of, monitor, popout)| {
                    *of == opened.of && *monitor == opened.monitor && popout.id == opened.id
                })
            });
            let mut opened = false;
            for (of, monitor, popout) in &wanted {
                let held = self.surfaces.iter().find_map(|surface| {
                    let is = surface.popout().is_some_and(|each| each.id == popout.id);
                    is.then(|| surface.id())
                });
                let id = held.or_else(|| {
                    opened = true;
                    self.surfaces.open_popout(popout.id, *of, monitor)
                });
                if let Some(id) = id {
                    self.put_popout(id, *of, monitor, popout);
                }
            }
            if gone || opened {
                self.redraw = true;
            }
            if !opened {
                break;
            }
        }
    }

    /// Where an open popout is, as a grab of its own would be.
    pub(super) fn popout_drawn(&self, id: crate::scripted::SurfaceId) -> Option<super::HostedGrab> {
        let surface = self.surfaces.get(id)?;
        let monitor = &surface.popout()?.monitor;
        let output = self
            .space
            .outputs()
            .find(|output| output.name() == *monitor)?;
        let geometry = self.space.output_geometry(output)?;
        Some(super::HostedGrab {
            surface: id,
            area: surface.area_on(output, geometry, None)?,
            output: output.clone(),
            name: String::new(),
        })
    }

    fn has_popouts(&self) -> bool {
        #[cfg(test)]
        if self.surfaces.iter().any(|surface| {
            surface
                .stand()
                .is_some_and(|stand| !stand.popouts.is_empty())
        }) {
            return true;
        }
        self.surfaces
            .iter()
            .any(|surface| surface.popout().is_some())
    }

    /// Put one where it belongs this frame, and tell it the side it is on.
    fn put_popout(
        &mut self,
        id: crate::scripted::SurfaceId,
        of: crate::scripted::SurfaceId,
        monitor: &str,
        popout: &Popout,
    ) {
        let found = self
            .space
            .outputs()
            .find(|output| output.name() == monitor)
            .cloned();
        let Some(output) = found else {
            return;
        };
        let Some(geometry) = self.space.output_geometry(&output) else {
            return;
        };
        let primary = self.primary_output();
        let Some(area) = self
            .surfaces
            .get(of)
            .and_then(|surface| surface.area_on(&output, geometry, primary.as_ref()))
        else {
            return;
        };
        let area = self.carried(of, &output, area);
        let size = self
            .surfaces
            .get(id)
            .and_then(crate::scripted::Surface::popout_size)
            .or(popout.size)
            .unwrap_or_default();
        let anchor = Rectangle::new(popout.anchor.loc + area.loc.to_f64(), popout.anchor.size);
        let (rect, side) = place(popout, anchor, size, geometry);
        if let Some(surface) = self.surfaces.get_mut(id)
            && surface.put(rect, &output, geometry)
        {
            crate::qml::popout::tell_side(popout.id, side);
            self.redraw = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Align, Edge, Popout, place};
    use smithay::utils::Rectangle;

    /// **A popout is beside its anchor on the side it asks for while it fits
    /// there, on the other when there is more room, and whole on its
    /// monitor.**
    #[test]
    fn a_popout_flips_and_slides_to_stay_on_its_monitor() {
        // A monitor of 800 by 600 that begins at 1000, 0.
        let bounds = Rectangle::new((1000, 0).into(), (800, 600).into());
        let at = |edge: Edge, align: Align, (x, y): (i32, i32), (w, h): (i32, i32)| {
            let popout = Popout {
                id: 1,
                anchor: Rectangle::default(),
                edge,
                align,
                gap: 10.0,
                size: None,
            };
            let anchor = Rectangle::new((x, y).into(), (40, 20).into()).to_f64();
            let (rect, side) = place(&popout, anchor, (w, h).into(), bounds);
            (rect.loc.x, rect.loc.y, side)
        };
        let (start, center, end) = (Align::Start, Align::Center, Align::End);
        let small = (100, 200);
        assert_eq!(
            at(Edge::Bottom, start, (1300, 100), small),
            (1300, 130, Edge::Bottom)
        );
        assert_eq!(
            at(Edge::Bottom, center, (1300, 100), small),
            (1270, 130, Edge::Bottom)
        );
        assert_eq!(
            at(Edge::Bottom, end, (1300, 100), small),
            (1240, 130, Edge::Bottom)
        );
        assert_eq!(
            at(Edge::Right, start, (1300, 100), small),
            (1350, 100, Edge::Right)
        );
        // No room under it: over it.
        assert_eq!(
            at(Edge::Bottom, start, (1300, 500), small),
            (1300, 290, Edge::Top)
        );
        assert_eq!(
            at(Edge::Top, start, (1300, 100), small),
            (1300, 130, Edge::Bottom)
        );
        assert_eq!(
            at(Edge::Left, start, (1020, 100), small),
            (1070, 100, Edge::Right)
        );
        // At the monitor's right edge, and below its bottom one.
        assert_eq!(
            at(Edge::Bottom, start, (1750, 100), small),
            (1700, 130, Edge::Bottom)
        );
        assert_eq!(
            at(Edge::Right, start, (1300, 550), small),
            (1350, 400, Edge::Right)
        );
        // No room on either side: where there is more, slid onto the monitor.
        assert_eq!(
            at(Edge::Bottom, start, (1300, 350), (100, 500)),
            (1300, 0, Edge::Top)
        );
    }
}
