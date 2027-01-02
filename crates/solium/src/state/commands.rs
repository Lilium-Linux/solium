//! The scripts' side: starting and reloading them; running a key binding, a click, a drop or a
//! wheel turn through them; telling them to relay out, that the monitors changed, or that a
//! reload restored them; and `apply`, which carries out the commands they answer with.

use super::*;

/// How many rounds of `done`s one dispatch tells, each round the attempts the
/// round before it settled, before it leaves the rest to the next dispatch.
/// `real_client::reflow_on_close::hosted::a_done_that_acts_again_each_time_it_is_told_costs_rounds_not_the_session`.
pub(super) const ATTEMPT_ROUNDS: usize = 16;

/// The pure decision behind
/// [`Solium::warn_about_unwatched_configured_paths`]: which of `configured`
/// is not covered by `roots` *and* has not already been added to `warned` --
/// inserting into `warned` as it goes, so a path seen on an earlier reload is
/// not returned again.
///
/// Split out the same way `crate::autoreload::resolve_roots` is split from
/// `watch_roots`: a test drives this with plain `PathBuf`s it makes up,
/// rather than a real pane style or shell scene that would have to resolve
/// against the filesystem to be worth anything.
/// `tests::an_unwatched_path_is_returned_once`,
/// `tests::a_watched_path_is_never_returned`,
/// `tests::an_already_warned_path_is_not_returned_again`.
fn newly_unwatched_paths(
    configured: Vec<std::path::PathBuf>,
    roots: &[std::path::PathBuf],
    warned: &mut std::collections::HashSet<std::path::PathBuf>,
) -> Vec<std::path::PathBuf> {
    configured
        .into_iter()
        .filter(|path| !crate::autoreload::path_is_watched(path, roots))
        .filter(|path| warned.insert(path.clone()))
        .collect()
}

/// An effect bound to be played on a window: what a geometry carries of it.
#[derive(Debug)]
pub(super) struct BoundToPlay {
    pub(super) params: crate::effect::geometry::Params,
    pub(super) pixels: crate::effect::geometry::Params,
    pub(super) bleed: f64,
    pub(super) warnings: Vec<String>,
}

/// [`Solium::bound_to_play`], of a host: what `--check` binds with too.
/// `check::tests::what_effects_on_names_is_checked`.
pub(super) fn bind_to_play(
    effects: &crate::effect::host::Host,
    limit: usize,
    name: &str,
    params: &[(String, solium_effects::spec::Value)],
) -> Option<(std::path::PathBuf, Result<BoundToPlay, String>)> {
    let loaded = effects.latest(name)?;
    let other = loaded
        .spec()
        .pixels
        .as_deref()
        .and_then(|other| effects.latest(other));
    let has = |spec: &solium_effects::spec::EffectSpec, param: &str| {
        spec.params.iter().any(|(name, _)| name == param)
    };
    let pixels_have = |param: &str| other.is_some_and(|other| has(other.spec(), param));
    let mine: Vec<_> = params
        .iter()
        .filter(|(param, _)| has(loaded.spec(), param) || !pixels_have(param))
        .cloned()
        .collect();
    let theirs: Vec<_> = params
        .iter()
        .filter(|(param, _)| pixels_have(param))
        .cloned()
        .collect();
    let bind = || {
        let bound = loaded.bind(&mine).map_err(|problem| problem.message)?;
        let params = crate::effect::geometry::packed(&bound.params, limit)?;
        // A folder's own frag reads its own params.
        let pixels = match other {
            None => params,
            Some(other) => {
                crate::effect::host::pack_pixels(other, &theirs, limit).map_err(|problem| {
                    format!("its pixels, `{}`: {}", other.name(), problem.message)
                })?
            }
        };
        Ok(BoundToPlay {
            params,
            pixels,
            bleed: bound.bleed,
            warnings: bound
                .warnings
                .into_iter()
                .map(|warning| warning.message)
                .collect(),
        })
    };
    Some((loaded.file().to_owned(), bind()))
}

impl Solium {
    /// Turn what a script aimed at into what the compositor holds: the
    /// anchor, and the effect folder through the host, its params bound and
    /// packed, its axis resolved once, its seed and policies.
    ///
    /// The one place a surface's *name* becomes a [`crate::scripted::SurfaceId`]
    /// — which is what makes an anchor `Copy` and a `Frame` still cheap to
    /// blend. A name nobody has declared loses the effect and not the window,
    /// the same failure an anchor that stops resolving already has, and it says
    /// so once rather than every frame.
    ///
    /// The folder is wanted (`"present"`, added to what earlier presents
    /// want, so a second genie naming another effect does not drop the
    /// first's mid-flight) and loaded at once. One nobody has carries no
    /// effect ([`crate::effect::host::EffectId::NONE`]) and is drawn by its
    /// `failed`, undeformed by default; params that do not bind, or pack past
    /// `effects.limits.params`, are a problem on the overlay and the window
    /// is drawn undeformed. A param the effect its `pixels` names has, and it
    /// does not, is that effect's, packed with it for its frag; one both
    /// have is both's (Task 29).
    /// `tests::real_client::a_present_deform_is_a_file`,
    /// `tests::real_client::a_present_through_a_pixels_effect_reads_the_params_it_blends`,
    /// `tests::real_client::a_geometry_effect_with_twelve_params_presents_under_a_raised_limit`,
    /// `tests::real_client::effects_present_is_the_default_a_deform_overrides`.
    pub(super) fn aimed(
        &mut self,
        pane: crate::pane::PaneId,
        deform: &crate::script::DeformSpec,
    ) -> Option<present::Deform> {
        use crate::effect::geometry;
        use crate::effect::host::{EffectId, Problem};
        use crate::effect::settings::PresentReload;
        let anchor = match &deform.aim {
            crate::script::Aim::Rect(rect) => {
                present::Anchor::Rect(present::logical((rect.x, rect.y), (rect.w, rect.h)))
            }
            crate::script::Aim::Window(id) => present::Anchor::Pane(*id),
            crate::script::Aim::Own => present::Anchor::Own,
            crate::script::Aim::Surface(name) => match self.surfaces.named(name) {
                Some(id) => present::Anchor::Surface(id),
                None => {
                    tracing::warn!(
                        surface = name,
                        "no surface by that name to aim at, drawing the window undeformed"
                    );
                    return None;
                }
            },
        };
        let name = deform.effect.as_str();
        let failed = deform.failed.unwrap_or(self.effect_settings.present.failed);
        let on_reload = deform
            .on_reload
            .unwrap_or(self.effect_settings.present.on_reload);
        self.effects.add_wanted("present", [name.to_owned()]);
        // The newest version: one still waiting for its frag to compile is
        // drawn under the id it runs under from the next `prepare`, which
        // compiles it first; else the one that runs
        // (`tests::real_client::a_geometry_with_a_frag_presents_before_it_compiled`).
        let found = self.effects.upcoming(name);
        let running = self
            .effects
            .effect(name)
            .filter(|_| !self.effects.has_pending(name));
        // The axis, once, from where the window is drawn and where its
        // target is now: `"auto"` (and none) the side the target lies on,
        // kept for the whole flight.
        let axis = match deform.axis.as_deref() {
            Some(word) if word != "auto" => {
                solium_effects::Axis::from_name(word).unwrap_or_default()
            }
            _ => {
                let drawn = self
                    .pane_outer_of(pane)
                    .map(|outer| self.drawn(pane, outer));
                let drawn = drawn
                    .and_then(|drawn| Some((drawn.rect, self.anchor_rect(pane, &drawn, anchor)?)));
                drawn.map_or_else(solium_effects::Axis::default, |(from, to)| {
                    geometry::auto_axis(present::for_effects(from), present::for_effects(to))
                })
            }
        };
        let geometry = |effect, params, pixels| present::Geometry {
            effect,
            progress: deform.progress,
            params,
            pixels,
            axis,
            seed: deform.seed.unwrap_or(0.0),
            failed,
            on_reload,
            plays: present::Plays::Present,
            // A present measures how far the window is into its target, a
            // leaving's progress.
            direction: -1.0,
            lens: deform
                .perspective
                .unwrap_or(self.effect_settings.perspective),
            bleed: 0.0,
            grab: (0.5, 0.5),
            lag: (0.0, 0.0),
            back: present::Back::Mirrored,
        };
        let Some(id) = found else {
            tracing::warn!(
                effect = name,
                "no geometry effect by that name loaded, drawing the window by its `failed`"
            );
            return Some(present::Deform {
                effect: geometry(
                    EffectId::NONE,
                    geometry::Params::default(),
                    geometry::Params::default(),
                ),
                anchor,
            });
        };
        // Its own problems, said again for this present or mended by it.
        let label = format!("present:{name}");
        self.effects.clear_problems_of(&label);
        // `back` is the present's own, unless the effect has a param of that
        // name.
        let own = self.effects.latest(name).is_some_and(|loaded| {
            loaded
                .spec()
                .params
                .iter()
                .any(|(param, _)| param == "back")
        });
        let (backs, params): (Vec<_>, Vec<_>) = deform
            .params
            .iter()
            .cloned()
            .partition(|(param, _)| !own && param == "back");
        let back = backs
            .first()
            .map_or(Ok(present::Back::Mirrored), |(_, said)| {
                crate::effect::bend::plain_back(said)
            });
        let (file, bound) = self.bound_to_play(name, &params)?;
        let (played, back) = match bound.and_then(|played| Ok((played, back?))) {
            Ok(both) => both,
            Err(message) => {
                self.effects.push_problem(Problem::error(
                    &label,
                    &file,
                    None,
                    format!("present: {message}"),
                ));
                return None;
            }
        };
        for warning in &played.warnings {
            self.effects.push_problem(Problem::warning(
                &label,
                &file,
                format!("present: {warning}"),
            ));
        }
        if let Some(held) = self.panes.get_mut(pane) {
            let meshes = held.meshes_mut();
            // A version still compiling is not pinned: the id answers for
            // it once it runs.
            meshes.pinned = running.filter(|_| on_reload == PresentReload::Keep);
            // A present of its own: what it refuses is said again
            // (`tests::real_client::a_present_refused_for_its_popups_alone_is_said_once`).
            meshes.begin();
        }
        let mut effect = geometry(id, played.params, played.pixels);
        effect.bleed = played.bleed;
        effect.back = back;
        Some(present::Deform { effect, anchor })
    }

    /// `name`'s newest version, bound with `params` to be played on a window:
    /// its own params packed, and those of the effect its `pixels` names
    /// packed with that one, and the room its pixels draw in; or why it
    /// cannot be. With the file a problem of it is at. None when nothing by
    /// that name is loaded.
    /// `tests::real_client::a_present_through_a_pixels_effect_reads_the_params_it_blends`.
    pub(super) fn bound_to_play(
        &self,
        name: &str,
        params: &[(String, solium_effects::spec::Value)],
    ) -> Option<(std::path::PathBuf, Result<BoundToPlay, String>)> {
        bind_to_play(
            &self.effects,
            self.effect_settings.limits.params,
            name,
            params,
        )
    }

    /// Put back the windows a membership change has just moved.
    ///
    /// **What happens when membership changes while things are animating**, and
    /// the reason it is not a jump. A window sent to another workspace leaves
    /// one selection for another, and the difference between the two shifts
    /// lands on it between one frame and the next; this displaces its own
    /// transform by exactly that much, so the frame after the change draws it
    /// where the frame before did, and animates it home.
    ///
    /// Only windows. A surface joining a selection has no transform of its own
    /// to displace — there is nowhere to put one, and the case it would cover
    /// (a wallpaper changing desk) is not a thing a desk does. A selection that
    /// names a monitor is not rebased either: what is on a screen changes
    /// because the *user* dragged a window across a bezel, which no declaration
    /// observes.
    fn keep_displaced(
        &mut self,
        displaced: &crate::group::Displaced,
        now: std::time::Duration,
        animation: crate::script::AnimationSpec,
    ) {
        if displaced.is_empty() {
            return;
        }
        for (id, by) in displaced {
            let Some(pane) = self.panes.by_script_id(*id) else {
                continue;
            };
            // Not a window whose client has gone: it is drawn under the
            // selections it was in when it went, by name, which no membership
            // change touches, so nothing moved it and there is nothing to put
            // back. Rebased, it was displaced twice, and glided out from under
            // its desk while it faded.
            // `a_window_that_left_keeps_the_shift_its_desk_had`.
            if pane.ghost() {
                continue;
            }
            // Nor a minimized window put away: it is drawn nowhere, so there
            // is nothing to keep looking where it was, and a rebase is a
            // transform playing, which would draw it again (#30,
            // `Solium::minimized_away`).
            if self.minimized_away(pane, now) {
                continue;
            }
            let outer = self.pane_outer(pane);
            present::rebase(pane, outer, *by, now, animation.duration, animation.easing);
        }
        self.redraw = true;
    }

    /// Run whatever a key combination is bound to, and apply what it asked for.
    pub(crate) fn trigger(&mut self, combo: &str) -> bool {
        let snapshot = self.snapshot();
        // Taken out for the call so no part of the compositor is borrowed while
        // Lua runs, and a script cannot re-enter the seat mid-dispatch.
        let Some(mut scripts) = self.scripts.take() else {
            return false;
        };
        let outcome = scripts.key(combo, snapshot);
        self.scripts = Some(scripts);

        let handled = outcome.handled;
        self.apply(outcome);
        handled
    }

    /// Give a pointer press to the mode that owns input.
    pub(crate) fn trigger_click(&mut self, x: f64, y: f64) -> bool {
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return false;
        };
        let outcome = scripts.click(x, y, snapshot);
        self.scripts = Some(scripts);

        let handled = outcome.handled;
        self.apply(outcome);
        handled
    }

    /// Apply what a script asked for, after whatever the window manager
    /// answered before it that nobody was waiting for: answers are applied
    /// in the order they came.
    pub(crate) fn apply(&mut self, outcome: Outcome) {
        self.apply_late();
        self.apply_answer(outcome);
    }

    /// Apply the window manager's answers that came with nobody waiting for
    /// them ([`Scripts::late`]), oldest first.
    pub(crate) fn apply_late(&mut self) {
        while let Some(late) = self
            .scripts
            .as_mut()
            .and_then(|scripts| scripts.late.pop_front())
        {
            // The answer to a window's fullscreen or maximise is applied as
            // `Self::tell_change` applies one in time.
            let telling = self.telling_change;
            self.telling_change = telling || late.change;
            self.apply_answer(late.outcome);
            self.telling_change = telling;
        }
    }

    /// Apply one answer.
    fn apply_answer(&mut self, outcome: Outcome) {
        self.dispatching += 1;
        // Anything a script asked for changes what is on screen, and almost
        // all of it starts an animation. Damage-driven rendering only draws
        // when something says it must, and a transform created here says
        // nothing on its own — so without this the animation does not advance
        // until some *unrelated* damage happens to wake the loop, at which
        // point it jumps straight to wherever the clock says it should be.
        //
        // That is the whole of "sometimes the animation is instant, sometimes
        // too fast, sometimes right": it was running at the mercy of whatever
        // else happened to be redrawing.
        if !outcome.commands.is_empty() {
            self.redraw = true;
        }
        // Whether a placement below changed what a window says about being
        // cramped. See the end of this function.
        let mut cramped_changed = false;

        if let Some(grab) = outcome.grab
            && grab != self.script_grab
        {
            self.script_grab = grab;
            tracing::debug!(grab, "script input grab changed");
        }
        if let Some(status) = outcome.status
            && status != self.status
        {
            tracing::debug!(status, "mode changed");
            self.status = status;
            // `Solium.status` is published only from a frame, same as every
            // other model; a binding that only calls `status` must still
            // ask for one, not rely on a command alongside it.
            self.redraw = true;
        }

        let now = self.clock.now();
        for command in outcome.commands {
            match command {
                Command::Present {
                    id,
                    rect,
                    opacity,
                    client_opacity,
                    matrix,
                    deform,
                    z,
                    pivot,
                    animation,
                    channels,
                } => {
                    let Some(pane_id) = self.panes.by_script_id(id).map(Pane::id) else {
                        continue;
                    };
                    // Put away into its item, it has a way of going already:
                    // what a configuration plays for any other window would
                    // still be on it as it comes out again.
                    // `tests::real_client::reflow_on_close::flights::what_plays_for_a_minimized_window_is_not_played_over_its_flight`.
                    if self.goes_home(pane_id) {
                        continue;
                    }
                    let deform = deform.and_then(|deform| self.aimed(pane_id, &deform));
                    let Some(pane) = self.panes.get(pane_id) else {
                        continue;
                    };
                    let outer = self.pane_outer(pane);
                    let rect = rect.map_or_else(
                        || outer.to_f64(),
                        |rect| present::logical((rect.x, rect.y), (rect.w, rect.h)),
                    );
                    let target = Frame {
                        matrix: matrix.unwrap_or(crate::mat4::Mat4::IDENTITY),
                        rect,
                        // A script's rectangle is a picture of the window it
                        // moves there -- a thumbnail is the window made small
                        // -- so it is zoomed by what it is over the window's
                        // own rectangle. See `Frame::zoom`.
                        zoom: Frame::zoom_of(rect, outer),
                        opacity: opacity.unwrap_or(1.0),
                        // The client's own, inside the pane: a style's layer
                        // behind it shows through as it fades (#296).
                        client_opacity: client_opacity.unwrap_or(1.0),
                        deform,
                        // Both arrive resolved: `script::depth_from` and
                        // `script::pivot_from` hold the defaults, so a table
                        // mentioning neither key produces them there rather
                        // than here. Still spelled out rather than
                        // `..Frame::real(outer)`, because a struct update
                        // would take whatever field is added next without
                        // anyone looking at this line again.
                        z,
                        pivot,
                    };
                    present::present(
                        pane,
                        outer,
                        target,
                        now,
                        animation.duration,
                        animation.easing,
                        channels.map(|channels| channels.map(|spec| (spec.duration, spec.easing))),
                    );
                }
                Command::PresentFrom {
                    id,
                    rect,
                    opacity,
                    client_opacity,
                    animation,
                    channels,
                    deform,
                } => {
                    let Some(pane_id) = self.panes.by_script_id(id).map(Pane::id) else {
                        continue;
                    };
                    // The plain opening, of a window `effects.on.open` is
                    // already bringing in: its effect plays on, over where
                    // the window lives now
                    // (`tests::real_client::reflow_on_close::transitions::a_layout_opening_a_window_elsewhere_keeps_its_effect`).
                    if deform.is_none()
                        && let Some(pane) = self.panes.get(pane_id)
                        && present::opening_elsewhere(pane, self.pane_outer(pane), now)
                    {
                        continue;
                    }
                    // The shape it starts in, aimed now; `Deform::blend`
                    // relaxes it to none as the window lands.
                    let deform = deform.and_then(|deform| self.aimed(pane_id, &deform));
                    let Some(pane) = self.panes.get(pane_id) else {
                        continue;
                    };
                    let outer = self.pane_outer(pane);
                    let rect = present::logical((rect.x, rect.y), (rect.w, rect.h));
                    let start = Frame {
                        matrix: crate::mat4::Mat4::IDENTITY,
                        rect,
                        // The window it grows into, drawn smaller: `open.lua`
                        // shrinks the window's own rectangle. See `Frame::zoom`.
                        zoom: Frame::zoom_of(rect, outer),
                        opacity: opacity.unwrap_or(1.0),
                        // What it starts from; it lands on the real frame's,
                        // 1 (#296).
                        client_opacity: client_opacity.unwrap_or(1.0),
                        deform,
                        // Explicit so the next field added breaks this line
                        // instead of being defaulted past it -- and these two
                        // stay the defaults because `present-from` reads
                        // no keys for them. It could not honour them if it
                        // did: this is the frame a window animates *from*, and
                        // both fields select the destination's value at the
                        // first blended frame, so a depth or a pivot here
                        // would never be on screen. A script wanting either
                        // says so with `present` once it has landed.
                        z: 0.0,
                        pivot: (0.5, 0.5),
                    };
                    present::from(
                        pane,
                        outer,
                        start,
                        now,
                        animation.duration,
                        animation.easing,
                        channels.map(|channels| channels.map(|spec| (spec.duration, spec.easing))),
                    );
                }
                Command::Clear { id, animation } => {
                    let Some(pane) = self.panes.by_script_id(id) else {
                        continue;
                    };
                    let outer = self.pane_outer(pane);
                    // Deliberately discarded, unlike `give_back`'s. A script
                    // clearing a transform is restated by the next call through
                    // this queue, and nothing here retires a piece of state that
                    // the clear is the only way out of -- which is the whole of
                    // why `clear` reports at all.
                    let _ = present::clear(pane, outer, now, animation.duration, animation.easing);
                }
                Command::Touch { slot, action } => crate::input::touch::claim(self, slot, action),
                Command::Click { x, y } => {
                    self.trigger_click(x, y);
                }
                Command::Focus { id, source, warp } => {
                    if let Some(window) = self.window_by_id(id) {
                        tracing::debug!(id, title = self.window_title(&window), "script focused");
                        self.focus_window(&window, SERIAL_COUNTER.next_serial(), source);
                        // Carried out with the dispatch's other warps, below:
                        // behind the lock, where the focus was refused, the
                        // warp is refused too.
                        // `real_client::follow::sol_focus_with_a_warp_takes_the_pointer_to_the_window_it_focuses`,
                        // `real_client::lock_focus::no_warp_moves_the_pointer_behind_the_lock`.
                        if warp.is_some() {
                            self.warp_asked = warp;
                        }
                    }
                }
                // Carried out once the whole dispatch is applied, below, so a
                // window placed after it in the same batch is warped to where
                // it was placed.
                // `real_client::follow::a_warp_goes_where_the_window_was_moved_in_the_same_handler`.
                Command::Warp(warp) => self.warp_asked = Some(warp),
                // The client's own requests, made for it, so a key sends a
                // window fullscreen exactly as the window asking would. See
                // `a_script_toggles_fullscreen_and_maximised_as_the_client_would`.
                // An X11 window's too, through the same path (#361).
                Command::ToggleFullscreen { id } => {
                    if let Some(window) = self.window_by_id(id) {
                        self.toggle_fullscreen(&window);
                    }
                }
                Command::SetFullscreen { id, on, monitor } => {
                    if let Some(window) = self.window_by_id(id) {
                        self.set_fullscreen(&window, on, monitor.as_deref());
                    }
                }
                Command::ToggleMaximize { id } => {
                    if let Some(window) = self.window_by_id(id) {
                        self.toggle_maximize(&window);
                    }
                }
                Command::DragHold { id, held } => {
                    if let Some(window) = self.window_by_id(id) {
                        crate::input::grab::hold(self, &window, held);
                    }
                }
                Command::DragGrip { id, along, by } => {
                    if let Some(window) = self.window_by_id(id) {
                        crate::input::grab::grip(self, &window, along, by);
                    }
                }
                Command::ResizeHold { id, held } => {
                    if let Some(window) = self.window_by_id(id) {
                        crate::input::resize::hold(self, &window, held);
                    }
                }
                // Twice is once: a window already minimized, or one that is
                // not, is left as it is and nothing is told (#30).
                // `real_client::reflow_on_close::minimize::minimizing_or_unminimizing_twice_does_nothing_the_second_time`.
                Command::Minimize { id } => {
                    if let Some(pane) = self.panes.by_script_id(id).map(Pane::id) {
                        self.minimize(pane);
                    }
                }
                Command::Press { id, press, source } => self.press(id, &press, source),
                Command::Unminimize { id } => {
                    if let Some(pane) = self.panes.by_script_id(id).map(Pane::id) {
                        self.show_again(pane);
                    }
                }
                Command::ShowMinimized { id, shown } => {
                    if let Some(pane) = self.panes.by_script_id(id).map(Pane::id) {
                        self.show_minimized(pane, shown);
                    }
                }
                Command::KeepAbove { id, on } => {
                    if let Some(pane) = self.panes.by_script_id(id).map(Pane::id) {
                        self.keep_above(pane, on);
                    }
                }
                Command::FocusByHand { id, on } => {
                    if on && self.panes.by_script_id(id).is_some() {
                        self.by_hand.insert(id);
                    } else {
                        self.by_hand.remove(&id);
                    }
                }
                Command::Private { id, on } => {
                    if on && self.panes.by_script_id(id).is_some() {
                        self.private.insert(id);
                    } else {
                        self.private.remove(&id);
                    }
                    self.redraw = true;
                }
                Command::Place {
                    id,
                    rect,
                    animation,
                    tile,
                    moved,
                } => {
                    let standing = if tile { Standing::Tile } else { Standing::Free };
                    if moved {
                        self.carry_across(id, rect, standing);
                    }
                    // Placed by the window manager itself, so in no tree of
                    // boxes any more.
                    self.out_of_trees(id);
                    self.place(id, rect, animation, now, standing);
                    // Cramped is a tree of boxes' word, and a window placed
                    // on its own is in none.
                    if let Some(pane) = self.panes.by_script_id(id).map(Pane::id)
                        && let Some(pane) = self.panes.get_mut(pane)
                    {
                        cramped_changed |= pane.cramped();
                        pane.set_cramped(false);
                    }
                }
                Command::Arrange {
                    key,
                    tree,
                    animation,
                    moved,
                } => {
                    cramped_changed |= self.arrange(key, tree, animation, moved, now);
                }
                Command::Grow {
                    window,
                    axis,
                    by,
                    animation,
                } => {
                    cramped_changed |= self.grow(window, axis, by, animation, now);
                }
                Command::Unplace { id } => cramped_changed |= self.unplace(id),
                Command::World(name, space) => {
                    self.bodies.describe(&name, space, now);
                    self.redraw = true;
                }
                Command::WorldGone(name) => {
                    self.bodies.forget(&name, now);
                    self.redraw = true;
                }
                Command::Body(body) => cramped_changed |= self.give_body(*body, now),
                Command::BodyGone { of, animation } => {
                    self.end_body(&of, animation, false, now);
                }
                Command::Push { of, speed, spin } => self.push_body(&of, speed, spin, now),
                Command::FrameClock { monitor, on } => self.set_frame_clock(monitor, on),
                Command::Close { id } => {
                    if let Some(pane) = self.panes.by_script_id(id).map(Pane::id) {
                        self.close_pane(pane);
                    }
                }
                // One of the compositor's verbs, done as the command that does
                // it, and its outcome kept for the attempt's `done` (Ruling 15).
                // `real_client::reflow_on_close::hosted::sol_act_tells_done_once_the_window_was_asked_to_close`,
                // `real_client::reflow_on_close::hosted::sol_act_answers_why_it_could_not`.
                // A notifications action is the service's (#346).
                Command::Act {
                    attempt,
                    action,
                    data,
                    ..
                } if action.starts_with("notifications.") => {
                    let done = crate::services::act(
                        self,
                        &action,
                        &data,
                        crate::services::notifications::Origin::Script,
                    );
                    self.settled_attempts.push(crate::script::Settled {
                        attempt,
                        ok: done.is_ok(),
                        reason: done.err(),
                    });
                }
                // A media action is the service's (#379).
                Command::Act {
                    attempt,
                    action,
                    data,
                    ..
                } if action.starts_with("media.") => {
                    let done = crate::services::act_media(self, &action, &data);
                    self.settled_attempts.push(crate::script::Settled {
                        attempt,
                        ok: done.is_ok(),
                        reason: done.err(),
                    });
                }
                // An action on the machine's own services (#167).
                Command::Act {
                    attempt,
                    action,
                    data,
                    ..
                } if crate::services::system::Which::of(&action).is_some() => {
                    let done = crate::services::system::Which::of(&action)
                        .ok_or("unknown-action")
                        .and_then(|which| {
                            crate::services::system::act(self, which, &action, &data)
                        });
                    self.settled_attempts.push(crate::script::Settled {
                        attempt,
                        ok: done.is_ok(),
                        reason: done.err(),
                    });
                }
                // A tray action is the service's (#363).
                Command::Act {
                    attempt,
                    action,
                    data,
                    ..
                } if action.starts_with("tray.") => {
                    let done = crate::services::act_tray(
                        self,
                        &action,
                        &data,
                        crate::services::notifications::Origin::Script,
                    );
                    self.settled_attempts.push(crate::script::Settled {
                        attempt,
                        ok: done.is_ok(),
                        reason: done.err(),
                    });
                }
                // An audio action is the service's (#347).
                Command::Act {
                    attempt,
                    action,
                    data,
                    source,
                } if action.starts_with("audio.") => {
                    let done = crate::services::act_audio(
                        self,
                        &action,
                        &data,
                        crate::services::audio_origin(source),
                    );
                    self.settled_attempts.push(crate::script::Settled {
                        attempt,
                        ok: done.is_ok(),
                        reason: done.err(),
                    });
                }
                Command::Act {
                    attempt,
                    action,
                    data,
                    source,
                } => match self.act(&action, &data, source) {
                    Ok(command) => {
                        self.apply(Outcome {
                            commands: vec![command],
                            ..Outcome::default()
                        });
                        self.settled_attempts.push(crate::script::Settled {
                            attempt,
                            ok: true,
                            reason: None,
                        });
                    }
                    Err(reason) => self.settled_attempts.push(crate::script::Settled {
                        attempt,
                        ok: false,
                        reason: Some(reason),
                    }),
                },
                // What Lua says the workspaces are, less the monitors and
                // windows the compositor does not have and any workspace
                // declared twice, each logged once.
                // `real_client::reflow_on_close::hosted::workspace_rows_count_their_windows_and_say_which_is_shown`,
                // `crate::models::workspaces::tests::an_unknown_monitor_or_window_is_logged_once_per_name`,
                // `crate::models::workspaces::tests::a_workspace_declared_twice_is_one_row`.
                Command::OutputManagement(offered) => {
                    if self.output_management.offered() != offered {
                        tracing::debug!(offered, "wlr-output-management offered set");
                        self.output_management.offer(offered);
                    }
                }
                Command::WorkspacesOffered(offered) => {
                    if self.ext_workspaces.offered() != offered {
                        tracing::debug!(offered, "ext-workspace offered set");
                        self.ext_workspaces.offer(offered);
                    }
                }
                Command::Workspaces(declared) => {
                    let monitors: Vec<String> = self.space.outputs().map(Output::name).collect();
                    let windows: Vec<u64> = self
                        .snapshot()
                        .windows
                        .iter()
                        .map(|window| window.id)
                        .collect();
                    crate::models::workspaces::log_unknown(
                        &declared,
                        &monitors,
                        &windows,
                        &mut self.unknown_in_workspaces,
                    );
                    self.workspaces = Some(declared.validated(&monitors, &windows));
                }
                Command::Loading(loading) => {
                    if self.loading != loading {
                        tracing::debug!(?loading, "loading behaviour set");
                        self.loading = loading;
                    }
                }
                Command::ClientSizes(sizes) => {
                    if self.client_sizes != sizes {
                        tracing::debug!(?sizes, "whose own sizes a floating drag believes set");
                        self.client_sizes = sizes;
                    }
                }
                Command::Idle(settings) => self.idle.configure(settings),
                Command::AutoReload(settings) => self.configure_autoreload(settings),
                // Only the data: applying it to real devices needs a
                // libinput handle, which only a backend has. `tty.rs` reads
                // `self.input.config()` on `DeviceAdded` and again on
                // reload; the nested backend never does, which is correct --
                // it has no libinput devices to apply anything to.
                Command::Input(config) => self.input.configure(config),
                Command::ShortcutsInhibit(settings) => self.configure_inhibitors(settings),
                Command::Notifications(config) => self.services.notifications.configure(config),
                Command::Notify(own) => crate::services::notify_own(self, &own),
                Command::Audio(Some(settings)) => self.services.audio.configure(settings),
                Command::Audio(None) => self.services.audio.want(),
                Command::Tray(config) => self.services.tray.configure(config),
                Command::Media(config) => self.services.media.configure(config),
                Command::Follow(which) => self.services.system.want(which),
                Command::Sensors(settings) => self.services.system.sense(settings),
                Command::NightLight(settings) => {
                    self.gamma.night.configure(settings);
                    self.gamma.touch();
                }
                Command::Lock(settings) => {
                    self.logind.configure(settings, self.lock.is_some());
                }
                Command::LockAuth(settings) => {
                    self.lock_auth.configure(settings);
                    self.lock_auth_changed();
                }
                Command::LockScene(settings) => {
                    self.lock_scenes.configure(settings);
                    // Built, dropped or rebuilt ahead of the next lock now,
                    // and `Lock.promptOn` and `Lock.exitMs` told.
                    self.sync_lock_scenes();
                    self.lock_auth.touch();
                    self.lock_auth_changed();
                }
                Command::X11(settings) => {
                    if self.x11 != settings {
                        tracing::debug!(?settings, "which WM_CLASS names are hidden set");
                        self.x11 = settings;
                    }
                }
                Command::Toplevels(settings) => {
                    if self.toplevels.settings != settings {
                        tracing::debug!(?settings, "which window protocols are offered set");
                        self.toplevels.configure(settings);
                        // A window is named by its handle on the list, so
                        // with no list there is none to capture.
                        self.image_copy_state.offer_windows(
                            settings.list
                                && settings.capture != crate::toplevels::WindowCapture::Off,
                        );
                        // Listed again at once, if the list is back.
                        self.publish_toplevels();
                    }
                }
                Command::Frames(settings) => {
                    if self.frames != settings {
                        tracing::debug!(?settings, "who draws the windows' frames set");
                        self.frames = settings;
                        // The windows already open follow it, as they follow a
                        // change of pane style.
                        self.decide_frames();
                    }
                }
                Command::LayerShell(settings) => {
                    if self.layer_shell != settings {
                        tracing::debug!(
                            ?settings,
                            "which layer surfaces below the windows take input set"
                        );
                        self.layer_shell = settings;
                        // What the pointer is over may have changed under it.
                        self.repoint_clients();
                    }
                }
                Command::FocusMode {
                    click,
                    follow,
                    clear_on_empty_click,
                    after_close,
                    activation_timeout,
                } => {
                    // `None` is the machine's own answer, the form factor's,
                    // and never the answer the last call left: see
                    // `Command::FocusMode`'s own doc, and
                    // `a_mode_that_names_nothing_gets_the_machines_own_focus_not_the_last_modes`.
                    let machine =
                        crate::input::profile::Profile::for_form_factor(self.profile.form_factor);
                    self.profile.click_to_focus = click.unwrap_or(machine.click_to_focus);
                    self.profile.focus_follows_mouse =
                        follow.unwrap_or(machine.focus_follows_mouse);
                    self.profile.clear_focus_on_empty_click =
                        clear_on_empty_click.unwrap_or(machine.clear_focus_on_empty_click);
                    self.after_close = after_close
                        .unwrap_or_else(|| crate::successor::Successor::UNCONFIGURED.to_vec());
                    self.activation_timeout =
                        activation_timeout.unwrap_or(super::activation::ACTIVATION_TIMEOUT);
                }
                Command::Power { monitor, on } => match monitor {
                    None => self.power_all(on),
                    Some(name) => {
                        let found = self
                            .space
                            .outputs()
                            .find(|output| output.name() == name)
                            .cloned();
                        match found {
                            Some(output) => {
                                self.set_power(&output, on);
                            }
                            None => tracing::warn!(
                                monitor = name,
                                "power: no monitor by that name -- the `monitors` change lists \
                                 the ones there are"
                            ),
                        }
                    }
                },
                Command::Resize(resizing) => {
                    if self.resizing != resizing {
                        tracing::debug!(?resizing, "resize behaviour set");
                        self.resizing = resizing;
                    }
                }
                Command::Fullscreen(covers, policy) => {
                    if self.fullscreen != policy {
                        tracing::debug!(?policy, "what owning a monitor gives a window set");
                        self.fullscreen = policy;
                        self.redraw = true;
                    }
                    if self.fullscreen_covers != covers {
                        tracing::debug!(?covers, "what a fullscreen window covers set");
                        self.fullscreen_covers = covers;
                        self.redraw = true;
                    }
                }
                Command::Cursor(configured) => {
                    // The environment is re-read here rather than cached at
                    // startup, because this also runs on `super+shift+r` and a
                    // reload is the one moment a session can pick up an
                    // `XCURSOR_THEME` that was exported after the compositor
                    // started. Two `env::var` calls per reload.
                    //
                    // And a reload that really did change the pointer damages
                    // the screen. The pointer is rebuilt for every output on
                    // every *frame* (see `render::cursor`), which is not the
                    // same as there being a frame: both backends draw on
                    // damage, and a pointer sitting still produces none. So a
                    // `super+shift+r` that changed only the cursor theme or
                    // size would otherwise show the new pointer whenever
                    // something unrelated next happened to redraw — which,
                    // while trying a theme out, is when the mouse is jiggled.
                    //
                    // `configure` answers `false` when nothing changed, which
                    // on a reload that changed a keybinding is every time, so
                    // the ordinary reload still schedules nothing.
                    self.seats.cursor_configured(&configured);
                    if self
                        .pointer
                        .configure(&configured, &crate::cursor::theme::Environment::read())
                    {
                        self.redraw = true;
                    }
                }
                Command::Drag(settings) => self.apply_drag_settings(settings),
                Command::Effects { rules, settings } => self.apply_effects_set(rules, settings),
                Command::Startup(first_frame) => self.apply_startup(first_frame),
                Command::Decoration { name } => {
                    // The slots windows occupy are kept; what changes is how
                    // much of each slot the frame takes, so every client is
                    // resized to whatever the new decoration left it.
                    //
                    // Now when every window had a spare of the new style, and
                    // otherwise in the pass its new frames are ready, from
                    // `build_frames` (#226).
                    let slots = self.outers_before_restyle();
                    match self.decorations.set_style(&mut self.panes, name) {
                        crate::decoration::Restyle::Swapped => self.restyled(slots, now),
                        crate::decoration::Restyle::Building => self.redraw = true,
                        crate::decoration::Restyle::Unchanged => {}
                    }
                    // Changed or not: the configuration's first `pane`
                    // may name the style already set, and its rules are
                    // bound when the style is applied (Ruling 15,
                    // `tests::sol_pane_binds_the_styles_rules_and_a_reload_binds_them_again`).
                    self.apply_style_rules();
                }
                Command::WindowDecoration { id, name } => self.style_window(id, name, now),
                Command::PaneBuild(budget) => self.decorations.set_budget(budget),
                Command::PaneChange(change) => self.decorations.set_change(change),
                Command::SceneWindow(window) => self.open_window_scene(*window),
                Command::SceneWindowGone(name) => self.close_window_scene(&name),
                Command::WindowMorph { id, name } => self.name_flight(id, name),
                Command::Morph(settings) => self.flights.settings = settings,
                Command::Seats(asked) => self.declare_seats(asked),
                Command::TypeText(text) => self.type_text(&text),
                Command::ClipboardMax(bytes) => self.exchange.max_text = bytes,
                Command::ClosePatience(patience) => self.close_patience = patience,
                Command::PaneValues(fields) => {
                    if self.decorations.merge_values(fields) {
                        self.redraw = true;
                    }
                }
                // A window that is not there has no frame to tell (#417).
                Command::FrameValues { id, fields } => {
                    let pane = self.panes.by_script_id(id).map(Pane::id);
                    if let Some(pane) = pane.and_then(|pane| self.panes.get_mut(pane))
                        && pane.frame_values_mut().merge(fields)
                    {
                        self.redraw = true;
                    }
                }
                Command::Border { id, widths, colour } => {
                    let pane = self.panes.by_script_id(id).map(Pane::id);
                    if let Some(pane) = pane.and_then(|pane| self.panes.get_mut(pane))
                        && pane.set_border(widths, colour)
                    {
                        self.redraw = true;
                    }
                }
                Command::Stack(order) => self.stack(order),
                Command::OperationStart { cursor, free } => {
                    crate::input::operation::start(self, cursor, free);
                }
                Command::OperationEnd => crate::input::operation::end(self),
                Command::Unfocus => {
                    self.clear_focus(smithay::utils::SERIAL_COUNTER.next_serial());
                }
                Command::Spawn { program, args } => self.spawn(&program, &args),
                Command::Run { program, args } => self.run(&program, &args),
                Command::RunRead(request) => self.run_read(request),
                Command::Timer { id, after, period } => {
                    self.timers.add(id, self.clock.now(), after, period);
                }
                Command::TimerCancel(id) => self.timers.cancel(id),
                Command::FileRead(request) => self.files.read(request),
                Command::FileWrite(request) => self.files.write(request),
                Command::Watch { id, path, shown } => self.files.watch(id, &path, shown),
                Command::WatchCancel(id) => self.files.cancel_watch(id),
                Command::StoreLoaded { name, text } => self.files.loaded_store(name, text),
                Command::StoreSave { name, value } => self.files.save([(&name, &value)]),
                Command::StoreInterval(every) => self.files.store_interval = every,
                Command::FolderTrust { absolute } => {
                    self.folder_trust.trust(&absolute);
                    // Copied only when an entry changes, so `Folder` is sent
                    // again exactly then.
                    if let Some(index) = self.folder.iter().position(|entry| {
                        crate::folder::path_from_uri(&entry.uri)
                            .is_some_and(|path| path.display().to_string() == absolute)
                    }) && let Some(entry) =
                        std::rc::Rc::make_mut(&mut self.folder).get_mut(index)
                    {
                        entry.trusted = true;
                    }
                }
                Command::Reload => self.request = Some(Request::Reload),
                Command::TakeShortcutsBack => self.take_shortcuts_back(),
                Command::ReleasePointer => self.release_pointer(),
                Command::AnswerCall { id, outcome } => self.calls.answer(
                    id,
                    outcome
                        .as_ref()
                        .map(Option::as_deref)
                        .map_err(String::as_str),
                ),
                // One equal to what is there asks for no frame.
                Command::Publish { name, value } => {
                    self.redraw |= self.data.publish(name, value);
                }
                Command::AnswerScene { id, outcome } => {
                    self.redraw |= self.data.answer(id, outcome);
                }
                Command::LockNow => {
                    self.lock_now();
                }
                Command::LockPeek(progress) => self.lock_peek(progress),
                Command::Keyboard(request) => {
                    let keymap = self.keymap.clone();
                    if crate::keymap::apply(self, &request) {
                        let now = crate::keymap::describe(self);
                        tracing::info!(
                            layouts = ?now.layouts,
                            active = now.active,
                            repeat = format!("{}/s after {}ms", now.repeat_rate, now.repeat_delay),
                            "keyboard"
                        );
                    }
                    // A new keymap is a new keyboard and not a switch, and is
                    // told nothing; a switch or a lock is told:
                    // `keyboard_change::tests::a_new_keymap_and_a_starting_configuration_are_told_nothing`,
                    // `keyboard_change::tests::sol_keyboard_active_is_told_as_a_layout_change`.
                    if self.keymap != keymap {
                        self.keyboard_told.forget();
                    }
                    self.keyboard_changed();
                }
                Command::Surface(surface) => self.declare_surface(*surface),
                Command::SurfaceGone(name) => self.remove_surface(&name),
                Command::Group {
                    name,
                    selection,
                    animation,
                    parent,
                } => {
                    let displaced = match selection {
                        Some(selection) => {
                            let selection = crate::group::selection_of(&selection, &self.surfaces);
                            self.groups
                                .declare(&name, selection, parent.as_deref(), now)
                        }
                        None => self.groups.forget(&name, now),
                    };
                    self.keep_displaced(&displaced, now, animation);
                }
                Command::PresentGroup {
                    name,
                    to,
                    animation,
                } => {
                    if !self
                        .groups
                        .present(&name, to, now, animation.duration, animation.easing)
                    {
                        // Named rather than ignored, for the reason
                        // `surface` names a scene it cannot find: a
                        // transform on a selection nobody declared is a typo,
                        // and a mode that silently does nothing is the hardest
                        // kind of configuration mistake to find.
                        tracing::warn!(group = name, "no selection by that name to carry");
                    }
                }
                Command::ClearGroup { name, animation } => {
                    self.groups
                        .clear(&name, now, animation.duration, animation.easing);
                }
                Command::Monitors(arrangement) => {
                    let was = std::mem::replace(&mut self.arrangement, arrangement);
                    // `enabled = false` on a monitor is an unplug as far as
                    // everything downstream is concerned, and `enabled = true`
                    // is a plug -- so the backend is asked to look again
                    // rather than this growing its own way to drop a screen.
                    // A new mode, rotation or vrr on a monitor already lit is
                    // both, one after the other (#51). Nothing to do nested:
                    // there are no connectors there.
                    if was.lit_as() != self.arrangement.lit_as() {
                        self.rescan_outputs = true;
                    }
                    // Applied immediately, and applied again on reload, so
                    // moving a monitor is `super+shift+r` rather than logging
                    // out. Anything already placed is now measured against a
                    // different work area, which is why the layout is asked to
                    // run again.
                    //
                    // A monitor with no connector is made here and now, and
                    // one left out goes once the backend has lit whatever
                    // this turned on (`virtual_monitors.rs`): either is a
                    // monitor come or gone, and settled as one.
                    self.monitors_rearranged = true;
                    if self.sync_virtual_monitors(!self.rescan_outputs) {
                        self.settle_monitors();
                    } else {
                        self.place_outputs();
                        self.trigger_relayout();
                        self.redraw = true;
                    }
                }
                Command::Quit => {
                    tracing::info!("a script asked to stop");
                    self.log_out();
                }
            }
        }
        // **A window whose `cramped` changed is told again, once** (#115).
        // the `window` rows are the snapshot taken before the handler that said
        // it ran, so nothing reading the window list in that handler -- a bar
        // redrawing on `layout` -- could see what the layout had just said,
        // and on a quiet desktop no later event comes to show it. So the
        // layouts run once more, as `Command::Monitors` has them do above, with
        // a snapshot that has it. Once: a pass that changes it again is not
        // told again, so a layout that cannot make up its mind cannot loop.
        // `real_client::client_sizes::a_window_that_becomes_cramped_is_told_again_so_a_bar_can_see_it`.
        if cramped_changed && !self.retelling_cramped {
            self.retelling_cramped = true;
            self.trigger_relayout();
            self.retelling_cramped = false;
        }
        self.dispatching -= 1;
        // Once the whole dispatch is done, every handler it ran included, and
        // not when the layout pass inside it is: what follows `monitors{}`
        // may say where a surface now is.
        // `real_client::a_runtime_primary_change_drops_the_old_primarys_scene`,
        // `real_client::a_binding_that_moves_the_primary_and_its_surface_together_keeps_the_scene`.
        if self.dispatching == 0 && self.monitors_rearranged {
            self.sync_instances();
        }
        // And what its declarations made the scenes say, once it is all
        // applied (`Solium::settle_scenes_once_dispatched`):
        // `real_client::reflow_on_close::hosted::a_property_a_layout_handler_writes_reflows_the_windows_against_the_reserve_it_moved`.
        if self.dispatching == 0 && self.scenes_to_settle {
            self.settle_scenes();
        }
        // A window whose desk a selection has just put away gives the
        // keyboard up, once the whole dispatch has said where every desk is
        // going (#403).
        if self.dispatching == 0 {
            self.keyboard_off_a_put_away_window();
        }
        // A warp, once every command of the outermost dispatch is applied
        // and every handler it ran has run: the window it names is where
        // the layout has just put it (#220).
        // `real_client::follow::a_warp_goes_where_the_window_was_moved_in_the_same_handler`.
        if self.dispatching == 0
            && let Some(warp) = self.warp_asked.take()
        {
            crate::input::warp::warp(self, warp);
        }
        self.tell_settled_attempts();
    }

    /// Tell each `done` what became of its `act`, in a dispatch of their
    /// own, once the outermost dispatch that settled it is applied whole,
    /// every command after it in its batch included (03 §3.3.2), and after a
    /// hotplug's or a reload's held handlers.
    /// `real_client::reflow_on_close::hosted::sol_act_tells_done_once_the_window_was_asked_to_close`,
    /// `real_client::reflow_on_close::hosted::sol_act_answers_why_it_could_not`,
    /// `real_client::reflow_on_close::hosted::done_is_told_after_every_command_of_the_batch_that_ran_its_act`,
    /// `real_client::reflow_on_close::hosted::a_sol_act_in_a_hotplugs_handler_hears_done_in_the_hotplugs_dispatch`,
    /// `real_client::reflow_on_close::hosted::a_sol_act_in_a_reloaded_configuration_hears_done_in_the_reloads_dispatch`.
    ///
    /// Never from inside itself: what a `done` asks for is told by this
    /// loop, a round at a time, so a `done` that acts again each time it is
    /// told cannot run the stack out, and past `ATTEMPT_ROUNDS` rounds the
    /// rest wait for the next dispatch.
    /// `real_client::reflow_on_close::hosted::a_done_that_acts_again_each_time_it_is_told_costs_rounds_not_the_session`.
    pub(crate) fn tell_settled_attempts(&mut self) {
        if self.dispatching > 0 || self.telling_attempts {
            return;
        }
        self.telling_attempts = true;
        for _ in 0..ATTEMPT_ROUNDS {
            if self.settled_attempts.is_empty() {
                break;
            }
            let snapshot = self.snapshot();
            let Some(mut scripts) = self.scripts.take() else {
                break;
            };
            let settled = std::mem::take(&mut self.settled_attempts);
            let outcome = scripts.attempts_settled(&settled, snapshot);
            self.scripts = Some(scripts);
            self.apply(outcome);
        }
        self.telling_attempts = false;
    }

    /// The window a script means by an id.
    ///
    /// Ids that no longer exist are simply not found — a window closing while a
    /// mode holds its id is ordinary, not an error.
    pub(crate) fn window_by_id(&self, id: u64) -> Option<Window> {
        self.panes.by_script_id(id).and_then(Pane::client).cloned()
    }

    /// Offer a newly shown window to whatever script wants to animate it in.
    /// Read the configuration again and swap it in.
    ///
    /// The QML cache is cleared and every frame rebuilt too, so editing a
    /// decoration is the same one keystroke as editing a binding. A file that
    /// fails to load leaves the running configuration alone: a typo should
    /// cost a log line, not the session.
    ///
    /// ## A reload replaces the scripts, not the session
    ///
    /// The session is older than the scripts reading it. The windows, the
    /// monitors, the workspace in view and the layout in charge all outlive
    /// `super+shift+r`; the Lua state does not. So the second half of a reload
    /// is putting the new scripts back in touch with the session they have
    /// inherited, and it has two parts, both of which are the contract on
    /// `solium_lua::Host::reload`:
    ///
    ///  * the window manager carries what the old scripts asked to keep into
    ///    the new ones, *before* they run, so a script's top level sees its
    ///    own state rather than its defaults;
    ///  * `restore`, `monitors` and `layout` re-announce the world, in that
    ///    order, so nothing has to be kept that could be recomputed.
    ///
    /// **The order is the same one a hotplug uses** — see
    /// [`Self::settle_monitors`] — with `restore` in front of it. That is not
    /// a coincidence to be tidied away later: "the screens are not the screens
    /// you knew" is exactly a new script set's position, and a layout that
    /// handles a monitor arriving already handles this.
    ///
    /// **This is what issue #116 was.** Only `layout` reached the new scripts,
    /// and only by accident: shipped `init.lua` calls `monitors`, whose
    /// command happens to trigger a relayout. `workspaces.lua` regrouped every
    /// window onto desk 1 from that `layout` while desk 1 was still carried
    /// two screen-widths off-stage by the *previous* session's view, and
    /// nothing put it back — `super+1` did not, because the fresh Lua state
    /// believed workspace 1 was already showing.
    pub(crate) fn reload(&mut self) {
        self.reload_as(crate::wm::Which::Chosen);
    }

    /// [`Self::reload`], with the Lua window manager loading the file at
    /// `path`, which is how
    /// `tests::real_client::a_reload_that_moves_the_primary_drops_the_old_primarys_scene`
    /// reloads.
    #[cfg(test)]
    pub(crate) fn reload_from(&mut self, path: &std::path::Path) {
        self.reload_as(crate::wm::Which::from(path));
    }

    /// [`Self::reload`], of the window manager `which` says when a new one
    /// is started.
    fn reload_as(&mut self, which: crate::wm::Which) {
        // The stores saved now, whatever the new configuration turns out to
        // be, so a reload never loses what a restart would keep (#473).
        crate::files::save_stores_at_last(self);
        // What waits for its window is the old configuration's to keep: the
        // new one says again what it wants ready.
        self.windowed.kept.clear();
        // The window manager reloads itself, carrying what it kept; one
        // that fails to load leaves the running configuration as it was.
        let reloaded = match self.scripts.take() {
            // The shipped configuration, run in place of one that kept
            // stopping, reads nothing of the user's: a reload is how theirs
            // is tried again, in a window manager of its own, and the
            // shipped one goes on if it will not load.
            // And when `wm.toml` names another program than the one
            // running, the reload is that program started, the one running
            // going on if it will not.
            Some(scripts) if scripts.safe() || scripts.chosen_another() => {
                match Scripts::load(which) {
                    Ok(loaded) => {
                        self.forget_wm(true);
                        Ok(loaded)
                    }
                    Err(err) => {
                        self.scripts = Some(scripts);
                        Err(err)
                    }
                }
            }
            Some(mut scripts) => {
                // A test's reload onto another file: the running window
                // manager loads that one.
                #[cfg(test)]
                if let crate::wm::Which::Lua(path) = &which {
                    scripts.load_next(path);
                }
                let reloaded = scripts.reload();
                // What it answered before that was the old configuration's:
                // applied now, before the old one's timers, runs and watches
                // end, so none it asked for lives on into the new one
                // (`tests::an_answer_owed_at_a_reload_is_the_old_configurations`).
                self.scripts = Some(scripts);
                self.apply_late();
                match (reloaded, self.scripts.take()) {
                    (Ok(()), Some(scripts)) => Ok(scripts),
                    (reloaded, scripts) => {
                        self.scripts = scripts;
                        Err(reloaded
                            .err()
                            .unwrap_or_else(|| anyhow::anyhow!("the window manager has gone")))
                    }
                }
            }
            None => Scripts::load(which),
        };
        self.take_on_reloaded(reloaded);
    }

    /// Take on what a reload came to.
    fn take_on_reloaded(&mut self, reloaded: anyhow::Result<Scripts>) {
        if reloaded.is_ok() {
            // A reload that loads is the user's word that this is the
            // window manager to run: what the last one's stops said is
            // over, and so is their count. Before the new configuration is
            // told the problems there are.
            self.effects.clear_problems_of("wm");
            self.wm_restarts = crate::wm::Restarts::default();
        }
        self.take_on(reloaded);
    }

    /// Take on the configuration a reload loaded, when the window manager
    /// answered after the reload was waited for
    /// ([`Scripts::take_late_reload`],
    /// `tests::a_reload_answered_late_is_still_taken_on`).
    pub(crate) fn take_late_reload(&mut self) {
        let loaded = self.scripts.as_mut().is_some_and(Scripts::take_late_reload);
        if loaded && let Some(scripts) = self.scripts.take() {
            self.take_on_reloaded(Ok(scripts));
        }
    }

    /// Let go of what a window manager that has gone was holding: input it
    /// had grabbed for a mode nobody is in any more, the mode's name, and
    /// the trees it arranged, whose seams nobody would be told of.
    /// `tests::a_grab_goes_with_the_window_manager_that_took_it`.
    ///
    /// And when `another` program takes its place, what that one has no
    /// name for: the groups it posed, the scenes it declared, and the
    /// windows it presented somewhere they are not, or not at all. The same
    /// one started again is handed what it kept, and picks these up.
    /// `tests::what_a_window_manager_posed_is_undone_when_another_takes_its_place`.
    fn forget_wm(&mut self, another: bool) {
        self.script_grab = false;
        self.status.clear();
        // What it had in the air goes on, and is the next one's if it says
        // so: `tests::real_client::reflow_on_close::bodies::bodies_outlive_the_window_manager_that_made_them`.
        self.bodies.orphan(self.clock.now());
        self.frame_clocks = crate::frame_clock::Clocks::default();
        self.trees = super::trees::Trees::default();
        self.redraw = true;
        if !another {
            return;
        }
        let at_once = AnimationSpec {
            duration: std::time::Duration::ZERO,
            easing: present::Curve::Linear,
        };
        let mut commands: Vec<Command> = self
            .groups
            .poses(self.clock.now())
            .map(|(name, _)| Command::Group {
                name: name.to_owned(),
                parent: None,
                selection: None,
                animation: at_once,
            })
            .collect();
        commands.extend(
            self.surfaces
                .iter()
                .map(|surface| Command::SurfaceGone(surface.name().to_owned())),
        );
        for pane in self.panes.iter().filter(|pane| !pane.leaving()) {
            let id = pane.id().get();
            commands.push(Command::ShowMinimized { id, shown: false });
            commands.push(Command::Clear {
                id,
                animation: at_once,
            });
        }
        self.apply(Outcome {
            commands,
            ..Outcome::default()
        });
    }

    /// The window manager a session starts with: the one `which` says, or,
    /// when that will not start (a `wm.toml` naming a program that is not
    /// there, a configuration that does not load), the shipped one in its
    /// place, started safe so that it reads nothing of the user's, with a
    /// problem saying why. A desktop with the shipped bindings and the
    /// reason on screen can be mended from inside it; one with no window
    /// manager has no key that opens a terminal. A reload tries the user's
    /// again, as it does after [`Self::restart_wm`] gave up on it.
    pub(crate) fn first_scripts(&mut self, which: impl Into<crate::wm::Which>) -> Option<Scripts> {
        let err = match Scripts::load(which) {
            Ok(scripts) => return Some(scripts),
            Err(err) => err,
        };
        tracing::error!(?err, "the window manager would not start");
        let within = crate::wm::Settings::default().load;
        let shipped = Scripts::start_again(crate::wm::Which::Safe, Vec::new(), within);
        let (scripts, said) = match shipped {
            Ok(scripts) => (
                Some(scripts),
                format!(
                    "the window manager would not start: {err:#}. The shipped configuration \
                     is running in its place: reload to run yours again."
                ),
            ),
            Err(shipped) => {
                tracing::error!(err = ?shipped, "nor would the shipped configuration");
                (
                    None,
                    format!(
                        "the window manager would not start: {err:#}. Neither would the \
                         shipped configuration: {shipped:#}. No window manager is running."
                    ),
                )
            }
        };
        let named_in = Scripts::named_by(&crate::wm::Chosen::read().0, false, None);
        self.effects
            .push_problem(crate::effect::host::Problem::error(
                "wm", &named_in, None, said,
            ));
        scripts
    }

    /// Start the window manager again, in place of one that stopped
    /// answering or went ([`Scripts::down`]). Every window stays where it
    /// is, and a problem says what happened.
    ///
    /// As a reload does it, with a new window manager: the timers, runs and
    /// watches of the one that stopped went with it, and the new one is
    /// told the desktop from the start, and handed what the old one kept
    /// as it last said, which the compositor asks for with the stores,
    /// every `files.store_interval`. One that stops more than
    /// `wm.restarts` times in `wm.restart_window_s` is replaced by the
    /// shipped configuration, which reads nothing of the user's, and when
    /// that stops as often, by nothing.
    /// `tests::a_window_manager_that_goes_is_started_again_and_a_problem_says_so`.
    pub(crate) fn restart_wm(&mut self) {
        // The session is ending: nothing is started for the moment left.
        if matches!(self.request, Some(Request::Quit)) {
            return;
        }
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let why = scripts.why_down().unwrap_or("stopped").to_owned();
        scripts.say_timing();
        // What it kept, as it last said, for the one started in its place:
        // a tiled desk comes back split for split.
        let keeps = scripts.take_keeps();
        let which = scripts.which().clone();
        let named_in = scripts.named_in();
        let shipped_only = scripts.safe();
        let window = scripts.settings.restart_window.as_secs_f64();
        let within = scripts.settings.load;
        let start =
            self.wm_restarts
                .stopped(std::time::Instant::now(), &scripts.settings, shipped_only);
        drop(scripts);
        self.watch_wm();
        tracing::error!(why, ?start, "the window manager stopped");
        self.forget_wm(!matches!(start, crate::wm::Start::Again));
        let again = format!("the window manager {why}. It was started again.");
        let shipped = |keeps: crate::wm::Keeps| {
            Scripts::start_again(
                crate::wm::Which::Safe,
                keeps,
                crate::wm::Settings::default().load,
            )
        };
        let (started, said) = match start {
            crate::wm::Start::Again if shipped_only => (Some(shipped(keeps)), again),
            crate::wm::Start::Again => {
                match Scripts::start_again(which, keeps.clone(), within) {
                    Ok(scripts) => (Some(Ok(scripts)), again),
                    // One that will not start at all is no better than one
                    // that keeps stopping.
                    Err(err) => {
                        tracing::error!("{err:#}");
                        self.forget_wm(true);
                        (
                            Some(shipped(keeps)),
                            format!(
                                "the window manager {why}, and would not start again: {err:#}. \
                                 The shipped configuration is running in its place: reload to \
                                 run yours again."
                            ),
                        )
                    }
                }
            }
            crate::wm::Start::Shipped => (
                Some(shipped(keeps)),
                format!(
                    "the window manager {why}, once too often in {window} s. The shipped \
                     configuration is running in its place: reload to run yours again."
                ),
            ),
            crate::wm::Start::Nothing => (
                None,
                format!(
                    "the window manager {why}, once too often in {window} s, and so did \
                     the shipped configuration. No window manager is running."
                ),
            ),
        };
        if !started.is_some_and(|started| self.take_on(started)) {
            // Nothing took its place: what it started is still its own.
            self.runs.stop_all();
            self.timers.clear();
            self.calls
                .refuse_all("the window manager that was asked has gone");
            self.files.reload();
            // And what it held over the windows is nobody's: a window it
            // listed would never be raised by a click again.
            self.forget_stack_and_borders();
            crate::input::operation::forget(self);
        }
        self.effects.clear_problems_of("wm");
        self.effects
            .push_problem(crate::effect::host::Problem::error(
                "wm", &named_in, None, said,
            ));
        self.redraw = true;
    }

    /// Take a window manager that has just loaded, or loaded again, in
    /// place of the one before: whether there was one to take.
    /// The file a problem with what the window manager asked for names:
    /// where it said its configuration is, or `wm.toml`
    /// ([`Scripts::named_in`]).
    pub(crate) fn wm_file(&self) -> std::path::PathBuf {
        match &self.scripts {
            Some(scripts) => scripts.named_in(),
            None => Scripts::named_by(&crate::wm::Chosen::read().0, false, None),
        }
    }

    fn take_on(&mut self, reloaded: anyhow::Result<Scripts>) -> bool {
        match reloaded {
            Ok(scripts) => {
                crate::qml::clear_cache();
                // Installed applications can change between one session and
                // the next edit of a configuration (an install, an update), so
                // a reload is the one point this version rescans them
                // (`apps.rs`'s module doc, `models::mod`'s `publish_models`).
                self.apps_scan_pending = true;
                // `Solium.dirs.desktop` can change too (a session's
                // `XDG_DESKTOP_DIR` edited, `user-dirs.dirs` regenerated), so
                // a reload re-resolves and rescans the desktop folder the
                // same way (`folder.rs`'s module doc, `models::mod`'s
                // `publish_models`).
                self.folder_scan_pending = true;
                // And with Qt's cache of a scene that would not load gone, the
                // scene is tried again: a reload is what anybody presses after
                // mending one (`a_reload_tries_again_a_scene_that_would_not_load`).
                for surface in self.surfaces.iter_mut() {
                    surface.forget_failures();
                }
                let style = self.decorations.style().map(ToOwned::to_owned);
                // Every existing frame *rebuilt* rather than dropped --
                // dropping leaves every open window bare until it is reopened
                // -- so a window that is framed before a reload is framed
                // after it, by a different `Decoration` built from the file
                // as it now reads.
                self.decorations.reload(&mut self.panes, style);
                // Held as one dispatch, so a `monitors{}` at the top of
                // the new configuration places no surface before the handlers
                // below have said where it now is
                // (`a_reload_that_moves_a_monitor_keeps_the_scene_its_handler_declares_there`).
                self.dispatching += 1;
                // What the old configuration handed every frame was its own:
                // the new one starts with none, so a key it no longer hands
                // over is not left on screen
                // (`decoration::tests::a_reload_starts_the_frames_values_afresh`).
                self.decorations.clear_values(&mut self.panes);
                // And what it published to the scenes, unless the new one
                // publishes it too
                // (`crate::models::data::tests::a_reload_takes_away_what_is_not_published_again`).
                self.data.reloading();
                self.forget_stack_and_borders();
                crate::input::operation::forget(self);
                // Likewise: the old declaration is the previous session's,
                // and a configuration that stops calling `workspaces`
                // must publish none, not what it last said. `workspaces.lua`
                // declares again inside this same held dispatch, so nothing
                // flickers for one that still does.
                self.workspaces = None;
                // The effect folders, read again: a changed one is pending
                // until the next `prepare` compiles it, and a broken one
                // keeps what ran (`a_reload_reads_the_effect_folders_again`).
                // Before the scripts start, so the rules their `effects`
                // hands over bind against the folders as they now are
                // (`a_reload_binds_the_rules_against_the_folders_it_read`).
                // A `present` geometry under way keeps its name wanted,
                // so an unchanged folder keeps its version and its id, and
                // only a changed one ends the present by its `on_reload`
                // (`tests::real_client::a_reload_that_leaves_a_presents_folder_unchanged_keeps_it`).
                let now = self.clock.now();
                let live: Vec<String> = self
                    .panes
                    .iter()
                    .flat_map(|pane| present::geometries(pane, now))
                    .filter_map(|geometry| self.effects.name_of(geometry.effect))
                    .map(str::to_owned)
                    .collect();
                self.effects.reload_keeping(live);
                // The style's rules, read and bound again against the folders
                // as they now are, for a configuration that does not name its
                // style again
                // (`tests::sol_pane_binds_the_styles_rules_and_a_reload_binds_them_again`).
                self.apply_style_rules();
                // What the old configuration's refused `effects` said is
                // the old configuration's: the new one says it again, or it
                // is gone (`tests::a_reload_drops_a_refused_settings_problem`).
                self.effects.clear_problems_of("settings");
                self.effects.clear_problems_of("startup");
                // The old configuration's children and timers go with it, so
                // none of its functions runs into the new one, which starts
                // its own (#472): `tests::a_reload_kills_the_runs_and_cancels_the_timers`.
                self.runs.stop_all();
                self.timers.clear();
                self.bodies.orphan(now);
                self.frame_clocks = crate::frame_clock::Clocks::default();
                self.calls
                    .refuse_all("the window manager that was asked has gone");
                // And its watches, and what its reads and writes come to
                // (#473): `tests::a_reload_ends_the_watches_and_keeps_the_store`.
                self.files.reload();
                self.start_scripts(Some(scripts));
                // After the new configuration's `startup`, so its
                // `on_reload` is the one obeyed: the first frame's gate armed
                // again (`tests::a_reload_arms_the_first_frames_gate_only_with_on_reload`).
                self.warm.reloaded();
                // A configuration that loads mends the one that did not
                // (`a_failed_reload_is_a_problem_until_one_succeeds`).
                self.effects.clear_problems_of("config");
                // The re-announcement, in the order the doc comment states.
                // Three dispatches and not one, each with its own snapshot,
                // because what `monitors` does changes what `layout` is
                // looking at -- `workspaces.lua` moves every desk in the first
                // and arranges the windows on the one in view in the second.
                self.trigger_restored();
                self.trigger_monitors_changed();
                self.trigger_relayout();
                self.dispatching -= 1;
                // As a hotplug does, after the handlers: a configuration that
                // made another monitor primary may declare nothing differently
                // (`a_reload_that_moves_the_primary_drops_the_old_primarys_scene`).
                self.sync_instances();
                // And what the held handlers' `act`s came to, which no
                // dispatch inside the hold could tell
                // (`a_sol_act_in_a_reloaded_configuration_hears_done_in_the_reloads_dispatch`).
                self.tell_settled_attempts();
                self.redraw = true;
                tracing::info!(config = ?self.scripts.as_ref().and_then(Scripts::source), "configuration reloaded");
                // And then look at what that produced -- at where it *lands*,
                // not at this frame, which is still the previous session's.
                // See `everything_is_off_stage` for both halves: why the
                // question is asked here and nowhere else -- a reload is both
                // the keypress that lost the desktop and the keypress anybody
                // reaches for when it is gone, so it is the one moment where
                // the answer is worth having whichever way it comes out -- and
                // why asking it of the current frame answered about the wrong
                // session.
                if self.everything_is_off_stage() == Some(true) {
                    tracing::warn!(
                        "when the movement this reload started has landed, every window will be \
                         drawn outside every screen. If that is not simply a workspace with \
                         nothing on it, a selection is carrying the desktop off-stage and only \
                         something that names that selection can carry it back: switch workspace \
                         away and back again, which re-states where every desk sits"
                    );
                }
                true
            }
            Err(err) => {
                tracing::error!(?err, "reload failed, keeping what was running");
                // On the overlay of the configuration still running, at its
                // file and line (`a_failed_reload_is_a_problem_until_one_succeeds`).
                // Replacing the last one: a second failed reload is one
                // problem, not two.
                self.effects.clear_problems_of("config");
                self.effects
                    .push_problem(crate::effect::host::config_problem(&format!("{err:#}")));
                false
            }
        }
    }

    /// Automatic reload (#223): store the settings, and arm or disarm the
    /// watch to match.
    ///
    /// `automatic = false` does not merely let the quiet period run out and
    /// reload nothing -- it tears every watch down, so the loop source that
    /// would otherwise wake for a change never fires at all. That is what
    /// makes the setting answer "never", not "eventually, if you wait long
    /// enough" (`autoreload::tests` and this module's own
    /// `tests::automatic_false_leaves_nothing_watched`).
    ///
    /// **A deadline already armed is cleared too, whichever way `automatic`
    /// moves.** `tty.rs` and `winit.rs` each hold a one-shot `calloop` timer
    /// with no token saved anywhere this could cancel it by, so a change
    /// noted just before `automatic` turns off would otherwise still reach
    /// its deadline and fire -- the timer callback checks
    /// [`Self::autoreload_settings`] itself before reloading (both call
    /// sites), but resetting the deadline here as well means a `quiet_ms`
    /// edited mid-burst does not inherit a countdown it never started.
    /// `tests::automatic_false_leaves_nothing_watched`,
    /// `tests::turning_automatic_off_clears_a_pending_deadline`.
    ///
    /// Reached from `Command::AutoReload`, which `self.apply` can run from
    /// anywhere a script runs -- `start_scripts` (cold start and every
    /// reload) and a binding of the user's own alike -- so this recomputes
    /// [`crate::autoreload::watch_roots`] every time rather than only at
    /// start-up: a directory created since the last reload (a first
    /// `user.lua`, just written) is picked up the next time anything calls
    /// `auto_reload`, which the shipped `init.lua` does on every reload.
    pub(crate) fn configure_autoreload(&mut self, settings: crate::autoreload::Settings) {
        if self.autoreload_settings != settings {
            tracing::debug!(?settings, "automatic reload settings set");
            self.autoreload_settings = settings;
            self.autoreload_debounce = crate::autoreload::Debounce::default();
        }
        let roots = if settings.automatic {
            crate::autoreload::watch_roots(self.scripts.as_ref().and_then(Scripts::source))
        } else {
            Vec::new()
        };
        self.autoreload_watcher.set_roots(&roots);
    }

    /// Warn once per path when a shell scene, pane style, or loading scene a
    /// script configured lives somewhere automatic reload does not watch --
    /// the gap `autoreload`'s module doc names: a plain absolute path set
    /// directly in `config.lua`, with none of `SOLIUM_SHELL_SCENE`/
    /// `SOLIUM_PANE`/`SOLIUM_QML_TITLEBAR`/`SOLIUM_LOADING` naming it instead
    /// (those are already folded into [`crate::autoreload::watch_roots`] by
    /// its own `override_roots`, so they never reach this function's warning).
    ///
    /// Called from `start_scripts`, after every reload as well as cold start,
    /// so a path a reload just changed to is checked too. Padded with the
    /// shipped `qml/` directory before comparing, so the
    /// ordinary case -- nothing overridden, every scene the one Solium ships
    /// -- never warns.
    /// `tests::warns_once_for_a_pane_style_set_outside_every_watched_root`,
    /// `tests::does_not_warn_for_a_shipped_default_style`,
    /// `tests::automatic_false_warns_about_nothing`.
    pub(crate) fn warn_about_unwatched_configured_paths(&mut self) {
        if !self.autoreload_settings.automatic {
            return;
        }
        let mut roots =
            crate::autoreload::watch_roots(self.scripts.as_ref().and_then(Scripts::source));
        roots.push(crate::assets::qml());

        let mut configured: Vec<std::path::PathBuf> = self
            .surfaces
            .iter()
            .map(|surface| surface.declared.scene.clone())
            .collect();
        if let Some(style) = crate::decoration::style_file(self.decorations.style()) {
            configured.push(style);
        }
        configured.push(crate::pane::loading_source(self.loading.scene.as_deref()));

        for path in newly_unwatched_paths(configured, &roots, &mut self.autoreload_unwatched_warned)
        {
            tracing::warn!(
                path = %path.display(),
                "set outside every directory automatic reload watches (#223); \
                 editing it will not reload Solium on its own"
            );
        }
    }

    /// Take the scripts, and act on whatever they asked for while loading.
    pub(crate) fn start_scripts(&mut self, scripts: Option<Scripts>) {
        // Before the scripts run, so `keyboard` answers truthfully even
        // in a configuration that never calls `keyboard{…}` -- which is
        // the common case, since the useful default is whatever the session's
        // `XKB_DEFAULT_*` already said.
        self.keyboard = crate::keymap::describe(self);
        let Some(mut scripts) = scripts else {
            self.scripts = None;
            self.watch_wm();
            return;
        };
        self.inhibitors.settings = crate::shortcuts_inhibit::Settings::default();
        let outcome = scripts.startup();
        // Its process in a scope of its own, when this is the session: a
        // new process each time one is started, and the same one after a
        // reload, which asks nothing.
        if let Some(pid) = scripts.pid() {
            self.session
                .window_manager(pid, scripts.chosen().cpu_weight);
        }
        // What was wrong with `wm.toml` when it was started, where a
        // mistake in any other part of the configuration is said.
        self.effects.clear_problems_of("wm.toml");
        if let Some(file) = crate::wm::Chosen::file() {
            for line in scripts.chosen_said() {
                self.effects
                    .push_problem(crate::effect::host::Problem::warning(
                        "wm.toml",
                        &file,
                        line.clone(),
                    ));
            }
        }
        self.scripts = Some(scripts);
        self.watch_wm();
        // What the configuration does to the keyboard as it starts is told
        // nothing, and what the keys do after it is:
        // `keyboard_change::tests::a_new_keymap_and_a_starting_configuration_are_told_nothing`.
        self.keyboard_told.forget();
        self.apply(outcome);
        // And its first moment, with the desktop as it stands once that is
        // applied: every window and monitor, as a window manager that was
        // just started, or has just loaded again, has heard of none.
        let snapshot = self.snapshot();
        if let Some(mut scripts) = self.scripts.take() {
            let outcome = scripts.started(snapshot);
            self.scripts = Some(scripts);
            self.apply(outcome);
        }
        self.keyboard_changed();
        self.refresh_inhibitors();
        self.warn_about_unwatched_configured_paths();
    }

    /// Have the event loop wake on the window manager's socket, the one
    /// there is now: an answer the compositor stopped waiting for is applied
    /// when it comes (`wm::wake`).
    pub(crate) fn watch_wm(&mut self) {
        let Some(watch) = self.wm_watch.as_mut() else {
            return;
        };
        let socket = self
            .scripts
            .as_ref()
            .filter(|scripts| !scripts.down())
            .and_then(|scripts| scripts.link.socket().ok());
        watch.on(socket);
    }

    pub(crate) fn trigger_monitors_changed(&mut self) {
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = scripts.monitors_changed(snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// Tell the scripts the problems changed. From `Solium::settle`, after
    /// the frame, never from `render::prepare`
    /// (`tests::settle_tells_the_scripts_once_per_change_of_the_problems`).
    pub(crate) fn trigger_problems_changed(&mut self) {
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = scripts.problems_changed(snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// One `effects`: its settings and its rules, or, when either did
    /// not parse, neither, with every error on the overlay (Ruling 28): the
    /// settings first, so the folders the same call's rules name load under
    /// its caps. `tests::a_refused_effects_setting_keeps_everything_as_it_was`,
    /// `tests::a_refused_set_with_broken_rules_says_both`.
    pub(crate) fn apply_effects_set(
        &mut self,
        rules: Result<Vec<crate::effect::rules::Rule>, Vec<crate::effect::rules::RuleError>>,
        settings: Result<crate::effect::settings::Settings, String>,
    ) {
        match settings {
            Err(error) => {
                self.effects.clear_problems_of("settings");
                self.effects
                    .push_problem(crate::effect::host::Problem::error(
                        "settings",
                        &self.wm_file(),
                        None,
                        error,
                    ));
                // The rules' own errors too, as they say them alone; rules
                // that parsed are not taken, since the set is refused.
                if rules.is_err() {
                    self.apply_effects(rules);
                }
            }
            Ok(settings) => {
                self.effects.clear_problems_of("settings");
                if rules.is_ok() {
                    self.apply_settings(settings);
                }
                self.apply_effects(rules);
            }
        }
    }

    /// `startup`'s `first_frame`, the first frame's gate: taken whole,
    /// or refused on the overlay under `startup`, keeping what ran.
    /// `tests::sol_startup_configures_the_gate_and_a_refusal_keeps_what_ran`.
    pub(crate) fn apply_startup(&mut self, first_frame: Result<crate::warm::FirstFrame, String>) {
        self.effects.clear_problems_of("startup");
        match first_frame {
            Ok(first_frame) => self.warm.configure(first_frame),
            Err(error) => self
                .effects
                .push_problem(crate::effect::host::Problem::error(
                    "startup",
                    &self.wm_file(),
                    None,
                    error,
                )),
        }
    }

    /// The engine's own keys, `limits` and `present` (Ruling 28), and `xray`
    /// and `memo` (Rulings F29, F30): kept for what reads them.
    /// `effects.memo.split` goes to the host before anything binds, so the
    /// user's rules `apply_effects` binds next, and a style's rebound here
    /// when it changed, are split by it.
    /// `tests::real_client::the_memo_split_key_reaches_the_bound_chain`.
    pub(crate) fn apply_settings(&mut self, settings: crate::effect::settings::Settings) {
        let split = self.effects.set_memo_split(settings.memo.split);
        // Before anything plays them: what the configuration's presents will
        // name, wanted up front so the first one finds them compiled (#300).
        self.effects.want("load", settings.load.iter().cloned());
        self.effect_settings = settings;
        // And what `effects.on` plays, for the same reason.
        self.apply_transitions();
        self.apply_bends();
        if split {
            self.apply_style_rules();
        }
    }

    /// Rules from `effects`: all of them bound and runnable, or none
    /// taken and the errors on the overlay, so a broken set keeps the rules
    /// that ran (`tests::a_broken_rule_keeps_the_rules_that_ran`,
    /// `tests::a_blur_rule_without_source_binds_and_live_is_refused`). The rules
    /// taken hold their programs and a set replaced gives its back
    /// (`tests::a_replaced_rule_set_holds_only_its_own_programs`); a set
    /// refused leaves no compile asked for
    /// (`tests::a_refused_rule_set_leaves_no_compile_asked_for`). A reload
    /// replays `effects`, so rules are bound again at every config load
    /// (`tests::a_reload_binds_the_rules_against_the_folders_it_read`).
    pub(crate) fn apply_effects(
        &mut self,
        rules: Result<Vec<crate::effect::rules::Rule>, Vec<crate::effect::rules::RuleError>>,
    ) {
        self.bind_rules(rules, FreshSlots::IfChanged);
    }

    /// [`Self::apply_effects`], told whether a set that differs only in its
    /// params may keep the running slots.
    fn bind_rules(
        &mut self,
        rules: Result<Vec<crate::effect::rules::Rule>, Vec<crate::effect::rules::RuleError>>,
        fresh_slots: FreshSlots,
    ) {
        use crate::effect::host::Problem;
        use crate::effect::plan::{Chains, rule_problem};
        use crate::effect::rules::{Fill, Origin, RuleKey};
        let file = self.wm_file();
        let rules = match rules {
            Ok(rules) => rules,
            Err(errors) => {
                self.effects.clear_problems_of("rules");
                for error in errors {
                    self.effects.push_problem(Problem::error(
                        "rules",
                        &file,
                        None,
                        format!(
                            "effects.rules, rule {}, `{}`: {}",
                            error.rule, error.key, error.message
                        ),
                    ));
                }
                return;
            }
        };
        let running = self.rules_generation;
        // What the configuration's settings expand to (#78), ahead of the
        // user's rules and bound with them.
        let expansion = self.effect_settings.expansion();
        let same = |running: &[crate::effect::rules::Rule],
                    taken: &[crate::effect::rules::Rule]| {
            running.len() == taken.len()
                && running
                    .iter()
                    .zip(taken)
                    .all(|(running, taken)| running.same_but_params(taken))
        };
        let same_rules =
            same(self.rules.user(), &rules) && same(self.rules.expansion(), &expansion);
        let mut taken =
            crate::effect::rules::Rules::new(Vec::new(), expansion, rules, running.wrapping_add(1));
        let before = self.rules.effects();
        self.effects.want("rules", taken.effects());
        let mut bound = Vec::new();
        let mut problems = Vec::new();
        for (index, rule) in taken.user().iter().enumerate() {
            if rule.fill == Fill::Off {
                continue;
            }
            match Chains::bind(&mut self.effects, rule) {
                Ok(chain) => bound.push((
                    Origin::User,
                    u32::try_from(index).unwrap_or(u32::MAX),
                    chain,
                )),
                Err(problem) => problems.push(rule_problem(index + 1, problem, &file)),
            }
        }
        // `effects.client_blur`'s, bound one by one as a style's are: one
        // that cannot bind (its effect gone from both folders, say) is named
        // on the overlay under `client_blur` and costs only its own slot,
        // never the user's rules.
        // `tests::a_client_blur_that_cannot_bind_costs_only_its_own_slots`.
        let mut expansion_problems = Vec::new();
        let mut expansion_bound = Vec::new();
        for (index, rule) in taken.expansion().iter().enumerate() {
            if rule.fill == Fill::Off {
                continue;
            }
            match Chains::bind(&mut self.effects, rule) {
                Ok(chain) => {
                    expansion_bound.push(rule.clone());
                    bound.push((
                        Origin::Expansion,
                        u32::try_from(index).unwrap_or(u32::MAX),
                        chain,
                    ));
                }
                Err(problem) => expansion_problems.push(Problem::error(
                    "client_blur",
                    &file,
                    problem.line,
                    format!("effects.client_blur: {}", problem.message),
                )),
            }
        }
        self.effects.clear_problems_of("rules");
        if !problems.is_empty() {
            for problem in problems {
                self.effects.push_problem(problem);
            }
            self.effects.want("rules", before);
            self.effects.hold(self.chains.programs());
            return;
        }
        self.effects.clear_problems_of("client_blur");
        if !expansion_problems.is_empty() {
            // Only what bound stays wanted, so what `client_blur` named is
            // one problem, its own, and not a missing effect beside it.
            let kept = crate::effect::rules::Rules::new(
                Vec::new(),
                expansion_bound,
                taken.user().to_vec(),
                0,
            );
            self.effects.want("rules", kept.effects());
        }
        // Each only once: the two rules name one effect.
        expansion_problems.dedup_by(|a, b| a.message == b.message);
        for problem in expansion_problems {
            self.effects.push_problem(problem);
        }
        // A set that differs from the running one only in its links' params,
        // binding to chains that run the same passes, keeps the running
        // generation: every slot keeps its capture and targets, and the new
        // params alone run each chain again (`SlotState::params`). The mobile
        // shell animates a corner radius by re-sending its rules each step,
        // which recaptured every window each step before (#305,
        // `tests::a_rule_set_resent_with_new_params_keeps_its_generation`).
        // Anything else starts afresh, as a rebind after the probe must.
        let keep = fresh_slots == FreshSlots::IfChanged
            && same_rules
            && bound.iter().all(|(origin, index, chain)| {
                let key = RuleKey {
                    origin: *origin,
                    index: *index,
                    generation: running,
                };
                self.chains
                    .get(key)
                    .is_some_and(|running| running.runs_as(chain))
            });
        let generation = if keep {
            running
        } else {
            running.wrapping_add(1)
        };
        if keep {
            taken = crate::effect::rules::Rules::new(
                Vec::new(),
                taken.expansion().to_vec(),
                taken.user().to_vec(),
                generation,
            );
        }
        self.rules_generation = generation;
        for (origin, index, chain) in bound {
            let key = RuleKey {
                origin,
                index,
                generation,
            };
            self.chains.insert(key, chain);
        }
        self.chains.retain_generation(Origin::User, generation);
        self.chains.retain_generation(Origin::Expansion, generation);
        self.effects.hold(self.chains.programs());
        // A client is offered a blur only while a rule draws one (#78).
        self.background_effect.offer(taken.draws_regions());
        self.rules = taken;
        self.redraw = true;
    }

    /// Bind every rule again, after the formats probe changed what is known
    /// (Ruling 11): the user's rules through `apply_effects`, a new
    /// generation, so every slot starts afresh, and the style's through
    /// `apply_style_rules`.
    /// `tests::the_formats_probe_rebinds_the_rules_after_the_frame`,
    /// `tests::the_formats_probe_rebinds_the_styles_rules_too`.
    pub(crate) fn rebind_effects(&mut self) {
        self.rebind = false;
        let user = self.rules.user().to_vec();
        self.bind_rules(Ok(user), FreshSlots::Always);
        self.apply_style_rules();
    }

    /// The configured style's `effects.lua`: its problems on the overlay
    /// under `style:<name>`, its effects wanted (origin `"style"`) and every
    /// rule bound now, never lazily in `prepare` (Ruling 15). A rule that
    /// cannot bind is a problem too, at the file and line of what failed or
    /// else at `effects.lua`, and its slot stays empty; the others run.
    /// `tests::a_styles_rules_are_bound_when_it_is_applied_and_its_problems_are_on_the_overlay`,
    /// `tests::a_style_rule_that_cannot_bind_is_a_problem_and_the_others_run`,
    /// `tests::the_formats_probe_rebinds_the_styles_rules_too`.
    ///
    /// Of every style some window is framed in, one list after another: a
    /// window with a style of its own has that style's rules (#234).
    /// `tests::two_windows_of_two_styles_each_have_their_styles_rules`.
    pub(crate) fn apply_style_rules_from(&mut self, dirs: &[std::path::PathBuf]) {
        use crate::effect::rules::{Fill, Origin};
        let read: Vec<(&std::path::Path, crate::style::StyleRules)> = dirs
            .iter()
            .map(|dir| (dir.as_path(), crate::style::rules_of(dir)))
            .collect();
        let names: Vec<String> = read
            .iter()
            .flat_map(|(_, read)| read.rules.iter())
            .filter_map(|rule| match &rule.fill {
                Fill::Chain(links) => Some(links.iter().map(|link| link.effect.clone())),
                Fill::Off => None,
            })
            .flatten()
            .collect();
        self.effects.want("style", names);
        let mut problems = Vec::new();
        for (dir, read) in &read {
            self.bind_style_rules(dir, read, &mut problems);
        }
        let generations: Vec<u32> = read.iter().map(|(_, read)| read.generation).collect();
        self.chains.retain_generations(Origin::Style, &generations);
        // What the style's chains run is held with the rest, so a style
        // replaced gives its programs back and nothing it asked for is
        // forgotten before it compiles
        // (`tests::a_replaced_style_holds_only_its_own_programs`).
        self.effects.hold(self.chains.programs());
        self.list_style_problems(problems);
        // The scenes' materials with them: what has the rules bound again, an
        // effect edited or the formats found, is as true of these.
        // `tests::real_client::regions::a_material_is_bound_again_with_the_rules`.
        self.rebind_materials();
        self.redraw = true;
    }

    /// Bind one style folder's rules, for [`Self::apply_style_rules_from`],
    /// adding what is wrong with them to `problems`.
    fn bind_style_rules(
        &mut self,
        dir: &std::path::Path,
        read: &crate::style::StyleRules,
        problems: &mut Vec<crate::effect::host::Problem>,
    ) {
        use crate::effect::host::Problem;
        use crate::effect::plan::Chains;
        use crate::effect::rules::{Fill, Origin, RuleKey};
        let effect = dir
            .file_name()
            .map(|name| format!("style:{}", name.to_string_lossy()))
            .unwrap_or_default();
        let file = dir.join("effects.toml");
        problems.extend(read.problems.iter().cloned());
        for (index, rule) in read.rules.iter().enumerate() {
            if rule.fill == Fill::Off {
                continue;
            }
            let key = RuleKey {
                origin: Origin::Style,
                index: u32::try_from(index).unwrap_or(u32::MAX),
                generation: read.generation,
            };
            match Chains::bind(&mut self.effects, rule) {
                Ok(chain) => self.chains.insert(key, chain),
                Err(problem) => {
                    self.chains.remove(key);
                    problems.push(Problem {
                        effect: effect.clone(),
                        message: format!("effects.toml, rule {}: {}", index + 1, problem.message),
                        file: if problem.line.is_some() {
                            problem.file
                        } else {
                            file.clone()
                        },
                        ..problem
                    });
                }
            }
        }
    }

    /// `apply_style_rules_from` for the folder the configured style's frames
    /// are built from (`decoration::style_dir`: none for `none`, a
    /// single-file decoration or a name that is nowhere).
    /// `tests::the_formats_probe_rebinds_the_styles_rules_too`,
    /// `tests::sol_pane_binds_the_styles_rules_and_a_reload_binds_them_again`.
    pub(crate) fn apply_style_rules(&mut self) {
        let mut dirs: Vec<std::path::PathBuf> =
            crate::decoration::style_dir(self.decorations.style())
                .into_iter()
                .collect();
        // Of a window that has a style of its own, or is on its way from one
        // to another: the one it asks for, the one it is drawn in, and the one
        // it is leaving. Every other window's is the one in charge.
        for pane in self.panes.iter() {
            let id = pane.id();
            if pane.own_style().is_none()
                && pane.handover().is_none()
                && !self.decorations.changing_alone(id)
            {
                continue;
            }
            let drawn = pane.decoration();
            let leaving = pane.spare().filter(|_| pane.handover().is_some());
            let named = pane.own_style().into_iter().chain(
                drawn
                    .into_iter()
                    .chain(leaving)
                    .filter_map(crate::decoration::Decoration::built_style),
            );
            for dir in named.filter_map(|name| crate::decoration::style_dir(Some(name))) {
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        self.apply_style_rules_from(&dirs);
    }

    /// Every pane style's problems, now `problems`: replaced only when they
    /// differ from what is listed, so a style applied again unchanged tells
    /// the `problems` listeners nothing
    /// (`tests::a_styles_rules_are_bound_when_it_is_applied_and_its_problems_are_on_the_overlay`).
    fn list_style_problems(&mut self, problems: Vec<crate::effect::host::Problem>) {
        let mut unique: Vec<crate::effect::host::Problem> = Vec::with_capacity(problems.len());
        for problem in problems {
            if !unique.contains(&problem) {
                unique.push(problem);
            }
        }
        let listed = self
            .effects
            .problems()
            .iter()
            .filter(|each| each.effect.starts_with("style:"));
        if listed.eq(unique.iter()) {
            return;
        }
        self.effects.clear_problems_prefixed("style:");
        for problem in unique {
            self.effects.push_problem(problem);
        }
    }

    /// Tell the scripts they have replaced a running session's, not started one.
    ///
    /// Called from [`Self::reload`] and from nowhere else: a cold start has
    /// nothing to restore, and firing it there would make the event mean
    /// "loaded", which is a thing a script's own top level already is.
    fn trigger_restored(&mut self) {
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = scripts.restored(snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// Every window's frame has just changed style: each keeps the outer
    /// rectangle it had, `slots`, its client resized to the room the new
    /// frame leaves, and the layout runs again.
    ///
    /// But for a window that changed style by itself, which is handed over
    /// from the frame it had ([`Self::hand_over`]).
    pub(super) fn restyled(
        &mut self,
        mut slots: Vec<(Window, Rectangle<i32, Logical>)>,
        now: Duration,
    ) {
        self.hand_over(&mut slots, now);
        // A window this was not about is where it was, and is left alone: put
        // back, one still gliding would have its glide cut short.
        let after = self.outers_before_restyle();
        slots.retain(|slot| !after.contains(slot));
        self.keep_outers(slots, now);
        self.redraw = true;
        // Resizing each window in place keeps a floating arrangement looking
        // right, but a tiled one is the layout's arithmetic and only the
        // layout can redo it.
        self.trigger_relayout();
    }

    /// Build some of the frames a change of style is waiting for, within
    /// `config.pane_build`, and once they are all ready put every window in
    /// its new frame at once (#226). Once a pass, before anything is drawn:
    /// the frames already there are drawn meanwhile, so a layout's glide goes
    /// on moving rather than standing still while every frame is built.
    pub(crate) fn build_frames(&mut self, now: Duration) {
        if !self.decorations.building() {
            return;
        }
        // Another pass, whatever happens here: one to build in, or one to
        // draw the new frames in.
        self.redraw = true;
        if !self.decorations.build_some(self.decorations.budget())
            || self.decorations.waiting(&self.panes)
        {
            return;
        }
        let slots = self.outers_before_restyle();
        self.decorations.swap(&mut self.panes);
        self.restyled(slots, now);
    }

    /// Take a window out of the layout that holds it, where it is: whether
    /// its `cramped` changed.
    pub(super) fn unplace(&mut self, id: u64) -> bool {
        self.out_of_trees(id);
        let Some(pane) = self.panes.by_script_id(id).map(Pane::id) else {
            return false;
        };
        // Let go of altogether: a placement that was holding it at its tile
        // until its client answered holds it no longer.
        // `a_window_let_go_by_its_layout_is_not_held_in_its_old_tile`.
        self.let_go_of_answer(pane);
        let Some(pane) = self.panes.get_mut(pane) else {
            return false;
        };
        pane.untile();
        let changed = pane.cramped();
        pane.set_cramped(false);
        changed
    }

    /// Tell the window manager that a window's title, or its application's
    /// name, changed: only one that listens for it, since an application
    /// changes its title as often as it likes and a snapshot is not free.
    pub(crate) fn tell_renamed(&mut self, window: &Window) {
        if !self
            .scripts
            .as_ref()
            .is_some_and(|scripts| scripts.listens_to("renamed"))
        {
            return;
        }
        let id = self.window_id(window);
        if id == 0 {
            return;
        }
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = scripts.renamed(id, snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// Tell the window manager of each window whose application has drawn
    /// it at a size of its own rather than the one it was placed at
    /// (`Self::land_on`). Once a pass, after the holds are settled: not from
    /// inside the settling, which is walking them.
    /// `tests::real_client::fullscreen_glides::a_window_manager_is_told_the_size_an_application_took`.
    pub(crate) fn tell_sized(&mut self) {
        if self.took_sizes.is_empty() {
            return;
        }
        for (id, size) in std::mem::take(&mut self.took_sizes) {
            let snapshot = self.snapshot();
            let Some(mut scripts) = self.scripts.take() else {
                return;
            };
            let outcome = scripts.sized(id, size, snapshot);
            self.scripts = Some(scripts);
            self.apply(outcome);
        }
    }

    pub(crate) fn trigger_relayout(&mut self) {
        // What this pass lays the windows out against, so a reserve that
        // changes later runs it again, and one that has not does not
        // (`real_client::reflow_on_close::hosted::a_scene_reserve_overrides_its_edge_and_reflows_the_layout_once`).
        self.laid_out_reserves = self.reserves();
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = scripts.relayout(snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// Tell scripts a drag finished, so a layout can put the window back.
    /// Tell the `drag` or the `resizing` listeners, as `gesture` says, how a
    /// drag of `window` has got on: `crate::input::grab::settle_drags` is the
    /// one caller.
    pub(crate) fn trigger_drag(
        &mut self,
        gesture: crate::input::grab::Gesture,
        window: &Window,
        phase: &'static str,
        x: f64,
        y: f64,
    ) {
        let id = self.window_id(window);
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = match gesture {
            crate::input::grab::Gesture::Move => scripts.dragged(id, phase, x, y, snapshot),
            crate::input::grab::Gesture::Resize => scripts.resizing(id, phase, x, y, snapshot),
        };
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// Tell the window manager a binding was let go, or how its own
    /// operation goes: [`crate::input::operation::settle`]. A binding only
    /// when it listens, before a snapshot is taken for it.
    pub(crate) fn tell_pointer_did(&mut self, told: crate::input::operation::Told) {
        use crate::input::operation::Told;
        if matches!(told, Told::Released(_)) && !self.hears("key-released") {
            return;
        }
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = match told {
            Told::Released(combo) => scripts.key_released(&combo, snapshot),
            Told::Operation { phase, at, by } => {
                scripts.operation(phase, (at.x, at.y), (by.x, by.y), snapshot)
            }
        };
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// Whether the window manager listens to the event of this name.
    pub(super) fn hears(&self, event: &str) -> bool {
        self.scripts
            .as_ref()
            .is_some_and(|scripts| scripts.listens_to(event))
    }

    /// Tell a window manager that listens which window the pointer is over
    /// and where it is, when either changed since it was last told: once a
    /// pass, since a window may move under a pointer that stands still.
    /// `tests::real_client::follow::operation::the_pointer_is_told_once_a_pass_and_only_to_one_that_listens`.
    pub(crate) fn tell_pointer(&mut self) {
        let (over, moved) = (self.hears("pointer-over"), self.hears("pointer-moved"));
        if !over && !moved {
            return;
        }
        let seen = crate::input::operation::Seen {
            over: self.window_pointed(),
            // Locked, where it is belongs to the lock screen.
            at: match self.seat.get_pointer() {
                Some(pointer) if self.lock.is_none() => pointer.current_location(),
                _ => self.pointer_seen.at,
            },
        };
        let was = std::mem::replace(&mut self.pointer_seen, seen);
        let (over, moved) = (over && was.over != seen.over, moved && was.at != seen.at);
        if !over && !moved {
            return;
        }
        let snapshot = self.snapshot();
        let Some(scripts) = self.scripts.as_mut() else {
            return;
        };
        let outcome = scripts.pointer(
            over.then_some(seen.over),
            moved.then_some((seen.at.x, seen.at.y)),
            snapshot,
        );
        self.apply(outcome);
    }

    /// Tell a window manager that listens what became of a drag since it was
    /// last told: once a pass, since most of it is heard from under the
    /// pointer's own lock, where the desktop cannot be looked at. What a
    /// drag is about, and never what is in it.
    /// `tests::real_client::dnd::a_window_manager_hears_a_drags_life_and_never_its_data`.
    pub(crate) fn tell_drag(&mut self) {
        // Locked, it waits: a drag that was under way is told its end, and
        // never at the lock screen.
        if self.lock.is_some() {
            return;
        }
        let told = self.drag.take_settled();
        if told.is_empty() || !self.hears("drag-and-drop") {
            return;
        }
        for each in told {
            let (from, over) = (
                self.drag_window(each.from.as_ref()),
                self.drag_window(each.over.as_ref()),
            );
            let snapshot = self.snapshot();
            let Some(scripts) = self.scripts.as_mut() else {
                return;
            };
            let outcome = scripts.drag_and_drop(&each, from, over, snapshot);
            self.apply(outcome);
        }
    }

    /// Offer the window manager what an application asks of its own window:
    /// whether it is the window manager's to do. Nothing, for one that does
    /// not listen, and the compositor does it as it always has.
    /// `tests::real_client::follow::operation::a_request_is_the_window_managers_when_it_takes_it`.
    pub(crate) fn offer(&mut self, window: &Window, what: solium_wm_protocol::Request) -> bool {
        let id = self.window_id(window);
        if id == 0 || !self.hears("requested") {
            return false;
        }
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return false;
        };
        let outcome = scripts.requested(id, what, snapshot);
        self.scripts = Some(scripts);
        let taken = outcome.handled;
        self.apply(outcome);
        taken
    }

    pub(crate) fn trigger_drop(&mut self, window: &Window, x: f64, y: f64) {
        let id = self.window_id(window);
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = scripts.dropped(id, x, y, snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// Offer a modified wheel turn to scripts. Returns whether one took it.
    pub(crate) fn trigger_scroll(&mut self, dx: f64, dy: f64) -> bool {
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return false;
        };
        let outcome = scripts.scrolled(dx, dy, snapshot);
        self.scripts = Some(scripts);
        let handled = outcome.handled;
        self.apply(outcome);
        handled
    }
}

/// Whether binding a rule set may keep the slots the running set filled:
/// only when nothing but params changed (`IfChanged`, `effects`), never
/// after the formats probe, whose rebind must start every slot afresh
/// (`Always`, `rebind_effects`). #305.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FreshSlots {
    IfChanged,
    Always,
}

#[cfg(test)]
mod tests {
    use super::newly_unwatched_paths;
    use std::{collections::HashSet, path::PathBuf};

    /// A path with no root covering it is reported, once.
    #[test]
    fn an_unwatched_path_is_returned_once() {
        let path = PathBuf::from("/home/me/dev/my-shell/Shell.qml");
        let mut warned = HashSet::new();
        assert_eq!(
            newly_unwatched_paths(vec![path.clone()], &[], &mut warned),
            vec![path.clone()]
        );
        assert!(warned.contains(&path));
    }

    /// A root covering the path (an exact root, or an ancestor directory)
    /// means nothing is reported.
    #[test]
    fn a_watched_path_is_never_returned() {
        let root = PathBuf::from("/home/me/.config/solium");
        let path = root.join("qml").join("panes").join("mine").join("Pane.qml");
        let mut warned = HashSet::new();
        assert!(newly_unwatched_paths(vec![path], &[root], &mut warned).is_empty());
        assert!(warned.is_empty());
    }

    /// Having warned about a path once, a later call with the same `warned`
    /// set does not return it again -- the log line it drove is not meant to
    /// repeat every reload.
    #[test]
    fn an_already_warned_path_is_not_returned_again() {
        let path = PathBuf::from("/home/me/dev/my-shell/Shell.qml");
        let mut warned = HashSet::new();
        warned.insert(path.clone());
        assert!(newly_unwatched_paths(vec![path], &[], &mut warned).is_empty());
    }
}
