//! The effect host: where effect folders are, what was loaded from them, and
//! what went wrong, by file and line.
//!
//! An effect is `effects/<name>/effect.toml` and the files beside it (\[16\]
//! §2).
//! The user's folder shadows the shipped one name by name, as a pane style's
//! does (`style::resolve`): `tests::a_user_folder_shadows_the_shipped_one`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use solium_effects::describe::Described;
use solium_effects::glsl::{self, Sources};
use solium_effects::spec::{EffectSpec, Extent, GridSpec, Rung, Severity, Value};
use solium_effects::stage::{Binding, Plan, Stage, Step};

use super::geometry::{self, Refusal};

/// Where effect folders are looked for: the user's, then the shipped.
#[derive(Clone, Debug)]
pub(crate) struct Library {
    user: Option<PathBuf>,
    shipped: PathBuf,
}

impl Library {
    /// This machine's: `~/.config/solium/effects/`, then the build's or the
    /// install's (`assets::effects`).
    pub(crate) fn new() -> Self {
        Self::with(
            solium_paths::user_config_dir().map(|dir| dir.join("effects")),
            crate::assets::effects(),
        )
    }

    pub(crate) fn with(user: Option<PathBuf>, shipped: PathBuf) -> Self {
        Self { user, shipped }
    }

    /// The folder the effect called `name` is in, or `None`.
    ///
    /// A bare name only (`tests::an_effect_name_is_a_bare_name`), and a folder
    /// with no `effect.toml` is skipped so the shipped one still draws
    /// (`tests::a_folder_without_effect_toml_falls_through`), an old
    /// `effect.lua` included ([`Self::old_lua`]).
    pub(crate) fn resolve(&self, name: &str) -> Option<PathBuf> {
        if !is_name(name) {
            return None;
        }
        self.user
            .iter()
            .chain(std::iter::once(&self.shipped))
            .map(|place| place.join(name))
            .find(|folder| description_of(folder).is_some())
    }

    /// The user's folder `name`, when it holds an `effect.lua` and no
    /// `effect.toml`: an effect described in Lua before effects were data,
    /// which is skipped and named, so whoever wrote it knows to describe it
    /// again. `tests::an_old_effect_lua_is_skipped_and_named`.
    pub(crate) fn old_lua(&self, name: &str) -> Option<PathBuf> {
        let folder = self.user.as_ref()?.join(name);
        (is_name(name) && folder.join("effect.lua").is_file() && description_of(&folder).is_none())
            .then(|| folder.join("effect.lua"))
    }

    /// Where a folder's closure (`pixels`, `fallback`, `use`) is looked for when the
    /// user's folders lack it: the shipped folders, everywhere but in tests.
    /// `check::tests::a_user_folder_naming_a_shipped_effect_passes`.
    pub(crate) fn shipped(&self) -> &Path {
        &self.shipped
    }

    /// Every folder in the user's place, sorted: what `--check` reads.
    /// `tests::the_users_folders_are_listed_sorted`.
    pub(crate) fn user_folders(&self) -> Vec<PathBuf> {
        let Some(user) = &self.user else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(user) else {
            return Vec::new();
        };
        let mut folders: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        folders.sort();
        folders
    }
}

/// What an effect folder of the user's that is still an `effect.lua` is
/// told (`tests::an_old_effect_lua_is_skipped_and_named`).
const OLD_LUA: &str = "an effect is described in an effect.toml now, and this effect.lua is not read: \
    say there what it takes and runs (its params, inputs and stages), and its mesh, if it has one, \
    in a .vert";

/// The file that says what the effect in `dir` is, its `effect.toml`, if
/// the folder has one.
pub(crate) fn description_of(dir: &Path) -> Option<PathBuf> {
    Some(dir.join("effect.toml")).filter(|file| file.is_file())
}

/// Whether `name` can name an effect: lower-case letters, digits, `-` and `_`.
/// `tests::an_effect_name_is_a_bare_name`.
pub(crate) fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

/// Something wrong with an effect, where it is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Problem {
    /// The effect's name, `"config"` for the configuration itself, or
    /// `"rules"` for a rule `effects` gave
    /// (`state::tests::a_broken_rule_keeps_the_rules_that_ran`).
    pub(crate) effect: String,
    pub(crate) file: PathBuf,
    pub(crate) line: Option<u32>,
    pub(crate) column: Option<u32>,
    pub(crate) message: String,
    pub(crate) severity: Severity,
}

impl Problem {
    pub(crate) fn error(effect: &str, file: &Path, line: Option<u32>, message: String) -> Self {
        Self {
            effect: effect.to_owned(),
            file: file.to_owned(),
            line,
            column: None,
            message,
            severity: Severity::Error,
        }
    }

    pub(crate) fn warning(effect: &str, file: &Path, message: String) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(effect, file, None, message)
        }
    }
}

/// One effect, loaded: its folder, what its `effect.toml` said, and what it
/// works out from its params.
/// `P` is the program type a [`Compiler`] makes: GL's in the compositor, a
/// number in the tests (`tests::a_program_is_compiled_once_per_content`).
#[derive(Debug)]
pub(crate) struct Loaded<P = super::gl::Program> {
    name: String,
    dir: PathBuf,
    /// Its `effect.toml`, which problems with it name.
    file: PathBuf,
    spec: EffectSpec,
    described: Described,
    /// The params at their defaults, and the stages `stages` gave for them at
    /// load: a bind at the defaults reads these rather than calling
    /// `stages(p)` again (`tests::a_fallback_naming_another_effect_binds_it_at_load`).
    defaults: Vec<(String, Value)>,
    stages: Vec<Stage>,
    hash: u64,
    /// The effects its `use` stages name at the defaults, loaded with it
    /// (`tests::a_used_effect_is_loaded_with_its_user_and_a_broken_stage_is_refused`).
    used: Vec<String>,
    /// The programs this version needs, by content hash: it swaps in only
    /// once every one compiled
    /// (`tests::a_reload_with_a_broken_effect_keeps_the_one_that_ran`).
    pub(crate) needs: Vec<u64>,
    /// A geometry's pixels, asked for with its plans and among its `needs`
    /// (Task 29): `None` for an effect with no `mesh`, or a `mesh` with no
    /// `frag` and no `pixels`, which the plain warp draws.
    /// `tests::a_geometrys_pixels_compile_in_the_warp_and_follow_their_frag`.
    pub(crate) pixels: Option<WarpPixels>,
    /// A geometry's mesh program, its `.vert`, asked for with its plans and
    /// among its `needs`; `None` for an effect with no `mesh`.
    /// `tests::a_geometry_runs_once_its_mesh_compiled_and_rests`.
    pub(crate) mesh: Option<WarpPixels>,
    _program: std::marker::PhantomData<P>,
}

/// What a geometry's warp draws its capture through, or its mesh program
/// runs: the program its frag
/// (its own `frag`, or that of the effect its `pixels` names) compiles into
/// in the warp, by key, and the names of that effect's params' slots in the
/// order [`pack_pixels`] packs them (`p_<name>`, a `vec4` four slots of one
/// name), which `effect::gl::Program::draw_warp` sets them by.
/// `tests::a_geometrys_pixels_compile_in_the_warp_and_follow_their_frag`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WarpPixels {
    pub(crate) key: u64,
    pub(crate) names: Rc<[String]>,
}

/// A pixels effect's params bound with `params` and packed for its warp, at
/// most `limit` of them (`effects.limits.params`): refused, as a problem at
/// its file saying why, for a param it does not have, a word, or more
/// numbers than the limit, never cut (amended 2026-10-08, configurable).
/// What a `present` geometry whose `pixels` names another effect packs
/// for that effect's frag.
/// `tests::a_pixels_effect_with_more_params_than_the_limit_is_refused_at_bind`.
pub(crate) fn pack_pixels<P>(
    loaded: &Loaded<P>,
    params: &[(String, Value)],
    limit: usize,
) -> Result<geometry::Params, Problem> {
    let file = loaded.file();
    let refused = |message: String| Problem::error(loaded.name(), file, None, message);
    let (bound, _) = solium_effects::spec::bind(&loaded.spec().params, params).map_err(refused)?;
    geometry::packed(&bound, limit).map_err(refused)
}

/// An effect bound with a rule's overrides.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Bound {
    pub(crate) params: Vec<(String, Value)>,
    pub(crate) reach: f64,
    pub(crate) bleed: f64,
    /// Its result hides what is under it inside its part's shape.
    pub(crate) opaque: bool,
    /// It moves on its own, and is run again for every frame it is seen in.
    pub(crate) animate: bool,
    /// Its input at this opacity is its whole result.
    pub(crate) opacity: Option<f64>,
    pub(crate) warnings: Vec<Problem>,
    /// The configured plan, then one plan per fallback rung, each that
    /// needs a format this GPU lacks dropped ([`Host::bind`]; empty from
    /// [`Loaded::bind`]).
    /// `tests::a_stage_asking_for_rgba16f_where_it_is_missing_takes_the_fallback`.
    pub(crate) plans: Vec<Plan>,
}

impl<P> Loaded<P> {
    /// Load the effect in `dir` from its `effect.toml`, and read its stages
    /// at the defaults: a stage that cannot be read refuses the version, and
    /// the effects its `use`s name are loaded with it.
    /// `tests::the_fixture_effects_load_and_bind_at_their_defaults`,
    /// `tests::a_used_effect_is_loaded_with_its_user_and_a_broken_stage_is_refused`.
    pub(crate) fn load(name: &str, dir: &Path) -> Result<Self, Problem> {
        let file = dir.join("effect.toml");
        let refused = |message: String| Problem::error(name, &file, None, message);
        let (spec, described) = super::described::read(name, &file)?;
        let (defaults, _) = solium_effects::spec::bind(&spec.params, &[]).map_err(refused)?;
        let stages = described.stages(&defaults).map_err(refused)?;
        let mut used = Vec::new();
        named_by_use(&stages, &mut used);
        Ok(Self {
            name: name.to_owned(),
            dir: dir.to_owned(),
            file,
            spec,
            described,
            defaults,
            stages,
            hash: folder_hash(dir),
            used,
            needs: Vec::new(),
            pixels: None,
            mesh: None,
            _program: std::marker::PhantomData,
        })
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    pub(crate) fn spec(&self) -> &EffectSpec {
        &self.spec
    }

    /// Its `effect.toml`.
    pub(crate) fn file(&self) -> &Path {
        &self.file
    }

    /// The params at their defaults, as a bind with no overrides gives them.
    pub(crate) fn defaults(&self) -> &[(String, Value)] {
        &self.defaults
    }

    pub(crate) fn hash(&self) -> u64 {
        self.hash
    }

    /// The effects its plans splice in: those its `use` stages name at the
    /// defaults, and a `fallback` naming another effect
    /// (`tests::an_effect_changed_under_its_user_gives_its_old_program_back`).
    fn splices(&self) -> impl Iterator<Item = &String> {
        self.used
            .iter()
            .chain(self.spec.fallback.iter().filter_map(|rung| match rung {
                Rung::Effect(name) => Some(name),
                Rung::Params(_) => None,
            }))
    }

    /// The stages for `params` as bound: those read at load when they are
    /// the defaults, else what `stages(p)` gives now. At load and at bind,
    /// never per frame. `tests::a_fallback_naming_another_effect_binds_it_at_load`.
    pub(crate) fn stages(&self, params: &[(String, Value)]) -> Result<Vec<Stage>, Problem> {
        if params == self.defaults.as_slice() {
            return Ok(self.stages.clone());
        }
        self.described
            .stages(params)
            .map_err(|message| Problem::error(&self.name, &self.file, None, message))
    }

    /// Bind with `overrides`: refused for an unknown param or a wrong kind,
    /// clamped with a warning out of range, then `reach` and `bleed` for them.
    /// `tests::the_fixture_effects_load_and_bind_at_their_defaults`,
    /// `tests::binding_names_the_effect_and_warns_of_a_clamp`.
    pub(crate) fn bind(&self, overrides: &[(String, Value)]) -> Result<Bound, Problem> {
        let file = &self.file;
        let refused = |message: String| Problem::error(&self.name, file, None, message);
        let (params, warnings) =
            solium_effects::spec::bind(&self.spec.params, overrides).map_err(refused)?;
        let fixed = |extent: Extent| match extent {
            Extent::Fixed(pixels) => pixels,
            Extent::Function => 0.0,
        };
        let reach = self
            .described
            .extent(false, fixed(self.spec.reach), &params)
            .map_err(refused)?;
        let bleed = self
            .described
            .extent(true, fixed(self.spec.bleed), &params)
            .map_err(refused)?;
        let warnings = warnings
            .into_iter()
            .map(|message| Problem::warning(&self.name, file, message))
            .collect();
        let opaque = self.described.hides(self.spec.opaque, &params);
        let animate = self.described.moves(self.spec.animate, &params);
        let opacity = self.described.fades(&params);
        Ok(Bound {
            params,
            reach,
            bleed,
            opaque,
            animate,
            opacity,
            warnings,
            plans: Vec::new(),
        })
    }
}

/// The effects `use` stages name, anywhere in `stages`, each once
/// (`tests::the_fixture_effects_load_and_bind_at_their_defaults`).
fn named_by_use(stages: &[Stage], into: &mut Vec<String>) {
    for stage in stages {
        match stage {
            Stage::Use { effect, .. } => {
                if !into.contains(effect) {
                    into.push(effect.clone());
                }
            }
            Stage::Repeat { body, .. } | Stage::State { body, .. } => named_by_use(body, into),
            Stage::Pass { .. } | Stage::Save(_) | Stage::Get(_) => {}
        }
    }
}

/// A folder's identity: every file in it, sorted by name, its name and its
/// bytes two parts of `glsl::content_hash`, the hash programs are keyed by.
/// `tests::a_folders_hash_is_its_files`.
pub(crate) fn folder_hash(dir: &Path) -> u64 {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_file())
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let parts: Vec<Vec<u8>> = files
        .iter()
        .flat_map(|file| {
            let name = file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned().into_bytes())
                .unwrap_or_default();
            [name, std::fs::read(file).unwrap_or_default()]
        })
        .collect();
    let slices: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    solium_effects::glsl::content_hash(&slices)
}

/// What compiles a program, and runs a mesh program: GL in the compositor, a
/// counter in the tests (`tests::Counting`).
pub(crate) trait Compiler {
    type Program: Clone;
    fn compile(&mut self, vertex: &str, sources: &Sources) -> Result<Self::Program, String>;
    /// A geometry's mesh program: `sources` are its vertex shader's three
    /// strings (`solium_effects::mesh::assemble`).
    fn compile_mesh(&mut self, sources: &Sources) -> Result<Self::Program, String>;
    /// Run a mesh program over a grid of `grid` cells, its params `params`
    /// (values, and the `p_` name of each): x and y for every point, row by
    /// row from the top-left (`gl::Program::run_mesh`).
    fn run_mesh(
        &mut self,
        program: &Self::Program,
        uniforms: &super::gl::MeshUniforms,
        params: (&[f32], &[String]),
        grid: (u32, u32),
    ) -> Result<Vec<f32>, String>;
    fn delete(&mut self, program: Self::Program);
    /// How many lines lower than GLSL ES 1.00's `#line` rule this driver
    /// numbers the user's file (`glsl::line_shift`): asked once, after the
    /// first compile that fails
    /// (`tests::a_driver_numbering_from_0_after_line_is_calibrated_once`).
    fn line_shift(&mut self) -> u32 {
        0
    }
}

/// An effect version: which folder, and which load of it. A reload that
/// changes it gives a new generation, and an old id resolves to nothing;
/// one that reads it as it was keeps the id.
/// `tests::a_new_version_is_a_new_generation`,
/// `tests::new_caps_keep_an_unchanged_folders_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct EffectId {
    index: u32,
    generation: u32,
}

impl EffectId {
    /// The id of no effect: a `present` geometry whose folder is
    /// missing carries it, and [`Host::by_id`] answers nothing for it, since
    /// a slot's index starts at 1, so the geometry follows its `failed`
    /// (`state::tests::real_client::a_present_deform_is_a_file`).
    pub(crate) const NONE: Self = Self {
        index: 0,
        generation: 0,
    };

    /// An id a test makes up, naming no slot of any host.
    #[cfg(test)]
    pub(crate) const fn for_test(index: u32) -> Self {
        Self {
            index,
            generation: u32::MAX,
        }
    }
}

/// A program asked for and not compiled yet, and whose log it would be.
#[derive(Debug)]
struct Asked {
    vertex: &'static str,
    sources: Sources,
    /// Whether it is a mesh program: `sources` are then its vertex shader's,
    /// and `vertex` the fragment shader it links with.
    mesh: bool,
    effect: String,
    frag: PathBuf,
}

/// One effect's versions: the one that runs and the one waiting to compile.
/// (Not `Slot`: `rules::Slot` is the only one, Ruling 2.)
#[derive(Debug)]
struct Versions<P> {
    index: u32,
    generation: u32,
    current: Option<Rc<Loaded<P>>>,
    /// The programs the running version holds, which `drop_unused` keeps:
    /// its `needs` when it swapped in, bound again when an effect its plans
    /// splice in changed under it
    /// (`tests::an_effect_changed_under_its_user_gives_its_old_program_back`).
    holds: Vec<u64>,
    pending: Option<Loaded<P>>,
    /// How many generations were given out to pending versions that were
    /// dropped before they ran ([`Host::upcoming`]): a later version takes
    /// a generation past them, so an id a present was given for one never
    /// comes to name another (`state::tests::real_client::a_present_whose_frag_will_not_compile_follows_its_failed`).
    burnt: u32,
}

/// Every effect the configuration wants, loaded GPU-free at config load and
/// compiled at the top of the next `prepare` (Ruling 7).
/// `tests::a_cold_effect_is_ready_after_the_first_compile`.
#[derive(Debug)]
pub(crate) struct Host<P = super::gl::Program> {
    library: Library,
    /// Who wants what: `"rules"`, `"on"`, `"style"`, `"present"`, `"check"`,
    /// and `"load"`, the configuration's `effects.load` (#300).
    wanted: BTreeMap<&'static str, BTreeSet<String>>,
    slots: BTreeMap<String, Versions<P>>,
    next_index: u32,
    asked: HashMap<u64, Asked>,
    programs: HashMap<u64, Result<P, Arc<str>>>,
    /// Programs bound plans hold beyond what each running version holds (a
    /// rule's params can pick other steps; Tasks 9 and 14 add them through
    /// [`Self::hold`]), so `drop_unused` keeps them.
    held: BTreeSet<u64>,
    /// A program may be referenced by nothing now (a version went, or what is
    /// held changed), so the next `compile_pending` sweeps, even with nothing
    /// else to do (`tests::an_effect_no_longer_wanted_gives_its_program_back`).
    sweep: bool,
    /// The compiler's [`Compiler::line_shift`], once a compile has failed.
    line_shift: Option<u32>,
    /// What this GPU renders into: `None` until the first `prepare` probes
    /// it, and then unknown rather than missing, so every rung is kept
    /// (Ruling 11, `tests::a_stage_asking_for_rgba16f_where_it_is_missing_takes_the_fallback`).
    formats: Option<crate::pool::Formats>,
    problems: Vec<Problem>,
    generation: u64,
    /// How far a T2 chain's memo prefix runs, `effects.memo.split` (Ruling
    /// F30; amended 2026-10-08, configurable): what `plan::Chains::bind`
    /// splits a chain by, set before any rule binds.
    /// `state::tests::real_client::the_memo_split_key_reaches_the_bound_chain`.
    memo_split: solium_effects::stage::Split,
    /// Loads that read a folder: what `a_reload_loads_each_effect_once` counts.
    #[cfg(test)]
    pub(crate) loads: u32,
}

impl<P: Clone> Host<P> {
    pub(crate) fn new(library: Library) -> Self {
        Self {
            library,
            wanted: BTreeMap::new(),
            slots: BTreeMap::new(),
            next_index: 0,
            asked: HashMap::new(),
            programs: HashMap::new(),
            held: BTreeSet::new(),
            sweep: false,
            line_shift: None,
            formats: None,
            problems: Vec::new(),
            generation: 0,
            memo_split: solium_effects::stage::Split::default(),
            #[cfg(test)]
            loads: 0,
        }
    }

    /// The split every chain bound from now on is made by,
    /// `effects.memo.split`; whether it changed, so the caller binds every
    /// chain again with it.
    /// `state::tests::real_client::the_memo_split_key_reaches_the_bound_chain`.
    pub(crate) fn set_memo_split(&mut self, split: solium_effects::stage::Split) -> bool {
        let changed = self.memo_split != split;
        self.memo_split = split;
        changed
    }

    /// `state::tests::real_client::the_memo_split_key_reaches_the_bound_chain`.
    pub(crate) fn memo_split(&self) -> solium_effects::stage::Split {
        self.memo_split
    }

    /// The programs the bound rules hold, from now until the rules are bound
    /// again, which calls this again: what one set bound is given back when
    /// another replaces it
    /// (`state::tests::a_replaced_rule_set_holds_only_its_own_programs`).
    pub(crate) fn hold(&mut self, keys: impl IntoIterator<Item = u64>) {
        let keys: BTreeSet<u64> = keys.into_iter().collect();
        if keys != self.held {
            self.held = keys;
            self.sweep = true;
        }
        // A program a refused set's binding asked for is held by nothing now,
        // so it is not compiled
        // (`state::tests::a_refused_rule_set_leaves_no_compile_asked_for`).
        self.forget_unheld_asks();
    }

    /// Forget every program asked for that nothing would keep once compiled:
    /// not the bound rules ([`Self::hold`]), not a running version, not a
    /// pending version's needs. Asked for by nobody, it is not compiled
    /// (`tests::a_name_dropped_beside_one_kept_asks_for_nothing_of_its_own`,
    /// `state::tests::a_refused_rule_set_leaves_no_compile_asked_for`).
    fn forget_unheld_asks(&mut self) {
        let kept: BTreeSet<u64> = self
            .held
            .iter()
            .chain(self.slots.values().flat_map(|slot| {
                slot.holds
                    .iter()
                    .chain(slot.pending.iter().flat_map(|pending| pending.needs.iter()))
            }))
            .copied()
            .collect();
        self.asked.retain(|key, _| kept.contains(key));
    }

    /// What [`Self::hold`] holds, for a test to read.
    #[cfg(test)]
    pub(crate) fn held_for_test(&self) -> &BTreeSet<u64> {
        &self.held
    }

    /// Every program asked for and not compiled yet, for a test to read.
    #[cfg(test)]
    pub(crate) fn asked_for_test(&self) -> BTreeSet<u64> {
        self.asked.keys().copied().collect()
    }

    #[expect(
        dead_code,
        reason = "nothing reads the folders through the host yet: --check makes its own Library"
    )]
    pub(crate) fn library(&self) -> &Library {
        &self.library
    }

    /// Every name any origin wants, and their closure: `pixels`, a
    /// `fallback` naming an effect, and a `use` stage at the defaults
    /// (`tests::a_used_effect_is_loaded_with_its_user_and_a_broken_stage_is_refused`).
    fn all_wanted(&self) -> BTreeSet<String> {
        let mut names: BTreeSet<String> = self.wanted.values().flatten().cloned().collect();
        let mut queue: Vec<String> = names.iter().cloned().collect();
        while let Some(name) = queue.pop() {
            let Some(loaded) = self.latest(&name) else {
                continue;
            };
            for more in loaded.spec().pixels.iter().chain(loaded.splices()).cloned() {
                if names.insert(more.clone()) {
                    queue.push(more);
                }
            }
        }
        names
    }

    /// Every loaded effect but `changed` whose plans splice one of them in,
    /// at any depth: a `use` of a `use` holds the innermost's programs too
    /// (`tests::an_effect_changed_under_its_user_gives_its_old_program_back`).
    fn users_of(&self, changed: &[String]) -> Vec<String> {
        let mut under: BTreeSet<&str> = changed.iter().map(String::as_str).collect();
        let mut users = Vec::new();
        loop {
            let more: Vec<&str> = self
                .slots
                .keys()
                .map(String::as_str)
                .filter(|name| !under.contains(name))
                .filter(|name| {
                    self.latest(name).is_some_and(|loaded| {
                        loaded.splices().any(|each| under.contains(each.as_str()))
                    })
                })
                .collect();
            if more.is_empty() {
                return users;
            }
            under.extend(more.iter().copied());
            users.extend(more.into_iter().map(str::to_owned));
        }
    }

    /// `origin` now wants exactly `names`. A name newly wanted is loaded now,
    /// GPU-free; one nobody wants any more is dropped with its problems,
    /// loaded or not, so a name a rule set named and the next one does not
    /// is not left on the overlay.
    /// `tests::a_program_is_compiled_once_per_content`,
    /// `tests::a_name_no_longer_wanted_takes_its_problems_with_it`.
    pub(crate) fn want(&mut self, origin: &'static str, names: impl IntoIterator<Item = String>) {
        let before = self.all_wanted();
        self.wanted.insert(origin, names.into_iter().collect());
        self.settle_wanted(false);
        let now = self.all_wanted();
        for name in before.difference(&now) {
            self.clear_problems_of(name);
        }
    }

    /// `origin` wants `names` as well as what it wanted: `present`'s, so
    /// a second genie does not drop the first's effect mid-flight.
    /// `tests::present_wants_accumulate_until_a_reload`.
    pub(crate) fn add_wanted(
        &mut self,
        origin: &'static str,
        names: impl IntoIterator<Item = String>,
    ) {
        self.wanted.entry(origin).or_default().extend(names);
        self.settle_wanted(false);
    }

    /// Read every wanted folder again (a configuration reload), and clear the
    /// recorded compile failures once (\[16\] §5). `present`'s names go:
    /// its bindings name them again as they run.
    /// `tests::a_failed_content_is_not_retried_until_it_changes_or_a_reload`,
    /// `tests::present_wants_accumulate_until_a_reload`.
    #[cfg(test)]
    pub(crate) fn reload(&mut self) {
        self.reload_keeping(Vec::new());
    }

    /// `Self::reload`, `present` keeping `live`, the names a geometry
    /// still draws with: an unchanged one keeps its version and its id
    /// (Ruling 7: an unrelated reload rebuilds nothing), and only one whose
    /// folder changed ends a present under way, by its `on_reload`.
    /// `tests::a_reload_keeps_what_a_live_present_names`,
    /// `state::tests::real_client::a_reload_that_leaves_a_presents_folder_unchanged_keeps_it`.
    pub(crate) fn reload_keeping(&mut self, live: impl IntoIterator<Item = String>) {
        self.programs.retain(|_, program| program.is_ok());
        let live: BTreeSet<String> = live.into_iter().collect();
        if live.is_empty() {
            self.wanted.remove("present");
        } else {
            self.wanted.insert("present", live);
        }
        // And what binding them said (`present:<name>`), for the same reason
        // (`tests::present_wants_accumulate_until_a_reload`).
        self.clear_problems_prefixed("present:");
        self.settle_wanted(true);
    }

    /// The name of the effect an id is a version of, whichever version:
    /// what a reload keeps wanted for a geometry under way.
    /// `tests::a_reload_keeps_what_a_live_present_names`.
    pub(crate) fn name_of(&self, id: EffectId) -> Option<&str> {
        self.slots
            .iter()
            .find(|(_, slot)| slot.index == id.index)
            .map(|(name, _)| name.as_str())
    }

    fn settle_wanted(&mut self, again: bool) {
        // Until nothing new is wanted, since a name's closure is known only
        // once it is loaded; each name is loaded at most once a settle, so a
        // reload reads a changed folder once
        // (`tests::a_reload_loads_each_effect_once`).
        let mut loaded: BTreeSet<String> = BTreeSet::new();
        let mut fresh: Vec<String> = Vec::new();
        loop {
            let next: Vec<String> = self
                .all_wanted()
                .into_iter()
                .filter(|name| !loaded.contains(name) && (again || !self.slots.contains_key(name)))
                .collect();
            if next.is_empty() {
                break;
            }
            for name in next {
                if self.load_one(&name, false) {
                    fresh.push(name.clone());
                }
                loaded.insert(name);
            }
        }
        // A geometry whose `pixels` effect is a new version is loaded again,
        // its folder unchanged, so it draws that frag once it compiled under
        // the same id, and keeps the one that ran if it does not
        // (`tests::a_geometrys_pixels_compile_in_the_warp_and_follow_their_frag`).
        let users: Vec<String> = self
            .slots
            .keys()
            .filter(|name| !fresh.contains(*name))
            .filter(|name| {
                self.latest(name)
                    .and_then(|loaded| loaded.spec().pixels.as_ref())
                    .is_some_and(|pixels| fresh.contains(pixels))
            })
            .cloned()
            .collect();
        // And an effect of pixels alone that was loaded for a rule, and is
        // played on a window now, for the program the warp draws it with.
        let played: Vec<String> = self
            .slots
            .keys()
            .filter(|name| !fresh.contains(*name) && !users.contains(*name))
            .filter(|name| self.played(name) && !self.meshed(name))
            .filter(|name| {
                self.latest(name).is_some_and(|loaded| {
                    let spec = loaded.spec();
                    loaded.pixels.is_none() && (spec.frag.is_some() || spec.pixels.is_some())
                })
            })
            .cloned()
            .collect();
        for name in users.into_iter().chain(played) {
            if self.load_one(&name, true) {
                fresh.push(name);
            }
        }
        // Bound once the whole closure is loaded, since a version's plans
        // splice in the effects it uses and falls back to
        // (`tests::a_fallback_naming_another_effect_binds_it_at_load`).
        for name in &fresh {
            self.programs_of(name);
        }
        let keep = self.all_wanted();
        let gone: Vec<String> = self
            .slots
            .keys()
            .filter(|name| !keep.contains(*name))
            .cloned()
            .collect();
        for name in gone {
            if self
                .slots
                .remove(&name)
                .is_some_and(|slot| slot.current.is_some())
            {
                self.sweep = true;
            }
            self.clear_problems_of(&name);
        }
        // An effect whose own folder is unchanged is bound again when one its
        // plans splice in changed, so it holds that one's new programs and
        // the old version's are given back
        // (`tests::an_effect_changed_under_its_user_gives_its_old_program_back`).
        for name in self.users_of(&fresh) {
            self.programs_of(&name);
        }
        // What was asked for and is no longer wanted is not asked for any
        // more, so with nothing wanted nothing is compiled
        // (`tests::a_name_dropped_before_it_compiled_asks_for_nothing`,
        // `tests::a_name_dropped_beside_one_kept_asks_for_nothing_of_its_own`).
        self.forget_unheld_asks();
    }

    /// Load `name` if its folder changed, or was never loaded, or `again`:
    /// whether a new version is now pending.
    fn load_one(&mut self, name: &str, again: bool) -> bool {
        let Some(dir) = self.library.resolve(name) else {
            let missing = match self.library.old_lua(name) {
                Some(file) => Problem::error(name, &file, None, OLD_LUA.to_owned()),
                None => Problem::error(
                    name,
                    Path::new(name),
                    None,
                    format!(
                        "no effect called `{name}` (looked in your effects folder and the shipped one)"
                    ),
                ),
            };
            self.replace_problems(name, vec![missing]);
            return false;
        };
        let hash = folder_hash(&dir);
        // An unchanged folder whose version runs is not read again.
        if !again
            && let Some(slot) = self.slots.get(name)
            && slot.pending.is_none()
            && slot
                .current
                .as_ref()
                .is_some_and(|current| current.hash() == hash && current.dir() == dir)
        {
            return false;
        }
        #[cfg(test)]
        {
            self.loads += 1;
        }
        // A folder of the user's still in Lua is skipped for the shipped one
        // of its name, and named (`tests::an_old_effect_lua_is_skipped_and_named`).
        let old = self
            .library
            .old_lua(name)
            .map(|file| Problem::warning(name, &file, OLD_LUA.to_owned()));
        match Loaded::<P>::load(name, &dir) {
            Err(problem) => {
                self.replace_problems(name, old.into_iter().chain([problem]).collect());
                false
            }
            Ok(loaded) => {
                let index = self.slots.get(name).map_or_else(
                    || {
                        self.next_index += 1;
                        self.next_index
                    },
                    |slot| slot.index,
                );
                let slot = self.slots.entry(name.to_owned()).or_insert(Versions {
                    index,
                    generation: 0,
                    current: None,
                    holds: Vec::new(),
                    pending: None,
                    burnt: 0,
                });
                slot.pending = Some(loaded);
                self.replace_problems(name, old.into_iter().collect());
                true
            }
        }
    }

    /// Bind a pending version at its defaults and record every program its
    /// plans ask for as its `needs`, so it swaps in only once each compiled;
    /// a plan that cannot be made, or a lint error, refuses the version and
    /// keeps the one that ran. With nothing pending, the running version is
    /// bound instead, and holds what its plans ask for now.
    /// `tests::a_stage_effect_swaps_in_only_once_every_step_compiled`,
    /// `tests::a_reload_whose_stage_fails_its_lints_keeps_the_one_that_ran`,
    /// `tests::an_effect_changed_under_its_user_gives_its_old_program_back`.
    fn programs_of(&mut self, name: &str) {
        if !self.has_pending(name) {
            if let Ok((_, mut holds)) = self.bind_plans(name, &[])
                && let Some(slot) = self.slots.get_mut(name)
            {
                // And its pixels and its mesh, which binding its plans does
                // not ask for.
                if let Some(current) = slot.current.as_ref() {
                    holds.extend(
                        current
                            .pixels
                            .iter()
                            .chain(&current.mesh)
                            .map(|each| each.key),
                    );
                }
                slot.holds = holds;
            }
            return;
        }
        let bound = self.bind_plans(name, &[]).and_then(|(bound, mut needs)| {
            let pixels = match self.warp_pixels(name) {
                // An effect with no mesh runs on without the warp, for the
                // rules that name it: only playing it is lost, and said.
                Err(problems) if !self.meshed(name) => {
                    self.add_problems(problems);
                    None
                }
                pixels => pixels?,
            };
            needs.extend(pixels.as_ref().map(|pixels| pixels.key));
            let mesh = self.mesh_program(name)?;
            needs.extend(mesh.as_ref().map(|mesh| mesh.key));
            Ok((bound, needs, pixels, mesh))
        });
        match bound {
            Ok((bound, needs, pixels, mesh)) => {
                if let Some(slot) = self.slots.get_mut(name) {
                    if let Some(pending) = slot.pending.as_mut() {
                        pending.pixels = pixels;
                        pending.mesh = mesh;
                    }
                    // With nothing to compile (a geometry file alone) the
                    // version is current at once, so a `present` genie
                    // resolves its id on the pass it is named:
                    // `tests::a_version_with_nothing_to_compile_is_current_at_once`.
                    if needs.is_empty() {
                        if let Some(pending) = slot.pending.take() {
                            swap_in(slot, pending);
                            self.sweep = true;
                        }
                    } else if let Some(pending) = slot.pending.as_mut() {
                        pending.needs = needs;
                    }
                }
                self.add_problems(bound.warnings);
            }
            Err(problems) => {
                // Refused as a load is: on a cold start the effect is absent
                // (`tests::a_stage_effect_swaps_in_only_once_every_step_compiled`).
                let cold = self.slots.get_mut(name).is_some_and(|slot| {
                    if let Some(pending) = slot.pending.take() {
                        burn(slot, &pending);
                    }
                    slot.current.is_none()
                });
                if cold {
                    self.slots.remove(name);
                }
                self.add_problems(problems);
            }
        }
    }

    /// Whether the newest version of `name` has a mesh of its own.
    fn meshed(&self, name: &str) -> bool {
        self.latest(name)
            .is_some_and(|loaded| loaded.spec().mesh.is_some())
    }

    /// Whether `name` is played on a window: named by a `present`, by
    /// `effects.on` or by `effects.bend`, and so drawn by the warp though it
    /// may have no mesh.
    /// `tests::an_effect_of_pixels_alone_compiles_for_the_warp_once_it_is_played`,
    /// `tests::an_effect_only_a_bend_names_compiles_for_the_warp`.
    fn played(&self, name: &str) -> bool {
        ["present", "on", "bend"].iter().any(|origin| {
            self.wanted
                .get(origin)
                .is_some_and(|names| names.contains(name))
        })
    }

    /// Whether `name`, its newest version, can be played on a window: it has
    /// a mesh, or pixels the warp draws over a flat one.
    /// `tests::an_effect_of_pixels_alone_compiles_for_the_warp_once_it_is_played`.
    pub(crate) fn plays(&self, name: &str) -> bool {
        self.latest(name)
            .is_some_and(|loaded| loaded.mesh.is_some() || loaded.pixels.is_some())
    }

    /// A geometry version's pixels, asked for: the frag its warp draws (its
    /// own `frag`, or that of the effect its `pixels` names) assembled for
    /// the warp (`glsl::WARP_VERTEX`, the prelude for `Host::Warp` with that
    /// effect's params, the warp's epilogue) and linted first, so a lint
    /// error refuses the version as a pass's does. None for an effect with
    /// no `mesh`, or a `mesh` with neither, which the plain warp draws; a
    /// `pixels` effect that is not loaded or has no `frag` refuses it.
    /// `tests::a_geometrys_pixels_compile_in_the_warp_and_follow_their_frag`.
    fn warp_pixels(&mut self, name: &str) -> Result<Option<WarpPixels>, Vec<Problem>> {
        let Some(loaded) = self
            .latest(name)
            .filter(|loaded| loaded.spec().mesh.is_some() || self.played(name))
        else {
            return Ok(None);
        };
        let file = loaded.file().to_owned();
        let source = match (&loaded.spec().frag, &loaded.spec().pixels) {
            (Some(_), _) => name.to_owned(),
            (None, Some(other)) => other.clone(),
            (None, None) => return Ok(None),
        };
        let refused = |message: String| vec![Problem::error(name, &file, None, message)];
        let Some(from) = self.latest(&source) else {
            return Err(refused(format!("its `pixels`, `{source}`, is not loaded")));
        };
        let Some(frag) = from.spec().frag.as_ref().map(|frag| from.dir().join(frag)) else {
            return Err(refused(format!(
                "its `pixels`, `{source}`, has no `frag`: the warp draws one frag in the same pass"
            )));
        };
        let mut params = Vec::new();
        let mut names = Vec::new();
        for (param, spec) in &from.spec().params {
            let Some(kind) = glsl::kind_of(&spec.default) else {
                continue;
            };
            let slots = if kind == glsl::ParamKind::Vec4 { 4 } else { 1 };
            names.extend(std::iter::repeat_n(format!("p_{param}"), slots));
            params.push((param.clone(), kind));
        }
        let text = std::fs::read_to_string(&frag).map_err(|err| {
            vec![Problem::error(
                &source,
                &frag,
                None,
                format!("cannot read it: {err}"),
            )]
        })?;
        // The picture from before, for a frag that says it reads one: a size
        // change's (`effects.on.resize`). The warp has no other input.
        let old: Vec<String> = from
            .spec()
            .inputs
            .iter()
            .filter(|input| *input == "old")
            .cloned()
            .collect();
        let signature = glsl::Signature {
            host: glsl::Host::Warp,
            params,
            uses: old.clone(),
            known: old,
        };
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        for lint in glsl::lint(&signature, &text) {
            let problem = Problem {
                line: Some(lint.line),
                severity: lint.severity,
                ..Problem::error(&source, &frag, None, lint.message)
            };
            match lint.severity {
                Severity::Error => errors.push(problem),
                Severity::Warning => warnings.push(problem),
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        self.add_problems(warnings);
        let key = self.request(
            &source,
            &frag,
            glsl::WARP_VERTEX,
            glsl::assemble(&signature, &text),
        );
        Ok(Some(WarpPixels {
            key,
            names: names.into(),
        }))
    }

    /// A geometry version's mesh program, asked for: its `.vert` linted, so a
    /// lint error refuses the version as a frag's does, and wrapped in the
    /// mesh prelude with its params (`solium_effects::mesh::assemble`). None
    /// for an effect with no `mesh`.
    /// `tests::a_geometry_runs_once_its_mesh_compiled_and_rests`.
    fn mesh_program(&mut self, name: &str) -> Result<Option<WarpPixels>, Vec<Problem>> {
        let Some(loaded) = self.latest(name) else {
            return Ok(None);
        };
        let Some(vert) = loaded
            .spec()
            .mesh
            .as_ref()
            .map(|file| loaded.dir().join(file))
        else {
            return Ok(None);
        };
        let mut params = Vec::new();
        let mut names = Vec::new();
        for (param, spec) in &loaded.spec().params {
            let Some(kind) = glsl::kind_of(&spec.default) else {
                continue;
            };
            let slots = if kind == glsl::ParamKind::Vec4 { 4 } else { 1 };
            names.extend(std::iter::repeat_n(format!("p_{param}"), slots));
            params.push((param.clone(), kind));
        }
        let text = std::fs::read_to_string(&vert).map_err(|err| {
            vec![Problem::error(
                name,
                &vert,
                None,
                format!("cannot read it: {err}"),
            )]
        })?;
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        for lint in solium_effects::mesh::lint(&params, &text) {
            let problem = Problem {
                line: Some(lint.line),
                severity: lint.severity,
                ..Problem::error(name, &vert, None, lint.message)
            };
            match lint.severity {
                Severity::Error => errors.push(problem),
                Severity::Warning => warnings.push(problem),
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        self.add_problems(warnings);
        let sources = solium_effects::mesh::assemble(&params, &text);
        let key = sources.key(solium_effects::mesh::MESH_FRAGMENT);
        if !self.programs.contains_key(&key) {
            self.asked.entry(key).or_insert(Asked {
                vertex: solium_effects::mesh::MESH_FRAGMENT,
                sources,
                mesh: true,
                effect: name.to_owned(),
                frag: vert,
            });
        }
        Ok(Some(WarpPixels {
            key,
            names: names.into(),
        }))
    }

    /// The newest version of `name`: the one waiting to compile if there is
    /// one, else the one that runs. What a bind at config load reads, since
    /// a cold effect is not current until the next `prepare`.
    /// `tests::a_fallback_naming_another_effect_binds_it_at_load`.
    pub(crate) fn latest(&self, name: &str) -> Option<&Loaded<P>> {
        self.slots
            .get(name)
            .and_then(|slot| slot.pending.as_ref().or(slot.current.as_deref()))
    }

    /// Bind `name` with `overrides` into its configured plan and one plan
    /// per fallback rung, dropping any that needs a format this GPU lacks;
    /// every step's program is asked for, and held until the rules' next
    /// [`Self::hold`], which forgets the ask when the rules no longer hold
    /// it (`state::tests::a_refused_rule_set_leaves_no_compile_asked_for`).
    /// A cold effect binds against its pending
    /// version. `tests::a_stage_asking_for_rgba16f_where_it_is_missing_takes_the_fallback`,
    /// `tests::a_fallback_naming_another_effect_binds_it_at_load`.
    pub(crate) fn bind(
        &mut self,
        name: &str,
        overrides: &[(String, Value)],
    ) -> Result<Bound, Problem> {
        // An effect that did not load is refused with why it did not, at its
        // own file and line, so a rule naming it says where to look
        // (`tests::binding_an_effect_that_did_not_load_gives_its_own_problem`).
        if self.latest(name).is_none()
            && let Some(problem) = self
                .problems
                .iter()
                .find(|each| each.effect == name && each.severity == Severity::Error)
        {
            return Err(problem.clone());
        }
        let (bound, keys) = self.bind_plans(name, overrides).map_err(|problems| {
            problems.into_iter().next().unwrap_or_else(|| {
                Problem::error(name, Path::new(name), None, "it did not bind".to_owned())
            })
        })?;
        self.held.extend(keys);
        Ok(bound)
    }

    /// `name` bound with `overrides` again, its params' values alone changed
    /// since a bind whose steps `known` finds: the program of each pass, and
    /// whether it is the part's own. Nothing is read from disk, linted or
    /// asked for, so a material's param may move on every frame; `None` when
    /// a pass is not known, and it takes a whole [`Self::bind`].
    /// `super::plan::tests::a_chain_bound_again_with_a_param_moved_keeps_its_programs`.
    pub(crate) fn bind_known(
        &self,
        name: &str,
        overrides: &[(String, Value)],
        known: &dyn Fn(&Step) -> Option<(u64, bool)>,
    ) -> Option<Bound> {
        let (mut bound, plans) = self.plans_of(name, overrides).ok()?;
        let mut plan = plans.into_iter().next()?;
        for step in plan.steps.iter_mut().chain(
            plan.states
                .iter_mut()
                .flat_map(|state| state.steps.iter_mut()),
        ) {
            (step.key, step.per_part) = known(step)?;
        }
        bound.plans = vec![plan];
        Some(bound)
    }

    /// `name` bound with `overrides`, and a plan for its configured version
    /// and for each fallback rung, but for those this GPU has no format for;
    /// the programs of their passes not looked up.
    fn plans_of(
        &self,
        name: &str,
        overrides: &[(String, Value)],
    ) -> Result<(Bound, Vec<Plan>), Vec<Problem>> {
        let loaded = self.latest(name).ok_or_else(|| {
            vec![Problem::error(
                name,
                Path::new(name),
                None,
                format!("no effect called `{name}` is loaded"),
            )]
        })?;
        let file = loaded.file().to_owned();
        let bound = loaded.bind(overrides).map_err(|problem| vec![problem])?;
        // Each plan to make: its root effect, its params, and which rung.
        let mut wanted = vec![(name.to_owned(), overrides.to_vec(), None::<String>)];
        for (index, rung) in loaded.spec().fallback.iter().enumerate() {
            let which = Some(format!("its fallback {}", index + 1));
            match rung {
                Rung::Params(more) => {
                    let mut with = overrides.to_vec();
                    with.extend(more.iter().cloned());
                    wanted.push((name.to_owned(), with, which));
                }
                Rung::Effect(other) => wanted.push((other.clone(), Vec::new(), which)),
            }
        }
        let mut plans = Vec::new();
        for (root, with, rung) in wanted {
            let mut resolve =
                |effect: &str, params: &[(String, Value)]| -> Result<Binding, String> {
                    let each = self
                        .latest(effect)
                        .ok_or_else(|| format!("`{effect}` is not loaded"))?;
                    let (params, _) = solium_effects::spec::bind(&each.spec().params, params)?;
                    let stages = each.stages(&params).map_err(|problem| problem.message)?;
                    Ok(Binding {
                        stages,
                        inputs: each.spec().inputs.clone(),
                        params,
                    })
                };
            let plan =
                solium_effects::stage::flatten(&root, &with, &mut resolve).map_err(|message| {
                    let message = match &rung {
                        Some(rung) => format!("{rung}: {message}"),
                        None => message,
                    };
                    vec![Problem::error(name, &file, None, message)]
                })?;
            // Unknown formats (no probe yet) keep the plan: the probe's
            // first answer rebinds (Ruling 11).
            let lacking = self.formats.is_some_and(|formats| !formats.supports(&plan));
            if !lacking {
                plans.push(plan);
            }
        }
        if plans.is_empty() {
            return Err(vec![Problem::error(
                name,
                &file,
                None,
                "no version of this effect can run on this GPU: each draws into rgba16f, which it cannot render into"
                    .to_owned(),
            )]);
        }
        Ok((bound, plans))
    }

    /// [`Self::bind`]'s plans, and the key of every program they ask for, or
    /// every problem that refused them; nothing is held. Every step's
    /// `.frag` is linted before anything is asked for, so a refused binding
    /// asks for nothing (`tests::a_stage_effect_swaps_in_only_once_every_step_compiled`).
    fn bind_plans(
        &mut self,
        name: &str,
        overrides: &[(String, Value)],
    ) -> Result<(Bound, Vec<u64>), Vec<Problem>> {
        let (mut bound, mut plans) = self.plans_of(name, overrides)?;
        let mut texts: HashMap<PathBuf, String> = HashMap::new();
        let mut asks = Vec::new();
        let mut errors = Vec::new();
        for step in plans.iter().flat_map(|plan| {
            plan.steps
                .iter()
                .chain(plan.states.iter().flat_map(|state| state.steps.iter()))
        }) {
            let Some(dir) = self.latest(&step.effect).map(|each| each.dir().to_owned()) else {
                errors.push(Problem::error(
                    &step.effect,
                    Path::new(&step.effect),
                    None,
                    format!("`{}` is not loaded", step.effect),
                ));
                continue;
            };
            let frag = dir.join(&step.frag);
            if !texts.contains_key(&frag) {
                match std::fs::read_to_string(&frag) {
                    Ok(text) => {
                        texts.insert(frag.clone(), text);
                    }
                    Err(err) => {
                        let problem = Problem::error(
                            &step.effect,
                            &frag,
                            None,
                            format!("cannot read it: {err}"),
                        );
                        if !errors.contains(&problem) {
                            errors.push(problem);
                        }
                        continue;
                    }
                }
            }
            let Some(text) = texts.get(&frag) else {
                continue;
            };
            for lint in glsl::lint(&step.signature, text) {
                let problem = Problem {
                    line: Some(lint.line),
                    severity: lint.severity,
                    ..Problem::error(&step.effect, &frag, None, lint.message)
                };
                let into = match lint.severity {
                    Severity::Error => &mut errors,
                    Severity::Warning => &mut bound.warnings,
                };
                if !into.contains(&problem) {
                    into.push(problem);
                }
            }
            asks.push((
                step.effect.clone(),
                frag,
                glsl::assemble(&step.signature, text),
            ));
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        let mut keys = Vec::with_capacity(asks.len());
        let mut own = Vec::with_capacity(asks.len());
        for (effect, frag, sources) in asks {
            own.push(glsl::reads_any(&sources.user, &glsl::PER_PART));
            keys.push(self.request(&effect, &frag, glsl::PASS_VERTEX, sources));
        }
        let mut at = keys.iter().zip(&own);
        for step in plans.iter_mut().flat_map(|plan| {
            plan.steps.iter_mut().chain(
                plan.states
                    .iter_mut()
                    .flat_map(|state| state.steps.iter_mut()),
            )
        }) {
            if let Some((key, reads_per_part)) = at.next() {
                step.key = *key;
                // A step whose `.frag` reads a name only a part has is the
                // part's own, as one its stage marks is (Ruling F30,
                // `tests::a_bound_step_knows_whether_it_reads_a_per_part_name`).
                step.per_part |= *reads_per_part;
            }
        }
        keys.sort_unstable();
        keys.dedup();
        bound.plans = plans;
        Ok((bound, keys))
    }

    /// What this GPU renders into, once probed.
    /// `tests::the_formats_are_probed_once_and_only_while_something_is_wanted`.
    pub(crate) fn formats(&self) -> Option<crate::pool::Formats> {
        self.formats
    }

    /// Record what the probe found: whether that changed what was known
    /// (`None` to `Some`, or another answer), which `render::note_formats`
    /// turns into a rebind after the frame.
    /// `tests::a_stage_asking_for_rgba16f_where_it_is_missing_takes_the_fallback`,
    /// `state::tests::the_formats_probe_rebinds_the_rules_after_the_frame`.
    pub(crate) fn set_formats(&mut self, formats: crate::pool::Formats) -> bool {
        let changed = self.formats != Some(formats);
        self.formats = Some(formats);
        changed
    }

    /// Whether `prepare` should probe the formats now: something is wanted
    /// and they were never probed, so a desktop with no effect never makes
    /// the probe's target.
    /// `tests::the_formats_are_probed_once_and_only_while_something_is_wanted`.
    pub(crate) fn wants_formats(&self) -> bool {
        !self.is_idle() && self.formats.is_none()
    }

    /// Ask for a program; its key is the hash of its content, so two effects
    /// with the same program share it
    /// (`tests::a_program_is_compiled_once_per_content`), and one that failed
    /// is not asked for again until a reload clears it
    /// (`tests::a_failed_content_is_not_retried_until_it_changes_or_a_reload`).
    pub(crate) fn request(
        &mut self,
        effect: &str,
        frag: &Path,
        vertex: &'static str,
        sources: Sources,
    ) -> u64 {
        let key = sources.key(vertex);
        if !self.programs.contains_key(&key) {
            self.asked.entry(key).or_insert(Asked {
                vertex,
                sources,
                mesh: false,
                effect: effect.to_owned(),
                frag: frag.to_owned(),
            });
        }
        key
    }

    /// Compile what was asked for, then swap in every pending version whose
    /// programs all compiled; drop the rest and keep what ran. Between frames,
    /// with the context current. Nothing at all when idle.
    /// `tests::a_reload_with_a_broken_effect_keeps_the_one_that_ran`,
    /// `tests::a_broken_effect_on_a_cold_start_is_absent_not_fatal`,
    /// `tests::an_empty_host_touches_no_gl`.
    pub(crate) fn compile_pending<C: Compiler<Program = P>>(&mut self, compiler: &mut C) {
        if self.is_idle() {
            return;
        }
        for (key, asked) in std::mem::take(&mut self.asked) {
            if self.programs.contains_key(&key) {
                continue;
            }
            let compiled = if asked.mesh {
                compiler.compile_mesh(&asked.sources)
            } else {
                compiler.compile(asked.vertex, &asked.sources)
            };
            match compiled {
                Ok(program) => {
                    self.programs.insert(key, Ok(program));
                }
                Err(log) => {
                    let shift = *self.line_shift.get_or_insert_with(|| compiler.line_shift());
                    let problems =
                        log_problems(&asked.effect, &asked.frag, &asked.sources, &log, shift);
                    self.add_problems(problems);
                    self.programs.insert(key, Err(Arc::from(log.as_str())));
                }
            }
        }
        let mut refused = Vec::new();
        for slot in self.slots.values_mut() {
            let Some(pending) = slot.pending.take() else {
                continue;
            };
            // A version replaced or refused leaves programs that only it
            // needed (`tests::a_replaced_version_gives_its_program_back`).
            self.sweep = true;
            if !pending
                .needs
                .iter()
                .all(|key| matches!(self.programs.get(key), Some(Ok(_))))
            {
                burn(slot, &pending);
                continue;
            }
            // A geometry is held to drawing the window where it is at
            // progress 0 before it runs (Ruling 19), now that its mesh can
            // be run; a refusal keeps the version that ran
            // (`tests::a_geometry_that_moves_the_window_at_rest_is_a_problem_at_its_vert`).
            let mesh = pending
                .mesh
                .as_ref()
                .and_then(|mesh| match self.programs.get(&mesh.key) {
                    Some(Ok(program)) => Some(program.clone()),
                    _ => None,
                });
            if let Some(program) = mesh {
                let grid = pending
                    .spec()
                    .grid
                    .unwrap_or(GridSpec::Fixed { cols: 1, rows: 1 });
                let mut run = |ask: &geometry::Ask<'_>, cols: u32, rows: u32| {
                    geometry::run(compiler, &program, ask, cols, rows)
                };
                if let Err(refusal) = geometry::at_rest(&mut run, grid, pending.defaults()) {
                    refused.push(at_rest_problem(&pending, refusal));
                    burn(slot, &pending);
                    continue;
                }
            }
            swap_in(slot, pending);
        }
        for problem in refused {
            self.replace_problems(&problem.effect.clone(), vec![problem]);
        }
        if std::mem::take(&mut self.sweep) {
            self.drop_unused(compiler);
        }
    }

    fn drop_unused<C: Compiler<Program = P>>(&mut self, compiler: &mut C) {
        let live: BTreeSet<u64> = self
            .slots
            .values()
            .filter(|slot| slot.current.is_some())
            .flat_map(|slot| slot.holds.iter().copied())
            .chain(self.held.iter().copied())
            .collect();
        let dead: Vec<u64> = self
            .programs
            .iter()
            .filter(|(key, program)| program.is_ok() && !live.contains(key))
            .map(|(key, _)| *key)
            .collect();
        for key in dead {
            if let Some(Ok(program)) = self.programs.remove(&key) {
                compiler.delete(program);
            }
        }
    }

    /// The version of `name` that runs, if one compiled.
    /// `tests::a_broken_effect_on_a_cold_start_is_absent_not_fatal`.
    pub(crate) fn effect(&self, name: &str) -> Option<Rc<Loaded<P>>> {
        self.slots.get(name).and_then(|slot| slot.current.clone())
    }

    /// Whether a version of `name` waits for the next compile.
    /// `tests::present_wants_accumulate_until_a_reload`.
    pub(crate) fn has_pending(&self, name: &str) -> bool {
        self.slots
            .get(name)
            .is_some_and(|slot| slot.pending.is_some())
    }

    /// The pending version's folder hash, for a test to compare across a reload.
    #[cfg(test)]
    pub(crate) fn pending_hash(&self, name: &str) -> Option<u64> {
        self.slots
            .get(name)
            .and_then(|slot| slot.pending.as_ref())
            .map(Loaded::hash)
    }

    /// What the running version of `name` holds, for a test to compare
    /// across a reload.
    #[cfg(test)]
    pub(crate) fn holds(&self, name: &str) -> Vec<u64> {
        self.slots
            .get(name)
            .filter(|slot| slot.current.is_some())
            .map(|slot| slot.holds.clone())
            .unwrap_or_default()
    }

    /// Every asked program compiled and no version waiting: the effects'
    /// "ready" on the warm-up list (spec C14, Ruling 7), which
    /// `Solium::effects_ready` reads for the first frame's gate.
    /// `tests::a_cold_effect_is_ready_after_the_first_compile`.
    pub(crate) fn ready(&self) -> bool {
        self.asked.is_empty() && self.slots.values().all(|slot| slot.pending.is_none())
    }

    /// The running version's id, for a test to compare with what a present
    /// carries ([`Self::upcoming`] is what one is given).
    /// `tests::a_new_version_is_a_new_generation`.
    #[cfg(test)]
    pub(crate) fn id(&self, name: &str) -> Option<EffectId> {
        self.slots
            .get(name)
            .filter(|slot| slot.current.is_some())
            .map(|slot| EffectId {
                index: slot.index,
                generation: slot.generation,
            })
    }

    /// The id the newest version of `name` ([`Self::latest`]) is drawn
    /// under: a pending one's, the id it takes once it compiled, at the top
    /// of the next `prepare` and before any grid is built (Ruling 7); else
    /// the running one's. A geometry presented on a cold start, or after a
    /// reload, before its frag compiled is drawn from that pass on, not by
    /// its `failed`, and is not ended by its own version swapping in.
    /// `state::tests::real_client::a_geometry_with_a_frag_presents_before_it_compiled`.
    pub(crate) fn upcoming(&self, name: &str) -> Option<EffectId> {
        let slot = self.slots.get(name)?;
        // The same folder compiling again keeps the running id.
        let generation = match (&slot.pending, &slot.current) {
            (Some(pending), _) if same_folder(slot, pending) => slot.generation,
            (Some(_), _) => slot.generation.checked_add(1)?.checked_add(slot.burnt)?,
            (None, Some(_)) => slot.generation,
            (None, None) => return None,
        };
        Some(EffectId {
            index: slot.index,
            generation,
        })
    }

    /// Whether `id` names a version that never ran and never will: one
    /// given out while it waited to compile ([`Self::upcoming`]) and dropped
    /// since, newer than the version that runs and not the one waiting now.
    /// A present carrying it follows its `failed`, as one naming a missing
    /// folder does, where an id a reload left behind is drawn undeformed.
    /// `state::tests::real_client::a_present_whose_frag_will_not_compile_follows_its_failed`.
    pub(crate) fn never_ran(&self, id: EffectId) -> bool {
        self.slots
            .iter()
            .find(|(_, slot)| slot.index == id.index)
            .is_some_and(|(name, slot)| {
                id.generation > slot.generation && self.upcoming(name) != Some(id)
            })
    }

    /// The version an id names, while it is the one that runs.
    /// `tests::a_new_version_is_a_new_generation`.
    pub(crate) fn by_id(&self, id: EffectId) -> Option<Rc<Loaded<P>>> {
        self.slots
            .values()
            .find(|slot| slot.index == id.index && slot.generation == id.generation)
            .and_then(|slot| slot.current.clone())
    }

    /// A compiled program by key: what a geometry's warp draws its pixels
    /// through once they compiled (`render::present_pixels`).
    pub(crate) fn program(&self, key: u64) -> Option<&P> {
        self.programs
            .get(&key)
            .and_then(|program| program.as_ref().ok())
    }

    /// A program by key, as `run::preflight` reads it: compiled, failed, or
    /// asked for and not compiled yet. A key nothing asked for is no program
    /// a later compile would bring, so it is a failure, not pending for ever.
    /// `tests::a_programs_lookup_tells_pending_from_failed`.
    pub(crate) fn lookup(&self, key: u64) -> super::run::Lookup<'_, P> {
        use super::run::Lookup;
        match self.programs.get(&key) {
            Some(Ok(program)) => Lookup::Ready(program),
            Some(Err(_)) => Lookup::Failed,
            None if self.asked.contains_key(&key) => Lookup::Pending,
            None => Lookup::Failed,
        }
    }

    pub(crate) fn problems(&self) -> &[Problem] {
        &self.problems
    }

    pub(crate) fn problems_generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn push_problem(&mut self, problem: Problem) {
        self.add_problems(vec![problem]);
    }

    pub(crate) fn clear_problems_of(&mut self, effect: &str) {
        self.replace_problems(effect, Vec::new());
    }

    /// Take every problem of an effect named under `prefix` (every pane
    /// style's, `"style:"`), in one change, and none when there was nothing
    /// to take. `tests::clearing_by_prefix_is_one_change`.
    pub(crate) fn clear_problems_prefixed(&mut self, prefix: &str) {
        let before = self.problems.len();
        self.problems
            .retain(|each| !each.effect.starts_with(prefix));
        if self.problems.len() != before {
            self.generation += 1;
        }
    }

    /// Add what is not already listed: two effects binding one broken
    /// `.frag` name it once (`tests::a_broken_frag_two_effects_bind_is_named_once`).
    fn add_problems(&mut self, problems: Vec<Problem>) {
        let before = self.problems.len();
        for problem in problems {
            if !self.problems.contains(&problem) {
                self.problems.push(problem);
            }
        }
        if self.problems.len() != before {
            self.generation += 1;
        }
    }

    fn replace_problems(&mut self, effect: &str, problems: Vec<Problem>) {
        let before = self.problems.len();
        self.problems.retain(|each| each.effect != effect);
        if self.problems.len() != before || !problems.is_empty() {
            self.problems.extend(problems);
            self.generation += 1;
        }
    }

    /// Nothing wanted, nothing asked, nothing pending and nothing to give
    /// back: `prepare` does nothing (`tests::an_empty_host_touches_no_gl`,
    /// `tests::an_effect_no_longer_wanted_gives_its_program_back`).
    pub(crate) fn is_idle(&self) -> bool {
        self.asked.is_empty()
            && !self.sweep
            && self.slots.values().all(|slot| slot.pending.is_none())
            && self.wanted.values().all(BTreeSet::is_empty)
    }
}

/// `pending` swapped in as the version that runs, holding what it needs: a
/// new generation (`tests::a_new_version_is_a_new_generation`), unless it
/// is the running one's folder as it was ([`same_folder`]).
fn swap_in<P>(slot: &mut Versions<P>, pending: Loaded<P>) {
    if !same_folder(slot, &pending) {
        slot.generation += 1 + slot.burnt;
        slot.burnt = 0;
    }
    slot.holds = pending.needs.clone();
    slot.current = Some(Rc::new(pending));
}

/// `pending`, dropped without running: the generation it would have taken
/// is never given to another version, unless it was the running one's
/// folder as it was, which took none.
/// `state::tests::real_client::a_present_whose_frag_will_not_compile_follows_its_failed`.
fn burn<P>(slot: &mut Versions<P>, pending: &Loaded<P>) {
    if !same_folder(slot, pending) {
        slot.burnt += 1;
    }
}

/// Whether `pending` is the running version's folder as it was, loaded again
/// (a reload that changed nothing of it): the same version, which keeps its
/// id, so a present under way is not ended.
fn same_folder<P>(slot: &Versions<P>, pending: &Loaded<P>) -> bool {
    slot.current
        .as_ref()
        .is_some_and(|current| current.hash() == pending.hash() && current.dir() == pending.dir())
}

/// Why a geometry's mesh was refused once it compiled, as a problem at its
/// `.vert`. `tests::a_geometry_that_moves_the_window_at_rest_is_a_problem_at_its_vert`.
fn at_rest_problem<P>(loaded: &Loaded<P>, refusal: Refusal) -> Problem {
    let file = loaded
        .spec()
        .mesh
        .as_ref()
        .map_or_else(|| loaded.file().to_owned(), |vert| loaded.dir().join(vert));
    let message = match refusal {
        Refusal::Error { message } => message,
        Refusal::Count { wanted, got } => {
            format!("its mesh placed {got} numbers, where its grid has {wanted}: x and y for each point")
        }
        Refusal::NotFinite => "its mesh placed a point that is not finite".to_owned(),
        Refusal::TooBig => {
            "its mesh put a point more than four monitors' width or height from the window's monitor"
                .to_owned()
        }
        Refusal::MovesAtRest => "its mesh moves the window at progress 0: at rest a geometry draws the window where it is, arriving, leaving and resizing".to_owned(),
    };
    Problem::error(loaded.name(), &file, None, message)
}

/// `<file>:<line>: <message>` split into the line and the message; anything
/// else is the whole first line. Lua writes a chunk name longer than 59 bytes
/// as `...` and its tail, which is found too, so long as the tail names the
/// file's folder. `tests::a_located_message_is_split_at_the_file`.
fn located(text: &str, file: &Path) -> (Option<u32>, String) {
    let first = |text: &str| text.lines().next().unwrap_or(text).to_owned();
    let path = file.display().to_string();
    let whole = text.find(&format!("{path}:")).map(|at| at + path.len() + 1);
    let after = whole.or_else(|| {
        text.match_indices("...").find_map(|(at, dots)| {
            let rest = text.get(at + dots.len()..)?;
            let tail = rest.get(..rest.find(':')?)?;
            (tail.contains('/') && path.ends_with(tail)).then_some(at + dots.len() + tail.len() + 1)
        })
    });
    if let Some(rest) = after.and_then(|at| text.get(at..)) {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if let (Some(Ok(line)), Some(message)) = (
            rest.get(..digits).map(str::parse::<u32>),
            rest.get(digits..).and_then(|rest| rest.strip_prefix(": ")),
        ) {
            return (Some(line), first(message));
        }
    }
    (None, first(text))
}

/// A configuration error as a problem: the first `<file>.lua:<line>:` in it
/// names where (`tests::a_config_problem_is_at_the_first_lua_file_and_line_in_the_error`,
/// `state::tests::a_failed_reload_is_a_problem_until_one_succeeds`).
pub(crate) fn config_problem(error: &str) -> Problem {
    for (at, _) in error.match_indices(".lua:") {
        let start = error
            .get(..at)
            .and_then(|before| {
                before
                    .char_indices()
                    .rev()
                    .find(|&(_, c)| c.is_whitespace() || c == '"' || c == '\'')
            })
            .map_or(0, |(index, c)| index + c.len_utf8());
        let (Some(file), Some(from)) = (error.get(start..at + 4), error.get(start..)) else {
            continue;
        };
        let (line, message) = located(from, Path::new(file));
        if line.is_some() {
            return Problem::error("config", Path::new(file), line, message);
        }
    }
    Problem::error(
        "config",
        Path::new("init.lua"),
        None,
        error.lines().next().unwrap_or(error).to_owned(),
    )
}

/// A driver's log as problems: string 1 at the `.frag`'s line; a string-0
/// line past the prelude's length is the user's too, from a driver that
/// ignored `#line` and counted across the joined strings (Ruling 6); the rest
/// of the prelude's, or the epilogue's, one problem naming the engine. A
/// string-1 line is `shift` lower than the user's on a driver that applies
/// GLSL ES 3.00's `#line` rule ([`Compiler::line_shift`]).
/// `tests::a_log_numbered_across_the_strings_is_mapped_back`,
/// `tests::a_driver_numbering_from_0_after_line_is_calibrated_once`.
pub(crate) fn log_problems(
    effect: &str,
    frag: &Path,
    sources: &Sources,
    log: &str,
    shift: u32,
) -> Vec<Problem> {
    let prelude = u32::try_from(sources.prelude.lines().count()).unwrap_or(u32::MAX);
    let user = u32::try_from(sources.user.lines().count()).unwrap_or(u32::MAX);
    let found: Vec<Problem> = glsl::compile_log(log)
        .into_iter()
        .map(|diagnostic| match (diagnostic.string, diagnostic.line) {
            (Some(1), line) => Problem {
                line: line.map(|line| line + shift),
                column: diagnostic.column,
                ..Problem::error(effect, frag, None, diagnostic.message)
            },
            (Some(0), Some(line)) if line > prelude && line - prelude <= user => Problem {
                line: Some(line - prelude),
                column: diagnostic.column,
                ..Problem::error(effect, frag, None, diagnostic.message)
            },
            (Some(_), _) => Problem::error(
                effect,
                frag,
                None,
                format!(
                    "the engine's own GLSL did not compile here, which is a Solium bug: {}",
                    diagnostic.message
                ),
            ),
            (None, _) => Problem::error(effect, frag, None, diagnostic.message),
        })
        .collect();
    if found.is_empty() {
        vec![Problem::error(
            effect,
            frag,
            None,
            "the program did not compile".to_owned(),
        )]
    } else {
        found
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    use super::Library;

    /// A temporary directory of this test's own, emptied first, as
    /// `style::tests::scratch` makes them.
    pub(crate) fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("solium-effect-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        dir
    }

    /// An effect folder `name` in `place`: its description and any other
    /// files. TOML, which begins with `api`, a `#` comment or a `[table]`,
    /// is written as its `effect.toml`; anything else as its `effect.lua`.
    pub(crate) fn folder(
        place: &Path,
        name: &str,
        description: &str,
        files: &[(&str, &str)],
    ) -> PathBuf {
        let dir = place.join(name);
        std::fs::create_dir_all(&dir).expect("an effect folder");
        let start = description.trim_start();
        let toml = ["api", "#", "["]
            .iter()
            .any(|first| start.starts_with(first));
        let file = if toml { "effect.toml" } else { "effect.lua" };
        std::fs::write(dir.join(file), description).expect("writing the description");
        for (file, text) in files {
            std::fs::write(dir.join(file), text).expect("writing an effect's file");
        }
        dir
    }

    /// **A user's folder shadows the shipped one of the same name** ([16] §2),
    /// name by name, as a pane style's does.
    #[test]
    fn a_user_folder_shadows_the_shipped_one() {
        let (user, shipped) = (scratch("user-shadow"), scratch("shipped-shadow"));
        folder(&shipped, "blur", "api = 2\n", &[]);
        let mine = folder(&user, "blur", "api = 2\n", &[]);
        let library = Library::with(Some(user.clone()), shipped.clone());
        assert_eq!(library.resolve("blur"), Some(mine));
        let _ = (
            std::fs::remove_dir_all(&user),
            std::fs::remove_dir_all(&shipped),
        );
    }

    /// **A folder with no `effect.toml` falls through** to the shipped one: an
    /// empty `~/.config/solium/effects/blur/` made and not yet filled does not
    /// cost the blur, as an empty style folder does not cost the frame
    /// (`style::tests::a_bare_name_needs_a_manifest_and_not_merely_a_folder`).
    #[test]
    fn a_folder_without_effect_toml_falls_through() {
        let (user, shipped) = (scratch("user-empty"), scratch("shipped-empty"));
        let theirs = folder(&shipped, "blur", "api = 2\n", &[]);
        std::fs::create_dir_all(user.join("blur")).expect("an empty folder");
        let library = Library::with(Some(user.clone()), shipped.clone());
        assert_eq!(library.resolve("blur"), Some(theirs));
        let _ = (
            std::fs::remove_dir_all(&user),
            std::fs::remove_dir_all(&shipped),
        );
    }

    /// **An effect's name is a bare name**: it is written in rules, in `use`
    /// and in `fallback`, where a path means nothing, so `""`, `"a/b"` and
    /// `".."` resolve to nothing even when such a directory exists. Each one
    /// here would find an `effect.lua` if it were joined on as a path.
    #[test]
    fn an_effect_name_is_a_bare_name() {
        let root = scratch("names");
        let (user, shipped) = (root.join("user"), root.join("shipped"));
        folder(&shipped, "ok-name_2", "api = 2\n", &[]);
        let elsewhere = folder(&root, "elsewhere", "api = 2\n", &[]);
        folder(&user.join("a"), "b", "api = 2\n", &[]);
        folder(&user, "Blur", "api = 2\n", &[]);
        folder(&user, "blur ", "api = 2\n", &[]);
        std::fs::write(user.join("effect.toml"), "api = 2\n").expect("\"\" as a path");
        std::fs::write(root.join("effect.toml"), "api = 2\n").expect("\"..\" as a path");
        let library = Library::with(Some(user.clone()), shipped.clone());
        let absolute = elsewhere.display().to_string();
        for bad in ["", "a/b", "..", "Blur", "blur ", "/tmp", absolute.as_str()] {
            assert_eq!(library.resolve(bad), None, "{bad:?} is not a name");
        }
        assert!(library.resolve("ok-name_2").is_some());
        assert_eq!(library.resolve("nowhere"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `--check` reads every folder in the user's place, sorted, whether or
    /// not it has an `effect.lua` (that it lacks one is what it reports).
    #[test]
    fn the_users_folders_are_listed_sorted() {
        let (user, shipped) = (scratch("user-list"), scratch("shipped-list"));
        // Made in an order that is neither sorted nor sorted backwards, so a
        // directory listed in the order it was written fails.
        folder(&user, "fade", "api = 2\n", &[]);
        folder(&user, "zoom", "api = 2\n", &[]);
        std::fs::create_dir_all(user.join("blur")).expect("a folder");
        std::fs::create_dir_all(user.join("kawase")).expect("a folder");
        std::fs::write(user.join("notes.txt"), "not a folder").expect("a file");
        let library = Library::with(Some(user.clone()), shipped.clone());
        let names = ["blur", "fade", "kawase", "zoom"];
        assert_eq!(
            library.user_folders(),
            names.map(|name| user.join(name)).to_vec()
        );
        assert!(
            Library::with(None, shipped.clone())
                .user_folders()
                .is_empty()
        );
        let _ = (
            std::fs::remove_dir_all(&user),
            std::fs::remove_dir_all(&shipped),
        );
    }

    /// **The fixture folders load**, each into a sandbox of its own, their
    /// stages read, and their defaults bind.
    #[test]
    fn the_fixture_effects_load_and_bind_at_their_defaults() {
        let fixtures = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/effects"
        ));
        for name in [
            "identity",
            "kawase",
            "tint",
            "frost",
            "three",
            "jump",
            "state-count",
            "ring",
        ] {
            let dir = fixtures.join(name);
            let loaded = super::Loaded::<u32>::load(name, &dir)
                .unwrap_or_else(|problem| panic!("{name}: {problem:?}"));
            let bound = loaded
                .bind(&[])
                .unwrap_or_else(|problem| panic!("{name} at its defaults: {problem:?}"));
            assert_eq!(
                (loaded.name(), loaded.dir(), loaded.hash()),
                (name, dir.as_path(), super::folder_hash(&dir))
            );
            assert_eq!(loaded.spec().api, 2, "{name}");
            assert!(loaded.needs.is_empty());
            if name == "frost" {
                // its stages(p) at the defaults use both.
                assert_eq!(loaded.used, ["kawase", "tint"]);
            }
            if matches!(name, "kawase" | "frost") {
                // kawase's is a function of its defaults, 3 * 2^(3 + 1);
                // frost's a number.
                assert!(
                    (bound.reach - 48.0).abs() < f64::EPSILON,
                    "{name}: {bound:?}"
                );
            }
        }
    }

    /// Binding through a loaded effect names it: a refused override is an
    /// error at its `effect.toml`, and a clamp a warning there.
    #[test]
    fn binding_names_the_effect_and_warns_of_a_clamp() {
        use solium_effects::spec::{Severity, Value};
        let place = scratch("bind");
        let lua = "api = 2\nfrag = \"effect.frag\"\n[params]\namount = { default = 0.5, min = 0, max = 1 }\n";
        let dir = folder(&place, "soft", lua, &[("effect.frag", "x")]);
        let loaded = super::Loaded::<()>::load("soft", &dir).expect("loads");
        let bound = loaded
            .bind(&[("amount".to_owned(), Value::Number(2.0))])
            .expect("clamped");
        assert_eq!(
            bound.params,
            vec![("amount".to_owned(), Value::Number(1.0))]
        );
        assert_eq!(bound.warnings.len(), 1, "{bound:?}");
        let warning = &bound.warnings[0];
        assert_eq!(
            (warning.effect.as_str(), warning.severity, &warning.file),
            ("soft", Severity::Warning, &dir.join("effect.toml"))
        );
        let refused = loaded
            .bind(&[("amout".to_owned(), Value::Number(0.2))])
            .expect_err("a typo");
        assert_eq!(
            (refused.effect.as_str(), refused.severity),
            ("soft", Severity::Error)
        );
        assert!(refused.message.contains("`amount`"), "{refused:?}");
        let _ = std::fs::remove_dir_all(place);
    }

    /// Two folders with the same files have the same hash, and one changed
    /// byte gives another: what Task 4's "unchanged is not reloaded" rests on.
    /// The hash is the one content hash programs are keyed by, over each
    /// file's name and bytes in name order.
    #[test]
    fn a_folders_hash_is_its_files() {
        let place = scratch("hash");
        let lua = "api = 2\nfrag = \"effect.frag\"\n";
        let a = folder(&place, "a", lua, &[("effect.frag", "x")]);
        let b = folder(&place, "b", lua, &[("effect.frag", "x")]);
        let c = folder(&place, "c", lua, &[("effect.frag", "y")]);
        let hash = |dir: &Path| super::folder_hash(dir);
        assert_eq!(hash(&a), hash(&b));
        assert_ne!(hash(&a), hash(&c));
        assert_eq!(
            hash(&a),
            solium_effects::glsl::content_hash(&[
                b"effect.frag",
                b"x",
                b"effect.toml",
                lua.as_bytes()
            ]),
            "each file's name and bytes, in name order, through glsl::content_hash"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// The shipped folders sit beside the shipped QML and Lua, wherever those
    /// were found, so an install that has one has the others.
    #[test]
    fn the_shipped_effects_are_beside_the_qml() {
        assert_eq!(
            crate::assets::effects().parent(),
            crate::assets::qml().parent()
        );
        assert!(crate::assets::effects().ends_with("effects"));
        assert!(
            crate::assets::effects().join("README.md").is_file(),
            "the reference ships with them"
        );
    }

    /// A compiler that counts what it was asked, fails a source containing
    /// `FAIL` with a Mesa-shaped log at the line it is on (`shift` lower, as
    /// a driver applying GLSL ES 3.00's `#line` rule numbers it), and records
    /// deletes and how often its line rule was asked.
    #[derive(Debug, Default)]
    pub(crate) struct Counting {
        pub(crate) compiled: Vec<u64>,
        pub(crate) deleted: Vec<u32>,
        pub(crate) shift: u32,
        pub(crate) probed: u32,
        /// How many mesh runs it made.
        pub(crate) ran: u32,
        next: u32,
        meshes: HashMap<u32, String>,
    }

    /// What a test compiler runs a `.vert` as, with no GPU: the window
    /// where it is, over the part, as `sol_at(sol_from, uv)` places it,
    /// changed where the source says one of four words: `MOVES` (every x a
    /// pixel to the right), `NAN_PAST` (NaN past the window's bottom edge),
    /// `FAILS_BETWEEN` (no grid between progress 0 and 1) and `DROPS` (the
    /// window dropped by its height times the progress). The mesh fixtures
    /// say the word their GLSL does.
    pub(crate) fn test_mesh(
        source: &str,
        uniforms: &crate::effect::gl::MeshUniforms,
        (cols, rows): (u32, u32),
    ) -> Result<Vec<f32>, String> {
        if source.contains("FAILS_BETWEEN") && uniforms.progress > 0.0 && uniforms.progress < 1.0 {
            return Err("the mesh placed no point".to_owned());
        }
        let [x, y, w, h] = uniforms.from;
        let [u0, v0, u1, v1] = uniforms.part;
        let mut points = Vec::new();
        for r in 0..=rows {
            for c in 0..=cols {
                #[expect(clippy::cast_precision_loss, reason = "a small test grid")]
                let (u, v) = (
                    u0 + (u1 - u0) * (c as f32 / cols as f32),
                    v0 + (v1 - v0) * (r as f32 / rows as f32),
                );
                let mut point = [x + u * w, y + v * h];
                if source.contains("MOVES") {
                    point[0] += 1.0;
                }
                if source.contains("NAN_PAST") && v > 1.0 {
                    point[1] = f32::NAN;
                }
                if source.contains("DROPS") {
                    point[1] += uniforms.progress * h;
                }
                points.extend(point);
            }
        }
        Ok(points)
    }

    impl super::Compiler for Counting {
        type Program = u32;
        fn compile(
            &mut self,
            vertex: &str,
            sources: &solium_effects::glsl::Sources,
        ) -> Result<u32, String> {
            self.compiled.push(sources.key(vertex));
            if let Some(index) = sources.user.lines().position(|line| line.contains("FAIL")) {
                let line = u32::try_from(index).expect("a short source") + 1 - self.shift;
                return Err(format!("1:{line}(1): error: FAIL is not GLSL"));
            }
            self.next += 1;
            Ok(self.next)
        }
        fn compile_mesh(&mut self, sources: &solium_effects::glsl::Sources) -> Result<u32, String> {
            let program = self.compile(solium_effects::mesh::MESH_FRAGMENT, sources)?;
            self.meshes.insert(program, sources.user.clone());
            Ok(program)
        }
        fn run_mesh(
            &mut self,
            program: &u32,
            uniforms: &crate::effect::gl::MeshUniforms,
            _params: (&[f32], &[String]),
            grid: (u32, u32),
        ) -> Result<Vec<f32>, String> {
            self.ran += 1;
            let source = self.meshes.get(program).ok_or("no such mesh program")?;
            test_mesh(source, uniforms, grid)
        }
        fn delete(&mut self, program: u32) {
            self.deleted.push(program);
        }
        fn line_shift(&mut self) -> u32 {
            self.probed += 1;
            self.shift
        }
    }

    /// A compiler for a `Solium`'s own host, with no GPU: it refuses a
    /// source whose user string contains `FAIL` with a Mesa-shaped log at
    /// that line, as [`Counting`] does, and answers a program no test ever
    /// draws otherwise (`gl::Program::for_test`).
    /// `state::tests::real_client::every_failure_leaves_the_part_drawn`.
    #[derive(Debug)]
    pub(crate) struct Refusing;

    impl super::Compiler for Refusing {
        type Program = crate::effect::gl::Program;
        fn compile(
            &mut self,
            _vertex: &str,
            sources: &solium_effects::glsl::Sources,
        ) -> Result<crate::effect::gl::Program, String> {
            if let Some(index) = sources.user.lines().position(|line| line.contains("FAIL")) {
                let line = u32::try_from(index).expect("a short source") + 1;
                return Err(format!("1:{line}(1): error: FAIL is not GLSL"));
            }
            Ok(crate::effect::gl::Program::for_test())
        }
        fn compile_mesh(
            &mut self,
            sources: &solium_effects::glsl::Sources,
        ) -> Result<crate::effect::gl::Program, String> {
            let mut program = self.compile(solium_effects::mesh::MESH_FRAGMENT, sources)?;
            program.source = Some(std::rc::Rc::from(sources.user.as_str()));
            Ok(program)
        }
        fn run_mesh(
            &mut self,
            program: &crate::effect::gl::Program,
            uniforms: &crate::effect::gl::MeshUniforms,
            _params: (&[f32], &[String]),
            grid: (u32, u32),
        ) -> Result<Vec<f32>, String> {
            test_mesh(
                program.source.as_deref().unwrap_or_default(),
                uniforms,
                grid,
            )
        }
        fn delete(&mut self, _program: crate::effect::gl::Program) {}
    }

    /// A `frag` effect's signature at its defaults, as its one pass is
    /// flattened: its params' kinds, no `uses`, its texture inputs known.
    fn default_signature(
        spec: &solium_effects::spec::EffectSpec,
        host: solium_effects::glsl::Host,
    ) -> solium_effects::glsl::Signature {
        solium_effects::glsl::Signature {
            host,
            params: spec
                .params
                .iter()
                .filter_map(|(name, param)| {
                    solium_effects::glsl::kind_of(&param.default).map(|kind| (name.clone(), kind))
                })
                .collect(),
            uses: Vec::new(),
            known: spec
                .inputs
                .iter()
                .filter(|input| *input != "shape")
                .map(|input| input.trim_start_matches("state:").to_owned())
                .collect(),
        }
    }

    const ONE_PASS: &str = "api = 2\ninputs = [\"self\"]\nfrag = \"effect.frag\"\n";
    const FRAG: &str = "vec4 sol_effect(vec2 uv) {\n  return sol_tex(uv);\n}\n";

    fn host_with(place: &Path) -> super::Host<u32> {
        super::Host::new(Library::with(
            Some(place.to_owned()),
            place.join("no-shipped"),
        ))
    }

    /// **A program is compiled once per content**: two effects sharing a
    /// `.frag` and a signature compile it once.
    #[test]
    fn a_program_is_compiled_once_per_content() {
        let place = scratch("once-per-content");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        folder(&place, "b", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned(), "b".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        assert_eq!(compiler.compiled.len(), 1, "{:?}", compiler.compiled);
        assert!(host.effect("a").is_some() && host.effect("b").is_some());
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A pixels effect with more params than the limit is refused at
    /// bind** (`effects.limits.params`, amended 2026-10-08, configurable):
    /// nine numbers under a limit of 8 are a problem naming the key and the
    /// count, never cut to eight (the first draft's `[f32; 8]` kept eight
    /// and dropped the ninth with no word); under 16 all nine are packed, in
    /// their sorted order.
    #[test]
    fn a_pixels_effect_with_more_params_than_the_limit_is_refused_at_bind() {
        let place = scratch("pixels-limit");
        let params: Vec<String> = (1..=9).map(|n| format!("p{n} = {n}.0\n")).collect();
        let dir = folder(
            &place,
            "nine",
            &format!(
                "api = 2\ninputs = [\"self\"]\nfrag = \"effect.frag\"\n[params]\n{}",
                params.concat()
            ),
            &[("effect.frag", FRAG)],
        );
        let loaded = super::Loaded::<u32>::load("nine", &dir).expect("it loads");
        let refused = super::pack_pixels(&loaded, &[], 8).expect_err("nine over eight");
        assert!(
            refused.message.contains("effects.limits.params") && refused.message.contains('9'),
            "{refused:?}"
        );
        assert_eq!(refused.effect, "nine");
        let packed = super::pack_pixels(&loaded, &[], 16).expect("nine under sixteen");
        assert_eq!(
            packed.as_slice(),
            [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0]
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A geometry's pixels compile in the warp and follow their frag**: a
    /// `mesh` naming `pixels` asks for its pixels effect's frag assembled
    /// for the warp (its vertex shader, the warp's prelude with that
    /// effect's params, the warp's epilogue), and runs only once it
    /// compiled; that frag edited, the geometry draws the new one under the
    /// same id, and the old program is given back.
    #[test]
    fn a_geometrys_pixels_compile_in_the_warp_and_follow_their_frag() {
        let fixtures = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/effects"
        ));
        let place = scratch("warp-pixels");
        let read = |file: &str| std::fs::read_to_string(fixtures.join(file)).expect("a fixture");
        folder(
            &place,
            "fly",
            &read("fly/effect.toml"),
            &[("flat.vert", &read("fly/flat.vert"))],
        );
        let frag = read("rounded/rounded.frag");
        folder(
            &place,
            "rounded",
            &read("rounded/effect.toml"),
            &[("rounded.frag", &frag)],
        );
        let warp = |text: &str| {
            use solium_effects::glsl;
            glsl::assemble(
                &glsl::Signature {
                    host: glsl::Host::Warp,
                    params: vec![("radius".to_owned(), glsl::ParamKind::Float)],
                    uses: Vec::new(),
                    known: Vec::new(),
                },
                text,
            )
            .key(glsl::WARP_VERTEX)
        };
        let mut host = host_with(&place);
        host.want("present", ["fly".to_owned()]);
        let pixels = host
            .latest("fly")
            .and_then(|fly| fly.pixels.clone())
            .expect("its pixels are asked for");
        assert_eq!(pixels.key, warp(&frag));
        assert_eq!(&*pixels.names, ["p_radius".to_owned()]);
        assert!(host.asked_for_test().contains(&pixels.key));
        assert!(
            host.effect("fly").is_none(),
            "it runs once its pixels compiled"
        );
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        let id = host.id("fly").expect("it runs");
        assert!(host.program(pixels.key).is_some());
        let edited = frag.replace("0.5 - away", "0.25 - away");
        std::fs::write(place.join("rounded/rounded.frag"), &edited).expect("edited");
        host.reload_keeping(["fly".to_owned()]);
        host.compile_pending(&mut compiler);
        let now = host
            .effect("fly")
            .and_then(|fly| fly.pixels.clone())
            .expect("its pixels");
        assert_eq!(now.key, warp(&edited));
        assert_eq!(host.id("fly"), Some(id), "its own folder is unchanged");
        assert!(
            host.program(pixels.key).is_none(),
            "the old pixels were not given back"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **An effect of pixels alone compiles for the warp once it is played**
    /// (#197): named by a rule it is a pass and nothing more, and named by
    /// `effects.on` as well it has the warp's program too, with `sol_old` for
    /// one that reads the picture from before, and can be played.
    #[test]
    fn an_effect_of_pixels_alone_compiles_for_the_warp_once_it_is_played() {
        let place = scratch("played-pixels");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let old =
            "vec4 sol_effect(vec2 uv) { return mix(sol_tex(uv), sol_old(uv), sol_progress); }\n";
        folder(
            &place,
            "b",
            "api = 2\ninputs = [\"self\", \"old\"]\nfrag = \"effect.frag\"\n",
            &[("effect.frag", old)],
        );
        let mut host = host_with(&place);
        let mut compiler = Counting::default();
        host.want("rules", ["a".to_owned()]);
        host.compile_pending(&mut compiler);
        assert!(host.effect("a").is_some() && !host.plays("a"));
        host.want("on", ["a".to_owned(), "b".to_owned()]);
        host.compile_pending(&mut compiler);
        for name in ["a", "b"] {
            let loaded = host.effect(name).expect(name);
            assert!(host.plays(name), "{name}: {:?}", host.problems());
            let pixels = loaded.pixels.as_ref().expect("its warp program");
            assert!(host.program(pixels.key).is_some(), "{name}");
        }
        let _ = std::fs::remove_dir_all(place);
    }

    /// **What the back of a bent window shows compiles too**: an effect of
    /// pixels alone that only `effects.bend` names.
    #[test]
    fn an_effect_only_a_bend_names_compiles_for_the_warp() {
        let place = scratch("bent-pixels");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("bend", ["a".to_owned()]);
        host.compile_pending(&mut Counting::default());
        assert!(host.plays("a"), "{:?}", host.problems());
        let _ = std::fs::remove_dir_all(place);
    }

    /// **An unchanged effect is not recompiled or rebuilt on reload**: the
    /// same `Loaded` survives, so an unrelated reload rebuilds nothing.
    #[test]
    fn an_unchanged_effect_is_not_recompiled_or_rebuilt_on_reload() {
        let place = scratch("unchanged");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        let before = host.effect("a").expect("loaded");
        host.reload();
        host.compile_pending(&mut compiler);
        assert_eq!(compiler.compiled.len(), 1);
        assert!(std::rc::Rc::ptr_eq(
            &before,
            &host.effect("a").expect("still loaded")
        ));
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A reload with a broken effect keeps the one that ran**, and a
    /// problem names the new version's line.
    #[test]
    fn a_reload_with_a_broken_effect_keeps_the_one_that_ran() {
        let place = scratch("keeps");
        let dir = folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        let first = host.effect("a").expect("v1");
        std::fs::write(
            dir.join("effect.frag"),
            "vec4 sol_effect(vec2 uv) {\n  FAIL\n}\n",
        )
        .expect("v2");
        host.reload();
        host.compile_pending(&mut compiler);
        assert!(
            std::rc::Rc::ptr_eq(&first, &host.effect("a").expect("still v1")),
            "the broken v2 replaced v1"
        );
        let problem = host
            .problems()
            .iter()
            .find(|each| each.effect == "a")
            .expect("a problem");
        assert_eq!(
            (problem.file.clone(), problem.line),
            (dir.join("effect.frag"), Some(2)),
            "{problem:?}"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A broken effect on a cold start is absent, not fatal**: no version,
    /// a problem, and the host serves the others.
    #[test]
    fn a_broken_effect_on_a_cold_start_is_absent_not_fatal() {
        let place = scratch("cold");
        folder(&place, "bad", ONE_PASS, &[("effect.frag", "FAIL\n")]);
        folder(&place, "good", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["bad".to_owned(), "good".to_owned()]);
        host.compile_pending(&mut Counting::default());
        assert!(host.effect("bad").is_none());
        assert!(host.effect("good").is_some());
        assert!(host.problems().iter().any(|each| each.effect == "bad"));
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A failed content is not retried until it changes, or a reload.**
    #[test]
    fn a_failed_content_is_not_retried_until_it_changes_or_a_reload() {
        let place = scratch("not-retried");
        folder(&place, "bad", ONE_PASS, &[("effect.frag", "FAIL\n")]);
        let mut host = host_with(&place);
        host.want("rules", ["bad".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        host.compile_pending(&mut compiler);
        assert_eq!(
            compiler.compiled.len(),
            1,
            "tried again with nothing changed"
        );
        host.reload();
        host.compile_pending(&mut compiler);
        assert_eq!(
            compiler.compiled.len(),
            2,
            "a reload clears the failures once"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **An empty host touches no GL**: nothing wanted, no compile, no
    /// delete, and `is_idle` says so, which is what `prepare` asks first.
    #[test]
    fn an_empty_host_touches_no_gl() {
        let place = scratch("empty");
        let mut host = host_with(&place);
        assert!(host.is_idle());
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        assert!(compiler.compiled.is_empty() && compiler.deleted.is_empty());
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A name dropped before it compiled asks for nothing**: its program
    /// is no longer asked for, so a host with nothing wanted is idle and
    /// `prepare` compiles nothing (Ruling 7, spec §8.4).
    #[test]
    fn a_name_dropped_before_it_compiled_asks_for_nothing() {
        let place = scratch("dropped-cold");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned()]);
        host.want("rules", []);
        assert!(
            host.is_idle(),
            "nothing is wanted, but a compile is still asked for"
        );
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        assert!(compiler.compiled.is_empty(), "{:?}", compiler.compiled);
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A name dropped before it compiled asks for nothing of its own**
    /// while another stays wanted: only the one still wanted is compiled.
    #[test]
    fn a_name_dropped_beside_one_kept_asks_for_nothing_of_its_own() {
        let place = scratch("dropped-beside-kept");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        folder(
            &place,
            "b",
            ONE_PASS,
            &[(
                "effect.frag",
                "vec4 sol_effect(vec2 uv) {\n  return sol_tex(uv) * 0.5;\n}\n",
            )],
        );
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned(), "b".to_owned()]);
        host.want("rules", ["a".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        assert_eq!(
            compiler.compiled.len(),
            1,
            "a name nobody wants was still compiled: {:?}",
            compiler.compiled
        );
        assert!(host.effect("a").is_some(), "the premise: a still runs");
        let _ = std::fs::remove_dir_all(place);
    }

    /// **An effect no longer wanted gives its program back** at the next
    /// compile, even with nothing else wanted, and the host is idle after
    /// it: programs nothing references are deleted between frames (Ruling 7).
    #[test]
    fn an_effect_no_longer_wanted_gives_its_program_back() {
        let place = scratch("given-back");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        assert!(
            compiler.deleted.is_empty(),
            "the premise: a's program is live"
        );
        host.want("rules", []);
        assert!(
            !host.is_idle(),
            "a program nothing references is still held"
        );
        host.compile_pending(&mut compiler);
        assert_eq!(compiler.deleted, vec![1], "a's program was not deleted");
        assert!(host.is_idle());
        let _ = std::fs::remove_dir_all(place);
    }

    /// A Lua error in a new version keeps the one that ran too, and a name
    /// nobody ships is a problem saying where it was looked for.
    #[test]
    fn a_lua_error_or_a_missing_folder_is_a_problem_and_nothing_else() {
        let place = scratch("lua-error");
        let dir = folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned(), "nowhere".to_owned()]);
        host.compile_pending(&mut Counting::default());
        assert!(
            host.problems()
                .iter()
                .any(|each| each.effect == "nowhere" && each.message.contains("no effect"))
        );
        let first = host.effect("a").expect("v1");
        std::fs::write(dir.join("effect.toml"), "api = = 2\n").expect("v2");
        host.reload();
        host.compile_pending(&mut Counting::default());
        assert!(std::rc::Rc::ptr_eq(
            &first,
            &host.effect("a").expect("still v1")
        ));
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A name no longer wanted takes its problems with it**, loaded or
    /// not: a name nobody ships, or one whose checks refused it on a cold
    /// start, is listed while it is wanted and not after.
    #[test]
    fn a_name_no_longer_wanted_takes_its_problems_with_it() {
        let place = scratch("unwanted-problems");
        folder(
            &place,
            "lint",
            ONE_PASS,
            &[(
                "effect.frag",
                "vec4 sol_effect(vec2 uv) {\n  return sol_tex(uv) * p_nothing;\n}\n",
            )],
        );
        let mut host = host_with(&place);
        host.want("rules", ["nowhere".to_owned(), "lint".to_owned()]);
        let named: std::collections::BTreeSet<String> = host
            .problems()
            .iter()
            .map(|each| each.effect.clone())
            .collect();
        assert_eq!(
            named,
            std::collections::BTreeSet::from(["lint".to_owned(), "nowhere".to_owned()]),
            "the premise"
        );
        host.want("rules", []);
        assert_eq!(host.problems(), &[], "a name nobody wants is still listed");
        let _ = std::fs::remove_dir_all(place);
    }

    /// **Every pane style's problems are cleared at once, in one change**:
    /// each effect named under the prefix and nothing else, with one bump of
    /// the generation the `problems` event is told by, and none when there
    /// was nothing to clear.
    #[test]
    fn clearing_by_prefix_is_one_change() {
        let place = scratch("prefixed-problems");
        let mut host = host_with(&place);
        for effect in ["style:a", "style:b", "rules"] {
            host.push_problem(super::Problem::error(
                effect,
                Path::new("effects.toml"),
                None,
                "wrong".to_owned(),
            ));
        }
        let before = host.problems_generation();
        host.clear_problems_prefixed("style:");
        let left: Vec<&str> = host
            .problems()
            .iter()
            .map(|each| each.effect.as_str())
            .collect();
        assert_eq!(left, ["rules"]);
        assert_eq!(host.problems_generation(), before + 1);
        host.clear_problems_prefixed("style:");
        assert_eq!(
            host.problems_generation(),
            before + 1,
            "nothing to clear is no change"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **Binding an effect that did not load is refused with why it did
    /// not**, at its own file and line, rather than as "not loaded".
    #[test]
    fn binding_an_effect_that_did_not_load_gives_its_own_problem() {
        let place = scratch("bind-unloaded");
        let dir = folder(
            &place,
            "lint",
            ONE_PASS,
            &[(
                "effect.frag",
                "vec4 sol_effect(vec2 uv) {\n  return sol_tex(uv) * p_nothing;\n}\n",
            )],
        );
        let mut host = host_with(&place);
        host.want("rules", ["lint".to_owned(), "nowhere".to_owned()]);
        let refused = host.bind("lint", &[]).expect_err("refused");
        assert_eq!(
            (refused.file, refused.line),
            (dir.join("effect.frag"), Some(2)),
            "{}",
            refused.message
        );
        let refused = host.bind("nowhere", &[]).expect_err("refused");
        assert!(refused.message.contains("looked in"), "{}", refused.message);
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A cold effect is current after the first compile** (spec C14): what
    /// `prepare` runs before it resolves a slot, so a wanted effect is never
    /// absent from the first frame for want of a compile (Ruling 7).
    #[test]
    fn a_cold_effect_is_ready_after_the_first_compile() {
        let place = scratch("warm");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned()]);
        assert!(
            !host.ready() && host.effect("a").is_none(),
            "the premise: cold and pending"
        );
        host.compile_pending(&mut Counting::default());
        assert!(host.ready());
        assert!(host.effect("a").is_some());
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A program asked for and not compiled yet looks pending**, a compiled
    /// one ready, a failed one failed: what `run::preflight` reads. A key
    /// nothing asked for is no program a later compile would bring, so it is
    /// a failure, not pending for ever.
    #[test]
    fn a_programs_lookup_tells_pending_from_failed() {
        use super::super::run::Lookup;
        let place = scratch("lookup");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        folder(
            &place,
            "bad",
            ONE_PASS,
            &[("effect.frag", "vec4 sol_effect(vec2 uv) {\n  FAIL\n}\n")],
        );
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned(), "bad".to_owned()]);
        let a = host.bind("a", &[]).expect("binds").plans[0].steps[0].key;
        let bad = host.bind("bad", &[]).expect("binds").plans[0].steps[0].key;
        assert!(matches!(host.lookup(a), Lookup::Pending));
        assert!(
            matches!(host.lookup(0), Lookup::Failed),
            "asked for by nothing"
        );
        host.compile_pending(&mut Counting::default());
        assert!(matches!(host.lookup(a), Lookup::Ready(_)));
        assert!(matches!(host.lookup(bad), Lookup::Failed));
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A used effect is loaded with its user**, as a `pixels` or a
    /// `fallback` effect is: named by a `use` in a stage list, or in what
    /// `stages(p)` gives at the defaults. Reading the stages at load refuses
    /// a stage that cannot be read, as a problem at its file, and the
    /// version with it.
    #[test]
    fn a_used_effect_is_loaded_with_its_user_and_a_broken_stage_is_refused() {
        let place = scratch("used");
        folder(
            &place,
            "listed",
            "api = 2\ninputs = [\"self\"]\n[[stages]]\nuse = \"plain\"\n",
            &[],
        );
        folder(
            &place,
            "called",
            "api = 2\ninputs = [\"self\"]\n[params]\nn = { default = 1, int = true }\n[[stages]]\nuse = \"other\"\nwhen = \"n == 1\"\n[[stages]]\nuse = \"never\"\nwhen = \"n ~= 1\"\n",
            &[],
        );
        folder(&place, "plain", ONE_PASS, &[("effect.frag", FRAG)]);
        folder(&place, "other", ONE_PASS, &[("effect.frag", FRAG)]);
        folder(
            &place,
            "broken",
            "api = 2\n[[stages]]\npass = \"a.frag\"\nscal = 0.5\n",
            &[],
        );
        let mut host = host_with(&place);
        host.want("rules", ["listed", "called", "broken"].map(str::to_owned));
        assert!(
            host.has_pending("plain") && host.has_pending("other"),
            "a used effect was not loaded: {:?}",
            host.problems()
        );
        assert!(
            !host
                .problems()
                .iter()
                .any(|problem| problem.effect == "never"),
            "only the defaults' stages are followed: {:?}",
            host.problems()
        );
        assert!(!host.has_pending("broken"), "a broken stage was loaded");
        assert!(
            host.problems()
                .iter()
                .any(|problem| problem.effect == "broken" && problem.message.contains("scal")),
            "{:?}",
            host.problems()
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A reload reads a changed effect once**: the closure is settled until
    /// nothing new is wanted, each name loaded at most once a settle.
    #[test]
    fn a_reload_loads_each_effect_once() {
        let place = scratch("load-once");
        let dir = folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned()]);
        host.compile_pending(&mut Counting::default());
        std::fs::write(
            dir.join("effect.frag"),
            "vec4 sol_effect(vec2 uv) { return vec4(1.0); }\n",
        )
        .expect("v2");
        let before = host.loads;
        host.reload();
        assert_eq!(
            host.loads - before,
            1,
            "a changed effect was loaded more than once by one reload"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// A geometry that draws the window where it is, and its `.vert`.
    pub(crate) const FLAT: &str = "api = 2\ngrid = [1, 1]\nmesh = \"flat.vert\"\n";
    pub(crate) const FLAT_VERT: &str = "vec2 sol_mesh(vec2 uv) { return sol_at(sol_from, uv); }\n";

    /// A folder `name` in `place` holding [`FLAT`].
    pub(crate) fn flat(place: &Path, name: &str) -> PathBuf {
        folder(place, name, FLAT, &[("flat.vert", FLAT_VERT)])
    }

    /// **A geometry runs once its mesh compiled and rests**: its `.vert` is
    /// a program like a frag, its version waits for it, and once it compiled
    /// the checks at rest run it, on every axis and in every direction, over
    /// the window and a part of it, and at progress 1.
    #[test]
    fn a_geometry_runs_once_its_mesh_compiled_and_rests() {
        let place = scratch("mesh-compiles");
        flat(&place, "flat");
        let mut host = host_with(&place);
        host.add_wanted("present", ["flat".to_owned()]);
        assert!(host.has_pending("flat"), "a geometry waits for its mesh");
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        assert!(host.id("flat").is_some() && !host.has_pending("flat"));
        assert_eq!(
            compiler.ran,
            4 * 3 * 3,
            "four axes, three directions, three runs each"
        );
        let mesh = host
            .effect("flat")
            .and_then(|loaded| loaded.mesh.clone())
            .expect("a mesh");
        assert!(host.program(mesh.key).is_some(), "the mesh program is held");
        assert!(host.ready());
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A geometry that moves the window at rest is a problem at its
    /// `.vert`**, once its program compiled, and no version at all.
    #[test]
    fn a_geometry_that_moves_the_window_at_rest_is_a_problem_at_its_vert() {
        let fixtures = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/effects"
        ));
        let mut host: super::Host<u32> = super::Host::new(Library::with(None, fixtures.to_owned()));
        host.want("present", ["mover".to_owned()]);
        host.compile_pending(&mut Counting::default());
        assert!(
            host.effect("mover").is_none(),
            "a version that moves at rest runs"
        );
        let problem = host
            .problems()
            .iter()
            .find(|each| each.effect == "mover")
            .expect("a problem");
        assert!(problem.message.contains("progress 0"), "{problem:?}");
        assert!(problem.file.ends_with("mover/mover.vert"), "{problem:?}");
    }

    /// **An old `effect.lua` is skipped and named**: a folder of the user's
    /// still in Lua gives way to the shipped one of its name, and is named
    /// as needing an `effect.toml`; with no shipped one, it is the error.
    #[test]
    fn an_old_effect_lua_is_skipped_and_named() {
        let (user, shipped) = (scratch("user-old-lua"), scratch("shipped-old-lua"));
        let theirs = folder(&shipped, "blur", ONE_PASS, &[("effect.frag", FRAG)]);
        for name in ["blur", "mine"] {
            std::fs::create_dir_all(user.join(name)).expect("a folder");
            std::fs::write(user.join(name).join("effect.lua"), "return { api = 1 }")
                .expect("an old effect.lua");
        }
        let library = Library::with(Some(user.clone()), shipped.clone());
        assert_eq!(library.resolve("blur"), Some(theirs));
        let mut host: super::Host<u32> = super::Host::new(library);
        host.want("rules", ["blur".to_owned(), "mine".to_owned()]);
        let about = |name: &str| {
            host.problems()
                .iter()
                .find(|each| each.effect == name)
                .map(|each| {
                    (
                        each.severity,
                        each.file.ends_with(format!("{name}/effect.lua")),
                    )
                })
        };
        assert_eq!(
            about("blur"),
            Some((solium_effects::spec::Severity::Warning, true)),
            "{:?}",
            host.problems()
        );
        assert_eq!(
            about("mine"),
            Some((solium_effects::spec::Severity::Error, true)),
            "{:?}",
            host.problems()
        );
        assert!(
            host.problems()
                .iter()
                .all(|each| each.message.contains("effect.toml"))
        );
        assert!(
            host.latest("blur").is_some(),
            "the shipped blur still draws"
        );
        let _ = (
            std::fs::remove_dir_all(&user),
            std::fs::remove_dir_all(&shipped),
        );
    }

    /// **`present`'s names accumulate until a reload**: a second genie
    /// naming another effect does not drop the first's mid-flight.
    #[test]
    fn present_wants_accumulate_until_a_reload() {
        let place = scratch("present-wants");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        folder(&place, "b", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.add_wanted("present", ["a".to_owned()]);
        host.add_wanted("present", ["b".to_owned()]);
        assert!(
            host.has_pending("a") && host.has_pending("b"),
            "the second genie dropped the first's effect"
        );
        host.push_problem(super::Problem::error(
            "present:a",
            Path::new("a"),
            None,
            "sol.present: too many params".to_owned(),
        ));
        host.reload();
        assert!(
            !host.has_pending("a") && host.effect("a").is_none(),
            "a reload keeps sol.present's names"
        );
        assert!(
            host.problems()
                .iter()
                .all(|each| each.effect != "present:a"),
            "a reload keeps what binding a present said: {:?}",
            host.problems()
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A reload keeps what a live present names**: of two names presents
    /// wanted, the one a geometry under way still names stays, with its id
    /// while its folder is unchanged, and the other goes; once that folder
    /// changes, a reload gives it a new version, and the old id answers
    /// nothing.
    #[test]
    fn a_reload_keeps_what_a_live_present_names() {
        let place = scratch("present-live");
        flat(&place, "a");
        flat(&place, "b");
        let mut host = host_with(&place);
        host.add_wanted("present", ["a".to_owned(), "b".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        let id = host
            .id("a")
            .expect("a geometry is current once its mesh compiled");
        assert_eq!(host.name_of(id), Some("a"));
        host.reload_keeping(["a".to_owned()]);
        assert_eq!(
            host.id("a"),
            Some(id),
            "an unchanged folder a present names lost its id"
        );
        assert!(host.effect("b").is_none(), "a name nothing draws was kept");
        std::fs::write(place.join("a/effect.toml"), format!("{FLAT}# edited\n")).expect("edited");
        host.reload_keeping(["a".to_owned()]);
        host.compile_pending(&mut compiler);
        assert!(
            host.id("a").is_some_and(|now| now != id) && host.by_id(id).is_none(),
            "a changed folder kept the version a present began with"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A log numbered across the strings is mapped back** (Ruling 6): a
    /// driver that ignored `#line` reports string 0 at the prelude's length
    /// plus the user's line; a line inside the prelude is the engine's.
    #[test]
    fn a_log_numbered_across_the_strings_is_mapped_back() {
        let spec = solium_effects::spec::EffectSpec {
            api: 1,
            frag: Some("effect.frag".to_owned()),
            ..Default::default()
        };
        let sources = solium_effects::glsl::assemble(
            &default_signature(&spec, solium_effects::glsl::Host::Pass),
            FRAG,
        );
        let prelude = sources.prelude.lines().count();
        let frag = Path::new("/x/a/effect.frag");
        let found = super::log_problems(
            "a",
            frag,
            &sources,
            &format!("0:{}(5): error: `x' undeclared", prelude + 2),
            0,
        );
        assert_eq!(found[0].line, Some(2), "{found:?}");
        assert!(!found[0].message.contains("Solium bug"), "{found:?}");
        let engine = super::log_problems("a", frag, &sources, "0:3(1): error: y", 0);
        assert!(engine[0].message.contains("Solium bug"), "{engine:?}");
    }

    /// **A replaced version gives its program back**: once the new one
    /// swaps in, the program only the old one needed is deleted between
    /// frames (Ruling 7).
    #[test]
    fn a_replaced_version_gives_its_program_back() {
        let place = scratch("replaced");
        let dir = folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        std::fs::write(
            dir.join("effect.frag"),
            "vec4 sol_effect(vec2 uv) { return vec4(1.0); }\n",
        )
        .expect("v2");
        host.reload();
        host.compile_pending(&mut compiler);
        assert_eq!(compiler.compiled.len(), 2, "the premise: v2 compiled");
        assert_eq!(compiler.deleted, vec![1], "v1's program was kept");
        let _ = std::fs::remove_dir_all(place);
    }

    /// **An effect changed under its user gives its old program back**: a
    /// reload that changes only the folder of an effect others splice in,
    /// through a `use` (at any depth) or a `fallback`, binds those others
    /// again, so each holds the new version's program and the old one is
    /// deleted between frames (Ruling 7).
    #[test]
    fn an_effect_changed_under_its_user_gives_its_old_program_back() {
        let place = scratch("changed-under");
        folder(
            &place,
            "outer",
            "api = 2\ninputs = [\"self\"]\n[[stages]]\nuse = \"user\"\n",
            &[],
        );
        folder(
            &place,
            "user",
            "api = 2\ninputs = [\"self\"]\n[[stages]]\nuse = \"plain\"\n",
            &[],
        );
        folder(
            &place,
            "rich",
            "api = 2\ninputs = [\"self\"]\nfrag = \"rich.frag\"\nfallback = [\"plain\"]\n",
            &[(
                "rich.frag",
                "vec4 sol_effect(vec2 uv) { return sol_tex(uv).bgra; }\n",
            )],
        );
        let plain = folder(&place, "plain", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["outer".to_owned(), "rich".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        let old = host.holds("plain");
        assert_eq!(old.len(), 1, "the premise: plain runs");
        assert!(
            host.holds("outer") == old && host.holds("user") == old,
            "the premise: its users hold plain's program"
        );
        assert!(host.holds("rich").contains(&old[0]));
        std::fs::write(
            plain.join("effect.frag"),
            "vec4 sol_effect(vec2 uv) { return vec4(1.0); }\n",
        )
        .expect("v2");
        host.reload();
        host.compile_pending(&mut compiler);
        let new = host.holds("plain");
        assert!(new.len() == 1 && new != old, "the premise: plain's v2 runs");
        assert_eq!(host.holds("user"), new, "a use still holds plain's v1");
        assert_eq!(
            host.holds("outer"),
            new,
            "a use of a use still holds plain's v1"
        );
        let rich = host.holds("rich");
        assert!(
            rich.contains(&new[0]) && !rich.contains(&old[0]),
            "a fallback still holds plain's v1: {rich:?}"
        );
        let v1 = compiler
            .compiled
            .iter()
            .position(|key| *key == old[0])
            .expect("plain's v1 compiled");
        assert_eq!(
            compiler.deleted,
            vec![u32::try_from(v1).expect("a short list") + 1],
            "plain's v1 program was kept"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A driver that numbers the user's file from 0 is calibrated once**
    /// (Ruling 6; NVIDIA does, wirecheck case 12a): its log's line is one
    /// lower than the user's, the host asks the compiler's line rule once,
    /// and not before a compile fails, and every problem is at its own line.
    #[test]
    fn a_driver_numbering_from_0_after_line_is_calibrated_once() {
        let place = scratch("shifted");
        folder(&place, "good", ONE_PASS, &[("effect.frag", FRAG)]);
        let two = "vec4 sol_effect(vec2 uv) {\n  FAIL\n}\n";
        let three = "vec4 sol_effect(vec2 uv) {\n  vec4 c = vec4(0.0);\n  FAIL\n}\n";
        folder(&place, "a", ONE_PASS, &[("effect.frag", two)]);
        folder(&place, "b", ONE_PASS, &[("effect.frag", three)]);
        let mut host = host_with(&place);
        let mut compiler = Counting {
            shift: 1,
            ..Counting::default()
        };
        host.want("rules", ["good".to_owned()]);
        host.compile_pending(&mut compiler);
        assert_eq!(compiler.probed, 0, "asked with nothing failed");
        host.want("rules", ["good".to_owned(), "a".to_owned(), "b".to_owned()]);
        host.compile_pending(&mut compiler);
        let line = |name: &str| {
            host.problems()
                .iter()
                .find(|each| each.effect == name)
                .and_then(|each| each.line)
        };
        assert_eq!((line("a"), line("b")), (Some(2), Some(3)));
        assert_eq!(compiler.probed, 1, "the driver's rule is asked once");
        let _ = std::fs::remove_dir_all(place);
    }

    /// An id outlives nothing: a new version is a new generation, and the
    /// old id resolves to nothing, as an unresolved anchor does.
    #[test]
    fn a_new_version_is_a_new_generation() {
        let place = scratch("generation");
        let dir = folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned()]);
        host.compile_pending(&mut Counting::default());
        let old = host.id("a").expect("an id");
        std::fs::write(
            dir.join("effect.frag"),
            "vec4 sol_effect(vec2 uv) { return vec4(1.0); }\n",
        )
        .expect("v2");
        host.reload();
        host.compile_pending(&mut Counting::default());
        assert!(host.by_id(old).is_none());
        assert!(host.id("a").is_some_and(|new| new != old));
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A configuration error is put where it is**: the first
    /// `<file>.lua:<line>:` in the error names the file and the line, a path
    /// Lua cut short with `...` included, and an error naming none is the
    /// configuration's, with no line.
    #[test]
    fn a_config_problem_is_at_the_first_lua_file_and_line_in_the_error() {
        let problem = super::config_problem(
            "running the configuration: syntax error: /home/u/.config/solium/init.lua:6: \
             syntax error near 'is'",
        );
        assert_eq!(
            (
                problem.effect.as_str(),
                problem.file.as_path(),
                problem.line,
                problem.message.as_str()
            ),
            (
                "config",
                Path::new("/home/u/.config/solium/init.lua"),
                Some(6),
                "syntax error near 'is'"
            )
        );
        let module = super::config_problem(
            "running the configuration: runtime error: ...ong/way/down/solium/lua/tiling.lua:12: \
             attempt to index a nil value\nstack traceback:\n\t[C]: in ?",
        );
        assert_eq!(
            (module.file.as_path(), module.line, module.message.as_str()),
            (
                Path::new("...ong/way/down/solium/lua/tiling.lua"),
                Some(12),
                "attempt to index a nil value"
            )
        );
        let nowhere = super::config_problem("reading /x/init.lua: No such file or directory");
        assert_eq!(
            (
                nowhere.file.as_path(),
                nowhere.line,
                nowhere.message.as_str()
            ),
            (
                Path::new("init.lua"),
                None,
                "reading /x/init.lua: No such file or directory"
            )
        );
    }

    /// **A stage asking for `rgba16f` where it is missing takes the
    /// fallback**: the configured plan is dropped at load and the first rung
    /// needing only `rgba8` comes first.
    #[test]
    fn a_stage_asking_for_rgba16f_where_it_is_missing_takes_the_fallback() {
        let place = scratch("formats");
        let frag = "vec4 sol_effect(vec2 uv) { return sol_tex(uv); }\n";
        folder(
            &place,
            "fine",
            "api = 2\ninputs = [\"self\"]\nfallback = [{ field = 0 }]\n[params]\nfield = { default = 1, int = true }\n[[stages]]\npass = \"a.frag\"\nformat = \"rgba16f\"\nwhen = \"field == 1\"\n[[stages]]\npass = \"a.frag\"\nwhen = \"field ~= 1\"\n",
            &[("a.frag", frag)],
        );
        let mut host = host_with(&place);
        host.want("rules", ["fine".to_owned()]);
        assert_eq!(
            host.bind("fine", &[]).expect("binds").plans.len(),
            2,
            "formats not probed yet are unknown, not missing: every rung is kept"
        );
        assert!(
            host.set_formats(crate::pool::Formats { rgba16f: false }),
            "the first answer changes what is known"
        );
        let bound = host.bind("fine", &[]).expect("binds");
        assert_eq!(bound.plans.len(), 1, "the rgba16f plan was dropped");
        assert_eq!(
            bound.plans[0].steps[0].format,
            solium_effects::stage::Format::Rgba8
        );
        assert!(
            !host.set_formats(crate::pool::Formats { rgba16f: false }),
            "the same answer again asks for no rebind"
        );
        assert!(host.set_formats(crate::pool::Formats { rgba16f: true }));
        assert_eq!(host.bind("fine", &[]).expect("binds").plans.len(), 2);
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A fallback naming another effect binds it at load**, and its `use`
    /// closure with it.
    #[test]
    fn a_fallback_naming_another_effect_binds_it_at_load() {
        let place = scratch("fallback-effect");
        let frag = "vec4 sol_effect(vec2 uv) { return sol_tex(uv); }\n";
        folder(
            &place,
            "rich",
            "api = 2\ninputs = [\"self\"]\nfallback = [\"plain\"]\n[[stages]]\nuse = \"plain\"\n",
            &[],
        );
        folder(
            &place,
            "plain",
            "api = 2\ninputs = [\"self\"]\nfrag = \"a.frag\"\n",
            &[("a.frag", frag)],
        );
        let mut host = host_with(&place);
        host.want("rules", ["rich".to_owned()]);
        let bound = host.bind("rich", &[]).expect("binds");
        assert_eq!(bound.plans.len(), 2);
        assert!(
            host.effect("plain").is_some() || host.has_pending("plain"),
            "loaded with its user"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A many-pass effect swaps in only once every step compiled**, each
    /// step's program asked for at load: one `.frag` of two failing keeps the
    /// effect absent and names that file at its line, and a stage's `.frag`
    /// that fails its lints refuses the version at load, asking for nothing.
    #[test]
    fn a_stage_effect_swaps_in_only_once_every_step_compiled() {
        let place = scratch("every-step");
        let stages = "api = 2\ninputs = [\"self\"]\n[[stages]]\npass = \"a.frag\"\nscale = 0.5\n[[stages]]\npass = \"b.frag\"\nscale = 2\n";
        let failing = "vec4 sol_effect(vec2 uv) {\n  FAIL\n}\n";
        let linted = "vec4 sol_effect(vec2 uv) {\n  return sol_tex(uv) * p_nothing;\n}\n";
        let lone = "vec4 sol_effect(vec2 uv) {\n  return sol_tex(uv).bgra;\n}\n";
        folder(
            &place,
            "two",
            stages,
            &[("a.frag", FRAG), ("b.frag", failing)],
        );
        folder(
            &place,
            "linted",
            stages,
            &[("a.frag", lone), ("b.frag", linted)],
        );
        let mut host = host_with(&place);
        host.want("rules", ["two".to_owned(), "linted".to_owned()]);
        assert!(
            !host.has_pending("linted"),
            "a stage's lint error was loaded"
        );
        let at = |effect: &str, file: &str, problems: &[super::Problem]| {
            problems.iter().any(|problem| {
                problem.effect == effect && problem.file.ends_with(file) && problem.line == Some(2)
            })
        };
        assert!(
            at("linted", "linted/b.frag", host.problems()),
            "{:?}",
            host.problems()
        );
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        assert_eq!(
            compiler.compiled.len(),
            2,
            "each of two's steps asked for, and nothing of the refused version"
        );
        assert!(
            host.effect("two").is_none(),
            "swapped in with a step that did not compile"
        );
        assert!(
            at("two", "two/b.frag", host.problems()),
            "{:?}",
            host.problems()
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A reload whose stage fails its lints keeps the one that ran**: the
    /// new version is refused at load, at the `.frag`'s line, and the old
    /// one still runs.
    #[test]
    fn a_reload_whose_stage_fails_its_lints_keeps_the_one_that_ran() {
        let place = scratch("stage-lint-reload");
        let dir = folder(
            &place,
            "a",
            "api = 2\ninputs = [\"self\"]\n[[stages]]\npass = \"a.frag\"\nscale = 0.5\n",
            &[("a.frag", FRAG)],
        );
        let mut host = host_with(&place);
        host.want("rules", ["a".to_owned()]);
        let mut compiler = Counting::default();
        host.compile_pending(&mut compiler);
        let first = host.effect("a").expect("v1");
        std::fs::write(
            dir.join("a.frag"),
            "vec4 sol_effect(vec2 uv) {\n  return sol_tex(uv) * p_nothing;\n}\n",
        )
        .expect("v2");
        host.reload();
        assert!(!host.has_pending("a"), "a stage's lint error was loaded");
        host.compile_pending(&mut compiler);
        assert!(
            std::rc::Rc::ptr_eq(&first, &host.effect("a").expect("still v1")),
            "the refused v2 replaced v1"
        );
        assert!(
            host.problems()
                .iter()
                .any(|each| each.file == dir.join("a.frag") && each.line == Some(2)),
            "{:?}",
            host.problems()
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A broken `.frag` two effects bind is named once**: an effect using
    /// another reads its steps at bind, and both refuse at the one line.
    #[test]
    fn a_broken_frag_two_effects_bind_is_named_once() {
        let place = scratch("named-once");
        let broken = "vec4 sol_effect(vec2 uv) {\n  return sol_tex(uv) * p_nothing;\n}\n";
        folder(
            &place,
            "user",
            "api = 2\ninputs = [\"self\"]\n[[stages]]\nuse = \"plain\"\n",
            &[],
        );
        folder(&place, "plain", ONE_PASS, &[("effect.frag", broken)]);
        let mut host = host_with(&place);
        host.want("rules", ["user".to_owned()]);
        let named: Vec<_> = host
            .problems()
            .iter()
            .filter(|problem| problem.file.ends_with("plain/effect.frag"))
            .collect();
        assert_eq!(named.len(), 1, "{:?}", host.problems());
        assert!(!host.has_pending("user") && !host.has_pending("plain"));
        let _ = std::fs::remove_dir_all(place);
    }

    /// **The formats are probed once, and only while something is wanted**:
    /// `prepare` asks this before it makes a 1×1 target of each format, so a
    /// desktop with no effect configured never touches GL for it.
    #[test]
    fn the_formats_are_probed_once_and_only_while_something_is_wanted() {
        let place = scratch("probe-once");
        folder(&place, "a", ONE_PASS, &[("effect.frag", FRAG)]);
        let mut host = host_with(&place);
        assert!(!host.wants_formats(), "probed with nothing wanted");
        host.want("rules", ["a".to_owned()]);
        assert!(host.wants_formats());
        assert!(host.set_formats(crate::pool::Formats { rgba16f: true }));
        assert_eq!(host.formats(), Some(crate::pool::Formats { rgba16f: true }));
        assert!(!host.wants_formats(), "probed twice");
        let _ = std::fs::remove_dir_all(place);
    }

    fn shipped() -> PathBuf {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/effects")).to_path_buf()
    }

    /// **The shipped blur loads and binds**: six steps at its defaults (three
    /// down, three up), its rungs four and two, its reach 48 px.
    #[test]
    fn the_shipped_blur_loads_and_binds_at_every_rung() {
        let mut host: super::Host<u32> = super::Host::new(Library::with(None, shipped()));
        host.want("rules", ["blur".to_owned()]);
        let bound = host.bind("blur", &[]).expect("binds");
        let steps: Vec<usize> = bound.plans.iter().map(|plan| plan.steps.len()).collect();
        assert_eq!(steps, [6, 4, 2]);
        assert!((bound.reach - 48.0).abs() < f64::EPSILON, "{}", bound.reach);
        assert!(
            bound.plans[0].reads.backdrop,
            "its input is the backdrop, rebound by a rule's source"
        );
    }

    /// **The shipped glass loads and binds, and checks its params**: at its
    /// defaults the shipped blur's six steps, which read only the backdrop
    /// and so are shared per monitor, then its refract pass, the part's own;
    /// it reads the backdrop, 49 px around the part. A
    /// value out of range is clamped with a warning, a param it does not have
    /// is refused with the one meant, and `soften_passes = 0` is clear glass:
    /// one pass, reaching 1 px.
    #[test]
    fn the_shipped_glass_loads_binds_and_checks_its_params() {
        use solium_effects::spec::{Severity, Value};
        let mut host: super::Host<u32> = super::Host::new(Library::with(None, shipped()));
        host.want("rules", ["glass".to_owned()]);
        assert_eq!(
            per_part_of(&mut host, "glass"),
            [false, false, false, false, false, false, true]
        );
        let bound = host.bind("glass", &[]).expect("binds at its defaults");
        assert!((bound.reach - 49.0).abs() < f64::EPSILON, "{}", bound.reach);
        assert!(bound.plans[0].reads.backdrop, "{:?}", bound.plans[0].reads);
        assert!(bound.warnings.is_empty(), "{:?}", bound.warnings);

        let clamped = host
            .bind("glass", &[("zoom".to_owned(), Value::Number(2.0))])
            .expect("clamped, not refused");
        assert!(
            clamped
                .params
                .contains(&("zoom".to_owned(), Value::Number(0.9))),
            "{:?}",
            clamped.params
        );
        assert_eq!(clamped.warnings.len(), 1, "{:?}", clamped.warnings);
        assert_eq!(clamped.warnings[0].severity, Severity::Warning);

        let refused = host
            .bind("glass", &[("zom".to_owned(), Value::Number(0.2))])
            .expect_err("a typo");
        assert_eq!(refused.severity, Severity::Error);
        assert!(refused.message.contains("`zoom`"), "{refused:?}");

        let clear = host
            .bind("glass", &[("soften_passes".to_owned(), Value::Int(0))])
            .expect("clear glass binds");
        assert_eq!(clear.plans[0].steps.len(), 1, "no blur: one pass");
        assert!((clear.reach - 1.0).abs() < f64::EPSILON, "{}", clear.reach);
    }

    /// **The shipped `shade` loads, binds and checks its params**: one pass
    /// reading only the part's shape, so a rule of it is T0 and runs once
    /// per size; nothing read past the part; a param out of range clamped
    /// with a warning, and one it does not have refused with the one meant.
    #[test]
    fn the_shipped_shade_loads_binds_and_checks_its_params() {
        use crate::effect::rules::{Tier, tier};
        use solium_effects::spec::{Severity, Value};
        let mut host: super::Host<u32> = super::Host::new(Library::with(None, shipped()));
        host.want("rules", ["shade".to_owned()]);
        let bound = host.bind("shade", &[]).expect("binds at its defaults");
        let plan = &bound.plans[0];
        assert_eq!(plan.steps.len(), 1, "one pass");
        assert!(plan.reads.shape, "{:?}", plan.reads);
        assert!(!plan.reads.backdrop, "{:?}", plan.reads);
        assert_eq!(tier(plan.reads, None), Tier::Generated, "{:?}", plan.reads);
        assert!(bound.reach.abs() < f64::EPSILON, "{}", bound.reach);
        assert!(bound.warnings.is_empty(), "{:?}", bound.warnings);

        let clamped = host
            .bind("shade", &[("strength".to_owned(), Value::Number(3.0))])
            .expect("clamped, not refused");
        assert!(
            clamped
                .params
                .contains(&("strength".to_owned(), Value::Number(1.0))),
            "{:?}",
            clamped.params
        );
        assert_eq!(clamped.warnings.len(), 1, "{:?}", clamped.warnings);
        assert_eq!(clamped.warnings[0].severity, Severity::Warning);

        let refused = host
            .bind("shade", &[("widht".to_owned(), Value::Number(6.0))])
            .expect_err("a typo");
        assert_eq!(refused.severity, Severity::Error);
        assert!(refused.message.contains("`width`"), "{refused:?}");
    }

    /// **A user's `blur` folder shadows the shipped one**, which is there to
    /// be shadowed.
    #[test]
    fn a_users_blur_folder_shadows_the_shipped_one() {
        assert_eq!(
            Library::with(None, shipped()).resolve("blur"),
            Some(shipped().join("blur")),
            "no shipped blur to shadow"
        );
        let user = scratch("user-blur");
        let mine = folder(
            &user,
            "blur",
            "api = 2\ninputs = [\"backdrop\"]\nfrag = \"effect.frag\"\n",
            &[(
                "effect.frag",
                "vec4 sol_effect(vec2 uv) { return sol_tex(uv); }\n",
            )],
        );
        assert_eq!(
            Library::with(Some(user.clone()), shipped()).resolve("blur"),
            Some(mine)
        );
        let _ = std::fs::remove_dir_all(user);
    }

    /// Each step's `per_part` in `name`'s configured plan, bound by `host`.
    fn per_part_of(host: &mut super::Host<u32>, name: &str) -> Vec<bool> {
        host.bind(name, &[]).expect("binds").plans[0]
            .steps
            .iter()
            .map(|step| step.per_part)
            .collect()
    }

    /// **A bound step knows whether it reads a per-part name** (Ruling F30):
    /// `tint-shape`'s one pass reads `sol_shape`, so it is the part's own;
    /// none of `kawase`'s is, nor of `blur-tint`'s (kawase, then tint); and
    /// a pass its stage marks `per_part = true` is, whatever it reads.
    #[test]
    fn a_bound_step_knows_whether_it_reads_a_per_part_name() {
        let fixtures = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/effects"
        ));
        let mut host: super::Host<u32> = super::Host::new(Library::with(None, fixtures.to_owned()));
        host.want(
            "rules",
            [
                "tint-shape".to_owned(),
                "kawase".to_owned(),
                "blur-tint".to_owned(),
            ],
        );
        assert_eq!(per_part_of(&mut host, "tint-shape"), [true]);
        assert_eq!(per_part_of(&mut host, "kawase"), [false; 6]);
        assert_eq!(per_part_of(&mut host, "blur-tint"), [false; 7]);
        let place = scratch("marked-per-part");
        folder(
            &place,
            "marked",
            "api = 2\ninputs = [\"backdrop\"]\n[[stages]]\npass = \"effect.frag\"\nper_part = true\n",
            &[("effect.frag", FRAG)],
        );
        let mut host = host_with(&place);
        host.want("rules", ["marked".to_owned()]);
        assert_eq!(
            per_part_of(&mut host, "marked"),
            [true],
            "marked, reading no per-part name"
        );
        let _ = std::fs::remove_dir_all(place);
    }

    /// **A bound `blur-tint` splits after its blur** (Ruling F30): kawase's
    /// six passes are the memo, and the tint, the size of what it reads,
    /// is the suffix reading the last of them as `memo:5`; with
    /// `Split::Longest` the tint joins the memo and the suffix is empty.
    #[test]
    fn a_bound_blur_then_tint_splits_after_its_blur() {
        use solium_effects::stage::{Feed, Split, memo_name, split_memo};
        let fixtures = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/effects"
        ));
        let mut host: super::Host<u32> = super::Host::new(Library::with(None, fixtures.to_owned()));
        host.want("rules", ["blur-tint".to_owned()]);
        let bound = host.bind("blur-tint", &[]).expect("binds");
        let memo = split_memo(&bound.plans[0], Split::Resize);
        assert_eq!(memo.prefix.as_ref().map(|p| p.steps.len()), Some(6));
        let tint: Vec<(&str, &Feed)> = memo
            .suffix
            .steps
            .iter()
            .map(|step| (step.effect.as_str(), &step.first))
            .collect();
        assert_eq!(tint, [("tint", &Feed::Input(memo_name(5)))]);
        let longest = split_memo(&bound.plans[0], Split::Longest);
        assert_eq!(longest.prefix.map(|p| p.steps.len()), Some(7));
        assert!(longest.suffix.steps.is_empty());
    }
}
