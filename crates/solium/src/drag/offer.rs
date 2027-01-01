//! What a drag's target answers, heard as it says it.
//!
//! smithay 0.7 settles a drop itself and keeps the answers to itself: which
//! type a target took, and the action the two sides agreed on, are in a
//! private struct behind the `wl_data_offer` it made, and
//! `DataDeviceHandler::action_choice` is told the action but not whose. So
//! the offers made to the surface a drag enters are given an object data of
//! Solium's, [`Watch`], which passes every request on to smithay's own and
//! notes what it said. smithay reads that data only through the object, so
//! nothing of its own is missed
//! (`state::tests::real_client::dnd::a_drag_says_what_is_under_it_and_what_that_answered`
//! drives a drop through one).
//!
//! **Only the answer is read.** `receive`, which carries the pipe the data
//! goes down, is passed on unopened.

use std::os::fd::OwnedFd;
use std::sync::Arc;

use smithay::reexports::wayland_server::{
    DisplayHandle, Resource as _,
    backend::{
        ClientId, Handle, ObjectData, ObjectId,
        protocol::{Argument, Message},
    },
    protocol::{wl_data_offer::WlDataOffer, wl_surface::WlSurface},
};

use crate::state::Solium;

/// `wl_data_offer.accept`, the first request of the interface.
const ACCEPT: u16 = 0;
/// `wl_data_offer.set_actions`, the fifth.
const SET_ACTIONS: u16 = 4;

/// Every offer `surface`'s client has now.
///
/// The ids are gathered before anything is asked of them: the backend is
/// locked while it walks its objects.
pub(super) fn offers_of(display: &DisplayHandle, surface: &WlSurface) -> Vec<ObjectId> {
    let Some(client) = surface.client() else {
        return Vec::new();
    };
    let mut offers = Vec::new();
    let _ = display
        .backend_handle()
        .with_all_objects_for(client.id(), |id| {
            if id.interface().name == WlDataOffer::interface().name {
                offers.push(id);
            }
        });
    offers
}

/// Hear what is said on `offer` from now on.
pub(super) fn watch(display: &DisplayHandle, offer: &ObjectId) {
    let backend = display.backend_handle();
    let Ok(inner) = backend.get_object_data::<Solium>(offer.clone()) else {
        return;
    };
    let _ = backend.set_object_data::<Solium>(offer.clone(), Arc::new(Watch { inner }));
}

struct Watch {
    inner: Arc<dyn ObjectData<Solium>>,
}

impl ObjectData<Solium> for Watch {
    fn request(
        self: Arc<Self>,
        handle: &Handle,
        state: &mut Solium,
        client: ClientId,
        message: Message<ObjectId, OwnedFd>,
    ) -> Option<Arc<dyn ObjectData<Solium>>> {
        let (offer, asked) = (message.sender_id.clone(), message.opcode);
        // A type it was never offered is no acceptance, as smithay has it.
        let accepted = (asked == ACCEPT).then(|| match message.args.get(1) {
            Some(Argument::Str(Some(taken))) => state.drag.drag().is_some_and(|drag| {
                drag.mime_types()
                    .iter()
                    .any(|offered| offered.as_bytes() == taken.as_bytes())
            }),
            _ => false,
        });
        let made = Arc::clone(&self.inner).request(handle, state, client, message);
        if (asked == ACCEPT || asked == SET_ACTIONS) && state.drag.answered(&offer, accepted) {
            state.redraw = true;
        }
        made
    }

    fn destroyed(
        self: Arc<Self>,
        handle: &Handle,
        state: &mut Solium,
        client: ClientId,
        offer: ObjectId,
    ) {
        Arc::clone(&self.inner).destroyed(handle, state, client, offer);
    }

    fn debug(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.inner.debug(f)
    }
}
