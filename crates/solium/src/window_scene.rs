//! A QML scene that is an ordinary window (`window`): placed, tiled,
//! moved, resized, focused, closed and listed as an application's is, with
//! its pane style's frame round it, because to all of that it is one. Solium
//! is its client too: a connection to itself, whose toplevel has a clear
//! buffer, and the scene is drawn where that buffer is. What the client
//! hears of the pointer and of fingers is handed to the scene, so a press, a
//! drag and a grab are the seat's as with any window; the keys are handed
//! over where they are bound (`input::press`), so they are composed and
//! repeat as for every scene.
//!
//! No thread: the connection is read when it has something to say
//! ([`settle`]), and never waits. `state::window_scenes` is what the
//! compositor does with it.

use std::collections::BTreeMap;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use smithay::reexports::calloop::{
    Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic,
};
use smithay::utils::{Logical, Point, Size};
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_compositor::WlCompositor,
    wl_pointer::{self, WlPointer},
    wl_registry::{self, WlRegistry},
    wl_seat::WlSeat,
    wl_surface::WlSurface,
    wl_touch::{self, WlTouch},
};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::{
    single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1,
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use wayland_protocols::xdg::{
    decoration::zv1::client::{
        zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
        zxdg_toplevel_decoration_v1::{self, ZxdgToplevelDecorationV1},
    },
    shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    },
};

use crate::json::Json;
use crate::state::{ClientState, Solium};
use crate::surface::ShellSurface;

/// What `scene-window` says.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Declared {
    /// Its name, which is how it is changed and closed.
    pub(crate) name: String,
    pub(crate) scene: PathBuf,
    pub(crate) title: String,
    pub(crate) app_id: String,
    pub(crate) size: Size<i32, Logical>,
    pub(crate) properties: BTreeMap<String, Json>,
    /// The name of the thing the window is an end of, as an item's
    /// `Solium.morph.name` is one; none for a window that opens as any.
    pub(crate) morph: Option<String>,
    /// Its scene is kept for the next time once it has closed.
    pub(crate) keep: bool,
    /// Only make the scene ready.
    pub(crate) wait: bool,
}

/// A scene that waits for its window: loaded, and drawn once at the size it
/// opens at, which is most of what opening one costs.
#[derive(Debug)]
pub(crate) struct Kept {
    pub(crate) scene: Box<ShellSurface>,
    pub(crate) file: PathBuf,
    pub(crate) size: Size<i32, Logical>,
    pub(crate) properties: BTreeMap<String, Json>,
    /// Not drawn yet.
    pub(crate) fresh: bool,
}

/// What a window's client heard, for its scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Heard {
    Motion(Point<f64, Logical>),
    Button {
        /// The kernel's number of it.
        code: u32,
        pressed: bool,
    },
    Wheel {
        angle: (f64, f64),
        pixels: (f64, f64),
    },
    Left,
    Touch {
        kind: crate::qml::hosted::TouchKind,
        slot: i32,
        at: Point<f64, Logical>,
    },
}

/// A scene that is a window: its declaration, its client, and until the
/// window is mapped its scene, which is the pane's from then on.
#[derive(Debug)]
pub(crate) struct Windowed {
    pub(crate) declared: Declared,
    client: Client,
    pub(crate) scene: Option<Box<ShellSurface>>,
    pub(crate) pane: Option<crate::pane::PaneId>,
    /// Where the pointer last was on it, and the Qt buttons held.
    pub(crate) at: Point<f64, Logical>,
    pub(crate) buttons: u32,
}

/// Every scene that is a window.
#[derive(Debug, Default)]
pub(crate) struct Windows {
    pub(crate) open: BTreeMap<String, Windowed>,
    /// The scenes that wait, by their window's name.
    pub(crate) kept: BTreeMap<String, Kept>,
    /// The panes whose scene is to be kept, and what it was declared as.
    pub(crate) returning: BTreeMap<crate::pane::PaneId, Declared>,
    /// The watches of the windows that have gone, taken off by [`settle`]:
    /// each holds its connection open until then.
    gone: Vec<RegistrationToken>,
}

impl Windows {
    /// Whether `pane` is a scene's own window, and no application's.
    pub(crate) fn holds(&self, pane: crate::pane::PaneId) -> bool {
        self.open.values().any(|window| window.pane == Some(pane))
    }

    /// Let go of a window that has closed.
    pub(crate) fn forget(&mut self, name: &str) -> Option<Windowed> {
        let window = self.open.remove(name)?;
        self.gone.extend(window.client.watch);
        Some(window)
    }
}

impl Windowed {
    /// Connect, and ask for a window. It is there some round trips later:
    /// its client's first commit is at its first configure.
    pub(crate) fn open(
        state: &mut Solium,
        declared: Declared,
        scene: Option<Box<ShellSurface>>,
    ) -> Result<Self> {
        let (theirs, ours) = UnixStream::pair().context("a connection to ourselves")?;
        for end in [&theirs, &ours] {
            end.set_nonblocking(true)
                .context("a connection that waits for nobody")?;
        }
        state
            .display_handle
            .insert_client(
                theirs,
                Arc::new(ClientState {
                    windowed: Some(declared.name.clone()),
                    ..ClientState::default()
                }),
            )
            .context("a client of our own")?;
        let client = Client::new(ours, &declared)?;
        Ok(Self {
            declared,
            client,
            scene,
            pane: None,
            at: Point::default(),
            buttons: 0,
        })
    }

    /// Ask for another title, when the declaration changed it.
    pub(crate) fn set_title(&mut self, title: &str) {
        if self.declared.title != title {
            title.clone_into(&mut self.declared.title);
            if let Some(toplevel) = &self.client.heard.toplevel {
                toplevel.set_title(title.to_owned());
            }
            self.client.flush();
        }
    }

    /// Read what its client was told and answer it: what it heard for its
    /// scene, and whether the client has gone.
    pub(crate) fn pump(&mut self) -> (Vec<Heard>, bool) {
        let here = self.client.pump();
        (std::mem::take(&mut self.client.heard.heard), !here)
    }
}

/// Our end of a window's connection.
#[derive(Debug)]
struct Client {
    connection: Connection,
    queue: EventQueue<Window>,
    heard: Window,
    /// What watches the connection's descriptor ([`settle`]).
    watch: Option<RegistrationToken>,
}

/// The client itself: its objects, and what it heard.
#[derive(Debug)]
struct Window {
    title: String,
    app_id: String,
    asked: Size<i32, Logical>,
    compositor: Option<WlCompositor>,
    base: Option<XdgWmBase>,
    viewporter: Option<WpViewporter>,
    pixels: Option<WpSinglePixelBufferManagerV1>,
    decorations: Option<ZxdgDecorationManagerV1>,
    surface: Option<WlSurface>,
    shell: Option<XdgSurface>,
    toplevel: Option<XdgToplevel>,
    viewport: Option<WpViewport>,
    buffer: Option<WlBuffer>,
    /// The size its last configure asks for; its own while that says none.
    told: Option<Size<i32, Logical>>,
    drawn: Option<Size<i32, Logical>>,
    /// Where each finger last was.
    fingers: BTreeMap<i32, Point<f64, Logical>>,
    wheel: Wheel,
    heard: Vec<Heard>,
    closed: bool,
}

/// The wheel's axes since the last frame of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Wheel {
    notches: (f64, f64),
    pixels: (f64, f64),
    continuous: bool,
}

impl Wheel {
    /// In Qt's terms: a notch away from the user is +120, which Wayland calls
    /// less than nothing. `None` for a scroll that ends, which turns nothing.
    fn turned(self) -> Option<Heard> {
        let angle = |notches: f64, pixels: f64| {
            let turned = if notches == 0.0 {
                pixels * 8.0
            } else {
                notches
            };
            0.0 - turned
        };
        let angle = (
            angle(self.notches.0, self.pixels.0),
            angle(self.notches.1, self.pixels.1),
        );
        let pixels = if self.continuous {
            (0.0 - self.pixels.0, 0.0 - self.pixels.1)
        } else {
            (0.0, 0.0)
        };
        (angle != (0.0, 0.0)).then_some(Heard::Wheel { angle, pixels })
    }
}

impl Client {
    fn new(stream: UnixStream, declared: &Declared) -> Result<Self> {
        let connection = Connection::from_socket(stream).context("a client's connection")?;
        let queue = connection.new_event_queue();
        let handle = queue.handle();
        let display = connection.display();
        let _registry = display.get_registry(&handle, ());
        // Answered once every global above has been told of.
        let _done = display.sync(&handle, ());
        let client = Self {
            connection,
            queue,
            heard: Window {
                title: declared.title.clone(),
                app_id: declared.app_id.clone(),
                asked: declared.size,
                compositor: None,
                base: None,
                viewporter: None,
                pixels: None,
                decorations: None,
                surface: None,
                shell: None,
                toplevel: None,
                viewport: None,
                buffer: None,
                told: None,
                drawn: None,
                fingers: BTreeMap::new(),
                wheel: Wheel::default(),
                heard: Vec::new(),
                closed: false,
            },
            watch: None,
        };
        client.flush();
        Ok(client)
    }

    fn flush(&self) {
        // One that cannot be written to has gone, which the next read says.
        let _ = self.connection.flush();
    }

    /// Everything that has arrived, and its answers sent. Whether the window
    /// is still there.
    fn pump(&mut self) -> bool {
        loop {
            match self.queue.dispatch_pending(&mut self.heard) {
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(%err, window = self.heard.app_id, "a scene's window went");
                    return false;
                }
            }
            self.flush();
            let Some(reading) = self.queue.prepare_read() else {
                continue;
            };
            match reading.read() {
                Ok(read) if read > 0 => {}
                _ => break,
            }
        }
        !self.heard.closed
    }
}

impl Window {
    /// Every global is known: the window itself.
    fn ask(&mut self, handle: &QueueHandle<Self>) {
        let (Some(compositor), Some(base), Some(viewporter), Some(pixels)) =
            (&self.compositor, &self.base, &self.viewporter, &self.pixels)
        else {
            tracing::error!(
                window = self.app_id,
                "a scene's window has nothing to draw with"
            );
            self.closed = true;
            return;
        };
        let surface = compositor.create_surface(handle, ());
        let shell = base.get_xdg_surface(&surface, handle, ());
        let toplevel = shell.get_toplevel(handle, ());
        toplevel.set_title(self.title.clone());
        toplevel.set_app_id(self.app_id.clone());
        if let Some(decorations) = &self.decorations {
            let decoration: ZxdgToplevelDecorationV1 =
                decorations.get_toplevel_decoration(&toplevel, handle, ());
            decoration.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
        }
        self.viewport = Some(viewporter.get_viewport(&surface, handle, ()));
        // Nothing of it is drawn: the scene is, in its place.
        self.buffer = Some(pixels.create_u32_rgba_buffer(0, 0, 0, 0, handle, ()));
        surface.commit();
        self.surface = Some(surface);
        self.shell = Some(shell);
        self.toplevel = Some(toplevel);
    }

    /// Be the size its last configure asked for.
    fn draw(&mut self) {
        let size = self.told.unwrap_or(self.asked);
        let (Some(surface), Some(viewport)) = (&self.surface, &self.viewport) else {
            return;
        };
        if self.drawn != Some(size) {
            viewport.set_destination(size.w.max(1), size.h.max(1));
            if self.drawn.is_none() {
                surface.attach(self.buffer.as_ref(), 0, 0);
            }
            surface.damage_buffer(0, 0, 1, 1);
            self.drawn = Some(size);
        }
        surface.commit();
    }

    fn close(&mut self) {
        if let Some(toplevel) = self.toplevel.take() {
            toplevel.destroy();
        }
        if let Some(shell) = self.shell.take() {
            shell.destroy();
        }
        if let Some(surface) = self.surface.take() {
            surface.destroy();
        }
        self.closed = true;
    }
}

impl Dispatch<WlRegistry, ()> for Window {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name, interface, ..
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" => state.compositor = Some(registry.bind(name, 4, handle, ())),
            "xdg_wm_base" => state.base = Some(registry.bind(name, 1, handle, ())),
            "wp_viewporter" => state.viewporter = Some(registry.bind(name, 1, handle, ())),
            "wp_single_pixel_buffer_manager_v1" => {
                state.pixels = Some(registry.bind(name, 1, handle, ()));
            }
            "zxdg_decoration_manager_v1" => {
                state.decorations = Some(registry.bind(name, 1, handle, ()));
            }
            "wl_seat" => {
                // The one seat there is, which has a pointer and touch from
                // the start (`Solium::new`).
                let seat: WlSeat = registry.bind(name, 5, handle, ());
                let _pointer = seat.get_pointer(handle, ());
                let _touch = seat.get_touch(handle, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<wayland_client::protocol::wl_callback::WlCallback, ()> for Window {
    fn event(
        state: &mut Self,
        _: &wayland_client::protocol::wl_callback::WlCallback,
        _: wayland_client::protocol::wl_callback::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        state.ask(handle);
    }
}

impl Dispatch<XdgWmBase, ()> for Window {
    fn event(
        _: &mut Self,
        base: &XdgWmBase,
        event: xdg_wm_base::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for Window {
    fn event(
        state: &mut Self,
        surface: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            state.draw();
        }
    }
}

impl Dispatch<XdgToplevel, ()> for Window {
    fn event(
        state: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                if width > 0 && height > 0 {
                    state.told = Some((width, height).into());
                }
            }
            xdg_toplevel::Event::Close => state.close(),
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for Window {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                ..
            }
            | wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => state
                .heard
                .push(Heard::Motion((surface_x, surface_y).into())),
            wl_pointer::Event::Leave { .. } => state.heard.push(Heard::Left),
            wl_pointer::Event::Button {
                button,
                state: held,
                ..
            } => state.heard.push(Heard::Button {
                code: button,
                pressed: matches!(held, WEnum::Value(wl_pointer::ButtonState::Pressed)),
            }),
            wl_pointer::Event::Axis { axis, value, .. } => match axis {
                WEnum::Value(wl_pointer::Axis::HorizontalScroll) => state.wheel.pixels.0 += value,
                _ => state.wheel.pixels.1 += value,
            },
            wl_pointer::Event::AxisDiscrete { axis, discrete } => {
                let notches = f64::from(discrete) * 120.0;
                match axis {
                    WEnum::Value(wl_pointer::Axis::HorizontalScroll) => {
                        state.wheel.notches.0 += notches;
                    }
                    _ => state.wheel.notches.1 += notches,
                }
            }
            wl_pointer::Event::AxisSource { axis_source } => {
                state.wheel.continuous = !matches!(
                    axis_source,
                    WEnum::Value(wl_pointer::AxisSource::Wheel | wl_pointer::AxisSource::WheelTilt)
                );
            }
            wl_pointer::Event::Frame => {
                state
                    .heard
                    .extend(std::mem::take(&mut state.wheel).turned());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlTouch, ()> for Window {
    fn event(
        state: &mut Self,
        _: &WlTouch,
        event: wl_touch::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use crate::qml::hosted::TouchKind;
        let (kind, slot, at) = match event {
            wl_touch::Event::Down { id, x, y, .. } => {
                state.fingers.insert(id, (x, y).into());
                (TouchKind::Down, id, (x, y).into())
            }
            wl_touch::Event::Motion { id, x, y, .. } => {
                state.fingers.insert(id, (x, y).into());
                (TouchKind::Motion, id, (x, y).into())
            }
            wl_touch::Event::Up { id, .. } => {
                let at = state.fingers.remove(&id).unwrap_or_default();
                (TouchKind::Up, id, at)
            }
            wl_touch::Event::Cancel => {
                for (slot, at) in std::mem::take(&mut state.fingers) {
                    state.heard.push(Heard::Touch {
                        kind: TouchKind::Cancel,
                        slot,
                        at,
                    });
                }
                return;
            }
            _ => return,
        };
        state.heard.push(Heard::Touch { kind, slot, at });
    }
}

delegate_noop!(Window: ignore WlCompositor);
delegate_noop!(Window: ignore WlSurface);
delegate_noop!(Window: ignore WlBuffer);
delegate_noop!(Window: ignore WlSeat);
delegate_noop!(Window: ignore WpViewporter);
delegate_noop!(Window: ignore WpViewport);
delegate_noop!(Window: ignore WpSinglePixelBufferManagerV1);
delegate_noop!(Window: ignore ZxdgDecorationManagerV1);
delegate_noop!(Window: ignore ZxdgToplevelDecorationV1);

/// Watch every new window's connection, so what it is told wakes the loop and
/// is acted on at once. Once a pass, where a loop handle exists.
pub(crate) fn settle<D: 'static>(
    state: &mut Solium,
    handle: &LoopHandle<'static, D>,
    solium: fn(&mut D) -> &mut Solium,
) {
    for watch in std::mem::take(&mut state.windowed.gone) {
        handle.remove(watch);
    }
    for window in state.windowed.open.values_mut() {
        if window.client.watch.is_some() {
            continue;
        }
        let fd = match window
            .client
            .connection
            .backend()
            .poll_fd()
            .try_clone_to_owned()
        {
            Ok(fd) => fd,
            Err(err) => {
                tracing::warn!(%err, "a scene's window cannot be listened to");
                continue;
            }
        };
        let name = window.declared.name.clone();
        let source = Generic::new(fd, Interest::READ, Mode::Level);
        let watched = handle.insert_source(source, move |_, _, data| {
            solium(data).pump_window_scene(&name);
            Ok(PostAction::Continue)
        });
        match watched {
            Ok(watch) => window.client.watch = Some(watch),
            Err(err) => tracing::warn!(%err, "a scene's window cannot be listened to"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Heard, Wheel};

    /// **A notch is Qt's, and the end of a scroll turns nothing**: a notch
    /// toward the user is -120 and no pixels; a finger's ten pixels are those
    /// pixels, the other way; a frame with no axis in it is no wheel.
    #[test]
    fn a_wheel_is_told_in_qts_terms() {
        let notch = Wheel {
            notches: (0.0, 120.0),
            pixels: (0.0, 15.0),
            continuous: false,
        };
        assert_eq!(
            notch.turned(),
            Some(Heard::Wheel {
                angle: (0.0, -120.0),
                pixels: (0.0, 0.0)
            })
        );
        let finger = Wheel {
            pixels: (0.0, 10.0),
            continuous: true,
            ..Wheel::default()
        };
        assert_eq!(
            finger.turned(),
            Some(Heard::Wheel {
                angle: (0.0, -80.0),
                pixels: (0.0, -10.0)
            })
        );
        assert_eq!(Wheel::default().turned(), None);
    }
}
