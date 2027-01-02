//! A captured screen as the picture an agent is sent.

/// A picture, three bytes a pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<u8>,
}

/// A rectangle of a picture, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The size `width` by `height` is sent at: no side longer than `edge`.
/// `tests::a_screen_is_fitted_to_the_longest_side_allowed`.
pub(crate) fn fitted(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let longest = width.max(height).max(1);
    if longest <= edge {
        return (width, height);
    }
    let of = |side: u32| {
        u32::try_from(u64::from(side) * u64::from(edge) / u64::from(longest))
            .unwrap_or(edge)
            .max(1)
    };
    (of(width), of(height))
}

impl Picture {
    fn at(&self, x: u32, y: u32) -> [u32; 3] {
        let at = (y as usize * self.width as usize + x as usize) * 3;
        match self.pixels.get(at..at + 3) {
            Some(&[red, green, blue]) => [red.into(), green.into(), blue.into()],
            _ => [0; 3],
        }
    }

    /// `region` of it at `width` by `height`, each pixel the mean of what it
    /// covers. `tests::a_smaller_picture_is_the_mean_of_what_it_covers`.
    pub(crate) fn scaled(&self, region: Region, width: u32, height: u32) -> Self {
        let span = |index: u32, of: u32, over: u32, start: u32, end: u32| {
            let edge = |index: u32| {
                u32::try_from(u64::from(index) * u64::from(over) / u64::from(of.max(1)))
                    .unwrap_or(over)
            };
            let from = (start + edge(index)).min(end.saturating_sub(1));
            let to = (start + edge(index + 1)).clamp(from + 1, end.max(from + 1));
            from..to
        };
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
        for y in 0..height {
            let rows = span(y, height, region.height, region.y, self.height);
            for x in 0..width {
                let mut sum = [0_u32; 3];
                let mut count = 0_u32;
                for row in rows.clone() {
                    for column in span(x, width, region.width, region.x, self.width) {
                        for (sum, value) in sum.iter_mut().zip(self.at(column, row)) {
                            *sum += value;
                        }
                        count += 1;
                    }
                }
                pixels.extend(sum.map(|sum| u8::try_from(sum / count.max(1)).unwrap_or(u8::MAX)));
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    /// It as a PNG file.
    pub(crate) fn png(&self) -> Result<Vec<u8>, String> {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder
            .write_header()
            .and_then(|mut writer| {
                writer.write_image_data(&self.pixels)?;
                writer.finish()
            })
            .map_err(|err| format!("the picture could not be written: {err}"))?;
        Ok(file)
    }
}

/// Bytes as base64.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for three in bytes.chunks(3) {
        let byte = |index: usize| u32::from(three.get(index).copied().unwrap_or(0));
        let all = byte(0) << 16 | byte(1) << 8 | byte(2);
        for index in 0..4_usize {
            let letter = LETTERS
                .get((all >> (18 - 6 * index) & 63) as usize)
                .copied()
                .unwrap_or(b'=');
            text.push(char::from(if index > three.len() { b'=' } else { letter }));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_is_fitted_to_the_longest_side_allowed() {
        assert_eq!(fitted(2560, 1440, 1280), (1280, 720));
        assert_eq!(fitted(1080, 2400, 1200), (540, 1200));
        assert_eq!(fitted(800, 600, 1280), (800, 600), "and never made larger");
    }

    #[test]
    fn a_smaller_picture_is_the_mean_of_what_it_covers() {
        let picture = Picture {
            width: 4,
            height: 2,
            pixels: [[0; 3], [100; 3], [200; 3], [200; 3]].concat().repeat(2),
        };
        let whole = Region {
            x: 0,
            y: 0,
            width: 4,
            height: 2,
        };
        assert_eq!(
            picture.scaled(whole, 2, 1).pixels,
            [[50; 3], [200; 3]].concat()
        );
        let right = Region {
            x: 2,
            width: 2,
            ..whole
        };
        assert_eq!(picture.scaled(right, 1, 1).pixels, vec![200; 3]);
    }

    #[test]
    fn base64_is_padded() {
        for (bytes, text) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(bytes.as_bytes()), text);
        }
    }
}
