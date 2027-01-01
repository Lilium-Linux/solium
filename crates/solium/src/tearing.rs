//! Showing a game's frame the moment it is finished (#37).
//!
//! A page flip normally waits for the display's vertical blank. Asked for
//! with `DRM_MODE_PAGE_FLIP_ASYNC` it does not: the display changes buffers
//! where its beam happens to be, which tears, and a frame is seen up to a
//! whole refresh sooner. Done for a window that owns its monitor, that asked
//! (`crate::tearing_control`) and that `fullscreen.tearing` allows.
//!
//! # Beside the display pipeline, not through it
//!
//! Smithay 0.7's `DrmCompositor` always flips at the blank, and nothing in its
//! public interface says otherwise. What it does hand out is the device, the
//! plane and a way to make a framebuffer of a client's buffer, and that is
//! enough for the one frame that may tear: a single buffer exactly the size of
//! the mode, on the primary plane, with nothing else shown. So those frames
//! are committed here, and every other frame stays the pipeline's.
//!
//! The two must not lose track of each other, which is what [`Stage`] is for:
//!
//! 1. The pipeline draws one whole frame into a buffer of its own, with
//!    nothing on any other plane. What it believes is on the display is from
//!    then on a buffer that no client waits for.
//! 2. The game's buffer is flipped in at a blank. The kernel lets a tearing
//!    flip change the buffer and nothing else, and some drivers count its
//!    layout as something else, so the change of layout is made here; and a
//!    buffer the display cannot read is found out here, without a glitch.
//! 3. Each frame after that is flipped in at once.
//!
//! Anything that ends it -- a notification, the pointer, a refusal -- is one
//! frame drawn whole by the pipeline, which knows nothing of what was shown
//! meanwhile and so may trust none of its damage.
//!
//! A driver that refuses a flip is not asked again for that window: it goes on
//! at the blank, as if it had not asked. The stages are
//! `tests::a_game_enters_by_a_whole_frame_and_leaves_by_one`; what the kernel
//! makes of the commits needs a display, and no test reaches it.

use smithay::{
    backend::{
        drm::{
            DrmDeviceFd,
            exporter::{ExportBuffer, ExportFramebuffer as _, gbm::GbmFramebufferExporter},
            gbm::GbmFramebuffer,
        },
        renderer::{
            buffer_dimensions, buffer_y_inverted,
            element::{Element as _, RenderElement as _, UnderlyingStorage},
            gles::GlesRenderer,
            utils::{Buffer, with_renderer_surface_state},
        },
    },
    output::Output,
    reexports::{
        drm::{
            Device as _, DriverCapability,
            control::{AtomicCommitFlags, Device as _, atomic::AtomicModeReq, plane, property},
        },
        wayland_server::{Resource as _, Weak, protocol::wl_surface::WlSurface},
    },
    utils::{Point, Rectangle, Transform},
};

use crate::render::Element;

/// How far a monitor is into tearing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Every frame is the pipeline's.
    #[default]
    Pipeline,
    /// The pipeline's last frame was whole and its own, so the game's buffer
    /// may follow it.
    Entered,
    /// The game's buffer is on the display, put there from here.
    Shown,
}

/// What to do with the next frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// The pipeline's frame, as ever.
    Pipeline,
    /// The pipeline's frame, trusting none of its damage: what is on the
    /// display is not what it last put there.
    Back,
    /// The pipeline's frame, drawn whole with every plane but the primary off.
    Enter,
    /// The game's buffer, at the blank.
    Show,
    /// The game's buffer, at once.
    Tear,
}

impl Stage {
    /// The next frame's step, where `wanted` is whether it is a game's alone
    /// and may tear.
    /// `tests::a_game_enters_by_a_whole_frame_and_leaves_by_one`.
    pub(crate) const fn step(self, wanted: bool) -> Step {
        match (self, wanted) {
            (Self::Pipeline, true) => Step::Enter,
            (Self::Entered, true) => Step::Show,
            (Self::Shown, true) => Step::Tear,
            (Self::Shown, false) => Step::Back,
            (Self::Pipeline | Self::Entered, false) => Step::Pipeline,
        }
    }

    /// Where a monitor is once `step` was carried out.
    const fn after(step: Step) -> Self {
        match step {
            Step::Pipeline | Step::Back => Self::Pipeline,
            Step::Enter => Self::Entered,
            Step::Show | Step::Tear => Self::Shown,
        }
    }
}

/// A game's buffer on the display or on its way there: the client may not
/// write to it, and its framebuffer may not go, until another has taken its
/// place.
struct Held {
    buffer: Buffer,
    _framebuffer: GbmFramebuffer,
    torn: bool,
}

/// What became of a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flip {
    /// On its way; the kernel says when it has landed.
    Queued,
    /// It is the buffer already shown.
    Same,
    /// The driver would not, and is not to be asked again for this window.
    Refused,
}

/// One monitor's tearing.
#[derive(Default)]
pub(crate) struct Tearing {
    /// The property of the primary plane that names its buffer, where the
    /// driver takes tearing flips at all.
    buffer_property: Option<property::Handle>,
    stage: Stage,
    shown: Option<Held>,
    flying: Option<Held>,
    /// What was shown when the display went away from here. Kept until the
    /// next frame of ours is on it: the kernel takes a display down when the
    /// framebuffer it is reading goes.
    left: Vec<Held>,
    /// Whose buffer was last flipped in.
    game: Option<Weak<WlSurface>>,
    refused: Option<Weak<WlSurface>>,
}

impl Tearing {
    /// Ask the device what it offers the monitor whose primary plane is
    /// `plane`. `legacy` is a driver without atomic commits, which these are.
    pub(crate) fn new(device: &DrmDeviceFd, plane: plane::Handle, legacy: bool) -> Self {
        let able = !legacy
            && device
                .get_driver_capability(DriverCapability::AtomicASyncPageFlip)
                .is_ok_and(|able| able != 0);
        Self {
            buffer_property: able.then(|| fb_id(device, plane)).flatten(),
            ..Self::default()
        }
    }

    pub(crate) const fn able(&self) -> bool {
        self.buffer_property.is_some()
    }

    /// The next frame's step for `game`, the window this frame is alone, when
    /// it is one and may tear.
    pub(crate) fn step(&self, game: Option<&WlSurface>) -> Step {
        let refused = |game: &WlSurface| self.refused.as_ref().is_some_and(|held| *held == *game);
        self.stage
            .step(self.able() && game.is_some_and(|game| !refused(game)))
    }

    /// The pipeline drew and queued the frame `step` asked of it.
    pub(crate) fn drawn(&mut self, step: Step) {
        self.stage = Stage::after(step);
    }

    /// Whether the game has a buffer newer than the one on the display: what
    /// ends the rest a monitor was given for having nothing new
    /// ([`Flip::Same`]), so that its frame does not wait out the refresh.
    /// The question is [`newer`]'s.
    pub(crate) fn fresh(&self) -> bool {
        self.stage == Stage::Shown
            && self.shown.as_ref().is_some_and(|shown| {
                self.game
                    .as_ref()
                    .and_then(|game| game.upgrade().ok())
                    .is_some_and(|game| newer(&game, &shown.buffer))
            })
    }

    /// Flip `buffer` in as `step` says: [`Step::Show`] or [`Step::Tear`].
    pub(crate) fn flip(
        &mut self,
        (device, plane): (&DrmDeviceFd, plane::Handle),
        exporter: &GbmFramebufferExporter<DrmDeviceFd>,
        (game, buffer): (&WlSurface, Buffer),
        step: Step,
    ) -> Flip {
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| *shown.buffer == *buffer)
        {
            return Flip::Same;
        }
        let Some(property) = self.buffer_property else {
            return Flip::Refused;
        };
        let torn = step == Step::Tear;
        match commit(device, plane, property, exporter, &buffer, torn) {
            Ok(framebuffer) => {
                self.flying = Some(Held {
                    buffer,
                    _framebuffer: framebuffer,
                    torn,
                });
                self.game = Some(game.downgrade());
                self.stage = Stage::after(step);
                Flip::Queued
            }
            Err(why) => {
                tracing::debug!(
                    why,
                    torn,
                    "a flip was refused; this window waits for the blank"
                );
                self.refused = Some(game.downgrade());
                Flip::Refused
            }
        }
    }

    /// A flip landed on this monitor. Whether it was one from here, and then
    /// whether it tore; `None` for the pipeline's own.
    pub(crate) fn landed(&mut self) -> Option<bool> {
        let landed = self.flying.take();
        let torn = landed.as_ref().map(|held| held.torn);
        // Either way another buffer is on the display now, so the client may
        // have the last one back.
        self.shown = landed;
        self.left.clear();
        torn
    }

    /// The session is away, or the display was taken down or set up anew:
    /// nothing shown from here is on it any more.
    pub(crate) fn forget(&mut self) {
        self.stage = Stage::Pipeline;
        self.left.extend(self.shown.take());
        self.left.extend(self.flying.take());
    }
}

/// Whether `game` has committed another buffer than `shown`.
/// `state::tests::real_client::reflow_on_close::stacking::a_games_next_buffer_is_newer_than_the_one_shown`.
pub(crate) fn newer(game: &WlSurface, shown: &Buffer) -> bool {
    with_renderer_surface_state(game, |state| {
        state.buffer().is_some_and(|buffer| **buffer != **shown)
    })
    .unwrap_or(false)
}

/// The primary plane's `FB_ID`.
fn fb_id(device: &DrmDeviceFd, plane: plane::Handle) -> Option<property::Handle> {
    let held = device.get_properties(plane).ok()?;
    let (handles, _) = held.as_props_and_values();
    handles.iter().copied().find(|handle| {
        device
            .get_property(*handle)
            .is_ok_and(|info| info.name().to_bytes() == b"FB_ID")
    })
}

/// Put `buffer` on `plane`, at once when `torn`, and answer its framebuffer.
fn commit(
    device: &DrmDeviceFd,
    plane: plane::Handle,
    property: property::Handle,
    exporter: &GbmFramebufferExporter<DrmDeviceFd>,
    buffer: &Buffer,
    torn: bool,
) -> Result<GbmFramebuffer, String> {
    let framebuffer = exporter
        .add_framebuffer(device, ExportBuffer::Wayland(buffer), true)
        .map_err(|err| err.to_string())?
        .ok_or("the display cannot read this kind of buffer")?;
    let mut request = AtomicModeReq::new();
    request.add_property(
        plane,
        property,
        property::Value::Framebuffer(Some(*framebuffer.as_ref())),
    );
    let mut flags = AtomicCommitFlags::PAGE_FLIP_EVENT | AtomicCommitFlags::NONBLOCK;
    if torn {
        flags |= AtomicCommitFlags::PAGE_FLIP_ASYNC;
    }
    device
        .atomic_commit(flags, request)
        .map_err(|err| err.to_string())?;
    Ok(framebuffer)
}

/// The buffer `elements` come to on `output`, when they are one client's
/// buffer, shown whole, upright and pixel for pixel: the frame that needs no
/// display pipeline.
pub(crate) fn whole(
    elements: &[Element],
    renderer: &mut GlesRenderer,
    output: &Output,
) -> Option<Buffer> {
    let [only] = elements else {
        return None;
    };
    let UnderlyingStorage::Wayland(buffer) = only.underlying_storage(renderer)? else {
        return None;
    };
    let mode = output.current_mode()?.size;
    let scale = output.current_scale().fractional_scale();
    let size = buffer_dimensions(buffer)?;
    let fits = (size.w, size.h) == (mode.w, mode.h)
        && only.src() == Rectangle::from_size(size).to_f64()
        && only.geometry(scale.into()) == Rectangle::new(Point::default(), mode)
        && only.transform() == Transform::Normal
        && output.current_transform() == Transform::Normal
        && buffer_y_inverted(buffer) == Some(false);
    fits.then(|| buffer.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A game enters by one whole frame of the pipeline's and one flip at
    /// the blank, and leaves by a frame that trusts no damage**; and one that
    /// stops before its buffer was shown has nothing to come back from.
    #[test]
    fn a_game_enters_by_a_whole_frame_and_leaves_by_one() {
        let played = |wanted: &[bool]| {
            let mut stage = Stage::default();
            wanted
                .iter()
                .map(|wanted| {
                    let step = stage.step(*wanted);
                    stage = Stage::after(step);
                    step
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            played(&[false, true, true, true, true, false, false]),
            [
                Step::Pipeline,
                Step::Enter,
                Step::Show,
                Step::Tear,
                Step::Tear,
                Step::Back,
                Step::Pipeline
            ]
        );
        assert_eq!(
            played(&[true, false, true]),
            [Step::Enter, Step::Pipeline, Step::Enter]
        );
    }

    /// **A monitor whose driver cannot tear never leaves the pipeline**, and
    /// a flip that landed on it is the pipeline's.
    #[test]
    fn a_driver_that_cannot_tear_is_never_asked() {
        let mut tearing = Tearing::default();
        assert!(!tearing.able());
        assert_eq!(tearing.step(None), Step::Pipeline);
        assert_eq!(tearing.landed(), None);
    }
}
