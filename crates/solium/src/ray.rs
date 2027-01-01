//! One ray from the pointer, through the projection a picture was drawn with.
//!
//! Everything Solium draws in three dimensions is flat in its own space and
//! put on the screen by a matrix (`present::Frame::matrix`, a tilt's or a
//! group's pose) or by a mesh ([`crate::warp::Mesh`]). What is under the
//! pointer is therefore one question, asked backwards: which point of the
//! flat thing was drawn here. [`Plane`] answers it for a matrix and
//! [`crate::warp::Mesh::touched`] for a mesh, and both say how near the viewer
//! that point is, so the nearest of several is the one a press takes.
//!
//! A plane answers past its own rectangle too: a resize border hangs outside
//! its window, a menu reaches past it, and a press held on one is dragged off
//! it, and all three lie in the window's own plane.

use std::cell::OnceCell;

use smithay::utils::{Logical, Physical, Point, Rectangle};

use crate::{
    mat4::Mat4,
    present::Frame,
    warp::{Grid, Mesh, Touched},
};

/// What a ray found: the point of the flat thing, in the space its frame's
/// rectangle is in, and how near the viewer it is, higher nearer: the scale
/// `Frame::z` and the depth buffer (`crate::scene3d`) count in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Touch {
    pub(crate) at: Point<f64, Logical>,
    pub(crate) near: f64,
}

/// A flat thing drawn through a matrix: its frame's plane, as seen.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plane {
    matrix: Mat4,
    /// The point the matrix is about, in the frame's own space.
    about: (f64, f64),
}

impl Plane {
    /// `frame`'s plane, or `None` for one that is drawn flat, where a point on
    /// the screen is the point itself.
    pub(crate) fn of(frame: &Frame) -> Option<Self> {
        (!frame.matrix.is_identity()).then(|| Self {
            matrix: frame.matrix,
            about: (
                frame.rect.loc.x + frame.rect.size.w * f64::from(frame.pivot.0),
                frame.rect.loc.y + frame.rect.size.h * f64::from(frame.pivot.1),
            ),
        })
    }

    /// The point of the plane drawn at `at`: `None` where the plane is seen
    /// edge on, or where the ray meets it behind the viewer, nearer than
    /// anything is drawn.
    /// `tests::a_point_on_a_plane_is_found_where_it_was_drawn`,
    /// `tests::nothing_behind_the_viewer_is_touched`.
    pub(crate) fn touched(&self, at: Point<f64, Logical>) -> Option<Touch> {
        let m = self.matrix.0.map(f64::from);
        // What the matrix does to the plane z = 0, as a 3x3 of (x, y, 1) to
        // (X, Y, W), and that undone: the adjugate, since what it is out by
        // divides out with the rest.
        let [a, b, c] = [m[0], m[4], m[12]];
        let [d, e, f] = [m[1], m[5], m[13]];
        let [g, h, i] = [m[3], m[7], m[15]];
        let (x, y) = (at.x - self.about.0, at.y - self.about.1);
        let u = (e * i - f * h) * x + (c * h - b * i) * y + (b * f - c * e);
        let v = (f * g - d * i) * x + (a * i - c * g) * y + (c * d - a * f);
        let w = (d * h - e * g) * x + (b * g - a * h) * y + (a * e - b * d);
        if w.abs() < 1e-9 {
            return None;
        }
        let (u, v) = (u / w, v / w);
        let seen = g * u + h * v + i;
        if !(u.is_finite() && v.is_finite()) || seen < f64::from(crate::warp::NEAR) {
            return None;
        }
        Some(Touch {
            at: (u + self.about.0, v + self.about.1).into(),
            near: (m[2] * u + m[6] * v + m[14]) / seen,
        })
    }

    /// `at` on the plane, or where it is on the screen when the ray misses:
    /// what a drag measures its way by, so an edge under a hand stays there
    /// though the window leans.
    /// `tests::a_drag_on_a_plane_is_measured_along_it`.
    pub(crate) fn along(&self, at: Point<f64, Logical>) -> Point<f64, Logical> {
        self.touched(at).map_or(at, |touch| touch.at)
    }
}

/// A flat thing drawn through a mesh the last pass: its frame and its grid,
/// kept past the drawing so the pointer goes by what is on the screen. The
/// mesh itself is made the first time anything asks, and kept as long.
#[derive(Clone, Debug)]
pub(crate) struct Bent {
    frame: Frame,
    grid: Grid,
    mesh: OnceCell<Option<(Mesh, Rectangle<f64, Physical>)>>,
}

impl Bent {
    pub(crate) const fn new(frame: Frame, grid: Grid) -> Self {
        Self {
            frame,
            grid,
            mesh: OnceCell::new(),
        }
    }

    /// The point of the flat thing drawn at `at`, as a fraction of its frame's
    /// rectangle each way, or `None` where nothing of it is drawn.
    /// `state::tests::real_client::reflow_on_close::transitions::a_press_on_a_bent_window_lands_on_what_is_drawn_there`.
    pub(crate) fn touched(&self, at: Point<f64, Logical>) -> Option<Touched> {
        self.asked(at, 0.0, |mesh| mesh.touched((at.x, at.y)))
    }

    /// [`Self::touched`] in its frame's own space.
    pub(crate) fn touch(&self, at: Point<f64, Logical>) -> Option<Touch> {
        let (rect, on) = (self.frame.rect, self.touched(at)?);
        Some(Touch {
            at: (
                rect.loc.x + on.uv.0 * rect.size.w,
                rect.loc.y + on.uv.1 * rect.size.h,
            )
                .into(),
            near: on.near,
        })
    }

    /// The point of the flat thing a press at `at` is on, in its frame's
    /// space: the one drawn there, or with `front` the one drawn in the
    /// middle of it, wherever on it the pointer is.
    /// `state::tests::real_client::reflow_on_close::bends::a_press_on_a_drum_takes_the_item_in_front`.
    pub(crate) fn pressed(
        &self,
        at: Point<f64, Logical>,
        front: bool,
    ) -> Option<Point<f64, Logical>> {
        let on = self.touch(at)?;
        if !front {
            return Some(on.at);
        }
        let (mesh, _) = self.mesh.get()?.as_ref()?;
        let (u, v) = mesh.nearest()?;
        let (rect, part) = (self.frame.rect, self.grid.part);
        Some(
            (
                rect.loc.x + (part.u0 + u * (part.u1 - part.u0)) * rect.size.w,
                rect.loc.y + (part.v0 + v * (part.v1 - part.v0)) * rect.size.h,
            )
                .into(),
        )
    }

    /// [`Self::touched`], and past the edge of its picture the point it would
    /// have there if it went on as it was going, up to `within` pixels off.
    pub(crate) fn beside(&self, at: Point<f64, Logical>, within: f64) -> Option<Touched> {
        self.asked(at, within, |mesh| mesh.touched_within((at.x, at.y), within))
    }

    fn asked(
        &self,
        at: Point<f64, Logical>,
        within: f64,
        ask: impl FnOnce(&Mesh) -> Option<Touched>,
    ) -> Option<Touched> {
        let (mesh, bounds) = self
            .mesh
            .get_or_init(|| {
                let mesh = crate::warp::mesh_grid(
                    &self.grid,
                    Point::from((0.0, 0.0)),
                    self.frame.rect,
                    self.frame.matrix,
                    self.frame.pivot,
                    1.0,
                )?;
                let mesh = if self.frame.back() == crate::present::Back::Nothing {
                    mesh.without_backs()
                } else {
                    mesh
                };
                let bounds = mesh.bounds().to_f64();
                Some((mesh, bounds))
            })
            .as_ref()?;
        // Nowhere near it, which is most of what is asked as a mouse moves.
        let (x, y) = (at.x - bounds.loc.x, at.y - bounds.loc.y);
        if x < -within || y < -within || x > bounds.size.w + within || y > bounds.size.h + within {
            return None;
        }
        let touched = ask(mesh)?;
        let part = self.grid.part;
        Some(Touched {
            uv: (
                part.u0 + touched.uv.0 * (part.u1 - part.u0),
                part.v0 + touched.uv.1 * (part.v1 - part.v0),
            ),
            ..touched
        })
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "a test fails loudly")]
mod tests {
    use super::Plane;
    use crate::{
        mat4::Mat4,
        present::{Frame, logical},
    };

    fn posed(matrix: Mat4) -> Frame {
        Frame {
            rect: logical((300.0, 200.0), (800.0, 600.0)),
            matrix,
            ..Frame::real(smithay::utils::Rectangle::new(
                (300, 200).into(),
                (800, 600).into(),
            ))
        }
    }

    /// **A point is found where the renderer puts it**: every point of the
    /// window through the mesh it is drawn by, and back.
    #[test]
    fn a_point_on_a_plane_is_found_where_it_was_drawn() {
        let frame = posed(
            Mat4::rotate_y(0.7)
                .then(Mat4::rotate_x(-0.3))
                .then(Mat4::translate(40.0, -20.0, -250.0))
                .then(Mat4::perspective(900.0)),
        );
        let plane = Plane::of(&frame).expect("it leans");
        for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.3, 0.8), (1.0, 1.0), (1.2, -0.1)] {
            let (x, y) = (800.0 * (u - 0.5), 600.0 * (v - 0.5));
            #[expect(clippy::cast_possible_truncation, reason = "screen-sized")]
            let (sx, sy) = frame
                .matrix
                .project(x as f32, y as f32, 0.0)
                .expect("in front of the viewer");
            let drawn = (700.0 + f64::from(sx), 500.0 + f64::from(sy));
            let touch = plane.touched(drawn.into()).expect("on the plane");
            assert!(
                (touch.at.x - (700.0 + x)).abs() < 0.05 && (touch.at.y - (500.0 + y)).abs() < 0.05,
                "{touch:?} for {u} {v}"
            );
        }
        // Turned so its right edge goes away, its left one is the nearer.
        let near = |x: f64| plane.touched((x, 500.0).into()).expect("on it").near;
        assert!(near(500.0) > near(800.0), "{} {}", near(500.0), near(800.0));
        assert!(Plane::of(&posed(Mat4::IDENTITY)).is_none());
    }

    #[test]
    fn nothing_behind_the_viewer_is_touched() {
        // Lying like a floor under the viewer: above its horizon there is
        // none of it, and edge on there is none at all.
        let floor = posed(
            Mat4::rotate_x(-1.2)
                .then(Mat4::translate(0.0, 300.0, 0.0))
                .then(Mat4::perspective(600.0)),
        );
        let plane = Plane::of(&floor).expect("it lies");
        assert!(plane.touched((700.0, 820.0).into()).is_some());
        assert!(plane.touched((700.0, -2000.0).into()).is_none());
        let edge =
            posed(Mat4::rotate_y(std::f32::consts::FRAC_PI_2).then(Mat4::perspective(600.0)));
        let edge = Plane::of(&edge).expect("it is turned");
        assert!(edge.touched((720.0, 500.0).into()).is_none_or(|touch| {
            (touch.at.x - 700.0).abs() > 10_000.0 || touch.near.abs() > 500.0
        }));
    }

    /// **A drag is measured along the window's plane**: ten pixels across a
    /// window turned away are more than ten of its own.
    #[test]
    fn a_drag_on_a_plane_is_measured_along_it() {
        let plane = Plane::of(&posed(Mat4::rotate_y(1.0))).expect("it leans");
        let (from, to) = (
            plane.along((700.0, 500.0).into()),
            plane.along((710.0, 500.0).into()),
        );
        assert!((to.x - from.x - 10.0 / 1.0_f64.cos()).abs() < 0.01);
    }
}
