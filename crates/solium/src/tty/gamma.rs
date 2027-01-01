//! Setting a monitor's gamma table on its CRTC (#69): the part of
//! `crate::gamma` that holds the hardware's handles.
//!
//! **It goes between two frames, never with one.** Smithay's pipeline names
//! only its own properties in its commits and takes no others, so the table
//! is a commit of its own; and a display takes one commit a refresh. A slow
//! ease therefore waits for a refresh with nothing to draw, which an ordinary
//! desktop has most of, and takes one from a screen that never rests only
//! once in `night_light.patience` ([`due`]). Such a screen draws its next
//! frame as the last one flips, so that one is taken there, before the frame
//! (`State::settle_gamma`, called from the flip). The commit never blocks,
//! and the frame after it waits for its flip as for any other.
//!
//! **Set at once where nothing is shown yet**: when a monitor is lit and
//! when the session comes back from another VT, so no frame is ever seen
//! cold first. Taken off when the session leaves, for whoever is next.
//!
//! None of this is reached by a test, it needs a display; [`due`] is
//! (`tests::a_table_waits_for_a_rest_and_no_longer_than_it_may`), and
//! [`quiet`] (`tests::a_screen_between_two_frames_of_a_game_is_not_at_rest`).

use std::{io, os::fd::AsFd as _, time::Duration};

use smithay::{
    backend::drm::{DrmDevice, DrmDeviceFd},
    reexports::drm::control::{
        AtomicCommitFlags, Device as _, atomic::AtomicModeReq, crtc, property,
    },
};

use super::State;
use crate::{
    gamma::{Hardware, Table},
    power::Lit,
};

/// A monitor's table, as its driver has it.
#[derive(Debug)]
pub(super) struct Lut {
    device: DrmDeviceFd,
    crtc: crtc::Handle,
    property: property::Handle,
    size: usize,
    /// What it was last set to; `None` when that is not known.
    set: Option<Table>,
    /// A commit of its own that has not reached the display yet.
    in_flight: bool,
    /// Since when it has been something else than it should be.
    behind: Option<Duration>,
    /// When the last frame, rather than a table, reached the display.
    drawn: Option<Duration>,
}

/// The property, its table's size and the blob it has now, for a driver that
/// has one.
fn find(device: &DrmDeviceFd, crtc: crtc::Handle) -> Option<(property::Handle, usize, u64)> {
    let mut table = None;
    let mut size = 0;
    for (handle, value) in device.get_properties(crtc).ok()? {
        let Ok(info) = device.get_property(handle) else {
            continue;
        };
        match info.name().to_bytes() {
            b"GAMMA_LUT" => table = Some((handle, value)),
            b"GAMMA_LUT_SIZE" => size = usize::try_from(value).unwrap_or(0),
            _ => {}
        }
    }
    table
        .filter(|_| size > 1)
        .map(|(table, blob)| (table, size, blob))
}

/// Whether a table that has waited for `waited` is set in this pass: on a
/// screen with nothing to draw at once, and on one that is never at rest
/// when it has waited `patience`.
fn due(resting: bool, waited: Duration, patience: Duration) -> bool {
    resting || waited >= patience
}

/// Whether a screen has shown nothing new for two of its refreshes, `drawn`
/// being when it last did. Having nothing to draw as a frame lands is no
/// rest: that is when a game is told to make its next one, and it would find
/// the refresh taken.
fn quiet(drawn: Option<Duration>, now: Duration, interval: Duration) -> bool {
    drawn.is_none_or(|drawn| now.saturating_sub(drawn) > interval * 2)
}

/// How long a step of a change by hand, or of a client's own, waits for a
/// rest. On a screen with nothing else to draw every refresh is a step. One
/// that is never at rest pays a refresh for each, so there it is a step every
/// 40 ms, the largest of them ten mireds on the way from 6500 K to 4000 K.
const AT_ONCE: Duration = Duration::from_millis(40);

impl Lut {
    pub(super) fn new(drm: &DrmDevice, crtc: crtc::Handle) -> Option<Self> {
        if !drm.is_atomic() {
            return None;
        }
        let device = drm.device_fd().clone();
        let (property, size, _) = find(&device, crtc)?;
        Some(Self {
            device,
            crtc,
            property,
            size,
            set: None,
            in_flight: false,
            behind: None,
            drawn: None,
        })
    }

    pub(super) const fn hardware(&self, hdr: Option<f64>) -> Hardware {
        Hardware {
            size: self.size,
            hdr,
        }
    }

    fn commit(&self, table: &Table, flags: AtomicCommitFlags) -> io::Result<()> {
        let mut blob = 0;
        if let Some(entries) = table.build(self.size) {
            // `struct drm_color_lut`: red, green, blue and a reserved word.
            let entries: Vec<[u16; 4]> = entries.iter().map(|[r, g, b]| [*r, *g, *b, 0]).collect();
            let mut bytes: Vec<u8> = entries
                .iter()
                .flatten()
                .flat_map(|value| value.to_ne_bytes())
                .collect();
            // The `drm` crate makes a blob of a value whose size it knows
            // when it is compiled; a table's is the driver's.
            let made = drm_ffi::mode::create_property_blob(self.device.as_fd(), &mut bytes)?;
            blob = u64::from(made.blob_id);
        }
        let mut request = AtomicModeReq::new();
        request.add_raw_property(self.crtc.into(), self.property, blob);
        let done = self.device.atomic_commit(flags, request);
        // The kernel holds its own reference once the blob is set.
        if blob != 0
            && let Err(err) = self.device.destroy_property_blob(blob)
        {
            tracing::debug!(?err, "could not free a gamma table");
        }
        done
    }

    /// Set while nothing is on the display.
    pub(super) fn set_dark(&mut self, table: Table, monitor: &str) {
        self.in_flight = false;
        self.behind = None;
        // None wanted and none there: nothing is touched, so a monitor
        // nobody warms is lit as it always was.
        if table == Table::Plain && matches!(find(&self.device, self.crtc), Some((_, _, 0))) {
            self.set = Some(table);
            return;
        }
        self.set = match self.commit(&table, AtomicCommitFlags::empty()) {
            Ok(()) => Some(table),
            Err(err) => {
                tracing::warn!(?err, monitor, "its gamma table was not set");
                None
            }
        };
    }

    /// The commit that flipped was this one's: whether it was.
    pub(super) fn landed(&mut self) -> bool {
        std::mem::take(&mut self.in_flight)
    }

    /// A frame has reached the display at `at`.
    pub(super) fn drew(&mut self, at: Duration) {
        self.drawn = Some(at);
    }

    /// The session went away with a commit under way, whose flip never comes.
    pub(super) fn forget(&mut self) {
        self.in_flight = false;
        self.set = None;
    }
}

impl State {
    /// Every monitor's table brought to what `crate::gamma` wants, where that
    /// costs no frame: after a pass has drawn what it had to, and as a flip
    /// frees a screen, before its next frame is drawn.
    pub(super) fn settle_gamma(&mut self) {
        let plain = |screen: &super::Screen| {
            screen
                .lut
                .as_ref()
                .is_none_or(|lut| lut.set == Some(Table::Plain))
        };
        if !self.active || (self.solium.gamma.plain() && self.screens.iter().all(plain)) {
            return;
        }
        let now = crate::pacing::monotonic_now();
        let patience = if self.solium.gamma.night.moving() {
            AT_ONCE
        } else {
            self.solium.gamma.night.settings().patience
        };
        let busy = self.solium.redraw || self.animating;
        for screen in &mut self.screens {
            let Some(lut) = screen.lut.as_mut() else {
                continue;
            };
            let name = screen.output.name();
            if screen.light.hdr() {
                let white = self.solium.arrangement.colour(&name).sdr_white;
                self.solium.gamma.sdr_white(&name, white);
            }
            let table = self.solium.gamma.wanted(&name);
            if lut.set.as_ref() == Some(&table) {
                lut.behind = None;
                continue;
            }
            let since = *lut.behind.get_or_insert(now);
            // One commit at a time, and none for a display that is off: it is
            // set when it is lit, or at the first pass after.
            if screen.pending || screen.lit != Lit::On {
                continue;
            }
            // A client's own table is its own motion, asked for as it goes.
            let patience = if matches!(table, Table::Client { .. }) {
                AT_ONCE
            } else {
                patience
            };
            // Or the pass drew it and found nothing to show, whatever the
            // monitor beside it is playing (`cadence.rs`).
            let idle = !busy && !screen.owed || screen.cadence.resting(now);
            let resting = idle && quiet(lut.drawn, now, super::frame_interval(&screen.output));
            if !due(resting, now.saturating_sub(since), patience) {
                continue;
            }
            let flags = AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT;
            match lut.commit(&table, flags) {
                Ok(()) => {
                    lut.set = Some(table);
                    lut.behind = None;
                    lut.in_flight = true;
                    screen.pending = true;
                }
                // A flip the driver has not finished with: at the next pass.
                Err(err) if err.kind() == io::ErrorKind::ResourceBusy => {}
                Err(err) => {
                    tracing::warn!(
                        ?err,
                        monitor = name,
                        "its driver refused a gamma table; the night light leaves it alone"
                    );
                    screen.lut = None;
                    self.solium.gamma.lit(&name, None);
                }
            }
        }
    }

    /// The displays as they were without us, for the next one to drive them:
    /// another VT, or whatever comes after this session.
    pub(super) fn plain_gamma(&mut self) {
        for screen in &mut self.screens {
            if let Some(lut) = screen.lut.as_mut()
                && lut.set.as_ref().is_some_and(|set| *set != Table::Plain)
            {
                if let Err(err) = lut.commit(&Table::Plain, AtomicCommitFlags::empty()) {
                    tracing::debug!(?err, monitor = screen.output.name(), "left warm");
                }
                lut.set = None;
            }
        }
    }

    /// And ours again, before the first frame.
    pub(super) fn resume_gamma(&mut self) {
        for screen in &mut self.screens {
            let name = screen.output.name();
            if let Some(lut) = screen.lut.as_mut() {
                lut.set_dark(self.solium.gamma.wanted(&name), &name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A table waits for a refresh with nothing to draw**, and takes one
    /// from a screen that never rests only once it has waited as long as it
    /// may.
    #[test]
    fn a_table_waits_for_a_rest_and_no_longer_than_it_may() {
        let patience = Duration::from_secs(60);
        assert!(due(true, Duration::ZERO, patience));
        assert!(!due(false, Duration::from_secs(59), patience));
        assert!(due(false, patience, patience));
    }

    /// **A game that draws every refresh is not at rest between two of its
    /// frames**, where the compositor has nothing to draw until it answers;
    /// one that is done is, two refreshes later.
    #[test]
    fn a_screen_between_two_frames_of_a_game_is_not_at_rest() {
        let interval = Duration::from_micros(3846);
        let drawn = Duration::from_secs(5);
        for since in [0, 1000, 3800, 7000] {
            let now = drawn + Duration::from_micros(since);
            assert!(!quiet(Some(drawn), now, interval), "{since} us");
        }
        assert!(quiet(
            Some(drawn),
            drawn + Duration::from_millis(8),
            interval
        ));
        assert!(quiet(None, drawn, interval), "nothing drawn yet");
    }
}
