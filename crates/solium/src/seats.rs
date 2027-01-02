//! More than one person at one machine (`seats`): a seat of its own for each,
//! with its own pointer, keyboard and focus, beside the session's first.
//!
//! What a hand does is one thing in the whole compositor: a press, a key, a
//! binding, a window dragged or a scene's button all read and write the seat
//! and the fields beside it. None of that is written twice here. Each other
//! seat keeps the same fields in its [`Hands`], and while it acts they change
//! places with the session's ([`Solium::on_seat`]): the code that answers the
//! first person's press is what answers the second's. Changing places twice is
//! where it was, so one seat may act inside what another does.
//!
//! What is the session's stays the session's: the windows and where they are,
//! the order they are in, the layout, the clipboard's contents and the lock.
//! While the session is locked only the first seat is heard, and the others
//! hold nothing (`state::tests::real_client::lock_focus::seats::another_seat_holds_nothing_under_the_lock`).

use smithay::input::{Seat, pointer::CursorImageStatus};
use smithay::utils::{Logical, Point, SERIAL_COUNTER};

use crate::cursor::theme;
use crate::input::devices::{DeviceInfo, DeviceMatch};
use crate::state::Solium;

/// What `seats` says of one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Declared {
    /// What clients know it by, as `wl_seat.name`.
    pub(crate) name: String,
    /// The devices that are its own. One that no seat names is the first's.
    pub(crate) devices: Vec<DeviceMatch>,
    /// Its pointer's theme, size and scene: what is left out is the
    /// session's own.
    pub(crate) cursor: theme::Configured,
    /// Whether its keys run the configuration's bindings.
    pub(crate) bindings: bool,
    /// Whether a program may move it, through the virtual pointer and
    /// keyboard protocols.
    pub(crate) programs: bool,
}

macro_rules! hands {
    ($($(#[$doc:meta])* $field:ident: $kind:ty = $new:expr),+ $(,)?) => {
        /// Everything one person's hands are in the middle of: the fields of
        /// [`Solium`] of the same names.
        #[derive(Debug)]
        pub(crate) struct Hands {
            pub(crate) seat: Seat<Solium>,
            $($(#[$doc])* pub(crate) $field: $kind,)+
        }

        impl Hands {
            fn new(seat: Seat<Solium>) -> Self {
                Self { seat, $($field: $new,)+ }
            }

            /// These hands the session's, and the session's these.
            fn change_places(&mut self, state: &mut Solium) {
                std::mem::swap(&mut self.seat, &mut state.seat);
                $(std::mem::swap(&mut self.$field, &mut state.$field);)+
            }
        }
    };
}

hands! {
    popup_grab: Option<smithay::desktop::PopupGrab<Solium>> = None,
    keyboard: crate::keymap::State = crate::keymap::State::initial(),
    compose: crate::compose::Compose = crate::compose::Compose::default(),
    script_grab: bool = false,
    keys_forwarded: std::collections::HashSet<u32> = std::collections::HashSet::new(),
    refocus_on_release: bool = false,
    hovered_frame: Option<crate::pane::PaneId> = None,
    pointer_buttons: u32 = 0,
    buttons_down: std::collections::HashSet<u32> = std::collections::HashSet::new(),
    last_press: Option<crate::input::operation::Press> = None,
    buttons_bound: std::collections::HashMap<u32, String> = std::collections::HashMap::new(),
    keys_bound: std::collections::HashMap<u32, String> = std::collections::HashMap::new(),
    operation: Option<crate::input::operation::Operation> = None,
    pointer_told: Vec<crate::input::operation::Told> = Vec::new(),
    pointer_seen: crate::input::operation::Seen = crate::input::operation::Seen::default(),
    scene_press: Option<crate::state::ScenePress> = None,
    scene_hovered: Option<(crate::scripted::SurfaceId, smithay::output::Output)> = None,
    scene_hover_seen: Option<(crate::scripted::SurfaceId, smithay::output::Output)> = None,
    hosted_grab: Option<crate::state::HostedGrab> = None,
    swallowed: std::collections::HashSet<u32> = std::collections::HashSet::new(),
    hosted_keyboard: Option<crate::state::HostedKeyboard> = None,
    layer_keyboard: Option<crate::focus::LayerKeyboard> = None,
    layer_keyboard_focus: Option<crate::focus::LayerKeyboardFocus> = None,
    keys_to_scene: std::collections::HashSet<u32> = std::collections::HashSet::new(),
    scene_repeat: Option<crate::state::SceneRepeat> = None,
    held_binding: Option<crate::state::HeldBinding> = None,
    constraint_hint: Option<Point<f64, Logical>> = None,
    pointer_released:
        Option<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface> = None,
    pointer: crate::cursor::Pointer = crate::cursor::Pointer::default(),
    flight: Option<crate::cursor::flight::Flight> = None,
    warp_asked: Option<crate::script::Warp> = None,
    pressing: bool = false,
    warp_after_press: Option<crate::script::Warp> = None,
    followed: Option<(
        smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        Point<f64, Logical>,
    )> = None,
    keyboard_left: Option<(
        crate::pane::PaneId,
        smithay::utils::Rectangle<i32, Logical>,
    )> = None,
    activated: crate::state::Activated = crate::state::Activated::default(),
}

/// What `seats` says.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Asked {
    /// Whether a program may move the first person's own pointer and keyboard.
    pub(crate) programs: bool,
    pub(crate) others: Vec<Declared>,
}

/// A seat beside the session's first.
#[derive(Debug)]
struct Other {
    declared: Declared,
    hands: Hands,
    /// Whose hands those are now: its own, or those of whoever acted when it
    /// began to.
    whose: Option<String>,
    /// Whether it has been moved since it was made: a pointer nobody has
    /// moved is not drawn.
    moved: bool,
}

/// The seats beside the first, and which one is acting.
#[derive(Debug, Default)]
pub(crate) struct Seats {
    others: Vec<Other>,
    /// Who acts, by name; none, the session's first.
    acting: Option<String>,
    /// Whether a program may move the first.
    first_for_programs: bool,
    /// Whether what is happening is a program's doing, and nobody's hand.
    pub(crate) program: bool,
    /// The session's pointer as configured, for what a seat's leaves out.
    cursor: theme::Configured,
    /// The seats asked for while another than the first acted, for when it
    /// has finished.
    wanted: Option<Asked>,
    /// The windows opened for what a seat other than the first launched, until
    /// their applications arrive.
    launched: std::collections::HashMap<crate::pane::PaneId, String>,
    /// The programs that move a seat other than the first now, by process:
    /// one for each pointer and keyboard of theirs.
    moving: Vec<(u32, String)>,
    /// Whether the protocols a program moves a seat through are offered.
    pub(crate) offered: crate::programs::Offered,
}

impl Seats {
    pub(crate) fn new(display: &smithay::reexports::wayland_server::DisplayHandle) -> Self {
        Self {
            offered: crate::programs::offer(display),
            ..Self::default()
        }
    }

    /// Whose device this is; none, the first's.
    /// `tests::a_device_belongs_to_the_seat_that_names_it`.
    pub(crate) fn owner(&self, device: &DeviceInfo) -> Option<usize> {
        owner(self.others.iter().map(|other| &other.declared), device)
    }

    /// Whether there are any.
    pub(crate) fn is_empty(&self) -> bool {
        self.others.is_empty()
    }

    /// Who acts, when it is not the first.
    fn acting(&self) -> Option<&Declared> {
        let at = self.named(self.acting.as_deref()?)?;
        self.others.get(at).map(|other| &other.declared)
    }

    /// Where the seat with this name is.
    pub(crate) fn named(&self, name: &str) -> Option<usize> {
        self.others
            .iter()
            .position(|other| other.declared.name == name)
    }

    /// Whether what acts runs the configuration's bindings.
    pub(crate) fn binds(&self) -> bool {
        self.acting().is_none_or(|seat| seat.bindings)
    }

    /// Whether a program may move this seat; none is the first.
    pub(crate) fn lets_programs(&self, name: Option<&str>) -> bool {
        match name {
            None => self.first_for_programs,
            Some(name) => self
                .others
                .iter()
                .any(|other| other.declared.name == name && other.declared.programs),
        }
    }

    /// The seat a program that names `named` moves: that one if it may, and
    /// otherwise the first it may.
    pub(crate) fn for_programs(
        &self,
        named: Option<&Seat<Solium>>,
        first: &Seat<Solium>,
    ) -> Option<Option<String>> {
        let may = || self.others.iter().filter(|other| other.declared.programs);
        if let Some(named) = named {
            if let Some(other) = may().find(|other| other.hands.seat == *named) {
                return Some(Some(other.declared.name.clone()));
            }
            if self.first_for_programs && named == first {
                return Some(None);
            }
        }
        may()
            .next()
            .map(|other| Some(other.declared.name.clone()))
            .or_else(|| self.first_for_programs.then_some(None))
    }

    /// Whether the seat at `at` has this key or button down: its release is
    /// that seat's, whoever presses what now.
    pub(crate) fn holds(&self, at: usize, down: crate::input::Down) -> bool {
        self.others
            .get(at)
            .is_some_and(|other| down.held_by(&other.hands.seat, &other.hands.buttons_down))
    }

    /// The session's pointer is configured as this now, and every seat's with
    /// it for what it leaves out.
    pub(crate) fn cursor_configured(&mut self, cursor: &theme::Configured) {
        self.cursor = cursor.clone();
        let environment = theme::Environment::read();
        for other in &mut self.others {
            let cursor = of_its_own(&other.declared.cursor, &self.cursor);
            other.hands.pointer.configure(&cursor, &environment);
        }
    }

    /// Whether another seat's window is this one: it stays activated as the
    /// one that acts goes to another.
    pub(crate) fn also_on(&self, toplevel: &smithay::wayland::shell::xdg::ToplevelSurface) -> bool {
        self.others
            .iter()
            .any(|other| other.hands.activated.is(toplevel))
    }

    /// Whether anything of theirs asks for the next pass.
    pub(crate) fn busy(&self) -> bool {
        self.others.iter().any(|other| {
            other.hands.scene_repeat.is_some()
                || other.hands.held_binding.is_some()
                || other.hands.flight.is_some()
        })
    }
}

/// A seat's pointer: what it says, and the session's for the rest.
/// `tests::a_pointer_is_the_sessions_in_what_it_leaves_out`.
fn of_its_own(own: &theme::Configured, session: &theme::Configured) -> theme::Configured {
    theme::Configured {
        theme: own.theme.clone().or_else(|| session.theme.clone()),
        size: own.size.or(session.size),
        // A theme of its own is that theme's picture, and not the scene the
        // session draws instead of one.
        scene: own
            .scene
            .clone()
            .or_else(|| session.scene.clone().filter(|_| own.theme.is_none())),
        hide_on_touch: own.hide_on_touch.or(session.hide_on_touch),
    }
}

/// The first of `seats` that names `device`.
fn owner<'a>(seats: impl Iterator<Item = &'a Declared>, device: &DeviceInfo) -> Option<usize> {
    seats
        .enumerate()
        .find(|(_, seat)| seat.devices.iter().any(|each| each.matches(device)))
        .map(|(at, _)| at)
}

impl Solium {
    /// `run` with the seat at `at` acting in place of the one that is now.
    /// `state::tests::real_client::lock_focus::seats::two_people_type_into_two_windows`.
    pub(crate) fn as_seat<T>(&mut self, at: usize, run: impl FnOnce(&mut Self) -> T) -> Option<T> {
        if at >= self.seats.others.len() {
            return None;
        }
        self.change_places(at);
        let said = run(self);
        self.change_places(at);
        Some(said)
    }

    /// The seat at `at` and the one acting, each in the other's place.
    fn change_places(&mut self, at: usize) {
        let mut seats = std::mem::take(&mut self.seats);
        if let Some(other) = seats.others.get_mut(at) {
            other.hands.change_places(self);
            std::mem::swap(&mut other.whose, &mut seats.acting);
        }
        self.seats = seats;
    }

    /// `run` with `seat` acting, which it may be already: what a client's
    /// request names a seat for.
    pub(crate) fn on_seat<T>(
        &mut self,
        seat: &Seat<Self>,
        run: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        if self.seat == *seat {
            return Some(run(self));
        }
        // Whoever acts now has left the one it changed places with here.
        let at = self
            .seats
            .others
            .iter()
            .position(|other| other.hands.seat == *seat)?;
        self.as_seat(at, run)
    }

    /// Whether the session's first seat is the one acting.
    pub(crate) fn first_seat_acts(&self) -> bool {
        self.seats.acting.is_none()
    }

    /// `run` for every seat but the one acting, each acting in turn.
    pub(crate) fn each_other_seat(&mut self, mut run: impl FnMut(&mut Self)) {
        for at in 0..self.seats.others.len() {
            self.as_seat(at, &mut run);
        }
    }

    /// The seats the configuration asks for: one it still names keeps its
    /// hands, a new one is made, and one it no longer names is gone.
    /// `state::tests::real_client::lock_focus::seats::a_seat_is_kept_by_its_name`.
    pub(crate) fn declare_seats(&mut self, asked: Asked) {
        // A reload another person's key asked for: once their key is done.
        if !self.first_seat_acts() {
            self.seats.wanted = Some(asked);
            self.redraw = true;
            return;
        }
        self.seats.first_for_programs = asked.programs;
        self.seats
            .offered
            .set(asked.programs || asked.others.iter().any(|seat| seat.programs));
        let unchanged = self
            .seats
            .others
            .iter()
            .map(|other| &other.declared)
            .eq(&asked.others);
        if unchanged {
            return;
        }
        let mut held = std::mem::take(&mut self.seats.others);
        for seat in asked.others {
            let kept = held
                .iter()
                .position(|other| other.declared.name == seat.name)
                .map(|at| held.swap_remove(at));
            let mut other = kept.unwrap_or_else(|| self.new_seat(&seat.name));
            other.hands.pointer.configure(
                &of_its_own(&seat.cursor, &self.seats.cursor),
                &theme::Environment::read(),
            );
            other.declared = seat;
            self.seats.others.push(other);
        }
        for other in held {
            self.retire_seat(other);
        }
        // Which pointer devices are the first seat's may have changed.
        self.pointer_devices_changed();
        self.redraw = true;
    }

    fn new_seat(&mut self, name: &str) -> Other {
        let mut seat = self.seat_state.new_wl_seat(&self.display_handle, name);
        let keymap = self.keymap.clone().unwrap_or_default();
        let (rate, delay) = (self.keyboard.repeat_rate, self.keyboard.repeat_delay);
        if let Err(err) = seat.add_keyboard(keymap.config(), delay, rate) {
            tracing::error!(?err, seat = name, "that seat has no keyboard");
        }
        let pointer = seat.add_pointer();
        // Where the first one is, so it comes on a monitor somebody looks at.
        if let Some(at) = self
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
        {
            pointer.set_location(at);
        }
        let mut hands = Hands::new(seat);
        hands.keyboard = self.keyboard.clone();
        tracing::info!(seat = name, "a seat of its own");
        Other {
            declared: Declared {
                name: name.to_owned(),
                devices: Vec::new(),
                cursor: theme::Configured::default(),
                bindings: true,
                programs: false,
            },
            hands,
            whose: Some(name.to_owned()),
            moved: false,
        }
    }

    /// The seat acting launched what this window waits for.
    pub(crate) fn launched_by_seat(&mut self, pane: crate::pane::PaneId) {
        if let Some(name) = self.seats.acting.clone() {
            self.seats.launched.insert(pane, name);
        }
    }

    /// A program has a pointer or a keyboard of a seat's, or has it no more.
    pub(crate) fn program_moves(&mut self, pid: u32, name: &str, on: bool) {
        let moving = &mut self.seats.moving;
        if on {
            moving.push((pid, name.to_owned()));
        } else if let Some(at) = moving
            .iter()
            .position(|(each, seat)| *each == pid && seat == name)
        {
            moving.swap_remove(at);
        }
    }

    /// Which seat other than the first launched a window: the one whose
    /// binding did, or the one moved by the program it was started from.
    fn launcher(&self, pane: crate::pane::PaneId) -> Option<usize> {
        if let Some(name) = self.seats.launched.get(&pane) {
            return self.seats.named(name);
        }
        if self.seats.moving.is_empty() {
            return None;
        }
        let pid = self.client_pid(self.panes.get(pane)?.client()?)?;
        crate::state::ancestry(pid).into_iter().find_map(|pid| {
            let (_, name) = self.seats.moving.iter().find(|(each, _)| *each == pid)?;
            self.seats.named(name)
        })
    }

    /// `run` as the seat that launched what has arrived in this window: what
    /// a person opens is theirs to type into, and what an agent starts is the
    /// agent's.
    /// `state::tests::real_client::lock_focus::seats::a_window_a_person_launched_is_given_their_keyboard`,
    /// `state::tests::real_client::lock_focus::seats::a_window_a_program_started_is_its_seats`.
    pub(crate) fn as_launcher<T>(
        &mut self,
        pane: crate::pane::PaneId,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let at = self
            .first_seat_acts()
            .then(|| self.launcher(pane))
            .flatten();
        let Some(at) = at else {
            return run(self);
        };
        self.change_places(at);
        let said = run(self);
        self.change_places(at);
        said
    }

    /// Window `id` activated for `seat`, when that is not the first: false
    /// leaves it to the window manager, as it is for the first.
    pub(crate) fn activated_by_another(&mut self, seat: &Seat<Self>, id: u64) -> bool {
        if self.seat == *seat || self.lock.is_some() {
            return false;
        }
        let Some(window) = self.window_by_id(id) else {
            return false;
        };
        self.on_seat(seat, |state| {
            let serial = SERIAL_COUNTER.next_serial();
            state.focus_window(&window, serial, crate::script::FocusSource::Script);
        })
        .is_some()
    }

    /// Let a seat go, and everything it holds first.
    fn retire_seat(&mut self, other: Other) {
        let seat = other.hands.seat.clone();
        self.seats.others.push(other);
        let at = self.seats.others.len() - 1;
        self.as_seat(at, Self::let_go_of_everything);
        self.seats.others.pop();
        if let Some(global) = seat.global() {
            self.display_handle.remove_global::<Self>(global);
        }
    }

    /// The acting seat's grabs, its keyboard and its pointer's window, let go.
    fn let_go_of_everything(&mut self) {
        self.release_grabs();
        self.end_keyboard_hold(false);
        self.held_binding = None;
        self.scene_repeat = None;
        self.give_keyboard(None, SERIAL_COUNTER.next_serial());
        self.settle_activated();
        self.pointer.show(CursorImageStatus::default_named());
    }

    /// The session has locked: the other seats hold nothing until it is over.
    pub(crate) fn quiet_other_seats(&mut self) {
        self.each_other_seat(Self::let_go_of_everything);
    }

    /// Once a loop, what each other seat's hands are in the middle of.
    pub(crate) fn settle_other_seats(&mut self, now: std::time::Duration) {
        if let Some(asked) = self.seats.wanted.take() {
            self.declare_seats(asked);
        }
        if self.seats.is_empty() {
            return;
        }
        if !self.seats.launched.is_empty() {
            let panes = &self.panes;
            self.seats
                .launched
                .retain(|pane, _| panes.get(*pane).is_some_and(|pane| pane.is_loading()));
        }
        self.each_other_seat(|state| {
            state.repeat_scene_key(now);
            state.repeat_binding(now);
            state.settle_activated();
        });
    }

    /// An event from the seat at `at`, which moved it.
    pub(crate) fn seat_moved(&mut self, at: usize) {
        if let Some(other) = self.seats.others.get_mut(at) {
            other.moved = true;
        }
    }

    /// The seats whose pointers are drawn: the ones somebody has moved.
    pub(crate) fn pointers_of_others(&self) -> Vec<usize> {
        if self.lock.is_some() {
            return Vec::new();
        }
        self.seats
            .others
            .iter()
            .enumerate()
            .filter(|(_, other)| other.moved)
            .map(|(at, _)| at)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, vendor: u32) -> DeviceInfo {
        DeviceInfo {
            id: name.to_owned(),
            name: name.to_owned(),
            kind: crate::input::devices::DeviceKind::Mouse,
            vendor: Some(vendor),
            product: Some(1),
            output: None,
        }
    }

    fn seat(name: &str, devices: &[&str]) -> Declared {
        Declared {
            name: name.to_owned(),
            devices: devices
                .iter()
                .map(|name| DeviceMatch {
                    name_contains: Some((*name).to_owned()),
                    vendor: None,
                    product: None,
                })
                .collect(),
            cursor: theme::Configured::default(),
            bindings: true,
            programs: false,
        }
    }

    #[test]
    fn a_pointer_is_the_sessions_in_what_it_leaves_out() {
        let session = theme::Configured {
            theme: Some("plain".to_owned()),
            size: Some(24),
            scene: Some("glass.qml".to_owned()),
            hide_on_touch: Some(false),
        };
        let bigger = theme::Configured {
            size: Some(48),
            ..theme::Configured::default()
        };
        assert_eq!(
            of_its_own(&bigger, &session),
            theme::Configured {
                size: Some(48),
                ..session.clone()
            }
        );
        let red = theme::Configured {
            theme: Some("red".to_owned()),
            ..theme::Configured::default()
        };
        let drawn = of_its_own(&red, &session);
        assert_eq!(drawn.scene, None, "a theme of its own is not hidden by it");
        assert_eq!(drawn.size, Some(24));
    }

    #[test]
    fn a_device_belongs_to_the_seat_that_names_it() {
        let seats = [seat("one", &["trackball"]), seat("two", &["k380", "ball"])];
        let of = |name: &str| owner(seats.iter(), &device(name, 1));
        assert_eq!(of("Kensington Trackball"), Some(0), "the first that does");
        assert_eq!(of("Logitech K380"), Some(1));
        assert_eq!(of("Logitech G502"), None, "nobody's is the first seat's");
    }
}
