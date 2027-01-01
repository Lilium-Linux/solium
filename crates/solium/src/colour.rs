//! What a client says its pixels mean (#250): `wp_color_management_v1`.
//!
//! A surface with nothing said of it is sRGB, as all of them were. A client
//! that has more than that to show, a game or a film in HDR, describes its
//! surface, and the surface is converted into the desktop's own space where
//! it is drawn ([`draw`], `hdr::curves`): on an HDR monitor its light stands
//! where it asked, and on any other it ends at white.
//!
//! **Offered from the first monitor lit in HDR, and then for good** (the
//! protocol asks that the global never goes). Before that there is nothing
//! to gain: a client told of an SDR screen makes an SDR picture, which is
//! what it does when it is told nothing.
//! `state::tests::real_client::colour::nothing_is_offered_before_a_monitor_is_in_hdr`.
//!
//! What is offered is what the conversion does, and no more: descriptions by
//! parameters, never by ICC profile; sRGB's, Display P3's and BT.2020's
//! primaries by name; gamma 2.2 and other powers, sRGB's two pieces, linear
//! and PQ; the perceptual intent. Content's own mastering light is taken and
//! nothing is mapped by it yet: what the panel cannot reach is cut off.

pub(crate) mod description;
pub(crate) mod draw;
mod protocol;

use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use smithay::{
    backend::renderer::{element::Id, gles::GlesRenderer},
    output::{Output, WeakOutput},
    reexports::{
        wayland_protocols::wp::color_management::v1::server::{
            wp_color_management_output_v1::WpColorManagementOutputV1,
            wp_color_management_surface_feedback_v1::WpColorManagementSurfaceFeedbackV1,
            wp_image_description_info_v1::WpImageDescriptionInfoV1,
        },
        wayland_server::{DisplayHandle, Resource as _, Weak, protocol::wl_surface::WlSurface},
    },
    wayland::compositor::with_states,
};

use crate::{hdr::Panel, state::Solium};
use description::Description;

/// Everything kept for the protocol.
#[derive(Debug)]
pub(crate) struct Colour {
    offered: Arc<AtomicBool>,
    /// The monitors in HDR, by name.
    panels: HashMap<String, Panel>,
    /// What the compositor itself described, and the number each was given:
    /// a client may tell two descriptions apart by theirs.
    known: Vec<(Description, u64)>,
    last_identity: u64,
    outputs: Vec<(Weak<WpColorManagementOutputV1>, WeakOutput, Description)>,
    feedbacks: Vec<(
        Weak<WpColorManagementSurfaceFeedbackV1>,
        Weak<WlSurface>,
        Description,
    )>,
    /// Descriptions to be read back, answered by [`settle`] and never in the
    /// request that asked: `done` destroys the object that request makes,
    /// and wayland-backend writes to it once the request returns.
    /// `state::tests::real_client::colour::an_hdr_monitor_is_described_by_its_panel_and_white`
    /// crashed on it.
    asked: Vec<(WpImageDescriptionInfoV1, Description)>,
    /// The surfaces a client may describe.
    surfaces: Vec<Surface>,
    programs: Option<draw::Programs>,
    /// They did not compile, and it was said.
    programs_failed: bool,
}

/// A surface with a colour management object, as it was last drawn.
#[derive(Debug)]
struct Surface {
    surface: Weak<WlSurface>,
    /// The surface's id among the elements.
    drawn_as: Id,
    described: Option<Description>,
    /// What its element is called while it is described: a new one whenever
    /// the description changes, so the damage trackers draw it again whether
    /// or not its buffer changed.
    id: Id,
}

impl Colour {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        let offered = Arc::new(AtomicBool::new(false));
        protocol::advertise(display, Arc::clone(&offered));
        Self {
            offered,
            panels: HashMap::new(),
            known: Vec::new(),
            last_identity: 0,
            outputs: Vec::new(),
            feedbacks: Vec::new(),
            asked: Vec::new(),
            surfaces: Vec::new(),
            programs: None,
            programs_failed: false,
        }
    }

    /// A monitor is lit in HDR, as `panel`, or with `None` no longer.
    pub(crate) fn lit(&mut self, monitor: &str, panel: Option<Panel>) {
        match panel {
            Some(panel) => {
                self.panels.insert(monitor.to_owned(), panel);
                self.offered.store(true, Ordering::Relaxed);
            }
            None => {
                self.panels.remove(monitor);
            }
        }
    }

    /// A number no description has had.
    fn fresh(&mut self) -> u64 {
        self.last_identity += 1;
        self.last_identity
    }

    /// The number of a description of the compositor's own.
    fn identity(&mut self, description: Description) -> u64 {
        if let Some((_, identity)) = self.known.iter().find(|(each, _)| *each == description) {
            return *identity;
        }
        let identity = self.fresh();
        self.known.push((description, identity));
        identity
    }

    /// Whether any client has a surface to describe. Asked before anything
    /// else on every path that draws.
    fn in_use(&self) -> bool {
        !self.surfaces.is_empty()
    }
}

/// What `surface` was described as at its last commit, when that is anything
/// but what it would be taken for.
pub(crate) fn described(surface: &WlSurface) -> Option<Description> {
    with_states(surface, |states| {
        states.cached_state.get::<protocol::Described>().current().0
    })
    .filter(|description| !description.is_plain())
}

/// Read what every surface is described as, and compile what draws them:
/// once a pass, between frames (`render::prepare`), and nothing at all while
/// no client has asked for a colour management surface.
pub(crate) fn prepare(state: &mut Solium, renderer: &mut GlesRenderer) {
    if !state.colour.in_use() {
        return;
    }
    let colour = &mut state.colour;
    colour.surfaces.retain_mut(|each| {
        let Ok(surface) = each.surface.upgrade() else {
            return false;
        };
        let now = described(&surface);
        if now != each.described {
            each.described = now;
            each.id = Id::new();
        }
        true
    });
    let wanted = colour.surfaces.iter().any(|each| each.described.is_some());
    if wanted && colour.programs.is_none() && !colour.programs_failed {
        match draw::Programs::compile(renderer) {
            Ok(programs) => colour.programs = Some(programs),
            Err(why) => {
                colour.programs_failed = true;
                tracing::warn!(
                    why,
                    "the shaders for described surfaces did not compile; they are drawn as sRGB"
                );
            }
        }
    }
}

impl Solium {
    /// What `output` shows: PQ and BT.2020 up to its panel's peak on a
    /// monitor in HDR, and sRGB on any other.
    /// `state::tests::real_client::colour::an_hdr_monitor_is_described_by_its_panel_and_white`.
    fn shown_by(&self, output: &Output) -> Description {
        let name = output.name();
        self.colour
            .panels
            .get(&name)
            .map_or(Description::SDR, |panel| {
                Description::of_panel(panel, self.arrangement.colour(&name).sdr_white)
            })
    }

    /// What `surface` is best drawn as: what its monitor shows, and for one
    /// on no monitor yet the first in HDR, or a game that asks before its
    /// window opens would be told of an SDR one and never ask again.
    fn preferred(&self, surface: &WlSurface) -> Description {
        let on = self
            .window_for(surface)
            .and_then(|window| self.space.outputs_for_element(&window).first().cloned());
        match on {
            Some(output) => self.shown_by(&output),
            None => self
                .space
                .outputs()
                .find(|output| self.colour.panels.contains_key(&output.name()))
                .map_or(Description::SDR, |output| self.shown_by(output)),
        }
    }
}

/// Answer what clients asked and tell them what changed: a monitor lit in HDR or out of it, another
/// `sdr_white`, a window on another monitor. Once a pass of the loop, and
/// nothing at all with no client listening.
/// `state::tests::real_client::colour::a_client_is_told_when_its_monitor_changes`.
pub(crate) fn settle(state: &mut Solium) {
    for (to, description) in std::mem::take(&mut state.colour.asked) {
        protocol::inform(&to, &description);
    }
    if state.colour.outputs.is_empty() && state.colour.feedbacks.is_empty() {
        return;
    }
    let mut outputs = std::mem::take(&mut state.colour.outputs);
    let mut changed: Vec<Output> = Vec::new();
    outputs.retain_mut(|(object, output, told)| {
        let (Ok(object), Some(output)) = (object.upgrade(), output.upgrade()) else {
            return false;
        };
        let now = state.shown_by(&output);
        if now != *told {
            *told = now;
            object.image_description_changed();
            if !changed.contains(&output) {
                changed.push(output);
            }
        }
        true
    });
    state.colour.outputs = outputs;
    for output in changed {
        // `wl_output.done`, which ends the change.
        output.change_current_state(None, None, None, None);
    }

    let mut feedbacks = std::mem::take(&mut state.colour.feedbacks);
    feedbacks.retain_mut(|(object, surface, told)| {
        let (Ok(object), Ok(surface)) = (object.upgrade(), surface.upgrade()) else {
            return false;
        };
        let now = state.preferred(&surface);
        if now != *told {
            *told = now;
            let identity = state.colour.identity(now);
            let (high, low) = protocol::halves(identity);
            if object.version() >= 2 {
                object.preferred_changed2(high, low);
            } else {
                object.preferred_changed(low);
            }
        }
        true
    });
    state.colour.feedbacks = feedbacks;
}
