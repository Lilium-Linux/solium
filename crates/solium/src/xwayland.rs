//! Running X11 clients, through XWayland.
//!
//! An X11 client cannot talk Wayland, so XWayland talks it on their behalf:
//! it is one Wayland client that happens to contain many X11 ones. In exchange
//! the compositor has to be their window manager, which is a second, older
//! protocol with its own ideas -- windows place themselves, ask to be resized
//! by the pointer, and expect a manager to be listening.
//!
//! What that buys is most of the software people actually run. Wayland-native
//! clients worked here already; Steam, glxgears, and anything Electron that
//! has not been told to prefer Wayland do not exist without this.
//!
//! The X11 surfaces are put in the same `Space` as everything else and go
//! through the same show path, so the layout scripts, the presentation
//! transform, and the deforms apply to them without knowing what they are.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    desktop::Window,
    reexports::{
        calloop::{
            LoopHandle,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::{DisplayHandle, protocol::wl_surface::WlSurface},
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{
        seat::WaylandFocus,
        selection::SelectionTarget,
        xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
        xwm::{Reorder, WmWindowProperty, WmWindowType, XwmId},
    },
};

use crate::{pane::Pane, state::Solium};

mod focus;

/// XWayland's window manager, smithay's, and the connection of ours that keeps
/// the X server's input focus on the X11 window with the keyboard (#399; see
/// `focus`).
#[derive(Debug)]
pub(crate) struct Xwm {
    pub(crate) wm: X11Wm,
    focus: Option<focus::Focus>,
}

impl Xwm {
    /// `wm` managing XWayland on display `display`.
    fn new(wm: X11Wm, display: u32) -> Self {
        Self {
            wm,
            focus: focus::Focus::start(display),
        }
    }
}

/// Whether a window of this type places itself, the way override-redirect does.
///
/// Issue #104: Steam's top-bar dropdowns opened away from the button that
/// spawned them, and its context menus did not work at all.
/// `grep -c WmWindowType crates/solium/src/` answered 0 -- nothing here had
/// ever read `_NET_WM_WINDOW_TYPE`. A menu that sets the override-redirect
/// flag reaches `mapped_override_redirect_window` and has been handled since
/// #100; a menu that merely *says* it is a menu arrives through
/// `map_window_request` looking exactly like an application window, and was
/// tiled, decorated and moved by the layout.
///
/// The six kinds named here have no life outside the moment: they are opened
/// under the pointer, at a position their client worked out from a widget it
/// can see and we cannot, and they are gone on the next click. There is
/// nothing for a layout to do with one but get it wrong.
///
/// `Dialog` and `Utility` are deliberately absent. They look like they belong
/// -- they do float above their parent -- but what they want is
/// floating-*and-decorated*, and this path offers neither:
/// `take_unmanaged_pane` makes the pane bare, so a "Save as..." box would lose
/// its titlebar, and nothing would ever place it but X's own idea of where it
/// goes. That is issue #72's shape, not this one's, so both stay on the
/// normal path.
///
/// `None` is an ordinary window, and that is not a guess: EWMH says a window
/// with no `_NET_WM_WINDOW_TYPE` is to be treated as `Normal`, and every X11
/// client old enough not to set the property is relying on it.
///
/// **Three of these six are judgement calls, and the list is not as uniform as
/// it looks.** `DropdownMenu`, `PopupMenu` and `Tooltip` are the ones EWMH
/// itself describes as typically override-redirect, so they are safe.
///
/// `Menu` is the awkward one. EWMH names it alongside `Toolbar` for *torn-off*
/// menus -- a menu the user has pinned into a window of its own -- and
/// `Toolbar` is deliberately NOT in this list for that reason. A torn-off menu
/// classified here maps bare, with nothing that will ever place or move it.
/// It is included anyway because the bug being fixed is Steam's dropdowns, a
/// torn-off menu is a Motif-and-Tk-era shape that almost nothing ships in
/// 2026, and a dropdown landing in the tiling layout is a much worse day than
/// a torn-off menu landing where its client put it. If a real torn-off menu
/// turns up misplaced, this is the line to revisit first.
///
/// `Notification` and `Splash` are in for placement but their lifetime is not
/// the "gone on the next click" of a menu; a splash whose client expects the
/// window manager to centre it will now stay wherever it asked, which for a
/// client that asks for (0, 0) means the corner.
const fn places_itself(kind: Option<WmWindowType>) -> bool {
    matches!(
        kind,
        Some(
            WmWindowType::DropdownMenu
                | WmWindowType::Menu
                | WmWindowType::PopupMenu
                | WmWindowType::Tooltip
                | WmWindowType::Notification
                | WmWindowType::Splash
        )
    )
}

/// Whether a window of this type is a dialog: laid out by us, but over its
/// parent rather than in the arrangement.
///
/// This is the other half of the promise `places_itself` wrote down and did not
/// keep. #104 left `Dialog` on the normal path on the grounds that what a
/// "Save as..." box wants is floating-*and-decorated*, which the unmanaged path
/// cannot give it, and said that was issue #72's shape. This is #72, and this
/// is that branch: separate from the menu list rather than an addition to it,
/// because the two answers differ in every way that matters. A menu is
/// unmanaged -- bare, placed by its client, invisible to the layout. A dialog
/// keeps its titlebar, is placed by us, and stays in the window list a script
/// reads; the only thing it does not do is take a share of the screen.
///
/// **`Dialog` stands in for modality rather than stating it, and the
/// substitution is forced.** A Wayland client says "modal" outright, through
/// `xdg_dialog_v1.set_modal`. X11's equivalent is `_NET_WM_STATE_MODAL`, and
/// smithay 0.7 will not tell us what the client put there.
///
/// It looks at first as though it would. `X11Surface::is_popup()` exists and is
/// documented as that exact atom (`xwayland/xwm/surface.rs`). What it reads is
/// `net_state`, and `net_state` is not the client's property: it starts empty at
/// `CreateNotify` and the only thing that ever writes to it is
/// `change_net_state`, which is *us* — `set_maximized`, `set_fullscreen`,
/// `set_suspended`, `set_activated`. smithay never ingests the window's own
/// `_NET_WM_STATE`, and says so where it would: `update_properties` reads title,
/// class, protocols, hints, transient-for and window type, with a comment that
/// `_NET_WM_STATE` is the window manager's to keep. The `_NET_WM_STATE` client
/// *message* is handled, and only for maximise and fullscreen; an `_NET_WM_STATE_MODAL`
/// in one is dropped on the floor. So `is_popup()` answers false for every modal
/// dialog a client ever mapped, and can only ever echo something we set
/// ourselves — a flag we never set.
///
/// Reading the property directly would mean our own X connection alongside the
/// one the window manager already holds, for a distinction that barely exists in
/// practice: an X11 client that types a window `Dialog` has a transient prompt,
/// and floating a non-modal one over its parent is what every window manager
/// before this one did with it.
///
/// **`Utility` is deliberately absent, which revises half of #104's sentence
/// rather than forgetting it.** EWMH's `Utility` is "a small persistent utility
/// window, such as a palette or toolbox", and *persistent* is the operative
/// word: it is not waiting on an answer, it does not block the window that
/// opened it, and it is exactly the sort of thing somebody tiles beside their
/// document on purpose. #104's claim was that `Dialog` and `Utility` both want
/// floating-and-*decorated*, and that half still holds for both -- neither is
/// unmanaged, both keep their frames, and that is what keeping them off the
/// `places_itself` list buys. What only `Dialog` gets is the second thing,
/// being lifted out of the arrangement, because only `Dialog` is the shape that
/// is meaningless inside one: a prompt given a third of the screen and a
/// neighbour is a prompt you have to go looking for.
///
/// `None` is an ordinary window for the same reason as above: EWMH says a
/// window with no `_NET_WM_WINDOW_TYPE` is to be treated as `Normal`.
pub(crate) const fn floats_over_its_parent(kind: Option<WmWindowType>) -> bool {
    matches!(kind, Some(WmWindowType::Dialog))
}

/// The monitor an X11 window asks to cover by the way it maps, if it does:
/// with no frame, at exactly that monitor's rectangle.
///
/// **The request a fullscreen game makes before it maps cannot reach us
/// otherwise.** EWMH has a client that is not mapped yet write
/// `_NET_WM_STATE_FULLSCREEN` into its own property rather than send the
/// message, and Wine and Proton do exactly that for a game started
/// fullscreen; smithay never reads a client's own `_NET_WM_STATE` (the note on
/// [`floats_over_its_parent`] says why), so the request is lost and the game
/// was tiled under the bar, drawing at its monitor's size inside its tile
/// (#361). What smithay does read is the rest of what such a window looks
/// like: the Motif hints asking for no decorations, which Wine sets on every
/// borderless window, and the rectangle the client placed it at.
///
/// **Both halves, exactly.** A window asking for no frame is not asking for
/// fullscreen -- a launcher, a splash, a borderless tool window are all that
/// and smaller. One with a frame at the monitor's size is a window that
/// remembered being large, which `show_if_new` fits into the work area. And
/// the position as well as the size: Wine places a fullscreen window at its
/// monitor's origin in X's root coordinates, which XWayland lays out as the
/// compositor lays out its monitors, so the rectangle names the monitor with
/// no guessing between two of the same size, and an undecorated window the
/// size of a monitor somewhere else -- half on one screen and half on another
/// -- is not read as asking for either.
///
/// `asks_for_no_frame` is smithay's `X11Surface::is_decorated`, which, despite
/// the name, answers whether the client is *client-side* decorated: whether
/// its Motif hints set the decorations flag to none. Override-redirect needs
/// no argument here: such a window never reaches `map_window_request`, where
/// this is asked.
/// `tests::an_undecorated_window_mapped_exactly_over_a_monitor_asks_for_fullscreen_on_it`.
pub(crate) fn maps_fullscreen(
    asks_for_no_frame: bool,
    at: Rectangle<i32, Logical>,
    monitors: impl IntoIterator<Item = Rectangle<i32, Logical>>,
) -> Option<Rectangle<i32, Logical>> {
    if !asks_for_no_frame {
        return None;
    }
    monitors.into_iter().find(|monitor| *monitor == at)
}

/// Where a new X11 window was put by the person running it, if it was: its
/// own position, when its `WM_NORMAL_HINTS` mark it `USPosition`, as
/// `xterm -geometry +0+0` does (#427).
///
/// **`USPosition` and not `PPosition`**, which says the *program* chose the
/// spot. Toolkits set that on nearly every window whether or not anything
/// chose it -- Wine writes it for every window it maps, from the rectangle
/// Windows gave the game -- so honouring it would put every Proton game where
/// Wine's first monitor is, which is the bug. A window that only says
/// `PPosition` opens on the monitor under the pointer, as a Wayland window
/// does.
pub(crate) fn user_placed(
    hints: Option<&x11rb::properties::WmSizeHints>,
    at: Point<i32, Logical>,
) -> Option<Point<i32, Logical>> {
    hints
        .and_then(|hints| hints.position)
        .filter(|(by, _, _)| {
            matches!(
                by,
                x11rb::properties::WmSizeHintsSpecification::UserSpecified
            )
        })
        .map(|_| at)
}

/// The monitor an X11 window that maps covering `asked` goes fullscreen on
/// (#427): the one under the pointer, `under_pointer`, unless the person
/// running it placed it (`by_user`).
///
/// Wine puts a game started fullscreen over the monitor Windows calls
/// primary, which is the X server's first, the top one on Illia's desk,
/// wherever the game was started from; The Finals opened there with Steam
/// and the pointer on the other monitor. Fullscreen on another monitor is
/// told that monitor's size, as a key moving a fullscreen window across
/// already tells it.
pub(crate) fn fullscreen_on(
    asked: Rectangle<i32, Logical>,
    by_user: bool,
    under_pointer: Option<Rectangle<i32, Logical>>,
) -> Rectangle<i32, Logical> {
    match under_pointer {
        Some(screen) if !by_user => screen,
        _ => asked,
    }
}

/// Where the person running an X11 window asked it to open
/// ([`user_placed`]), kept on the surface at map time for
/// `Solium::initial_placement`, which runs once it has drawn.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UserPlaced(pub(crate) Option<Point<i32, Logical>>);

/// [`UserPlaced`]'s answer for a window, `None` for one that asked nothing
/// or is not an X11 window.
pub(crate) fn user_placed_at(window: &Window) -> Option<Point<i32, Logical>> {
    window
        .x11_surface()
        .and_then(|x11| x11.user_data().get::<UserPlaced>().copied())
        .and_then(|placed| placed.0)
}

/// The rectangle an X11 window drawn at `drawn_at` must be told, if what it
/// was last told (`told`, smithay's `X11Surface::geometry`) puts it anywhere
/// else: the same size, at `drawn_at`. `None` when it already knows (#441;
/// see `Solium::tell_x11_where_they_are`).
pub(crate) fn told_again(
    drawn_at: Point<i32, Logical>,
    told: Rectangle<i32, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    (told.loc != drawn_at).then(|| Rectangle::new(drawn_at, told.size))
}

/// What an X11 window's `ConfigureRequest` is granted: the size it asked for,
/// or the one it has, and the position it asked for unless the compositor
/// already holds the window somewhere (`kept_at`), where it stays (#441).
///
/// A managed window's place is the space's: a client asking to move one is
/// answered with where it is, the way ICCCM 4.1.5 lets a window manager
/// answer, so the X server and the screen never disagree. Granting the move
/// on the X side alone, as this did, left the window drawn where the layout
/// put it and believed where the client asked, and every menu the client then
/// opened was placed from the belief. A window not yet in the space (it moves
/// itself before it maps, which is how a menu and a game say where they go)
/// and an unmanaged one are granted what they ask.
pub(crate) fn granted(
    current: Rectangle<i32, Logical>,
    asked: (Option<i32>, Option<i32>, Option<u32>, Option<u32>),
    kept_at: Option<Point<i32, Logical>>,
) -> Rectangle<i32, Logical> {
    let (x, y, w, h) = asked;
    let size = (
        w.and_then(|w| i32::try_from(w).ok())
            .unwrap_or(current.size.w),
        h.and_then(|h| i32::try_from(h).ok())
            .unwrap_or(current.size.h),
    );
    let at =
        kept_at.unwrap_or_else(|| (x.unwrap_or(current.loc.x), y.unwrap_or(current.loc.y)).into());
    Rectangle::new(at, (size.0.max(1), size.1.max(1)).into())
}

/// Whether an X11 window asked to be maximised before it mapped, and has
/// not asked to be restored since: kept on the surface until
/// `map_window_request` carries it out.
fn asks_maximized(window: &X11Surface) -> Option<&AtomicBool> {
    struct AsksMaximized(AtomicBool);
    window
        .user_data()
        .insert_if_missing_threadsafe(|| AsksMaximized(AtomicBool::new(false)));
    window
        .user_data()
        .get::<AsksMaximized>()
        .map(|asked| &asked.0)
}

/// `config.x11.hidden`, handed over by the shipped `init.lua`'s
/// The `x11` section: the `WM_CLASS` names [`asks_not_to_be_shown`] hides
/// outright, the same way a menu or a `Dialog` is handled generically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    /// Matched case-insensitively against either `WM_CLASS` field —
    /// `X11Surface::class()` or `X11Surface::instance()` — since toolkits
    /// disagree about which one carries the name a person would recognise,
    /// and a name on this list does not say which the application used.
    pub(crate) hidden: Vec<String>,
}

impl Default for Settings {
    /// KDE's screen-sharing fallback (#221) is the one name this ships with
    /// unasked; anything else in `hidden` is something a person's own
    /// `config.lua` put there.
    fn default() -> Self {
        Self {
            hidden: vec!["xwaylandvideobridge".to_owned()],
        }
    }
}

/// Whether `hidden` names this window by its `WM_CLASS`: not tiled, not
/// decorated, and left out of the `window` rows — hidden from the bar and the
/// window list, the same treatment `places_itself` already gives a menu or a
/// tooltip, for a different reason.
///
/// **Issue #221.** KDE's `xwaylandvideobridge` is an ordinary top-level window
/// by every measure `places_itself` and `floats_over_its_parent` ask:
/// `_NET_WM_WINDOW_TYPE_NORMAL`, no override-redirect, `WM_PROTOCOLS` offering
/// `WM_DELETE_WINDOW`. So it used to arrive on the tiled, decorated, listed
/// path meant for an application a person opens and drives, and stayed there —
/// on Plasma it is invisible, and here it was an ordinary window nothing could
/// dismiss.
///
/// **This used to read `WM_HINTS.input` instead, and that reading was wrong.**
/// ICCCM §4.1.7 reserves `input: false` for "the window manager *may* set the
/// input focus" to a window — but *may* is not *never*: the very next clause
/// names the 'Globally Active' input model, an ordinary, focusable
/// application that declines `WM_HINTS.input` on purpose and takes the
/// keyboard itself through `WM_TAKE_FOCUS` instead. `input: false` hid every
/// window of that shape along with the one window the rule was written for.
/// `WM_CLASS` is the identifier ICCCM actually hands a window manager for "I
/// know what this specific program is" — `xprop`, `wmctrl` and every
/// `.desktop` file already key off it — so a name on `hidden` is a much
/// narrower, and correct, claim than a hint three other kinds of window can
/// legitimately set too.
///
/// **Not `_NET_WM_STATE_SKIP_TASKBAR` or `SKIP_PAGER`**, which is what the
/// issue went looking for first. A real `xwaylandvideobridge`, read nested
/// with `xprop`, sets neither: this build's whole `_NET_WM_STATE` is empty of
/// its own accord, which is the ceiling `floats_over_its_parent`'s own doc
/// already names — smithay 0.7's `X11Surface` never reads a client's own
/// `_NET_WM_STATE` at all, only ever writing what the compositor put there
/// itself (`change_net_state`).
///
/// **Not `_NET_WM_WINDOW_OPACITY` either**, which is the other half of what
/// makes the window invisible on a desktop that honours it. smithay 0.7 does
/// not read that atom either — `WmWindowProperty` names ten properties at
/// `xwm/surface.rs` and it is not one of them — so there is nothing on
/// `X11Surface` to ask. A window hidden by this function at least takes no
/// tile and draws no titlebar; it is not promised invisible, and a client
/// that paints real pixels into it still shows them.
///
/// Asked only of a window `places_itself` has already said no to: a menu or a
/// tooltip is unmanaged for its own reason and never reaches this question in
/// `map_window_request`.
pub(crate) fn asks_not_to_be_shown(hidden: &[String], class: &str, instance: &str) -> bool {
    hidden
        .iter()
        .any(|name| name.eq_ignore_ascii_case(class) || name.eq_ignore_ascii_case(instance))
}

/// [`asks_not_to_be_shown`], except a `Dialog` is never hidden by it.
///
/// `places_itself` already keeps `Dialog` out of its own list for a reason
/// written down there (#72): `refused_with_a_dialog` is watching for exactly
/// this window type, because a dialog appearing where a close was pending is
/// the evidence the close was answered. Nothing stops a future `hidden` entry
/// from naming a class some application also uses for a confirmation dialog;
/// keeping this guard rather than trusting every entry never to collide with
/// a real one costs nothing and loses nothing.
pub(crate) fn is_hidden(
    kind: Option<WmWindowType>,
    hidden: &[String],
    class: &str,
    instance: &str,
) -> bool {
    !matches!(kind, Some(WmWindowType::Dialog)) && asks_not_to_be_shown(hidden, class, instance)
}

/// The name a script is given for an X11 window's `_NET_WM_WINDOW_TYPE`, for
/// the `window` rows' `x11_type` — the raw material a window rule (#56) needs
/// to act on a case this file's own policy does not cover, such as a `Dialog`
/// or a `Utility` palette a layout wants to treat differently.
///
/// Lower case, as every other name this compositor hands to Lua is
/// (`transform`, `power`, `fill`...). `None`'s own EWMH reading is `Normal`,
/// same as `places_itself` and `floats_over_its_parent` already give it, so it
/// is named rather than left absent — absent is reserved for "not an X11
/// window at all", which `WindowInfo::x11_type` is.
pub(crate) const fn window_type_name(kind: Option<WmWindowType>) -> &'static str {
    match kind {
        None | Some(WmWindowType::Normal) => "normal",
        Some(WmWindowType::Dialog) => "dialog",
        Some(WmWindowType::Utility) => "utility",
        Some(WmWindowType::Toolbar) => "toolbar",
        Some(WmWindowType::Menu) => "menu",
        Some(WmWindowType::DropdownMenu) => "dropdown-menu",
        Some(WmWindowType::PopupMenu) => "popup-menu",
        Some(WmWindowType::Tooltip) => "tooltip",
        Some(WmWindowType::Notification) => "notification",
        Some(WmWindowType::Splash) => "splash",
    }
}

/// The event loop's data, whatever the backend made it, has a compositor in it.
///
/// XWayland's sources are inserted into the loop the backend owns, and the two
/// backends do not agree on what the loop's data is: nested it is the
/// compositor itself, on the hardware it is a struct with the compositor
/// inside. Rather than teach XWayland about either, both say where the
/// compositor is.
pub(crate) trait HasSolium {
    fn solium(&mut self) -> &mut Solium;
}

impl HasSolium for Solium {
    fn solium(&mut self) -> &mut Solium {
        self
    }
}

/// Start XWayland and take over as its window manager.
///
/// Failure is not fatal and deliberately so: a session with no X11 support is
/// a working session, and one that refuses to start because XWayland is not
/// installed is not.
///
/// Returns whether XWayland is on its way. When it is, `Session::x11` hears
/// how it went: its display, or `None` when it exits, cannot be managed, or is
/// not ready within five seconds. When it is not, the caller says `None`. What
/// the session does with each is `session::tests::
/// the_environment_goes_out_when_the_socket_is_up_and_again_with_display` and
/// `without_x11_the_target_starts_after_the_first_export`.
pub(crate) fn start<D>(handle: &LoopHandle<'static, D>, display: &DisplayHandle) -> bool
where
    D: HasSolium + XwmHandler + XWaylandShellHandler + 'static,
{
    // Smithay starts Xwayland with a `Command` of its own, which
    // `launch::command`'s hook is not on. So what this process holds without
    // close-on-exec by now, such as a descriptor its own launcher left open,
    // is marked here instead:
    // `launch::tests::a_descriptor_marked_in_the_parent_reaches_no_child_started_any_other_way`.
    if let Err(err) = crate::launch::close_on_exec_above_stdio() {
        tracing::warn!(
            ?err,
            "could not mark this process's descriptors close-on-exec; XWayland inherits them"
        );
    }
    let spawned = XWayland::spawn(
        display,
        None,
        std::iter::empty::<(String, String)>(),
        true,
        std::process::Stdio::null(),
        // Errors are inherited, not discarded, for the same reason spawning a
        // client inherits them: a program that refuses to start says why on
        // stderr, and sending that to /dev/null leaves "X11 does not work"
        // as the only symptom of every possible cause. This one was worth a
        // wasted benchmark round before anyone thought to look.
        std::process::Stdio::inherit(),
        |_| {},
    );
    let (xwayland, client) = match spawned {
        Ok(pair) => pair,
        Err(err) => {
            tracing::warn!(?err, "no XWayland: X11 clients will not run");
            return false;
        }
    };

    // The loop handle is cloned into the callback rather than reached for
    // through the state: the manager needs somewhere to insert its own source,
    // and this is already the right handle.
    let loop_handle = handle.clone();
    let inserted = handle.insert_source(xwayland, move |event, (), data| match event {
        XWaylandEvent::Ready {
            x11_socket,
            display_number,
        } => match X11Wm::start_wm::<D>(loop_handle.clone(), x11_socket, client.clone()) {
            Ok(wm) => {
                let solium = data.solium();
                solium.xwm = Some(Xwm::new(wm, display_number));
                solium.x11_display = Some(display_number);
                tracing::info!(display = display_number, "XWayland is up");
                solium.session.x11(Some(display_number));
                // Its cursor surfaces are drawn as the shapes their X names
                // stand for, which a connection of our own hears (#364).
                solium.pointer.xwayland(client.id());
                // And known by their pictures, in the themes an X client may
                // have read, Solium's own first (#442).
                let theme = solium.pointer.theme_name();
                crate::cursor::x11::watch(&loop_handle, display_number, theme);
            }
            Err(err) => {
                tracing::warn!(?err, "could not manage XWayland's windows");
                data.solium().session.x11(None);
            }
        },
        XWaylandEvent::Error => {
            tracing::warn!("XWayland exited during startup");
            data.solium().session.x11(None);
        }
    });
    if let Err(err) = inserted {
        tracing::warn!(?err, "could not watch XWayland");
        return false;
    }

    // Say so if it never arrives.
    //
    // `spawn` succeeding only means the sockets were made and the process was
    // started; XWayland can still exit before it is ready, and the event that
    // would tell us is one it never sends. So the log read "spawning XWayland
    // instance" and then nothing at all, forever, while every X11 client failed
    // with "couldn't open display" for what looked like an unrelated reason.
    //
    // Silence is the worst possible failure here, because X11 support is
    // optional: there is no crash to notice and nothing on screen is missing
    // until you happen to start a client that needs it.
    let timeout = handle.insert_source(
        Timer::from_duration(std::time::Duration::from_secs(5)),
        |_, (), data: &mut D| {
            if data.solium().x11_display.is_none() {
                tracing::warn!(
                    "XWayland did not become ready; X11 clients will not run. \
                     Its own error, if it printed one, is above this line."
                );
                data.solium().session.x11(None);
            }
            TimeoutAction::Drop
        },
    );
    if let Err(err) = timeout {
        tracing::warn!(?err, "could not watch for XWayland being slow");
    }
    true
}

impl XWaylandShellHandler for Solium {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }
}

impl Solium {
    /// The pane an X11 window is in, if it is in the space.
    fn x11_pane(&self, window: &X11Surface) -> Option<crate::pane::PaneId> {
        self.x11_window(window)
            .and_then(|element| self.panes.id_of(&element))
    }

    /// The `Window` an X11 window is, if it is in the space.
    fn x11_window(&self, window: &X11Surface) -> Option<Window> {
        self.space
            .elements()
            .find(|element| element.x11_surface() == Some(window))
            .cloned()
    }
}

impl XwmHandler for Solium {
    #[expect(
        clippy::expect_used,
        reason = "the manager is stored before the event source that calls \
                  this is created, so there is no order in which it is absent"
    )]
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        &mut self
            .xwm
            .as_mut()
            .expect("the X11 window manager is what asked us")
            .wm
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    /// An X11 client asking to be shown.
    ///
    /// Unlike an xdg toplevel, which is told its size before it may draw, an
    /// X11 window arrives with a size it chose. It is honoured here and the
    /// layout gets its say through the ordinary show path -- unless the window
    /// says it is a menu, in which case there is no layout and the client's
    /// own position is the entire answer. See `places_itself`.
    ///
    /// The type is readable by now, which is the thing that makes this
    /// possible at all: smithay reads every property at `Event::CreateNotify`
    /// (`xwm/mod.rs`, `surface.update_properties()`), and a `MapRequest`
    /// cannot precede the `CreateNotify` for the same window.
    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Err(err) = window.set_mapped(true) {
            tracing::warn!(?err, "could not map an X11 window");
            return;
        }
        // Read before the surface is moved into the element: this, `hidden`
        // below, `asked_for`, and the client pid `remember_client_pid` looks
        // up just before the move.
        let self_placing = places_itself(window.window_type());
        // Asked only when the window is not already self-placing: a menu
        // never carries a meaningful `WM_CLASS` for this question, and
        // `asks_not_to_be_shown`'s own doc is about the window that *is*
        // otherwise an ordinary one. `is_hidden` keeps a `Dialog` out of this
        // question the same way `places_itself` already does (its own doc
        // says why; #221 review).
        let hidden = !self_placing
            && is_hidden(
                window.window_type(),
                &self.x11.hidden,
                &window.class(),
                &window.instance(),
            );
        // Where the client put it. A menu positions itself with a
        // ConfigureRequest before it maps -- `configure_request` below grants
        // those, and smithay records the result as the surface's geometry --
        // so this is the spot the client computed next to its button, not the
        // (0, 0) a window starts life at.
        let asked_for = window.geometry().loc;
        // And whether it is asking, by how it maps, to cover a monitor: read
        // here for the same reason, and acted on below, once it has a pane.
        //
        // On the monitor under the pointer unless the person running it put
        // it somewhere (#427): see `fullscreen_on` and `user_placed`.
        let by_user = user_placed(window.size_hints().as_ref(), window.geometry().loc);
        window
            .user_data()
            .insert_if_missing_threadsafe(|| UserPlaced(by_user));
        let under_pointer = self
            .active_output()
            .and_then(|output| self.space.output_geometry(&output));
        let covers = maps_fullscreen(
            window.is_decorated(),
            window.geometry(),
            self.space
                .outputs()
                .filter_map(|output| self.space.output_geometry(output)),
        )
        .map(|asked| fullscreen_on(asked, by_user.is_some(), under_pointer));
        // Which process it is, read before the surface is moved into the
        // element, for `Windows`' `pid` and so a hidden window's close can
        // reach it too (#221's `close.rs`): `remember_client_pid` only ever
        // asks once, so asking here does not cost the ordinary path a second
        // round trip to XWayland.
        // `models::windows::tests::an_x11_window_is_never_given_the_pid_of_its_connection`.
        remember_client_pid(&window);
        let element = Window::new_x11_window(window);
        if self_placing || hidden {
            // Deliberately the same two lines as
            // `mapped_override_redirect_window`: placed where the client
            // asked, and given an *unmanaged* pane. The pane is what keeps it
            // out of the window list a layout reads (`snapshot`), past
            // `show_if_new`'s placement guard, and out of the chrome the
            // compositor offers (`state::chrome_offered`) -- so nothing here
            // ever sizes it, moves it, reflows the desktop around something
            // that will be gone on the next click, or draws a resize cursor
            // over a menu `size_window` would refuse to resize anyway. All
            // three of those guards ask `Pane::managed` and nothing else,
            // which is why the only thing needed to land on the right side of
            // them is `take_unmanaged_pane`.
            //
            // A hidden-but-not-self-placing window shares the branch rather
            // than getting one of its own: it has no `ConfigureRequest` of its
            // own placement to honour either way, since nothing here asked
            // for one, so `asked_for` is simply wherever XWayland put it at
            // `CreateNotify` -- as good a spot as any for a window nothing
            // will ever tile, and the one `configure_notify` already follows
            // for an unmanaged pane if the client moves itself later.
            self.space.map_element(element.clone(), asked_for, false);
            self.take_unmanaged_pane(element);
            return;
        }
        self.map_stacked(element.clone(), (0, 0), false);
        self.take_pane(element.clone());
        // Fullscreen from the start, before anything has placed or framed it,
        // so the game is never told a tile's size on its way to the monitor.
        // Or maximised, if it asked before it mapped (`maximize_request`).
        if let Some(screen) = covers {
            self.fullscreen_from_the_start(&element, screen);
        } else if element
            .x11_surface()
            .and_then(asks_maximized)
            .is_some_and(|asked| asked.swap(false, Ordering::Relaxed))
        {
            self.client_maximize(&element, true);
        }
        // **X11's half of `refused_with_a_dialog`, and the place nearly every
        // one of them arrives.** An application answering `WM_DELETE_WINDOW`
        // with "save your changes?" creates the dialog with `WM_TRANSIENT_FOR`
        // already set and then maps it, so the parent is readable here -- by
        // the same guarantee this function's own note makes for the window
        // type, and for the same reason: smithay reads every property at
        // `CreateNotify`, which a `MapRequest` for the same window cannot
        // precede. Without this an XWayland application's unsaved-changes
        // prompt floated over a 1.19 s hole where its own document had been.
        //
        // A window that places itself is a menu, a tooltip or a splash, and one
        // of those appearing over a window that is closing says nothing about
        // whether the close was refused -- it is not the answer to anything.
        // `Dialog` is deliberately not in `places_itself` (see #72), so the
        // windows this is about come here.
        //
        // **That rule is kept in `refused_with_a_dialog`'s own body and not
        // here**, which is the correction #127's third review made. It stood at
        // this one call site, with the reasoning attached to it, and the second
        // X11 hook added in the same round -- `property_notify` for
        // `TransientFor` -- did not repeat it: an X11 tooltip that named its
        // parent *after* mapping cancelled that parent's close. The gate asks
        // `Pane::managed`, which is exactly what `take_unmanaged_pane` sets and
        // therefore the one fact all three of a menu, an override-redirect
        // window and a splash already share. Being on the managed branch here
        // makes this call a no-op through the gate rather than a caller that
        // remembered.
        self.refused_with_a_dialog(&element);

        // No keyboard yet, as for an xdg window in `new_toplevel`: it is given
        // at the window's first frame, once a layout has said where it goes,
        // by `Solium::offer_keyboard`. X11 windows are named in that rule
        // (`first_focus`) because for a while they were in none: see there.
    }

    /// A property changed on a window we already know about.
    ///
    /// Three are read. `NormalHints` is how small and how large the window can
    /// be, and the note on it is in the body. `TransientFor` is a client saying
    /// whose dialog this is, which is the evidence
    /// `Solium::refused_with_a_dialog` acts on; it is taken here for the client
    /// that maps a window first and names its parent afterwards,
    /// `map_window_request` having already covered the ordinary order. The
    /// rest of this note is about the third, the window type.
    ///
    /// The window type changes nothing, and is read only to say so in the log.
    /// **A late type change does not re-classify.**
    ///
    /// That is a decision rather than an omission, because the type is an X11
    /// property and a client may write it whenever it likes. Three things
    /// argue for reading it once, at map.
    ///
    /// In practice the question barely arises. Smithay reads every property at
    /// `Event::CreateNotify`, strictly before the `MapRequest` that reaches
    /// `map_window_request`, and toolkits set `_NET_WM_WINDOW_TYPE` when they
    /// realise a window, before mapping it. The value read at map time is the
    /// one the client meant.
    ///
    /// Acting on a change would be worse than ignoring it in both directions.
    /// A tiled window turning into a menu would have to be pulled out of the
    /// layout, reflowing every one of its siblings because a client wrote a
    /// property. A menu turning into a window would have to be given a slot it
    /// never had, mid-life, in the middle of whatever the user was doing.
    ///
    /// And the pane model does not offer the second direction anyway:
    /// `Pane::unmanage` is one-way, with no `manage` beside it. Adding one to
    /// serve a case no client has been observed doing is how a guard that two
    /// separate leaks were already traced to (#100, and the drag-icon leak
    /// before it) acquires a way to be turned off.
    ///
    /// So it is logged instead. If a real client is ever found doing this,
    /// this line is the evidence -- and #104 is exactly why that matters: the
    /// last time a window type went unread, the only symptom was a menu in the
    /// wrong place and nothing in the log at all.
    fn property_notify(&mut self, _xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        self.refresh_inhibitors();
        // An X11 window's title and its class are properties too: told as
        // an xdg window's are, to a window manager that listens.
        if matches!(property, WmWindowProperty::Title | WmWindowProperty::Class) {
            let element = self
                .space
                .elements()
                .find(|element| element.x11_surface() == Some(&window))
                .cloned();
            if let Some(element) = element {
                self.tell_renamed(&element);
            }
            return;
        }
        // A third, since #115: `WM_NORMAL_HINTS` is where an X11 client says
        // how small and how large it can be, and it says so with a property
        // rather than a commit. Told to the layouts as an xdg client's commit
        // is, once per change: see `Solium::notice_limits`.
        if property == WmWindowProperty::NormalHints {
            let element = self
                .space
                .elements()
                .find(|element| element.x11_surface() == Some(&window))
                .cloned();
            if let Some(element) = element {
                self.notice_limits(&element);
            }
            return;
        }
        if property == WmWindowProperty::TransientFor {
            // Cloned out of the space before the call, which needs `self`
            // mutably. Not in the space means not mapped, and a window that has
            // not appeared cannot be an answer to anything yet;
            // `map_window_request` will read the property it is carrying.
            //
            // **Every kind of X11 window reaches this**, which is what makes
            // the gate's placement matter: menus, tooltips, splashes and
            // override-redirect windows are all in `self.space` and all receive
            // `PROPERTY_CHANGE`, and any of them may set `WM_TRANSIENT_FOR`
            // after mapping. `refused_with_a_dialog` asks `Pane::managed` in its
            // own body, so none of them can cancel a close from here.
            let child = self
                .space
                .elements()
                .find(|element| element.x11_surface() == Some(&window))
                .cloned();
            if let Some(child) = child {
                self.refused_with_a_dialog(&child);
            }
            return;
        }
        if property != WmWindowProperty::WindowType {
            return;
        }
        let kind = window.window_type();
        let Some(element) = self
            .space
            .elements()
            .find(|element| element.x11_surface() == Some(&window))
        else {
            // Not in the space, so not mapped: `map_window_request` has not
            // read the type yet and will read this one. Nothing is stale.
            return;
        };
        let Some(placed_unmanaged) = self.panes.of(element).map(|pane| !pane.managed()) else {
            return;
        };
        if placed_unmanaged != places_itself(kind) {
            tracing::debug!(
                ?kind,
                placed_unmanaged,
                "an X11 window changed its type after mapping; it keeps the \
                 placement it was given"
            );
        }
    }

    /// A window that manages its own placement: menus, tooltips, drag icons.
    ///
    /// Override-redirect means "do not manage me", so it is placed exactly
    /// where it asked and never laid out.
    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let location = window.geometry().loc;
        let element = Window::new_x11_window(window);
        self.space.map_element(element.clone(), location, false);
        // A pane even for these -- they are on screen and under the pointer,
        // and every path that asks what is on screen asks for panes -- but an
        // *unmanaged* one. "Never laid out" was the intent and not the
        // behaviour: they went into the window list a layout reads, so
        // dragging a text selection out of an application opened a menu, and
        // the desktop reflowed to make room for it.
        self.take_unmanaged_pane(element);
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let going = self
            .space
            .elements()
            .find(|element| element.x11_surface() == Some(&window))
            .cloned();
        if let Some(element) = going {
            // The way every window goes (#126): the scripts are told, and the
            // window fades out from its last picture, frame and all. The frame
            // used to be dropped here first, before the unmap, so there was
            // never a frame left to draw it with -- it now goes with the pane
            // when the fade is over. A menu or a tooltip still goes at once;
            // `depart` says why. If Xwayland destroyed the window's surface
            // first, `CompositorHandler::destroyed` has departed it already,
            // and a second `depart` does nothing.
            if let Some(pane) = self.panes.id_of(&element) {
                self.depart(pane);
            }
            self.space.unmap_elem(&element);
        }
        if !window.is_override_redirect()
            && let Err(err) = window.set_mapped(false)
        {
            tracing::warn!(?err, "could not unmap an X11 window");
        }
    }

    fn destroyed_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    /// An X11 window asking to move or resize itself.
    ///
    /// The size is granted; the position only to a window the compositor
    /// does not hold somewhere already. See [`granted`] (#441).
    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let kept_at = self
            .x11_window(&window)
            .filter(|element| self.panes.of(element).is_none_or(Pane::managed))
            .and_then(|element| self.space.element_location(&element));
        let wanted = granted(window.geometry(), (x, y, w, h), kept_at);
        if let Err(err) = window.configure(Some(wanted)) {
            tracing::warn!(?err, "could not configure an X11 window");
        }
    }

    /// XWayland telling us where a window ended up.
    ///
    /// Followed only for windows that place themselves. For everything else
    /// the `Space` is the authority on position, and taking the client's word
    /// for it would move windows out from under the layout.
    ///
    /// Override-redirect is one such window. A typed menu (#104) is the other,
    /// and it has to be, because nothing else will ever place it: it is mapped
    /// where its client asked and `show_if_new` returns before either of its
    /// placement branches. A submenu that slides sideways to stay on screen
    /// would otherwise keep being drawn at the spot it first opened at, with
    /// the pointer interacting with it somewhere else entirely.
    ///
    /// Asked of the pane rather than of the type, on purpose. The pane records
    /// how the window was actually placed, so this stays consistent with that
    /// decision even if the client rewrites `_NET_WM_WINDOW_TYPE` later --
    /// which `property_notify` above deliberately does not act on.
    ///
    /// The geometry is in root coordinates either way. A managed window is
    /// reparented into a frame smithay creates at the client's own position
    /// and size and never offsets from it (`xwm/mod.rs`, `Event::MapRequest`
    /// and `X11Surface::configure`), so the frame rect reported here is the
    /// client rect.
    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _above: Option<u32>,
    ) {
        let element = self
            .space
            .elements()
            .find(|element| element.x11_surface() == Some(&window))
            .cloned();
        let Some(element) = element else {
            return;
        };
        // `is_none_or`, not `is_some_and`: a window in the space with no pane
        // is unknown, and unknown has to mean *managed*, which is this file's
        // default everywhere else. `is_some_and` answered false for that case
        // and so fell through to honouring the client's own coordinates --
        // the opposite of the safe reading, for the one state nobody can
        // currently construct.
        //
        // Unreachable today, since both map paths take a pane synchronously.
        // But `Panes::sync` mints a pane for exactly this state, so the code
        // already concedes the gap is possible, and being right about it costs
        // one word.
        if !window.is_override_redirect() && self.panes.of(&element).is_none_or(Pane::managed) {
            return;
        }
        self.space.map_element(element, geometry.loc, false);
    }

    /// Interactive resize, started by the client rather than by us.
    ///
    /// Solium resizes on its own terms -- super and the right button, through
    /// the layout -- so this is declined rather than half-honoured.
    fn resize_request(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _button: u32,
        _edges: smithay::xwayland::xwm::ResizeEdge,
    ) {
    }

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {}

    /// An X11 client iconifying itself (`WM_CHANGE_STATE` to iconic), and
    /// asking to be shown again: done as `minimize` and `unminimize`
    /// do it (#30). The window is told through `_NET_WM_STATE_HIDDEN`
    /// (`state::minimize`'s `tell_minimized`), and never unmapped. No test
    /// can make an X11 window -- an `X11Surface` needs a live Xwayland, as
    /// `state/hosted.rs`'s `act` says -- so this is checked by reading it;
    /// the xdg request it mirrors is
    /// `state::tests::real_client::reflow_on_close::minimize::a_client_asking_to_be_minimized_is_minimized`.
    fn minimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(window) = self.x11_window(&window) {
            self.client_minimize(&window);
        }
    }

    fn unminimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(pane) = self.x11_pane(&window) {
            self.show_again(pane);
        }
    }

    /// An X11 client asking for fullscreen (`_NET_WM_STATE_FULLSCREEN`), and
    /// to leave it: made as an xdg window's request is, through
    /// `Solium::fullscreen` and `Solium::unfullscreen` (#361), on the monitor
    /// the window is on. smithay's defaults dropped both, so a game asking
    /// stayed in its tile under the bar. No test can make an X11 window, so the
    /// shared path is tested through xdg windows, and this is checked by
    /// reading it and nested with `x11-probe`.
    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(window) = self.x11_window(&window) {
            self.client_fullscreen(&window, None);
        }
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(window) = self.x11_window(&window) {
            self.client_unfullscreen(&window);
        }
    }

    /// And to be maximised, or not (`_NET_WM_STATE_MAXIMIZED_HORZ` and
    /// `_VERT`): `Solium::client_maximize`, which says what that does to a
    /// window that is fullscreen.
    ///
    /// **Remembered when the window is not mapped yet**, and carried out as
    /// it maps (`map_window_request`): a client restoring the maximise it
    /// had last time may ask before it maps, and the request was dropped,
    /// there being no window to maximise. What a client writes into its own
    /// `_NET_WM_STATE` before mapping is not seen at all: smithay never reads
    /// it (`floats_over_its_parent` says why).
    fn maximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        match self.x11_window(&window) {
            Some(window) => self.client_maximize(&window, true),
            None => {
                if let Some(asked) = asks_maximized(&window) {
                    asked.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        match self.x11_window(&window) {
            Some(window) => self.client_maximize(&window, false),
            None => {
                if let Some(asked) = asks_maximized(&window) {
                    asked.store(false, Ordering::Relaxed);
                }
            }
        }
    }

    /// Whether an X11 client may read a selection a Wayland client owns.
    ///
    /// Yes, unless the session is locked. The default is `false`, which is the
    /// right default for a library that cannot know what its user wants; here
    /// the two halves of one session should be able to paste into each other,
    /// and refusing is what made copying in Steam and pasting in a terminal
    /// silently do nothing. While locked, every X11 client is behind the lock:
    /// see `Solium::x11_may_read_selection`.
    fn allow_selection_access(&mut self, _xwm: XwmId, _selection: SelectionTarget) -> bool {
        self.x11_may_read_selection()
    }

    /// An X11 client wants a Wayland client's selection written to `fd`.
    fn send_selection(
        &mut self,
        _xwm: XwmId,
        selection: SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
    ) {
        self.serve_x11_selection(selection, mime_type, fd);
    }

    /// An X11 client has copied something.
    fn new_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mimes: Vec<String>) {
        tracing::debug!(
            ?selection,
            count = mimes.len(),
            "an X11 client copied something"
        );
        self.take_x11_selection(selection, mimes);
    }

    /// And has let it go again.
    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        self.drop_x11_selection(selection);
    }
}

/// Serve the selections X11 clients own to the Wayland clients that asked,
/// every one asked for since the last pass, in order.
///
/// The last link, and it lives here rather than on `Solium` because
/// `X11Wm::send_selection` needs the event loop to pump the transfer with, and
/// the two backends have loops over different state types. So the request is
/// recorded where it arrives and carried out where there is a loop — the same
/// arrangement `pending_resize` and `pending_drop` already use, and for the
/// same reason.
///
/// **Both loops call it, once a pass** (#362). Only the nested one did: on the
/// hardware nothing ever served the request, so text copied in Steam pasted
/// as nothing into Firefox, and the request's descriptor stayed open until the
/// next one replaced it. With no XWayland the requests are dropped, which
/// closes their descriptors: the reader sees an empty selection rather than
/// waiting for one.
/// `state::tests::every_paste_asked_for_before_a_pass_waits_for_it_in_order`,
/// `state::tests::both_loops_serve_what_wayland_clients_paste_from_x11`.
pub(crate) fn settle_selection<D>(solium: &mut Solium, handle: &LoopHandle<'static, D>)
where
    D: XwmHandler + 'static,
{
    while let Some((selection, mime_type, fd)) = solium.pending_selection.pop_front() {
        let Some(xwm) = solium.xwm.as_mut() else {
            continue;
        };
        if let Err(err) = xwm
            .wm
            .send_selection(selection, mime_type, fd, handle.clone())
        {
            tracing::warn!(?err, ?selection, "an X11 selection could not be read");
        }
    }
}

/// Focus an X11 window, if that is what this surface belongs to.
///
/// X11 wants to be told which window is active in its own terms as well as
/// through the keyboard focus, and a client that is not told draws itself
/// unfocused however much typing goes into it. Twice over: `_NET_WM_STATE`
/// says it is the active one, and the X server's input focus, set the way
/// the window's ICCCM model asks, is what tells it it has the keyboard. A
/// game reading the mouse through SDL turns its camera only in the window
/// with that focus (#399). Anything else having the keyboard takes the X
/// focus to nothing.
pub(crate) fn activate(solium: &mut Solium, surface: Option<&WlSurface>) {
    let Some(xwm) = solium.xwm.as_mut() else {
        return;
    };
    let focused = surface.and_then(|surface| {
        solium
            .space
            .elements()
            .find(|element| element.wl_surface().as_deref() == Some(surface))
            .and_then(Window::x11_surface)
            .cloned()
    });
    for element in solium.space.elements() {
        if let Some(x11) = element.x11_surface() {
            let active = focused.as_ref() == Some(x11);
            if let Err(err) = x11.set_activated(active) {
                tracing::warn!(?err, "could not tell an X11 window it has focus");
            }
        }
    }
    if let Some(focus) = xwm.focus.as_ref() {
        focus.give(
            focused
                .as_ref()
                .filter(|x11| !x11.is_override_redirect())
                .map(X11Surface::window_id),
        );
    }
    if let Some(x11) = focused {
        if let Err(err) = xwm.wm.raise_window(&x11) {
            tracing::warn!(?err, "could not raise an X11 window");
        }
        let _ = SERIAL_COUNTER.next_serial();
    }
}

/// The process an X11 window's own X connection belongs to, as Xwayland
/// reports it, kept on the surface; `None` when Xwayland could not name one.
#[derive(Clone, Copy, Debug)]
struct ClientPid(Option<u32>);

/// Ask Xwayland, the first time the window maps, which process it belongs
/// to, so a row read every frame does not ask again.
fn remember_client_pid(window: &X11Surface) {
    window.user_data().insert_if_missing_threadsafe(|| {
        ClientPid(window.get_client_pid().ok().filter(|pid| *pid != 0))
    });
}

/// Which process an X11 window belongs to: [`remember_client_pid`]'s answer,
/// and `None` before it maps.
/// `models::windows::tests::an_x11_window_is_never_given_the_pid_of_its_connection`.
pub(crate) fn client_pid(window: &X11Surface) -> Option<u32> {
    window.user_data().get::<ClientPid>().and_then(|pid| pid.0)
}

/// End an X11 client's process outright, by the pid Xwayland named for it at
/// `CreateNotify` ([`client_pid`]) -- never by matching its name, which is the
/// one thing every other process on the machine shares with it.
///
/// `Solium::settle_closing` is the one caller (#221): a client whose
/// `WM_DELETE_WINDOW` has already gone unanswered for a whole `GRACE`
/// (`Solium::settle_refused`) is asked a second time with this instead of the
/// request again, because a second polite ask of a client that has already
/// demonstrated it will not answer learns nothing a second `GRACE` would not
/// already have told the first one.
///
/// `Signal::TERM`, not `KILL`: the ordinary way a process is asked to end
/// everywhere else in this compositor (`signals.rs`'s own `ENDING`), so a
/// client with cleanup worth running -- a temp file, a lock -- still gets the
/// chance a `WM_DELETE_WINDOW` it ignored already failed to give it. Nothing
/// here waits to see whether it took: the client's own exit, or XWayland
/// tearing its window down behind it, reaches `unmapped_window` and
/// `destroyed_window` exactly as any other client going does, and from there
/// the pane leaves the way every pane leaves (`Solium::depart`).
///
/// Tested directly, against a real process of its own
/// (`tests::a_real_process_is_dead_after_being_killed`), rather than through
/// `settle_closing`: nothing in this crate's tests can build a live
/// `X11Surface` to call it with (`map_window_request`'s own note says why), so
/// this is the boundary — the signal this function sends is real, and what
/// calls it with a real pid is read, not driven.
pub(crate) fn kill_client(pid: u32) {
    use smithay::reexports::rustix::process::{Pid, Signal, kill_process};
    let Ok(raw_pid) = i32::try_from(pid) else {
        // A real pid_t never gets this big (Linux's own pid_max tops out far
        // below `i32::MAX`); kept so a `u32` this function cannot otherwise
        // rule out is refused here rather than laundered into a fabricated
        // sentinel pid.
        tracing::warn!(pid, "an X11 client's pid could not be named to kill");
        return;
    };
    let Some(pid) = Pid::from_raw(raw_pid) else {
        // `remember_client_pid` already filters out 0; a negative value
        // cannot come from `get_client_pid`'s `u32` at all. Nothing a real
        // Xwayland has ever been seen to send, kept so this stays total
        // rather than panicking on it.
        tracing::warn!(pid, "an X11 client's pid could not be named to kill");
        return;
    };
    if let Err(err) = kill_process(pid, Signal::TERM) {
        tracing::warn!(?err, ?pid, "could not kill an unresponsive X11 client");
    }
}

/// The hardware backend's loop data, forwarding to the compositor inside it.
///
/// XWayland's window manager is driven from the event loop, and on the
/// hardware the loop's data is the backend's own struct rather than the
/// compositor. None of these decisions belong to the backend, so every one of
/// them is handed straight through.
impl HasSolium for crate::tty::State {
    fn solium(&mut self) -> &mut Solium {
        &mut self.solium
    }
}

impl XWaylandShellHandler for crate::tty::State {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        self.solium.xwayland_shell_state()
    }
}

impl XwmHandler for crate::tty::State {
    fn xwm_state(&mut self, xwm: XwmId) -> &mut X11Wm {
        self.solium.xwm_state(xwm)
    }

    fn new_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.new_window(xwm, window);
    }

    fn new_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.new_override_redirect_window(xwm, window);
    }

    fn map_window_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.map_window_request(xwm, window);
    }

    fn mapped_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.mapped_override_redirect_window(xwm, window);
    }

    fn unmapped_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.unmapped_window(xwm, window);
    }

    fn property_notify(&mut self, xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        self.solium.property_notify(xwm, window, property);
    }

    fn destroyed_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.destroyed_window(xwm, window);
    }

    fn configure_request(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        reorder: Option<Reorder>,
    ) {
        self.solium
            .configure_request(xwm, window, x, y, w, h, reorder);
    }

    fn configure_notify(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        above: Option<u32>,
    ) {
        self.solium.configure_notify(xwm, window, geometry, above);
    }

    fn resize_request(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        button: u32,
        edges: smithay::xwayland::xwm::ResizeEdge,
    ) {
        self.solium.resize_request(xwm, window, button, edges);
    }

    fn move_request(&mut self, xwm: XwmId, window: X11Surface, button: u32) {
        self.solium.move_request(xwm, window, button);
    }

    fn minimize_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.minimize_request(xwm, window);
    }

    fn unminimize_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.unminimize_request(xwm, window);
    }

    fn fullscreen_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.fullscreen_request(xwm, window);
    }

    fn unfullscreen_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.unfullscreen_request(xwm, window);
    }

    fn maximize_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.maximize_request(xwm, window);
    }

    fn unmaximize_request(&mut self, xwm: XwmId, window: X11Surface) {
        self.solium.unmaximize_request(xwm, window);
    }

    fn allow_selection_access(&mut self, xwm: XwmId, selection: SelectionTarget) -> bool {
        self.solium.allow_selection_access(xwm, selection)
    }

    fn new_selection(&mut self, xwm: XwmId, selection: SelectionTarget, mimes: Vec<String>) {
        self.solium.new_selection(xwm, selection, mimes);
    }

    fn cleared_selection(&mut self, xwm: XwmId, selection: SelectionTarget) {
        self.solium.cleared_selection(xwm, selection);
    }

    fn send_selection(
        &mut self,
        xwm: XwmId,
        selection: SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
    ) {
        self.solium.send_selection(xwm, selection, mime_type, fd);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Settings, asks_not_to_be_shown, floats_over_its_parent, fullscreen_on, granted, is_hidden,
        kill_client, maps_fullscreen, places_itself, told_again, user_placed, window_type_name,
    };
    use smithay::{
        utils::{Logical, Rectangle},
        xwayland::xwm::WmWindowType,
    };

    /// **#361: an undecorated window mapped exactly over a monitor asks for
    /// fullscreen on it**, as a Wine or Proton game started fullscreen maps.
    /// Two monitors of one size side by side, so the position is what picks
    /// the monitor; and each half of the rule alone is not enough.
    #[test]
    fn an_undecorated_window_mapped_exactly_over_a_monitor_asks_for_fullscreen_on_it() {
        let rect = |x, y, w, h| Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into());
        let left = rect(0, 0, 1920, 1080);
        let right = rect(1920, 0, 1920, 1080);
        let monitors = [left, right];
        assert_eq!(
            maps_fullscreen(true, left, monitors),
            Some(left),
            "a game covering the first monitor asks for it"
        );
        assert_eq!(
            maps_fullscreen(true, right, monitors),
            Some(right),
            "and one covering the second asks for that one, not the first of \
             the same size"
        );
        assert_eq!(
            maps_fullscreen(false, left, monitors),
            None,
            "a window with a frame at the monitor's size remembered being \
             large; it did not ask for fullscreen"
        );
        assert_eq!(
            maps_fullscreen(true, rect(960, 0, 1920, 1080), monitors),
            None,
            "the size of a monitor, over two of them, is neither"
        );
        assert_eq!(
            maps_fullscreen(true, rect(0, 0, 1280, 720), monitors),
            None,
            "a borderless window smaller than its monitor is a launcher or a \
             splash"
        );
        assert_eq!(
            maps_fullscreen(true, left, []),
            None,
            "with no monitor there is nothing to cover"
        );
    }

    /// **#221: a window named in `hidden` is hidden**, by either `WM_CLASS`
    /// field — class or instance, either one, is enough.
    #[test]
    fn a_window_named_in_hidden_asks_not_to_be_shown() {
        let hidden = Settings::default().hidden;
        assert!(
            asks_not_to_be_shown(&hidden, "xwaylandvideobridge", "xwaylandvideobridge"),
            "the default list names xwaylandvideobridge on both WM_CLASS fields"
        );
        assert!(
            asks_not_to_be_shown(&hidden, "some-other-class", "xwaylandvideobridge"),
            "the instance alone matching is enough"
        );
        assert!(
            asks_not_to_be_shown(&hidden, "xwaylandvideobridge", "some-other-instance"),
            "the class alone matching is enough"
        );
    }

    /// **#221 review: the 'Globally Active' case.** ICCCM §4.1.7 names an
    /// input model, right beside the clause the old rule misread, where an
    /// ordinary application declines `WM_HINTS.input` and takes the keyboard
    /// itself through `WM_TAKE_FOCUS`. A window of that shape whose class is
    /// not on `hidden` must stay shown and managed — `accepts_input` plays no
    /// part in this decision any more, so this test does not even pass one.
    #[test]
    fn an_unlisted_window_is_shown_regardless_of_input() {
        let hidden = Settings::default().hidden;
        assert!(
            !asks_not_to_be_shown(&hidden, "a-globally-active-app", "a-globally-active-app"),
            "a class absent from hidden is never hidden, whatever its WM_HINTS said"
        );
        assert!(
            !is_hidden(
                Some(WmWindowType::Normal),
                &hidden,
                "a-globally-active-app",
                "a-globally-active-app"
            ),
            "an ordinary, unlisted window reaches the managed path"
        );
    }

    /// Matching is case-insensitive on either `WM_CLASS` field: a name in
    /// `config.lua` should not have to match a client's own capitalisation.
    #[test]
    fn matching_is_case_insensitive() {
        let hidden = vec!["XwaylandVideoBridge".to_owned()];
        assert!(
            asks_not_to_be_shown(&hidden, "xwaylandvideobridge", "xwaylandvideobridge"),
            "a lower-case class should still match a mixed-case configured name"
        );
        assert!(
            asks_not_to_be_shown(&hidden, "XWAYLANDVIDEOBRIDGE", "XWAYLANDVIDEOBRIDGE"),
            "and an upper-case one"
        );
    }

    /// A `hidden` list from configuration replaces the default rather than
    /// adding to it — the same contract `sol.x11`'s own parsing test checks
    /// at the Lua boundary, down at the plain function this one actually
    /// reaches.
    #[test]
    fn a_configured_list_replaces_the_default() {
        let configured = vec!["my-tray-helper".to_owned()];
        assert!(
            asks_not_to_be_shown(&configured, "my-tray-helper", "my-tray-helper"),
            "a name the configuration added is hidden"
        );
        assert!(
            !asks_not_to_be_shown(&configured, "xwaylandvideobridge", "xwaylandvideobridge"),
            "the default name is gone once the configuration names its own list"
        );
    }

    /// **#221 review.** `asks_not_to_be_shown` alone cannot tell
    /// `xwaylandvideobridge` apart from a confirmation dialog that happens to
    /// share its class with something on `hidden`. `is_hidden` is the line
    /// that keeps a `Dialog` reaching `refused_with_a_dialog` regardless.
    #[test]
    fn a_dialog_is_never_hidden() {
        let hidden = Settings::default().hidden;
        assert!(
            !is_hidden(
                Some(WmWindowType::Dialog),
                &hidden,
                "xwaylandvideobridge",
                "xwaylandvideobridge"
            ),
            "a Dialog stays on the managed path the same way places_itself \
             already keeps it there (#72), even when its class is listed"
        );
    }

    #[test]
    fn everything_else_is_hidden_the_way_asks_not_to_be_shown_already_said() {
        let hidden = Settings::default().hidden;
        for kind in [
            None,
            Some(WmWindowType::Normal),
            Some(WmWindowType::Utility),
        ] {
            assert_eq!(
                is_hidden(kind, &hidden, "xwaylandvideobridge", "xwaylandvideobridge"),
                asks_not_to_be_shown(&hidden, "xwaylandvideobridge", "xwaylandvideobridge"),
                "{kind:?} has no reason to differ from the plain WM_CLASS reading"
            );
            assert!(
                !is_hidden(kind, &hidden, "an-ordinary-app", "an-ordinary-app"),
                "{kind:?} not on the list is never hidden"
            );
        }
    }

    /// The shipped default names only `xwaylandvideobridge`, the one case
    /// this hides unasked (#221).
    #[test]
    fn the_default_hides_only_xwaylandvideobridge() {
        assert_eq!(
            Settings::default().hidden,
            vec!["xwaylandvideobridge".to_owned()]
        );
    }

    /// `sol.windows()`'s `x11_type` is `None` reaching `script.rs` for a
    /// Wayland window and this string for an X11 one; `None`'s own EWMH
    /// reading inside the X11 half is `"normal"`, matching `places_itself`
    /// and `floats_over_its_parent`.
    #[test]
    fn every_window_type_has_a_lower_case_name_for_lua() {
        assert_eq!(window_type_name(None), "normal");
        assert_eq!(window_type_name(Some(WmWindowType::Normal)), "normal");
        assert_eq!(window_type_name(Some(WmWindowType::Dialog)), "dialog");
        assert_eq!(window_type_name(Some(WmWindowType::Utility)), "utility");
        assert_eq!(window_type_name(Some(WmWindowType::Toolbar)), "toolbar");
        assert_eq!(window_type_name(Some(WmWindowType::Menu)), "menu");
        assert_eq!(
            window_type_name(Some(WmWindowType::DropdownMenu)),
            "dropdown-menu"
        );
        assert_eq!(
            window_type_name(Some(WmWindowType::PopupMenu)),
            "popup-menu"
        );
        assert_eq!(window_type_name(Some(WmWindowType::Tooltip)), "tooltip");
        assert_eq!(
            window_type_name(Some(WmWindowType::Notification)),
            "notification"
        );
        assert_eq!(window_type_name(Some(WmWindowType::Splash)), "splash");
    }

    /// **#221: `kill_client` against a real process**, since nothing in this
    /// crate's tests can build the `X11Surface` `Solium::settle_closing`
    /// actually calls it with. `sleep` is spawned as a stand-in for an X11
    /// client's connection process -- the signal does not know or care that
    /// it never opened a display -- and its own `wait` is the proof: a
    /// process `Signal::TERM` reached exits by that signal, not on its own.
    #[test]
    fn a_real_process_is_dead_after_being_killed() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawning a throwaway process to kill");
        kill_client(child.id());
        let status = child
            .wait()
            .expect("waiting on the process this test just killed");
        assert!(
            !status.success(),
            "a process asked to sleep for 30s that exited successfully was \
             never killed at all"
        );
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(smithay::reexports::rustix::process::Signal::TERM.as_raw()),
            "kill_client must ask with SIGTERM, the same signal every other \
             process this compositor ends gets (signals.rs's ENDING)"
        );
    }

    /// The kinds issue #104 is about. Opened under the pointer, positioned by
    /// a client from a widget we cannot see, gone on the next click.
    const PLACES_ITSELF: [WmWindowType; 6] = [
        WmWindowType::DropdownMenu,
        WmWindowType::Menu,
        WmWindowType::PopupMenu,
        WmWindowType::Tooltip,
        WmWindowType::Notification,
        WmWindowType::Splash,
    ];

    /// And the kinds a layout still owns.
    const LAID_OUT: [WmWindowType; 4] = [
        WmWindowType::Normal,
        WmWindowType::Toolbar,
        WmWindowType::Dialog,
        WmWindowType::Utility,
    ];

    /// Nothing in this crate's tests can build a live `Window` -- see the note
    /// on `an_unmanaged_pane_keeps_the_slot_it_was_mapped_with` in `pane.rs`
    /// -- so `map_window_request` cannot be exercised end to end. What can be
    /// pinned is the decision it makes, which is the whole of the bug: every
    /// one of these was arriving on the managed path and being tiled.
    #[test]
    fn a_menu_is_placed_by_its_client() {
        for kind in PLACES_ITSELF {
            assert!(
                places_itself(Some(kind)),
                "{kind:?} is a menu: a layout handed one tiles it into the \
                 desktop, gives it a titlebar and moves it away from the \
                 pointer that opened it, which is #104"
            );
        }
    }

    #[test]
    fn everything_else_is_still_a_window() {
        for kind in LAID_OUT {
            assert!(
                !places_itself(Some(kind)),
                "{kind:?} is a window the layout owns"
            );
        }
        // Named a second time, on purpose, because these two are the ones that
        // look like they belong in the list above -- they do float over their
        // parent. What they want is floating *and decorated*, which is issue
        // #72's job; this path would take the titlebar off a "Save as..." box
        // and then never place it. #72 landed and they are still here: the
        // floating half is `floats_over_its_parent` below, and it is a
        // different question with a different answer.
        assert!(
            !places_itself(Some(WmWindowType::Dialog)),
            "a dialog wants floating-and-decorated (#72), not unmanaged"
        );
        assert!(
            !places_itself(Some(WmWindowType::Utility)),
            "a utility window wants floating-and-decorated (#72), not unmanaged"
        );
        // An X11 client old enough to set no type at all. EWMH says treat it
        // as Normal; getting this one backwards makes every legacy client
        // unmanaged, which is to say the whole desktop stops being laid out.
        assert!(
            !places_itself(None),
            "no _NET_WM_WINDOW_TYPE means an ordinary window, per EWMH"
        );
    }

    /// The promise #104 made and deferred: a dialog floats over its parent.
    ///
    /// This is the X11 half of #72. There is no `_NET_WM_STATE_MODAL` to read
    /// -- smithay 0.7's `X11Surface` does not expose it -- so the type is the
    /// whole signal, and this is the line that says which types count.
    #[test]
    fn an_x11_dialog_floats_over_its_parent() {
        assert!(
            floats_over_its_parent(Some(WmWindowType::Dialog)),
            "a Dialog is the X11 spelling of a modal dialog, and #104 promised \
             it this treatment"
        );
    }

    /// And the ones that keep their share of the screen.
    ///
    /// `Utility` is the interesting entry and the reason this is a test rather
    /// than a comment: #104's note names `Dialog` and `Utility` in one breath,
    /// so the obvious reading of "honour that" puts both here. A palette is
    /// persistent and blocks nothing, so it stays in the arrangement; if that
    /// is ever reconsidered, this assertion is where the decision is written
    /// down rather than somewhere a reader has to infer it from.
    #[test]
    fn an_ordinary_x11_window_keeps_its_share_of_the_screen() {
        for kind in [
            WmWindowType::Normal,
            WmWindowType::Toolbar,
            WmWindowType::Utility,
        ] {
            assert!(
                !floats_over_its_parent(Some(kind)),
                "{kind:?} is a window that lives in the arrangement"
            );
        }
        assert!(
            !floats_over_its_parent(None),
            "no _NET_WM_WINDOW_TYPE means an ordinary window, per EWMH"
        );
        // A menu never reaches this question -- it is unmanaged and placed by
        // its client -- but answering "yes" here would mean a menu that
        // somehow did reach it got a layout's idea of where it goes, which is
        // #104 all over again.
        for kind in PLACES_ITSELF {
            assert!(
                !floats_over_its_parent(Some(kind)),
                "{kind:?} is placed by its client, not floated by us"
            );
        }
    }

    #[test]
    fn every_type_smithay_can_report_is_decided() {
        // The two lists above are written by hand, so something has to say
        // they are still the whole enum. This match names every variant and
        // has no wildcard arm: when smithay grows one, the build stops *here*,
        // three lines from the lists, instead of letting a new kind of window
        // arrive on whichever path the old code happens to fall through to --
        // which is precisely how #104 got in, with `window_type` unread and a
        // menu silently taking the application path.
        for kind in PLACES_ITSELF.into_iter().chain(LAID_OUT) {
            match kind {
                WmWindowType::DropdownMenu
                | WmWindowType::Dialog
                | WmWindowType::Menu
                | WmWindowType::Notification
                | WmWindowType::Normal
                | WmWindowType::PopupMenu
                | WmWindowType::Splash
                | WmWindowType::Toolbar
                | WmWindowType::Tooltip
                | WmWindowType::Utility => {}
            }
        }
        // The match above proves every variant is *named*; this proves the
        // lists actually hold ten different ones, which is how a pair of lists
        // of the right length can still be missing a type -- and a missing
        // type is one no test above asks about.
        let listed: Vec<WmWindowType> = PLACES_ITSELF.into_iter().chain(LAID_OUT).collect();
        for kind in &listed {
            assert_eq!(
                listed.iter().filter(|other| *other == kind).count(),
                1,
                "{kind:?} is listed twice, so some other type is not listed at all"
            );
        }
    }

    /// **#441: an X11 window is told again only where it is not where it is
    /// drawn**: at the place it is drawn, at the size it was last told, so a
    /// resize the client has not answered yet is not undone by a move.
    #[test]
    fn an_x11_window_is_told_again_only_where_it_is_not_where_it_is_drawn() {
        let rect = |x, y, w, h| Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into());
        assert_eq!(
            told_again((100, 1500).into(), rect(100, 1500, 800, 600)),
            None,
            "a window that knows where it is is told nothing"
        );
        assert_eq!(
            told_again((100, 1500).into(), rect(1300, 2100, 800, 600)),
            Some(rect(100, 1500, 800, 600)),
            "a window that believes itself 1200 right and 600 down is told \
             where it is drawn, as Steam was not"
        );
        assert_eq!(
            told_again((40, 1480).into(), rect(0, 1440, 1024, 768)),
            Some(rect(40, 1480, 1024, 768)),
            "the size is what it was last told, not what it has drawn"
        );
    }

    /// **#441: a window the compositor holds keeps its place when its client
    /// asks to move it**, and gets the size it asks for; a window not yet in
    /// the space, or one that places itself, gets the place too.
    #[test]
    fn a_held_x11_window_asking_to_move_is_answered_with_where_it_is() {
        let rect = |x, y, w, h| Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into());
        let current = rect(200, 1600, 800, 600);
        assert_eq!(
            granted(
                current,
                (Some(1400), Some(2200), None, None),
                Some((200, 1600).into())
            ),
            current,
            "Steam putting itself back where it was last session stays where \
             the layout has it"
        );
        assert_eq!(
            granted(
                current,
                (Some(1400), Some(2200), Some(1024), Some(700)),
                Some((200, 1600).into())
            ),
            rect(200, 1600, 1024, 700),
            "and its size is granted"
        );
        assert_eq!(
            granted(current, (Some(1400), Some(2200), None, None), None),
            rect(1400, 2200, 800, 600),
            "a window not yet held, or a menu, goes where it asks"
        );
        assert_eq!(
            granted(current, (None, Some(10), Some(0), None), None),
            rect(200, 10, 1, 600),
            "an axis not asked for keeps its value, and nothing is smaller \
             than a pixel"
        );
    }

    /// **#427: only a position the person running a window chose is
    /// honoured**: `USPosition`, as `xterm -geometry` sets it, and not
    /// `PPosition`, which Wine sets on every window it maps.
    #[test]
    fn only_a_user_specified_position_places_an_x11_window() {
        use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
        let at = (40, 1480).into();
        let hints = |by| {
            let mut hints = WmSizeHints::new();
            hints.position = Some((by, 40, 1480));
            hints
        };
        assert_eq!(
            user_placed(Some(&hints(WmSizeHintsSpecification::UserSpecified)), at),
            Some(at),
            "xterm -geometry"
        );
        assert_eq!(
            user_placed(Some(&hints(WmSizeHintsSpecification::ProgramSpecified)), at),
            None,
            "a Proton game, placed by Wine"
        );
        assert_eq!(
            user_placed(Some(&WmSizeHints::new()), at),
            None,
            "no position"
        );
        assert_eq!(user_placed(None, at), None, "no WM_NORMAL_HINTS at all");
    }

    /// **#427: a game that maps covering a monitor goes fullscreen on the
    /// one under the pointer**, not on the one Wine calls primary, unless
    /// the person running it put it there.
    #[test]
    fn a_game_mapping_over_a_monitor_goes_fullscreen_under_the_pointer() {
        let rect = |x, y, w, h| Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into());
        let (top, bottom) = (rect(0, 0, 2560, 1440), rect(0, 1440, 2560, 1440));
        assert_eq!(
            fullscreen_on(top, false, Some(bottom)),
            bottom,
            "The Finals over DP-2, the pointer on DP-1"
        );
        assert_eq!(
            fullscreen_on(top, true, Some(bottom)),
            top,
            "placed by hand"
        );
        assert_eq!(fullscreen_on(top, false, None), top, "no pointer yet");
    }
}
