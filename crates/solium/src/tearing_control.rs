//! `wp_tearing_control_v1`: a client saying it would rather tear than wait
//! (#37).
//!
//! Every frame reaches the display at a vertical blank, so one finished just
//! after a blank waits for the next. A game drawn for its latency would
//! sooner have it shown at once, part of the way down the screen, and this is
//! how it says so, surface by surface. Graphics libraries say it for their
//! applications: Vulkan's immediate present mode, and Xwayland for a game
//! that turned vsync off.
//!
//! It is a wish. This file only keeps it, double-buffered with the surface's
//! commits as the protocol says; `Solium::owner_on` reads it through
//! [`asked`], only for a window that owns its monitor and that the
//! configuration lets tear, and `crate::tearing` is what acts on it.
//!
//! Smithay 0.7 has no helper for it, so the two objects are dispatched here.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    reexports::{
        wayland_protocols::wp::tearing_control::v1::server::{
            wp_tearing_control_manager_v1::{self, WpTearingControlManagerV1},
            wp_tearing_control_v1::{self, PresentationHint, WpTearingControlV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource as _, WEnum,
            Weak, backend::GlobalId, protocol::wl_surface::WlSurface,
        },
    },
    wayland::compositor::{Cacheable, with_states},
};

use crate::state::Solium;

/// The hint a surface's commits carry.
#[derive(Clone, Copy, Debug, Default)]
struct Hint {
    tear: bool,
}

impl Cacheable for Hint {
    fn commit(&mut self, _display: &DisplayHandle) -> Self {
        *self
    }

    fn merge_into(self, into: &mut Self, _display: &DisplayHandle) {
        *into = self;
    }
}

/// On a surface for as long as it has a `wp_tearing_control_v1`: a second one
/// is the protocol's error.
#[derive(Debug, Default)]
struct Taken(AtomicBool);

/// Registers `wp_tearing_control_manager_v1`, for every client: it grants
/// nothing, and what is made of it is the configuration's.
pub(crate) fn global(display: &DisplayHandle) -> GlobalId {
    display.create_global::<Solium, WpTearingControlManagerV1, _>(1, ())
}

/// Whether the surface's last commit said it may be shown with tearing.
/// `state::tests::real_client::reflow_on_close::stacking::the_tearing_hint_counts_from_the_commit_and_goes_with_its_object`.
pub(crate) fn asked(surface: &WlSurface) -> bool {
    with_states(surface, |states| {
        states.cached_state.get::<Hint>().current().tear
    })
}

/// Say `tear` for the surface's next commit.
fn say(surface: &WlSurface, tear: bool) {
    with_states(surface, |states| {
        states.cached_state.get::<Hint>().pending().tear = tear;
    });
}

impl GlobalDispatch<WpTearingControlManagerV1, ()> for Solium {
    fn bind(
        _state: &mut Self,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<WpTearingControlManagerV1>,
        _data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpTearingControlManagerV1, ()> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        manager: &WpTearingControlManagerV1,
        request: wp_tearing_control_manager_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_tearing_control_manager_v1::Request::GetTearingControl { id, surface } = request {
            let taken = with_states(&surface, |states| {
                states.data_map.insert_if_missing_threadsafe(Taken::default);
                states
                    .data_map
                    .get::<Taken>()
                    .is_some_and(|taken| taken.0.swap(true, Ordering::AcqRel))
            });
            if taken {
                manager.post_error(
                    wp_tearing_control_manager_v1::Error::TearingControlExists,
                    "the surface already has a wp_tearing_control_v1",
                );
                return;
            }
            data_init.init(id, surface.downgrade());
        }
    }
}

impl Dispatch<WpTearingControlV1, Weak<WlSurface>> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _control: &WpTearingControlV1,
        request: wp_tearing_control_v1::Request,
        surface: &Weak<WlSurface>,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        // Inert once its surface has gone.
        let Ok(surface) = surface.upgrade() else {
            return;
        };
        match request {
            wp_tearing_control_v1::Request::SetPresentationHint { hint } => {
                say(
                    &surface,
                    matches!(hint, WEnum::Value(PresentationHint::Async)),
                );
            }
            wp_tearing_control_v1::Request::Destroy => {
                say(&surface, false);
                with_states(&surface, |states| {
                    if let Some(taken) = states.data_map.get::<Taken>() {
                        taken.0.store(false, Ordering::Release);
                    }
                });
            }
            _ => {}
        }
    }
}
