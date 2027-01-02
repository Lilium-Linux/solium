//! What a tablet or a laptop knows of how it is held and where it is:
//! which way up, how bright the room is and whether something is close, from
//! iio-sensor-proxy; and how it leans and moves, from the kernel's own files.
//!
//! **Two sources, for two rates.** The proxy says a word when the orientation
//! or the light is another, and costs nothing between. The lean is read many
//! times a second, by a thread of its own, and only when the configuration
//! gives it a rate (`sensors.motion_hz`) and something reads `Sensors`
//! (`tests::the_lean_is_read_only_at_a_rate_and_told_only_when_it_moved`).
//!
//! **The axes are the screen's**, as QML has them: x to the right, y down and
//! z into the glass. Linux says them with y up and z toward the user, and a
//! device at rest upright as gravity pulls it (0, -1, 0), once the mount
//! matrix is applied.

use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

use smithay::reexports::udev;

use super::{
    Row, View,
    bus::{Ask, Call, Fact, Logic, Spec},
    tree::Tree,
};
use crate::{json::Json, stillness::Ringing as _};

const PROXY: &str = "net.hadess.SensorProxy";
const PROXY_PATH: &str = "/net/hadess/SensorProxy";

/// What each sensor of the proxy is asked for by: whether it has one, and
/// the method that has it read for us until we go.
const CLAIMS: [(&str, &str); 3] = [
    ("HasAccelerometer", "ClaimAccelerometer"),
    ("HasAmbientLight", "ClaimLight"),
    ("HasProximity", "ClaimProximity"),
];

/// `sensors`, as the configuration has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    /// How often the lean and the movement are read; 0 is never.
    pub(crate) rate: f64,
    /// How long the lean takes to follow a hand, so that a walk does not
    /// shake it.
    pub(crate) smooth: Duration,
    /// How far the lean moves, of 1, before anybody is told.
    pub(crate) still: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            rate: 0.0,
            smooth: Duration::from_millis(120),
            still: 0.004,
        }
    }
}

/// iio-sensor-proxy, as `orientation`, `light` and `near`.
#[derive(Debug, Default)]
pub(crate) struct Proxy {
    claimed: [bool; CLAIMS.len()],
}

impl Logic for Proxy {
    fn spec(&self) -> Spec {
        Spec {
            name: "sensors",
            service: PROXY,
            start: true,
            manager: None,
            fixed: &[(PROXY_PATH, PROXY)],
            interfaces: &[],
            listing: None,
            queries: &[],
        }
    }

    /// `tests::the_proxy_is_asked_for_the_sensors_it_has_and_says_which_way_up`.
    fn view(&self, tree: Option<&Tree>) -> View {
        let Some(proxy) = tree.map(|tree| tree.at(PROXY_PATH, PROXY)) else {
            return View::default();
        };
        let of = |has: &str, value: Json| if proxy.flag(has) { value } else { Json::Null };
        // The proxy's word for a device nobody has turned yet.
        let orientation = Some(proxy.text("AccelerometerOrientation"))
            .filter(|word| !word.is_empty() && *word != "undefined")
            .map_or(Json::Null, |word| Json::Text(word.to_owned()));
        // Lux from most, a share of its most from some (`LightLevelUnit`).
        let light = proxy
            .number("LightLevel")
            .map_or(Json::Null, |level| Json::Number(level.round()));
        View {
            available: CLAIMS.iter().any(|(has, _)| proxy.flag(has)),
            values: Row::from([
                ("orientation", of("HasAccelerometer", orientation)),
                ("light", of("HasAmbientLight", light)),
                (
                    "lightUnit",
                    of(
                        "HasAmbientLight",
                        Json::Text(
                            if proxy.text("LightLevelUnit") == "vendor" {
                                "percent"
                            } else {
                                "lux"
                            }
                            .to_owned(),
                        ),
                    ),
                ),
                (
                    "near",
                    of("HasProximity", Json::Bool(proxy.flag("ProximityNear"))),
                ),
            ]),
            lists: Vec::new(),
        }
    }

    fn ask(&mut self, _tree: &Tree, _ask: Ask) -> Result<Vec<Call>, &'static str> {
        Err("unknown-action")
    }

    /// Each sensor it has is asked for once: it reads none that nobody did.
    fn looked(&mut self, tree: &Tree) -> Vec<Call> {
        let proxy = tree.at(PROXY_PATH, PROXY);
        CLAIMS
            .iter()
            .zip(&mut self.claimed)
            .filter(|((has, _), claimed)| proxy.flag(has) && !**claimed)
            .map(|((_, claim), claimed)| {
                *claimed = true;
                Call::new(PROXY_PATH, PROXY, claim)
            })
            .collect()
    }

    fn gone(&mut self) {
        self.claimed = Default::default();
    }
}

type Vector = [f64; 3];

/// One sensor of three axes in the kernel's folder: `in_accel_x_raw` and the
/// two beside it, in its own units.
#[derive(Debug)]
struct Axes {
    files: [PathBuf; 3],
    scale: f64,
    offset: Vector,
    /// From the sensor's axes to the device's.
    mount: [Vector; 3],
}

const AS_IT_IS: [Vector; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn number_in(file: &Path) -> Option<f64> {
    std::fs::read_to_string(file)
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
}

/// A mount matrix as the kernel and udev write one:
/// `0, 1, 0; 1, 0, 0; 0, 0, 1`. Nothing for one that is not of numbers, and
/// not for one that is flat, which would lose an axis.
fn matrix(text: &str) -> Option<[Vector; 3]> {
    let mut rows = text.trim().split(';').map(|row| {
        let mut cells = row.split(',').map(|cell| cell.trim().parse::<f64>().ok());
        let row = [cells.next()??, cells.next()??, cells.next()??];
        (cells.next().is_none() && row.iter().all(|cell| cell.is_finite())).then_some(row)
    });
    let [a, b, c] = [rows.next()??, rows.next()??, rows.next()??];
    let across = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0]);
    (rows.next().is_none() && across.abs() > 1e-6).then_some([a, b, c])
}

impl Axes {
    /// The sensor `kind` (`accel`, `anglvel`) of `device`, if it has one.
    fn of(device: &Path, kind: &str) -> Option<Self> {
        let named = |axis: &str, what: &str| device.join(format!("in_{kind}{axis}_{what}"));
        let files = ["_x", "_y", "_z"].map(|axis| named(axis, "raw"));
        if !files.iter().all(|file| file.exists()) {
            return None;
        }
        let shared = |what: &str| number_in(&named("", what));
        let mount = udev::Device::from_syspath(device)
            .ok()
            .and_then(|device| {
                let set = device.property_value("ACCEL_MOUNT_MATRIX")?;
                matrix(set.to_str()?)
            })
            .or_else(|| {
                [named("", "mount_matrix"), device.join("in_mount_matrix")]
                    .iter()
                    .find_map(|file| matrix(&std::fs::read_to_string(file).ok()?))
            })
            .unwrap_or(AS_IT_IS);
        Some(Self {
            scale: shared("scale").unwrap_or(1.0),
            offset: ["_x", "_y", "_z"]
                .map(|axis| number_in(&named(axis, "offset")).or_else(|| shared("offset")))
                .map(|offset| offset.unwrap_or(0.0)),
            files,
            mount,
        })
    }

    /// What it says now, on the screen's axes.
    fn read(&self) -> Option<Vector> {
        let mut raw = [0.0; 3];
        for ((value, file), offset) in raw.iter_mut().zip(&self.files).zip(self.offset) {
            *value = (number_in(file)? + offset) * self.scale;
        }
        let on = self.mount.map(|row| {
            row.iter()
                .zip(raw)
                .map(|(cell, value)| cell * value)
                .sum::<f64>()
        });
        Some([on[0], -on[1], -on[2]])
    }
}

/// The devices' own sensors, the first of each kind. A lid and a base have
/// one each: the base's is not the screen's.
fn find(folder: &Path) -> (Option<Axes>, Option<Axes>) {
    let mut devices: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|device| {
            let at = ["label", "location"]
                .iter()
                .find_map(|file| std::fs::read_to_string(device.join(file)).ok());
            !at.is_some_and(|at| at.contains("base"))
        })
        .collect();
    devices.sort();
    let first = |kind| devices.iter().find_map(|device| Axes::of(device, kind));
    (first("accel"), first("anglvel"))
}

/// The lean and the movement, read until this is dropped.
#[derive(Debug)]
pub(crate) struct Motion {
    pub(crate) facts: mpsc::Receiver<Fact>,
    /// Hung up as this goes, which ends the thread at its next reading.
    _stop: mpsc::Sender<()>,
}

impl Motion {
    /// Read the sensors in `folder` at the settings' rate. Nothing at a rate
    /// of 0, and with no accelerometer there.
    pub(crate) fn start(folder: &Path, settings: Settings) -> Option<Self> {
        let pause = Duration::try_from_secs_f64(settings.rate.recip()).ok()?;
        let (accel, turn) = find(folder);
        let accel = accel?;
        let (say, facts) = mpsc::channel();
        let (stop, stopped) = mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("solium-motion".to_owned())
            .spawn(move || {
                let mut lean = Lean::new(settings, pause);
                while stopped.recv_timeout(pause) == Err(mpsc::RecvTimeoutError::Timeout) {
                    let Some(now) = accel.read() else {
                        continue;
                    };
                    let turning = turn.as_ref().and_then(Axes::read);
                    if let Some(view) = lean.step(now, turning)
                        && say.send_and_ring(Fact::View(Box::new(view))).is_err()
                    {
                        return;
                    }
                }
            })
            .inspect_err(|err| tracing::warn!(?err, "no thread for the lean"))
            .ok()?;
        Some(Self { facts, _stop: stop })
    }
}

/// Which way is down, followed through a shaking hand.
#[derive(Debug)]
struct Lean {
    /// How much of the way to a new reading one reading goes.
    share: f64,
    still: f64,
    down: Option<Vector>,
    told: Option<(Vector, Vector)>,
}

fn length(of: Vector) -> f64 {
    of.iter().map(|each| each * each).sum::<f64>().sqrt()
}

fn apart(a: Vector, b: Vector) -> f64 {
    length([a[0] - b[0], a[1] - b[1], a[2] - b[2]])
}

fn vector(of: Vector) -> Json {
    Json::Object(
        ["x", "y", "z"]
            .into_iter()
            .zip(of)
            .map(|(axis, value)| (axis.to_owned(), rounded(value)))
            .collect(),
    )
}

fn rounded(value: f64) -> Json {
    // Without the sign of a zero.
    Json::Number((value * 1000.0).round() / 1000.0 + 0.0)
}

impl Lean {
    fn new(settings: Settings, every: Duration) -> Self {
        Self {
            share: if settings.smooth.is_zero() {
                1.0
            } else {
                1.0 - (-every.as_secs_f64() / settings.smooth.as_secs_f64()).exp()
            },
            still: settings.still,
            down: None,
            told: None,
        }
    }

    /// A reading more: what to tell, when it is not what was told last.
    fn step(&mut self, moved: Vector, turning: Option<Vector>) -> Option<View> {
        let before = self.down.unwrap_or(moved);
        let down = [0, 1, 2].map(|axis| before[axis] + (moved[axis] - before[axis]) * self.share);
        self.down = Some(down);
        let size = length(down);
        // Falling, there is no down to speak of: it stays what it was.
        let lean = if size > 1e-3 {
            down.map(|each| each / size)
        } else {
            self.told.map_or([0.0; 3], |(lean, _)| lean)
        };
        let turn = turning.unwrap_or_default();
        if self.told.is_some_and(|(told, turned)| {
            apart(told, lean) < self.still && apart(turned, turn) < self.still
        }) {
            return None;
        }
        self.told = Some((lean, turn));
        Some(View {
            available: true,
            values: Row::from([
                ("tiltX", rounded(lean[0])),
                ("tiltY", rounded(lean[1])),
                ("tiltZ", rounded(lean[2])),
                ("acceleration", vector(moved)),
                ("rotation", turning.map_or(Json::Null, vector)),
            ]),
            lists: Vec::new(),
        })
    }
}

/// What moves many times a second: for a scene to read, and no event of a
/// configuration's.
pub(crate) const MOVING: [&str; 5] = ["tiltX", "tiltY", "tiltZ", "acceleration", "rotation"];

#[cfg(test)]
mod tests;
