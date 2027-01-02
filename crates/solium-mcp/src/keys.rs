//! What to press for a text or a combination: a keymap with the symbols it
//! needs, and the keys of it.
//!
//! The symbols come with the keymap rather than from the one in force, so a
//! text is typed as it is whatever layout is active, and a letter is where an
//! English keyboard has it, for an application that reads the place.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// A key going down or up, by the kernel's number.
pub(crate) type Press = (u32, bool);

/// The letters, digits and named keys at their places.
const PLACES: &[(&str, u32)] = &[
    ("Escape", 1),
    ("1", 2),
    ("2", 3),
    ("3", 4),
    ("4", 5),
    ("5", 6),
    ("6", 7),
    ("7", 8),
    ("8", 9),
    ("9", 10),
    ("0", 11),
    ("minus", 12),
    ("equal", 13),
    ("BackSpace", 14),
    ("Tab", 15),
    ("q", 16),
    ("w", 17),
    ("e", 18),
    ("r", 19),
    ("t", 20),
    ("y", 21),
    ("u", 22),
    ("i", 23),
    ("o", 24),
    ("p", 25),
    ("bracketleft", 26),
    ("bracketright", 27),
    ("Return", 28),
    ("Control_L", 29),
    ("a", 30),
    ("s", 31),
    ("d", 32),
    ("f", 33),
    ("g", 34),
    ("h", 35),
    ("j", 36),
    ("k", 37),
    ("l", 38),
    ("semicolon", 39),
    ("apostrophe", 40),
    ("grave", 41),
    ("Shift_L", 42),
    ("backslash", 43),
    ("z", 44),
    ("x", 45),
    ("c", 46),
    ("v", 47),
    ("b", 48),
    ("n", 49),
    ("m", 50),
    ("comma", 51),
    ("period", 52),
    ("slash", 53),
    ("Alt_L", 56),
    ("space", 57),
    ("F1", 59),
    ("F2", 60),
    ("F3", 61),
    ("F4", 62),
    ("F5", 63),
    ("F6", 64),
    ("F7", 65),
    ("F8", 66),
    ("F9", 67),
    ("F10", 68),
    ("F11", 87),
    ("F12", 88),
    ("Home", 102),
    ("Up", 103),
    ("Prior", 104),
    ("Left", 105),
    ("Right", 106),
    ("End", 107),
    ("Down", 108),
    ("Next", 109),
    ("Insert", 110),
    ("Delete", 111),
    ("Super_L", 125),
    ("Menu", 127),
];

/// Names people and agents write for keys, and xkb's for them.
const NAMES: &[(&str, &str)] = &[
    ("ctrl", "Control_L"),
    ("control", "Control_L"),
    ("shift", "Shift_L"),
    ("alt", "Alt_L"),
    ("option", "Alt_L"),
    ("super", "Super_L"),
    ("meta", "Super_L"),
    ("cmd", "Super_L"),
    ("command", "Super_L"),
    ("win", "Super_L"),
    ("enter", "Return"),
    ("return", "Return"),
    ("esc", "Escape"),
    ("escape", "Escape"),
    ("tab", "Tab"),
    ("space", "space"),
    ("backspace", "BackSpace"),
    ("delete", "Delete"),
    ("del", "Delete"),
    ("insert", "Insert"),
    ("home", "Home"),
    ("end", "End"),
    ("pageup", "Prior"),
    ("page_up", "Prior"),
    ("pagedown", "Next"),
    ("page_down", "Next"),
    ("up", "Up"),
    ("down", "Down"),
    ("left", "Left"),
    ("right", "Right"),
    ("menu", "Menu"),
];

/// The places a symbol with none of its own may take: the letters, digits and
/// signs, which no application gives a meaning of their own.
fn spare() -> impl Iterator<Item = u32> {
    (2..=13).chain(16..=27).chain(30..=41).chain(43..=53)
}

/// How many different symbols one keymap types.
const SYMBOLS: usize = 47;

fn place(name: &str) -> Option<u32> {
    PLACES
        .iter()
        .find(|(each, _)| *each == name)
        .map(|(_, code)| *code)
}

/// Keys with what each types, plain and with Shift.
fn keymap(keys: &BTreeMap<u32, [String; 2]>) -> String {
    let mut codes = String::new();
    let mut symbols = String::new();
    for (code, [plain, shifted]) in keys {
        let _ = writeln!(codes, "<K{code}> = {};", code + 8);
        let _ = writeln!(symbols, "key <K{code}> {{ [ {plain}, {shifted} ] }};");
    }
    for (modifier, name) in [
        ("Shift", "Shift_L"),
        ("Control", "Control_L"),
        ("Mod1", "Alt_L"),
        ("Mod4", "Super_L"),
    ] {
        if let Some(code) = place(name) {
            let _ = writeln!(codes, "<K{code}> = {};", code + 8);
            let _ = writeln!(
                symbols,
                "key <K{code}> {{ [ {name} ] }};\nmodifier_map {modifier} {{ <K{code}> }};"
            );
        }
    }
    format!(
        "xkb_keymap {{\n\
         xkb_keycodes \"agent\" {{ minimum = 8; maximum = 255;\n{codes}}};\n\
         xkb_types \"agent\" {{ include \"complete\" }};\n\
         xkb_compatibility \"agent\" {{ include \"complete\" }};\n\
         xkb_symbols \"agent\" {{\n{symbols}}};\n}};\n"
    )
}

/// The symbol of a character, as xkb names it.
fn symbol(character: char) -> String {
    match character {
        '\n' | '\r' => "Return".to_owned(),
        '\t' => "Tab".to_owned(),
        character => format!("U{:04X}", u32::from(character)),
    }
}

/// A text as keymaps and the keys pressed under each: as many as it has
/// symbols for. `tests::a_text_is_typed_a_key_a_symbol`.
pub(crate) fn text(text: &str) -> Vec<(String, Vec<Press>)> {
    let mut typed = Vec::new();
    let mut places: BTreeMap<char, u32> = BTreeMap::new();
    let mut presses = Vec::new();
    let finish = |places: &mut BTreeMap<char, u32>, presses: &mut Vec<Press>| {
        let keys = places
            .iter()
            .map(|(character, code)| (*code, [symbol(*character), symbol(*character)]))
            .collect();
        places.clear();
        (keymap(&keys), std::mem::take(presses))
    };
    for character in text.chars().filter(|each| *each != '\r') {
        if !places.contains_key(&character) {
            if places.len() == SYMBOLS {
                typed.push(finish(&mut places, &mut presses));
            }
            let own = match character {
                '\n' => place("Return"),
                '\t' => place("Tab"),
                ' ' => place("space"),
                other => place(&other.to_ascii_lowercase().to_string()),
            };
            let taken = |code: &u32| places.values().any(|each| each == code);
            let Some(code) = own
                .filter(|code| !taken(code))
                .or_else(|| spare().find(|code| !taken(code)))
            else {
                continue;
            };
            places.insert(character, code);
        }
        if let Some(code) = places.get(&character) {
            presses.extend([(*code, true), (*code, false)]);
        }
    }
    if !presses.is_empty() {
        typed.push(finish(&mut places, &mut presses));
    }
    typed
}

/// A combination, `ctrl+shift+t`: its keymap and its keys in order, or why it
/// is none. `tests::a_combination_is_its_keys_in_order`.
pub(crate) fn combination(combo: &str) -> Result<(String, Vec<u32>), String> {
    let mut keys = BTreeMap::new();
    let mut order = Vec::new();
    // `ctrl++` is Control and the plus sign.
    let parts: Vec<&str> = match combo.strip_suffix("++") {
        Some(rest) => rest.split('+').chain(["+"]).collect(),
        None if combo == "+" => vec!["+"],
        None => combo.split('+').collect(),
    };
    let free = |order: &[u32]| spare().find(|code| !order.contains(code));
    for part in parts {
        let part = part.trim();
        let mut characters = part.chars();
        let (Some(first), rest) = (characters.next(), characters.next()) else {
            return Err(format!("{combo:?} names no key between its plus signs"));
        };
        let (code, name) = if rest.is_none() {
            let lower = first.to_lowercase().next().unwrap_or(first);
            let upper = first.to_uppercase().next().unwrap_or(first);
            let code = place(&lower.to_string())
                .or_else(|| free(&order))
                .ok_or_else(|| format!("{combo:?} has too many keys"))?;
            (code, [symbol(lower), symbol(upper)])
        } else {
            let known = NAMES
                .iter()
                .find(|(each, _)| each.eq_ignore_ascii_case(part))
                .map(|(_, name)| *name)
                .or_else(|| {
                    PLACES
                        .iter()
                        .map(|(name, _)| *name)
                        .find(|name| name.eq_ignore_ascii_case(part))
                })
                .unwrap_or(part);
            if !known
                .chars()
                .all(|each| each.is_ascii_alphanumeric() || each == '_')
            {
                return Err(format!("{part:?} is no key's name"));
            }
            let code = place(known)
                .or_else(|| free(&order))
                .ok_or_else(|| format!("{combo:?} has too many keys"))?;
            (code, [known.to_owned(), known.to_owned()])
        };
        if !order.contains(&code) {
            order.push(code);
        }
        // The four modifiers are in every keymap.
        if !matches!(code, 29 | 42 | 56 | 125) {
            keys.insert(code, name);
        }
    }
    Ok((keymap(&keys), order))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_typed_a_key_a_symbol() {
        let typed = text("aAж a\n");
        let [(keymap, presses)] = typed.as_slice() else {
            panic!("one keymap: {}", typed.len());
        };
        assert_eq!(presses.len(), 12, "down and up, each of six");
        assert_eq!(presses[0], (30, true), "the first `a` is where `a` is");
        assert_eq!(presses[0].0, presses[8].0, "and so is the second");
        assert_ne!(presses[2].0, 30, "`A` is a symbol of its own");
        for symbol in ["U0061", "U0041", "U0436", "U0020", "Return"] {
            assert!(keymap.contains(symbol), "{symbol} in {keymap}");
        }
        assert_eq!(text(""), Vec::new());
    }

    #[test]
    fn more_symbols_than_a_keymap_holds_take_another() {
        let many: String = ('а'..='я').chain('А'..='Я').collect();
        let typed = text(&many);
        assert_eq!(typed.len(), 2);
        let pressed: usize = typed.iter().map(|(_, presses)| presses.len()).sum();
        assert_eq!(pressed, many.chars().count() * 2, "none is left out");
    }

    #[test]
    fn a_combination_is_its_keys_in_order() {
        let of = |combo: &str| combination(combo).map(|(_, order)| order);
        assert_eq!(of("ctrl+shift+t"), Ok(vec![29, 42, 20]));
        assert_eq!(of("Return"), Ok(vec![28]));
        assert_eq!(of("Page_Down"), Ok(vec![109]));
        assert_eq!(of("super"), Ok(vec![125]));
        assert_eq!(of("ctrl++").map(|order| order.len()), Ok(2));
        assert!(of("ctrl+").is_err() && of("").is_err());
        assert!(
            of("a]}; key").is_err(),
            "a name never writes the keymap around it"
        );
    }
}
