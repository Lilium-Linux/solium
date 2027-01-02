//! Points and directions of the plane: x runs right and y down, so a turn by
//! a positive angle is clockwise on screen, as a pose's `rotate-z` is.

use std::ops::{Add, AddAssign, Mul, Neg, Sub, SubAssign};

/// A point, a direction or a speed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vector {
    pub x: f64,
    pub y: f64,
}

impl Vector {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    #[must_use]
    pub fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y
    }

    /// How much `other` lies round from this one: a lever and a push make the
    /// turn.
    #[must_use]
    pub fn cross(self, other: Self) -> f64 {
        self.x * other.y - self.y * other.x
    }

    #[must_use]
    pub fn length(self) -> f64 {
        self.x.hypot(self.y)
    }

    /// The speed of a point this far from what turns at `spin`.
    #[must_use]
    pub fn turning(self, spin: f64) -> Self {
        Self::new(-spin * self.y, spin * self.x)
    }

    /// A quarter of a turn round.
    #[must_use]
    pub const fn aside(self) -> Self {
        Self::new(-self.y, self.x)
    }

    #[must_use]
    pub const fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

impl Add for Vector {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }
}

impl AddAssign for Vector {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Sub for Vector {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }
}

impl SubAssign for Vector {
    fn sub_assign(&mut self, other: Self) {
        *self = *self - other;
    }
}

impl Mul<f64> for Vector {
    type Output = Self;
    fn mul(self, by: f64) -> Self {
        Self::new(self.x * by, self.y * by)
    }
}

impl Neg for Vector {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y)
    }
}

/// An angle as its sine and cosine, so a box's corners are turned with one
/// reading of them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Turn {
    pub(crate) sin: f64,
    pub(crate) cos: f64,
}

impl Turn {
    pub(crate) fn by(angle: f64) -> Self {
        // Exactly upright is exact, and most boxes are.
        if angle == 0.0 {
            return Self { sin: 0.0, cos: 1.0 };
        }
        let (sin, cos) = angle.sin_cos();
        Self { sin, cos }
    }

    pub(crate) fn of(self, v: Vector) -> Vector {
        Vector::new(
            self.cos * v.x - self.sin * v.y,
            self.sin * v.x + self.cos * v.y,
        )
    }

    /// The other way round.
    pub(crate) fn back(self, v: Vector) -> Vector {
        Vector::new(
            self.cos * v.x + self.sin * v.y,
            self.cos * v.y - self.sin * v.x,
        )
    }
}
