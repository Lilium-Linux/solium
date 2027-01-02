//! How long the session's loop sleeps when nothing is happening.
//!
//! Much of what the compositor does is looked at once a loop: an answer a
//! thread left, a child's output, a banner whose time is up. The loop woke
//! every 16 ms for that whether or not there was anything to look at, which is
//! sixty wakes a second of a desktop nobody is touching, and a processor that
//! never gets to its deeper sleep.
//!
//! So it ticks only while something is waited for that will not wake it
//! ([`Solium::waits_on_ticks`]), and for a moment after anything that did.
//! Otherwise it sleeps until the next thing with a time of its own, and a
//! second at most ([`LOOK`]). What a thread has to say rings ([`ring`]), so it
//! is heard at once and not at the next look.
//!
//! The nested backend keeps its own timing: it is paced by the window it is in.

use std::{
    sync::{OnceLock, mpsc},
    time::Duration,
};

use smithay::reexports::calloop::{LoopHandle, ping::Ping};

use crate::state::Solium;

/// Between two looks while something is waited for.
const TICK: Duration = Duration::from_millis(16);
/// How long the loop goes on ticking after something woke it: a few ticks, for
/// what that set off and only the next look sees.
const AFTER: Duration = Duration::from_millis(50);
/// Between two looks of a still desktop. What is left to those has its time in
/// whole seconds -- the idle timeouts, a store saved, a service tried again --
/// and may be that much late.
const LOOK: Duration = Duration::from_secs(1);

/// How long to sleep: `busy` is whether something is waited for, `woken` how
/// long ago something other than a look last woke the loop, and `next` how long
/// until the next thing with a time of its own.
/// `tests::a_still_desktop_looks_once_a_second_and_a_busy_one_every_tick`.
pub(crate) fn sleep(busy: bool, woken: Duration, next: Option<Duration>) -> Duration {
    let most = if busy || woken < AFTER { TICK } else { LOOK };
    next.map_or(most, |next| next.min(most))
}

/// What wakes the loop from another thread.
static BELL: OnceLock<Ping> = OnceLock::new();

/// Hang the bell in `handle`'s loop. Without it -- nested, and in a test -- a
/// ring is nothing, and what a thread said waits for the next look.
pub(crate) fn hang<D>(handle: &LoopHandle<'_, D>) -> anyhow::Result<()> {
    let (ping, source) = smithay::reexports::calloop::ping::make_ping()?;
    handle
        .insert_source(source, |(), _, _| {})
        .map_err(|err| anyhow::anyhow!("hanging the threads' bell: {}", err.error))?;
    let _ = BELL.set(ping);
    Ok(())
}

/// Wake the loop: a thread has left something for it.
pub(crate) fn ring() {
    if let Some(bell) = BELL.get() {
        bell.ping();
    }
}

/// A thread's end of a channel the loop looks at.
pub(crate) trait Ringing<T> {
    /// Send, and then [`ring`], so the loop finds it when it wakes.
    fn send_and_ring(&self, told: T) -> Result<(), mpsc::SendError<T>>;
}

impl<T> Ringing<T> for mpsc::Sender<T> {
    fn send_and_ring(&self, told: T) -> Result<(), mpsc::SendError<T>> {
        let sent = self.send(told);
        ring();
        sent
    }
}

impl<T> Ringing<T> for mpsc::SyncSender<T> {
    fn send_and_ring(&self, told: T) -> Result<(), mpsc::SendError<T>> {
        let sent = self.send(told);
        ring();
        sent
    }
}

impl Solium {
    /// Whether something is waited for that only looking finds: a key held
    /// that repeats, a child of `run{}` and what it writes, a lock going up,
    /// coming down or checking a password.
    /// `state::tests::a_held_button_keeps_the_loop_looking_and_a_timer_says_when_it_wakes`.
    pub(crate) fn waits_on_ticks(&self) -> bool {
        self.held_binding.is_some()
            || self.scene_repeat.is_some()
            || !self.buttons_down.is_empty()
            || self.seats.busy()
            || !self.runs.is_idle()
            || self.lock_scenes.in_motion()
            || self.lock_auth.waiting()
    }

    /// How long until the next thing that has a time of its own: a timer of
    /// the configuration's, a banner whose time is up, or the next frame
    /// callbacks of the windows on a screen that is off.
    pub(crate) fn next_due(&self) -> Option<Duration> {
        let now = self.clock.now();
        let dark = self.idle.settings().off_frame_interval;
        let dark = (self.power.any_off() && !dark.is_zero()).then_some(now + dark);
        [
            dark,
            self.timers.soonest(),
            self.services.notifications.model.next_expiry(),
            // The night light's next step (#69).
            self.gamma.next_due(),
        ]
        .into_iter()
        .flatten()
        .min()
        .map(|at| at.saturating_sub(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A still desktop is looked at once a second, and one that waits for
    /// something every tick**: for a moment after it was woken too, and never
    /// past the next thing that is due.
    #[test]
    fn a_still_desktop_looks_once_a_second_and_a_busy_one_every_tick() {
        let ms = Duration::from_millis;
        let long = ms(10_000);
        for (busy, woken, next, wanted) in [
            (false, long, None, ms(1000)),
            (true, long, None, ms(16)),
            (false, ms(10), None, ms(16)),
            (false, long, Some(ms(300)), ms(300)),
            (false, long, Some(ms(5000)), ms(1000)),
            (true, long, Some(ms(300)), ms(16)),
            (true, long, Some(ms(3)), ms(3)),
        ] {
            assert_eq!(
                sleep(busy, woken, next),
                wanted,
                "busy {busy}, woken {woken:?} ago, next in {next:?}"
            );
        }
    }
}
