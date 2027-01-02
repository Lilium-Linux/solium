//! `seats`: a pointer and a keyboard of their own for more people, and whether
//! a program may move any (`crate::seats`).

use super::read;
use crate::input::devices::DeviceMatch;
use crate::script::doc::{Doc, describe};
use crate::seats::{Asked, Declared};

/// The list is a seat each, and `programs` beside it is the first one's. A
/// row with no name, or one another has, is refused and named in the log: a
/// device must not end up with somebody by a slip.
/// `tests::each_row_is_a_seat_and_one_without_a_name_is_none`.
pub(crate) fn parse(options: &Doc) -> Result<Asked, String> {
    let mut asked = Asked {
        programs: flag(options, "programs", false),
        others: Vec::new(),
    };
    for row in options.list() {
        if !matches!(row, Doc::Table(_)) {
            return Err(read::not_a(row, "table"));
        }
        let name = read::text(row, "name")?.unwrap_or_default();
        if name.is_empty() || asked.others.iter().any(|other| other.name == name) {
            tracing::warn!(
                name,
                "seats: each has a name of its own; leaving this one out"
            );
            continue;
        }
        let mut devices = Vec::new();
        if let Some(rows) = read::table(row, "devices")? {
            for row in rows.list() {
                let device = super::input::device_match(row)?;
                if device == DeviceMatch::default() {
                    tracing::warn!(
                        seat = name,
                        "seats: a device is named by `name`, `vendor` or `product`; leaving it out"
                    );
                    continue;
                }
                devices.push(device);
            }
        }
        asked.others.push(Declared {
            devices,
            cursor: super::cursor::parse(row.get("cursor")),
            bindings: flag(row, "bindings", true),
            programs: flag(row, "programs", false),
            name,
        });
    }
    Ok(asked)
}

fn flag(table: &Doc, key: &str, left: bool) -> bool {
    match table.get(key) {
        Doc::Nil => left,
        Doc::Bool(value) => *value,
        other => {
            tracing::warn!(
                key,
                value = describe(other),
                left,
                "seats: true or false; keeping the default"
            );
            left
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::doc::Table;

    fn table(list: Vec<Doc>, keys: Vec<(&str, Doc)>) -> Doc {
        Doc::Table(Table {
            list,
            fields: keys
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
            ..Table::default()
        })
    }

    #[test]
    fn each_row_is_a_seat_and_one_without_a_name_is_none() {
        let text = |text: &str| Doc::Text(text.to_owned());
        let mouse = table(Vec::new(), vec![("name", text("trackball"))]);
        let any = table(Vec::new(), Vec::new());
        let guest = table(
            Vec::new(),
            vec![
                ("name", text("guest")),
                ("devices", table(vec![mouse, any.clone()], Vec::new())),
                ("bindings", Doc::Bool(false)),
                ("cursor", table(Vec::new(), vec![("size", Doc::Int(48))])),
            ],
        );
        let asked = parse(&table(
            vec![guest.clone(), any, guest],
            vec![("programs", Doc::Bool(true))],
        ))
        .expect("a readable section");
        assert!(asked.programs);
        assert_eq!(asked.others.len(), 1, "no name, and a name taken, are none");
        let guest = &asked.others[0];
        assert_eq!(
            guest.devices.len(),
            1,
            "a device that names nothing would be every device"
        );
        assert_eq!(guest.cursor.size, Some(48));
        assert!(!guest.bindings && !guest.programs);
        assert_eq!(parse(&Doc::Nil), Ok(Asked::default()), "off by default");
    }
}
