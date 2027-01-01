//! `sol.matcher`: a window rule's `match`, read once and asked of a window.
//!
//! The words and the facts are the ones an effect rule matches a window by
//! (`solium_effects::matching`), and those `sol.windows()` says beside them
//! that only a rule about where a window goes has a use for.

use mlua::{Lua, Table, Value};
use solium_effects::matching::{Glob, WINDOW_FLAGS, WINDOW_WORDS};

/// What a window rule matches on besides what an effect rule does.
const MORE_WORDS: [&str; 4] = ["class", "instance", "x11_type", "content_type"];
const MORE_FLAGS: [&str; 2] = ["modal", "accepts_input"];

enum Test {
    Word(Glob),
    Flag(bool),
}

/// Every key a `match` may have, words first.
fn keys() -> impl Iterator<Item = &'static str> {
    words().chain(flags())
}

fn words() -> impl Iterator<Item = &'static str> {
    WINDOW_WORDS.into_iter().chain(MORE_WORDS)
}

fn flags() -> impl Iterator<Item = &'static str> {
    WINDOW_FLAGS.into_iter().chain(MORE_FLAGS)
}

/// Read a `match`, or say what is wrong with it.
/// `tests::a_match_that_cannot_be_read_says_why`.
fn read(given: &Value) -> Result<Vec<(&'static str, Test)>, String> {
    let table = match given {
        Value::String(word) if word.to_string_lossy() == "*" => return Ok(Vec::new()),
        Value::Table(table) => table,
        other => {
            return Err(format!(
                "`match` is \"*\" or a table such as {{ app_id = \"mpv\" }}, not {}",
                other.type_name()
            ));
        }
    };
    let mut tests = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|err| err.to_string())?;
        let name = match &key {
            Value::String(name) => name.to_string_lossy(),
            _ => return Err("`match` has names for keys, such as `app_id`".to_owned()),
        };
        let Some(key) = keys().find(|known| *known == name) else {
            let known: Vec<&str> = keys().collect();
            let meant = solium_effects::spec::nearest(&name, &known)
                .map(|meant| format!("; did you mean `{meant}`?"))
                .unwrap_or_default();
            return Err(format!(
                "`match` has no key `{name}`: {}{meant}",
                known.join(", ")
            ));
        };
        let test = match (&value, flags().any(|flag| flag == key)) {
            (Value::Boolean(on), true) => Test::Flag(*on),
            (Value::String(word), false) => Test::Word(Glob::word(&word.to_string_lossy())?),
            (_, flag) => {
                return Err(format!(
                    "`match.{key}` is {}, not {}",
                    if flag { "true or false" } else { "a string" },
                    value.type_name()
                ));
            }
        };
        tests.push((key, test));
    }
    Ok(tests)
}

/// Whether a row of `sol.windows()` is what every test asks for. A word the
/// row does not have, such as a Wayland window's `class`, is empty.
fn answers(tests: &[(&'static str, Test)], window: &Table) -> mlua::Result<bool> {
    for (key, test) in tests {
        let matched = match test {
            Test::Word(glob) => glob.matches(
                &window
                    .get::<Option<mlua::LuaString>>(*key)?
                    .map(|word| word.to_string_lossy())
                    .unwrap_or_default(),
            ),
            Test::Flag(on) => window.get::<Option<bool>>(*key)?.unwrap_or(false) == *on,
        };
        if !matched {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn register(lua: &Lua, sol: &Table) -> mlua::Result<()> {
    // `tests::a_matcher_answers_for_a_window_by_every_key_it_was_given`.
    sol.set(
        "matcher",
        lua.create_function(|lua, given: Value| {
            let tests = read(&given).map_err(mlua::Error::runtime)?;
            lua.create_function(move |_, window: Table| answers(&tests, &window))
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua() -> Lua {
        let lua = Lua::new();
        let sol = lua.create_table().expect("a table");
        register(&lua, &sol).expect("registers");
        lua.globals().set("sol", sol).expect("sets");
        lua
    }

    #[test]
    fn a_matcher_answers_for_a_window_by_every_key_it_was_given() {
        let lua = lua();
        let asked = |chunk: &str| lua.load(chunk).eval::<bool>().expect(chunk);
        let window = "{ app_id = 'org.gnome.Nautilus', title = 'Home', modal = true }";
        for (given, says) in [
            ("'*'", true),
            ("{ app_id = 'org.gnome.*' }", true),
            ("{ app_id = 'org.gnome.*', title = 'Away' }", false),
            ("{ app_id = 'org.gnome.*', modal = true }", true),
            ("{ modal = false }", false),
            // What the row does not say is empty, or false.
            ("{ class = 'steam' }", false),
            ("{ fullscreen = false }", true),
        ] {
            assert_eq!(
                asked(&format!("return sol.matcher({given})({window})")),
                says,
                "{given}"
            );
        }
    }

    #[test]
    fn a_match_that_cannot_be_read_says_why() {
        let lua = lua();
        for (given, says) in [
            ("{ appid = 'mpv' }", "did you mean `app_id`"),
            ("{ app_id = 'a*b' }", "only ends a prefix"),
            ("{ app_id = true }", "a string"),
            ("{ modal = 'yes' }", "true or false"),
            ("7", "such as { app_id"),
            ("{ 'mpv' }", "names for keys"),
        ] {
            let said = lua
                .load(format!("sol.matcher({given})"))
                .exec()
                .expect_err(given)
                .to_string();
            assert!(said.contains(says), "{given}: {said}");
        }
    }
}
