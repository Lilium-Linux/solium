//! `effects.on`: the effects the compositor plays on a window as it opens,
//! closes, moves and changes size (#197), read from the configuration. Pure:
//! nothing here plays or draws; `crate::state::transitions` does.
//!
//! Each event is `false`, one link as a rule writes it, or a list of entries
//! with a `match`, the later one that matches winning, as the later rule does
//! (`tests::the_later_entry_that_matches_wins`). What a link gives the engine
//! rather than its effect (how long, how eased, how far the viewer is, how
//! stiff the spring) is taken out of it here, and the rest are its params
//! (`tests::a_link_gives_the_engine_its_timing_and_the_effect_its_params`).

use std::time::Duration;

use solium_animation::Curve;
use solium_effects::spec::Value;

use super::rules::{Facts, Match, Part, meant, read_link, read_match};
use crate::script::{Doc, DocTable};

/// What is played, and when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Open,
    Close,
    Move,
    Resize,
}

/// Every event's key under `effects.on`.
const EVENTS: [(&str, Event); 4] = [
    ("open", Event::Open),
    ("close", Event::Close),
    ("move", Event::Move),
    ("resize", Event::Resize),
];

/// The longest an effect may take, as a rule's `fade` is bounded: a close
/// holds a window's picture for as long.
const MOST_MS: f64 = 10_000.0;

/// How far off the viewer may be, logical pixels.
pub(crate) const LENSES: std::ops::RangeInclusive<f64> = 100.0..=100_000.0;

/// How stiff a move's spring is unless its link says: it settles in about a
/// third of a second.
const STIFFNESS: f64 = 420.0;

/// What one event plays on a window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Play {
    pub(crate) effect: String,
    /// The link's params, its effect's own: bound when it is played.
    pub(crate) params: Vec<(String, Value)>,
    /// The effect's `duration` when none (a resize's its glide's).
    pub(crate) duration: Option<Duration>,
    pub(crate) easing: Option<Curve>,
    /// The effect's `bleed` when none.
    pub(crate) bleed: Option<f64>,
    /// `effects.perspective` when none.
    pub(crate) perspective: Option<f64>,
    /// `auto` when none: an opening's and a closing's `down`.
    pub(crate) axis: Option<solium_effects::Axis>,
    /// A move's spring, and whether a glide sways the window too.
    pub(crate) spring: Spring,
    pub(crate) glide: bool,
}

/// What a move's lag is pulled back by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spring {
    pub(crate) stiffness: f64,
    pub(crate) damping: f64,
}

impl Spring {
    /// `stiffness` with the damping that settles soonest without swinging
    /// past. `tests::a_moves_spring_is_critically_damped_unless_it_says`.
    pub(super) fn critical(stiffness: f64) -> Self {
        Self {
            stiffness,
            damping: 2.0 * stiffness.sqrt(),
        }
    }
}

/// One entry of an event: which windows, and what, or `None` for `false`.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    matches: Match,
    play: Option<Play>,
}

/// `effects.on`, read. Empty, nothing is ever asked of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Transitions {
    open: Vec<Entry>,
    close: Vec<Entry>,
    moving: Vec<Entry>,
    resize: Vec<Entry>,
}

impl Transitions {
    const fn of(&self, event: Event) -> &Vec<Entry> {
        match event {
            Event::Open => &self.open,
            Event::Close => &self.close,
            Event::Move => &self.moving,
            Event::Resize => &self.resize,
        }
    }

    /// Whether any entry plays anything at `event`: what a pass asks before
    /// it looks at a window. `tests::with_nothing_configured_nothing_plays`.
    pub(crate) fn any(&self, event: Event) -> bool {
        self.of(event).iter().any(|entry| entry.play.is_some())
    }

    /// What `event` plays on a window of these facts: the last entry that
    /// matches it, which may be `false`.
    /// `tests::the_later_entry_that_matches_wins`.
    pub(crate) fn play(&self, event: Event, facts: &Facts<'_>) -> Option<&Play> {
        self.of(event)
            .iter()
            .rev()
            .find(|entry| entry.matches.accepts(facts))
            .and_then(|entry| entry.play.as_ref())
    }

    /// Everything it may play, for what loads and checks the folders.
    pub(crate) fn plays(&self) -> impl Iterator<Item = (&'static str, &Play)> {
        EVENTS.iter().flat_map(|(name, event)| {
            self.of(*event)
                .iter()
                .filter_map(|entry| entry.play.as_ref())
                .map(move |play| (*name, play))
        })
    }

    /// `on`, or why it is refused, naming the key.
    /// `tests::what_on_cannot_read_is_refused_at_its_key`.
    pub(crate) fn parse(on: &Doc) -> Result<Self, String> {
        let fields = match on {
            Doc::Bool(false) => return Ok(Self::default()),
            Doc::Table(DocTable { list, fields, .. }) if list.is_empty() => fields,
            _ => {
                return Err(
                    "`effects.on` is a table of `open`, `close`, `move` and `resize`".to_owned(),
                );
            }
        };
        let keys = EVENTS.map(|(name, _)| name);
        let mut read = Self::default();
        for (key, value) in fields {
            let Some((name, event)) = EVENTS.iter().find(|(name, _)| name == key) else {
                return Err(format!(
                    "`effects.on` has no `{key}`: {}{}",
                    keys.join(", "),
                    meant(key, &keys)
                ));
            };
            let entries =
                entries(value, *event).map_err(|why| format!("`effects.on.{name}`: {why}"))?;
            match event {
                Event::Open => read.open = entries,
                Event::Close => read.close = entries,
                Event::Move => read.moving = entries,
                Event::Resize => read.resize = entries,
            }
        }
        Ok(read)
    }
}

/// One event's entries: none for `false`, a link is one for every window, a list
/// of tables is its own.
fn entries(value: &Doc, event: Event) -> Result<Vec<Entry>, String> {
    let listed = match value {
        Doc::Bool(false) => return Ok(Vec::new()),
        Doc::Table(DocTable { list, fields, .. })
            if fields.is_empty() && matches!(list.first(), Some(Doc::Table(_))) =>
        {
            list
        }
        _ => {
            return Ok(vec![Entry {
                matches: Match::default(),
                play: play(value, event)?,
            }]);
        }
    };
    listed
        .iter()
        .enumerate()
        .map(|(index, each)| {
            entry(each, event).map_err(|why| format!("entry {}: {why}", index + 1))
        })
        .collect()
}

/// One `{ match = …, effect = … }`.
fn entry(each: &Doc, event: Event) -> Result<Entry, String> {
    const KEYS: [&str; 2] = ["match", "effect"];
    let Doc::Table(DocTable { list, fields, .. }) = each else {
        return Err("it is a table: { match = …, effect = … }".to_owned());
    };
    if !list.is_empty() {
        return Err(
            "an event plays one effect, not a chain; for some windows write { match = …, effect = { \"burn\" } }"
                .to_owned(),
        );
    }
    if let Some(key) = fields.keys().find(|key| !KEYS.contains(&key.as_str())) {
        return Err(format!(
            "it has no key `{key}`: match or effect{}",
            meant(key, &KEYS)
        ));
    }
    let matches = match fields.get("match") {
        None => Match::default(),
        Some(matched) => read_match(matched, &Part::Pane)?,
    };
    let effect = fields
        .get("effect")
        .ok_or("it needs `effect`: an effect, or false")?;
    Ok(Entry {
        matches,
        play: play(effect, event)?,
    })
}

/// `false`, or a link: a name, or a table whose `[1]` is the name.
pub(super) fn play(value: &Doc, event: Event) -> Result<Option<Play>, String> {
    if matches!(value, Doc::Bool(false)) {
        return Ok(None);
    }
    let (mut link, _) = read_link(value, false).map_err(|(_, why)| why)?;
    let mut take = |name: &str| {
        let at = link.params.iter().position(|(param, _)| param == name)?;
        Some(link.params.remove(at).1)
    };
    let number = |name: &str, value: Option<Value>, within: std::ops::RangeInclusive<f64>| {
        let number = match value {
            None => return Ok(None),
            Some(Value::Number(number)) => number,
            #[expect(clippy::cast_precision_loss, reason = "a configured number")]
            Some(Value::Int(int)) => int as f64,
            Some(_) => f64::NAN,
        };
        if within.contains(&number) {
            Ok(Some(number))
        } else {
            Err(format!(
                "`{name}` is a number from {} to {}",
                within.start(),
                within.end()
            ))
        }
    };
    let ms = number("duration", take("duration"), 0.0..=MOST_MS)?;
    let easing = match take("easing") {
        None => None,
        Some(Value::Word(name)) => Some(Curve::from_name(&name).ok_or_else(|| {
            let names: Vec<&str> = Curve::all().iter().map(|(name, _)| *name).collect();
            format!(
                "`{name}` is not a curve: {}{}",
                names.join(", "),
                meant(&name, &names)
            )
        })?),
        Some(_) => return Err("`easing` is a curve's name, such as \"outCubic\"".to_owned()),
    };
    let axis = match take("axis") {
        None => None,
        Some(Value::Word(name)) => Some(
            solium_effects::Axis::from_name(&name).ok_or("`axis` is down, up, left or right")?,
        ),
        Some(_) => return Err("`axis` is down, up, left or right".to_owned()),
    };
    let perspective = number("perspective", take("perspective"), LENSES)?;
    // A move's own, which are its effect's params anywhere else.
    let mut spring = Spring::critical(STIFFNESS);
    let mut glide = false;
    if event == Event::Move {
        if let Some(stiffness) = number("stiffness", take("stiffness"), 1.0..=100_000.0)? {
            spring = Spring::critical(stiffness);
        }
        if let Some(damping) = number("damping", take("damping"), 0.1..=10_000.0)? {
            spring.damping = damping;
        }
        glide = match take("glide") {
            None => false,
            Some(Value::Bool(yes)) => yes,
            Some(_) => return Err("`glide` is true or false".to_owned()),
        };
    }
    Ok(Some(Play {
        effect: link.effect,
        params: link.params,
        duration: ms.map(|ms| Duration::from_secs_f64(ms / 1000.0)),
        easing,
        bleed: link.extents.bleed,
        perspective,
        axis,
        spring,
        glide,
    }))
}

#[cfg(test)]
mod tests {
    use super::{Event, Spring, Transitions};
    use crate::effect::rules::Facts;

    fn read(lua: &str) -> Result<Transitions, String> {
        Transitions::parse(&crate::script::doc::tests::doc(lua))
    }

    fn app(app_id: &str) -> Facts<'_> {
        Facts {
            app_id,
            ..Facts::default()
        }
    }

    #[test]
    fn a_link_gives_the_engine_its_timing_and_the_effect_its_params() {
        let on = read(
            r#"{ open = "burn", close = { "fold", duration = 400, easing = "inOutCubic", bleed = 48, perspective = 900, axis = "up", creases = 3 } }"#,
        )
        .expect("parses");
        let open = on.play(Event::Open, &app("kitty")).expect("plays");
        assert_eq!((open.effect.as_str(), open.duration), ("burn", None));
        let close = on.play(Event::Close, &app("kitty")).expect("plays");
        assert_eq!(close.duration, Some(std::time::Duration::from_millis(400)));
        assert_eq!(close.easing, Some(solium_animation::Curve::InOutCubic));
        assert_eq!((close.bleed, close.perspective), (Some(48.0), Some(900.0)));
        assert_eq!(close.axis, Some(solium_effects::Axis::Up));
        assert_eq!(
            close.params,
            [("creases".to_owned(), solium_effects::spec::Value::Int(3))]
        );
        let effects: Vec<_> = on.plays().map(|(on, play)| (on, &*play.effect)).collect();
        assert_eq!(effects, [("open", "burn"), ("close", "fold")]);
    }

    /// **The later entry that matches wins**, `false` among them, and a
    /// window none matches plays nothing.
    #[test]
    fn the_later_entry_that_matches_wins() {
        let on = read(
            r#"{ close = {
                { match = { app_id = "k*" }, effect = "burn" },
                { match = { app_id = "kitty" }, effect = false },
                { match = { app_id = "mpv" }, effect = { "fold", duration = 300 } },
            } }"#,
        )
        .expect("parses");
        let close = |app_id| {
            on.play(Event::Close, &app(app_id))
                .map(|play| play.effect.as_str())
        };
        assert_eq!(close("krita"), Some("burn"));
        assert_eq!(close("kitty"), None);
        assert_eq!(close("mpv"), Some("fold"));
        assert_eq!(close("foot"), None);
        assert!(on.play(Event::Open, &app("krita")).is_none());
    }

    #[test]
    fn with_nothing_configured_nothing_plays() {
        let on = read("{ open = false }").expect("parses");
        for event in [Event::Open, Event::Close, Event::Move, Event::Resize] {
            assert!(!on.any(event) && !Transitions::default().any(event));
        }
        assert!(on.play(Event::Open, &app("kitty")).is_none());
    }

    /// **A move's spring is critically damped unless it says**, whatever its
    /// stiffness, and its keys are an effect's params at any other event.
    #[test]
    fn a_moves_spring_is_critically_damped_unless_it_says() {
        let on = read(r#"{ move = { "cloth", stiffness = 100 }, open = { "x", stiffness = 9 } }"#)
            .expect("parses");
        let cloth = on.play(Event::Move, &app("")).expect("plays");
        assert_eq!(
            cloth.spring,
            Spring {
                stiffness: 100.0,
                damping: 20.0
            }
        );
        assert!(!cloth.glide && cloth.params.is_empty());
        let on = read(r#"{ move = { "cloth", damping = 5, glide = true } }"#).expect("parses");
        let cloth = on.play(Event::Move, &app("")).expect("plays");
        assert!(cloth.glide && (cloth.spring.damping - 5.0).abs() < 1e-9);
    }

    #[test]
    fn what_on_cannot_read_is_refused_at_its_key() {
        for (lua, said) in [
            (r#"{ opne = "burn" }"#, "did you mean `open`"),
            (r#"{ open = true }"#, "`effects.on.open`"),
            (r#"{ open = { "burn", duration = -1 } }"#, "`duration`"),
            (r#"{ open = { "burn", easing = "outCubi" } }"#, "outCubic"),
            (r#"{ open = { "burn", axis = "auto" } }"#, "`axis`"),
            (r#"{ open = { "burn", perspective = 3 } }"#, "`perspective`"),
            (r#"{ move = { "cloth", stiffness = 0 } }"#, "`stiffness`"),
            (r#"{ move = { "cloth", glide = 3 } }"#, "`glide`"),
            (
                r#"{ close = { { match = { app = "x" }, effect = false } } }"#,
                "entry 1",
            ),
            (
                r#"{ close = { { { "burn" }, { "tint" } } } }"#,
                "one effect",
            ),
            (r#"{ close = { { match = "*" } } }"#, "needs `effect`"),
            (r#"{ "burn" }"#, "`effects.on` is a table"),
        ] {
            let refused = read(lua).expect_err(lua);
            assert!(refused.contains(said), "{lua}: {refused}");
        }
    }
}
