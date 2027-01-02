//! The curve of a corner that eases into its sides (`Solium.smoothing`):
//! [`corner_glsl!`](crate::corner_glsl) on the GPU, and the same arithmetic on
//! the CPU for what draws an outline there.
//!
//! A corner of radius `r` at smoothing `s` leaves each side `a = r (1 + s)`
//! from the box's corner, or from the middle of that side when there is less
//! room ([`reach`]). From there it is a superellipse,
//! `(x/ax)^nx + (y/ay)^ny = 1`, `x` and `y` measured from the point
//! `(ax, ay)` in from the corner. A side's exponent follows from one
//! condition: the corner's middle, at 45 degrees, stays on the circle of
//! radius `r`, whatever `s` is. With both sides alike the middle is
//! `a 2^(-1/n)` along each axis and the circle's is `a - r (1 - 1/sqrt 2)`,
//! so `n = ln 2 / -ln(1 - (1 - 1/sqrt 2) r / a)` ([`power`]). At `a = r`,
//! which is `s = 0` or a side with no room, `n = 2`: the circle itself. Above
//! 2 the outline's bend is nothing where a side ends.

/// The GLSL every shader that cuts by radii is joined with: a rounded box's
/// signed distance, its corners arcs, or at a `smoothing` above 0 bends that
/// ease into the sides, the one definition of the curve on the GPU. A literal,
/// so that a crate anywhere may join it. No name in it begins with `sol_`,
/// which is the prelude's public vocabulary.
#[macro_export]
macro_rules! corner_glsl {
    () => {
        r"
// `at` from the box's middle, `r` already no more than half its shorter side.
float solium_rounded(vec2 at, vec2 half_size, float r, float smoothing) {
    if (smoothing <= 0.0 || r <= 0.0) {
        vec2 p = abs(at) - (half_size - vec2(r));
        return min(max(p.x, p.y), 0.0) + length(max(p, 0.0)) - r;
    }
    vec2 p = abs(at);
    // Each side's reach from the box's corner, and how far into it the point
    // is, in reaches.
    vec2 a = min(vec2(r * (1.0 + smoothing)), half_size);
    vec2 q = (p - (half_size - a)) / a;
    if (min(q.x, q.y) <= 0.0) return max(p.x - half_size.x, p.y - half_size.y);
    // 0.29289... is 1 - 1/sqrt(2).
    vec2 n = log(2.0) / -log(1.0 - (1.0 - sqrt(0.5)) * r / a);
    vec2 f = pow(q, n);
    float sum = f.x + f.y;
    // Too near the inner corner for a float: far inside.
    if (sum <= 0.0) return max(p.x - half_size.x, p.y - half_size.y);
    float m = dot(n, f) / sum;
    float h = pow(sum, 1.0 / m);
    return (h - 1.0) * m * sum / (h * length(n * f / (q * a)));
}
"
    };
}

/// How far from the box's corner a corner of radius `r` leaves a side of half
/// length `half` at `smoothing`.
pub fn reach(r: f64, smoothing: f64, half: f64) -> f64 {
    (r * (1.0 + smoothing)).min(half)
}

/// The exponent of a side that a corner of radius `r`, above 0, leaves `a`,
/// at least `r`, from the box's corner.
pub fn power(r: f64, a: f64) -> f64 {
    std::f64::consts::LN_2 / -(-(1.0 - std::f64::consts::FRAC_1_SQRT_2) * r / a).ln_1p()
}

/// The signed distance of the point `at` from the middle of a box of `half`
/// size whose corner has radius `radius`, negative inside.
pub fn away((x, y): (f64, f64), (w, h): (f64, f64), radius: f64, smoothing: f64) -> f64 {
    let r = radius.min(w.min(h));
    if smoothing <= 0.0 || r <= 0.0 {
        let (px, py) = (x.abs() - (w - r), y.abs() - (h - r));
        return px.max(py).min(0.0) + px.max(0.0).hypot(py.max(0.0)) - r;
    }
    let (px, py) = (x.abs(), y.abs());
    let (ax, ay) = (reach(r, smoothing, w), reach(r, smoothing, h));
    let (qx, qy) = ((px - (w - ax)) / ax, (py - (h - ay)) / ay);
    let straight = (px - w).max(py - h);
    if qx.min(qy) <= 0.0 {
        return straight;
    }
    let (nx, ny) = (power(r, ax), power(r, ay));
    let (fx, fy) = (qx.powf(nx), qy.powf(ny));
    let sum = fx + fy;
    if sum <= 0.0 {
        return straight;
    }
    let m = (nx * fx + ny * fy) / sum;
    let level = sum.powf(1.0 / m);
    (level - 1.0) * m * sum / (level * (nx * fx / (qx * ax)).hypot(ny * fy / (qy * ay)))
}

#[cfg(test)]
mod tests {
    use super::{away, power, reach};

    /// A 320x320 box with corners of 54.
    const HALF: (f64, f64) = (160.0, 160.0);

    /// How far inside the box's right side the outline is, at height `y` from
    /// the middle, at `smoothing`.
    fn inset(y: f64, smoothing: f64) -> f64 {
        let (mut low, mut high) = (0.0, HALF.0);
        for _ in 0..60 {
            let middle = f64::midpoint(low, high);
            if away((middle, y), HALF, 54.0, smoothing) < 0.0 {
                low = middle;
            } else {
                high = middle;
            }
        }
        HALF.0 - low
    }

    /// **At 0 it is the arc**, and the same signed distance as before.
    #[test]
    fn a_corner_with_no_smoothing_is_an_arc() {
        for (x, y) in [
            (150.0_f64, 150.0_f64),
            (159.0, 20.0),
            (0.0, 0.0),
            (170.0, 140.0),
        ] {
            let (px, py) = (x - 106.0, y - 106.0);
            let arc = px.max(py).min(0.0) + px.max(0.0).hypot(py.max(0.0)) - 54.0;
            assert!((away((x, y), HALF, 54.0, 0.0) - arc).abs() < 1e-12);
        }
        assert!(inset(106.0, 0.0) < 1e-9, "straight up to the arc's end");
    }

    /// **Above 0 the corner's middle stays on the arc, and its side is
    /// straight from `r (1 + s)`** of the box's corner.
    #[test]
    fn a_smoothed_corner_meets_the_arc_in_the_middle_and_the_side_further_out() {
        let diagonal = 106.0 + 54.0 / 2.0_f64.sqrt();
        for smoothing in [0.25, 0.8, 1.0] {
            assert!(away((diagonal, diagonal), HALF, 54.0, smoothing).abs() < 1e-9);
            let end = 160.0 - 54.0 * (1.0 + smoothing);
            assert!(inset(end - 0.01, smoothing) < 1e-9);
            assert!(inset(end + 8.0, smoothing) > 1e-6, "bending already");
        }
        assert!(
            inset(106.0, 1.0) > 0.4,
            "past the arc's end it is inside it"
        );
    }

    /// **The curve's numbers**, which the GLSL is held to by its text.
    #[test]
    fn the_curves_numbers_are_the_references() {
        let square = (160.0, 160.0);
        let tall = (66.0, 180.0);
        let diagonal = (144.183_766_184_073_56, 144.183_766_184_073_56);
        for (at, half, r, smoothing, expected) in [
            (diagonal, square, 54.0, 0.8, 0.0),
            ((159.0, 80.0), square, 54.0, 0.8, -0.971_095_330_165_430_3),
            ((150.0, 140.0), square, 54.0, 0.8, 1.756_831_114_386_481_7),
            ((40.0, 170.0), tall, 66.0, 0.25, 2.672_727_082_625_783_6),
            ((60.0, 100.0), tall, 66.0, 0.8, -5.574_228_074_432_854),
        ] {
            let got = away(at, half, r, smoothing);
            assert!(
                (got - expected).abs() < 1e-9,
                "{at:?} at {smoothing}: {got}"
            );
        }
        assert!((power(54.0, 97.2) - 3.902_968_023_197_670_4).abs() < 1e-12);
        assert!((power(54.0, 54.0) - 2.0).abs() < 1e-12, "the circle");
        assert!((reach(54.0, 0.8, 160.0) - 97.2).abs() < 1e-12);
        assert!(
            (reach(54.0, 0.8, 60.0) - 60.0).abs() < 1e-12,
            "a short side"
        );
    }

    /// The shader's formula is this one.
    #[test]
    fn the_shader_is_the_same_curve() {
        let glsl = crate::corner_glsl!();
        for line in [
            "vec2 a = min(vec2(r * (1.0 + smoothing)), half_size);",
            "vec2 q = (p - (half_size - a)) / a;",
            "if (min(q.x, q.y) <= 0.0) return max(p.x - half_size.x, p.y - half_size.y);",
            "vec2 n = log(2.0) / -log(1.0 - (1.0 - sqrt(0.5)) * r / a);",
            "vec2 f = pow(q, n);",
            "float m = dot(n, f) / sum;",
            "float h = pow(sum, 1.0 / m);",
            "return (h - 1.0) * m * sum / (h * length(n * f / (q * a)));",
        ] {
            assert!(glsl.contains(line), "{line}");
        }
    }
}
