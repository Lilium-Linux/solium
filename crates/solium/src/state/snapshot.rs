//! What scripts are shown of the session: the `Snapshot` a script call is given, and a window's
//! script-facing id, title, application id, parent and modality.

use super::*;
use smithay::reexports::wayland_protocols::wp::content_type::v1::server::wp_content_type_v1;
use smithay::wayland::content_type::ContentTypeSurfaceCachedState;

pub(super) fn to_rect(rectangle: Rectangle<i32, Logical>) -> Rect {
    Rect {
        x: f64::from(rectangle.loc.x),
        y: f64::from(rectangle.loc.y),
        w: f64::from(rectangle.size.w),
        h: f64::from(rectangle.size.h),
    }
}

/// What is told of a window wherever windows are listed: to a script, to the
/// `Windows` model and to a dock that is its own program. The rest of what a
/// script is told is [`crate::script::WindowInfo`]'s own.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SeenWindow {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) app_id: String,
    pub(crate) monitor: String,
    pub(crate) focused: bool,
    pub(crate) leaving: bool,
    pub(crate) minimized: bool,
    pub(crate) modal: bool,
    pub(crate) parent: Parentage,
    pub(crate) pid: Option<u32>,
}

/// What a client says about its own size (#115): the least and the most it
/// will be, in the logical pixels of its window geometry -- the client's own
/// rectangle, with no frame round it. Zero on a side is no limit on that side,
/// as both protocols have it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Limits {
    pub(crate) min: Size<i32, Logical>,
    pub(crate) max: Size<i32, Logical>,
}

/// The most a client's limit is read as, on either side, in logical pixels.
///
/// Neither protocol bounds what a client may say, and what it says goes
/// straight into geometry: a scrolling column as wide as a minimum of
/// `i32::MAX` put the next column past the end of `i32`, and the frame's
/// insets added to that overflowed. No screen is anywhere near this, and the
/// largest sum a layout makes of a few of them is nowhere near the end of
/// `i32`. `limits::a_limit_past_any_screen_is_read_as_the_most_there_is` and
/// `real_client::client_sizes::an_xdg_limit_past_any_screen_is_read_as_the_most_there_is`.
pub(crate) const MOST: i32 = 32_767;

impl Limits {
    /// Whether the client names one size and only one: a minimum, and a
    /// maximum that is the same, on both sides. What an application's splash
    /// says (#295, `Solium::stand_aside`).
    pub(crate) fn fixed(self) -> bool {
        self.min.w > 0 && self.min.h > 0 && self.min == self.max
    }

    /// What a client said, each side over [`MOST`] read as `MOST`.
    fn said(min: Size<i32, Logical>, max: Size<i32, Logical>) -> Self {
        let side = |size: i32| size.min(MOST);
        Self {
            min: Size::from((side(min.w), side(min.h))),
            max: Size::from((side(max.w), side(max.h))),
        }
    }

    /// An X11 window's, from `WM_NORMAL_HINTS` as smithay 0.7 reads it:
    /// `X11Surface::min_size` and `max_size` (`xwayland/xwm/surface.rs:402`
    /// and `:418`), each `None` where the client left that flag unset, and
    /// converted to logical pixels by the client's scale.
    /// `limits::x11_hints_that_say_nothing_are_no_limit` in `state/tests.rs`.
    pub(crate) fn from_hints(
        min: Option<Size<i32, Logical>>,
        max: Option<Size<i32, Logical>>,
    ) -> Self {
        Self::said(min.unwrap_or_default(), max.unwrap_or_default())
    }
}

/// A client's own size limits, read where each protocol keeps them, and held
/// to [`MOST`].
///
/// **xdg: the surface's committed [`SurfaceCachedState`]**, which is the
/// struct #115 cites (`wayland/shell/xdg/mod.rs:1070` and `:1077` are its
/// `min_size` and `max_size`), and its `current` half is what is read:
/// `xdg_toplevel.set_min_size` and `set_max_size` write the *pending* half of
/// that double-buffered state (smithay 0.7,
/// `wayland/shell/xdg/handlers/surface/toplevel.rs:119-128`), and a commit
/// makes it `current`. So this reads what the client has committed, which is
/// what its buffers are drawn to -- never a size it has asked for and not yet
/// committed to.
/// `real_client::client_sizes::an_xdg_window_says_how_small_and_how_large_it_can_be`.
///
/// **X11: `WM_NORMAL_HINTS`**, through [`Limits::from_hints`].
pub(crate) fn limits_of(window: &Window) -> Limits {
    if let Some(toplevel) = window.toplevel() {
        return with_states(toplevel.wl_surface(), |states| {
            let mut cached = states.cached_state.get::<SurfaceCachedState>();
            let current = cached.current();
            Limits::said(current.min_size, current.max_size)
        });
    }
    window
        .x11_surface()
        .map_or_else(Limits::default, |surface| {
            Limits::from_hints(surface.min_size(), surface.max_size())
        })
}

/// What a window says it is showing (#71), by the name a script reads it as:
/// `"photo"`, `"video"`, `"game"`, or `"none"`.
///
/// **The surface's committed `ContentTypeSurfaceCachedState`.**
/// `wp_content_type_v1.set_content_type` writes the pending half of it and a
/// commit makes it current, so this is what the client has committed to,
/// never what it has asked for and not yet drawn. Destroying the object puts
/// `none` back on the next commit, which smithay does for us.
///
/// `"none"` is also every window that never said: an X11 window, whose
/// `wl_surface` belongs to Xwayland and is never given a content type, and a
/// Wayland one whose client does not speak the protocol -- which is most of
/// them. A type the protocol grows later reads as `"none"` until it is named
/// here, rather than as a word no script is looking for.
pub(crate) fn content_type_of(window: &Window) -> &'static str {
    let Some(surface) = window.wl_surface() else {
        return "none";
    };
    let said = with_states(&surface, |states| {
        *states
            .cached_state
            .get::<ContentTypeSurfaceCachedState>()
            .current()
            .content_type()
    });
    match said {
        wp_content_type_v1::Type::Photo => "photo",
        wp_content_type_v1::Type::Video => "video",
        wp_content_type_v1::Type::Game => "game",
        _ => "none",
    }
}

/// A limit as a layout reads it: in the same terms as the window's own `w`
/// and `h`, the frame's insets added to each side the client limited, and
/// `None` when it limited neither.
pub(crate) fn in_pane(size: Size<i32, Logical>, insets: Insets) -> Option<Size<i32, Logical>> {
    if size.w <= 0 && size.h <= 0 {
        return None;
    }
    let side = |own: i32, frame: i32| {
        if own > 0 {
            own.saturating_add(frame)
        } else {
            0
        }
    };
    Some(Size::from((
        side(size.w, insets.horizontal()),
        side(size.h, insets.vertical()),
    )))
}

/// An X11 name as far as its first NUL. `WM_CLASS` is two names with a NUL
/// after each, and nothing keeps an application from writing three: the
/// second then came with a NUL inside it, which no Wayland message carries,
/// and sending it as an app id ended the compositor.
/// `x11_names::a_name_ends_at_its_first_nul`.
fn up_to_nul(mut name: String) -> String {
    if let Some(end) = name.find('\0') {
        name.truncate(end);
    }
    name
}

impl Solium {
    /// A window's application id, as the client set it.
    pub(crate) fn window_app_id(&self, window: &Window) -> String {
        window
            .toplevel()
            .map(ToplevelSurface::wl_surface)
            .and_then(|surface| {
                with_states(surface, |states| {
                    states
                        .data_map
                        .get::<XdgToplevelSurfaceData>()
                        .and_then(|data| data.lock().ok())
                        .and_then(|attributes| attributes.app_id.clone())
                })
            })
            .unwrap_or_default()
    }

    /// What a script calls a window's application: its xdg `app_id`, or an
    /// X11 window's `WM_CLASS` class, which is what X11 has instead.
    ///
    /// Not [`Self::window_app_id`], which answers nothing for an X11 window.
    /// A script matching an application by name -- `tiling.client_size_ignore`
    /// -- has to be able to name an XWayland one too.
    pub(crate) fn script_app_id(&self, window: &Window) -> String {
        if window.toplevel().is_some() {
            return self.window_app_id(window);
        }
        window
            .x11_surface()
            .map(|x11| up_to_nul(x11.class()))
            .unwrap_or_default()
    }

    /// A client's own size limits in its pane's outer terms, the frame's
    /// insets added: what a floating drag of it is held to (#115). See
    /// `input::resize::drag_rect`, and
    /// `real_client::client_sizes::a_floating_drag_is_held_to_what_the_client_accepts`.
    ///
    /// None at all, both ways, where the user has said not to believe it:
    /// `floating.client_limits = "ignore"`, or its application named in
    /// `tiling.client_size_ignore`, which `sizes.lua` hands over with
    /// `client_sizes`. See [`crate::script::ClientSizes`], and
    /// `real_client::client_sizes::a_floating_drag_of_an_application_not_believed_is_not_held`.
    pub(crate) fn outer_limits(&self, window: &Window) -> (Size<i32, Logical>, Size<i32, Logical>) {
        if !self.client_sizes.believes(&self.script_app_id(window)) {
            return (Size::default(), Size::default());
        }
        let limits = limits_of(window);
        let insets = self
            .panes
            .id_of(window)
            .map_or(Insets::NONE, |pane| self.insets_of(pane));
        (
            in_pane(limits.min, insets).unwrap_or_default(),
            in_pane(limits.max, insets).unwrap_or_default(),
        )
    }

    /// Tell the layouts that a client's own size limits changed (#115), if
    /// they did.
    ///
    /// Through `trigger_relayout`, which is how a change to what a layout
    /// decides with is told everywhere else -- `modal_changed`,
    /// `parent_changed` -- so the layout re-runs from a snapshot that already
    /// has the new limits in it and nothing else is new to learn.
    ///
    /// **Once for each change, not once for each commit.** A client commits
    /// every frame it draws, and the limits are in every commit's state
    /// whether they changed or not: re-laying out the desktop on each of those
    /// is sixty relayouts a second for a video playing. So the pane keeps what
    /// the layouts were last told and this compares with it.
    /// `real_client::client_sizes::a_change_of_minimum_is_told_once`.
    ///
    /// **Recorded and not told for a window whose `open` is still to come**:
    /// one its application opened, before that application's first frame. The
    /// `open` carries the limits in the window's row, and a `layout` ahead of
    /// it would be a pass for a window no layout has heard of. A window
    /// launched with `spawn` had its `open` at the launch, so its first
    /// limits are told like any change -- and that is the `layout` in which
    /// `tiling.lua` places it again if the tile it was given cannot hold it.
    /// `real_client::client_sizes::a_window_that_opens_with_a_minimum_hears_it_once`
    /// and `a_launched_window_whose_minimum_does_not_fit_goes_where_overflow_says`.
    ///
    /// Called on every commit of a window's root surface, and on X11's
    /// `WM_NORMAL_HINTS` changing, since an X11 client says it with a property
    /// rather than a commit.
    pub(crate) fn notice_limits(&mut self, window: &Window) {
        let Some(pane) = self.panes.id_of(window) else {
            return;
        };
        let limits = limits_of(window);
        let Some(held) = self.panes.get_mut(pane) else {
            return;
        };
        if held.limits() == limits {
            return;
        }
        held.set_limits(limits);
        // Launched and adopted, or shown -- which for a window its
        // application opened is the moment `show_if_new` sends its `open`.
        // See `Pane::adopted`.
        if !held.adopted() && !crate::present::was_shown(held) {
            return;
        }
        tracing::debug!(
            pane = pane.get(),
            min = ?limits.min,
            max = ?limits.max,
            "a client changed how small or large it can be"
        );
        self.trigger_relayout();
    }

    /// A window's title, as the client set it.
    pub(crate) fn window_title(&self, window: &Window) -> String {
        window
            .toplevel()
            .map(ToplevelSurface::wl_surface)
            .and_then(|surface| {
                with_states(surface, |states| {
                    states
                        .data_map
                        .get::<XdgToplevelSurfaceData>()
                        // A poisoned lock means another thread panicked while
                        // holding it. Showing no title beats propagating that.
                        .and_then(|data| data.lock().ok())
                        .and_then(|attributes| attributes.title.clone())
                })
            })
            .unwrap_or_default()
    }

    /// A window's script-facing identity: the id of the pane it is inside.
    ///
    /// It belongs to the pane rather than to the surface, which is what lets it
    /// exist before the surface does — a script told about a window while its
    /// application was still starting is still talking about the same window
    /// once the application arrives, because nothing was replaced.
    ///
    /// Zero means a window the compositor is not tracking. Every window it maps
    /// gets a pane on the same line, so in practice this is a window Smithay
    /// put in the space behind our back, and a script can do nothing with it
    /// anyway.
    pub(crate) fn window_id(&self, window: &Window) -> u64 {
        self.panes.id_of(window).map_or(0, crate::pane::PaneId::get)
    }

    /// What the compositor looks like right now, as a script sees it.
    ///
    /// Built fresh per dispatch and handed over by value: a script holding a
    /// stale view of the windows is the mirror-of-state bug that cost this
    /// project a week in its previous life.
    pub(crate) fn snapshot(&self) -> Snapshot {
        let cursor = self
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .unwrap_or_default();
        let windows = self.window_infos();

        let active = self.active_output();
        let primary = self.primary_output();
        let monitors = self
            .space
            .outputs()
            .map(|output| crate::script::MonitorInfo {
                name: output.name(),
                area: self.work_area_on(output).map(to_rect).unwrap_or_default(),
                whole: self
                    .space
                    .output_geometry(output)
                    .map(to_rect)
                    .unwrap_or_default(),
                scale: output.current_scale().fractional_scale(),
                focused: active.as_ref() == Some(output),
                primary: primary.as_ref() == Some(output),
                transform: format!("{:?}", output.current_transform()).to_lowercase(),
                off: self.power.is_off(output),
            })
            .collect();

        Snapshot {
            now: self.clock.now(),
            windows,
            monitors,
            apps: std::rc::Rc::clone(&self.apps),
            locked: self.lock.is_some(),
            notifications: self.services.notifications.view(),
            audio: self.services.audio.view(),
            tray: self.services.tray.view(),
            media: self.services.media.seen(self.clock.now()),
            system: self.services.system.views(),
            keyboard: self.keyboard.clone(),
            shortcuts_owner: self.shortcuts_owner(),
            work_area: self.work_area().map(to_rect).unwrap_or_default(),
            cursor: (cursor.x, cursor.y),
            pointer_window: self.window_pointed(),
            screens: self.screens(),
            bodies: self.bodies.seen(),
            text_input: self.text_field(),
            problems: self
                .effects
                .problems()
                .iter()
                .map(|problem| crate::script::ProblemRow {
                    effect: problem.effect.clone(),
                    file: problem.file.display().to_string(),
                    line: problem.line,
                    column: problem.column,
                    message: problem.message.clone(),
                    severity: match problem.severity {
                        solium_effects::spec::Severity::Error => "error",
                        solium_effects::spec::Severity::Warning => "warning",
                    },
                })
                .collect(),
        }
    }

    /// The windows of [`Self::snapshot`], and only them.
    ///
    /// Topmost first, which is the order a hit test wants.
    ///
    /// Built from panes, not from the space: this is the list scripts place,
    /// so a window that exists but has no client yet has to be in it or the
    /// layout will never give it anywhere to be.
    pub(crate) fn window_infos(&self) -> Vec<crate::script::WindowInfo> {
        let now = self.clock.now();
        let focused = self.focused_window();
        self.panes
            .iter()
            .rev()
            .filter(|pane| self.lists(pane))
            .map(|pane| {
                let outer = self.pane_outer(pane);
                // Where it is going, for a script: the size its client was
                // last asked for until it draws it (#431). What is drawn
                // stays `outer`.
                let asked = self.asked_outer(pane);
                // The two match keys a rule reads that nothing else here
                // says, from where the rules read them, so a rule can be
                // tried in Lua first: `real_client::sol_windows_carries_every_window_match_key`.
                let facts = self.window_facts(pane.id(), crate::effect::rules::Keys::default());
                let seen = self.seen(pane, focused.as_ref());
                WindowInfo {
                    id: seen.id,
                    rect: to_rect(asked),
                    drawn: Drawn {
                        slot: outer,
                        frame: self.drawn_at(pane, outer, now),
                    },
                    title: seen.title,
                    focused: seen.focused,
                    monitor: seen.monitor,
                    modal: seen.modal,
                    parent: seen.parent,
                    leaving: seen.leaving,
                    minimized: seen.minimized,
                    above: pane.above(),
                    icon: self.toplevels.icon(pane.id().get()).map(to_rect),
                    app_id: seen.app_id,
                    // Read live rather than from what the layouts were last
                    // told, so the `open` of a window whose client said so
                    // before its first buffer -- every X11 window, and an xdg
                    // one launched outside `spawn` -- is decided with its
                    // limits in hand. A pane with no client has said nothing.
                    // `real_client::client_sizes::a_window_that_opens_with_a_minimum_hears_it_once`.
                    min: pane.client().and_then(|window| {
                        in_pane(limits_of(window).min, self.insets_of(pane.id()))
                    }),
                    max: pane.client().and_then(|window| {
                        in_pane(limits_of(window).max, self.insets_of(pane.id()))
                    }),
                    cramped: pane.cramped(),
                    shown: crate::present::was_shown(pane),
                    fullscreen: facts.fullscreen,
                    maximized: facts.maximized,
                    style: facts.style,
                    client_side: facts.client_side,
                    blur_region: pane.client().and_then(Window::wl_surface).is_some_and(
                        |surface| crate::background_effect::region_of(&surface).is_some(),
                    ),
                    // `None` for a Wayland window -- there is no
                    // `_NET_WM_WINDOW_TYPE` to have read -- never `"normal"`
                    // standing in for "not X11", which is what would let a
                    // window rule mistake the one for the other.
                    x11_type: pane
                        .client()
                        .and_then(Window::x11_surface)
                        .map(|x11| crate::xwayland::window_type_name(x11.window_type()).to_owned()),
                    accepts_input: pane
                        .client()
                        .and_then(Window::x11_surface)
                        .and_then(|x11| x11.hints())
                        .and_then(|hints| hints.input)
                        .unwrap_or(true),
                    // `WM_CLASS`'s two fields, for a window rule (#56)
                    // and for `config.x11.hidden`'s own match in
                    // `xwayland::map_window_request` -- read directly
                    // off the surface rather than cached here, the same
                    // as `x11_type` above. `None` for a Wayland window,
                    // which has no `WM_CLASS` to have read.
                    class: pane
                        .client()
                        .and_then(Window::x11_surface)
                        .map(|x11| up_to_nul(x11.class())),
                    instance: pane
                        .client()
                        .and_then(Window::x11_surface)
                        .map(|x11| up_to_nul(x11.instance())),
                    // Read live, like `min` and `max`: a client says it
                    // with a commit, and the next snapshot has it. A
                    // reserved slot has no client to have said anything.
                    content_type: pane.client().map_or("none", content_type_of),
                    pid: seen.pid,
                    // What its frame takes of `rect` right now (#435).
                    insets: self.insets_of(pane.id()),
                }
            })
            .collect()
    }

    /// The same windows in the same order, each with only what the `Windows`
    /// model and the lists a dock reads say of it: what every pass walks, so
    /// it works out none of the geometry, limits and style a script is also
    /// told (#216).
    pub(crate) fn seen_windows(&self) -> Vec<SeenWindow> {
        let focused = self.focused_window();
        self.panes
            .iter()
            .rev()
            .filter(|pane| self.lists(pane))
            .map(|pane| self.seen(pane, focused.as_ref()))
            .collect()
    }

    /// Whether a pane is a window scripts are told of.
    fn lists(&self, pane: &Pane) -> bool {
        // The remains of a window whose client has gone, fading out.
        // Never listed, in any event, and not under `reserves_a_slot`
        // below: a layout handed one places it and `adopt` puts it
        // into a tree -- an immortal invisible tile, since nothing
        // sends a second `close`. Its `close` went out while it was
        // still the window it had been (`Self::depart`).
        //
        // **Belt and braces, and said so.** Every such pane is also
        // `gone`, which the filter further down already leaves out, so
        // no test fails without this line; it holds for a pane that is
        // `Leaving` by any later route that forgets to mark it.
        if pane.ghost() {
            return false;
        }
        // A pane whose application has not arrived is in this list --
        // that is what makes the layout reserve its place before there
        // is anything to put in it. Unless it was asked not to: a
        // window that takes no slot until it is really there is a
        // setting, because which of the two reads better is taste.
        if pane.client().is_none() && !self.loading.reserves_a_slot {
            return false;
        }
        // A menu, a tooltip, a drag icon. On screen and under the
        // pointer, but not a window: a layout given one reserves a
        // slot for it and reflows the desktop around something that
        // will be gone in a moment.
        if !pane.managed() {
            return false;
        }
        // A window scripts have been told has gone, in any event after
        // that one: its pane is only waiting for `sync_panes` to retire
        // it. Listed, it was a window a layout could place or `adopt`
        // put back into a tree. `close`'s own snapshot still lists it,
        // so a script can ask which window it was. See
        // `adopt_in_the_frame_a_window_went_keeps_no_leaf_for_it`.
        if pane.gone() && self.closing != Some(pane.id()) {
            return false;
        }
        true
    }

    /// What every reader of the window list is told of `pane`, with `focused`
    /// the window that has the keyboard.
    fn seen(&self, pane: &Pane, focused: Option<&Window>) -> SeenWindow {
        SeenWindow {
            id: pane.id().get(),
            // What the user asked for, until the client has an opinion.
            title: pane.client().map_or_else(
                || pane.program().unwrap_or_default().to_owned(),
                |window| self.window_title(window),
            ),
            app_id: pane
                .client()
                .map(|window| self.script_app_id(window))
                .unwrap_or_default(),
            monitor: self
                .output_of(self.pane_outer(pane))
                .map(|output| output.name())
                .unwrap_or_default(),
            focused: pane.client().is_some() && focused == pane.client(),
            // From `closing` until the window is given back, and in
            // `close`'s own snapshot, which still lists the window so a
            // script can ask which one it was. That includes a client
            // that closed itself and was never `closing`, because
            // `trigger_close` marks every pane it tells scripts about
            // as gone, and a gone pane is leaving. See
            // `WindowInfo::leaving` and
            // `the_window_list_says_which_windows_are_leaving`.
            leaving: pane.leaving(),
            minimized: pane.minimized(),
            // A pane with no client yet is a reserved slot, and a
            // reserved slot has no client to have said either of these
            // things -- so it is an ordinary window until one arrives,
            // and the `modal_changed` that arrives with it re-runs the
            // layout.
            modal: pane.client().is_some_and(|window| self.is_modal(window)),
            parent: pane
                .client()
                .map_or(Parentage::None, |window| self.parent_of(window)),
            pid: pane.client().and_then(|window| self.window_pid(window)),
        }
    }

    /// Whether a layout should float this window over the one waiting on it.
    ///
    /// Two protocols, one question, and they are not symmetrical: Wayland has a
    /// flag that means exactly this, and X11 does not, so the X11 side reads
    /// the window type instead. The whole of that argument is in
    /// `xwayland::floats_over_its_parent`; what is here is only the lookup.
    pub(super) fn is_modal(&self, window: &Window) -> bool {
        if let Some(toplevel) = window.toplevel() {
            return with_states(toplevel.wl_surface(), |states| {
                states
                    .data_map
                    .get::<XdgToplevelSurfaceData>()
                    // A poisoned lock is a panic somewhere else in this
                    // process, and the honest answer to "is this modal" at that
                    // point is "no" -- an ordinary window, laid out the
                    // ordinary way. `unwrap` here would turn one panic into
                    // two, in a compositor with nothing to restart it.
                    .and_then(|data| data.lock().ok())
                    .is_some_and(|attributes| attributes.modal)
            });
        }
        window
            .x11_surface()
            .is_some_and(|surface| crate::xwayland::floats_over_its_parent(surface.window_type()))
    }

    /// A parent that was found, as a script sees it.
    ///
    /// `Unknown` for a pane that is on its way out, which is not a special case
    /// so much as the honest reading of it: [`Self::trigger_close`] runs while
    /// the dying pane is still in `panes`, because a script has to be able to
    /// ask which window it was. Answer `Window` there and the dialog it was
    /// waiting on is centred on the rect of a window that is going away — and
    /// the close pass is the last one, so nothing runs again to move it off.
    /// "Named, and cannot be pointed at" is exactly what `Unknown` means.
    fn parented(&self, pane: crate::pane::PaneId) -> Parentage {
        if self.closing == Some(pane) {
            return Parentage::Unknown;
        }
        Parentage::Window(pane.get())
    }

    /// Which window this one belongs to, as far as this compositor can tell.
    ///
    /// The distinction [`Parentage`] exists for is made here and only here: a
    /// parent that was named and cannot be found is `Unknown`, and a parent
    /// that was never named is `None`. Both end up as "no rect to centre on" in
    /// a layout, but only one of them means something has gone missing.
    pub(super) fn parent_of(&self, window: &Window) -> Parentage {
        if let Some(toplevel) = window.toplevel() {
            let Some(parent) = toplevel.parent() else {
                return Parentage::None;
            };
            return self
                .window_for(&parent)
                .and_then(|window| self.panes.id_of(&window))
                .map_or(Parentage::Unknown, |pane| self.parented(pane));
        }

        let Some(surface) = window.x11_surface() else {
            return Parentage::None;
        };
        // `WM_TRANSIENT_FOR`, which smithay reads at `CreateNotify` and again
        // on every property change. It holds an X11 window id rather than a
        // surface, so the match is against the id side -- and a client that
        // points it at the root window, which is a common way of saying "I am
        // transient for the session", names an id no element here has and comes
        // out `Unknown`. That is the right answer: there is no window to centre
        // on.
        let Some(parent) = surface.is_transient_for() else {
            return Parentage::None;
        };
        self.space
            .elements()
            .find(|element| {
                element
                    .x11_surface()
                    .is_some_and(|surface| surface.window_id() == parent)
            })
            .and_then(|element| self.panes.id_of(element))
            .map_or(Parentage::Unknown, |pane| self.parented(pane))
    }
}

#[cfg(test)]
mod x11_names {
    #[test]
    fn a_name_ends_at_its_first_nul() {
        assert_eq!(super::up_to_nul("b\0c".to_owned()), "b");
        assert_eq!(super::up_to_nul("firefox".to_owned()), "firefox");
        assert_eq!(super::up_to_nul("\0".to_owned()), "");
    }
}
