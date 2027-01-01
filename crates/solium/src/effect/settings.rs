//! The engine's own numbers and policies, each a key under `effects` with
//! today's value as its default (Ruling 28): how many params an effect may
//! pack, and what a `present` geometry draws when it cannot be drawn.
//! `tests::the_engines_keys_read_with_their_defaults_and_bounds`.

use crate::script::{Doc, DocTable};

/// What `effects` reads: an unknown key is refused by name, so a typo
/// never means "the default". FX3's Task 43 adds `xray` and `memo`
/// ([`OWN_TABLES`]).
/// `tests::the_engines_keys_read_with_their_defaults_and_bounds`.
pub(crate) const KEYS: &[&str] = &[
    "rules",
    "client_blur",
    "limits",
    "present",
    "xray",
    "memo",
    "motion_hz",
    "load",
    "on",
    "perspective",
    "depth",
    "detail",
    "bend",
];

/// Everything under `effects` that is not a rule or a transition.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    pub(crate) limits: Limits,
    pub(crate) present: Present,
    /// `effects.load`: folders loaded with the configuration, before anything
    /// plays them -- what a configuration's presents will name, which nothing
    /// else names up front (#300).
    /// `tests::effects_load_is_a_list_of_names`.
    pub(crate) load: Vec<String>,
    /// `effects.xray` (Ruling F29): what T2 effects read as the backdrop.
    /// `script::tests::sol_effects_reads_xray_and_memo`.
    pub(crate) xray: crate::effect::xray::XrayConfig,
    /// `effects.memo` (Ruling F30): how far a memo's prefix runs, how long
    /// an unwanted one is kept and what they may hold.
    /// `script::tests::sol_effects_reads_xray_and_memo`.
    pub(crate) memo: crate::effect::memo::MemoConfig,
    /// `effects.motion_hz` (amended 2026-10-15, the 260 Hz TTY trace; 0 by
    /// default since 2026-10-16): how many times a second, at most, an
    /// effect's steps for a part run again while only the part's place or
    /// size moves them, a T0 chain's on its size and a T2 suffix's on its
    /// place and size; 0 on every pass.
    /// `render::run_slots`, `render::run_t2`,
    /// `effect::store::tests::a_moving_parts_suffix_runs_at_most_motion_hz_times_a_second`,
    /// `effect::store::tests::a_resized_parts_t0_chain_runs_at_most_motion_hz_times_a_second`.
    pub(crate) motion_hz: f64,
    /// `effects.client_blur` (#78): what is drawn behind a surface whose
    /// client asked for a blur with `ext-background-effect`, a link or a
    /// chain as a rule's `effect` takes it; `None` is `false`, which leaves
    /// such a surface to your own rules. [`Settings::expansion`] makes it
    /// the rules it stands for.
    /// `tests::client_blur_is_a_chain_true_or_false_and_expands_to_its_rules`.
    pub(crate) client_blur: Option<Doc>,
    /// `effects.on` (#197): what the compositor plays on a window as it
    /// opens, closes, moves and changes size; nothing unless it says.
    /// `tests::on_and_perspective_are_read_and_refused_at_their_keys`.
    pub(crate) on: crate::effect::transitions::Transitions,
    /// `effects.perspective`: how far from a window the viewer is, logical
    /// pixels, where a mesh gives its points a depth.
    /// `tests::on_and_perspective_are_read_and_refused_at_their_keys`.
    pub(crate) perspective: f64,
    /// `effects.depth`: whether what shares a scene in three dimensions
    /// covers each other pixel by pixel, and by how many samples of each;
    /// `None` is `false`.
    /// `tests::depth_is_true_false_or_its_samples`.
    pub(crate) depth: Option<u8>,
    /// `effects.detail`: whether a window in three dimensions is captured at
    /// the size it is seen at, and up to how many times its own, which its
    /// application is asked for.
    /// `tests::detail_is_true_false_or_the_most_it_asks_for`.
    pub(crate) detail: Option<f64>,
    /// `effects.bend`: what stands bent. Empty is `false`.
    /// `effect::bend::tests::an_entry_gives_its_part_its_spring_and_what_moves_its_params`.
    pub(crate) bend: crate::effect::bend::Bends,
}

/// How many samples of a pixel a scene with depth is drawn with unless it
/// says: what smooths the line where two windows cross.
const SAMPLES: u8 = 4;

/// `effects.detail`: `false`, `true`, or `{ most = 1 to 4 }`.
fn detail(options: &Doc) -> Result<Option<f64>, String> {
    const SHAPE: &str = "`effects.detail` is true, false or { most = 1 to 4 }";
    match options.field("detail") {
        None | Some(Doc::Bool(false)) => Ok(None),
        Some(Doc::Bool(true)) => Ok(Some(1.0)),
        Some(tree @ Doc::Table(_)) => {
            known(tree, ".detail", &["most"])?;
            bounded(tree, "most", 1.0, 1.0, 4.0).map(Some)
        }
        Some(_) => Err(SHAPE.to_owned()),
    }
}

/// `effects.depth`: `false`, `true`, or `{ samples = 1, 2, 4 or 8 }`.
fn depth(options: &Doc) -> Result<Option<u8>, String> {
    const SHAPE: &str = "`effects.depth` is true, false or { samples = 1, 2, 4 or 8 }";
    match options.field("depth") {
        None | Some(Doc::Bool(false)) => Ok(None),
        Some(Doc::Bool(true)) => Ok(Some(SAMPLES)),
        Some(tree @ Doc::Table(_)) => {
            known(tree, ".depth", &["samples"])?;
            match tree.field("samples") {
                None => Ok(Some(SAMPLES)),
                Some(samples) => [1_u8, 2, 4, 8]
                    .into_iter()
                    .find(|each| match samples {
                        Doc::Int(int) => *int == i64::from(*each),
                        Doc::Num(number) => (number - f64::from(*each)).abs() < f64::EPSILON,
                        _ => false,
                    })
                    .map(Some)
                    .ok_or_else(|| SHAPE.to_owned()),
            }
        }
        Some(_) => Err(SHAPE.to_owned()),
    }
}

/// What `effects.client_blur` is when nothing says: the shipped `blur`.
fn client_blur_default() -> Option<Doc> {
    Some(Doc::Text("blur".to_owned()))
}

impl Settings {
    /// The rules `effects.client_blur` expands to (#78), ahead of your own so
    /// a rule of yours for the same part and slot wins: behind every layer
    /// surface and every window's client whose client asked for a blur
    /// (`blur_region = true`), cut to the region it asked for
    /// (`mask = "region"`). None for `false`.
    /// `tests::client_blur_is_a_chain_true_or_false_and_expands_to_its_rules`.
    pub(crate) fn expansion(&self) -> Vec<crate::effect::rules::Rule> {
        let Some(effect) = &self.client_blur else {
            return Vec::new();
        };
        let rule = |part: &str| {
            let mut fields = std::collections::BTreeMap::new();
            let mut matching = std::collections::BTreeMap::new();
            matching.insert("blur_region".to_owned(), Doc::Bool(true));
            fields.insert(
                "match".to_owned(),
                Doc::Table(DocTable {
                    list: Vec::new(),
                    fields: matching,
                    ..DocTable::default()
                }),
            );
            fields.insert("part".to_owned(), Doc::Text(part.to_owned()));
            fields.insert("slot".to_owned(), Doc::Text("behind".to_owned()));
            fields.insert("mask".to_owned(), Doc::Text("region".to_owned()));
            fields.insert("effect".to_owned(), effect.clone());
            Doc::Table(DocTable {
                list: Vec::new(),
                fields,
                ..DocTable::default()
            })
        };
        let rules = Doc::Table(DocTable {
            list: vec![rule("layer_shell:*"), rule("client")],
            fields: std::collections::BTreeMap::new(),
            ..DocTable::default()
        });
        // Checked when read (`parse`), so a refusal here is not reachable.
        crate::effect::rules::parse(&rules).unwrap_or_default()
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            present: Present::default(),
            load: Vec::new(),
            xray: crate::effect::xray::XrayConfig::default(),
            memo: crate::effect::memo::MemoConfig::default(),
            motion_hz: MOTION_HZ_DEFAULT,
            client_blur: client_blur_default(),
            on: crate::effect::transitions::Transitions::default(),
            perspective: crate::present::LENS,
            depth: None,
            detail: None,
            bend: crate::effect::bend::Bends::default(),
        }
    }
}

/// `effects.motion_hz` unless a configuration says otherwise: 0, so a
/// moving window's glass and a resized one's shade run again on every pass
/// they moved on, and what shows through the glass is where the window is on
/// every frame. A cap (60 was the default until 2026-10-16) drew the last
/// result where the window had moved to, which on a 260 Hz monitor is about
/// four frames of a backdrop read at the old place: the glass visibly trailed
/// its window, for a saving of some 0.15 ms of GPU a run at p50 (0.3 ms at
/// p95) on that machine, whose missed frames came from QML and not from
/// effects. A cap is for a GPU too weak to run every pass.
/// `tests::the_engines_keys_read_with_their_defaults_and_bounds`,
/// `script::tests::the_shipped_configuration_runs_a_moving_windows_effects_on_every_pass`.
const MOTION_HZ_DEFAULT: f64 = 0.0;

/// What `effects.motion_hz` may be besides 0: below 10 what a window shows
/// through its glass would trail it for over a tenth of a second, and above
/// 1000 it runs on every pass of any monitor anyway.
/// `tests::the_engines_keys_read_with_their_defaults_and_bounds`.
const MOTION_HZ: std::ops::RangeInclusive<f64> = 10.0..=1000.0;

/// `effects.limits`: how much an effect may ask of the engine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Limits {
    /// Numeric params a geometry or pixels effect may pack.
    /// `state::tests::real_client::a_geometry_effect_with_twelve_params_presents_under_a_raised_limit`.
    pub(crate) params: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { params: 8 }
    }
}

/// `effects.present`: a `present` geometry's policies, each also a
/// `deform` key.
/// `state::tests::real_client::effects_present_is_the_default_a_deform_overrides`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Present {
    pub(crate) failed: PresentFailed,
    pub(crate) on_reload: PresentReload,
}

/// What a present whose mesh is refused, or whose folder is missing, draws.
/// `render::tests::a_refused_present_follows_its_failed_policy`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PresentFailed {
    /// The window undeformed: today's.
    #[default]
    Flat,
    /// Nothing of it.
    Hide,
}

impl PresentFailed {
    /// The words a configuration or a deform says it with, the default
    /// first.
    pub(crate) const WORDS: [&str; 2] = ["flat", "hide"];

    pub(crate) fn from_word(word: &str) -> Option<Self> {
        match word {
            "flat" => Some(Self::Flat),
            "hide" => Some(Self::Hide),
            _ => None,
        }
    }
}

/// What a present does when its folder is reloaded mid-flight.
/// `state::tests::real_client::a_reload_mid_present_follows_on_reload`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PresentReload {
    /// Drawn flat for the rest of the transform: today's.
    #[default]
    Flat,
    /// On the version it began with, to the end of the transform.
    Keep,
}

impl PresentReload {
    /// The words a configuration or a deform says it with, the default
    /// first.
    pub(crate) const WORDS: [&str; 2] = ["flat", "keep"];

    pub(crate) fn from_word(word: &str) -> Option<Self> {
        match word {
            "flat" => Some(Self::Flat),
            "keep" => Some(Self::Keep),
            _ => None,
        }
    }
}

/// What is at `path` (`"limits.params"`) inside `options`.
fn at<'a>(options: &'a Doc, path: &str) -> Option<&'a Doc> {
    let mut at = Some(options);
    for key in path.split('.') {
        at = at.and_then(|tree| tree.field(key));
    }
    at
}

/// A number key at `path`, its default when absent, refused outside
/// `[low, high]` with the key and the bounds named.
/// `tests::the_engines_keys_read_with_their_defaults_and_bounds`.
pub(crate) fn bounded(
    options: &Doc,
    path: &str,
    default: f64,
    low: f64,
    high: f64,
) -> Result<f64, String> {
    let value = match at(options, path) {
        None => return Ok(default),
        Some(Doc::Num(number)) => *number,
        #[expect(
            clippy::cast_precision_loss,
            reason = "a configured number, far below 2^52"
        )]
        Some(Doc::Int(int)) => *int as f64,
        Some(_) => f64::NAN,
    };
    if (low..=high).contains(&value) {
        Ok(value)
    } else {
        Err(format!("`effects.{path}` is a number from {low} to {high}"))
    }
}

/// `"flat" or "hide"`: the words a key takes, as a message says them.
pub(crate) fn said(words: &[&str]) -> String {
    words
        .iter()
        .map(|word| format!("\"{word}\""))
        .collect::<Vec<_>>()
        .join(" or ")
}

/// A word key at `path`, one of `words`, the first when absent.
/// `tests::the_engines_keys_read_with_their_defaults_and_bounds`.
pub(crate) fn word<'a>(options: &Doc, path: &str, words: &[&'a str]) -> Result<&'a str, String> {
    match at(options, path) {
        None => words
            .first()
            .copied()
            .ok_or_else(|| format!("`effects.{path}` has no words")),
        Some(Doc::Text(text)) => words
            .iter()
            .copied()
            .find(|word| word == text)
            .ok_or_else(|| format!("`effects.{path}` is {}", said(words))),
        Some(_) => Err(format!("`effects.{path}` is {}", said(words))),
    }
}

/// Unknown keys of a table, refused by name with the nearest known one.
fn known(options: &Doc, path: &str, keys: &[&str]) -> Result<(), String> {
    let Doc::Table(DocTable { fields, .. }) = options else {
        return Ok(());
    };
    match fields.keys().find(|key| !keys.contains(&key.as_str())) {
        None => Ok(()),
        Some(key) => {
            let meant = solium_effects::spec::nearest(key, keys)
                .map(|meant| format!("; did you mean `{meant}`?"))
                .unwrap_or_default();
            Err(format!("`effects{path}` has no key `{key}`{meant}"))
        }
    }
}

/// The tables under `effects` whose keys [`parse`] reads, each with its
/// keys.
const TABLES: [(&str, &[&str]); 2] = [
    ("limits", &["params"]),
    ("present", &["failed", "on_reload"]),
];

/// The tables under `effects` a module of their own reads and checks key
/// by key: `xray` (`effect::xray::parse`, Ruling F29) and `memo`
/// (`effect::memo::parse`, Ruling F30).
/// `script::tests::sol_effects_reads_xray_and_memo`.
const OWN_TABLES: [&str; 2] = ["xray", "memo"];

/// `effects`' options as a [`Doc`], a number that is not finite kept
/// where [`Doc::plain`] drops it (directly under `effects`, in
/// [`TABLES`], and in [`OWN_TABLES`] and their lists), so `load_ms = 1/0`
/// is refused for its bounds rather than read as the default,
/// `memo = { budget_mib = 1/0 }` is refused rather than read as no cap, and
/// `xray = { layers = { "background", 0/0 } }` is refused rather than read
/// as the wallpaper alone.
/// `tests::the_engines_keys_read_with_their_defaults_and_bounds`,
/// `script::tests::sol_effects_reads_xray_and_memo`.
pub(crate) fn tree_of(options: &Doc) -> Doc {
    let mut tree = options.plain().unwrap_or_else(Doc::table);
    tree.keep_non_finite_fields(options);
    for table in TABLES.iter().map(|(table, _)| *table).chain(OWN_TABLES) {
        if let (Some(whole), Some(kept)) = (options.field(table), tree.field_mut(table)) {
            kept.keep_non_finite_fields(whole);
            if OWN_TABLES.contains(&table) {
                kept.keep_non_finite_items(whole);
            }
        }
    }
    tree
}

/// `effects`' options, beside `rules`: every key checked, each table's
/// key a table, each number within its bounds and each word one of its
/// words, or the whole set refused naming the key; `xray` and `memo` read
/// by their own modules' `parse`.
/// `tests::the_engines_keys_read_with_their_defaults_and_bounds`,
/// `script::tests::sol_effects_reads_xray_and_memo`.
pub(crate) fn parse(options: &Doc) -> Result<Settings, String> {
    // An effect's own Lua and its budget went with effects described as
    // data (`tests::effects_sandbox_is_refused_as_gone`).
    if options.field("sandbox").is_some() {
        return Err(
            "`effects.sandbox` is gone: an effect runs no Lua now, only its effect.toml and its shaders; delete the key"
                .to_owned(),
        );
    }
    known(options, "", KEYS)?;
    for (table, keys) in TABLES {
        match options.field(table) {
            None => {}
            Some(tree @ Doc::Table(_)) => known(tree, &format!(".{table}"), keys)?,
            // Anything else is refused, not read as the defaults.
            Some(_) => {
                let keys: Vec<String> = keys.iter().map(|key| format!("`{key}`")).collect();
                return Err(format!(
                    "`effects.{table}` is a table of {}",
                    keys.join(", ")
                ));
            }
        }
    }
    // At most `geometry::PARAMS_MAX`, the inline array's length: a
    // representation's size, not a behaviour (Ruling 28).
    #[expect(clippy::cast_precision_loss, reason = "64")]
    let most = crate::effect::geometry::PARAMS_MAX as f64;
    let params = bounded(options, "limits.params", 8.0, 1.0, most)?;
    let failed = PresentFailed::from_word(word(options, "present.failed", &PresentFailed::WORDS)?)
        .unwrap_or_default();
    let on_reload =
        PresentReload::from_word(word(options, "present.on_reload", &PresentReload::WORDS)?)
            .unwrap_or_default();
    // Whole numbers in Lua's use; a fraction is cut. Both are within the
    // bounds checked above.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "validated above: within bounds, and a fraction is cut"
    )]
    let params = params as usize;
    let xray = options
        .field("xray")
        .map_or_else(|| Ok(Default::default()), crate::effect::xray::parse)?;
    let memo = options
        .field("memo")
        .map_or_else(|| Ok(Default::default()), crate::effect::memo::parse)?;
    let motion_hz = match at(options, "motion_hz") {
        None => MOTION_HZ_DEFAULT,
        Some(Doc::Num(number)) => *number,
        #[expect(clippy::cast_precision_loss, reason = "a rate, far below 2^52")]
        Some(Doc::Int(int)) => *int as f64,
        Some(_) => f64::NAN,
    };
    if motion_hz != 0.0 && !MOTION_HZ.contains(&motion_hz) {
        return Err("`effects.motion_hz` is 0, or a number from 10 to 1000".to_owned());
    }
    let wanted = load_names(options)?;
    // `true` is the shipped blur, `false` none, and a link or a chain is
    // what to draw: checked now by expanding it, so a broken one refuses the
    // set naming its key.
    let client_blur = match options.field("client_blur") {
        None | Some(Doc::Bool(true)) => client_blur_default(),
        Some(Doc::Bool(false)) => None,
        Some(effect @ (Doc::Text(_) | Doc::Table(_))) => Some(effect.clone()),
        Some(_) => {
            return Err(
                "`effects.client_blur` is an effect as a rule's `effect` takes it, true or false"
                    .to_owned(),
            );
        }
    };
    if let Some(effect) = &client_blur {
        let probe = Settings {
            client_blur: Some(effect.clone()),
            ..Settings::default()
        };
        if probe.expansion().len() != 2 {
            return Err(
                "`effects.client_blur` is an effect as a rule's `effect` takes it: a name, { \"blur\", passes = 3 } or a chain"
                    .to_owned(),
            );
        }
    }
    let on = options.field("on").map_or_else(
        || Ok(Default::default()),
        crate::effect::transitions::Transitions::parse,
    )?;
    let bend = options
        .field("bend")
        .map_or_else(|| Ok(Default::default()), crate::effect::bend::Bends::parse)?;
    let lenses = crate::effect::transitions::LENSES;
    let perspective = bounded(
        options,
        "perspective",
        crate::present::LENS,
        *lenses.start(),
        *lenses.end(),
    )?;
    Ok(Settings {
        on,
        perspective,
        depth: depth(options)?,
        detail: detail(options)?,
        bend,
        limits: Limits { params },
        present: Present { failed, on_reload },
        load: wanted,
        xray,
        memo,
        motion_hz,
        client_blur,
    })
}

/// `effects.load`: a list of effect names, each one an effect's name
/// (`host::is_name`), or the whole set refused naming the key.
/// `tests::effects_load_is_a_list_of_names`.
fn load_names(options: &Doc) -> Result<Vec<String>, String> {
    const SHAPE: &str = "`effects.load` is a list of effect names, such as { \"genie\" }";
    let Some(tree) = options.field("load") else {
        return Ok(Vec::new());
    };
    let Doc::Table(DocTable { list, fields, .. }) = tree else {
        return Err(SHAPE.to_owned());
    };
    if !fields.is_empty() {
        return Err(SHAPE.to_owned());
    }
    list.iter()
        .map(|item| match item {
            Doc::Text(name) if crate::effect::host::is_name(name) => Ok(name.clone()),
            Doc::Text(name) => Err(format!(
                "`effects.load` names effects by their folder's name, lower-case letters, digits, `-` and `_`; got {name:?}"
            )),
            _ => Err(SHAPE.to_owned()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::Doc;

    /// `sol.effects`' options as it reads them ([`super::tree_of`]).
    fn tree(lua: &str) -> Doc {
        super::tree_of(&crate::script::doc::tests::doc(lua))
    }

    /// **The engine's keys read with their defaults and within their
    /// bounds** (Ruling 28): a set naming none is today's numbers; a number
    /// outside its bounds (one that is not finite included), a word outside
    /// its words, a table's key given anything but a table, and an unknown
    /// key are each refused, naming the key.
    /// **`client_blur` is an effect, `true` or `false`, and expands to its
    /// two rules** (#78): behind a layer surface and a window's client that
    /// asked, cut to the region; none for `false`; anything else refused.
    #[test]
    fn client_blur_is_a_chain_true_or_false_and_expands_to_its_rules() {
        use crate::effect::rules::{Fill, MaskKind, Part, Slot};
        let read = |lua: &str| super::parse(&tree(lua));
        let shipped = read("{}").expect("parses");
        assert_eq!(shipped, super::Settings::default());
        let rules = shipped.expansion();
        assert_eq!(
            rules
                .iter()
                .map(|rule| (
                    rule.part.clone(),
                    rule.slot,
                    rule.mask,
                    rule.matches.blur_region
                ))
                .collect::<Vec<_>>(),
            [
                (
                    Part::LayerShell(crate::effect::rules::Glob::Any),
                    Slot::Behind,
                    MaskKind::Region,
                    Some(true)
                ),
                (Part::Client, Slot::Behind, MaskKind::Region, Some(true)),
            ]
        );
        assert!(
            rules
                .iter()
                .all(|rule| matches!(&rule.fill, Fill::Chain(links) if links[0].effect == "blur"))
        );
        assert_eq!(read("{ client_blur = true }").expect("parses"), shipped);
        assert!(
            read("{ client_blur = false }")
                .expect("parses")
                .expansion()
                .is_empty()
        );
        let chain =
            read(r#"{ client_blur = { { "blur", passes = 4 }, { "tint" } } }"#).expect("parses");
        assert!(matches!(&chain.expansion()[0].fill, Fill::Chain(links) if links.len() == 2));
        assert!(read("{ client_blur = 3 }").is_err());
    }

    #[test]
    fn the_engines_keys_read_with_their_defaults_and_bounds() {
        let none = super::parse(&tree("{ rules = {} }")).expect("parses");
        assert_eq!(none, super::Settings::default());
        assert_eq!(none.limits.params, 8, "today's number");
        assert_eq!(
            (none.present.failed, none.present.on_reload),
            (super::PresentFailed::Flat, super::PresentReload::Flat)
        );
        assert!(
            none.motion_hz.abs() < f64::EPSILON,
            "0, on every pass, unless said"
        );
        for (lua, hz) in [
            ("{ motion_hz = 60 }", 60.0),
            ("{ motion_hz = 144.5 }", 144.5),
        ] {
            let read = super::parse(&tree(lua)).expect(lua).motion_hz;
            assert!((read - hz).abs() < f64::EPSILON, "{lua}: {read}");
        }
        let set = super::parse(&tree(
            "{ limits = { params = 16 }, present = { failed = 'hide', on_reload = 'keep' } }",
        ))
        .expect("parses");
        assert_eq!(set.limits.params, 16);
        assert_eq!(
            (set.present.failed, set.present.on_reload),
            (super::PresentFailed::Hide, super::PresentReload::Keep)
        );
        for (lua, says) in [
            (
                "{ limits = { params = 65 } }",
                "`effects.limits.params` is a number from 1 to 64",
            ),
            (
                "{ limits = { params = 'many' } }",
                "`effects.limits.params` is a number from 1 to 64",
            ),
            (
                "{ present = { failed = 'fade' } }",
                "`effects.present.failed` is \"flat\" or \"hide\"",
            ),
            (
                "{ present = { on_reload = 'switch' } }",
                "`effects.present.on_reload` is \"flat\" or \"keep\"",
            ),
            (
                "{ motion_hz = 5 }",
                "`effects.motion_hz` is 0, or a number from 10 to 1000",
            ),
            (
                "{ motion_hz = 1001 }",
                "`effects.motion_hz` is 0, or a number from 10 to 1000",
            ),
            (
                "{ motion_hz = 'fast' }",
                "`effects.motion_hz` is 0, or a number from 10 to 1000",
            ),
            (
                "{ motion_hz = 1/0 }",
                "`effects.motion_hz` is 0, or a number from 10 to 1000",
            ),
            // No "did you mean": `pram` is 3 edits from `params`, past
            // `nearest`'s 2.
            (
                "{ limits = { pram = 5 } }",
                "`effects.limits` has no key `pram`",
            ),
            ("{ limtis = {} }", "limits"),
            // Not a table: refused, not read as the defaults.
            ("{ present = 'hide' }", "`effects.present` is a table"),
            ("{ limits = true }", "`effects.limits` is a table"),
            ("{ limits = 1/0 }", "`effects.limits` is a table"),
            // Not finite: refused for its bounds, not dropped for the
            // default.
            (
                "{ limits = { params = 0/0 } }",
                "`effects.limits.params` is a number from 1 to 64",
            ),
            (
                "{ present = { failed = -1/0 } }",
                "`effects.present.failed` is \"flat\" or \"hide\"",
            ),
        ] {
            let refused = super::parse(&tree(lua)).expect_err(lua);
            assert!(refused.contains(says), "{lua}: {refused}");
        }
    }

    /// **`effects.sandbox` is refused as gone**, naming why: it was what an
    /// effect's Lua could spend, and no effect runs Lua.
    #[test]
    fn effects_sandbox_is_refused_as_gone() {
        let refused = super::parse(&tree("{ sandbox = { load_ms = 100 } }")).expect_err("gone");
        assert!(refused.contains("`effects.sandbox` is gone"), "{refused}");
    }

    /// **`effects.load` is a list of names** (#300): read in order, empty
    /// when left out, and refused naming the key when it is not a list of
    /// effect names.
    #[test]
    fn effects_load_is_a_list_of_names() {
        let lua = mlua::Lua::new();
        let read = |source: &str| {
            let table: mlua::Table = lua.load(source).eval().expect("a table");
            let tree = crate::effect::lua_doc::doc_of_plain(&mlua::Value::Table(table))
                .expect("a tree")
                .expect("a table is a tree");
            super::parse(&tree)
        };
        assert_eq!(
            read("return {}").expect("defaults").load,
            Vec::<String>::new()
        );
        assert_eq!(
            read("return { load = { 'mobile-flight', 'genie' } }")
                .expect("two names")
                .load,
            vec!["mobile-flight".to_owned(), "genie".to_owned()]
        );
        for (bad, says) in [
            ("return { load = 'genie' }", "a list of effect names"),
            ("return { load = { 3 } }", "a list of effect names"),
            (
                "return { load = { name = 'genie' } }",
                "a list of effect names",
            ),
            ("return { load = { '../genie' } }", "by their folder's name"),
        ] {
            let refused = read(bad).expect_err(bad);
            assert!(refused.contains(says), "{bad}: {refused}");
        }
    }

    /// **`effects.on` and `effects.perspective` are read, and refused at
    /// their keys** (#197): nothing plays unless it is said, and a wrong key
    /// says which it is.
    #[test]
    fn on_and_perspective_are_read_and_refused_at_their_keys() {
        use crate::effect::transitions::Event;
        let plain = super::parse(&tree("{}")).expect("defaults");
        assert!(plain.on.plays().next().is_none());
        assert_eq!(plain.perspective, crate::present::LENS);
        let set = super::parse(&tree(
            "{ perspective = 900, on = { close = { 'burn', duration = 400 } } }",
        ))
        .expect("parses");
        assert!(set.on.any(Event::Close) && !set.on.any(Event::Open));
        assert_eq!(set.perspective, 900.0);
        for (lua, says) in [
            ("{ perspective = 5 }", "`effects.perspective`"),
            ("{ on = { clsoe = 'burn' } }", "`effects.on` has no `clsoe`"),
            (
                "{ on = { close = { 'burn', duration = -4 } } }",
                "`effects.on.close`: `duration` is a number",
            ),
        ] {
            let refused = super::parse(&tree(lua)).expect_err(lua);
            assert!(refused.contains(says), "{lua}: {refused}");
        }
    }

    /// **`effects.detail` is off unless it says**, `true` asks applications
    /// for nothing, and `most` up to four times.
    #[test]
    fn detail_is_true_false_or_the_most_it_asks_for() {
        for (lua, want) in [
            ("{}", None),
            ("{ detail = false }", None),
            ("{ detail = true }", Some(1.0)),
            ("{ detail = { most = 2 } }", Some(2.0)),
        ] {
            assert_eq!(super::parse(&tree(lua)).expect(lua).detail, want, "{lua}");
        }
        for lua in [
            "{ detail = 2 }",
            "{ detail = { most = 9 } }",
            "{ detail = { mst = 2 } }",
        ] {
            assert!(super::parse(&tree(lua)).is_err(), "{lua}");
        }
    }

    /// **`effects.depth` is off unless it says**, `true` for four samples a
    /// pixel, or as many as it names.
    #[test]
    fn depth_is_true_false_or_its_samples() {
        for (lua, want) in [
            ("{}", None),
            ("{ depth = false }", None),
            ("{ depth = true }", Some(4)),
            ("{ depth = {} }", Some(4)),
            ("{ depth = { samples = 8 } }", Some(8)),
        ] {
            assert_eq!(super::parse(&tree(lua)).expect(lua).depth, want, "{lua}");
        }
        for lua in ["{ depth = 3 }", "{ depth = { samples = 3 } }"] {
            let refused = super::parse(&tree(lua)).expect_err(lua);
            assert!(refused.contains("`effects.depth` is"), "{refused}");
        }
        let refused = super::parse(&tree("{ depth = { sample = 4 } }")).expect_err("a typo");
        assert!(refused.contains("sample"), "{refused}");
    }
}
