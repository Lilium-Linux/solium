//! `effects.bend`: the parts of the desktop that stand bent, read from the
//! configuration. Pure: nothing here moves or draws; `crate::bend` does.
//!
//! A list of entries, the later one that matches winning, as the later rule
//! does (`tests::the_later_entry_that_matches_wins`). Each names a part as a
//! rule does, an effect whose folder has a mesh, what its back shows, the
//! spring its params are moved by, and which of them the wheel, a drag, the
//! pointer's place or two keys move
//! (`tests::an_entry_gives_its_part_its_spring_and_what_moves_its_params`).

use solium_effects::spec::Value;

use super::rules::{Facts, Match, Part, PartRef, meant, read_match};
use super::transitions::{Event, Play, Spring, play};
use crate::script::{Doc, DocTable};

/// How stiff a bend's spring is unless its entry says: a param reaches where
/// it is going in about a third of a second.
const STIFFNESS: f64 = 260.0;

/// What the back of a bent part shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Backing {
    /// What is drawn on it, seen from behind.
    #[default]
    Mirrored,
    /// Nothing: a back is seen through, and not pressed.
    Nothing,
    /// One colour in its shape.
    Colour([f32; 4]),
    /// What is drawn on it through another effect's pixels, and its params.
    Effect(String, Vec<(String, Value)>),
}

/// What moves a param.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    Wheel,
    DragX,
    DragY,
    PointerX,
    PointerY,
}

const BYS: [(&str, By); 5] = [
    ("wheel", By::Wheel),
    ("drag_x", By::DragX),
    ("drag_y", By::DragY),
    ("pointer_x", By::PointerX),
    ("pointer_y", By::PointerY),
];

/// An end of a param's range: a number, or the part's own size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum End {
    At(f64),
    Width,
    Height,
}

impl End {
    pub(crate) const fn of(self, (w, h): (f64, f64)) -> f64 {
        match self {
            Self::At(at) => at,
            Self::Width => w,
            Self::Height => h,
        }
    }
}

/// The modifiers held for a drive to have what it is moved by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) logo: bool,
    pub(crate) ctrl: bool,
    pub(crate) alt: bool,
    pub(crate) shift: bool,
}

/// What moves one param, how far and between what.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Drive {
    pub(crate) param: String,
    pub(crate) by: By,
    pub(crate) with: Held,
    /// A notch's, or a dragged logical pixel's.
    pub(crate) per: f64,
    pub(crate) least: Option<End>,
    pub(crate) most: Option<End>,
    /// What it comes to rest at a whole number of, when it is let go.
    pub(crate) step: Option<f64>,
    /// The keys that move it back and on by one `per`, by their names.
    pub(crate) keys: Option<(String, String)>,
}

/// What a part stands bent through.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Bend {
    pub(crate) play: Play,
    pub(crate) back: Backing,
    /// Its stiffness and damping for a mass of one.
    pub(crate) spring: Spring,
    pub(crate) drives: Vec<Drive>,
    /// Bent from the moment it is there, and not bent from flat.
    pub(crate) at_once: bool,
    /// Whether a press anywhere on it is one on the middle of what is in
    /// front, and the pointer over it is there.
    pub(crate) front: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    part: Part,
    matches: Match,
    bend: Option<Bend>,
}

/// `effects.bend`, read. Empty, nothing is ever asked of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Bends(Vec<Entry>);

impl Bends {
    /// Whether any entry bends anything of `part`'s kind: what a pass asks
    /// before it looks at one. `tests::with_nothing_configured_nothing_bends`.
    pub(crate) fn any(&self, kind: fn(&Part) -> bool) -> bool {
        self.0
            .iter()
            .any(|entry| entry.bend.is_some() && kind(&entry.part))
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What `part`, of these facts, stands bent through: the last entry that
    /// matches, which may be `false`.
    /// `tests::the_later_entry_that_matches_wins`.
    pub(crate) fn of(&self, part: PartRef<'_>, facts: &Facts<'_>) -> Option<&Bend> {
        self.0
            .iter()
            .rev()
            .find(|entry| entry.part.is(part) && entry.matches.accepts(facts))
            .and_then(|entry| entry.bend.as_ref())
    }

    /// Everything it may bend a part through, for what loads and checks the
    /// folders.
    pub(crate) fn bends(&self) -> impl Iterator<Item = &Bend> {
        self.0.iter().filter_map(|entry| entry.bend.as_ref())
    }

    /// Every effect it names, a back's too.
    pub(crate) fn effects(&self) -> impl Iterator<Item = String> {
        self.bends().flat_map(|bend| {
            let back = match &bend.back {
                Backing::Effect(name, _) => Some(name.clone()),
                _ => None,
            };
            std::iter::once(bend.play.effect.clone()).chain(back)
        })
    }

    /// `bend`, or why it is refused.
    /// `tests::what_bend_cannot_read_is_refused_by_name`.
    pub(crate) fn parse(bend: &Doc) -> Result<Self, String> {
        let list = match bend {
            Doc::Bool(false) => return Ok(Self::default()),
            Doc::Table(DocTable { list, fields, .. }) if fields.is_empty() => list,
            _ => {
                return Err(
                    "`effects.bend` is a list of { match = …, part = …, effect = … }".to_owned(),
                );
            }
        };
        list.iter()
            .enumerate()
            .map(|(index, each)| {
                entry(each).map_err(|why| format!("`effects.bend` entry {}: {why}", index + 1))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }
}

const KEYS: [&str; 8] = [
    "match", "part", "effect", "back", "spring", "drive", "at_once", "press",
];

fn known(fields: &std::collections::BTreeMap<String, Doc>, keys: &[&str]) -> Result<(), String> {
    match fields.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(format!(
            "it has no key `{key}`: {}{}",
            keys.join(", "),
            meant(key, keys)
        )),
        None => Ok(()),
    }
}

fn entry(each: &Doc) -> Result<Entry, String> {
    let fields = match each {
        Doc::Table(DocTable { list, fields, .. }) if list.is_empty() => fields,
        _ => return Err("it is a table: { match = …, part = …, effect = … }".to_owned()),
    };
    known(fields, &KEYS)?;
    let part = match fields.get("part") {
        None => Part::Pane,
        Some(Doc::Text(name)) => Part::parse(name)?,
        Some(_) => return Err("`part` is a part's name, such as \"popup\"".to_owned()),
    };
    if matches!(part, Part::Client | Part::Layer(_) | Part::Region(_)) {
        return Err(
            "`part` is pane, popup, surface:<name>, layer_shell:<namespace> or drag: what is inside a window bends with it"
                .to_owned(),
        );
    }
    let matches = match fields.get("match") {
        None => Match::default(),
        Some(matched) => read_match(matched, &part)?,
    };
    let effect = fields
        .get("effect")
        .ok_or("it needs `effect`: an effect with a mesh, or false")?;
    let Some(play) = play(effect, Event::Open)? else {
        return Ok(Entry {
            part,
            matches,
            bend: None,
        });
    };
    if play.duration.is_some() || play.easing.is_some() {
        return Err("a bend takes no `duration` or `easing`: its `spring` moves it".to_owned());
    }
    let flag = |name: &str| match fields.get(name) {
        None => Ok(false),
        Some(Doc::Bool(yes)) => Ok(*yes),
        Some(_) => Err(format!("`{name}` is true or false")),
    };
    let front = match fields.get("press") {
        None => false,
        Some(Doc::Text(word)) if word == "under" => false,
        Some(Doc::Text(word)) if word == "front" => true,
        Some(_) => return Err("`press` is \"under\" or \"front\"".to_owned()),
    };
    if front && part != Part::Popup {
        return Err("`press = \"front\"` is a popup's".to_owned());
    }
    Ok(Entry {
        part,
        matches,
        bend: Some(Bend {
            play,
            back: fields.get("back").map_or(Ok(Backing::default()), back)?,
            spring: spring(fields.get("spring"))?,
            drives: drives(fields.get("drive"))?,
            at_once: flag("at_once")?,
            front,
        }),
    })
}

/// A colour, `mirrored`, `none`, or another effect's name or link.
fn back(value: &Doc) -> Result<Backing, String> {
    if let Doc::Text(word) = value
        && let Some(named) = named_back(word)?
    {
        return Ok(named);
    }
    let play = play(value, Event::Open).map_err(|why| {
        format!(
            "`back` is \"mirrored\", \"none\", a colour such as \"#202024\" or an effect: {why}"
        )
    })?;
    Ok(play.map_or(Backing::Nothing, |play| {
        Backing::Effect(play.effect, play.params)
    }))
}

/// A back said in one word that is no effect's name: what a present's
/// `deform.back` takes too. None for any other word.
/// `tests::a_back_is_mirrored_nothing_a_colour_or_an_effect`.
pub(crate) fn named_back(word: &str) -> Result<Option<Backing>, String> {
    Ok(Some(match word {
        "mirrored" => Backing::Mirrored,
        "none" => Backing::Nothing,
        _ if word.starts_with('#') => Backing::Colour(
            colour(word).ok_or_else(|| format!("`{word}` is no colour: #rrggbb or #rrggbbaa"))?,
        ),
        _ => return Ok(None),
    }))
}

/// What a present's `deform.back` says its back shows: those words, and
/// no other effect, which only a standing bend draws with.
/// `state::tests::real_client::reflow_on_close::bends::a_present_says_what_its_back_shows`.
pub(crate) fn plain_back(said: &Value) -> Result<crate::present::Back, String> {
    use crate::present::Back;
    let named = match said {
        Value::Word(word) => named_back(word)?,
        _ => None,
    };
    match named {
        Some(Backing::Mirrored) => Ok(Back::Mirrored),
        Some(Backing::Nothing) => Ok(Back::Nothing),
        Some(Backing::Colour(colour)) => Ok(Back::Colour(colour)),
        Some(Backing::Effect(..)) | None => {
            Err("`back` is \"mirrored\", \"none\" or a colour such as \"#202024\"".to_owned())
        }
    }
}

/// `#rrggbb`, or `#rrggbbaa`, where `aa` is how much of what is drawn on the
/// part the colour covers.
fn colour(word: &str) -> Option<[f32; 4]> {
    let hex = word.strip_prefix('#')?;
    if !hex.is_ascii() || !matches!(hex.len(), 6 | 8) {
        return None;
    }
    let mut read = [0.0, 0.0, 0.0, 1.0];
    for (at, into) in read.iter_mut().enumerate().take(hex.len() / 2) {
        let byte = u8::from_str_radix(hex.get(2 * at..2 * at + 2)?, 16).ok()?;
        *into = f32::from(byte) / 255.0;
    }
    Some(read)
}

fn number(
    fields: &std::collections::BTreeMap<String, Doc>,
    name: &str,
) -> Result<Option<f64>, String> {
    match fields.get(name) {
        None => Ok(None),
        Some(value) => value
            .number()
            .filter(|number| number.is_finite())
            .map(Some)
            .ok_or_else(|| format!("`{name}` is a number")),
    }
}

/// `{ stiffness, damping, mass }`, for a mass of one: critically damped
/// unless it says. `tests::a_heavier_part_is_slower_and_still_does_not_swing`.
fn spring(value: Option<&Doc>) -> Result<Spring, String> {
    let fields = match value {
        None => return Ok(Spring::critical(STIFFNESS)),
        Some(Doc::Table(DocTable { list, fields, .. })) if list.is_empty() => fields,
        Some(_) => return Err("`spring` is { stiffness = …, damping = …, mass = … }".to_owned()),
    };
    known(fields, &["stiffness", "damping", "mass"]).map_err(|why| format!("`spring`: {why}"))?;
    let within = |name: &str, range: std::ops::RangeInclusive<f64>| match number(fields, name) {
        Ok(Some(number)) if !range.contains(&number) => Err(format!(
            "`spring.{name}` is from {} to {}",
            range.start(),
            range.end()
        )),
        read => read,
    };
    let mass = within("mass", 0.001..=1000.0)?.unwrap_or(1.0);
    let stiffness = within("stiffness", 1.0..=100_000.0)?.unwrap_or(STIFFNESS);
    let mut spring = Spring::critical(stiffness / mass);
    if let Some(damping) = within("damping", 0.1..=10_000.0)? {
        spring.damping = damping / mass;
    }
    Ok(spring)
}

fn drives(value: Option<&Doc>) -> Result<Vec<Drive>, String> {
    let fields = match value {
        None => return Ok(Vec::new()),
        Some(Doc::Table(DocTable { list, fields, .. })) if list.is_empty() => fields,
        Some(_) => return Err("`drive` is { <param> = { by = … } }".to_owned()),
    };
    fields
        .iter()
        .map(|(param, value)| drive(param, value).map_err(|why| format!("`drive.{param}`: {why}")))
        .collect()
}

fn drive(param: &str, value: &Doc) -> Result<Drive, String> {
    let fields = match value {
        Doc::Table(DocTable { list, fields, .. }) if list.is_empty() => fields,
        _ => return Err("it is a table: { by = \"wheel\", per = … }".to_owned()),
    };
    known(fields, &["by", "with", "per", "min", "max", "step", "keys"])?;
    let names = BYS.map(|(name, _)| name);
    let by = match fields.get("by") {
        Some(Doc::Text(word)) => BYS
            .iter()
            .find(|(name, _)| name == word)
            .map(|(_, by)| *by)
            .ok_or_else(|| format!("`by` is {}{}", names.join(", "), meant(word, &names)))?,
        _ => return Err(format!("`by` is {}", names.join(", "))),
    };
    let end = |name: &str| match fields.get(name) {
        Some(Doc::Text(word)) if word == "width" => Ok(Some(End::Width)),
        Some(Doc::Text(word)) if word == "height" => Ok(Some(End::Height)),
        Some(Doc::Text(_)) => Err(format!("`{name}` is a number, \"width\" or \"height\"")),
        _ => Ok(number(fields, name)?.map(End::At)),
    };
    let (least, most) = (end("min")?, end("max")?);
    if let (Some(End::At(least)), Some(End::At(most))) = (least, most)
        && least > most
    {
        return Err("`min` is not past `max`".to_owned());
    }
    if matches!(by, By::PointerX | By::PointerY) && (least.is_none() || most.is_none()) {
        return Err("the pointer's place goes from `min` to `max`: give both".to_owned());
    }
    let step = number(fields, "step")?;
    if step.is_some_and(|step| step <= 0.0) {
        return Err("`step` is above 0".to_owned());
    }
    let keys = match fields.get("keys") {
        None => None,
        Some(Doc::Table(DocTable { list, fields, .. })) if fields.is_empty() => match &list[..] {
            [Doc::Text(back), Doc::Text(on)] => {
                for key in [back, on] {
                    if key_named(key).is_none() {
                        return Err(format!("`keys`: no key is named `{key}`"));
                    }
                }
                Some((back.clone(), on.clone()))
            }
            _ => return Err("`keys` is two keys, back and on: { \"Up\", \"Down\" }".to_owned()),
        },
        Some(_) => return Err("`keys` is two keys, back and on: { \"Up\", \"Down\" }".to_owned()),
    };
    Ok(Drive {
        param: param.to_owned(),
        by,
        with: match fields.get("with") {
            None => Held::default(),
            Some(Doc::Text(words)) => held(words)?,
            Some(_) => return Err("`with` is modifiers, such as \"super\"".to_owned()),
        },
        per: number(fields, "per")?.unwrap_or(1.0),
        least,
        most,
        step,
        keys,
    })
}

/// The key `name` is, as a binding names one.
pub(crate) fn key_named(name: &str) -> Option<smithay::input::keyboard::Keysym> {
    use smithay::input::keyboard::{keysyms::KEY_NoSymbol, xkb};
    let found = xkb::keysym_from_name(name, xkb::KEYSYM_CASE_INSENSITIVE);
    (found.raw() != KEY_NoSymbol).then_some(found)
}

fn held(words: &str) -> Result<Held, String> {
    let mut held = Held::default();
    for word in words
        .split('+')
        .map(str::trim)
        .filter(|word| !word.is_empty())
    {
        match word {
            "super" => held.logo = true,
            "ctrl" => held.ctrl = true,
            "alt" => held.alt = true,
            "shift" => held.shift = true,
            _ => {
                return Err(format!(
                    "`with` is super, ctrl, alt or shift, joined by +, not `{word}`"
                ));
            }
        }
    }
    Ok(held)
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "a test fails loudly")]
mod tests {
    use super::{Backing, Bends, By, End, Held};
    use crate::effect::rules::{Facts, Part, PartRef};

    fn read(lua: &str) -> Result<Bends, String> {
        Bends::parse(&crate::script::doc::tests::doc(lua))
    }

    fn app(app_id: &str) -> Facts<'_> {
        Facts {
            app_id,
            ..Facts::default()
        }
    }

    #[test]
    fn with_nothing_configured_nothing_bends() {
        let none = Bends::default();
        assert!(none.is_empty() && !none.any(|_| true));
        assert!(none.of(PartRef::Pane, &app("x")).is_none());
        assert_eq!(read("false"), Ok(none));
        assert!(
            !read(r#"{ { effect = false } }"#)
                .expect("read")
                .any(|_| true)
        );
    }

    #[test]
    fn an_entry_gives_its_part_its_spring_and_what_moves_its_params() {
        let bends = read(
            r##"{ {
                part = "popup", effect = { "drum", front = 10, perspective = 700 },
                back = "#20202480", spring = { stiffness = 400, damping = 30, mass = 4 },
                at_once = true, press = "front",
                drive = { front = { by = "wheel", with = "super+shift", per = 32, min = 0,
                    max = "height", step = 8, keys = { "Up", "Down" } } },
            } }"##,
        )
        .expect("read");
        assert!(bends.any(|part| *part == Part::Popup) && !bends.any(|part| *part == Part::Pane));
        let bend = bends.of(PartRef::Popup, &app("x")).expect("bent");
        assert_eq!(bend.play.effect, "drum");
        assert_eq!(bend.play.perspective, Some(700.0));
        assert!(
            (bend.spring.stiffness - 100.0).abs() < 1e-9
                && (bend.spring.damping - 7.5).abs() < 1e-9
        );
        assert!(bend.at_once && bend.front);
        assert!(matches!(bend.back, Backing::Colour([_, _, _, a]) if (a - 0.5).abs() < 0.01));
        let drive = bend.drives.first().expect("driven");
        assert_eq!((drive.param.as_str(), drive.by), ("front", By::Wheel));
        assert_eq!(
            drive.with,
            Held {
                logo: true,
                shift: true,
                ..Held::default()
            }
        );
        assert_eq!(
            (drive.least, drive.most),
            (Some(End::At(0.0)), Some(End::Height))
        );
        assert_eq!(drive.step, Some(8.0));
        assert_eq!(drive.keys, Some(("Up".to_owned(), "Down".to_owned())));
    }

    #[test]
    fn the_later_entry_that_matches_wins() {
        let bends = read(
            r#"{ { effect = "sphere" }, { match = { app_id = "mpv" }, effect = "fold" }, { match = { app_id = "foot" }, effect = false }, { part = "surface:dock", effect = "curve" } }"#,
        )
        .expect("read");
        let of = |app_id| {
            bends
                .of(PartRef::Pane, &app(app_id))
                .map(|bend| bend.play.effect.clone())
        };
        assert_eq!(of("firefox").as_deref(), Some("sphere"));
        assert_eq!(of("mpv").as_deref(), Some("fold"));
        assert_eq!(of("foot"), None);
        assert!(bends.of(PartRef::Surface("dock"), &app("")).is_some());
        assert!(bends.of(PartRef::Surface("bar"), &app("")).is_none());
        assert!(bends.of(PartRef::Popup, &app("")).is_none());
    }

    #[test]
    fn a_heavier_part_is_slower_and_still_does_not_swing() {
        let bends = read(r#"{ { effect = "sphere", spring = { stiffness = 400, mass = 4 } } }"#)
            .expect("read");
        let spring = bends.bends().next().expect("one").spring;
        assert!((spring.stiffness - 100.0).abs() < 1e-9 && (spring.damping - 20.0).abs() < 1e-9);
    }

    #[test]
    fn a_back_is_mirrored_nothing_a_colour_or_an_effect() {
        let back = |lua: &str| {
            read(&format!(r#"{{ {{ effect = "fold", back = {lua} }} }}"#))
                .map(|bends| bends.bends().next().expect("one").back.clone())
        };
        assert_eq!(back(r#""mirrored""#), Ok(Backing::Mirrored));
        assert_eq!(back(r#""none""#), Ok(Backing::Nothing));
        assert_eq!(
            back(r##""#ff0000""##),
            Ok(Backing::Colour([1.0, 0.0, 0.0, 1.0]))
        );
        assert!(
            matches!(back(r#"{ "shade", strength = 1 }"#), Ok(Backing::Effect(name, params)) if name == "shade" && params.len() == 1)
        );
        assert!(back(r##""#ff00""##).is_err());
    }

    #[test]
    fn what_bend_cannot_read_is_refused_by_name() {
        for (lua, says) in [
            (r#""sphere""#, "a list of"),
            (r#"{ { efect = "sphere" } }"#, "`efect`"),
            (
                r#"{ { part = "client", effect = "sphere" } }"#,
                "bends with it",
            ),
            (
                r#"{ { effect = { "sphere", duration = 200 } } }"#,
                "`spring`",
            ),
            (
                r#"{ { effect = "sphere", spring = { mass = 0 } } }"#,
                "`spring.mass`",
            ),
            (
                r#"{ { effect = "sphere", drive = { turn = { by = "weel" } } } }"#,
                "wheel",
            ),
            (
                r#"{ { effect = "sphere", drive = { turn = { by = "pointer_x" } } } }"#,
                "`min` to `max`",
            ),
            (
                r#"{ { effect = "sphere", drive = { turn = { by = "wheel", keys = { "Nokey", "Up" } } } } }"#,
                "`Nokey`",
            ),
            (
                r#"{ { effect = "sphere", drive = { turn = { by = "wheel", with = "hyper" } } } }"#,
                "`hyper`",
            ),
        ] {
            let why = read(lua).expect_err(lua);
            assert!(why.contains(says), "{lua}: {why}");
        }
    }
}
