//! Windows lent to scenes: what a `Thumbnail { texture: true }` pictures, in a
//! buffer its scene's own renderer reads, so a shader, a mesh or a 3D scene of
//! a configuration has the window to draw on anything.
//!
//! The scene renderer has a context of its own, which sees none of the
//! compositor's textures. So the picture is copied into a buffer both see, in
//! the pass it is drawn in and only then, and the scene is told. There are two
//! for each, in turn: one is read while the other is drawn into. The scene
//! draws it in the pass after, which waits on the GPU for the copy.

use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::utils::CommitCounter;
use smithay::backend::renderer::{Bind as _, Color32F, Frame as _, Renderer as _, Texture as _};
use smithay::utils::{Buffer, Physical, Rectangle, Size, Transform};

use crate::qml::Target;
use crate::state::Solium;
use crate::thumbnail::{Shower, Subject};

/// One picture, lent.
#[derive(Default)]
struct Loan {
    buffers: Vec<Target>,
    /// What was last copied, and how many times it has been.
    of: Option<CommitCounter>,
    times: u64,
    /// Signalled when the last copy is there; none where it already is.
    fence: Option<std::os::fd::OwnedFd>,
    /// Who has been told of it, and of which copy.
    told: Vec<(Shower, u64)>,
}

/// Every picture that is lent.
#[derive(Default)]
pub(crate) struct Lent {
    each: Vec<(Subject, Loan)>,
}

impl std::fmt::Debug for Lent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(
                self.each
                    .iter()
                    .map(|(subject, loan)| (subject, loan.times)),
            )
            .finish()
    }
}

impl Lent {
    /// Whether there is a copy of it: a window is not taken from the desktop
    /// for an item that has nothing to draw yet.
    pub(crate) fn has(&self, subject: &Subject) -> bool {
        self.each
            .iter()
            .any(|(each, loan)| each == subject && loan.times > 0)
    }
}

#[cfg(test)]
impl Lent {
    /// As if `subject` had been copied.
    pub(crate) fn stand_in(&mut self, subject: Subject) {
        let loan = Loan {
            times: 1,
            ..Loan::default()
        };
        self.each.push((subject, loan));
    }
}

impl Solium {
    /// Copy what scenes draw themselves and that has changed, and tell them.
    pub(crate) fn lend(&mut self, renderer: &mut GlesRenderer, showing: &[(Shower, Subject)]) {
        let to: Vec<&(Shower, Subject)> = showing
            .iter()
            .filter(|((id, monitor, item), _)| {
                self.regions
                    .get(*id, monitor, *item)
                    .is_some_and(|region| region.texture)
            })
            .collect();
        self.lent
            .each
            .retain(|(subject, _)| to.iter().any(|(_, each)| each == subject));
        for (shower, subject) in to {
            let Some(capture) = self.thumbnails.picture(subject) else {
                continue;
            };
            let (Some(target), Some(size)) = (capture.target(), capture.drawn_size()) else {
                continue;
            };
            let commit = capture.commit();
            let at = self.lent.each.iter().position(|(each, _)| each == subject);
            let at = at.unwrap_or_else(|| {
                self.lent.each.push((subject.clone(), Loan::default()));
                self.lent.each.len() - 1
            });
            let Some((_, loan)) = self.lent.each.get_mut(at) else {
                continue;
            };
            if loan.of != Some(commit) {
                // The older of the two, or a new one where it does not fit.
                let same = |each: &Target| (each.width, each.height) == (size.w, size.h);
                loan.buffers.retain(same);
                let next = if loan.buffers.len() < 2 {
                    crate::qml::shared_buffer(size.w, size.h)
                } else {
                    Some(loan.buffers.remove(0))
                };
                let Some(mut next) = next else {
                    continue;
                };
                match copy(renderer, target.texture(), &mut next, size) {
                    Ok(made) => loan.fence = made,
                    Err(err) => {
                        tracing::warn!(%err, "a window could not be copied for a scene");
                        continue;
                    }
                }
                loan.buffers.push(next);
                loan.of = Some(commit);
                loan.times += 1;
            }
            let Some(buffer) = loan.buffers.last() else {
                continue;
            };
            // One that let go of it is told again, though nothing changed.
            let (id, monitor, item) = shower;
            let holds = self
                .regions
                .get(*id, monitor, *item)
                .is_some_and(|region| region.lent);
            let knows = loan.told.iter().position(|(each, _)| each == shower);
            if holds
                && knows.is_some_and(|at| loan.told.get(at).is_some_and(|(_, n)| *n == loan.times))
            {
                continue;
            }
            if let Some(at) = knows {
                loan.told.remove(at);
            }
            loan.told.push((shower.clone(), loan.times));
            if let Some(surface) = self.surfaces.get_mut(*id) {
                let fence = loan.fence.as_ref().and_then(|fence| fence.try_clone().ok());
                surface.set_region_texture(monitor, *item, buffer, fence);
            }
            self.redraw = true;
        }
    }
}

/// `from`, whose picture is its first `size` pixels, into `into`. What is
/// returned is signalled when it is there; `None`, and it is.
fn copy(
    renderer: &mut GlesRenderer,
    from: &smithay::backend::renderer::gles::GlesTexture,
    into: &mut Target,
    size: Size<i32, Physical>,
) -> anyhow::Result<Option<std::os::fd::OwnedFd>> {
    let all = Rectangle::from_size(size);
    let part: Rectangle<f64, Buffer> = Rectangle::from_size(
        (
            f64::from(size.w.min(from.width().try_into().unwrap_or(i32::MAX))),
            f64::from(size.h.min(from.height().try_into().unwrap_or(i32::MAX))),
        )
            .into(),
    );
    let sync = {
        let mut bound = renderer.bind(&mut into.dmabuf)?;
        let mut frame = renderer.render(&mut bound, size, Transform::Normal)?;
        frame.clear(Color32F::TRANSPARENT, &[all])?;
        frame.render_texture_from_to(
            from,
            part,
            all,
            &[all],
            &[],
            Transform::Normal,
            1.0,
            None,
            &[],
        )?;
        frame.finish()?
    };
    crate::warp::release_framebuffer(renderer);
    let fence = sync.export();
    if fence.is_none() {
        sync.wait().ok();
    }
    Ok(fence)
}
