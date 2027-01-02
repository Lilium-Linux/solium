//! What stands bent (`effects.bend`, `crate::bend`): which window, menu,
//! panel, layer surface or drag does now, and what turns it.

use std::time::Duration;

use super::{hit_test::Above, *};
use crate::{
    bend::{Bending, Key, Made},
    effect::{
        bend::{Backing, Bend, By, Held},
        rules::{Facts, Part, PartRef},
    },
    pane::PaneId,
    present::{Back, Geometry, Plays},
};

/// A part the pointer turns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Turned {
    Pane(PaneId),
    Part(Key),
}

impl Solium {
    /// Move every part that stands bent on to `now`, the pass's instant, and
    /// begin and end what the configuration says of each. Nothing with no
    /// `effects.bend`, once what stood bent is flat again.
    /// `tests::real_client::reflow_on_close::bends::a_window_stands_bent_while_its_entry_matches`.
    pub(crate) fn bend(&mut self, now: Duration) {
        if self.effect_settings.bend.is_empty()
            && self.parts.is_empty()
            && !self.panes.iter().any(|pane| pane.bending().is_some())
        {
            return;
        }
        let pointer = self.seat.get_pointer().map(|it| it.current_location());
        self.bend_panes(now, pointer);
        self.bend_parts(now, pointer);
    }

    fn bend_panes(&mut self, now: Duration, pointer: Option<Point<f64, Logical>>) {
        let any = self.effect_settings.bend.any(|part| *part == Part::Pane);
        let panes: Vec<PaneId> = self
            .panes
            .iter()
            .filter(|pane| any || pane.bending().is_some())
            .map(Pane::id)
            .collect();
        for id in panes {
            let Some(pane) = self.panes.get(id) else {
                continue;
            };
            let outer = self.pane_outer(pane);
            let size = (f64::from(outer.size.w), f64::from(outer.size.h));
            // One that leaves, leaves as it stands: its fade is drawn on it.
            if !pane.leaving() {
                // One effect is drawn at a time: what opens it goes first.
                let busy = pane.bending().is_none()
                    && self
                        .drawn_at(pane, outer, now)
                        .deform
                        .is_some_and(|deform| !deform.effect.is_at_rest());
                // The same as it was, which is nearly always: nothing is made.
                let bend = if any && !busy {
                    self.with_facts(id, |facts| {
                        let bend = self.effect_settings.bend.of(PartRef::Pane, facts);
                        let held = pane.bending();
                        let same = match (bend, held) {
                            (Some(bend), Some(held)) => *bend == *held.bend() && self.runs(held),
                            (None, None) => true,
                            _ => false,
                        };
                        (!same).then(|| bend.cloned())
                    })
                    .unwrap_or(Some(None))
                } else {
                    Some(None)
                };
                match bend {
                    None => {
                        if let Some(held) = self.panes.get_mut(id).and_then(Pane::bending_mut) {
                            held.resume();
                        }
                    }
                    Some(bend) => {
                        let next = self.next(pane.bending().cloned(), bend.as_ref());
                        if let Some(held) = self.panes.get_mut(id) {
                            if held.bending().is_none() && next.is_some() {
                                held.meshes_mut().begin();
                            }
                            held.set_bending(next);
                        }
                    }
                }
            }
            let at = pointer.and_then(|at| {
                let pane = self.panes.get(id)?;
                pane.bending().filter(|held| held.follows_pointer())?;
                share(at, self.drawn_at(pane, outer, now).rect)
            });
            if let Some(held) = self.panes.get_mut(id).and_then(Pane::bending_mut) {
                held.pointer(at);
                held.step(now, size);
            }
            if let Some(held) = self.panes.get_mut(id)
                && held.bending().is_some_and(Bending::over)
            {
                held.set_bending(None);
            }
        }
    }

    fn bend_parts(&mut self, now: Duration, pointer: Option<Point<f64, Logical>>) {
        let found = self.bendable();
        for (key, rect, bend) in &found {
            if self.parts.get(key).is_none() {
                if let Some(begun) = self.next(None, bend.as_ref()) {
                    self.parts.begin(key.clone(), begun);
                }
            } else {
                let held = self.parts.get(key).map(|part| part.bending.clone());
                let next = self.next(held, bend.as_ref());
                if let Some((part, next)) = self.parts.get_mut(key).zip(next) {
                    part.bending = next;
                }
            }
            if let Some(part) = self.parts.get_mut(key) {
                part.bending
                    .pointer(pointer.and_then(|at| share(at, *rect)));
                part.bending.step(now, (rect.size.w, rect.size.h));
                // Flat, it is pressed where it lies.
                if part.bending.geometry().is_none() {
                    part.bent = None;
                }
            }
        }
        // One that has gone, and one that is flat again.
        self.parts.keep(
            |part| !part.bending.over() && found.iter().any(|(key, ..)| *key == part.key),
            &mut self.pool,
        );
    }

    /// Every part that is no window and may stand bent, where it is flat and
    /// what bends it now.
    fn bendable(&self) -> Vec<(Key, Rectangle<f64, Logical>, Option<Bend>)> {
        let bends = &self.effect_settings.bend;
        let held = |kind: fn(&Key) -> bool| self.parts.iter().any(|part| kind(&part.key));
        let mut found = Vec::new();
        if bends.any(|part| *part == Part::Popup) || held(|key| matches!(key, Key::Popup(_))) {
            for (pane, window) in self.on_screen() {
                // A menu of a window in three dimensions is on the window's
                // own plane or mesh, and bends with it.
                let Some(window) = window.filter(|_| !self.stands_in_space(pane)) else {
                    continue;
                };
                let menus = crate::bend::draw::menus(self, &window);
                if menus.is_empty() {
                    continue;
                }
                let bend = self
                    .with_facts(pane, |facts| bends.of(PartRef::Popup, facts).cloned())
                    .flatten();
                found.extend(
                    menus
                        .into_iter()
                        .map(|menu| (Key::Popup(menu.surface.id()), menu.rect, bend.clone())),
                );
            }
        }
        if bends.any(|part| matches!(part, Part::Surface(_)))
            || held(|key| matches!(key, Key::Surface(..)))
        {
            for surface in self.surfaces.iter() {
                let name = surface.name();
                let facts = Facts {
                    surface: name,
                    ..Facts::default()
                };
                let bend = bends.of(PartRef::Surface(name), &facts);
                for output in self.space.outputs() {
                    if let Some(area) = crate::render::instance_area(self, surface.id(), output) {
                        found.push((
                            Key::Surface(surface.id(), output.name()),
                            area.to_f64(),
                            bend.cloned(),
                        ));
                    }
                }
            }
        }
        if bends.any(|part| matches!(part, Part::LayerShell(_)))
            || held(|key| matches!(key, Key::LayerShell(_)))
        {
            for output in self.space.outputs() {
                let Some(area) = self.space.output_geometry(output) else {
                    continue;
                };
                let map = layer_map_for_output(output);
                for layer in map.layers() {
                    let Some(geometry) = map.layer_geometry(layer) else {
                        continue;
                    };
                    let namespace = layer.namespace();
                    let facts = Facts {
                        layer_shell: namespace,
                        blur_region: crate::background_effect::region_of(layer.wl_surface())
                            .is_some(),
                        ..Facts::default()
                    };
                    found.push((
                        Key::LayerShell(layer.wl_surface().id()),
                        Rectangle::new(geometry.loc + area.loc, geometry.size).to_f64(),
                        bends.of(PartRef::LayerShell(namespace), &facts).cloned(),
                    ));
                }
            }
        }
        if (bends.any(|part| *part == Part::Drag) || held(|key| *key == Key::Drag))
            && let Some((drag, placed)) = self.drag.drag().zip(self.drag_placed())
        {
            let monitor = self
                .output_of(placed.rect.to_i32_round())
                .map(|output| output.name())
                .unwrap_or_default();
            let facts = Facts {
                monitor: &monitor,
                state: drag.state().name(),
                action: drag.action().name(),
                mime: drag.mime_types(),
                ..Facts::default()
            };
            found.push((
                Key::Drag,
                placed.rect,
                bends.of(PartRef::Drag, &facts).cloned(),
            ));
        }
        found
    }

    /// What `held` becomes when `bend` is what the configuration says now:
    /// begun, going on, sent back to flat, or nothing.
    fn next(&self, held: Option<Bending>, bend: Option<&Bend>) -> Option<Bending> {
        let Some(mut held) = held else {
            let bend = bend?;
            return Some(Bending::new(bend.clone(), self.made(bend)?));
        };
        match bend {
            Some(bend) if *bend == *held.bend() && self.runs(&held) => held.resume(),
            Some(bend) if bend.play.effect == held.bend().play.effect => match self.made(bend) {
                Some(made) if held.as_many(&made.geometry) => held.configure(bend, made),
                Some(made) => return Some(Bending::new(bend.clone(), made)),
                // Its folder is being read again: as it was until it runs.
                None => {}
            },
            // Another effect: this one goes back to flat and that one begins
            // there.
            _ if held.over() => return self.next(None, bend),
            _ => held.unbend(),
        }
        Some(held).filter(|held| !held.over())
    }

    fn runs(&self, held: &Bending) -> bool {
        self.effects.by_id(held.effect()).is_some()
    }

    /// `bend`'s effect, bound: `None` while its folder is not there, is not
    /// yet compiled, or will not have these params, which the overlay says.
    fn made(&self, bend: &Bend) -> Option<Made> {
        let name = bend.play.effect.as_str();
        let effect = self.effects.upcoming(name)?;
        let loaded = self.effects.by_id(effect)?;
        if !self.effects.plays(name) {
            return None;
        }
        let bound = self.bound_to_play(name, &bend.play.params)?.1.ok()?;
        let mut back_params = None;
        let back = match &bend.back {
            Backing::Mirrored => Back::Mirrored,
            Backing::Nothing => Back::Nothing,
            Backing::Colour(colour) => Back::Colour(*colour),
            Backing::Effect(name, params) => {
                back_params = self.effects.upcoming(name).and_then(|effect| {
                    let bound = self.bound_to_play(name, params)?.1.ok()?;
                    Some((effect, bound.pixels))
                });
                Back::Pixels
            }
        };
        Some(Made {
            geometry: Geometry {
                effect,
                progress: 1.0,
                params: bound.params,
                pixels: bound.pixels,
                axis: bend.play.axis.unwrap_or_default(),
                seed: 0.0,
                failed: crate::effect::settings::PresentFailed::Flat,
                on_reload: crate::effect::settings::PresentReload::Flat,
                plays: Plays::Stand,
                direction: 0.0,
                lens: bend
                    .play
                    .perspective
                    .unwrap_or(self.effect_settings.perspective),
                bleed: bend.play.bleed.unwrap_or(bound.bleed),
                grab: (0.5, 0.5),
                lag: (0.0, 0.0),
                back,
            },
            names: crate::bend::names(loaded.defaults()),
            own_pixels: loaded.spec().pixels.is_none(),
            back: back_params,
        })
    }

    /// Whether `pane` is drawn in three dimensions as of the last pass, or
    /// will be by what it stands bent through now.
    fn stands_in_space(&self, pane: PaneId) -> bool {
        self.panes.get(pane).is_some_and(|held| {
            held.bending().is_some()
                || self.in_space(
                    held,
                    &self.drawn_at(held, self.pane_outer(held), self.pass_time()),
                )
        })
    }

    /// Whether anything that stands bent is on its way anywhere, and so asks
    /// for the next pass.
    /// `tests::real_client::reflow_on_close::bends::a_window_stands_bent_while_its_entry_matches`.
    pub(super) fn bends_move(&self) -> bool {
        self.parts.iter().any(|part| part.bending.moves())
            || self
                .panes
                .iter()
                .any(|pane| pane.bending().is_some_and(Bending::moves))
    }

    /// The effects `effects.bend` names, wanted so they are compiled, and each
    /// bound once to say on the overlay what is wrong with it.
    /// `check::tests::what_effects_bend_names_is_checked`.
    pub(super) fn apply_bends(&mut self) {
        use crate::effect::host::Problem;
        let bends = self.effect_settings.bend.clone();
        self.effects.want("bend", bends.effects());
        self.effects.clear_problems_of("bend");
        let file = self.wm_file();
        for wrong in unbendable(&self.effects, self.effect_settings.limits.params, &bends) {
            self.effects
                .push_problem(Problem::error("bend", &file, None, wrong));
        }
        self.redraw |= !bends.is_empty();
    }

    /// The bent part under `at`, if what a press there is on is one: what
    /// lies over it, or in front of it, keeps the wheel and the drag from it.
    /// `tests::real_client::reflow_on_close::bends::what_lies_over_a_bent_part_keeps_the_wheel`.
    fn turned_at(&self, at: Point<f64, Logical>) -> Option<Turned> {
        // A scene or a frame that holds the pointer has the whole of it.
        if self.scene_press.is_some()
            || self.hosted_grab.is_some()
            || self.decorations.pressed.is_some()
        {
            return None;
        }
        let part = |key: Key| {
            self.parts
                .get(&key)
                .map(|part| Turned::Part(part.key.clone()))
        };
        let of = |surface: &WlSurface| {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            match self.pane_holding(&root) {
                Some((_, true)) if self.parts.get(&Key::Popup(root.id())).is_some() => {
                    part(Key::Popup(root.id()))
                }
                Some((pane, _)) => {
                    let pane = self.panes.get(pane)?;
                    pane.bending().map(|_| Turned::Pane(pane.id()))
                }
                None => part(Key::LayerShell(root.id())),
            }
        };
        match self.topmost_above(at, Some(crate::qml::hosted::Asking::Press)) {
            Some(Above::Client(surface, _)) => return of(&surface),
            Some(Above::Script(output, id, _)) => return part(Key::Surface(id, output.name())),
            Some(Above::Lifted) | None => {}
        }
        if let Some((surface, _)) = self.surface_under(at) {
            return of(&surface);
        }
        if let Some((window, _)) = self.window_under(at) {
            let pane = self.panes.of(&window)?;
            return pane.bending().map(|_| Turned::Pane(pane.id()));
        }
        if self.windows_have(at) {
            return None;
        }
        // No window there: a panel drawn where it takes no press.
        self.parts
            .iter()
            .filter(|part| matches!(part.key, Key::Surface(..) | Key::LayerShell(_)))
            .find(|part| {
                part.bent
                    .as_ref()
                    .is_some_and(|bent| bent.touched(at).is_some())
            })
            .map(|part| Turned::Part(part.key.clone()))
    }

    pub(crate) fn turned_mut(&mut self, turned: &Turned) -> Option<&mut Bending> {
        match turned {
            Turned::Pane(pane) => self.panes.get_mut(*pane)?.bending_mut(),
            Turned::Part(key) => self.parts.get_mut(key).map(|part| &mut part.bending),
        }
    }

    /// Whether anything stands bent, or is about to: what the wheel, a press
    /// and a key ask before anything else.
    pub(crate) fn any_bend(&self) -> bool {
        !self.effect_settings.bend.is_empty()
    }

    /// Turn what is under the pointer by `notches` of the wheel. Whether
    /// anything took them.
    /// `tests::real_client::reflow_on_close::bends::the_wheel_turns_what_stands_under_it_and_nobody_else_hears_it`.
    pub(crate) fn bend_wheel(&mut self, at: Point<f64, Logical>, held: Held, notches: f64) -> bool {
        let Some(turned) = self.turned_at(at) else {
            return false;
        };
        let took = self
            .turned_mut(&turned)
            .is_some_and(|bending| bending.turn(By::Wheel, held, notches));
        self.redraw |= took;
        took
    }

    /// What a press with `held` held at `at` begins to turn.
    pub(crate) fn bend_dragged(&self, at: Point<f64, Logical>, held: Held) -> Option<Turned> {
        let turned = self.turned_at(at)?;
        let bending = match &turned {
            Turned::Pane(pane) => self.panes.get(*pane)?.bending()?,
            Turned::Part(key) => &self.parts.get(key)?.bending,
        };
        bending.dragged_with(held).then_some(turned)
    }

    /// A key pressed with nothing held: what the keyboard is on, a menu that
    /// has it or a window, when that stands bent and has the key. A tooltip
    /// or a list of completions has no keyboard, and takes none.
    /// `tests::real_client::reflow_on_close::bends::a_menus_keys_turn_it`.
    pub(crate) fn bend_key(&mut self, key: smithay::input::keyboard::Keysym) -> bool {
        let focus = self
            .seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus());
        let turned = focus.and_then(|surface| {
            Some(match self.pane_holding(&surface)? {
                (_, true) => Turned::Part(Key::Popup(surface.id())),
                (pane, false) => Turned::Pane(pane),
            })
        });
        let took = turned
            .and_then(|turned| self.turned_mut(&turned))
            .is_some_and(|bending| bending.key(key));
        self.redraw |= took;
        took
    }

    /// The point of a menu of `pane`'s that stands bent, as it is flat on the
    /// desktop, drawn at `at`: the nearest, and of one pressed in front
    /// (`press = "front"`) the middle of what is in front. Whether any of its
    /// menus stands bent goes with it, since then none is where it is flat.
    /// `tests::real_client::reflow_on_close::bends::a_menu_stands_bent_and_a_press_lands_on_the_item_drawn_there`.
    pub(crate) fn bent_menu_at(
        &self,
        window: &Window,
        at: Point<f64, Logical>,
    ) -> Option<Option<Point<f64, Logical>>> {
        if self.parts.is_empty() {
            return None;
        }
        let toplevel = window.toplevel()?;
        let mut any = false;
        let mut found = None;
        for (popup, _) in smithay::desktop::PopupManager::popups_for_surface(toplevel.wl_surface())
        {
            let Some(part) = self.parts.get(&Key::Popup(popup.wl_surface().id())) else {
                continue;
            };
            if let Some(bent) = part.bent.as_ref() {
                any = true;
                found = found.or_else(|| bent.pressed(at, part.bending.bend().front));
            }
        }
        any.then_some(found)
    }

    /// The point of a layer surface, as it is flat, drawn at `local`, both in
    /// its output's coordinates: `local` itself unless it stands bent, and
    /// none where its mesh is not.
    pub(super) fn on_layer(
        &self,
        output: &Output,
        surface: &smithay::desktop::LayerSurface,
        local: Point<f64, Logical>,
    ) -> Option<Point<f64, Logical>> {
        if self.parts.is_empty() {
            return Some(local);
        }
        let bent = self
            .parts
            .get(&Key::LayerShell(surface.wl_surface().id()))
            .and_then(|part| part.bent.as_ref());
        let Some(bent) = bent else {
            return Some(local);
        };
        let corner = self.space.output_geometry(output)?.loc.to_f64();
        Some(bent.touch(local + corner)?.at - corner)
    }

    /// The instant the last pass drew, or now before the first.
    pub(crate) fn pass_time(&self) -> Duration {
        self.presented.at().unwrap_or_else(|| self.clock.now())
    }
}

/// `at` as shares of `rect`, or `None` off it.
fn share(at: Point<f64, Logical>, rect: Rectangle<f64, Logical>) -> Option<(f64, f64)> {
    (rect.contains(at) && rect.size.w > 0.0 && rect.size.h > 0.0).then(|| {
        (
            (at.x - rect.loc.x) / rect.size.w,
            (at.y - rect.loc.y) / rect.size.h,
        )
    })
}

/// What is wrong with each effect `bends` names, as the overlay and `--check`
/// say it: its params do not bind, it has no mesh to bend anything by, or
/// what is to be moved is no number of it. One nobody has is its own problem
/// already. `check::tests::what_effects_bend_names_is_checked`.
pub(crate) fn unbendable(
    effects: &crate::effect::host::Host,
    limit: usize,
    bends: &crate::effect::bend::Bends,
) -> Vec<String> {
    let mut wrong = Vec::new();
    for bend in bends.bends() {
        let name = bend.play.effect.as_str();
        let Some((_, bound)) =
            super::commands::bind_to_play(effects, limit, name, &bend.play.params)
        else {
            continue;
        };
        if let Err(message) = bound {
            wrong.push(format!("effects.bend, `{name}`: {message}"));
            continue;
        }
        let Some(loaded) = effects.latest(name) else {
            continue;
        };
        if loaded.spec().mesh.is_none() {
            wrong.push(format!(
                "effects.bend, `{name}`: it has no `mesh` to bend a part by"
            ));
        }
        let names = crate::bend::names(loaded.defaults());
        for drive in &bend.drives {
            if !names.contains(&drive.param) {
                wrong.push(format!(
                    "effects.bend, `{name}`: `drive` moves `{}`, which is no number of it",
                    drive.param
                ));
            }
        }
        if let Backing::Effect(back, params) = &bend.back
            && let Some((_, bound)) = super::commands::bind_to_play(effects, limit, back, params)
        {
            match bound {
                Err(message) => wrong.push(format!("effects.bend, back `{back}`: {message}")),
                Ok(_)
                    if effects.latest(back).is_some_and(|loaded| {
                        loaded.spec().frag.is_none() && loaded.spec().pixels.is_none()
                    }) =>
                {
                    wrong.push(format!(
                        "effects.bend, back `{back}`: it has no `frag` to draw a back with"
                    ));
                }
                Ok(_) => {}
            }
        }
    }
    wrong
}
