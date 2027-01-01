//! An image description: what a surface's values are, as
//! `wp_color_management_v1` puts it, and what it takes to bring them into
//! the desktop's own space (`hdr::curves`).

use crate::hdr::{Panel, curves, edid};

/// How a value becomes light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transfer {
    /// A power, times 10000 as the protocol writes it.
    Power(u32),
    /// sRGB's two pieces.
    Compound,
    Linear,
    /// SMPTE ST 2084.
    Pq,
}

impl Transfer {
    pub(crate) const GAMMA22: Self = Self::Power(22_000);
}

/// The primaries a description may name. All of white D65, so none needs its
/// white adapted to another's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Named {
    Srgb,
    Bt2020,
    DisplayP3,
}

impl Named {
    pub(crate) const fn coordinates(self) -> edid::Primaries {
        const WHITE: (f64, f64) = (0.3127, 0.3290);
        match self {
            Self::Srgb => [(0.64, 0.33), (0.30, 0.60), (0.15, 0.06), WHITE],
            Self::Bt2020 => edid::BT2020,
            Self::DisplayP3 => [(0.680, 0.320), (0.265, 0.690), (0.150, 0.060), WHITE],
        }
    }
}

/// Nits: the least in ten-thousandths, the rest whole, as the protocol
/// carries them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Light {
    pub(crate) min: u32,
    pub(crate) max: u32,
    /// What counts as white: the level that stands beside every other
    /// surface's white.
    pub(crate) reference: u32,
}

impl Light {
    /// What a transfer function implies when nothing more is said.
    pub(crate) const fn of(transfer: Transfer) -> Self {
        match transfer {
            Transfer::Pq => Self {
                min: 50,
                max: 10_000,
                reference: 203,
            },
            _ => Self {
                min: 2_000,
                max: 80,
                reference: 80,
            },
        }
    }
}

/// Primaries and white times a million, as the protocol carries them.
pub(crate) type Coordinates = [i32; 8];

pub(crate) fn millionths(primaries: edid::Primaries) -> Coordinates {
    let mut out = [0; 8];
    for (pair, (x, y)) in out.as_chunks_mut::<2>().0.iter_mut().zip(primaries) {
        #[expect(clippy::cast_possible_truncation, reason = "a fraction of one")]
        let whole = |value: f64| (value * 1_000_000.0).round() as i32;
        *pair = [whole(x), whole(y)];
    }
    out
}

/// What a surface's values are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Description {
    pub(crate) transfer: Transfer,
    pub(crate) primaries: Named,
    pub(crate) light: Light,
    /// The colours and light the content was made within, when it says so:
    /// the least in ten-thousandths of a nit, the most in nits.
    pub(crate) target_primaries: Option<Coordinates>,
    pub(crate) target_light: Option<(u32, u32)>,
    pub(crate) max_cll: Option<u32>,
    pub(crate) max_fall: Option<u32>,
}

impl Description {
    /// What a surface with nothing said of it is taken for.
    pub(crate) const SDR: Self = Self::plain(Transfer::GAMMA22, Named::Srgb);

    /// `transfer` and `primaries`, and nothing more said.
    pub(crate) const fn plain(transfer: Transfer, primaries: Named) -> Self {
        Self {
            transfer,
            primaries,
            light: Light::of(transfer),
            target_primaries: None,
            target_light: None,
            max_cll: None,
            max_fall: None,
        }
    }

    /// Windows' scRGB: linear, 1.0 at 80 nits, and white taken to be at 203.
    pub(crate) const WINDOWS_SCRGB: Self = Self {
        light: Light {
            min: 0,
            max: 80,
            reference: 203,
        },
        ..Self::plain(Transfer::Linear, Named::Srgb)
    };

    /// Windows' BT.2100 in PQ.
    pub(crate) const WINDOWS_BT2100: Self = Self::plain(Transfer::Pq, Named::Bt2020);

    /// What a monitor in HDR shows, with white at `sdr_white` nits.
    pub(crate) fn of_panel(panel: &Panel, sdr_white: f64) -> Self {
        let min = whole(panel.min_nits * 10_000.0);
        Self {
            light: Light {
                min,
                max: 10_000,
                reference: whole(sdr_white),
            },
            target_primaries: Some(millionths(panel.primaries)),
            target_light: Some((min, whole(panel.peak()))),
            max_cll: panel.max_nits.map(whole),
            max_fall: panel.max_average.map(whole),
            ..Self::plain(Transfer::Pq, Named::Bt2020)
        }
    }

    /// Nothing to convert: the values are the desktop's own.
    /// `tests::an_sdr_surface_is_drawn_as_one_that_said_nothing`.
    pub(crate) fn is_plain(&self) -> bool {
        self.transfer == Transfer::GAMMA22
            && self.primaries == Named::Srgb
            && self.light.max == self.light.reference
    }

    /// What a decoded 1.0 is, in whites: every description's reference
    /// stands at the same level (`tests::white_stands_at_white`).
    pub(crate) fn gain(&self) -> f64 {
        let top = match self.transfer {
            // PQ is absolute: its 1.0 is always 10000 nits.
            Transfer::Pq => 10_000,
            _ => self.light.max,
        };
        f64::from(top) / f64::from(self.light.reference.max(1))
    }

    /// Its linear light into linear sRGB's primaries.
    pub(crate) const fn into_srgb(self) -> curves::Matrix {
        match self.primaries {
            Named::Srgb => curves::IDENTITY,
            Named::Bt2020 => curves::BT2020_TO_SRGB,
            Named::DisplayP3 => curves::P3_TO_SRGB,
        }
    }

    /// Already what a monitor with its white at `sdr_white` is sent, value
    /// for value: PQ, BT.2020, and white where that monitor has it.
    /// `tests::only_pq_at_the_monitors_own_white_goes_through_untouched`.
    pub(crate) fn is_what_is_sent(&self, sdr_white: f64) -> bool {
        self.transfer == Transfer::Pq
            && self.primaries == Named::Bt2020
            && self.light.reference == whole(sdr_white)
    }
}

fn whole(value: f64) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped first"
    )]
    let whole = value.round().clamp(0.0, f64::from(u32::MAX)) as u32;
    whole
}

#[cfg(test)]
mod tests {
    use super::*;

    const PQ: Description = Description::plain(Transfer::Pq, Named::Bt2020);

    #[test]
    fn an_sdr_surface_is_drawn_as_one_that_said_nothing() {
        assert!(Description::SDR.is_plain());
        let wide = Description::plain(Transfer::GAMMA22, Named::DisplayP3);
        assert!(!wide.is_plain());
        assert!(!PQ.is_plain());
        assert!(!Description::plain(Transfer::Compound, Named::Srgb).is_plain());
    }

    /// 203 nits of PQ, 2.5375 of scRGB and a full white of SDR are the same
    /// white.
    #[test]
    fn white_stands_at_white() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(Description::SDR.gain(), 1.0));
        assert!(near(203.0 / 10_000.0 * PQ.gain(), 1.0));
        assert!(near(2.5375 * Description::WINDOWS_SCRGB.gain(), 1.0));
        let mut louder = PQ;
        louder.light.reference = 400;
        assert!(near(400.0 / 10_000.0 * louder.gain(), 1.0));
    }

    #[test]
    fn only_pq_at_the_monitors_own_white_goes_through_untouched() {
        assert!(PQ.is_what_is_sent(203.0));
        assert!(!PQ.is_what_is_sent(300.0), "white is elsewhere");
        assert!(!Description::WINDOWS_SCRGB.is_what_is_sent(203.0));
        assert!(!Description::plain(Transfer::Pq, Named::Srgb).is_what_is_sent(203.0));
    }
}
