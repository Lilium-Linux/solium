//! The kernel's `struct hdr_output_metadata` (`drm_mode.h`), which the
//! `HDR_OUTPUT_METADATA` property takes as a blob of exactly its size: the
//! static metadata of CTA-861-H, type 1, as a display is sent it.

use super::Panel;

/// `sizeof(struct hdr_output_metadata)`: 30 bytes of fields, padded to the
/// alignment of its `__u32`.
pub(crate) const SIZE: usize = 32;

/// PQ, among the static metadata's transfer functions.
const PQ: u8 = 2;

/// The blob for content made for `panel`: PQ, its primaries and white, its
/// light. Nits it does not know are 0, which is how the metadata says so.
///
/// Native byte order, as the kernel reads the struct in place.
/// `tests::the_blob_is_the_kernels_struct_byte_for_byte`.
pub(crate) fn blob(panel: &Panel) -> [u8; SIZE] {
    let mut out = [0; SIZE];
    // `metadata_type` (u32) and the infoframe's own are both 0: type 1.
    out[4] = PQ;
    let mut put = |at: usize, value: u16| {
        if let Some(field) = out.get_mut(at..at + 2) {
            field.copy_from_slice(&value.to_ne_bytes());
        }
    };
    for (index, (x, y)) in panel.primaries.into_iter().enumerate() {
        put(6 + index * 4, fixed(x * 50_000.0));
        put(8 + index * 4, fixed(y * 50_000.0));
    }
    put(22, fixed(panel.max_nits.unwrap_or(0.0)));
    put(24, fixed(panel.min_nits * 10_000.0));
    put(26, fixed(panel.max_nits.unwrap_or(0.0)));
    put(28, fixed(panel.max_average.unwrap_or(0.0)));
    out
}

fn fixed(value: f64) -> u16 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to a u16 first"
    )]
    let fixed = value.round().clamp(0.0, f64::from(u16::MAX)) as u16;
    fixed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes are a C program's that filled the kernel header's own
    /// struct with these values and wrote it out, on a little-endian machine.
    #[test]
    #[cfg(target_endian = "little")]
    fn the_blob_is_the_kernels_struct_byte_for_byte() {
        let panel = Panel {
            primaries: [(0.68, 0.32), (0.265, 0.69), (0.15, 0.06), (0.3127, 0.3290)],
            max_nits: Some(1000.0),
            max_average: Some(400.0),
            min_nits: 0.05,
        };
        assert_eq!(
            blob(&panel),
            [
                0, 0, 0, 0, 2, 0, 208, 132, 128, 62, 194, 51, 196, 134, 76, 29, 184, 11, 19, 61,
                66, 64, 232, 3, 244, 1, 232, 3, 144, 1, 0, 0
            ]
        );
    }

    #[test]
    fn light_nobody_knows_is_zero() {
        let blob = blob(&Panel {
            primaries: super::super::edid::BT2020,
            max_nits: None,
            max_average: None,
            min_nits: 0.0,
        });
        assert!(blob[22..].iter().all(|byte| *byte == 0));
    }
}
