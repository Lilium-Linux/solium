//! What the compositor draws for an item of a hosted scene (#199): each
//! scene's regions where they are this frame (`qml::region`), the chain each
//! item's `Solium.material` is bound to, and what an item is told of it.
//! Which effect it is, and every param of it, is the scene's and the
//! configuration's.

use std::collections::BTreeMap;

use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle};

use super::Solium;
use crate::effect::host::Problem;
use crate::effect::plan::{Chains, Owner, Slots};
use crate::effect::rules::{Fill, Origin, Rule, RuleKey, Slot, material_rule};
use crate::qml::region::Region;
use crate::script::{Doc, DocTable};
use crate::scripted::SurfaceId;
use crate::thumbnail::Subject;
use solium_effects::fragment::Corners;

/// One item, and what its material is bound to.
#[derive(Debug)]
pub(crate) struct Held {
    pub(crate) region: Region,
    /// The material's rule, and the key its chain is bound under.
    rule: Option<(RuleKey, Rule)>,
    problem: Option<Problem>,
    /// Whether its item was last told that something is drawn behind it.
    told: bool,
    /// Where its item was last told that what it pictures is, in its scene
    /// (`state/thumbnails.rs`).
    pub(crate) pictured: Option<Rectangle<i32, Logical>>,
}

impl Held {
    /// The key of its material's chain; `None` for an item with none, or one
    /// whose material did not bind.
    pub(crate) fn material(&self) -> Option<RuleKey> {
        self.rule.as_ref().map(|(key, _)| *key)
    }
}

/// Every region of every hosted scene that is up, by the surface and the
/// monitor its instance is on.
#[derive(Debug, Default)]
pub(crate) struct Regions {
    held: BTreeMap<(SurfaceId, String), Vec<Held>>,
    /// A material's key is its item's number and this, which goes up when an
    /// item is given another effect, so what the one before it drew is never
    /// taken for the new one's.
    generation: u32,
    /// The windows an item is drawn instead of, as of this pass
    /// (`state/thumbnails.rs`).
    pub(super) instead: Vec<u64>,
}

impl Regions {
    /// `state::tests::real_client::regions::with_no_region_nothing_is_asked_of_a_frame`.
    pub(crate) fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// A surface's instance's regions, in the order its scene paints
    /// their items.
    pub(crate) fn of(&self, id: SurfaceId, monitor: &str) -> &[Held] {
        if self.held.is_empty() {
            return &[];
        }
        self.held
            .get(&(id, monitor.to_owned()))
            .map_or(&[], Vec::as_slice)
    }

    /// Every region there is, with its surface and its monitor.
    pub(crate) fn all(&self) -> impl Iterator<Item = (&(SurfaceId, String), &Held)> {
        self.held
            .iter()
            .flat_map(|(at, each)| each.iter().map(move |held| (at, held)))
    }

    /// What an item was told that it pictures.
    pub(crate) fn set_pictured(
        &mut self,
        id: SurfaceId,
        monitor: &str,
        item: u32,
        of: Option<Rectangle<i32, Logical>>,
    ) {
        if let Some(each) = self.held.get_mut(&(id, monitor.to_owned())) {
            for held in each.iter_mut().filter(|held| held.region.id == item) {
                held.pictured = of;
            }
        }
    }

    /// The topmost of the windows' pictures a scene paints under an item of
    /// its: what a live backdrop of the item has over what is beneath the
    /// scene. None for one that pictures nothing now, and for one that is
    /// drawn by its scene.
    /// `state::tests::real_client::thumbnails::a_material_over_a_picture_is_drawn_over_it`.
    pub(crate) fn picture_under(&self, id: SurfaceId, monitor: &str, item: u32) -> Option<u32> {
        self.of(id, monitor)
            .iter()
            .take_while(|held| held.region.id != item)
            .filter(|held| {
                let window = matches!(held.region.picture, Some(Subject::Window(_)));
                window && !held.region.texture && held.pictured.is_some()
            })
            .last()
            .map(|held| held.region.id)
    }

    pub(crate) fn get(&self, id: SurfaceId, monitor: &str, item: u32) -> Option<&Region> {
        self.of(id, monitor)
            .iter()
            .map(|held| &held.region)
            .find(|region| region.id == item)
    }
}

/// Where a region is drawn this pass, in global logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placed {
    /// The upright box round it: itself, for one that is not turned.
    pub(crate) bounds: Rectangle<f64, Logical>,
    /// Its corners, for one that is turned, sheared or mirrored: top-left,
    /// top-right, bottom-right and bottom-left.
    pub(crate) turned: Option<[Point<f64, Logical>; 4]>,
    /// Its corner radii as it is drawn.
    pub(crate) radii: Corners,
    /// How far they ease into its sides (`Solium.smoothing`).
    pub(crate) smoothing: f32,
    /// What its ancestors clip it to, its surface's own edge not among them.
    pub(crate) clip: Option<Rectangle<f64, Logical>>,
    /// Its opacity, its surface's included.
    pub(crate) alpha: f32,
}

/// A material as it was written, as the document a rule is read from.
fn doc(json: &crate::json::Json) -> Doc {
    use crate::json::Json;
    match json {
        Json::Null => Doc::Nil,
        Json::Bool(yes) => Doc::Bool(*yes),
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a whole number that an f64 holds exactly"
        )]
        Json::Number(number) if number.fract() == 0.0 && number.abs() < 9e15 => {
            Doc::Int(*number as i64)
        }
        Json::Number(number) => Doc::Num(*number),
        Json::Text(text) => Doc::Text(text.clone()),
        Json::List(list) => Doc::Table(DocTable {
            list: list.iter().map(doc).collect(),
            ..DocTable::default()
        }),
        Json::Object(fields) => Doc::Table(DocTable {
            fields: fields
                .iter()
                .map(|(key, value)| (key.clone(), doc(value)))
                .collect(),
            ..DocTable::default()
        }),
    }
}

impl Solium {
    /// Read what the hosted scenes' regions are this frame, once the tick has
    /// moved them and before anything is resolved: only of a scene that
    /// changed. Nothing at all while no scene has one.
    /// `tests::real_client::regions::a_material_is_drawn_behind_its_item`.
    pub(crate) fn read_regions(&mut self) {
        let mut read = Vec::new();
        let mut live = Vec::new();
        let any = !self.regions.held.is_empty();
        for surface in self.surfaces.iter_mut() {
            let id = surface.id();
            surface.read_regions(&mut |monitor, regions| {
                if any {
                    live.push((id, monitor.to_owned()));
                }
                if let Some(regions) = regions {
                    read.push(((id, monitor.to_owned()), regions));
                }
            });
        }
        if any {
            let gone: Vec<_> = self
                .regions
                .held
                .keys()
                .filter(|at| !live.contains(at))
                .cloned()
                .collect();
            read.extend(gone.into_iter().map(|at| (at, Vec::new())));
        }
        for ((id, monitor), regions) in read {
            self.take_regions(id, monitor, regions);
        }
    }

    /// One instance's regions, as its scene has them now: each new or changed
    /// material bound, and the chains of those that went dropped. A param
    /// that moved binds again without a file read or a program compiled
    /// ([`Chains::bind_again`]).
    /// `tests::real_client::regions::a_material_whose_param_moves_keeps_its_slot`.
    pub(crate) fn take_regions(&mut self, id: SurfaceId, monitor: String, regions: Vec<Region>) {
        let at = (id, monitor);
        let mut was = self.regions.held.remove(&at).unwrap_or_default();
        let mut held = Vec::with_capacity(regions.len());
        let mut effects_changed = false;
        for region in regions {
            let before = was
                .iter()
                .position(|each| each.region.id == region.id)
                .map(|index| was.swap_remove(index));
            let mut next = Held {
                region,
                rule: None,
                problem: None,
                told: before.as_ref().is_some_and(|before| before.told),
                pictured: before.as_ref().and_then(|before| before.pictured),
            };
            match before {
                Some(before) if before.region.revision == next.region.revision => {
                    next.rule = before.rule;
                    next.problem = before.problem;
                }
                before => {
                    let before = before.and_then(|before| before.rule);
                    effects_changed |= self.bind_material(&at.0, &mut next, before);
                }
            }
            held.push(next);
        }
        for (key, _) in was.into_iter().filter_map(|gone| gone.rule) {
            self.chains.remove(key);
            effects_changed = true;
        }
        if !held.is_empty() {
            self.regions.held.insert(at, held);
        }
        if effects_changed {
            self.hold_materials();
        }
    }

    /// Bind an item's material, whose chain was `before`. Whether which
    /// effects are wanted changed, and not only their params.
    fn bind_material(
        &mut self,
        id: &SurfaceId,
        held: &mut Held,
        before: Option<(RuleKey, Rule)>,
    ) -> bool {
        let rule = held.region.material.as_deref().map(|json| {
            let json = crate::json::Json::parse(json);
            let material = json
                .as_ref()
                .and_then(|json| json.get("material"))
                .map_or(Doc::Nil, doc);
            material_rule(&held.region.name, &material)
        });
        let named = self
            .surfaces
            .get(*id)
            .map(|surface| format!("material:{}/{}", surface.name(), held.region.name));
        let named = named.unwrap_or_default();
        let refused = |message: String| {
            Problem::error(
                &named,
                std::path::Path::new("Solium.material"),
                None,
                message,
            )
        };
        let drop_before = |state: &mut Self| {
            if let Some((key, _)) = &before {
                state.chains.remove(*key);
            }
        };
        let rule = match rule {
            Some(Ok(rule)) if rule.fill != Fill::Off => rule,
            Some(Err(message)) => {
                held.problem = Some(refused(message));
                drop_before(self);
                return true;
            }
            _ => {
                drop_before(self);
                return true;
            }
        };
        if let Some((key, was)) = &before
            && was.same_but_params(&rule)
            && let Some(chain) = self
                .chains
                .get(*key)
                .and_then(|was| Chains::bind_again(&self.effects, &rule, was))
        {
            self.chains.insert(*key, chain);
            held.rule = Some((*key, rule));
            // Nothing in the scene need have changed: the frame is for this.
            self.redraw = true;
            return false;
        }
        let Fill::Chain(links) = &rule.fill else {
            return true;
        };
        // Loaded now, and kept with the rest by `hold_materials`.
        self.effects
            .add_wanted("materials", links.iter().map(|link| link.effect.clone()));
        let key = match &before {
            Some((key, was)) if was.same_but_params(&rule) => *key,
            _ => {
                drop_before(self);
                self.regions.generation = self.regions.generation.wrapping_add(1);
                RuleKey {
                    origin: Origin::Material,
                    index: held.region.id,
                    generation: self.regions.generation,
                }
            }
        };
        match Chains::bind(&mut self.effects, &rule) {
            // What is behind an item has nothing to do with the item's own
            // pixels, and a picture of them would hold the last frame's.
            Ok(chain) if chain.reads_own() => {
                self.chains.remove(key);
                held.problem = Some(refused(
                    "a material is drawn behind its item, and cannot read `self`".to_owned(),
                ));
            }
            Ok(chain) => {
                self.chains.insert(key, chain);
                held.rule = Some((key, rule));
            }
            Err(problem) => {
                self.chains.remove(key);
                held.problem = Some(Problem {
                    effect: named,
                    ..problem
                });
            }
        }
        true
    }

    /// Every material bound again: after an effect's files changed, or what
    /// the GPU can draw into was found.
    /// `tests::real_client::regions::a_material_is_bound_again_with_the_rules`.
    pub(crate) fn rebind_materials(&mut self) {
        if self.regions.is_empty() {
            return;
        }
        let mut all = std::mem::take(&mut self.regions.held);
        for ((id, _), each) in &mut all {
            for held in each.iter_mut() {
                let before = held.rule.take();
                // Bound whole, as if it had never been: its key is kept, so
                // its picture stands until the new one is drawn.
                if let Some((key, _)) = &before {
                    self.chains.remove(*key);
                }
                held.problem = None;
                self.bind_material(id, held, before);
            }
        }
        self.regions.held = all;
        self.hold_materials();
    }

    /// Want the effects of every material there is, hold their programs, and
    /// list what is wrong with any of them on the overlay.
    /// `tests::real_client::regions::a_material_that_does_not_bind_is_a_problem_and_off`.
    fn hold_materials(&mut self) {
        let all = || self.regions.held.values().flatten();
        let names: Vec<String> = all()
            .filter_map(|held| held.rule.as_ref())
            .filter_map(|(_, rule)| match &rule.fill {
                Fill::Chain(links) => Some(links.iter().map(|link| link.effect.clone())),
                Fill::Off => None,
            })
            .flatten()
            .collect();
        let mut problems: Vec<Problem> = Vec::new();
        for problem in all().filter_map(|held| held.problem.as_ref()) {
            if !problems.contains(problem) {
                problems.push(problem.clone());
            }
        }
        self.effects.want("materials", names);
        self.effects.hold(self.chains.programs());
        let listed = self
            .effects
            .problems()
            .iter()
            .filter(|each| each.effect.starts_with("material:"));
        if !listed.eq(problems.iter()) {
            self.effects.clear_problems_prefixed("material:");
            for problem in problems {
                self.effects.push_problem(problem);
            }
        }
        self.redraw = true;
    }

    /// Where an item of a surface's instance on `output` is drawn this pass;
    /// `None` for one with nothing to see there: no area, no opacity, or
    /// clipped away.
    /// `tests::real_client::regions::a_region_is_placed_where_its_surface_is_carried`.
    pub(crate) fn region_at(&self, id: SurfaceId, output: &Output, item: u32) -> Option<Placed> {
        let region = self.regions.get(id, &output.name(), item)?;
        let (area, alpha) = crate::render::surface_drawn_at(self, id, output)?;
        let shift = self.on_a_pixel(output, area.loc)?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "an opacity, given to GL as a float"
        )]
        let alpha = alpha * region.opacity as f32;
        let moved = |rect: Rectangle<f64, Logical>| Rectangle::new(rect.loc + shift, rect.size);
        let bounds = moved(region.bounds());
        let clip = region.clip.map(moved);
        if alpha <= 0.0
            || bounds.size.w <= 0.0
            || bounds.size.h <= 0.0
            || clip.is_some_and(|clip| !clip.overlaps(bounds))
            || !bounds.overlaps(area.to_f64())
        {
            return None;
        }
        let zoom = region.zoom();
        let upright = region.upright().is_some();
        Some(Placed {
            bounds,
            turned: (!upright).then(|| region.corners.map(|corner| corner + shift)),
            #[expect(clippy::cast_possible_truncation, reason = "0 to 1, given to GL")]
            smoothing: region.smoothing as f32,
            radii: Corners {
                top_left: region.radii.top_left * zoom,
                top_right: region.radii.top_right * zoom,
                bottom_left: region.radii.bottom_left * zoom,
                bottom_right: region.radii.bottom_right * zoom,
            },
            clip,
            alpha,
        })
    }

    /// Where a scene whose corner is at `loc` is drawn: a scene is a picture
    /// laid on whole pixels of its monitor, which at a fractional scale are
    /// not always where its logical corner is, and what is drawn for its items
    /// goes where they are.
    /// `tests::real_client::regions::a_region_is_on_the_pixels_its_scene_is`.
    pub(crate) fn on_a_pixel(
        &self,
        output: &Output,
        loc: Point<i32, Logical>,
    ) -> Option<Point<f64, Logical>> {
        let screen = self.space.output_geometry(output)?.loc;
        let scale = output.current_scale().fractional_scale();
        let at: Point<i32, smithay::utils::Physical> =
            (loc - screen).to_f64().to_physical(scale).to_i32_round();
        Some(screen.to_f64() + at.to_f64().to_logical(scale))
    }

    /// Tell each item whether something is drawn behind it this frame, as it
    /// changes, before its scene is drawn: so an item turns from its plain
    /// drawing to its tint over the material in the frame the material is
    /// first there, and back in the frame it is not.
    /// `tests::real_client::regions::an_item_hears_that_its_material_is_drawn_and_that_it_is_not`.
    pub(crate) fn tell_regions(&mut self, slots: &Slots) {
        self.tell_regions_by(slots, &|state, program| {
            state.effects.program(program).is_some()
        });
    }

    /// [`Self::tell_regions`], a program compiled as `compiled` says.
    pub(super) fn tell_regions_by(&mut self, slots: &Slots, compiled: &dyn Fn(&Self, u64) -> bool) {
        if self.regions.is_empty() {
            return;
        }
        let mut all = std::mem::take(&mut self.regions.held);
        for ((id, monitor), each) in &mut all {
            for held in each.iter_mut() {
                let owner = Owner::Region(*id, monitor.clone(), held.region.id);
                let drawn = self.region_drawn(slots, &owner, compiled);
                if drawn == held.told {
                    continue;
                }
                held.told = drawn;
                if let Some(surface) = self.surfaces.get_mut(*id) {
                    surface.set_region_drawn(monitor, held.region.id, drawn);
                }
            }
        }
        self.regions.held = all;
    }

    /// Whether what is behind an item will be there this frame: wanted, its
    /// programs compiled, nothing of it refused by the driver, and placed.
    fn region_drawn(
        &self,
        slots: &Slots,
        owner: &Owner,
        compiled: &dyn Fn(&Self, u64) -> bool,
    ) -> bool {
        let Some(chain) = slots
            .key(owner, Slot::Behind)
            .and_then(|key| self.chains.get(key))
        else {
            return false;
        };
        let Owner::Region(_, monitor, _) = owner else {
            return false;
        };
        let compiled = chain.steps().all(|step| compiled(self, step.key));
        let failed = self.store.get(owner, Slot::Behind).is_some_and(|slot| {
            slot.held.failed() || slot.t2.get(monitor).is_some_and(|t2| t2.held.failed())
        });
        let placed = if chain.tier.reads_a_cut() {
            !slots.places(owner, Slot::Behind).is_empty()
        } else {
            slots.boxed(owner, Slot::Behind).is_some()
        };
        compiled && !failed && placed
    }

    /// Whether a window fills `output`, as a region's `fullscreen` is matched.
    /// `tests::real_client::regions::a_rule_turns_a_material_off_over_a_fullscreen_window`.
    pub(crate) fn filled(&self, output: &Output) -> bool {
        let Some(screen) = self.space.output_geometry(output) else {
            return false;
        };
        self.panes.iter().any(|pane| {
            pane.client()
                .is_some_and(|window| super::window_state::states(window).fullscreen)
                && crate::render::shown(self, pane.id())
                && self.pane_outer(pane).overlaps(screen)
        })
    }
}
