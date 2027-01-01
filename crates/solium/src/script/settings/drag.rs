//! `drag`: how what a drag and drop carries is held, how it moves, and the
//! scenes drawn with it (`crate::drag`).

use std::time::Duration;

use solium_animation::Curve;

use crate::drag::motion::{Anchor, Follow, Moment, Motions, Refused, Tilt};
use crate::drag::{Scenes, Settings};
use crate::script::doc::{Doc, describe};

/// The longest a pick-up, a drop or a refusal plays, in milliseconds.
const MOMENT_MAX_MS: f64 = 5000.0;

/// The longest an icon waits for its application to put it in place.
const WAIT_MAX_MS: f64 = 1000.0;

/// Read the section. A key left out keeps its default, which for every motion
/// is none, and one of the wrong kind is named in the log and keeps its
/// default too: a drag that cannot be read as written is drawn plainly, never
/// a configuration that does not load.
/// `tests::what_drag_says_is_what_is_read`,
/// `tests::what_drag_cannot_say_keeps_its_default`.
pub(crate) fn parse(options: &Doc) -> Settings {
    let plain = Motions::default();
    let motions = Motions {
        anchor: anchor(options.get("anchor")),
        scale: within(options, "drag", "scale", (0.05, 10.0), plain.scale),
        opacity: within(options, "drag", "opacity", (0.0, 1.0), plain.opacity),
        pick_up: moment(options.get("pick_up"), "drag.pick_up", 160.0),
        follow: group(options.get("follow"), "drag.follow").map(|follow| Follow {
            stiffness: within(follow, "drag.follow", "stiffness", SPRINGS, 420.0),
            damping: within(follow, "drag.follow", "damping", SPRINGS, 41.0),
        }),
        tilt: group(options.get("tilt"), "drag.tilt").map(|tilt| Tilt {
            turn: within(tilt, "drag.tilt", "turn", (-80.0, 80.0), 18.0),
            lean: within(tilt, "drag.tilt", "lean", (-180.0, 180.0), 6.0),
            speed: within(tilt, "drag.tilt", "speed", (1.0, 1e6), 1600.0),
            perspective: within(tilt, "drag.tilt", "perspective", (50.0, 1e5), 800.0),
            stiffness: within(tilt, "drag.tilt", "stiffness", SPRINGS, 180.0),
            damping: within(tilt, "drag.tilt", "damping", SPRINGS, 27.0),
        }),
        drop: moment(options.get("drop"), "drag.drop", 160.0),
        refused: moment(options.get("refused"), "drag.refused", 320.0).map(|moment| Refused {
            moment,
            back: match options.get("refused").get("back") {
                Doc::Nil => true,
                Doc::Bool(back) => *back,
                value => {
                    wrong("drag.refused.back", value, "true or false");
                    true
                }
            },
        }),
    };
    let wait = within(options, "drag", "wait", (0.0, WAIT_MAX_MS), 50.0);
    Settings {
        motions,
        wait: Duration::from_secs_f64(wait / 1000.0),
        size: size(options.get("size")),
        scenes: scenes(options.get("scene")),
    }
}

/// What a spring's stiffness and damping may be.
const SPRINGS: (f64, f64) = (1.0, 100_000.0);

fn wrong(key: &str, value: &Doc, takes: &str) {
    tracing::warn!(
        value = describe(value),
        "{key} is {takes}; keeping the default"
    );
}

/// A table that may be `false`, which is none of it, as leaving it out is.
fn group<'a>(value: &'a Doc, key: &str) -> Option<&'a Doc> {
    match value {
        Doc::Nil | Doc::Bool(false) => None,
        Doc::Table(_) => Some(value),
        value => {
            wrong(key, value, "a table, or false");
            None
        }
    }
}

/// A number of `table`'s in `least..=most`, or `or`.
fn within(table: &Doc, group: &str, key: &str, (least, most): (f64, f64), or: f64) -> f64 {
    match table.get(key) {
        Doc::Nil => or,
        value => match value.number() {
            Some(number) if (least..=most).contains(&number) => number,
            _ => {
                wrong(
                    &format!("{group}.{key}"),
                    value,
                    &format!("a number from {least} to {most}"),
                );
                or
            }
        },
    }
}

fn anchor(value: &Doc) -> Anchor {
    const TAKES: &str = "\"client\", \"pointer\", \"centre\" or { x = 0.5, y = 0.5 }";
    match value {
        Doc::Nil => Anchor::Client,
        Doc::Text(name) => match name.as_str() {
            "client" => Anchor::Client,
            "pointer" => Anchor::Pointer,
            "centre" | "center" => Anchor::Centre,
            _ => {
                wrong("drag.anchor", value, TAKES);
                Anchor::Client
            }
        },
        Doc::Table(_) => {
            let share = |key: &str, index: usize| {
                let held = match value.get(key) {
                    Doc::Nil => value.list().get(index).unwrap_or(&Doc::Nil),
                    held => held,
                };
                held.number().filter(|share| (-10.0..=10.0).contains(share))
            };
            if let (Some(x), Some(y)) = (share("x", 0), share("y", 1)) {
                Anchor::At(x, y)
            } else {
                wrong("drag.anchor", value, TAKES);
                Anchor::Client
            }
        }
        value => {
            wrong("drag.anchor", value, TAKES);
            Anchor::Client
        }
    }
}

/// A moment, its opacity 0 unless it says, which is fading in or out.
fn moment(value: &Doc, key: &str, lasting: f64) -> Option<Moment> {
    let table = group(value, key)?;
    let ms = within(table, key, "duration", (0.0, MOMENT_MAX_MS), lasting);
    let curve = match table.get("easing") {
        Doc::Nil => Curve::OutCubic,
        value => value.text().and_then(Curve::from_name).unwrap_or_else(|| {
            let names: Vec<&str> = Curve::all().iter().map(|(name, _)| *name).collect();
            wrong(&format!("{key}.easing"), value, &names.join(", "));
            Curve::OutCubic
        }),
    };
    Some(Moment {
        scale: within(table, key, "scale", (0.0, 10.0), 1.0),
        opacity: within(table, key, "opacity", (0.0, 1.0), 0.0),
        duration: Duration::from_secs_f64(ms / 1000.0),
        curve,
    })
}

/// The largest the box of a drag with no icon is, in logical pixels.
const SIZE_MAX: f64 = 2048.0;

fn size(value: &Doc) -> Option<(i32, i32)> {
    const TAKES: &str = "{ w = 64, h = 64 }, each side from 1 to 2048";
    if value.is_nil() {
        return None;
    }
    let side = |key: &str, index: usize| {
        let held = match value.get(key) {
            Doc::Nil => value.list().get(index).unwrap_or(&Doc::Nil),
            held => held,
        };
        #[expect(clippy::cast_possible_truncation, reason = "from 1 to 2048")]
        held.number()
            .filter(|side| (1.0..=SIZE_MAX).contains(side))
            .map(|side| side.round() as i32)
    };
    let read = side("w", 0).zip(side("h", 1));
    if read.is_none() {
        wrong("drag.size", value, TAKES);
    }
    read
}

/// The scenes: a name alone is the one in front.
fn scenes(value: &Doc) -> Scenes {
    let mut read = Scenes::default();
    match value {
        Doc::Nil | Doc::Bool(false) => {}
        Doc::Text(name) => read.front = Some(name.clone()),
        Doc::Table(_) => {
            let named = |key: &str| match value.get(key) {
                Doc::Nil | Doc::Bool(false) => None,
                Doc::Text(name) if !name.is_empty() => Some(name.clone()),
                held => {
                    wrong(&format!("drag.scene.{key}"), held, "a QML file's name");
                    None
                }
            };
            read.behind = named("behind");
            read.front = named("front");
            read.replace = named("replace");
            read.margin = within(value, "drag.scene", "margin", (0.0, 1024.0), 0.0);
        }
        value => wrong("drag.scene", value, "a QML file's name or a table"),
    }
    read
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::doc::tests::doc;

    #[test]
    fn what_drag_says_is_what_is_read() {
        let read = parse(&doc(
            r#"{ anchor = { x = 0.25, y = 1 }, scale = 1.5, opacity = 0.9,
                 pick_up = { scale = 0.5, duration = 200, easing = "linear" },
                 follow = { stiffness = 300, damping = 30 },
                 tilt = { turn = 25, lean = 0, speed = 900, perspective = 500, stiffness = 90, damping = 15 },
                 drop = { scale = 0, opacity = 1, duration = 90 },
                 refused = { back = false },
                 size = { w = 48, h = 32 },
                 scene = { behind = "a.qml", replace = "b.qml", margin = 24 } }"#,
        ));
        let motions = read.motions;
        assert_eq!(motions.anchor, Anchor::At(0.25, 1.0));
        assert_eq!((motions.scale, motions.opacity), (1.5, 0.9));
        assert_eq!(
            motions.pick_up,
            Some(Moment {
                scale: 0.5,
                opacity: 0.0,
                duration: Duration::from_millis(200),
                curve: Curve::Linear,
            })
        );
        assert_eq!(
            motions.follow,
            Some(Follow {
                stiffness: 300.0,
                damping: 30.0
            })
        );
        assert_eq!(
            motions.tilt,
            Some(Tilt {
                turn: 25.0,
                lean: 0.0,
                speed: 900.0,
                perspective: 500.0,
                stiffness: 90.0,
                damping: 15.0,
            })
        );
        let drop = motions.drop.expect("a drop");
        assert_eq!((drop.scale, drop.opacity), (0.0, 1.0));
        let refused = motions.refused.expect("a refusal");
        assert!(!refused.back);
        assert_eq!(refused.moment.duration, Duration::from_millis(320));
        assert_eq!(read.size, Some((48, 32)));
        assert_eq!(
            read.scenes,
            Scenes {
                behind: Some("a.qml".to_owned()),
                front: None,
                replace: Some("b.qml".to_owned()),
                margin: 24.0,
            }
        );
        assert_eq!(
            parse(&doc(
                r#"{ scene = "x.qml", anchor = "centre", refused = {} }"#
            ))
            .scenes
            .front
            .as_deref(),
            Some("x.qml")
        );
        assert!(
            parse(&doc("{ refused = {} }"))
                .motions
                .refused
                .is_some_and(|refused| refused.back),
            "a refused drag flies back unless it says not to"
        );
    }

    #[test]
    fn what_drag_cannot_say_keeps_its_default() {
        for nothing in [
            "{}",
            r#"{ pick_up = false, follow = false, tilt = false, drop = false, refused = false, scene = false }"#,
            r#"{ anchor = "middle", scale = "big", opacity = 3, pick_up = true, follow = 7, size = { w = 0, h = 4 }, scene = 4 }"#,
            r#"{ anchor = { x = 1 }, scene = { front = 4, margin = -1 } }"#,
        ] {
            assert_eq!(parse(&doc(nothing)), Settings::default(), "{nothing}");
        }
    }
}
