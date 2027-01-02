//! Monitors with no connector: `virtual = true` in `monitors` (#246).
//!
//! An `Output` like any other, in the space, with its global, its work area,
//! its scale and its workspaces, at whatever size and refresh the arrangement
//! says. Only what is behind it differs: no display shows it, so **its picture
//! is drawn when something captures it, straight into what captures it**, and
//! one nothing captures costs the GPU nothing beside a display that is lit
//! ([`Solium::virtual_pictures`]). That is a screen share, a stream to a
//! tablet (`examples/sunshine/`), or a screenshot.
//!
//! **Paced by its own clock.** There is no flip to wait for, so a pass over it
//! comes on a grid of its own refresh, and only while it owes one: something
//! changed, something moves, or a capture waits. The pass is its own
//! (`drawing.rs`: only this monitor's work is done in it) and what captures it
//! is answered in it, so a 60 Hz stream does not ask a 260 Hz monitor beside
//! it for frames, nor wait for that one's.
//!
//! **Here as soon as it is asked for.** It needs no backend, so it is made as
//! the arrangement is applied, and a script that asked for it can name it in
//! its next line. It goes the way an unplugged monitor goes
//! ([`Solium::monitor_gone`]), so its windows come home; and it goes only once
//! the monitors the same arrangement turned on are lit, so there is somewhere
//! for them to come home to.
//! `state::tests::real_client::virtual_monitors`.

use std::time::Duration;

use smithay::{
    backend::renderer::gles::GlesRenderer,
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::wayland_server::backend::GlobalId,
    utils::{Logical, Rectangle, Transform},
};

use crate::{
    monitor::{Arrangement, Wanted},
    state::Solium,
};

/// The mode of one that names none.
const DEFAULT: (i32, i32, i32) = (1920, 1080, 60);

/// The largest side one may have, in pixels, and the fastest it may be, in
/// hertz: past what any GPU here draws to, and so a typo rather than a request.
const LARGEST: i32 = 16_384;
const FASTEST: i32 = 1_000;

/// One of them.
#[derive(Debug)]
struct Virtual {
    output: Output,
    global: GlobalId,
    /// The pass last made over it, which the next ones keep the phase of.
    drawn: Option<Duration>,
    /// Something changed since, or a capture of it waits.
    owed: bool,
    /// It has been told off ([`Solium::output_dark`]), and is passed over.
    dark: bool,
    /// How many passes there have been: its frames' sequence.
    passes: u64,
}

impl Virtual {
    fn interval(&self) -> Duration {
        interval(&self.output)
    }

    /// When its next pass may be.
    fn next(&self, now: Duration) -> Duration {
        match self.drawn {
            None => now,
            Some(drawn) if drawn > now => now,
            Some(drawn) => drawn + self.interval(),
        }
    }
}

/// Every monitor with no connector.
#[derive(Debug, Default)]
pub(crate) struct VirtualMonitors {
    live: Vec<Virtual>,
    /// The monitors have been announced once, so one asked for is made.
    /// Asked for by a configuration that loads before them, it waits, and
    /// comes up beside the real ones rather than in their place.
    ready: bool,
    /// When the timer armed for the next pass goes off.
    pub(crate) armed: Option<Duration>,
}

/// How long one frame of `output` is.
fn interval(output: &Output) -> Duration {
    let refresh = output.current_mode().map_or(60_000, |mode| mode.refresh);
    Duration::from_secs_f64(1000.0 / f64::from(refresh.max(1)))
}

/// The mode `wanted` is, or why one with no connector cannot be driven at it:
/// there is no list of modes to choose from, so it is the size named and
/// nothing like `best`. 60 Hz when no refresh is named.
/// `tests::a_mode_is_the_size_named_or_a_reason`.
pub(crate) fn mode_of(wanted: Wanted) -> Result<Mode, String> {
    let (width, height, refresh) = match wanted {
        Wanted::Best => DEFAULT,
        Wanted::Exact {
            width,
            height,
            refresh,
        } => (width, height, refresh.unwrap_or(DEFAULT.2)),
        Wanted::Preferred | Wanted::Widest => {
            return Err("it has no modes to choose from: name one, as 2560x1600@120".to_owned());
        }
    };
    if !(1..=LARGEST).contains(&width) || !(1..=LARGEST).contains(&height) {
        return Err(format!(
            "{width}x{height} is not a size: each side is from 1 to {LARGEST}"
        ));
    }
    if !(1..=FASTEST).contains(&refresh) {
        return Err(format!("{refresh} Hz is not from 1 to {FASTEST}"));
    }
    Ok(Mode {
        size: (width, height).into(),
        refresh: refresh * 1000,
    })
}

impl VirtualMonitors {
    pub(crate) fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    pub(crate) fn has(&self, output: &Output) -> bool {
        self.live.iter().any(|each| &each.output == output)
    }

    /// Everything changed, as far as anyone knows: each owes a pass.
    fn owe(&mut self) {
        for each in &mut self.live {
            each.owed = true;
        }
    }

    /// The ones a pass at `now` is over: due by their own refresh, and owing
    /// one, as all do while something changed or moves (`wanted`).
    fn due(&self, now: Duration, wanted: bool) -> Vec<Output> {
        self.live
            .iter()
            .filter(|each| (each.owed || wanted) && !each.dark && each.next(now) <= now)
            .map(|each| each.output.clone())
            .collect()
    }

    /// How long until a pass is due, or `None` when none owes one.
    /// `tests::a_pass_keeps_to_the_monitors_own_refresh_and_stops_when_nothing_is_owed`.
    fn wait(&self, now: Duration, wanted: bool) -> Option<Duration> {
        self.live
            .iter()
            .filter(|each| (each.owed || wanted) && !each.dark)
            .map(|each| each.next(now).saturating_sub(now))
            .min()
    }

    /// A pass over `output` at `now`: the next keeps the grid, unless this
    /// one is later than a whole frame, as the first after a rest is.
    pub(crate) fn passed(&mut self, output: &Output, now: Duration) -> u64 {
        let Some(each) = self.live.iter_mut().find(|each| &each.output == output) else {
            return 0;
        };
        let interval = each.interval();
        each.drawn = Some(match each.drawn {
            Some(drawn) if drawn <= now && now - drawn < interval * 2 => drawn + interval,
            _ => now,
        });
        each.owed = false;
        each.passes += 1;
        each.passes
    }
}

impl Solium {
    /// Whether no display is behind `output`.
    pub(crate) fn is_virtual(&self, output: &Output) -> bool {
        self.virtual_monitors.has(output)
    }

    /// The monitors a display is behind: what a backend draws.
    pub(crate) fn displays(&self) -> impl Iterator<Item = &Output> {
        self.space
            .outputs()
            .filter(|output| !self.is_virtual(output))
    }

    /// The rectangle the displays cover: a nested window's, which its
    /// pointer is measured against.
    pub(crate) fn displays_region(&self) -> Option<Rectangle<i32, Logical>> {
        self.displays()
            .filter_map(|output| self.space.output_geometry(output))
            .reduce(Rectangle::merge)
    }

    /// A backend begins a pass over its displays, which takes what was asked
    /// for with `redraw`: the monitors with none still owe it.
    pub(crate) fn take_redraw(&mut self) {
        if std::mem::take(&mut self.redraw) {
            self.virtual_monitors.owe();
        }
    }

    /// Something waits for a picture of `output`. Of a monitor with no
    /// connector it is that one's own next pass, and no display's.
    /// `state::tests::real_client::virtual_monitors::a_capture_of_one_asks_no_display_for_a_frame`.
    pub(crate) fn owe_picture(&mut self, output: &Output) {
        match self
            .virtual_monitors
            .live
            .iter_mut()
            .find(|each| &each.output == output)
        {
            Some(each) => each.owed = true,
            None => self.redraw = true,
        }
    }

    /// The monitors are up, so those with no connector may come beside them.
    pub(crate) fn virtual_monitors_ready(&mut self) {
        self.virtual_monitors.ready = true;
        self.sync_virtual_monitors(true);
    }

    /// The backend has looked at its connectors again, so a monitor the same
    /// arrangement turned on is lit, and one with no connector that it left
    /// out can go.
    pub(crate) fn displays_rescanned(&mut self) {
        if self.sync_virtual_monitors(true) {
            self.settle_monitors();
        }
    }

    /// Make the monitors with no connector the ones the arrangement names,
    /// at the modes it says, and say whether anything changed, which
    /// [`Self::settle_monitors`] then follows. With `take_away` false, those
    /// left out stay until [`Self::displays_rescanned`].
    pub(crate) fn sync_virtual_monitors(&mut self, take_away: bool) -> bool {
        if !self.virtual_monitors.ready {
            return false;
        }
        let wanted = wanted(&self.arrangement);
        let mut changed = false;
        if take_away {
            let (stay, go) = std::mem::take(&mut self.virtual_monitors.live)
                .into_iter()
                .partition(|each: &Virtual| {
                    let name = each.output.name();
                    wanted.iter().any(|(other, ..)| other == &name)
                });
            self.virtual_monitors.live = stay;
            for Virtual { output, global, .. } in go {
                tracing::info!(monitor = output.name(), "virtual monitor gone");
                self.monitor_gone(&output, global);
                // A capture of it has no picture to come.
                let (gone, kept) = std::mem::take(&mut self.pending_captures)
                    .into_iter()
                    .partition(|capture| capture.output == output);
                self.pending_captures = kept;
                let gone: Vec<crate::screencopy::Capture> = gone;
                for capture in &gone {
                    crate::screencopy::refuse(self, capture);
                }
                changed = true;
            }
        }
        for (name, mode, transform) in wanted {
            if let Some(each) = self
                .virtual_monitors
                .live
                .iter_mut()
                .find(|each| each.output.name() == name)
            {
                let was = each.output.current_mode();
                if was == Some(mode) && each.output.current_transform() == transform {
                    continue;
                }
                // Resized in place, so its windows stay on it and whoever
                // captures it is told the new size rather than that it ended.
                each.output
                    .change_current_state(Some(mode), Some(transform), None, None);
                each.output.set_preferred(mode);
                if let Some(was) = was.filter(|was| *was != mode) {
                    each.output.delete_mode(was);
                }
                each.owed = true;
                changed = true;
                continue;
            }
            if self.space.outputs().any(|output| output.name() == name) {
                tracing::warn!(
                    monitor = name,
                    "a virtual monitor cannot have the name of one that is here"
                );
                continue;
            }
            let output = Output::new(
                name.clone(),
                PhysicalProperties {
                    size: (0, 0).into(),
                    subpixel: Subpixel::Unknown,
                    make: "Solium".into(),
                    model: "Virtual".into(),
                },
            );
            let global = output.create_global::<Self>(&self.display_handle);
            output.change_current_state(Some(mode), Some(transform), None, Some((0, 0).into()));
            output.set_preferred(mode);
            // Mapped anywhere; `place_outputs` decides where.
            self.space.map_output(&output, (0, 0));
            tracing::info!(
                monitor = name,
                width = mode.size.w,
                height = mode.size.h,
                refresh = mode.refresh / 1000,
                "virtual monitor here"
            );
            self.virtual_monitors.live.push(Virtual {
                output,
                global,
                drawn: None,
                owed: true,
                dark: false,
                passes: 0,
            });
            changed = true;
        }
        changed
    }

    /// How long until a monitor with no connector is due a pass, for the
    /// loop to wake by; `None` when none owes one.
    pub(crate) fn virtual_wait(&self, animating: bool) -> Option<Duration> {
        self.virtual_monitors.wait(
            crate::pacing::monotonic_now(),
            self.redraw || self.animating || animating,
        )
    }

    /// Which of them a pass is due over now. One turned off is told so here,
    /// as a backend tells a display's, and passed over until it is on again.
    /// `state::tests::real_client::virtual_monitors::one_turned_off_owes_nothing`.
    pub(crate) fn virtual_due(&mut self, now: Duration, animating: bool) -> Vec<Output> {
        let mut gone_dark = Vec::new();
        for each in &mut self.virtual_monitors.live {
            let off = self.power.is_off(&each.output);
            if off && !each.dark {
                gone_dark.push(each.output.clone());
            }
            if !off && each.dark {
                each.owed = true;
            }
            each.dark = off;
        }
        for output in &gone_dark {
            self.output_dark(output);
        }
        self.virtual_monitors
            .due(now, self.redraw || self.animating || animating)
    }

    /// Whether a pass over `due` has a picture to make: a capture of one of
    /// them is to be answered in it. The rest of what a picture takes, every
    /// window's frame, capture and effect, is made for a display in its own
    /// passes, so made here as well, with nobody looking, it would be a second
    /// time over and out of that display's frames. With no display lit nobody
    /// else makes it, and it is made ready here, so the first capture finds
    /// the windows framed and the effects compiled.
    /// `state::tests::real_client::virtual_monitors::one_nobody_looks_at_has_no_picture_made`.
    pub(crate) fn virtual_pictures(&self, due: &[Output]) -> bool {
        self.pending_captures.iter().any(|capture| {
            due.contains(&capture.output) && !crate::screencopy::waits(self, capture)
        }) || !self.displays().any(|output| !self.power.is_off(output))
    }

    /// [`Solium::settle`] after a pass over virtual monitors, begun at `now`.
    /// Whatever landed in it was last drawn on a display on its way there, and
    /// with nothing moving any more nothing else would ask that display for
    /// the frame it has landed in.
    /// `state::tests::real_client::virtual_monitors::what_lands_in_its_pass_is_drawn_landed_on_the_display`.
    pub(crate) fn settle_virtual(&mut self, now: Duration, animating: bool) -> bool {
        let moved = self.animating || animating;
        let moving = self.settle(now);
        if moved && !moving && self.displays().next().is_some() {
            self.redraw = true;
        }
        moving
    }
}

/// The ones `arrangement` names, each with its mode and its rotation; one
/// whose mode is not one is said and left out.
fn wanted(arrangement: &Arrangement) -> Vec<(String, Mode, Transform)> {
    let mut wanted: Vec<(String, Mode, Transform)> = Vec::new();
    for (name, mode, transform) in arrangement.virtuals() {
        match mode_of(mode) {
            Ok(mode) if !wanted.iter().any(|(other, ..)| other == name) => {
                wanted.push((name.to_owned(), mode, transform));
            }
            Ok(_) => tracing::warn!(monitor = name, "two virtual monitors of one name"),
            Err(why) => tracing::warn!(monitor = name, why, "a virtual monitor was left out"),
        }
    }
    wanted
}

/// One pass over the monitors with no connector that are due one, when any
/// is: what they show is made, what captures them is answered, and their
/// clients are told they may draw the next. Returns whether anything still
/// moves, as [`Solium::settle`] says, or `None` when none was due.
///
/// What a backend's own pass does (`tty.rs`'s `render`), without the scanout.
/// It binds framebuffers of its own, so it goes between a backend's frames and
/// never inside one. No unit test reaches it, as none has a renderer:
/// `dev/virtual-monitor-check.sh` runs it and looks at the pictures.
pub(crate) fn pass(
    state: &mut Solium,
    renderer: &mut GlesRenderer,
    animating: bool,
) -> Option<bool> {
    let now = crate::pacing::monotonic_now();
    let due = state.virtual_due(now, animating);
    if due.is_empty() {
        return None;
    }
    // With a display beside them, what was asked for is that one's as well,
    // and its own pass takes it.
    if state.displays().next().is_none() {
        state.redraw = false;
    }
    let passes: Vec<u64> = due
        .iter()
        .map(|output| state.virtual_monitors.passed(output, now))
        .collect();
    // The session's clock, read before the picture is built, as a display's
    // pass reads it: what has landed by then is drawn landed.
    let begun = state.clock.now();
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    for output in &due {
        // Every commit applied by now is in what this pass makes (#76).
        crate::fifo::latch(output, now);
        state.send_resize_frames_on(output, wall, interval(output));
    }
    let _ = state.display_handle.flush_clients();

    let built_under = state.lock_frame();
    if state.virtual_pictures(&due) {
        let read = crate::explicit_sync::snapshot(state);
        let drawing = crate::drawing::Drawing::only(due.iter().map(Output::name).collect());
        let prepared = crate::render::prepare(state, renderer, drawing);
        crate::screencopy::settle(state, renderer, &prepared, |output| due.contains(output));
        crate::explicit_sync::submitted(state, renderer, read);
    }

    for (output, pass) in due.iter().zip(passes) {
        // It shows nothing of the session that a capture is not refused, so
        // from here on it has shown the lock it was passed over under.
        state.frame_presented(output, built_under);
        let mut feedback = state.presentation_feedback(output);
        // Without the vsync flag: this is when the pass over it was, and
        // nothing scans it out.
        feedback.presented::<_, smithay::utils::Monotonic>(
            now,
            smithay::wayland::presentation::Refresh::fixed(interval(output)),
            pass,
            smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::empty(),
        );
        state.send_frames_on(output, wall, interval(output));
        // Its picture is up as it is drawn.
        state.frame_drawn(output, interval(output), interval(output));
    }
    Some(state.settle_virtual(begun, animating))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(width: i32, height: i32, refresh: Option<i32>) -> Wanted {
        Wanted::Exact {
            width,
            height,
            refresh,
        }
    }

    #[test]
    fn a_mode_is_the_size_named_or_a_reason() {
        let mode = mode_of(exact(2388, 1668, Some(120))).expect("any size there is");
        assert_eq!(
            (mode.size.w, mode.size.h, mode.refresh),
            (2388, 1668, 120_000)
        );
        let mode = mode_of(exact(1080, 2340, None)).expect("no refresh named");
        assert_eq!(mode.refresh, 60_000);
        let mode = mode_of(Wanted::default()).expect("no mode named");
        assert_eq!((mode.size.w, mode.size.h), (1920, 1080));
        for refused in [
            Wanted::Widest,
            exact(0, 1080, None),
            exact(20_000, 1080, None),
            exact(1920, 1080, Some(5_000)),
        ] {
            assert!(mode_of(refused).is_err(), "{refused:?} was taken");
        }
    }

    fn one(refresh: i32) -> (VirtualMonitors, Output) {
        let display =
            smithay::reexports::wayland_server::Display::<Solium>::new().expect("a display");
        let output = Output::new(
            "V".to_owned(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: String::new(),
                model: String::new(),
            },
        );
        output.change_current_state(
            Some(Mode {
                size: (100, 100).into(),
                refresh,
            }),
            None,
            None,
            None,
        );
        let global = output.create_global::<Solium>(&display.handle());
        let live = vec![Virtual {
            output: output.clone(),
            global,
            drawn: None,
            owed: true,
            dark: false,
            passes: 0,
        }];
        (
            VirtualMonitors {
                live,
                ..VirtualMonitors::default()
            },
            output,
        )
    }

    /// **The refresh is its own, and a still one is not passed over at all**:
    /// 100 passes a second at 100 Hz whatever the loop wakes for, the grid
    /// kept when one is a little late, and nothing to wake for once nothing
    /// is owed.
    #[test]
    fn a_pass_keeps_to_the_monitors_own_refresh_and_stops_when_nothing_is_owed() {
        let ms = Duration::from_millis;
        let (mut monitors, output) = one(100_000);
        let start = ms(1_000);
        let mut passes = 0;
        // Woken every millisecond for a second, always something to draw.
        for at in 0..1_000 {
            let now = start + ms(at);
            if !monitors.due(now, true).is_empty() {
                passes = monitors.passed(&output, now);
            }
        }
        assert_eq!(passes, 100);

        // 3 ms late, and the next is where it would have been.
        let now = start + ms(1_003);
        assert_eq!(monitors.due(now, true).len(), 1);
        monitors.passed(&output, now);
        assert_eq!(monitors.wait(now, true), Some(ms(7)));
        assert_eq!(monitors.wait(now, false), None, "nothing is owed");
        monitors.owe();
        assert_eq!(monitors.wait(now, false), Some(ms(7)));
        // After a rest it is due at once, and the grid starts again there.
        let later = start + ms(5_005);
        assert_eq!(monitors.wait(later, false), Some(ms(0)));
        monitors.passed(&output, later);
        assert_eq!(monitors.wait(later, true), Some(ms(10)));
    }
}
