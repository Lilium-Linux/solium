//! The panel's backlight: read from the kernel's own files, and set through
//! logind, which lets the session in front do it without being root.
//!
//! **Smooth to animate.** One thread makes the calls, one at a time, and
//! takes only the newest level asked for when it is free for the next, so an
//! animation at 260 steps a second goes at the speed the panel's driver does
//! and ends where it was sent, never behind a queue
//! (`tests::only_the_newest_of_many_levels_is_set`).
//!
//! What changes it otherwise, a laptop's own keys or its firmware, is heard
//! from udev; nothing looks at a file to see.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::mpsc,
};

use smithay::reexports::{
    calloop::{self, generic::Generic, ping::Ping},
    udev,
};

use super::{Row, View, bus::Fact, fraction};
use crate::{json::Json, stillness::Ringing as _};

const LOGIND: &str = "org.freedesktop.login1";
const SESSION_PATH: &str = "/org/freedesktop/login1/session/auto";
const SESSION: &str = "org.freedesktop.login1.Session";

enum Heard {
    /// A level asked for: of one panel or of them all, set or moved by.
    Set {
        panel: Option<String>,
        level: Level,
    },
    /// The kernel said one changed.
    Changed,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Level {
    To(f64),
    By(f64),
}

/// One panel's backlight.
#[derive(Clone, Debug, PartialEq)]
struct Panel {
    name: String,
    raw: u32,
    most: u32,
    /// How much its driver is to be believed: the firmware's own first, as
    /// the kernel's documentation has it.
    rank: u8,
}

/// The backlight, followed until this is dropped.
#[derive(Debug)]
pub(crate) struct Backlight {
    pub(crate) facts: mpsc::Receiver<Fact>,
    say: mpsc::Sender<Heard>,
    stop: Option<Ping>,
}

impl Backlight {
    /// Follow the panels in `folder`, set over `bus` if there is one. `watch`
    /// is for the kernel's own folder, which udev tells of.
    pub(crate) fn start(bus: Option<Option<String>>, folder: PathBuf, watch: bool) -> Option<Self> {
        let (facts_out, facts) = mpsc::channel();
        let (say, hear) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("solium-brightness".to_owned())
            .spawn(move || work(bus, &folder, &hear, &facts_out));
        if let Err(err) = spawned {
            tracing::warn!(?err, "no thread for the backlight");
            return None;
        }
        let stop = watch.then(|| listen(say.clone())).flatten();
        Some(Self { facts, say, stop })
    }

    /// `brightness.set{ id, value }` or `{ id, by }`.
    pub(crate) fn set(&self, data: &Json) -> Result<(), &'static str> {
        let number = |key: &str| match data.get(key) {
            Some(Json::Number(number)) if number.is_finite() => Some(*number),
            _ => None,
        };
        let level = match (number("value"), number("by")) {
            (Some(to), None) => Level::To(to.clamp(0.0, 1.0)),
            (None, Some(by)) => Level::By(by.clamp(-1.0, 1.0)),
            _ => return Err("bad-data"),
        };
        let panel = data.get("id").and_then(Json::as_str).map(str::to_owned);
        self.say
            .send(Heard::Set { panel, level })
            .map_err(|_| "unavailable")
    }
}

impl Drop for Backlight {
    fn drop(&mut self) {
        let _ = self.say.send(Heard::Stop);
        if let Some(stop) = &self.stop {
            stop.ping();
        }
    }
}

/// udev's word on the backlights, on a thread that sleeps until there is one.
fn listen(say: mpsc::Sender<Heard>) -> Option<Ping> {
    let (ping, stop) = match calloop::ping::make_ping() {
        Ok(made) => made,
        Err(err) => {
            tracing::warn!(?err, "nothing to end the backlight's listener with");
            return None;
        }
    };
    let spawned = std::thread::Builder::new()
        .name("solium-brightness-hear".to_owned())
        .spawn(move || {
            if let Err(err) = hear(&say, stop) {
                tracing::warn!(%err, "a backlight changed by others is not followed");
            }
        });
    spawned
        .inspect_err(|err| tracing::warn!(?err, "no thread to hear of the backlight"))
        .is_ok()
        .then_some(ping)
}

fn hear(say: &mpsc::Sender<Heard>, stop: calloop::ping::PingSource) -> anyhow::Result<()> {
    let socket = udev::MonitorBuilder::new()?
        .match_subsystem("backlight")?
        .listen()?;
    let mut events = calloop::EventLoop::<bool>::try_new()?;
    let handle = events.handle();
    let failed = |err: &dyn std::fmt::Display| anyhow::anyhow!("{err}");
    handle
        .insert_source(stop, |(), (), stopped| *stopped = true)
        .map_err(|err| failed(&err))?;
    handle
        .insert_source(
            Generic::new(socket, calloop::Interest::READ, calloop::Mode::Level),
            |_, socket, _| {
                // However many there are, they are one look.
                if socket.iter().count() > 0 {
                    let _ = say.send(Heard::Changed);
                }
                Ok(calloop::PostAction::Continue)
            },
        )
        .map_err(|err| failed(&err))?;
    let mut stopped = false;
    while !stopped {
        events.dispatch(None, &mut stopped)?;
    }
    Ok(())
}

fn work(
    bus: Option<Option<String>>,
    folder: &Path,
    hear: &mpsc::Receiver<Heard>,
    facts: &mpsc::Sender<Fact>,
) {
    let mut panels = read(folder);
    let mut shown = None;
    let mut show = |panels: &[Panel]| {
        let view = view(panels);
        if shown.as_ref() != Some(&view) {
            shown = Some(view.clone());
            let _ = facts.send_and_ring(Fact::View(Box::new(view)));
        }
    };
    show(&panels);
    // Connected at the first change: to read a level takes no bus.
    let mut connection = None;
    while let Ok(first) = hear.recv() {
        let mut heard = vec![first];
        heard.extend(hear.try_iter());
        if heard.iter().any(|each| matches!(each, Heard::Stop)) {
            return;
        }
        let mut wanted = BTreeMap::new();
        for each in heard {
            if let Heard::Set { panel, level } = each {
                aim(&panels, &mut wanted, panel.as_deref(), level);
            }
        }
        if wanted.is_empty() {
            panels = read(folder);
            show(&panels);
            continue;
        }
        for (name, raw) in wanted {
            let Some(panel) = panels.iter_mut().find(|panel| panel.name == name) else {
                continue;
            };
            if panel.raw == raw {
                continue;
            }
            let before = std::mem::replace(&mut panel.raw, raw);
            // Shown before it is done: the slider is under somebody's finger.
            show(&panels);
            if let Err(error) = set(&mut connection, bus.as_ref(), &name, raw) {
                if let Some(panel) = panels.iter_mut().find(|panel| panel.name == name) {
                    panel.raw = before;
                }
                show(&panels);
                let _ = facts.send_and_ring(Fact::Failed {
                    action: "brightness.set".to_owned(),
                    error,
                });
            }
        }
    }
}

/// Where the panels are to be after `level`, each level on top of the one
/// asked for before it.
fn aim(panels: &[Panel], wanted: &mut BTreeMap<String, u32>, name: Option<&str>, level: Level) {
    for panel in panels
        .iter()
        .filter(|panel| name.is_none_or(|name| name == panel.name))
    {
        let now = wanted.get(&panel.name).copied().unwrap_or(panel.raw);
        let most = f64::from(panel.most);
        let raw = match level {
            Level::To(to) => to * most,
            Level::By(by) => {
                // At least one step, where a panel has few.
                let moved = f64::from(now) + by * most;
                if (moved.round() - f64::from(now)).abs() < 1.0 {
                    f64::from(now) + by.signum()
                } else {
                    moved
                }
            }
        };
        // Never 0, which many panels take for off, with no way to see how to
        // turn them on again.
        // `tests::a_panel_is_never_turned_all_the_way_off`.
        wanted.insert(panel.name.clone(), raw.round().clamp(1.0, most) as u32);
    }
}

fn set(
    connection: &mut Option<zbus::blocking::Connection>,
    bus: Option<&Option<String>>,
    name: &str,
    raw: u32,
) -> Result<(), String> {
    let bus = bus.ok_or("unavailable")?;
    if connection.is_none() {
        *connection = super::bus::connect(bus.as_deref())
            .inspect_err(|err| tracing::warn!(?err, "no bus to set the backlight over"))
            .ok();
    }
    let held = connection.as_ref().ok_or("unavailable")?;
    held.call_method(
        Some(LOGIND),
        SESSION_PATH,
        Some(SESSION),
        "SetBrightness",
        &("backlight", name, raw),
    )
    .map(drop)
    .map_err(|err| match err {
        zbus::Error::MethodError(name, _, _) => name.as_str().to_owned(),
        err => {
            tracing::info!(?err, "the backlight was not set");
            *connection = None;
            "failed".to_owned()
        }
    })
}

fn read(folder: &Path) -> Vec<Panel> {
    let mut panels: Vec<Panel> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let word = |file: &str| std::fs::read_to_string(entry.path().join(file)).ok();
            let number = |file: &str| word(file)?.trim().parse::<u32>().ok();
            Some(Panel {
                name: entry.file_name().into_string().ok()?,
                raw: number("brightness")?,
                most: number("max_brightness").filter(|most| *most > 0)?,
                rank: match word("type").as_deref().map(str::trim) {
                    Some("firmware") => 0,
                    Some("platform") => 1,
                    _ => 2,
                },
            })
        })
        .collect();
    panels.sort_by(|a, b| (a.rank, &a.name).cmp(&(b.rank, &b.name)));
    panels
}

fn view(panels: &[Panel]) -> View {
    let level = |panel: &Panel| fraction(f64::from(panel.raw) / f64::from(panel.most));
    View {
        available: !panels.is_empty(),
        values: Row::from([("level", panels.first().map_or(Json::Null, level))]),
        lists: vec![(
            "panels",
            panels
                .iter()
                .map(|panel| {
                    Row::from([
                        ("id", Json::Text(panel.name.clone())),
                        ("level", level(panel)),
                        ("steps", Json::Number(f64::from(panel.most))),
                    ])
                })
                .collect(),
        )],
    }
}

#[cfg(test)]
mod tests;
