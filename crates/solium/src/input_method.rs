//! `zwp_input_method_v2` (input-method-unstable-v2): an input method or an
//! on-screen keyboard written by somebody else (Fcitx5, Squeekboard and
//! others), bridged to the text fields of [`crate::text_input`].
//!
//! One at a time, on the first seat; another is told `unavailable`. While a
//! field is enabled it is active: it is told the field's surrounding text and
//! kind, and what it commits, composes or deletes reaches the field. Its popup
//! surface is drawn at the caret as one of the window's popups
//! ([`drawn_popups`]). While it is active and holds the keyboard grab, the
//! keys that would have gone to an application go to it, and what it hands back through its
//! virtual keyboard goes straight to that application.
//!
//! ## Who may have it
//!
//! An input method types for the user and can read what is typed, so it is a
//! program moving the first seat: offered when `seats = { programs = true }`,
//! as the virtual keyboard is, which it needs to hand keys back with.
//!
//! ## Secrets
//!
//! Behind the session lock nothing of it works: it is not active, what it
//! commits is dropped, its popup is not shown and a grab takes no key. A key
//! of a password or PIN field, or of one marked hidden or sensitive, goes to
//! the application past the grab, and its surrounding text is not passed on.
//!
//! ## Why not smithay's
//!
//! Smithay 0.7's `wayland/input_method` can only be activated by smithay's own
//! text input (`activate_input_method` is private to it), which Solium does not
//! use: see `crate::text_input`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use smithay::{
    backend::input::{KeyState, Keycode},
    desktop::{
        PopupManager, WindowSurfaceType, find_popup_root_surface, layer_map_for_output,
        utils::{bbox_from_surface_tree, under_from_surface_tree},
    },
    input::keyboard::{KeymapFile, xkb},
    reexports::wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        backend::ClientId,
        protocol::{wl_keyboard, wl_surface::WlSurface},
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial, Size},
    wayland::{
        compositor::{self, get_parent, get_role, with_states},
        fractional_scale::with_fractional_scale,
    },
};
use wayland_protocols_misc::zwp_input_method_v2::server::{
    zwp_input_method_keyboard_grab_v2::{self as grab_events, ZwpInputMethodKeyboardGrabV2},
    zwp_input_method_manager_v2::{self as manager, ZwpInputMethodManagerV2},
    zwp_input_method_v2::{self as method, ZwpInputMethodV2},
    zwp_input_popup_surface_v2::{self as popup_events, ZwpInputPopupSurfaceV2},
};

use crate::state::Solium;
use crate::text_input::{Edit, MethodField};

/// The role of an input method's popup surface.
const POPUP_ROLE: &str = "zwp_input_popup_surface_v2";

/// Whether the global is offered: read by its `can_view`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Offered(Arc<AtomicBool>);

impl Offered {
    pub(crate) fn set(&self, offered: bool) {
        self.0.store(offered, Ordering::Relaxed);
    }
}

/// The input method, its popups, its grab and what it has been told.
#[derive(Debug)]
pub(crate) struct InputMethods {
    pub(crate) offered: Offered,
    method: Option<Method>,
    /// The field it was told is active, as it was last told it.
    told: Option<MethodField>,
    /// The popups where they are drawn now.
    shown: Option<Shown>,
    /// The keys whose press went to the grab, by keycode, so that their
    /// releases follow.
    keys: HashSet<u32>,
}

#[derive(Debug)]
struct Method {
    object: ZwpInputMethodV2,
    pending: Edit,
    popups: Vec<Popup>,
    grab: Option<Grab>,
    /// Whether it has ever held the keyboard: from then on its virtual
    /// keyboard hands back the keys it was given.
    grabbed: bool,
}

#[derive(Debug)]
struct Popup {
    object: ZwpInputPopupSurfaceV2,
    surface: WlSurface,
    /// The caret it was last told of, in its own coordinates.
    told: Option<Rectangle<i32, Logical>>,
}

struct Grab {
    object: ZwpInputMethodKeyboardGrabV2,
    /// The keymap and modifiers it was last sent.
    keymap: Option<xkb::Keymap>,
    modifiers: Option<(u32, u32, u32, u32)>,
}

impl std::fmt::Debug for Grab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grab")
            .field("object", &self.object)
            .field("modifiers", &self.modifiers)
            .finish_non_exhaustive()
    }
}

/// Where the popups are: on the tree of `root`, on the monitor `output`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shown {
    root: WlSurface,
    output: String,
    popups: Vec<(WlSurface, Point<i32, Logical>)>,
}

/// The input method's popups drawn with a surface tree, kept on its root.
#[derive(Debug, Default)]
struct Slot(Mutex<Vec<(WlSurface, Point<i32, Logical>)>>);

impl Slot {
    fn set(root: &WlSurface, popups: Vec<(WlSurface, Point<i32, Logical>)>) {
        with_states(root, |states| {
            states.data_map.insert_if_missing_threadsafe(Self::default);
            if let Some(slot) = states.data_map.get::<Self>() {
                *slot.0.lock().unwrap_or_else(PoisonError::into_inner) = popups;
            }
        });
    }

    fn get(root: &WlSurface) -> Vec<(WlSurface, Point<i32, Logical>)> {
        with_states(root, |states| {
            states.data_map.get::<Self>().map_or_else(Vec::new, |slot| {
                slot.0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
            })
        })
    }
}

/// Every popup drawn with `root`, the topmost first, each with where its
/// surface's corner is from the corner of `root`'s window geometry: an input
/// method's over the client's own.
pub(crate) fn drawn_popups(root: &WlSurface) -> Vec<(WlSurface, Point<i32, Logical>)> {
    let mut popups = Slot::get(root);
    popups.extend(
        PopupManager::popups_for_surface(root)
            .map(|(popup, offset)| (popup.wl_surface().clone(), offset - popup.geometry().loc)),
    );
    popups
}

/// The input method's popup surface under `point`, with `point` and `corner`,
/// where `root`'s window geometry starts, in one space.
pub(crate) fn popup_under(
    root: &WlSurface,
    point: Point<f64, Logical>,
    corner: Point<i32, Logical>,
) -> Option<(WlSurface, Point<i32, Logical>)> {
    Slot::get(root).into_iter().find_map(|(surface, at)| {
        under_from_surface_tree(&surface, point, corner + at, WindowSurfaceType::ALL)
    })
}

/// Where a popup `size` large goes for a caret, on a monitor: under the caret,
/// over it when there is no room under, and never past the monitor's edges.
fn placed(
    caret: Rectangle<f64, Logical>,
    size: Size<f64, Logical>,
    screen: Rectangle<f64, Logical>,
) -> Point<f64, Logical> {
    let right = screen.loc.x + screen.size.w;
    let bottom = screen.loc.y + screen.size.h;
    let x = caret.loc.x.min(right - size.w).max(screen.loc.x);
    let under = caret.loc.y + caret.size.h;
    let over = caret.loc.y - size.h;
    let y = if under + size.h > bottom && over >= screen.loc.y {
        over
    } else {
        under.min(bottom - size.h).max(screen.loc.y)
    };
    (x, y).into()
}

/// A field's place: the surface tree its popups are drawn with, its caret from
/// the corner of that tree's window geometry, and the map from there to the
/// screen.
struct Anchor {
    root: WlSurface,
    caret: Rectangle<i32, Logical>,
    corner: Point<f64, Logical>,
    scale: (f64, f64),
}

impl InputMethods {
    /// Registers `zwp_input_method_manager_v2`, seen only while offered.
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        let offered = Offered::default();
        display.create_global::<Solium, ZwpInputMethodManagerV2, _>(1, offered.clone());
        Self {
            offered,
            method: None,
            told: None,
            shown: None,
            keys: HashSet::new(),
        }
    }

    fn current(&mut self, object: &ZwpInputMethodV2) -> Option<&mut Method> {
        self.method
            .as_mut()
            .filter(|method| method.object == *object)
    }

    /// The popups shown on `output`.
    pub(crate) fn popups_on(&self, output: &str) -> impl Iterator<Item = &WlSurface> {
        self.shown
            .iter()
            .filter(move |shown| shown.output == output)
            .flat_map(|shown| shown.popups.iter().map(|(surface, _)| surface))
    }

    /// Every popup shown.
    pub(crate) fn popups(&self) -> impl Iterator<Item = &WlSurface> {
        self.shown
            .iter()
            .flat_map(|shown| shown.popups.iter().map(|(surface, _)| surface))
    }
}

impl Solium {
    /// Whether the input method may work now: there is one, programs may move
    /// the first seat, and the session is not locked.
    fn method_usable(&self) -> bool {
        self.input_methods.method.is_some() && self.lock.is_none() && self.seats.lets_programs(None)
    }

    /// Bring the input method up to what the focused field says now: activate,
    /// say what changed, deactivate. Called where a field changes, and once a
    /// pass for the lock and the configuration.
    pub(crate) fn settle_input_method(&mut self) {
        if !self.seats.lets_programs(None)
            && let Some(method) = self.input_methods.method.take()
        {
            method.object.unavailable();
            self.input_methods.told = None;
        }
        let field = self
            .method_usable()
            .then(|| self.text_inputs.method_field().map(|(field, _)| field))
            .flatten();
        let told = std::mem::replace(&mut self.input_methods.told, field.clone());
        if told == field {
            return;
        }
        let Some(method) = self.input_methods.method.as_mut() else {
            return;
        };
        match (told, field) {
            (Some(_), None) => {
                method.pending = Edit::default();
                method.object.deactivate();
                method.object.done();
            }
            (told, Some(field)) => {
                // Enabled anew is a new field, even the same object's.
                let anew = told
                    .as_ref()
                    .is_none_or(|told| told.id != field.id || told.epoch != field.epoch);
                if anew {
                    if told.as_ref().is_some_and(|told| told.id != field.id) {
                        method.object.deactivate();
                        method.object.done();
                    }
                    method.pending = Edit::default();
                    method.object.activate();
                }
                if let Some((text, cursor, anchor)) = field.surrounding {
                    method.object.surrounding_text(
                        text,
                        u32::try_from(cursor).unwrap_or(0),
                        u32::try_from(anchor).unwrap_or(0),
                    );
                    method.object.text_change_cause(field.cause);
                }
                method
                    .object
                    .content_type(field.content.hints, field.content.purpose);
                method.object.done();
            }
            (None, None) => {}
        }
        self.redraw = true;
    }

    /// Where the focused field is, for a popup at its caret.
    fn popup_anchor(&self) -> Option<Anchor> {
        let (surface, caret) = self.text_inputs.caret_on_surface()?;
        if let Some((window, offset)) = crate::text_input::surface_in_window(self, surface) {
            let root = window.toplevel()?.wl_surface().clone();
            let id = self.panes.id_of(&window)?;
            let pane = self.panes.get(id)?;
            let outer = self.pane_outer(pane);
            let frame = self.drawn(id, outer);
            let size = window.geometry().size;
            let drawn = crate::render::place_client(self, pane, &frame, outer.size, size);
            let caret = caret.map_or_else(
                || Rectangle::new((0, size.h).into(), (0, 0).into()),
                |caret| Rectangle::new(offset + caret.loc, caret.size),
            );
            return Some(Anchor {
                root,
                caret,
                corner: drawn.origin,
                scale: (drawn.fit.factor.x, drawn.fit.factor.y),
            });
        }
        // A layer surface's field, or a field of a menu of one.
        let mut offset = Point::<i32, Logical>::default();
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            offset += with_states(&root, |states| {
                states
                    .cached_state
                    .get::<compositor::SubsurfaceCachedState>()
                    .current()
                    .location
            });
            root = parent;
        }
        if let Some(popup) = self.popups.find_popup(&root) {
            let top = find_popup_root_surface(&popup).ok()?;
            let (_, at) = PopupManager::popups_for_surface(&top)
                .find(|(each, _)| each.wl_surface() == &root)?;
            offset += at - popup.geometry().loc;
            root = top;
        }
        let (origin, height) = self.space.outputs().find_map(|output| {
            let map = layer_map_for_output(output);
            let layer = map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)?;
            let geometry = map.layer_geometry(layer)?;
            let screen = self.space.output_geometry(output)?;
            Some((screen.loc + geometry.loc, geometry.size.h))
        })?;
        let caret = caret.map_or_else(
            || Rectangle::new((0, height).into(), (0, 0).into()),
            |caret| Rectangle::new(offset + caret.loc, caret.size),
        );
        Some(Anchor {
            root,
            caret,
            corner: origin.to_f64(),
            scale: (1.0, 1.0),
        })
    }

    /// Put the popups at the caret, or take them down: shown while the input
    /// method is active, and moved as the caret and its window move. Called
    /// once a pass and as a popup commits.
    pub(crate) fn settle_input_popup(&mut self) {
        let anchor = self
            .input_methods
            .told
            .is_some()
            .then(|| self.popup_anchor())
            .flatten();
        let mut output = None;
        let mut shown = None;
        if let (Some(anchor), Some(method)) = (anchor, self.input_methods.method.as_mut()) {
            let (sx, sy) = anchor.scale;
            let caret = Rectangle::<f64, Logical>::new(
                (
                    anchor.corner.x + f64::from(anchor.caret.loc.x) * sx,
                    anchor.corner.y + f64::from(anchor.caret.loc.y) * sy,
                )
                    .into(),
                (
                    f64::from(anchor.caret.size.w) * sx,
                    f64::from(anchor.caret.size.h) * sy,
                )
                    .into(),
            );
            let middle = (
                caret.loc.x + caret.size.w / 2.0,
                caret.loc.y + caret.size.h / 2.0,
            );
            let on = crate::monitor::at(&self.space, middle.into())
                .or_else(|| crate::monitor::nearest(&self.space, middle.into()));
            let screen = on
                .as_ref()
                .and_then(|on| self.space.output_geometry(on))
                .map(|screen| screen.to_f64());
            if let (Some(on), Some(screen)) = (on, screen)
                && sx > 0.0
                && sy > 0.0
            {
                let mut popups = Vec::new();
                for popup in method
                    .popups
                    .iter_mut()
                    .filter(|popup| popup.surface.is_alive())
                {
                    let size = bbox_from_surface_tree(&popup.surface, (0, 0)).size.to_f64();
                    let drawn = Size::from((size.w * sx, size.h * sy));
                    let to = placed(caret, drawn, screen);
                    let at = Point::<f64, Logical>::from((
                        (to.x - anchor.corner.x) / sx,
                        (to.y - anchor.corner.y) / sy,
                    ))
                    .to_i32_round();
                    let relative = Rectangle::new(anchor.caret.loc - at, anchor.caret.size);
                    if popup.told != Some(relative) {
                        popup.told = Some(relative);
                        popup.object.text_input_rectangle(
                            relative.loc.x,
                            relative.loc.y,
                            relative.size.w,
                            relative.size.h,
                        );
                    }
                    popups.push((popup.surface.clone(), at));
                }
                if !popups.is_empty() {
                    shown = Some(Shown {
                        root: anchor.root,
                        output: on.name(),
                        popups,
                    });
                    output = Some(on);
                }
            }
        }
        if self.input_methods.shown == shown {
            return;
        }
        if let Some(old) = self.input_methods.shown.take()
            && old.root.is_alive()
        {
            Slot::set(&old.root, Vec::new());
        }
        if let (Some(shown), Some(output)) = (shown.as_ref(), output) {
            Slot::set(&shown.root, shown.popups.clone());
            let scale = output.current_scale().fractional_scale();
            for (surface, _) in &shown.popups {
                output.enter(surface);
                with_states(surface, |states| {
                    with_fractional_scale(states, |fractional| {
                        fractional.set_preferred_scale(scale);
                    });
                });
            }
        }
        self.input_methods.shown = shown;
        self.redraw = true;
    }

    /// Whether the pointer or a finger at `location` is on an input method's
    /// popup, which is then nobody else's: no chrome, no window's focus.
    pub(crate) fn over_input_popup(&self, location: Point<f64, Logical>) -> bool {
        self.input_methods.shown.is_some()
            && self
                .surface_under(location)
                .is_some_and(|(mut surface, _)| {
                    while let Some(parent) = get_parent(&surface) {
                        surface = parent;
                    }
                    get_role(&surface) == Some(POPUP_ROLE)
                })
    }

    /// Whether a key that would go to an application goes to the input
    /// method's grab instead: only while it is active in a field, and never a
    /// secret one. With no field there is nothing it composes into, and no
    /// saying whether what is typed is a password.
    pub(crate) fn method_takes_keys(&self) -> bool {
        self.method_grabs() && self.input_methods.told.is_some() && !self.text_inputs.secret()
    }

    /// Whether there is a grab that may be sent anything: what the release of
    /// a key it was given asks, though its field has gone since.
    pub(crate) fn method_grabs(&self) -> bool {
        self.method_usable()
            && self.first_seat_acts()
            && self
                .input_methods
                .method
                .as_ref()
                .is_some_and(|method| method.grab.is_some())
    }

    /// Remember a press that goes to the grab.
    pub(crate) fn method_pressed(&mut self, code: Keycode) {
        self.input_methods.keys.insert(code.raw());
    }

    /// Whether the press of this key went to the grab, asked as it comes up.
    pub(crate) fn method_released(&mut self, code: Keycode) -> bool {
        self.input_methods.keys.remove(&code.raw())
    }

    /// One key, to the grab.
    pub(crate) fn send_method_key(
        &mut self,
        code: Keycode,
        state: KeyState,
        serial: Serial,
        time: u32,
    ) {
        self.tell_grab_keymap();
        let Some(grab) = self
            .input_methods
            .method
            .as_ref()
            .and_then(|method| method.grab.as_ref())
        else {
            return;
        };
        let state = match state {
            KeyState::Pressed => wl_keyboard::KeyState::Pressed,
            KeyState::Released => wl_keyboard::KeyState::Released,
        };
        grab.object
            .key(serial.into(), time, code.raw().saturating_sub(8), state);
    }

    /// Send the grab the seat's keymap, if it is not the one it has.
    #[expect(unsafe_code, reason = "reading smithay's xkb keymap")]
    fn tell_grab_keymap(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        if self
            .input_methods
            .method
            .as_ref()
            .is_none_or(|method| method.grab.is_none())
        {
            return;
        }
        let keymap = keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().lock().ok()?;
            // SAFETY: the keymap is cloned, which takes a reference of its
            // own, under the lock, on the one thread that uses it.
            Some(unsafe { xkb.keymap() }.clone())
        });
        let (Some(keymap), Some(grab)) = (
            keymap,
            self.input_methods
                .method
                .as_mut()
                .and_then(|method| method.grab.as_mut()),
        ) else {
            return;
        };
        if grab
            .keymap
            .as_ref()
            .is_some_and(|sent| sent.get_raw_ptr() == keymap.get_raw_ptr())
        {
            return;
        }
        let object = &grab.object;
        if let Err(err) = KeymapFile::new(&keymap).with_fd(false, |fd, size| {
            object.keymap(
                wl_keyboard::KeymapFormat::XkbV1,
                fd,
                u32::try_from(size).unwrap_or(u32::MAX),
            );
        }) {
            tracing::warn!(?err, "could not send the input method the keymap");
        }
        grab.keymap = Some(keymap);
        grab.modifiers = None;
    }

    /// Send the grab the modifiers, if they changed. After a key, as a
    /// keyboard does.
    pub(crate) fn tell_grab_modifiers(&mut self) {
        if !self.method_takes_keys() {
            return;
        }
        self.tell_grab_keymap();
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let held = keyboard.modifier_state().serialized;
        let held = (
            held.depressed,
            held.latched,
            held.locked,
            held.layout_effective,
        );
        if let Some(grab) = self
            .input_methods
            .method
            .as_mut()
            .and_then(|method| method.grab.as_mut())
            && grab.modifiers != Some(held)
        {
            grab.modifiers = Some(held);
            let serial = SERIAL_COUNTER.next_serial();
            grab.object
                .modifiers(serial.into(), held.0, held.1, held.2, held.3);
        }
    }

    /// Whether `keyboard`, a virtual keyboard's object, is the input method
    /// handing back the keys it was given. What it sends is not the seat's
    /// typing: it reaches the application and goes no further.
    pub(crate) fn forwards_keys(&self, keyboard: &impl Resource) -> bool {
        self.input_methods.method.as_ref().is_some_and(|method| {
            method.grabbed && method.object.id().same_client_as(&keyboard.id())
        })
    }

    /// The keyboards of the application that has the keyboard, for the input
    /// method to hand a key back to. None behind the lock.
    fn focused_keyboards(&self) -> Vec<wl_keyboard::WlKeyboard> {
        // Asked of a dying input method's keys too, so not of whether there
        // is one: only `forwards_keys` leads here while it is alive.
        if self.lock.is_some() || !self.seats.lets_programs(None) {
            return Vec::new();
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return Vec::new();
        };
        let Some(client) = keyboard
            .current_focus()
            .and_then(|focus| self.display_handle.get_client(focus.id()).ok())
        else {
            return Vec::new();
        };
        keyboard.client_keyboards(&client).collect()
    }

    /// A key the input method hands back, by its evdev code.
    pub(crate) fn forward_key(&mut self, key: u32, state: wl_keyboard::KeyState, time: u32) {
        let keyboards = self.focused_keyboards();
        let serial = SERIAL_COUNTER.next_serial();
        for keyboard in &keyboards {
            keyboard.key(serial.into(), time, key, state);
        }
        if !keyboards.is_empty()
            && let Some(focus) = self
                .seat
                .get_keyboard()
                .and_then(|keyboard| keyboard.current_focus())
        {
            self.note_hand(
                Some(&focus),
                serial,
                state == wl_keyboard::KeyState::Pressed,
            );
        }
    }

    /// The modifiers the input method hands back.
    pub(crate) fn forward_modifiers(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let serial = SERIAL_COUNTER.next_serial();
        for keyboard in self.focused_keyboards() {
            keyboard.modifiers(serial.into(), depressed, latched, locked, group);
        }
    }

    /// The input method has gone: its popups with it, its grab, and any
    /// preedit it left in the field.
    fn input_method_gone(&mut self) {
        let active = self.input_methods.told.take().is_some();
        self.input_methods.method = None;
        if active {
            // A `done` with no preedit takes the preedit away.
            self.text_inputs.edit(Edit::default());
        }
        self.settle_input_popup();
        self.give_back_modifiers();
    }

    /// The application with the keyboard is told the seat's modifiers again,
    /// after the input method has said its own.
    fn give_back_modifiers(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let held = keyboard.modifier_state().serialized;
        let Some(client) = keyboard
            .current_focus()
            .and_then(|focus| self.display_handle.get_client(focus.id()).ok())
        else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();
        for each in keyboard.client_keyboards(&client) {
            each.modifiers(
                serial.into(),
                held.depressed,
                held.latched,
                held.locked,
                held.layout_effective,
            );
        }
    }
}

impl GlobalDispatch<ZwpInputMethodManagerV2, Offered> for Solium {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpInputMethodManagerV2>,
        _offered: &Offered,
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(_client: Client, offered: &Offered) -> bool {
        offered.0.load(Ordering::Relaxed)
    }
}

impl Dispatch<ZwpInputMethodManagerV2, ()> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        _manager: &ZwpInputMethodManagerV2,
        request: manager::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager::Request::GetInputMethod { seat, input_method } = request else {
            return;
        };
        let object = data_init.init(input_method, ());
        let first = smithay::input::Seat::<Self>::from_resource(&seat)
            .is_some_and(|seat| state.first_seat_acts() && seat == state.seat);
        if !first || state.input_methods.method.is_some() || !state.seats.lets_programs(None) {
            object.unavailable();
            return;
        }
        state.input_methods.method = Some(Method {
            object,
            pending: Edit::default(),
            popups: Vec::new(),
            grab: None,
            grabbed: false,
        });
        // A field enabled before it arrived is active at once.
        state.input_methods.told = None;
        state.settle_input_method();
    }
}

impl Dispatch<ZwpInputMethodV2, ()> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        object: &ZwpInputMethodV2,
        request: method::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            method::Request::CommitString { text } => {
                if let Some(method) = state.input_methods.current(object) {
                    method.pending.commit = Some(text);
                }
            }
            method::Request::SetPreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                if let Some(method) = state.input_methods.current(object) {
                    method.pending.preedit = Some((text, cursor_begin, cursor_end));
                }
            }
            method::Request::DeleteSurroundingText {
                before_length,
                after_length,
            } => {
                if let Some(method) = state.input_methods.current(object) {
                    method.pending.delete = Some((before_length, after_length));
                }
            }
            // The serial says which state it had seen; the protocol has its
            // changes applied either way.
            method::Request::Commit { .. } => {
                let active = state.method_usable() && state.input_methods.told.is_some();
                let Some(method) = state.input_methods.current(object) else {
                    return;
                };
                let edit = std::mem::take(&mut method.pending);
                if active {
                    state.text_inputs.edit(edit);
                }
            }
            method::Request::GetInputPopupSurface { id, surface } => {
                let popup = data_init.init(id, surface.clone());
                if compositor::give_role(&surface, POPUP_ROLE).is_err()
                    && get_role(&surface) != Some(POPUP_ROLE)
                {
                    object.post_error(0_u32, "the surface has another role");
                    return;
                }
                if let Some(method) = state.input_methods.current(object) {
                    method.popups.push(Popup {
                        object: popup,
                        surface,
                        told: None,
                    });
                    state.settle_input_popup();
                }
            }
            method::Request::GrabKeyboard { keyboard } => {
                let grab = data_init.init(keyboard, ());
                let locked = state.lock.is_some();
                let repeat = (state.keyboard.repeat_rate, state.keyboard.repeat_delay);
                let Some(method) = state.input_methods.current(object) else {
                    return;
                };
                grab.repeat_info(repeat.0, repeat.1);
                method.grabbed = true;
                method.grab = Some(Grab {
                    object: grab,
                    keymap: None,
                    modifiers: None,
                });
                state.tell_grab_keymap();
                if !locked {
                    state.tell_grab_modifiers();
                }
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _client: ClientId, object: &ZwpInputMethodV2, (): &()) {
        if state.input_methods.current(object).is_some() {
            state.input_method_gone();
        }
    }
}

impl Dispatch<ZwpInputPopupSurfaceV2, WlSurface> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _popup: &ZwpInputPopupSurfaceV2,
        _request: popup_events::Request,
        _surface: &WlSurface,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(
        state: &mut Self,
        _client: ClientId,
        object: &ZwpInputPopupSurfaceV2,
        _surface: &WlSurface,
    ) {
        if let Some(method) = state.input_methods.method.as_mut() {
            method.popups.retain(|popup| popup.object != *object);
            state.settle_input_popup();
        }
    }
}

impl Dispatch<ZwpInputMethodKeyboardGrabV2, ()> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _grab: &ZwpInputMethodKeyboardGrabV2,
        _request: grab_events::Request,
        (): &(),
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(
        state: &mut Self,
        _client: ClientId,
        object: &ZwpInputMethodKeyboardGrabV2,
        (): &(),
    ) {
        if let Some(method) = state.input_methods.method.as_mut()
            && method
                .grab
                .as_ref()
                .is_some_and(|grab| grab.object == *object)
        {
            method.grab = None;
            state.give_back_modifiers();
        }
    }
}

#[cfg(test)]
mod tests;
