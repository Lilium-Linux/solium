//! A monitor's gamma table: what a night-light program sets through
//! `zwlr_gamma_control_v1` (gammastep, wlsunset), and what Solium's own night
//! light sets ([`night`]) (#69).
//!
//! **The display does it, not a frame.** The table is the CRTC's
//! `GAMMA_LUT`, past everything the compositor draws: no pass, nothing
//! redrawn, and no screenshot, recording or shared screen ever sees it. A
//! monitor whose driver has no table, a virtual one and a nested run's
//! window have nothing to set, and say so: a client is told `failed`, and
//! the night light is not `available`
//! (`tests::a_monitor_with_no_table_fails_its_client`).
//!
//! **A client's table is the client's**: once a program has set one for a
//! monitor, Solium's own night light leaves that monitor to it, so the two
//! are never on top of each other
//! (`tests::a_clients_table_stands_in_for_the_night_light`).
//!
//! **On a monitor in HDR** the table's input is PQ with BT.2020 primaries,
//! so the same warmth is another table: [`Table::build`] works in light, and
//! a client's table, which was made for a monitor in SDR, is carried over
//! (`tests::on_an_hdr_monitor_the_same_warmth_is_the_same_light`).
//!
//! What sets it is `tty/gamma.rs`.

pub(crate) mod night;

use std::{collections::BTreeMap, sync::Arc};

use smithay::{
    output::Output,
    reexports::{
        wayland_protocols_wlr::gamma_control::v1::server::{
            zwlr_gamma_control_manager_v1::{self, ZwlrGammaControlManagerV1},
            zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::ClientId,
        },
    },
};

use crate::state::Solium;

/// The largest table read from a client, in entries: more than any display
/// has.
const MAX_SIZE: usize = 65536;

/// One monitor's table, as its driver describes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hardware {
    /// Its entries.
    pub(crate) size: usize,
    /// The nits of SDR white, on a monitor lit in HDR.
    pub(crate) hdr: Option<f64>,
}

/// A client's table: red, green and blue, one after another.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ramp(Vec<u16>);

/// What a monitor's table is to be. Two that are equal are the same table,
/// so nothing is set twice.
#[derive(Clone, Debug, Default)]
pub(crate) enum Table {
    /// Nothing changed: no table at all.
    #[default]
    Plain,
    /// The night light's: how warm, in mireds of a hundredth.
    Warm {
        mireds: u32,
        hdr: Option<u32>,
    },
    Client {
        ramp: Arc<Ramp>,
        hdr: Option<u32>,
    },
}

impl PartialEq for Table {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Plain, Self::Plain) => true,
            (Self::Warm { mireds, hdr }, Self::Warm { mireds: b, hdr: c }) => {
                mireds == b && hdr == c
            }
            (Self::Client { ramp, hdr }, Self::Client { ramp: b, hdr: c }) => {
                Arc::ptr_eq(ramp, b) && hdr == c
            }
            _ => false,
        }
    }
}

impl Table {
    /// Its entries for a display that takes `size`: red, green and blue of
    /// each. `None` for no table.
    /// `tests::neutral_is_no_table_and_warm_takes_blue_first`.
    pub(crate) fn build(&self, size: usize) -> Option<Vec<[u16; 3]>> {
        let last = size.saturating_sub(1).max(1) as f64;
        let whole = |value: f64| (value.clamp(0.0, 1.0) * 65535.0).round() as u16;
        match self {
            Self::Plain => None,
            Self::Warm { mireds, hdr } => {
                let gains = gains(f64::from(*mireds) / 100.0, hdr.is_some());
                Some(
                    (0..size)
                        .map(|entry| {
                            let value = entry as f64 / last;
                            gains.map(|gain| {
                                whole(if hdr.is_some() {
                                    pq(nits(value) * gain)
                                } else {
                                    value * gain.powf(1.0 / SDR_GAMMA)
                                })
                            })
                        })
                        .collect(),
                )
            }
            Self::Client { ramp, hdr } => {
                let held = ramp.0.len() / 3;
                let read = |channel: usize, at: f64| {
                    let at = at.clamp(0.0, 1.0) * (held.saturating_sub(1)) as f64;
                    let (low, part) = (at.floor() as usize, at.fract());
                    let entry = |index: usize| {
                        f64::from(
                            ramp.0
                                .get(channel * held + index.min(held.saturating_sub(1)))
                                .copied()
                                .unwrap_or(0),
                        ) / 65535.0
                    };
                    entry(low) * (1.0 - part) + entry(low + 1) * part
                };
                Some(
                    (0..size)
                        .map(|entry| {
                            let value = entry as f64 / last;
                            [0, 1, 2].map(|channel| {
                                whole(match hdr {
                                    None => read(channel, value),
                                    Some(white) => {
                                        carried(value, f64::from(*white), |at| read(channel, at))
                                    }
                                })
                            })
                        })
                        .collect(),
                )
            }
        }
    }
}

const SDR_GAMMA: f64 = 2.2;

/// A PQ value as `curve`, made for a display in SDR, would have it, with SDR
/// white at `white` nits: the curve over what SDR has, and above its white
/// what it does to white.
fn carried(value: f64, white: f64, curve: impl Fn(f64) -> f64) -> f64 {
    let light = nits(value);
    if light > white {
        return pq(light * curve(1.0).powf(SDR_GAMMA));
    }
    let sdr = (light / white).powf(1.0 / SDR_GAMMA);
    pq(curve(sdr).powf(SDR_GAMMA) * white)
}

/// SMPTE ST 2084's numbers.
const M1: f64 = 2610.0 / 16384.0;
const M2: f64 = 2523.0 / 4096.0 * 128.0;
const C1: f64 = 3424.0 / 4096.0;
const C2: f64 = 2413.0 / 4096.0 * 32.0;
const C3: f64 = 2392.0 / 4096.0 * 32.0;

fn pq(nits: f64) -> f64 {
    let y = (nits / 10_000.0).clamp(0.0, 1.0).powf(M1);
    ((C1 + C2 * y) / (1.0 + C3 * y)).powf(M2)
}

fn nits(value: f64) -> f64 {
    let e = value.clamp(0.0, 1.0).powf(1.0 / M2);
    10_000.0 * ((e - C1).max(0.0) / (C2 - C3 * e)).powf(1.0 / M1)
}

/// The white of a black body at `mireds`, in CIE 1931 x and y, by Krystek's
/// approximation (1985), good from 1000 K to 15000 K.
fn white(mireds: f64) -> (f64, f64) {
    let t = 1e6 / mireds;
    let u = (0.860_117_757 + 1.541_182_54e-4 * t + 1.286_412_12e-7 * t * t)
        / (1.0 + 8.424_202_35e-4 * t + 7.081_451_63e-7 * t * t);
    let v = (0.317_398_726 + 4.228_062_45e-5 * t + 4.204_816_91e-8 * t * t)
        / (1.0 - 2.897_418_16e-5 * t + 1.614_560_53e-7 * t * t);
    let sum = 2.0 * u - 8.0 * v + 4.0;
    (3.0 * u / sum, 2.0 * v / sum)
}

/// How much of each channel's light is left for the screen's white to be a
/// black body's at `mireds`: none gains, so nothing clips.
fn gains(mireds: f64, hdr: bool) -> [f64; 3] {
    // XYZ to the signal's own primaries: sRGB's, or BT.2020's in HDR.
    let to_rgb: [[f64; 3]; 3] = if hdr {
        [
            [1.716_651, -0.355_671, -0.253_366],
            [-0.666_684, 1.616_481, 0.015_769],
            [0.017_640, -0.042_771, 0.942_103],
        ]
    } else {
        [
            [3.240_970, -1.537_383, -0.498_611],
            [-0.969_244, 1.875_968, 0.041_555],
            [0.055_630, -0.203_977, 1.056_972],
        ]
    };
    let light = |mireds: f64| {
        let (x, y) = white(mireds);
        let xyz = [x / y, 1.0, (1.0 - x - y) / y];
        to_rgb.map(|row| {
            row.iter()
                .zip(xyz)
                .map(|(a, b)| a * b)
                .sum::<f64>()
                .max(0.0)
        })
    };
    // Against the white the screen has already, so neutral is nothing at all.
    let (now, neutral) = (light(mireds), light(night::NEUTRAL));
    let mut gains = [0, 1, 2].map(|channel| now[channel] / neutral[channel]);
    let most = gains.iter().copied().fold(f64::EPSILON, f64::max);
    for gain in &mut gains {
        *gain /= most;
    }
    gains
}

/// A client holding a monitor's table.
#[derive(Debug)]
struct Control {
    object: ZwlrGammaControlV1,
    monitor: String,
    ramp: Option<Arc<Ramp>>,
}

/// Every monitor's table, and who sets it.
#[derive(Debug, Default)]
pub(crate) struct Gamma {
    hardware: BTreeMap<String, Hardware>,
    controls: Vec<Control>,
    pub(crate) night: night::Night,
    /// When the night light next changes by itself, and when the hour is
    /// next looked at if the loop is awake anyway: a clock that was set, or a
    /// machine that slept, is noticed by the second.
    due: Option<std::time::Duration>,
    look: std::time::Duration,
}

/// How often a loop that is awake looks at the hour again.
const LOOK: std::time::Duration = std::time::Duration::from_secs(10);

impl Gamma {
    /// With the global clients ask for a monitor's table through, which is
    /// there on every backend: it is each monitor that says it has none.
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        display.create_global::<Solium, ZwlrGammaControlManagerV1, _>(1, ());
        Self::default()
    }

    /// Bring the night light to `now`. Nothing at all while nobody asked for
    /// one or no monitor could show it.
    /// `night::tests::a_night_light_nobody_asked_for_is_never_looked_at`.
    pub(crate) fn settle(&mut self, now: std::time::Duration, wall: impl FnOnce() -> u32) {
        if self.night.idle() || !self.any() {
            self.due = None;
            if self.any() {
                self.night.rest();
            }
            return;
        }
        if !self.night.moving() && now < self.look && self.due.is_none_or(|due| now < due) {
            return;
        }
        self.look = now + LOOK;
        self.due = self.night.settle(now, wall()).map(|wait| now + wait);
    }

    /// Asked for something: looked at on the next pass.
    pub(crate) fn touch(&mut self) {
        self.look = std::time::Duration::ZERO;
        self.due = None;
    }

    /// When the night light has to be brought along again, on the
    /// compositor's clock.
    pub(crate) fn next_due(&self) -> Option<std::time::Duration> {
        self.due
    }

    /// A monitor was lit, or lit again: what it can take, `None` for
    /// nothing, which ends the controls its clients had.
    pub(crate) fn lit(&mut self, monitor: &str, hardware: Option<Hardware>) {
        match hardware {
            Some(hardware) => {
                let before = self.hardware.insert(monitor.to_owned(), hardware);
                if before.is_some_and(|before| before.size != hardware.size) {
                    self.fail(monitor);
                }
            }
            None => {
                self.hardware.remove(monitor);
                self.fail(monitor);
            }
        }
    }

    /// A monitor that is being lit, and the table it is lit with.
    /// `night::tests::a_monitor_lit_at_night_is_warm_from_its_first_frame`.
    pub(crate) fn light(
        &mut self,
        monitor: &str,
        hardware: Option<Hardware>,
        now: std::time::Duration,
        wall: impl FnOnce() -> u32,
    ) -> Table {
        self.lit(monitor, hardware);
        self.settle(now, wall);
        self.wanted(monitor)
    }

    /// SDR white moved on a monitor in HDR, which nothing is lit again for.
    pub(crate) fn sdr_white(&mut self, monitor: &str, white: f64) {
        if let Some(hardware) = self.hardware.get_mut(monitor)
            && let Some(held) = hardware.hdr.as_mut()
        {
            *held = white;
        }
    }

    fn fail(&mut self, monitor: &str) {
        self.controls.retain(|control| {
            if control.monitor == monitor {
                control.object.failed();
            }
            control.monitor != monitor
        });
    }

    /// Whether any monitor has a table to set.
    pub(crate) fn any(&self) -> bool {
        !self.hardware.is_empty()
    }

    /// Whether every monitor is to be as it is without any of this.
    pub(crate) fn plain(&self) -> bool {
        self.controls.is_empty() && self.night.mireds().is_none()
    }

    /// The monitors a client holds.
    pub(crate) fn held(&self) -> impl Iterator<Item = &str> {
        self.controls.iter().map(|control| control.monitor.as_str())
    }

    /// What `monitor`'s table is to be now.
    pub(crate) fn wanted(&self, monitor: &str) -> Table {
        let Some(hardware) = self.hardware.get(monitor) else {
            return Table::Plain;
        };
        let hdr = hardware.hdr.map(|white| white.round().max(1.0) as u32);
        // A program that has asked for the monitor and set nothing yet changes
        // nothing yet, or the screen would flash cold as it starts.
        let held = self.controls.iter().find(|each| each.monitor == monitor);
        if let Some(ramp) = held.and_then(|control| control.ramp.clone()) {
            return Table::Client { ramp, hdr };
        }
        self.night
            .mireds()
            .map_or(Table::Plain, |mireds| Table::Warm { mireds, hdr })
    }
}

impl GlobalDispatch<ZwlrGammaControlManagerV1, ()> for Solium {
    fn bind(
        _state: &mut Self,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrGammaControlManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        _manager: &ZwlrGammaControlManagerV1,
        request: zwlr_gamma_control_manager_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let zwlr_gamma_control_manager_v1::Request::GetGammaControl { id, output } = request else {
            return;
        };
        let object = init.init(id, ());
        let monitor = Output::from_resource(&output).map(|output| output.name());
        let gamma = &mut state.gamma;
        let free = monitor.filter(|name| {
            // One program a monitor, as the protocol has it: the second is
            // told it failed, and the first keeps its table.
            !gamma
                .controls
                .iter()
                .any(|control| control.monitor == *name)
        });
        let size = free
            .as_ref()
            .and_then(|name| gamma.hardware.get(name))
            .and_then(|hardware| u32::try_from(hardware.size).ok());
        let (Some(monitor), Some(size)) = (free, size) else {
            object.failed();
            return;
        };
        object.gamma_size(size);
        gamma.controls.push(Control {
            object,
            monitor,
            ramp: None,
        });
    }
}

impl Dispatch<ZwlrGammaControlV1, ()> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        object: &ZwlrGammaControlV1,
        request: zwlr_gamma_control_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        _init: &mut DataInit<'_, Self>,
    ) {
        let zwlr_gamma_control_v1::Request::SetGamma { fd } = request else {
            return;
        };
        let gamma = &mut state.gamma;
        let Some(control) = gamma
            .controls
            .iter_mut()
            .find(|each| each.object == *object)
        else {
            return;
        };
        let size = gamma
            .hardware
            .get(&control.monitor)
            .map_or(0, |hardware| hardware.size);
        match read(fd, size) {
            Some(ramp) => control.ramp = Some(Arc::new(ramp)),
            None => object.post_error(
                zwlr_gamma_control_v1::Error::InvalidGamma,
                format!("not a file of three tables of {size} 16-bit values"),
            ),
        }
    }

    fn destroyed(state: &mut Self, _client: ClientId, object: &ZwlrGammaControlV1, _data: &()) {
        state
            .gamma
            .controls
            .retain(|control| control.object != *object);
    }
}

/// A client's table out of its file. Only a file: reading a pipe could wait
/// for a client that never writes, and the whole desktop with it
/// (`tests::a_table_that_is_no_file_or_too_short_is_refused`).
fn read(fd: std::os::fd::OwnedFd, size: usize) -> Option<Ramp> {
    use std::os::unix::fs::FileExt as _;
    let file = std::fs::File::from(fd);
    let length = size.min(MAX_SIZE) * 3 * 2;
    let about = file.metadata().ok()?;
    if size == 0 || !about.is_file() || about.len() < length as u64 {
        return None;
    }
    let mut bytes = vec![0; length];
    file.read_exact_at(&mut bytes, 0).ok()?;
    Some(Ramp(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_ne_bytes(*pair))
            .collect(),
    ))
}

#[cfg(test)]
mod tests;
