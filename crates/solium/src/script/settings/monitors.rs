//! `monitors`: where each screen goes, at what mode, scale and rotation.

use smithay::utils::{Logical, Point};

use super::read;
use crate::{
    script::doc::Doc,
    vrr::{Vrr, When},
};

/// Read the list of rows. A row of the wrong kind, or a number of the wrong
/// kind in one, refuses the list in the words Lua's conversions use; a row
/// with no name is named in the log and left out.
pub(crate) fn parse(rows: &Doc) -> Result<Vec<crate::monitor::Placement>, String> {
    let mut places = Vec::new();
    for row in rows.list() {
        if !matches!(row, Doc::Table(_)) {
            return Err(read::not_a(row, "table"));
        }
        // A row with no name cannot be matched to a connector, and
        // silently dropping it is how a configuration appears to be
        // ignored. Say which row, because the list has no other
        // landmarks.
        let Doc::Text(name) = row.get("name") else {
            tracing::warn!(
                row = places.len() + 1,
                "a monitor with no name -- run `solium --probe` for the ones this \
                 machine has"
            );
            continue;
        };
        let name = name.clone();

        // A position outright, when both halves were given. One half
        // alone is treated as unset rather than as zero: `y = 200` on
        // its own almost certainly means "and leave x alone", and
        // reading the other as 0 would slide the monitor to the left
        // edge of the desk for no stated reason.
        let (x, y) = (
            read::whole::<i32>(row, "x", "i32")?,
            read::whole::<i32>(row, "y", "i32")?,
        );
        let at = match (x, y) {
            (Some(x), Some(y)) => Some(Point::<i32, Logical>::from((x, y))),
            (Some(x), None) => Some(Point::from((x, 0))),
            (None, Some(y)) => Some(Point::from((0, y))),
            (None, None) => None,
        };

        // Or beside another monitor, which is the form that does not
        // go stale when a resolution changes.
        let align = match row.get("align") {
            Doc::Text(name) => crate::monitor::align(name).unwrap_or_default(),
            _ => crate::monitor::Align::default(),
        };
        let mut beside = None;
        for (key, side) in [
            ("right_of", crate::monitor::Side::Right),
            ("left_of", crate::monitor::Side::Left),
            ("above", crate::monitor::Side::Above),
            ("below", crate::monitor::Side::Below),
        ] {
            if let Doc::Text(anchor) = row.get(key) {
                beside = Some((side, anchor.clone(), align));
                break;
            }
        }

        // A mode, written the way every display tool writes one:
        // `"2560x1440@165"`. A table with `w`, `h` and `refresh` does
        // the same thing, for anyone generating a configuration rather
        // than typing it.
        let mode = match row.get("mode") {
            Doc::Text(text) => {
                let text = Some(text.clone());
                match text.as_deref().and_then(crate::monitor::mode) {
                    Some(mode) => mode,
                    None => {
                        tracing::warn!(
                            monitor = name,
                            mode = ?text,
                            "not a mode -- write it as 2560x1440@165, or as one of \
                             best, preferred, widest"
                        );
                        crate::monitor::Wanted::default()
                    }
                }
            }
            mode @ Doc::Table(_) => {
                match (
                    read::whole::<i32>(mode, "w", "i32")?,
                    read::whole::<i32>(mode, "h", "i32")?,
                ) {
                    (Some(width), Some(height)) if width > 0 && height > 0 => {
                        crate::monitor::Wanted::Exact {
                            width,
                            height,
                            refresh: read::whole::<i32>(mode, "refresh", "i32")?,
                        }
                    }
                    _ => {
                        tracing::warn!(
                            monitor = name,
                            "a mode table needs both w and h -- ignoring it"
                        );
                        crate::monitor::Wanted::default()
                    }
                }
            }
            _ => crate::monitor::Wanted::default(),
        };

        let transform = match row.get("transform") {
            Doc::Text(value) => {
                let value = Some(value.clone());
                match value.as_deref().and_then(crate::monitor::transform) {
                    Some(transform) => Some(transform),
                    None => {
                        tracing::warn!(
                            monitor = name,
                            transform = ?value,
                            "not a transform -- one of normal, 90, 180, 270, \
                             flipped, flipped-90, flipped-180, flipped-270"
                        );
                        None
                    }
                }
            }
            // A number is what people write for a rotation, and
            // refusing it over a quotation mark would be pedantry.
            Doc::Int(degrees) => crate::monitor::transform(&degrees.to_string()),
            _ => None,
        };

        let name_for_warning = name.clone();
        places.push(crate::monitor::Placement {
            name,
            at,
            beside,
            mode,
            vrr: vrr(row, &name_for_warning),
            colour: colour(row, &name_for_warning),
            transform,
            enabled: read::flag(row, "enabled").unwrap_or(true),
            primary: read::flag(row, "primary").unwrap_or(false),
            no_connector: read::flag(row, "virtual").unwrap_or(false),
            scale: match row.get("scale") {
                Doc::Num(value) => match crate::monitor::scaling(value) {
                    Some(scale) => scale,
                    None => {
                        tracing::warn!(
                            monitor = name_for_warning,
                            scale = value,
                            "not a sensible scale -- between 0.5 and 8, or \"auto\""
                        );
                        crate::monitor::Scaling::Auto
                    }
                },
                Doc::Int(value) => {
                    #[expect(clippy::cast_precision_loss, reason = "a scale is a small number")]
                    let value = *value as f64;
                    crate::monitor::scaling(&value).unwrap_or(crate::monitor::Scaling::Auto)
                }
                // "auto", and anything unreadable, which means the
                // same thing and has already been warned about.
                _ => crate::monitor::Scaling::Auto,
            },
        });
    }
    Ok(places)
}

/// `vrr`, `true`, `false` or `"fullscreen"`, with `vrr_modeset`, `"on"` or
/// `"off"`, and `vrr_cursor`, `"commit"` or `"frame"`. A word none of them
/// knows is named in the log: under `vrr` the monitor is left alone, and under
/// the other two the default is kept. `tests::vrr_is_read_with_its_two_choices`.
fn vrr(row: &Doc, monitor: &str) -> Option<Vrr> {
    let when = match row.get("vrr") {
        Doc::Text(word) if word == "fullscreen" => When::Fullscreen,
        Doc::Text(word) => {
            tracing::warn!(
                monitor,
                vrr = %word,
                "vrr is true, false or \"fullscreen\"; leaving it alone"
            );
            return None;
        }
        _ if read::flag(row, "vrr")? => When::Always,
        _ => When::Never,
    };
    let mut vrr = Vrr::new(when);
    for (key, value, on, off) in [
        ("vrr_modeset", &mut vrr.fallback_on, "on", "off"),
        ("vrr_cursor", &mut vrr.cursor_commits, "commit", "frame"),
    ] {
        match row.get(key) {
            Doc::Nil => {}
            Doc::Text(word) if word == on => *value = true,
            Doc::Text(word) if word == off => *value = false,
            other => tracing::warn!(
                monitor,
                "{key} is \"{on}\" or \"{off}\", not {}; keeping the default",
                crate::script::doc::describe(other)
            ),
        }
    }
    Some(vrr)
}

/// `hdr`, `max_nits`, `min_nits`, `sdr_white` and `bit_depth`. A number that
/// no display could mean is named in the log and read as unset, as `scale`
/// is, so a typo in one cannot leave a monitor dark.
/// `tests::the_colour_of_a_monitor_is_read_and_checked`.
fn colour(row: &Doc, monitor: &str) -> crate::hdr::Wanted {
    let nits = |key: &str, least: f64| {
        let value = match row.get(key) {
            Doc::Nil => return None,
            value => value,
        };
        let read = value
            .number()
            .filter(|nits| (least..=10_000.0).contains(nits));
        if read.is_none() {
            tracing::warn!(
                monitor,
                key,
                ?value,
                "not a light in nits -- a number from {least} to 10000"
            );
        }
        read
    };
    let default = crate::hdr::Wanted::default();
    let (mut max_nits, min_nits) = (nits("max_nits", 1.0), nits("min_nits", 0.0));
    if let (Some(max), Some(min)) = (max_nits, min_nits)
        && max <= min
    {
        tracing::warn!(
            monitor,
            max,
            min,
            "max_nits is not over min_nits -- ignoring it"
        );
        max_nits = None;
    }
    crate::hdr::Wanted {
        hdr: read::flag(row, "hdr").unwrap_or(default.hdr),
        max_nits,
        min_nits,
        sdr_white: nits("sdr_white", 1.0).unwrap_or(default.sdr_white),
        bit_depth: match row.get("bit_depth") {
            Doc::Nil | Doc::Int(8) => 8,
            Doc::Int(10) => 10,
            value => {
                tracing::warn!(monitor, ?value, "not a bit_depth -- 8 or 10");
                default.bit_depth
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::doc::tests::doc;

    /// **`vrr` takes `"fullscreen"` beside the two it took**, and each of its
    /// two choices changes one thing and keeps its default under a word it
    /// does not know.
    #[test]
    fn vrr_is_read_with_its_two_choices() {
        let fullscreen = Vrr::new(When::Fullscreen);
        for (row, wanted) in [
            ("", None),
            ("vrr = true", Some(Vrr::new(When::Always))),
            ("vrr = false", Some(Vrr::new(When::Never))),
            (r#"vrr = "fullscreen""#, Some(fullscreen)),
            (r#"vrr = "sometimes""#, None),
            (
                r#"vrr = "fullscreen", vrr_modeset = "off""#,
                Some(Vrr {
                    fallback_on: false,
                    ..fullscreen
                }),
            ),
            (
                r#"vrr = "fullscreen", vrr_cursor = "frame", vrr_modeset = 3"#,
                Some(Vrr {
                    cursor_commits: false,
                    ..fullscreen
                }),
            ),
        ] {
            let places = parse(&doc(&format!("{{ {{ name = \"DP-1\", {row} }} }}")))
                .expect("the rows are read");
            assert_eq!(
                places
                    .into_iter()
                    .map(|place| place.vrr)
                    .collect::<Vec<_>>(),
                [wanted],
                "{row}"
            );
        }
    }

    fn read(row: &str) -> crate::hdr::Wanted {
        let doc = doc(&format!("{{ {{ name = 'DP-1', {row} }} }}"));
        parse(&doc).expect("a list of rows")[0].colour
    }

    #[test]
    fn the_colour_of_a_monitor_is_read_and_checked() {
        assert_eq!(read(""), crate::hdr::Wanted::default());
        assert!(!read("").hdr, "off unless asked for");
        assert_eq!(
            read("hdr = true, max_nits = 1000, min_nits = 0.05, sdr_white = 250, bit_depth = 10"),
            crate::hdr::Wanted {
                hdr: true,
                max_nits: Some(1000.0),
                min_nits: Some(0.05),
                sdr_white: 250.0,
                bit_depth: 10,
            }
        );
        for wrong in [
            "max_nits = -1",
            "max_nits = 20000",
            "max_nits = 'bright'",
            "max_nits = 1, min_nits = 2",
            "sdr_white = 0",
            "bit_depth = 12",
        ] {
            let said = read(wrong);
            assert_eq!(said.max_nits, None, "{wrong}");
            assert!((said.sdr_white - 203.0).abs() < f64::EPSILON, "{wrong}");
            assert_eq!(said.bit_depth, 8, "{wrong}");
        }
    }
}
