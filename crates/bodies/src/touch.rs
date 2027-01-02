//! Where two boxes touch, or a box and a wall: at most two points, which is
//! all an edge lying on another needs to stay still on it.

use crate::vector::{Turn, Vector};

/// How near two edges are before they are held apart: a contact is known a
/// little before it is made, so two boxes at rest on each other stay two
/// boxes touching rather than coming apart and meeting again.
pub(crate) const MARGIN: f64 = 1.0;

/// How much deeper another face has to be before the boxes are taken to meet
/// there instead: without it two faces as deep as each other would take turns.
const PREFER: f64 = 0.1;

/// A box somewhere, turned.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    pub(crate) at: Vector,
    pub(crate) half: Vector,
    pub(crate) turn: Turn,
}

impl Shape {
    /// The corner by its number, clockwise from the top left one.
    fn corner(&self, number: u32) -> Vector {
        let (x, y) = match number & 3 {
            0 => (-self.half.x, -self.half.y),
            1 => (self.half.x, -self.half.y),
            2 => (self.half.x, self.half.y),
            _ => (-self.half.x, self.half.y),
        };
        self.at + self.turn.of(Vector::new(x, y))
    }

    /// How far it reaches either way along each axis of the screen.
    pub(crate) fn reach(&self) -> Vector {
        let (sin, cos) = (self.turn.sin.abs(), self.turn.cos.abs());
        Vector::new(
            self.half.x * cos + self.half.y * sin,
            self.half.x * sin + self.half.y * cos,
        )
    }
}

/// One point of a touch.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Spot {
    pub(crate) at: Vector,
    /// How far apart they are there; less than nothing, how deep.
    pub(crate) gap: f64,
    /// Which corner and which face made it, so the next step knows it again.
    pub(crate) key: u32,
}

/// Where two things touch.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Touch {
    /// From the first to the second.
    pub(crate) normal: Vector,
    pub(crate) spots: [Spot; 2],
    pub(crate) count: usize,
}

impl Touch {
    const fn along(normal: Vector) -> Self {
        Self {
            normal,
            spots: [Spot {
                at: Vector::ZERO,
                gap: 0.0,
                key: 0,
            }; 2],
            count: 0,
        }
    }

    /// Add a spot, or take it in place of the shallower of two.
    fn add(&mut self, spot: Spot) {
        if let Some(free) = self.spots.get_mut(self.count) {
            *free = spot;
            self.count += 1;
        } else if let Some(shallow) = self
            .spots
            .iter_mut()
            .max_by(|a, b| a.gap.total_cmp(&b.gap))
            .filter(|shallow| shallow.gap > spot.gap)
        {
            *shallow = spot;
        }
    }

    fn found(self) -> Option<Self> {
        (self.count > 0).then_some(self)
    }
}

/// Where a box meets a wall it is to stay on this side of: `out` is the way
/// through the wall, and `limit` how far along that way it stands. Each corner
/// is asked by itself, so however far through it a box is, it is brought back
/// the right way.
pub(crate) fn wall(shape: &Shape, out: Vector, limit: f64) -> Option<Touch> {
    let mut touch = Touch::along(out);
    for number in 0..4 {
        let at = shape.corner(number);
        let gap = limit - at.dot(out);
        if gap <= MARGIN {
            touch.add(Spot {
                at,
                gap,
                key: number,
            });
        }
    }
    touch.found()
}

/// The face of `a` that `b` is furthest out of, or least deep in: how far,
/// which face, and the way out of it.
fn face(a: &Shape, b: &Shape) -> (f64, u32, Vector) {
    let apart = a.turn.back(b.at - a.at);
    // `b`'s reach along each of `a`'s own axes.
    let cos = (a.turn.cos * b.turn.cos + a.turn.sin * b.turn.sin).abs();
    let sin = (a.turn.cos * b.turn.sin - a.turn.sin * b.turn.cos).abs();
    let across = apart.x.abs() - a.half.x - (b.half.x * cos + b.half.y * sin);
    let down = apart.y.abs() - a.half.y - (b.half.x * sin + b.half.y * cos);
    if across > down {
        let (number, x) = if apart.x < 0.0 { (3, -1.0) } else { (1, 1.0) };
        (across, number, a.turn.of(Vector::new(x, 0.0)))
    } else {
        let (number, y) = if apart.y < 0.0 { (0, -1.0) } else { (2, 1.0) };
        (down, number, a.turn.of(Vector::new(0.0, y)))
    }
}

/// Where two boxes touch.
pub(crate) fn boxes(a: &Shape, b: &Shape) -> Option<Touch> {
    let first = face(a, b);
    if first.0 > MARGIN {
        return None;
    }
    let second = face(b, a);
    if second.0 > MARGIN {
        return None;
    }
    let flipped = second.0 > first.0 + PREFER;
    let (flat, other, (_, number, out)) = if flipped {
        (b, a, second)
    } else {
        (a, b, first)
    };
    // The edge of the other box that faces this one the most: the one whose
    // own way out is the most against this one's.
    let facing = other.turn.back(out);
    let edge = if facing.x.abs() > facing.y.abs() {
        if facing.x > 0.0 { 3 } else { 1 }
    } else if facing.y > 0.0 {
        0
    } else {
        2
    };
    let along = out.aside();
    let (room, depth) = if number % 2 == 1 {
        (flat.half.y, flat.half.x)
    } else {
        (flat.half.x, flat.half.y)
    };
    // That edge, cut to where this face is under it.
    let (from, to) = (other.corner(edge), other.corner(edge + 1));
    let (start, end) = ((from - flat.at).dot(along), (to - flat.at).dot(along));
    let length = end - start;
    let mut touch = Touch::along(if flipped { -out } else { out });
    for (own, place, bound) in [(edge, 0.0, start), ((edge + 1) & 3, 1.0, end)] {
        let held = bound.clamp(-room, room);
        let (part, cut) = if (held - bound).abs() < f64::EPSILON {
            (place, 0)
        } else if length.abs() > f64::EPSILON {
            ((held - start) / length, 1)
        } else {
            continue;
        };
        if !(-1e-9..=1.0 + 1e-9).contains(&part) {
            continue;
        }
        let at = from + (to - from) * part;
        let gap = (at - flat.at).dot(out) - depth;
        if gap <= MARGIN {
            touch.add(Spot {
                at,
                gap,
                key: own | (number << 2) | (cut << 4) | (u32::from(flipped) << 5),
            });
        }
    }
    touch.found()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(x: f64, y: f64, w: f64, h: f64, angle: f64) -> Shape {
        Shape {
            at: Vector::new(x, y),
            half: Vector::new(w / 2.0, h / 2.0),
            turn: Turn::by(angle),
        }
    }

    /// **A box on another touches it along the edge they share**, at both its
    /// ends, and the way between them is from the first to the second whichever
    /// is asked first.
    #[test]
    fn a_box_on_another_touches_it_at_both_ends_of_the_edge_they_share() {
        let floor = shape(0.0, 0.0, 400.0, 100.0, 0.0);
        let on = shape(100.0, -99.0, 300.0, 100.0, 0.0);
        let touch = boxes(&floor, &on).expect("they touch");
        assert_eq!(touch.count, 2);
        assert!((touch.normal.y + 1.0).abs() < 1e-9, "{:?}", touch.normal);
        let mut across: Vec<f64> = touch.spots.iter().map(|spot| spot.at.x).collect();
        across.sort_by(f64::total_cmp);
        assert_eq!(across, [-50.0, 200.0]);
        assert!(touch.spots.iter().all(|spot| (spot.gap + 1.0).abs() < 1e-9));
        let back = boxes(&on, &floor).expect("they touch");
        assert!((back.normal.y - 1.0).abs() < 1e-9, "{:?}", back.normal);
    }

    /// **Boxes apart do not touch**, a turned one by where its corners are and
    /// not by the rectangle round it.
    #[test]
    fn a_turned_box_touches_where_its_corner_is() {
        let box_ = shape(0.0, 0.0, 200.0, 200.0, 0.0);
        let angle = std::f64::consts::FRAC_PI_4;
        // A diamond beside the box's corner: the rectangles round them overlap.
        assert!(boxes(&box_, &shape(180.0, 180.0, 200.0, 200.0, angle)).is_none());
        let side = boxes(&box_, &shape(240.0, 0.0, 200.0, 200.0, angle)).expect("its corner is in");
        assert_eq!(side.count, 1);
        assert!((side.normal.x - 1.0).abs() < 1e-9);
        assert!((side.spots[0].gap - (240.0 - 100.0 - 20000f64.sqrt())).abs() < 1e-6);
    }
}
