//! Lighting a monitor in HDR, and giving the display back (#248): the part
//! of `crate::hdr` that holds the hardware's handles.
//!
//! **A monitor that cannot be lit in HDR is lit in SDR**, whoever refuses:
//! its EDID, its driver's properties, this renderer, the format test, or the
//! first frame after it was dark (`crate::hdr::Trial`). Each is said in the
//! log, and the same settings are not tried again until they change
//! ([`State::not_in_hdr`]).
//!
//! None of this is reached by a test: it needs a display. What decides is in
//! `crate::hdr`, which has them; `dev/hdr-tty.sh` is the run by hand.

use std::time::Duration;

use smithay::{
    backend::{
        allocator::Fourcc,
        drm::{DrmDevice, DrmDeviceFd, compositor::FrameFlags},
        renderer::gles::GlesRenderer,
    },
    output::Output,
    reexports::{
        calloop::timer::{TimeoutAction, Timer},
        drm::control::connector,
    },
    utils::{Physical, Size},
};

use super::State;
use crate::{
    hdr::{
        self, Panel,
        canvas::Canvas,
        edid, metadata,
        signal::{self, Kms, Raised},
    },
    render::Element,
};

/// What is behind everything, as `State::render` has it.
const BACKDROP: [f32; 4] = [0.05, 0.05, 0.06, 1.0];

/// How long a switch to another VT may take before it is taken for one to
/// the VT this already is.
const STILL_HERE: Duration = Duration::from_millis(700);

/// How a monitor's colour was set up when it was lit.
#[derive(Debug)]
pub(super) struct Light {
    hdr: Option<Hdr>,
    raised: Raised,
    bit_depth: u8,
    /// The settings it was lit with.
    wanted: hdr::LitAs,
}

#[derive(Debug)]
struct Hdr {
    canvas: Canvas,
    panel: Panel,
    trial: hdr::Trial,
}

impl Light {
    pub(super) const fn hdr(&self) -> bool {
        self.hdr.is_some()
    }

    pub(super) fn panel(&self) -> Option<Panel> {
        self.hdr.as_ref().map(|hdr| hdr.panel)
    }

    pub(super) const fn wanted(&self) -> hdr::LitAs {
        self.wanted
    }

    /// The scanout formats to try.
    pub(super) fn formats(&self) -> Vec<Fourcc> {
        hdr::formats(self.hdr(), self.bit_depth)
    }

    /// Nothing drawn before can be relied on.
    pub(super) fn forget(&mut self) {
        if let Some(hdr) = &mut self.hdr {
            hdr.canvas.forget();
        }
    }

    /// The display was dark and the next frame lights it again, which the
    /// driver may refuse though it took the one before.
    pub(super) fn relit(&mut self) {
        self.forget();
        if let Some(hdr) = &mut self.hdr {
            hdr.trial.again();
        }
    }

    /// The driver took a frame.
    pub(super) fn landed(&mut self) {
        if let Some(hdr) = &mut self.hdr {
            hdr.trial.landed();
        }
    }

    /// Whether a frame that failed just now was the one to light the monitor
    /// in HDR.
    pub(super) fn refused(&self) -> bool {
        self.hdr.as_ref().is_some_and(|hdr| hdr.trial.refuses())
    }

    /// The frame as this monitor is handed it: itself, on one not in HDR.
    /// `None` when it could not be drawn, and the display keeps the picture
    /// it has, as a monitor in SDR does.
    pub(super) fn frame(
        &mut self,
        renderer: &mut GlesRenderer,
        elements: Vec<Element>,
        output: &Output,
        sdr_white: f64,
        flags: FrameFlags,
    ) -> Option<(Vec<Element>, FrameFlags)> {
        let Some(hdr) = &mut self.hdr else {
            return Some((elements, flags));
        };
        let scale = output.current_scale().fractional_scale();
        let size: Size<i32, Physical> = output.current_transform().transform_size(
            output
                .current_mode()
                .map(|mode| mode.size)
                .unwrap_or_default(),
        );
        // A plane shows its buffer's values as they are, so only what is
        // already in the monitor's own space may have one.
        let elements = match crate::colour::draw::untouched(elements, size, scale, sdr_white) {
            Ok(whole) => {
                return Some((
                    vec![whole],
                    flags.intersection(
                        FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT
                            | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY,
                    ),
                ));
            }
            Err(elements) => elements,
        };
        let peak = hdr.panel.max_nits.unwrap_or(10_000.0);
        let drawn = hdr.canvas.compose(
            renderer,
            &elements,
            (size, scale),
            BACKDROP,
            (sdr_white, peak),
        );
        match drawn {
            Ok(frame) => Some((vec![Element::Encoded(frame)], FrameFlags::empty())),
            Err(err) => {
                tracing::warn!(?err, monitor = output.name(), "no HDR frame");
                None
            }
        }
    }
}

/// Set a dark connector up as its entry in `monitors` asks, and say what
/// came of it. `refused`: HDR was tried with these settings and failed.
pub(super) fn light(
    drm: &DrmDevice,
    renderer: Option<&mut GlesRenderer>,
    connector: connector::Handle,
    (monitor, size): (&str, Size<i32, Physical>),
    wanted: &hdr::Wanted,
    refused: bool,
) -> Light {
    let kms = Kms {
        device: drm.device_fd(),
        connector,
    };
    if !drm.is_atomic() {
        if wanted.hdr || wanted.bit_depth > 8 {
            tracing::warn!(
                monitor,
                "hdr and bit_depth need atomic modesetting, which this driver does not offer"
            );
        }
        return plain(wanted, 8, Raised::default());
    }
    // Whatever was left on here, by a monitor of ours or another compositor.
    lower(&kms, monitor, Raised::default());
    if wanted.hdr && !refused {
        match raise_hdr(&kms, renderer, size, wanted) {
            Ok((hdr, raised)) => {
                tracing::info!(
                    monitor,
                    max_nits = hdr.panel.max_nits,
                    min_nits = hdr.panel.min_nits,
                    sdr_white = wanted.sdr_white,
                    "hdr: PQ and BT.2020"
                );
                return Light {
                    hdr: Some(hdr),
                    raised,
                    bit_depth: 10,
                    wanted: wanted.lit_as(),
                };
            }
            Err(why) => tracing::warn!(monitor, why, "asked for hdr and it stays SDR"),
        }
    }
    let raised = if wanted.bit_depth > 8 {
        signal::raise(&kms, None, u64::from(wanted.bit_depth)).unwrap_or_else(|why| {
            tracing::warn!(monitor, why, "could not ask for more bits a channel");
            Raised::default()
        })
    } else {
        Raised::default()
    };
    plain(wanted, wanted.bit_depth, raised)
}

fn plain(wanted: &hdr::Wanted, bit_depth: u8, raised: Raised) -> Light {
    Light {
        hdr: None,
        raised,
        bit_depth,
        wanted: wanted.lit_as(),
    }
}

fn raise_hdr(
    kms: &Kms<'_, DrmDeviceFd>,
    renderer: Option<&mut GlesRenderer>,
    size: Size<i32, Physical>,
    wanted: &hdr::Wanted,
) -> Result<(Hdr, Raised), String> {
    let edid = signal::edid(kms.device, kms.connector).ok_or("it has no EDID to say it can")?;
    let panel = hdr::panel(wanted, &edid::parse(&edid)?)?;
    // Before the display is told anything.
    let canvas = Canvas::new(renderer.ok_or("there is no renderer")?, size)
        .map_err(|err| format!("{err:#}"))?;
    let raised = signal::raise(kms, Some(&metadata::blob(&panel)), 10)?;
    Ok((
        Hdr {
            canvas,
            panel,
            trial: hdr::Trial::default(),
        },
        raised,
    ))
}

fn lower(kms: &Kms<'_, DrmDeviceFd>, monitor: &str, raised: Raised) {
    match signal::lower(kms, raised) {
        Ok(true) => tracing::info!(monitor, "the display is told SDR again"),
        Ok(false) => {}
        Err(err) => tracing::warn!(?err, monitor, "could not tell the display SDR again"),
    }
}

/// A monitor that is dark now, told SDR again if it was told anything else.
pub(super) fn put_back(
    drm: &DrmDevice,
    connector: connector::Handle,
    monitor: &str,
    light: &Light,
) {
    if light.hdr() || light.raised != Raised::default() {
        let kms = Kms {
            device: drm.device_fd(),
            connector,
        };
        lower(&kms, monitor, light.raised);
    }
}

impl State {
    /// The frame to light screen `index` in HDR failed: lit again without, by
    /// the path a reload takes.
    pub(super) fn not_in_hdr(&mut self, index: usize) {
        let Some(screen) = self.screens.get(index) else {
            return;
        };
        if !screen.light.refused() {
            return;
        }
        let monitor = screen.output.name();
        tracing::warn!(
            monitor,
            "the first HDR frame since it was lit failed; it goes to SDR"
        );
        self.hdr_refused.insert(monitor, screen.light.wanted());
        self.solium.rescan_outputs = true;
    }

    /// A key asked for another VT: told SDR now, while the display is still
    /// ours. logind takes it away before it says the session is paused, and
    /// a text console takes nothing back itself, so its colours would be
    /// read as PQ. Asked for the VT this already is, no pause comes, and the
    /// displays are told HDR again.
    pub(super) fn switch_hdr(&mut self) {
        if !self.screens.iter().any(|screen| screen.light.hdr()) {
            return;
        }
        self.pause_hdr();
        let armed = self.handle.insert_source(
            Timer::from_duration(STILL_HERE),
            |_, (), state: &mut Self| {
                if state.active {
                    state.resume_hdr();
                }
                TimeoutAction::Drop
            },
        );
        if let Err(err) = armed {
            tracing::warn!(?err, "no timer to come back to HDR by");
            self.resume_hdr();
        }
    }

    /// The session goes to another VT, by a key or not. Where the seat has
    /// already taken the display away, the driver refuses what
    /// [`Self::switch_hdr`] did not do first.
    pub(super) fn pause_hdr(&self) {
        let Some(drm) = self.drm.as_ref() else {
            return;
        };
        for screen in self.screens.iter().filter(|screen| screen.light.hdr()) {
            let kms = Kms {
                device: drm.device_fd(),
                connector: screen.connector,
            };
            if let Err(err) = signal::lower(&kms, screen.light.raised) {
                tracing::debug!(?err, monitor = screen.output.name(), "left in HDR");
            }
        }
    }

    /// And back from it, before a frame is drawn: whatever held the display
    /// meanwhile may have set its own.
    pub(super) fn resume_hdr(&mut self) {
        let Some(drm) = self.drm.as_ref() else {
            return;
        };
        let mut lost = Vec::new();
        for (index, screen) in self.screens.iter_mut().enumerate() {
            let kms = Kms {
                device: drm.device_fd(),
                connector: screen.connector,
            };
            let Some(panel) = screen.light.panel() else {
                if drm.is_atomic() {
                    lower(&kms, &screen.output.name(), Raised::default());
                }
                continue;
            };
            screen.light.relit();
            match signal::raise(&kms, Some(&metadata::blob(&panel)), 10) {
                // `light.raised` stays as it was: `max bpc` goes back to what
                // it was before the session.
                Ok(_) => {}
                Err(why) => {
                    tracing::warn!(why, monitor = screen.output.name(), "HDR did not come back");
                    lost.push(index);
                }
            }
        }
        for index in lost {
            self.not_in_hdr(index);
        }
    }

    /// The session is over: every display dark, and told SDR again, before
    /// smithay puts back what was on them when it began.
    pub(super) fn leave_hdr(&mut self) {
        if !self.active {
            return;
        }
        let Some(drm) = self.drm.as_ref() else {
            return;
        };
        for screen in &mut self.screens {
            if !screen.light.hdr() && screen.light.raised == Raised::default() {
                continue;
            }
            let monitor = screen.output.name();
            if let Err(err) = screen.compositor.clear() {
                tracing::warn!(?err, monitor, "could not darken a display on the way out");
            }
            put_back(drm, screen.connector, &monitor, &screen.light);
        }
    }

    /// What `--probe` prints of a connector's HDR.
    pub(super) fn said_by(card: &super::Card, connector: connector::Handle) -> String {
        let now = signal::now(&Kms {
            device: card,
            connector,
        });
        format!(
            "{}; {now}",
            hdr::describe(signal::edid(card, connector).as_deref())
        )
    }
}
