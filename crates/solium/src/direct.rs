//! Whether a monitor shows a window's own buffer, and if not, why (#244).
//!
//! The display can read a fullscreen window's buffer as it is, with no pass
//! that draws it into another first. Anything else in the frame ends that, and
//! nothing used to say so: at 260 Hz a pass is real time, and a game that lost
//! it looked like a game that was slow. So every frame a monitor is given is
//! judged here, and the judgement goes into the `PACING` line and the
//! `SOLIUM_TRACE` record of its pass, one word a monitor, and into the log
//! when it changes under a window that owns the monitor.

use std::{fmt, time::Duration};

use smithay::backend::{
    allocator::Buffer,
    drm::{
        Framebuffer,
        compositor::{PrimaryPlaneElement, RenderFrameResult},
    },
    renderer::element::{Element, Kind, RenderElementPresentationState, RenderingReason},
};
use smithay::utils::{Logical, Rectangle};

use crate::{owner::Owner, render::Stacked, state::Solium};

/// How one frame reached its monitor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The window's own buffer, at a vertical blank.
    Direct,
    /// The window's own buffer, at once (`crate::tearing`).
    Torn,
    /// Drawn, with no window owning the monitor: the desktop.
    Desktop,
    /// Drawn, though a window owns the monitor.
    Drawn(Why),
}

/// What kept a window that owns its monitor from being shown directly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// The configuration asked for it to be drawn: `fullscreen.scanout`.
    Configured,
    /// It is see-through, and what is behind it is drawn with it.
    SeeThrough,
    /// Something is over it: a client's layer surface by its namespace, or a
    /// script's by its name.
    Over(String),
    /// The pointer is over it and would not go on the cursor plane.
    Pointer,
    /// More than one thing to show: surfaces of its own, a menu open over it,
    /// or a pointer a script draws.
    Parts,
    /// The display cannot read the buffer: shared memory, or a format it has
    /// no plane for.
    Format,
    /// The monitor is in HDR and the buffer is not in its colours, so it was
    /// converted (`crate::tty`, `colour::draw::untouched`).
    Converted,
    /// The driver refused it.
    Refused,
    /// Drawn once so that the frames after it can tear, or to switch the
    /// monitor's variable refresh.
    Entering,
}

impl fmt::Display for Outcome {
    /// One word, and a name after a colon where there is one: what the
    /// `PACING` line and the trace say.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Direct => "direct",
            Self::Torn => "torn",
            Self::Desktop => "desktop",
            Self::Drawn(Why::Configured) => "configured",
            Self::Drawn(Why::SeeThrough) => "see-through",
            Self::Drawn(Why::Over(name)) => return write!(f, "over:{name}"),
            Self::Drawn(Why::Pointer) => "pointer",
            Self::Drawn(Why::Parts) => "parts",
            Self::Drawn(Why::Format) => "format",
            Self::Drawn(Why::Converted) => "hdr",
            Self::Drawn(Why::Refused) => "refused",
            Self::Drawn(Why::Entering) => "entering",
        })
    }
}

/// What the display pipeline did with a frame's elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Planes {
    /// An element itself is on the primary plane.
    pub(crate) direct: bool,
    /// How many elements there were to show, less a pointer on its own plane.
    pub(crate) elements: usize,
    /// A pointer was drawn into the frame.
    pub(crate) pointer: bool,
    /// The whole frame was converted for a monitor in HDR, and is one element.
    pub(crate) converted: bool,
    /// An element was wanted on a plane and its buffer is of the wrong kind.
    pub(crate) format: bool,
}

impl Planes {
    /// Read `result`, the frame of `elements`. Needs a display pipeline, so
    /// no test reaches it; what is made of it is [`judge`]'s.
    pub(crate) fn of<B: Buffer, F: Framebuffer, E: Element>(
        result: &RenderFrameResult<'_, B, F, E>,
        elements: &[E],
    ) -> Self {
        let on_plane = usize::from(result.cursor_element.is_some());
        Self {
            converted: false,
            direct: matches!(result.primary_element, PrimaryPlaneElement::Element(_)),
            elements: elements.len().saturating_sub(on_plane),
            pointer: on_plane == 0
                && elements
                    .iter()
                    .any(|element| element.kind() == Kind::Cursor),
            format: result.states.states.values().any(|state| {
                matches!(
                    state.presentation_state,
                    RenderElementPresentationState::Rendering {
                        reason: Some(RenderingReason::FormatUnsupported)
                    }
                )
            }),
        }
    }
}

/// Whether anything is listening: `SOLIUM_PACING`, `SOLIUM_TRACE` or a log
/// that shows debug lines. Nothing is judged otherwise.
pub(crate) fn wanted() -> bool {
    crate::pacing::enabled() || tracing::enabled!(tracing::Level::DEBUG)
}

/// How a frame that went through the display pipeline reached the monitor.
/// `over` names what is over the owner, asked only when something must be.
/// `state::tests::real_client::reflow_on_close::stacking::what_is_over_a_window_that_owns_its_monitor_is_named`.
pub(crate) fn judge(
    owner: Option<&Owner>,
    planes: Planes,
    over: impl FnOnce(&Owner) -> Option<String>,
) -> Outcome {
    if planes.direct {
        return Outcome::Direct;
    }
    let Some(owner) = owner else {
        return Outcome::Desktop;
    };
    Outcome::Drawn(if owner.see_through {
        Why::SeeThrough
    } else if !owner.scanout {
        Why::Configured
    } else if let Some(name) = over(owner) {
        Why::Over(name)
    } else if planes.converted {
        Why::Converted
    } else if planes.pointer {
        Why::Pointer
    } else if planes.elements > 1 {
        Why::Parts
    } else if planes.format {
        Why::Format
    } else {
        Why::Refused
    })
}

impl Solium {
    /// The name of the topmost thing drawn over `owner` on the monitor at
    /// `screen`, if anything is.
    /// `state::tests::real_client::reflow_on_close::stacking::what_is_over_a_window_that_owns_its_monitor_is_named`.
    pub(crate) fn over_owner(
        &self,
        owner: &Owner,
        screen: Rectangle<i32, Logical>,
        now: Duration,
    ) -> Option<String> {
        match crate::render::on_screen(self, screen, now).first()? {
            Stacked::Layer(surface, _) => Some(surface.namespace().to_owned()),
            Stacked::Surface(id, ..) => Some(self.surfaces.get(*id)?.name().to_owned()),
            Stacked::Panes(nodes) => nodes
                .first()
                .filter(|((pane, ..), _)| *pane != owner.pane)
                .map(|_| "window".to_owned()),
        }
    }
}

/// How often a monitor's judgement may be said in the log, at most: the log
/// is written through to the disk, and a pointer coming and going over a game
/// changes it every time.
const SAY_EVERY: Duration = Duration::from_secs(1);

/// What the log was last told of one monitor.
#[derive(Debug, Default)]
pub(crate) struct Told {
    outcome: Option<Outcome>,
    at: Option<Duration>,
}

impl Told {
    /// Whether to say `outcome`, `now`: it is not what was last said, a window
    /// owns the monitor or did, and nothing was said in the last second. One
    /// kept back is said on a later frame if it still holds.
    /// `tests::the_log_hears_of_a_change_once_a_second_at_most`.
    pub(crate) fn say(&mut self, outcome: &Outcome, now: Duration) -> bool {
        let told = self.outcome.as_ref().unwrap_or(&Outcome::Desktop);
        if told == outcome || self.at.is_some_and(|at| now.saturating_sub(at) < SAY_EVERY) {
            return false;
        }
        self.outcome = Some(outcome.clone());
        self.at = Some(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The log hears of a change once, and once a second at most**, and one
    /// kept back is said as soon as it may be.
    #[test]
    fn the_log_hears_of_a_change_once_a_second_at_most() {
        let ms = Duration::from_millis;
        let mut told = Told::default();
        let over = Outcome::Drawn(Why::Over("bar".to_owned()));
        assert!(!told.say(&Outcome::Desktop, ms(0)), "a desktop is no news");
        assert!(told.say(&Outcome::Direct, ms(1)));
        assert!(!told.say(&Outcome::Direct, ms(2000)), "said twice");
        assert!(told.say(&over, ms(2001)));
        assert!(!told.say(&Outcome::Direct, ms(2500)), "too soon");
        assert!(told.say(&Outcome::Direct, ms(3001)));
    }
}
