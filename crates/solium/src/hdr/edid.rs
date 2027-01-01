//! What a monitor's EDID says of its colour: the chromaticities in the base
//! block, and in the CTA-861 extension the colorimetry block (is BT.2020
//! understood) and the HDR static metadata block (is PQ, and how bright the
//! panel is). Nothing else of an EDID is read here.
//!
//! Written from VESA E-EDID 1.4 and CTA-861-H. The EDIDs in
//! `tests/fixtures/edid` are made up, no monitor's own, and were read back
//! with libdisplay-info's `di-edid-decode`, whose numbers the tests hold.
//! The same blocks inside a DisplayID extension are not read: a monitor that
//! has them only there reads as SDR.

/// Red, green, blue and white, each as CIE 1931 x and y.
pub(crate) type Primaries = [(f64, f64); 4];

/// BT.2020's, for a panel that gives none.
pub(crate) const BT2020: Primaries = [
    (0.708, 0.292),
    (0.170, 0.797),
    (0.131, 0.046),
    (0.3127, 0.3290),
];

const BLOCK: usize = 128;
const HEADER: [u8; 8] = [0, 255, 255, 255, 255, 255, 255, 0];
/// The extension blocks' tag for CTA-861.
const CTA: u8 = 0x02;
/// A data block whose kind is its first byte.
const EXTENDED: u8 = 7;
const COLORIMETRY: u8 = 0x05;
const HDR_STATIC: u8 = 0x06;

/// What the EDID offers. `tests::an_hdr_monitors_edid_is_read`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Offers {
    /// SMPTE ST 2084, with static metadata of type 1.
    pub(crate) pq: bool,
    /// BT.2020 as RGB.
    pub(crate) bt2020: bool,
    /// Nits over a small area, over the whole screen, and at black: `None`
    /// where the monitor does not say, as many do not.
    pub(crate) max_nits: Option<f64>,
    pub(crate) max_average: Option<f64>,
    pub(crate) min_nits: Option<f64>,
    pub(crate) primaries: Option<Primaries>,
}

/// Read an EDID. An extension block whose checksum is wrong is passed over,
/// so a fault in one cannot turn HDR on.
/// `tests::a_broken_edid_is_refused_and_a_broken_block_passed_over`.
pub(crate) fn parse(edid: &[u8]) -> Result<Offers, &'static str> {
    let Some((base, rest)) = edid.split_at_checked(BLOCK) else {
        return Err("its EDID is cut short");
    };
    if !base.starts_with(&HEADER) {
        return Err("its EDID is not one");
    }
    if !sound(base) {
        return Err("its EDID's checksum is wrong");
    }
    let mut offers = Offers {
        primaries: chromaticities(base),
        ..Offers::default()
    };
    for block in rest.as_chunks::<BLOCK>().0 {
        if block[0] == CTA && sound(block) {
            extension(block, &mut offers);
        }
    }
    Ok(offers)
}

fn sound(block: &[u8]) -> bool {
    block.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) == 0
}

/// Bytes 25 to 34: ten bits a coordinate, the low two packed in the first
/// two bytes. `None` for a panel that leaves them zero.
fn chromaticities(base: &[u8]) -> Option<Primaries> {
    let low = [*base.get(25)?, *base.get(26)?];
    let high = base.get(27..35)?;
    let at = |index: usize| -> Option<f64> {
        let packed = low.get(index / 4)?;
        let bits = (packed >> (6 - 2 * (index % 4))) & 0b11;
        Some(f64::from((u16::from(*high.get(index)?) << 2) | u16::from(bits)) / 1024.0)
    };
    let pair = |index: usize| Some((at(index * 2)?, at(index * 2 + 1)?));
    let read = [pair(0)?, pair(1)?, pair(2)?, pair(3)?];
    read.iter()
        .all(|(x, y)| *x > 0.0 && *y > 0.0)
        .then_some(read)
}

/// The data blocks of one CTA-861 extension.
fn extension(block: &[u8], offers: &mut Offers) {
    // Where the detailed timings start, which is where the data blocks end.
    let end = usize::from(block[2]).clamp(4, BLOCK - 1);
    let mut left = block.get(4..end).unwrap_or_default();
    while let Some((head, rest)) = left.split_first() {
        let Some((data, next)) = rest.split_at_checked(usize::from(head & 0x1F)) else {
            return;
        };
        left = next;
        if head >> 5 != EXTENDED {
            continue;
        }
        match data {
            [COLORIMETRY, bits, ..] => offers.bt2020 |= bits & 0x80 != 0,
            [HDR_STATIC, curves, descriptors, light @ ..] => {
                offers.pq |= curves & 0x04 != 0 && descriptors & 0x01 != 0;
                // Zero is "not said" in each of the three.
                let code = |index: usize| light.get(index).copied().filter(|code| *code != 0);
                let bright = |code: u8| 50.0 * (f64::from(code) / 32.0).exp2();
                offers.max_nits = code(0).map(bright);
                offers.max_average = code(1).map(bright);
                offers.min_nits = offers
                    .max_nits
                    .zip(code(2))
                    .map(|(max, code)| max * (f64::from(code) / 255.0).powi(2) / 100.0);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR: &[u8] = include_bytes!("../../tests/fixtures/edid/hdr.bin");
    const UNSAID: &[u8] = include_bytes!("../../tests/fixtures/edid/hdr-no-luminance.bin");
    const SDR: &[u8] = include_bytes!("../../tests/fixtures/edid/sdr.bin");
    const HLG: &[u8] = include_bytes!("../../tests/fixtures/edid/hlg-only.bin");

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.0006
    }

    /// The numbers are `di-edid-decode`'s for the same bytes.
    #[test]
    fn an_hdr_monitors_edid_is_read() {
        let offers = parse(HDR).expect("sound");
        assert!(offers.pq && offers.bt2020);
        assert_eq!(offers.max_nits, Some(800.0));
        assert_eq!(offers.max_average, Some(400.0));
        assert!(offers.min_nits.is_some_and(|min| near(min, 0.049)));
        let said = [
            (0.6796, 0.3203),
            (0.2646, 0.6904),
            (0.1503, 0.0595),
            (0.3125, 0.3291),
        ];
        for ((x, y), (said_x, said_y)) in offers.primaries.expect("said").iter().zip(said) {
            assert!(near(*x, said_x) && near(*y, said_y), "{x}, {y}");
        }
    }

    #[test]
    fn a_monitor_that_leaves_its_luminance_out_still_offers_hdr() {
        let offers = parse(UNSAID).expect("sound");
        assert!(offers.pq && offers.bt2020);
        assert_eq!(
            (offers.max_nits, offers.max_average, offers.min_nits),
            (None, None, None)
        );
    }

    #[test]
    fn a_monitor_without_pq_offers_none() {
        assert!(!parse(SDR).expect("sound").pq);
        assert!(!parse(SDR).expect("sound").bt2020);
        assert!(!parse(HLG).expect("sound").pq, "HLG is not PQ");
    }

    #[test]
    fn a_broken_edid_is_refused_and_a_broken_block_passed_over() {
        assert!(parse(&[]).is_err());
        assert!(parse(&HDR[..100]).is_err());
        let mut base = HDR.to_vec();
        base[30] ^= 1;
        assert!(parse(&base).is_err());
        let mut extension = HDR.to_vec();
        extension[140] ^= 1;
        assert!(!parse(&extension).expect("the base is sound").pq);
        // A length that runs past the blocks' end, its checksum made right.
        let mut long = HDR.to_vec();
        long[132] = 0xFF;
        long[255] = 0;
        long[255] = long[128..].iter().fold(0u8, |sum, b| sum.wrapping_sub(*b));
        assert!(!parse(&long).expect("the base is sound").pq);
    }
}
