//! `morph`: how a window comes out of an item of a scene and goes back into
//! it (`crate::flight`).

use std::time::Duration;

use crate::flight::Settings;
use crate::script::doc::{Doc, describe};

/// Every key, each at its default when left out, and when it cannot be read,
/// named in the log.
/// `tests::what_cannot_be_read_is_the_default`.
pub(crate) fn settings(options: &Doc) -> Settings {
    let default = Settings::default();
    let number = |value: &Doc, key: &str, least: f64, most: f64, left: f64| match value {
        Doc::Nil => left,
        value => match value
            .number()
            .filter(|number| (least..=most).contains(number))
        {
            Some(number) => number,
            None => {
                tracing::warn!(
                    value = describe(value),
                    "morph.{key} is a number from {least} to {most}; keeping the default, {left}"
                );
                left
            }
        },
    };
    let time = |key: &str, left: Duration| {
        let ms = number(
            options.get(key),
            key,
            0.0,
            10_000.0,
            left.as_secs_f64() * 1e3,
        );
        Duration::from_secs_f64(ms / 1e3)
    };
    let blend = options.get("blend");
    let from = number(blend.get("from"), "blend.from", 0.0, 1.0, default.blend.0);
    let to = number(blend.get("to"), "blend.to", 0.0, 1.0, default.blend.1);
    let blend = if from < to {
        (from, to)
    } else {
        tracing::warn!("morph.blend.from is less than morph.blend.to; keeping the defaults");
        default.blend
    };
    let whole = match options.get("blend").get("whole") {
        Doc::Nil => default.whole,
        value => {
            let left = f64::midpoint(blend.0, blend.1);
            Some(number(value, "blend.whole", 0.0, 1.0, left))
        }
    };
    Settings {
        open: time("open", default.open),
        back: time("back", default.back),
        blend,
        whole,
        tilt: number(options.get("tilt"), "tilt", 0.0, 60.0, default.tilt),
        perspective: number(
            options.get("perspective"),
            "perspective",
            100.0,
            100_000.0,
            default.perspective,
        ),
        lead: number(options.get("lead"), "lead", 0.0, 1.0, default.lead),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::settings;
    use crate::flight::Settings;
    use crate::script::doc::{Doc, Table};

    fn table(pairs: &[(&str, Doc)]) -> Doc {
        Doc::Table(Table {
            fields: pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
            ..Table::default()
        })
    }

    #[test]
    fn what_cannot_be_read_is_the_default() {
        assert_eq!(settings(&Doc::Nil), Settings::default());
        let read = settings(&table(&[
            ("open", Doc::Int(100)),
            ("back", Doc::Bool(true)),
            ("tilt", Doc::Int(0)),
            ("lead", Doc::Num(0.25)),
            (
                "blend",
                table(&[("from", Doc::Num(0.9)), ("to", Doc::Num(0.1))]),
            ),
        ]));
        assert_eq!(
            read,
            Settings {
                open: Duration::from_millis(100),
                tilt: 0.0,
                lead: 0.25,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn a_blend_says_where_the_item_is_whole() {
        let blend = [
            ("from", Doc::Num(0.02)),
            ("whole", Doc::Num(0.2)),
            ("to", Doc::Num(0.9)),
        ];
        let read = settings(&table(&[("blend", table(&blend))]));
        assert_eq!((read.blend, read.whole), ((0.02, 0.9), Some(0.2)));
        let read = settings(&table(&[("blend", table(&[("whole", Doc::Num(7.0))]))]));
        let (from, to) = Settings::default().blend;
        assert_eq!(read.whole, Some(f64::midpoint(from, to)));
    }
}
