//! The frame clock (`frame-clock`): a window manager that works out every
//! frame of something itself is told, as each is drawn, when the one after it
//! will be on screen, and has until that one is drawn to say where things
//! are in it.
//!
//! An answer that is there when the frame is begun is in it, whole, and one
//! that is not waits for the next: a command list is applied between frames
//! and never across one. Nobody waits for it, so a window manager that is
//! slow loses frames of its own and none of anybody else's; the frames it
//! missed are not queued for it, the last one told stands for them.
//!
//! A frame is drawn for as long as a monitor's clock is asked for, whether or
//! not anything moved, since the asking is what says something will. Nothing
//! is, and nothing is told, once it is not.

use std::time::Duration;

use smithay::output::Output;

use crate::state::Solium;

/// The monitors whose frames the window manager is told of.
#[derive(Debug, Default)]
pub(crate) struct Clocks {
    asked: Vec<Clock>,
}

#[derive(Debug)]
struct Clock {
    monitor: String,
    /// The last frame told.
    number: u64,
    /// When the next is due to be told, where nothing else says.
    due: Duration,
}

impl Clocks {
    pub(crate) const fn idle(&self) -> bool {
        self.asked.is_empty()
    }
}

impl Solium {
    /// Tell of a monitor's frames from now on, or no longer. None is the one
    /// the pointer is on, and every one to be told of no longer.
    pub(crate) fn set_frame_clock(&mut self, monitor: Option<String>, on: bool) {
        if !on {
            self.frame_clocks
                .asked
                .retain(|clock| monitor.as_ref().is_some_and(|name| *name != clock.monitor));
            return;
        }
        let Some(monitor) = monitor.or_else(|| self.active_output().map(|output| output.name()))
        else {
            return;
        };
        if !self
            .frame_clocks
            .asked
            .iter()
            .any(|clock| clock.monitor == monitor)
        {
            self.frame_clocks.asked.push(Clock {
                monitor,
                number: 0,
                due: Duration::ZERO,
            });
            self.redraw = true;
        }
    }

    /// A frame of `output` has been drawn, and the one after it will be on
    /// screen `after` from now: told to a window manager that asked, at
    /// once, so that it has the whole of the time until that one is drawn.
    /// `tests::real_client::reflow_on_close::bodies::a_frame_clock_tells_each_frame_and_stops`.
    pub(crate) fn frame_drawn(&mut self, output: &Output, after: Duration, interval: Duration) {
        if self.frame_clocks.idle() {
            return;
        }
        let name = output.name();
        let Some(clock) = self
            .frame_clocks
            .asked
            .iter_mut()
            .find(|clock| clock.monitor == name)
        else {
            return;
        };
        clock.number += 1;
        let told = solium_wm_protocol::FrameTold {
            monitor: name,
            number: clock.number,
            at: (self.clock.now() + after).as_secs_f64() * 1e3,
            interval_ms: interval.as_secs_f64() * 1e3,
        };
        // The next one is drawn whether or not anything asks for it.
        self.redraw = true;
        let snapshot = self.snapshot();
        let Some(scripts) = self.scripts.as_mut() else {
            return;
        };
        let outcome = scripts.frame_coming(told, snapshot);
        scripts.flush();
        self.apply(outcome);
    }

    /// The same of a monitor nothing paces, as a nested one: it is drawn many
    /// times in a refresh, and told of once in each, a refresh apart.
    /// `tests::real_client::reflow_on_close::bodies::a_frame_clock_nested_keeps_to_the_refresh`.
    pub(crate) fn frame_passed(&mut self, output: &Output, interval: Duration) {
        let now = self.clock.now();
        let name = output.name();
        let Some(clock) = self
            .frame_clocks
            .asked
            .iter_mut()
            .find(|clock| clock.monitor == name)
        else {
            return;
        };
        if now < clock.due {
            // Drawn on, to be there when it is.
            self.redraw = true;
            return;
        }
        // Later than a refresh, it begins again from here.
        let told = if now.saturating_sub(clock.due) < interval {
            clock.due
        } else {
            now
        };
        clock.due = told + interval;
        self.frame_drawn(output, (told + interval * 2).saturating_sub(now), interval);
    }

    /// Before a frame is begun: what the window manager has sent for it by
    /// now is in it, though the loop has not come round to it yet.
    pub(crate) fn hear_for_frame(&mut self) {
        if !self.frame_clocks.idle() {
            crate::wm::heard(self);
        }
    }
}
