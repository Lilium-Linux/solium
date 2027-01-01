//! Driving a monitor in HDR (#248, #249) and at ten bits a channel (#46).
//!
//! `hdr = true` on a monitor asks the display to read what it is sent as PQ
//! with BT.2020 primaries: absolute light, up to 10000 nits. Everything the
//! compositor draws was made for a display that reads it as sRGB, so the two
//! come together or not at all: [`signal`] tells the display, and [`canvas`]
//! draws the frame first as it always was and then encodes it for the
//! display in one pass, with white at `sdr_white` nits.
//!
//! * [`edid`]: what the monitor says it can do.
//! * [`metadata`]: the kernel's `hdr_output_metadata`, byte for byte.
//! * [`signal`]: the connector's properties, set together and taken back.
//! * [`canvas`]: the frame in 16-bit float, and its encoding.
//! * [`curves`]: the encodings' arithmetic, as GLSL and as matrices.
//!
//! **What smithay 0.7's `DrmCompositor` allows from outside** decides the
//! shape. It takes a format list, so ten bits are a list. It sets none of
//! the connector's colour properties and offers no way to add any to its
//! commits; but a KMS property keeps its value until it is set again, and
//! smithay's commits name only the properties they set, so what [`signal`]
//! sets in a commit of its own stands under every frame after it. And it
//! draws elements with no hook before the buffer they go in, so the frame is
//! drawn into a target of ours and handed to it as one element.
//!
//! A monitor without `hdr` has none of this: no target, no pass, no element
//! more than it had.

pub(crate) mod canvas;
pub(crate) mod curves;
pub(crate) mod edid;
pub(crate) mod metadata;
pub(crate) mod signal;

use smithay::backend::allocator::Fourcc;

use edid::{Offers, Primaries};

/// Where white is, in nits, when a monitor's entry does not say: the
/// reference of ITU-R BT.2408.
pub(crate) const SDR_WHITE: f64 = 203.0;

/// What a client is told an HDR monitor reaches when neither its EDID nor
/// `max_nits` says: the level most HDR content is graded at. The monitor
/// itself is told nothing rather than this ([`metadata`]).
const UNKNOWN_PEAK: f64 = 1000.0;

/// Ten bits a channel, in the order asked for: NVIDIA scans out only the
/// first two, other drivers either pair.
const TEN_BITS: [Fourcc; 4] = [
    Fourcc::Abgr2101010,
    Fourcc::Xbgr2101010,
    Fourcc::Argb2101010,
    Fourcc::Xrgb2101010,
];

/// Eight bits a channel, which every display takes.
const EIGHT_BITS: [Fourcc; 2] = [Fourcc::Argb8888, Fourcc::Xrgb8888];

/// The colour half of a monitor's entry in `monitors`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Wanted {
    pub(crate) hdr: bool,
    /// Over what the EDID says, when given.
    pub(crate) max_nits: Option<f64>,
    pub(crate) min_nits: Option<f64>,
    /// How bright the white of everything that is not HDR is, in nits.
    pub(crate) sdr_white: f64,
    /// Bits a channel: 8 or 10. HDR is always 10.
    pub(crate) bit_depth: u8,
}

impl Default for Wanted {
    fn default() -> Self {
        Self {
            hdr: false,
            max_nits: None,
            min_nits: None,
            sdr_white: SDR_WHITE,
            bit_depth: 8,
        }
    }
}

/// The part of [`Wanted`] a monitor takes only by being lit again.
pub(crate) type LitAs = (bool, Option<f64>, Option<f64>, u8);

impl Wanted {
    /// What a lit monitor must be lit again for. Not `sdr_white`, which the
    /// next frame simply reads.
    /// `monitor::tests::a_changed_mode_rotation_or_vrr_is_a_change_in_how_a_monitor_is_lit`.
    pub(crate) fn lit_as(&self) -> LitAs {
        (self.hdr, self.max_nits, self.min_nits, self.bit_depth)
    }
}

/// An HDR monitor's light and colour: what it is told content is made for,
/// and what clients are told it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Panel {
    pub(crate) primaries: Primaries,
    /// `None` when nobody says.
    pub(crate) max_nits: Option<f64>,
    pub(crate) max_average: Option<f64>,
    pub(crate) min_nits: f64,
}

impl Panel {
    /// The brightest a client should make anything.
    pub(crate) fn peak(&self) -> f64 {
        self.max_nits.unwrap_or(UNKNOWN_PEAK)
    }
}

/// The monitor as it will be driven in HDR, or why it will not be:
/// `tests::a_monitor_that_does_not_offer_hdr_is_refused_by_what_it_lacks`,
/// `tests::what_the_configuration_says_goes_over_the_edid`.
pub(crate) fn panel(wanted: &Wanted, offers: &Offers) -> Result<Panel, &'static str> {
    if !offers.pq {
        return Err("its EDID does not offer PQ (SMPTE ST 2084)");
    }
    if !offers.bt2020 {
        return Err("its EDID does not offer BT.2020 RGB");
    }
    let max_nits = wanted.max_nits.or(offers.max_nits);
    Ok(Panel {
        primaries: offers.primaries.unwrap_or(edid::BT2020),
        max_nits,
        max_average: offers
            .max_average
            .map(|average| max_nits.map_or(average, |max| average.min(max)))
            .or(max_nits),
        min_nits: wanted.min_nits.or(offers.min_nits).unwrap_or(0.0),
    })
}

/// The scanout formats to try, in order. HDR takes ten bits or nothing: PQ
/// in eight shows its steps.
/// `tests::hdr_is_never_scanned_out_at_eight_bits`.
pub(crate) fn formats(hdr: bool, bit_depth: u8) -> Vec<Fourcc> {
    match (hdr, bit_depth >= 10) {
        (true, _) => TEN_BITS.to_vec(),
        (false, true) => TEN_BITS.into_iter().chain(EIGHT_BITS).collect(),
        (false, false) => EIGHT_BITS.to_vec(),
    }
}

/// Whether the driver has taken a frame in HDR since the monitor was last
/// dark. Until it has, a refusal may be of HDR itself, and the monitor is lit
/// in SDR rather than left dark; after that it is one frame's trouble.
/// `tests::each_time_a_monitor_is_lit_hdr_is_on_trial_again`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Trial {
    passed: bool,
}

impl Trial {
    /// The display was dark, and the next frame lights it again: a modeset,
    /// which may be refused though the one before was taken.
    pub(crate) fn again(&mut self) {
        self.passed = false;
    }

    /// The driver took a frame.
    pub(crate) fn landed(&mut self) {
        self.passed = true;
    }

    /// Whether a frame that failed now speaks against HDR.
    pub(crate) const fn refuses(self) -> bool {
        !self.passed
    }
}

/// What `--probe` says of a monitor's HDR, from its EDID.
/// `tests::the_probe_says_what_a_monitor_offers`.
pub(crate) fn describe(edid: Option<&[u8]>) -> String {
    let offers = match edid.map(edid::parse) {
        None => return "hdr: no EDID to say".to_owned(),
        Some(Err(why)) => return format!("hdr: {why}"),
        Some(Ok(offers)) => offers,
    };
    match panel(&Wanted::default(), &offers) {
        Err(why) => format!("hdr: no, {why}"),
        Ok(_) => {
            let nits = |value: Option<f64>| {
                value.map_or_else(|| "unsaid".to_owned(), |value| format!("{value:.0} nits"))
            };
            format!(
                "hdr: yes, PQ and BT.2020, peak {}, whole screen {}, black {}",
                nits(offers.max_nits),
                nits(offers.max_average),
                offers
                    .min_nits
                    .map_or_else(|| "unsaid".to_owned(), |value| format!("{value:.4} nits")),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR: &[u8] = include_bytes!("../tests/fixtures/edid/hdr.bin");
    const SDR: &[u8] = include_bytes!("../tests/fixtures/edid/sdr.bin");
    const PQ_ONLY: &[u8] = include_bytes!("../tests/fixtures/edid/pq-without-bt2020.bin");

    fn asked() -> Wanted {
        Wanted {
            hdr: true,
            ..Wanted::default()
        }
    }

    #[test]
    fn a_monitor_that_does_not_offer_hdr_is_refused_by_what_it_lacks() {
        let sdr = edid::parse(SDR).expect("a sound EDID");
        assert!(panel(&asked(), &sdr).is_err_and(|why| why.contains("PQ")));
        let pq = edid::parse(PQ_ONLY).expect("a sound EDID");
        assert!(panel(&asked(), &pq).is_err_and(|why| why.contains("BT.2020")));
    }

    #[test]
    fn what_the_configuration_says_goes_over_the_edid() {
        let offers = edid::parse(HDR).expect("a sound EDID");
        let said = panel(&asked(), &offers).expect("offered");
        assert_eq!(said.max_nits, Some(800.0));
        assert_eq!(said.max_average, Some(400.0));
        assert!((said.min_nits - 0.0492).abs() < 0.0001);
        let over = panel(
            &Wanted {
                max_nits: Some(300.0),
                min_nits: Some(0.2),
                ..asked()
            },
            &offers,
        )
        .expect("offered");
        assert_eq!(over.max_nits, Some(300.0));
        assert_eq!(over.max_average, Some(300.0), "no more than its peak");
        assert!((over.min_nits - 0.2).abs() < f64::EPSILON);
    }

    #[test]
    fn hdr_is_never_scanned_out_at_eight_bits() {
        assert!(!formats(true, 8).contains(&Fourcc::Argb8888));
        assert!(!formats(true, 8).contains(&Fourcc::Xrgb8888));
        assert_eq!(formats(false, 8), EIGHT_BITS, "as it always was");
        let ten = formats(false, 10);
        assert_eq!(ten.first(), Some(&Fourcc::Abgr2101010));
        assert_eq!(ten.last(), Some(&Fourcc::Xrgb8888), "a way back");
    }

    #[test]
    fn each_time_a_monitor_is_lit_hdr_is_on_trial_again() {
        let mut trial = Trial::default();
        assert!(trial.refuses(), "the first frame failed");
        trial.landed();
        assert!(!trial.refuses(), "a later one is its own trouble");
        trial.again();
        assert!(trial.refuses(), "back from off, or from another VT");
    }

    #[test]
    fn the_probe_says_what_a_monitor_offers() {
        let said = describe(Some(HDR));
        assert!(said.contains("yes") && said.contains("800 nits"), "{said}");
        assert!(describe(Some(SDR)).contains("hdr: no"));
        assert!(describe(None).contains("no EDID"));
        assert!(describe(Some(&[0; 12])).contains("hdr: "));
    }
}
