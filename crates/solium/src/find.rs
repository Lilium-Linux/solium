//! Where in a picture another one is: a cover in the window of what plays it,
//! an icon in a page. `Thumbnail { find }` asks (`state/find.rs`), and a scene
//! that has an item of the same picture can begin with it exactly where the
//! window has it.
//!
//! The sought picture is taken as a square of a few means a side, and
//! looked for at every size and place by how alike the two vary, so one that
//! is dimmed, tinted or has its corners cut is still it, and a plain patch of
//! colour is nothing. All of it is sums over rectangles, which a table of sums
//! answers at once whatever their size.

/// How many means a side the sought picture is first looked for with, how many
/// it is then known by, and how many its exact place is settled with.
const ROUGH: usize = 4;
const SIDE: usize = 8;
const MOST: usize = 16;
/// What the sought picture is handed over as: three bytes a pixel, this many
/// a side.
pub(crate) const HANDED: usize = 32;
/// The smallest it is looked for at, in pixels: below this an icon and a
/// letter are alike.
const SMALLEST: f64 = 30.0;
/// From one size looked for to the next.
const GROWS: f64 = 1.1;
/// How alike, of 1, one is taken to be it; and, before its place is settled,
/// what is worth each closer look.
const IS: f32 = 0.92;
const CLOSE: f32 = 0.85;
const NEAR: f32 = 0.62;
const HINT: f32 = 0.66;
/// How much more or less alike it may be and still be where it was: a middle
/// of a picture is much like all of it, but not as much as itself.
const SAME: f32 = 0.01;
/// How far beside it, in pixels, it is to be less alike.
const BESIDE: f64 = 1.5;
/// How many of the best are looked at closely, and how many are told.
const CLOSELY: usize = 24;
const TOLD: usize = 6;
/// The largest side a picture is looked through at; a larger one is halved
/// until it is.
const LARGEST: usize = 2600;

/// Where one is, in the pixels of the picture looked through, and how alike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Found {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) side: f64,
    pub(crate) like: f32,
}

/// Values with their mean taken out and a length of 1, or `None` for ones
/// that hardly vary: two such are as alike as their product says.
fn varying<const N: usize>(mut of: [f32; N]) -> Option<[f32; N]> {
    let mean = of.iter().sum::<f32>() / N as f32;
    for each in &mut of {
        *each -= mean;
    }
    let length = of.iter().map(|each| each * each).sum::<f32>().sqrt();
    // Less than three levels of 255 a mean: nothing to tell it by.
    if length < 3.0 * (N as f32).sqrt() {
        return None;
    }
    for each in &mut of {
        *each /= length;
    }
    Some(of)
}

fn alike<const N: usize>(a: &[f32; N], b: &[f32; N]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

const FINE: usize = SIDE * SIDE * 3;
const FINEST: usize = MOST * MOST * 3;
const COARSE: usize = ROUGH * ROUGH;

/// Sums of a picture's red, green and blue from its top left to every pixel,
/// and of its lightness, which is in a table of its own as it is what most of
/// the looking is done by.
struct Sums {
    width: usize,
    height: usize,
    of: Vec<[u32; 3]>,
    light: Vec<u32>,
}

impl Sums {
    /// Of `width` by `height` pixels of four bytes, red first, or three.
    fn new(pixels: &[u8], width: usize, height: usize, bytes: usize) -> Option<Self> {
        if width == 0 || height == 0 || pixels.len() < width * height * bytes || bytes < 3 {
            return None;
        }
        let across = width + 1;
        let mut of = vec![[0_u32; 3]; across * (height + 1)];
        let mut light = vec![0_u32; across * (height + 1)];
        for (y, row) in pixels.chunks_exact(width * bytes).take(height).enumerate() {
            let (above, below) = of.split_at_mut((y + 1) * across);
            let above = above.get(y * across + 1..)?;
            let below = below.get_mut(1..across)?;
            let (lit, next) = light.split_at_mut((y + 1) * across);
            let lit = lit.get(y * across + 1..)?;
            let next = next.get_mut(1..across)?;
            let (mut run, mut bright) = ([0_u32; 3], 0_u32);
            let pixels = row.chunks_exact(bytes).zip(above.iter().zip(below));
            for ((pixel, (above, into)), (lit, next)) in pixels.zip(lit.iter().zip(next)) {
                let &[r, g, b, ..] = pixel else { continue };
                let [r, g, b] = [r, g, b].map(u32::from);
                // Wrapping: only differences are read, and those of a
                // rectangle smaller than 16 million pixels fit.
                for ((run, value), (above, into)) in
                    run.iter_mut().zip([r, g, b]).zip(above.iter().zip(into))
                {
                    *run = run.wrapping_add(value);
                    *into = above.wrapping_add(*run);
                }
                bright = bright.wrapping_add((r + 2 * g + b) / 4);
                *next = lit.wrapping_add(bright);
            }
        }
        Some(Self {
            width,
            height,
            of,
            light,
        })
    }

    fn at(&self, x: usize, y: usize) -> [u32; 3] {
        let index = y.min(self.height) * (self.width + 1) + x.min(self.width);
        self.of.get(index).copied().unwrap_or_default()
    }

    /// The sum up to a place between pixels, of each colour.
    fn between(&self, x: f64, y: f64) -> [f64; 3] {
        let (left, top) = (x.floor().max(0.0), y.floor().max(0.0));
        let (fx, fy) = (x - left, y - top);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "inside the picture, and not below 0"
        )]
        let (left, top) = (left as usize, top as usize);
        let corner = self.at(left, top);
        let others = [(1, 0), (0, 1), (1, 1)].map(|(dx, dy)| self.at(left + dx, top + dy));
        let mut out = [0.0; 3];
        for (index, out) in out.iter_mut().enumerate() {
            let base = corner.get(index).copied().unwrap_or(0);
            let [right, below, across] = others
                .map(|each| f64::from(each.get(index).copied().unwrap_or(0).wrapping_sub(base)));
            // From the corner, so what wrapped is not seen.
            *out = f64::from(base)
                + right * fx * (1.0 - fy)
                + below * fy * (1.0 - fx)
                + across * fx * fy;
        }
        out
    }

    /// The square at `x`, `y` as the few means of lightness it is first
    /// looked for by; `None` for one not all in the picture.
    fn rough(&self, x: usize, y: usize, side: usize) -> Option<[f32; COARSE]> {
        let across = self.width + 1;
        let mut out = [0.0; COARSE];
        let edge = |index: usize| side * index / ROUGH;
        let line = |index: usize| {
            let from = (y + edge(index)) * across + x;
            self.light.get(from..=from + side)
        };
        let mut above = line(0)?;
        for (row, out) in out.as_chunks_mut::<ROUGH>().0.iter_mut().enumerate() {
            let below = line(row + 1)?;
            let down = edge(row + 1) - edge(row);
            let sum = |at: usize| Some(below.get(at)?.wrapping_sub(*above.get(at)?));
            let mut left = sum(0)?;
            for (column, out) in out.iter_mut().enumerate() {
                let right = sum(edge(column + 1))?;
                let cells = down * (edge(column + 1) - edge(column));
                *out = right.wrapping_sub(left) as f32 / cells as f32;
                left = right;
            }
            above = below;
        }
        Some(out)
    }

    /// The square as it is compared: the means of its cells, those at its
    /// corners left out, which are where a picture is rounded.
    #[expect(clippy::cast_possible_truncation, reason = "means of bytes")]
    fn fine<const SIDE: usize, const OF: usize>(&self, x: f64, y: f64, side: f64) -> [f32; OF] {
        let cell = side / SIDE as f64;
        let over = cell * cell;
        let mut sums = [[[0.0_f64; 3]; MOST + 1]; MOST + 1];
        for (row, sums) in sums.iter_mut().take(SIDE + 1).enumerate() {
            for (column, sum) in sums.iter_mut().take(SIDE + 1).enumerate() {
                *sum = self.between(x + cell * column as f64, y + cell * row as f64);
            }
        }
        let mut out = [0.0; OF];
        for (index, out) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let (column, row) = (index % SIDE, index / SIDE);
            for (channel, out) in out.iter_mut().enumerate() {
                let sum = (sums[row + 1][column + 1][channel] - sums[row][column + 1][channel])
                    - (sums[row + 1][column][channel] - sums[row][column][channel]);
                *out = (sum / over) as f32;
            }
        }
        // A corner says what its neighbours do.
        for (corner, beside) in [
            (0, 1),
            (SIDE - 1, SIDE - 2),
            (SIDE * (SIDE - 1), SIDE * (SIDE - 1) + 1),
            (SIDE * SIDE - 1, SIDE * SIDE - 2),
        ] {
            for channel in 0..3 {
                out[corner * 3 + channel] = out[beside * 3 + channel];
            }
        }
        out
    }
}

/// A picture to look for.
#[derive(Clone, Debug)]
pub(crate) struct Sought {
    finest: [f32; FINEST],
    fine: [f32; FINE],
    rough: [f32; COARSE],
}

impl Sought {
    /// From [`HANDED`] by [`HANDED`] pixels of three bytes. `None` for a plain
    /// one, which is found everywhere and nowhere.
    /// `tests::a_plain_picture_is_not_looked_for`.
    pub(crate) fn new(pixels: &[u8]) -> Option<Self> {
        let sums = Sums::new(pixels, HANDED, HANDED, 3)?;
        Some(Self {
            finest: varying(sums.fine::<MOST, FINEST>(0.0, 0.0, HANDED as f64))?,
            fine: varying(sums.fine::<SIDE, FINE>(0.0, 0.0, HANDED as f64))?,
            rough: varying(sums.rough(0, 0, HANDED)?)?,
        })
    }

    /// How alike the square there is, by [`SIDE`] means a side or, `closely`,
    /// by [`MOST`].
    fn like(&self, sums: &Sums, (x, y, side): (f64, f64, f64), closely: bool) -> f32 {
        let (width, height) = (sums.width as f64, sums.height as f64);
        if x < 0.0 || y < 0.0 || x + side > width || y + side > height {
            return 0.0;
        }
        if closely {
            varying(sums.fine::<MOST, FINEST>(x, y, side))
                .map_or(0.0, |finest| alike(&self.finest, &finest))
        } else {
            varying(sums.fine::<SIDE, FINE>(x, y, side))
                .map_or(0.0, |fine| alike(&self.fine, &fine))
        }
    }

    /// The place and the size near `from` it is most like at: steps of half,
    /// each way, until they are a tenth of a pixel.
    fn settle(&self, sums: &Sums, from: Found, closely: bool) -> Found {
        let mut best = from;
        best.like = self.like(sums, (best.x, best.y, best.side), closely);
        let coarse = (from.side / 12.0).max(1.0);
        let (mut step, last) = if closely {
            (coarse / 4.0, 0.1)
        } else {
            (coarse, coarse / 4.0)
        };
        while step > last {
            let mut moved = false;
            for (dx, dy, grown) in [
                (step, 0.0, 0.0),
                (-step, 0.0, 0.0),
                (0.0, step, 0.0),
                (0.0, -step, 0.0),
                // From its middle, and from either end.
                (-step / 2.0, -step / 2.0, step),
                (step / 2.0, step / 2.0, -step),
                (0.0, 0.0, step),
                (0.0, 0.0, -step),
                (-step, -step, step),
                (step, step, -step),
            ] {
                let (x, y, side) = (best.x + dx, best.y + dy, best.side + grown);
                if side < SMALLEST / 2.0 {
                    continue;
                }
                let like = self.like(sums, (x, y, side), closely);
                if like > best.like + 1e-5 {
                    best = Found { x, y, side, like };
                    moved = true;
                }
            }
            if !moved {
                step /= 2.0;
            }
        }
        best
    }
}

/// Every place in a picture of `width` by `height` pixels of four bytes, red
/// first, that shows `sought`, the most alike first.
/// `tests::a_picture_is_found_where_it_is_and_as_large_as_it_is`.
pub(crate) fn find(sought: &Sought, pixels: &[u8], width: usize, height: usize) -> Vec<Found> {
    let mut halved = 1_usize;
    let mut smaller = Vec::new();
    let (mut w, mut h) = (width, height);
    while w.max(h) > LARGEST {
        let from: &[u8] = if smaller.is_empty() { pixels } else { &smaller };
        smaller = half(from, w, h);
        (w, h) = (w / 2, h / 2);
        halved *= 2;
    }
    let from: &[u8] = if smaller.is_empty() { pixels } else { &smaller };
    let Some(sums) = Sums::new(from, w, h, 4) else {
        return Vec::new();
    };
    let mut near: Vec<Found> = Vec::new();
    let mut side = SMALLEST;
    while side <= w.min(h) as f64 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a side in pixels"
        )]
        let whole = side as usize;
        let step = (whole / 9).max(1);
        for y in (0..=h - whole).step_by(step) {
            for x in (0..=w - whole).step_by(step) {
                let hint = sums
                    .rough(x, y, whole)
                    .and_then(varying)
                    .map_or(0.0, |rough| alike(&sought.rough, &rough));
                if hint < HINT {
                    continue;
                }
                let (x, y, side) = (x as f64, y as f64, whole as f64);
                let like = sought.like(&sums, (x, y, side), false);
                if like > NEAR {
                    keep(&mut near, Found { x, y, side, like }, CLOSELY);
                }
            }
        }
        side *= GROWS;
    }
    let mut found = Vec::new();
    for each in near {
        let each = sought.settle(&sums, each, false);
        if each.like < CLOSE {
            continue;
        }
        let each = sought.settle(&sums, each, true);
        if each.like >= IS {
            keep(&mut found, each, TOLD);
        }
    }
    let back = halved as f64;
    for each in &mut found {
        each.x *= back;
        each.y *= back;
        each.side *= back;
    }
    found
}

/// Whether `sought` is still where it was found in a picture of `width` by
/// `height` pixels of four bytes: as alike as it was, and nothing beside it
/// more so. No more of the picture is read than is there. `tests::one_that_is_still_there_is_not_looked_for_again`,
/// `tests::one_that_grew_round_its_place_is_looked_for_again`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixels inside the picture, and not below 0"
)]
pub(crate) fn still(
    sought: &Sought,
    pixels: &[u8],
    (width, height): (usize, usize),
    at: &Found,
) -> bool {
    let (left, top) = (
        (at.x - BESIDE).max(0.0) as usize,
        (at.y - BESIDE).max(0.0) as usize,
    );
    let right = ((at.x + at.side + BESIDE).ceil() as usize + 1).min(width);
    let bottom = ((at.y + at.side + BESIDE).ceil() as usize + 1).min(height);
    if right <= left || bottom <= top {
        return false;
    }
    let mut there = Vec::with_capacity((right - left) * (bottom - top) * 4);
    for row in pixels.chunks_exact(width * 4).take(bottom).skip(top) {
        there.extend_from_slice(row.get(left * 4..right * 4).unwrap_or_default());
    }
    Sums::new(&there, right - left, bottom - top, 4).is_some_and(|sums| {
        let (x, y, side) = (at.x - left as f64, at.y - top as f64, at.side);
        let like = sought.like(&sums, (x, y, side), true);
        like >= IS
            && (like - at.like).abs() <= SAME
            && [
                (BESIDE, 0.0, 0.0),
                (-BESIDE, 0.0, 0.0),
                (0.0, BESIDE, 0.0),
                (0.0, -BESIDE, 0.0),
                (-BESIDE, -BESIDE, 2.0 * BESIDE),
                (BESIDE, BESIDE, -2.0 * BESIDE),
            ]
            .into_iter()
            .all(|(dx, dy, grown)| sought.like(&sums, (x + dx, y + dy, side + grown), true) <= like)
    })
}

/// Put `one` among `kept`, the most alike first and at most `most`: of two
/// over each other, the one that is more alike.
fn keep(kept: &mut Vec<Found>, one: Found, most: usize) {
    let over = |a: &Found, b: &Found| {
        let across = (a.x + a.side).min(b.x + b.side) - a.x.max(b.x);
        let down = (a.y + a.side).min(b.y + b.side) - a.y.max(b.y);
        across > 0.0 && down > 0.0 && across * down > 0.3 * a.side.min(b.side).powi(2)
    };
    if kept
        .iter()
        .any(|each| each.like >= one.like && over(each, &one))
    {
        return;
    }
    kept.retain(|each| !over(each, &one));
    let at = kept.partition_point(|each| each.like >= one.like);
    kept.insert(at, one);
    kept.truncate(most);
}

/// Half as large: each pixel the mean of four.
fn half(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(width / 2 * (height / 2) * 4);
    for rows in pixels.chunks_exact(width * 4 * 2).take(height / 2) {
        let (upper, lower) = rows.split_at(width * 4);
        for (upper, lower) in upper
            .as_chunks::<8>()
            .0
            .iter()
            .zip(lower.as_chunks::<8>().0)
        {
            for channel in 0..4 {
                let sum: u32 = [upper, lower]
                    .iter()
                    .flat_map(|row| [row.get(channel), row.get(channel + 4)])
                    .map(|value| value.map_or(0, |value| u32::from(*value)))
                    .sum();
                out.push(u8::try_from(sum / 4).unwrap_or(u8::MAX));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{HANDED, Sought, find, still};

    /// A picture with a little of everything in it, at `u`, `v` from 0 to 1.
    fn cover(u: f64, v: f64) -> [f64; 3] {
        let sun = if (u - 0.6).hypot(v - 0.45) < 0.16 {
            120.0
        } else {
            0.0
        };
        let hills = if v > 0.62 + 0.08 * (u * 9.0).sin() {
            -60.0
        } else {
            0.0
        };
        [
            90.0 + 110.0 * v + sun + hills,
            40.0 + 50.0 * v + sun + hills / 2.0,
            130.0 - 60.0 * v + sun / 2.0 + hills / 3.0,
        ]
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a test's colours"
    )]
    fn byte(value: f64) -> u8 {
        value.clamp(0.0, 255.0) as u8
    }

    fn sought() -> Sought {
        let mut pixels = Vec::new();
        for y in 0..HANDED {
            for x in 0..HANDED {
                // The mean of the pixel, as a picture made small has it.
                let mut sum = [0.0; 3];
                for step in 0..64 {
                    let at = |each: usize, step: usize| {
                        (each as f64 + (step as f64 + 0.5) / 8.0) / HANDED as f64
                    };
                    let one = cover(at(x, step % 8), at(y, step / 8));
                    for (sum, one) in sum.iter_mut().zip(one) {
                        *sum += one / 64.0;
                    }
                }
                pixels.extend(sum.map(byte));
            }
        }
        Sought::new(&pixels).expect("it varies")
    }

    /// A window with lines of text and a gradient, and the cover at each of
    /// `at`: x, y, side and how bright.
    fn window(width: usize, height: usize, at: &[(f64, f64, f64, f64)]) -> Vec<u8> {
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let text = (y / 9) % 3 == 0 && (x * 7 + y / 9 * 31) % 11 < 5;
                let mut colour = [24.0 + px / 40.0, 26.0 + py / 40.0, 30.0];
                if text {
                    colour = [200.0, 200.0, 205.0];
                }
                for (left, top, side, bright) in at {
                    let (u, v) = ((px - left) / side, (py - top) / side);
                    if (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) {
                        // Its corners are cut.
                        let corner = (u.min(1.0 - u) + v.min(1.0 - v)) < 0.06;
                        if !corner {
                            colour = cover(u, v).map(|each| each * bright);
                        }
                    }
                }
                pixels.extend(colour.map(byte));
                pixels.push(255);
            }
        }
        pixels
    }

    /// **A picture is found where it is and as large as it is**, to less than
    /// a pixel, small or large, dimmed, and with its corners cut; each of
    /// several; and nothing where it is not.
    #[test]
    fn a_picture_is_found_where_it_is_and_as_large_as_it_is() {
        let at = [(16.0, 524.0, 56.0, 1.0), (430.0, 90.0, 303.0, 0.7)];
        let pixels = window(900, 600, &at);
        let found = find(&sought(), &pixels, 900, 600);
        assert_eq!(found.len(), 2, "{found:?}");
        for (x, y, side, _) in at {
            let near = found.iter().any(|each| {
                (each.x - x).abs() < 0.8
                    && (each.y - y).abs() < 0.8
                    && (each.side - side).abs() < 1.0
            });
            assert!(near, "{x}, {y}, {side} in {found:?}");
        }
        assert_eq!(
            find(&sought(), &window(900, 600, &[]), 900, 600),
            Vec::new()
        );
    }

    /// **One that is still there is not looked for again**, and one that has
    /// gone, or has moved, is.
    #[test]
    fn one_that_is_still_there_is_not_looked_for_again() {
        let pixels = window(900, 600, &[(16.0, 524.0, 56.0, 1.0)]);
        let found = find(&sought(), &pixels, 900, 600);
        let [one] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert!(still(&sought(), &pixels, (900, 600), one));
        let moved = window(900, 600, &[(16.0, 500.0, 56.0, 1.0)]);
        assert!(!still(&sought(), &moved, (900, 600), one));
        assert!(!still(&sought(), &window(900, 600, &[]), (900, 600), one));
    }

    /// **One that grew where it was is looked for again**: a page that is laid
    /// out anew has the picture larger round its old place, and a middle of it
    /// is much like all of it.
    #[test]
    fn one_that_grew_round_its_place_is_looked_for_again() {
        let before = window(900, 600, &[(300.0, 200.0, 200.0, 1.0)]);
        let found = find(&sought(), &before, 900, 600);
        let [one] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert!(still(&sought(), &before, (900, 600), one));
        for (x, y, side) in [
            (290.0, 190.0, 216.0),
            (285.0, 190.0, 222.0),
            (296.0, 195.0, 208.0),
        ] {
            let after = window(900, 600, &[(x, y, side, 1.0)]);
            assert!(
                !still(&sought(), &after, (900, 600), one),
                "{side} is not {one:?}"
            );
        }
    }

    /// **A large screen is looked through halved**, and what is found is told
    /// in its own pixels.
    #[test]
    fn a_large_screen_is_looked_through_halved() {
        let pixels = window(3000, 700, &[(1800.0, 210.0, 240.0, 1.0)]);
        let found = find(&sought(), &pixels, 3000, 700);
        let [one] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert!(
            (one.x - 1800.0).abs() < 2.0 && (one.side - 240.0).abs() < 2.5,
            "{one:?}"
        );
    }

    #[test]
    fn a_plain_picture_is_not_looked_for() {
        assert!(Sought::new(&[77; HANDED * HANDED * 3]).is_none());
        assert!(Sought::new(&[77; 12]).is_none());
    }
}
