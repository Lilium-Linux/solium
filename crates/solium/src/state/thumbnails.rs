//! Which pictures the scenes' `Thumbnail`s show this frame, and whether they
//! may (`crate::thumbnail`).

use smithay::output::Output;
use smithay::utils::{IsAlive as _, Logical, Rectangle, Size};

use super::Solium;
use crate::pane::PaneId;
use crate::qml::region::Shown;
use crate::scripted::SurfaceId;
use crate::thumbnail::{Shower, Subject};

impl Solium {
    /// How large what `subject` names is, in logical pixels; `None` for one
    /// there is no picture of ([`Self::pictured_at`]).
    pub(crate) fn pictured(&self, subject: &Subject) -> Option<Size<i32, Logical>> {
        self.pictured_at(subject).map(|place| place.size)
    }

    /// Where what `subject` names is, in global logical pixels; `None` for one
    /// there is no picture of: a window, a monitor or a workspace that is not
    /// there, a window with nothing to draw, a window kept private, and
    /// anything at all while the session is locked. One whose application is
    /// still on its way is pictured as it is drawn, with its loading scene, and
    /// one that has closed by the last it drew, for as long as it is leaving.
    /// `tests::real_client::thumbnails::a_private_window_is_in_no_thumbnail`,
    /// `tests::real_client::reflow_on_close::an_orderly_exit_leaves_the_picture_the_renderer_imported`,
    /// `tests::real_client::thumbnails::nothing_is_pictured_behind_the_lock`.
    fn pictured_at(&self, subject: &Subject) -> Option<Rectangle<i32, Logical>> {
        if self.lock.is_some() {
            return None;
        }
        match subject {
            Subject::Window(id) => {
                let pane = self.panes.by_script_id(*id)?;
                let private = self.private.contains(id);
                if let Some(left) = pane.left() {
                    let drawn = matches!(left.remains, crate::pane::Remains::Picture(_));
                    return (drawn && !private).then_some(left.outer);
                }
                let loading = pane.has_scene() && !private;
                (loading || self.may_picture(pane.id())).then(|| self.pane_outer(pane))
            }
            Subject::Monitor(name) => self
                .space
                .outputs()
                .find(|output| output.name() == *name)
                .and_then(|output| self.space.output_geometry(output)),
            Subject::Workspace(id) => self.workspace_spans(id),
        }
    }

    /// Whether a pane may be in a picture: a window that is there, has drawn
    /// something, and is not kept private.
    pub(crate) fn may_picture(&self, pane: PaneId) -> bool {
        !self.private.contains(&pane.get())
            && self
                .panes
                .get(pane)
                .and_then(crate::pane::Pane::client)
                .is_some_and(|window| {
                    let drawn = window.bbox().size;
                    window.alive() && drawn.w > 0 && drawn.h > 0
                })
    }

    /// The monitors of the group a workspace is in.
    pub(crate) fn workspace_outputs(&self, id: &str) -> Vec<Output> {
        let Some(group) = self.workspaces.as_ref().and_then(|declared| {
            declared
                .groups
                .iter()
                .find(|group| group.workspaces.iter().any(|each| each.id == id))
        }) else {
            return Vec::new();
        };
        self.space
            .outputs()
            .filter(|output| group.monitors.contains(&output.name()))
            .cloned()
            .collect()
    }

    /// What a workspace covers: its group's monitors, all of them.
    pub(crate) fn workspace_spans(&self, id: &str) -> Option<Rectangle<i32, Logical>> {
        self.workspace_outputs(id)
            .iter()
            .filter_map(|output| self.space.output_geometry(output))
            .reduce(Rectangle::merge)
    }

    /// The panes on a workspace, topmost first, each where its layout has it,
    /// whichever workspace is in view: those that may be pictured and are not
    /// minimised.
    /// `tests::real_client::thumbnails::a_workspace_is_pictured_with_its_own_windows`.
    pub(crate) fn workspace_panes(&self, id: &str) -> Vec<PaneId> {
        let Some(declared) = self.workspaces.as_ref() else {
            return Vec::new();
        };
        let now = self.clock.now();
        self.panes
            .iter()
            .rev()
            .filter(|pane| {
                declared
                    .windows
                    .get(&pane.id().get())
                    .is_some_and(|on| on.iter().any(|each| each == id))
                    && self.may_picture(pane.id())
                    && !self.minimized_away(pane, now)
            })
            .map(crate::pane::Pane::id)
            .collect()
    }

    /// Whether a surface's instance on `output` shows a monitor or a
    /// workspace: such a scene is left out of a picture of either, which
    /// would otherwise hold itself and never be still.
    /// `tests::real_client::thumbnails::a_scene_that_pictures_a_monitor_is_in_no_monitors_picture`.
    pub(crate) fn pictures_a_monitor(&self, id: SurfaceId, output: &Output) -> bool {
        self.regions.of(id, &output.name()).iter().any(|held| {
            matches!(
                held.region.picture,
                Some(Subject::Monitor(_) | Subject::Workspace(_))
            )
        })
    }

    /// Whether any item of any scene is a `Thumbnail`.
    pub(crate) fn wants_pictures(&self) -> bool {
        self.regions
            .all()
            .any(|(_, held)| held.region.picture.is_some())
    }

    /// Every item that shows a picture this pass, and of what. Nothing, and
    /// nothing looked at, while no scene has a region.
    /// `tests::real_client::thumbnails::only_an_item_that_is_drawn_wants_its_picture`.
    pub(crate) fn thumbnails_shown(&self) -> Vec<(Shower, Subject)> {
        if self.regions.is_empty() || self.lock.is_some() {
            return Vec::new();
        }
        let mut shown = Vec::new();
        for output in self.space.outputs() {
            let monitor = output.name();
            for surface in self.surfaces.iter() {
                let id = surface.id();
                for held in self.regions.of(id, &monitor) {
                    let Some(subject) = &held.region.picture else {
                        continue;
                    };
                    // One lent to its scene may be drawn by another item of it,
                    // and hidden itself.
                    if (held.region.texture || self.region_at(id, output, held.region.id).is_some())
                        && self.pictured(subject).is_some()
                    {
                        shown.push(((id, monitor.clone(), held.region.id), subject.clone()));
                    }
                }
            }
        }
        shown
    }

    /// Tell each `Thumbnail` whether it has a picture, and how large what it
    /// pictures is, before its scene is drawn: so it keeps a hole for the
    /// picture in the frame the picture is first there, and none in the frame
    /// it is not. `can`: whether a picture can be drawn at all. Then where the
    /// items are is read again, as one may be laid out by that size.
    /// `tests::real_client::thumbnails::a_thumbnail_hears_how_large_its_window_is`.
    pub(crate) fn tell_thumbnails(&mut self, can: bool) {
        if self.regions.is_empty() {
            return;
        }
        let mut told = Vec::new();
        for ((id, monitor), held) in self.regions.all() {
            let Some(subject) = &held.region.picture else {
                continue;
            };
            let scene = self
                .space
                .outputs()
                .find(|output| output.name() == *monitor)
                .and_then(|output| crate::render::surface_drawn_at(self, *id, output))
                .map(|(area, _)| area.loc)
                .unwrap_or_default();
            let of = can
                .then(|| self.pictured_at(subject))
                .flatten()
                .map(|place| Rectangle::new(place.loc - scene, place.size));
            if of != held.pictured {
                told.push((*id, monitor.clone(), held.region.id, of));
            }
        }
        if told.is_empty() {
            return;
        }
        for (id, monitor, item, of) in told {
            let region = self.regions.get(id, &monitor, item);
            let closed = region.is_some_and(|region| self.closed(region));
            self.regions.set_pictured(id, &monitor, item, of);
            let of = match of {
                Some(place) => Shown::At(place),
                None if closed => Shown::Closed,
                None => Shown::Nothing,
            };
            if let Some(surface) = self.surfaces.get_mut(id) {
                surface.set_region_shown(&monitor, item, of);
            }
        }
        self.read_regions();
    }

    /// Whether what an item pictures is a window that is there no more, or is
    /// only the remains of one, leaving.
    /// `tests::real_client::thumbnails::an_item_hears_that_its_window_has_closed`.
    pub(crate) fn closed(&self, region: &crate::qml::region::Region) -> bool {
        matches!(
            region.picture,
            Some(Subject::Window(window)) if self
                .panes
                .by_script_id(window)
                .is_none_or(|pane| pane.ghost() || pane.client().is_some_and(|client| !client.alive()))
        )
    }

    /// Settle which windows an item is drawn instead of this pass: those of
    /// every `Thumbnail { instead: true }` that has its picture and is not
    /// hidden. Once its scene is laid out for the frame and before anything of
    /// the frame is, so the window goes in the frame the item comes and is
    /// back in the frame it goes, with no moment of both or of neither.
    ///
    /// A window that is back is where it is: what was still moving it home
    /// was played where nobody saw it.
    /// `tests::real_client::thumbnails::a_window_an_item_is_there_instead_of_is_drawn_nowhere_else`,
    /// `tests::real_client::thumbnails::a_window_is_back_in_its_place_in_the_frame_its_item_goes`,
    /// `tests::real_client::thumbnails::a_window_that_closed_behind_its_item_leaves_nothing`.
    pub(crate) fn stand_items_in(&mut self) {
        let mut instead: Vec<u64> = Vec::new();
        if self.lock.is_none() {
            for (_, held) in self.regions.all() {
                if let Some(Subject::Window(id)) = held.region.picture
                    && held.region.instead
                    && if held.region.texture {
                        // And what is left of one that has closed is the
                        // scene's to finish with, so nothing of it leaves here.
                        if held.pictured.is_some() {
                            self.lent.has(&Subject::Window(id))
                        } else {
                            held.region.lent && self.closed(&held.region)
                        }
                    } else {
                        held.pictured.is_some() && held.region.opacity > 0.0
                    }
                    && !instead.contains(&id)
                {
                    instead.push(id);
                }
            }
        }
        // One that closed while an item was there instead of it has left with
        // that item: what remains of it is not drawn in its own place after.
        for id in &self.regions.instead {
            if !instead.contains(id)
                && self
                    .panes
                    .by_script_id(*id)
                    .is_some_and(crate::pane::Pane::ghost)
            {
                instead.push(*id);
            }
        }
        // Nothing else moves it meanwhile: what a configuration plays as it is
        // put away or shown again would be drawn for nobody.
        for id in &instead {
            if let Some(pane) = self.panes.by_script_id(*id)
                && (pane.minimized() || !crate::present::presented(pane))
            {
                crate::present::release(pane);
            }
        }
        if instead == self.regions.instead {
            return;
        }
        let was = std::mem::replace(&mut self.regions.instead, instead);
        for id in was {
            if let Some(pane) = self.panes.by_script_id(id)
                && !self.stood_in_for(pane.id())
                && !crate::present::presented(pane)
            {
                crate::present::release(pane);
            }
        }
        self.redraw = true;
    }

    /// Whether an item of a scene is drawn instead of `pane`.
    pub(crate) fn stood_in_for(&self, pane: PaneId) -> bool {
        self.regions.instead.contains(&pane.get())
    }
}
