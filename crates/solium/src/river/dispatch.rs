//! River's requests, as the compositor takes them: each one handed to the
//! bridge of the window manager running now ([`super::Bridge`]), which
//! turns what it asks into commands.
//!
//! The globals are any client's to bind, so every request is looked at for
//! whose it is first ([`serving`]): only the window manager's own reaches
//! the bridge. What the protocol makes an error is one, as on river, where
//! a window manager would have met it already.

use std::cell::RefCell;
use std::rc::Rc;

use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
    backend::ClientId,
};
use solium_wm_protocol as wire;

use super::binding::BindingOf;
use super::bridge::{Bridge, OutputName, Put, WindowId};
use super::protocol::layer_shell::{
    river_layer_shell_output_v1::{self, RiverLayerShellOutputV1},
    river_layer_shell_seat_v1::{self, RiverLayerShellSeatV1},
    river_layer_shell_v1::{self, RiverLayerShellV1},
};
use super::protocol::window_management::{
    river_decoration_v1::{self, RiverDecorationV1},
    river_node_v1::{self, RiverNodeV1},
    river_output_v1::{self, RiverOutputV1},
    river_pointer_binding_v1::{self, RiverPointerBindingV1},
    river_seat_v1::{self, RiverSeatV1},
    river_shell_surface_v1::{self, RiverShellSurfaceV1},
    river_window_manager_v1::{self, RiverWindowManagerV1},
    river_window_v1::{self, RiverWindowV1},
};
use super::protocol::xkb_bindings::{
    river_xkb_binding_v1::{self, RiverXkbBindingV1},
    river_xkb_bindings_seat_v1::{self, RiverXkbBindingsSeatV1},
    river_xkb_bindings_v1::{self, RiverXkbBindingsV1},
};
use crate::state::Solium;

/// What a node stands for: a window's, by its id, or a shell surface's,
/// which the bridge does not draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NodeOf {
    Window(u64),
    ShellSurface,
}

/// The versions advertised: what a window manager for river 0.4 binds.
pub(crate) const MANAGER_VERSION: u32 = 4;
/// Not 3, whose `modifiers_watch` is not here: a window manager is told what
/// there is, and does without the rest.
pub(crate) const XKB_VERSION: u32 = 2;
pub(crate) const LAYER_SHELL_VERSION: u32 = 1;

/// Create the globals. Any client sees them; only the window manager
/// `wm.toml` started is answered by the bridge, and any other is told
/// `unavailable`, as river's protocol has it.
pub(crate) fn create_globals(display: &DisplayHandle) {
    display.create_global::<Solium, RiverWindowManagerV1, _>(MANAGER_VERSION, ());
    display.create_global::<Solium, RiverXkbBindingsV1, _>(XKB_VERSION, ());
    display.create_global::<Solium, RiverLayerShellV1, _>(LAYER_SHELL_VERSION, ());
}

/// The bridge, for what `client` asks: none when it is not the window
/// manager the bridge speaks for.
fn serving(state: &Solium, client: &ClientId) -> Option<Rc<RefCell<Bridge>>> {
    state
        .river_bridge()
        .filter(|bridge| bridge.borrow().serves(client))
}

/// The bits of a river bitfield, the ones it has no name for included.
fn bits<T: Into<u32>>(value: WEnum<T>) -> u32 {
    match value {
        WEnum::Value(value) => value.into(),
        WEnum::Unknown(bits) => bits,
    }
}

impl GlobalDispatch<RiverWindowManagerV1, ()> for Solium {
    fn bind(
        state: &mut Self,
        handle: &DisplayHandle,
        client: &Client,
        resource: New<RiverWindowManagerV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        let pid = client
            .get_credentials(handle)
            .ok()
            .and_then(|credentials| u32::try_from(credentials.pid).ok());
        match state.river_bridge() {
            Some(bridge) => {
                let mut bridge = bridge.borrow_mut();
                if !bridge.is_bound() && pid.is_some_and(|pid| bridge.may_bind(pid)) {
                    tracing::info!(?pid, "a river window manager bound river_window_manager_v1");
                    bridge.bind(handle.clone(), client.clone(), manager);
                } else {
                    tracing::warn!(
                        ?pid,
                        "river_window_manager_v1 bound by a program that is not the window \
                         manager wm.toml started; told it is unavailable"
                    );
                    manager.unavailable();
                }
            }
            None => manager.unavailable(),
        }
    }
}

impl Dispatch<RiverWindowManagerV1, ()> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        manager: &RiverWindowManagerV1,
        request: river_window_manager_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use river_window_manager_v1::Request;
        // Objects a request makes are made whoever asks, so a client's
        // object ids stay in step.
        if let Request::GetShellSurface { id, surface: _ } = request {
            data_init.init(id, ());
            return;
        }
        let bridge =
            serving(state, &client.id()).filter(|bridge| bridge.borrow().is_manager(manager));
        let Some(bridge) = bridge else {
            if matches!(request, Request::Stop) {
                manager.finished();
            }
            return;
        };
        let mut bridge = bridge.borrow_mut();
        match request {
            Request::ManageFinish => {
                if let Err(why) = bridge.manage_finish() {
                    manager.post_error(river_window_manager_v1::Error::SequenceOrder, why);
                }
            }
            Request::RenderFinish => {
                if let Err(why) = bridge.render_finish() {
                    manager.post_error(river_window_manager_v1::Error::SequenceOrder, why);
                }
            }
            Request::ManageDirty => {
                // Where the pointer is now, which the sequence tells: the
                // last batch may be an age old.
                if let Some(pointer) = state.seat.get_pointer()
                    && state.lock.is_none()
                {
                    let at = pointer.current_location();
                    bridge.pointer_at(at.x, at.y);
                }
                bridge.manage_dirty();
            }
            Request::ExitSession => bridge.now(vec![wire::Command::Quit]),
            Request::Stop => {
                manager.finished();
                bridge.unbind();
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, client: ClientId, manager: &RiverWindowManagerV1, (): &()) {
        let bridge = serving(state, &client);
        if let Some(bridge) = bridge.filter(|bridge| bridge.borrow().is_manager(manager)) {
            bridge.borrow_mut().unbind();
        }
    }
}

impl Dispatch<RiverWindowV1, WindowId> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        window: &RiverWindowV1,
        request: river_window_v1::Request,
        &WindowId(id): &WindowId,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use river_window_v1::Request;
        let bridge = serving(state, &client.id());
        let mut bridge = bridge.as_ref().map(|bridge| bridge.borrow_mut());
        // The objects first, as above.
        match request {
            Request::GetNode { id: node } => {
                let node = data_init.init(node, NodeOf::Window(id));
                if let Some(bridge) = &mut bridge {
                    bridge.node(id, node);
                }
                return;
            }
            // Taken and not drawn: the compositor's frames are QML.
            Request::GetDecorationAbove { id: decoration, .. }
            | Request::GetDecorationBelow { id: decoration, .. } => {
                data_init.init(decoration, ());
                return;
            }
            _ => {}
        }
        let Some(mut bridge) = bridge else {
            return;
        };
        match request {
            Request::Close => bridge.close(id),
            Request::ProposeDimensions { width, height } => bridge.propose(id, width, height),
            Request::Hide => bridge.show(id, false),
            Request::Show => bridge.show(id, true),
            Request::Fullscreen { output } => {
                if let Some(OutputName(name)) = output.data::<OutputName>() {
                    bridge.fullscreen(id, Some(name.clone()));
                }
            }
            Request::ExitFullscreen => bridge.fullscreen(id, None),
            Request::SetBorders {
                edges,
                width,
                r,
                g,
                b,
                a,
            } => {
                if width < 0 {
                    window.post_error(
                        river_window_v1::Error::InvalidBorder,
                        "a border under nothing",
                    );
                    return;
                }
                let edges = bits(edges);
                let side = |bit: u32| if edges & bit != 0 { width } else { 0 };
                bridge.border(
                    id,
                    wire::Insets {
                        top: side(1),
                        bottom: side(2),
                        left: side(4),
                        right: side(8),
                    },
                    colour([r, g, b, a]),
                );
            }
            // What the application is told of itself comes from where the
            // compositor has it, frames are the compositor's, and a clip
            // box is not drawn: these are taken and change nothing.
            _ => {}
        }
    }

    fn destroyed(
        state: &mut Self,
        client: ClientId,
        window: &RiverWindowV1,
        &WindowId(id): &WindowId,
    ) {
        if let Some(bridge) = serving(state, &client) {
            bridge.borrow_mut().forget(id, window);
        }
    }
}

/// River's colour, whose channels are 32 bits each and multiplied by the
/// alpha, as the protocol's, which are 0 to 1 and are not.
fn colour(channels: [u32; 4]) -> wire::Colour {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a share of 1, drawn in eight or ten bits"
    )]
    let [r, g, b, a] = channels.map(|part| (f64::from(part) / f64::from(u32::MAX)) as f32);
    let straight = |part: f32| if a > 0.0 { (part / a).min(1.0) } else { 0.0 };
    wire::Colour {
        r: straight(r),
        g: straight(g),
        b: straight(b),
        a,
    }
}

impl Dispatch<RiverNodeV1, NodeOf> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        _node: &RiverNodeV1,
        request: river_node_v1::Request,
        of: &NodeOf,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        use river_node_v1::Request;
        let NodeOf::Window(id) = *of else {
            return;
        };
        let Some(bridge) = serving(state, &client.id()) else {
            return;
        };
        let mut bridge = bridge.borrow_mut();
        // Beside the node of a shell surface, which is not drawn, there is
        // no place to put it.
        let window = |node: &RiverNodeV1| match node.data::<NodeOf>() {
            Some(&NodeOf::Window(id)) => Some(id),
            _ => None,
        };
        let to = match request {
            Request::SetPosition { x, y } => {
                bridge.position(id, x, y);
                None
            }
            Request::PlaceTop => Some(Put::Top),
            Request::PlaceBottom => Some(Put::Bottom),
            Request::PlaceAbove { other } => window(&other).map(Put::Above),
            Request::PlaceBelow { other } => window(&other).map(Put::Below),
            _ => None,
        };
        if let Some(to) = to {
            bridge.restack(id, to);
        }
    }
}

impl Dispatch<RiverDecorationV1, ()> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _decoration: &RiverDecorationV1,
        _request: river_decoration_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<RiverShellSurfaceV1, ()> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _surface: &RiverShellSurfaceV1,
        request: river_shell_surface_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let river_shell_surface_v1::Request::GetNode { id } = request {
            data_init.init(id, NodeOf::ShellSurface);
        }
    }
}

impl Dispatch<RiverOutputV1, OutputName> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _output: &RiverOutputV1,
        _request: river_output_v1::Request,
        _name: &OutputName,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<RiverSeatV1, ()> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        _seat: &RiverSeatV1,
        request: river_seat_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use river_seat_v1::Request;
        let bridge = serving(state, &client.id());
        let mut bridge = bridge.as_ref().map(|bridge| bridge.borrow_mut());
        if let Request::GetPointerBinding {
            id,
            button,
            modifiers,
        } = request
        {
            let binding = data_init.init(id, ());
            if let Some(bridge) = &mut bridge {
                bridge.bind_button(BindingOf::Button(binding), button, bits(modifiers));
            }
            return;
        }
        let Some(mut bridge) = bridge else {
            return;
        };
        match request {
            Request::FocusWindow { window } => {
                if let Some(&WindowId(id)) = window.data::<WindowId>() {
                    let has = state
                        .focused_window()
                        .is_some_and(|window| state.window_id(&window) == id);
                    bridge.focus(id, has);
                }
            }
            Request::ClearFocus => bridge.manage(wire::Command::Unfocus),
            Request::OpStartPointer => bridge.start_operation(),
            Request::OpEnd => bridge.end_operation(),
            Request::PointerWarp { x, y } => bridge.manage(wire::Command::Warp(wire::Warp {
                to: wire::WarpTo::Point(wire::Point {
                    x: f64::from(x),
                    y: f64::from(y),
                }),
                ..wire::Warp::default()
            })),
            // A shell surface's focus and the cursor's theme are the
            // compositor's.
            _ => {}
        }
    }
}

impl Dispatch<RiverPointerBindingV1, ()> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        binding: &RiverPointerBindingV1,
        request: river_pointer_binding_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        use river_pointer_binding_v1::Request;
        let enabled = match request {
            Request::Enable => true,
            Request::Disable => false,
            _ => return,
        };
        if let Some(bridge) = serving(state, &client.id()) {
            bridge
                .borrow_mut()
                .enable_binding(&BindingOf::Button(binding.clone()), Some(enabled));
        }
    }

    fn destroyed(state: &mut Self, client: ClientId, binding: &RiverPointerBindingV1, (): &()) {
        if let Some(bridge) = serving(state, &client) {
            bridge
                .borrow_mut()
                .enable_binding(&BindingOf::Button(binding.clone()), None);
        }
    }
}

impl GlobalDispatch<RiverLayerShellV1, ()> for Solium {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<RiverLayerShellV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<RiverLayerShellV1, ()> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        shell: &RiverLayerShellV1,
        request: river_layer_shell_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use river_layer_shell_v1::Request;
        match request {
            Request::GetOutput { id, output } => {
                let layer = data_init.init(id, ());
                if let Some(bridge) = serving(state, &client.id())
                    && let Some(OutputName(name)) = output.data::<OutputName>()
                    && !bridge.borrow_mut().hear_of_bars(name, layer)
                {
                    shell.post_error(
                        river_layer_shell_v1::Error::ObjectAlreadyCreated,
                        "the output has one already",
                    );
                }
            }
            Request::GetSeat { id, seat: _ } => {
                data_init.init(id, ());
            }
            Request::Destroy => {}
        }
    }
}

/// Bars are the compositor's to put on a monitor, so which output is the
/// default for one that names none changes nothing.
impl Dispatch<RiverLayerShellOutputV1, ()> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _output: &RiverLayerShellOutputV1,
        _request: river_layer_shell_output_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<RiverLayerShellSeatV1, ()> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _seat: &RiverLayerShellSeatV1,
        _request: river_layer_shell_seat_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl GlobalDispatch<RiverXkbBindingsV1, ()> for Solium {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<RiverXkbBindingsV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<RiverXkbBindingsV1, ()> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        _bindings: &RiverXkbBindingsV1,
        request: river_xkb_bindings_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use river_xkb_bindings_v1::Request;
        match request {
            Request::GetXkbBinding {
                seat: _,
                id,
                keysym,
                modifiers,
            } => {
                let binding = data_init.init(id, ());
                if let Some(bridge) = serving(state, &client.id()) {
                    bridge
                        .borrow_mut()
                        .bind_key(BindingOf::Key(binding), keysym, bits(modifiers));
                }
            }
            Request::GetSeat { id, seat: _ } => {
                data_init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverXkbBindingV1, ()> for Solium {
    fn request(
        state: &mut Self,
        client: &Client,
        binding: &RiverXkbBindingV1,
        request: river_xkb_binding_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        use river_xkb_binding_v1::Request;
        let enabled = match request {
            Request::Enable => true,
            Request::Disable => false,
            _ => return,
        };
        if let Some(bridge) = serving(state, &client.id()) {
            bridge
                .borrow_mut()
                .enable_binding(&BindingOf::Key(binding.clone()), Some(enabled));
        }
    }

    fn destroyed(state: &mut Self, client: ClientId, binding: &RiverXkbBindingV1, (): &()) {
        if let Some(bridge) = serving(state, &client) {
            bridge
                .borrow_mut()
                .enable_binding(&BindingOf::Key(binding.clone()), None);
        }
    }
}

impl Dispatch<RiverXkbBindingsSeatV1, ()> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _seat: &RiverXkbBindingsSeatV1,
        _request: river_xkb_bindings_seat_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}
