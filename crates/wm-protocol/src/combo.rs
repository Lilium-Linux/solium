//! A key combination's one spelling: what a window manager binds and the
//! compositor matches a key against, so the two cannot disagree on whether
//! `shift+super+q` is `super+shift+q`.

/// The buttons of a pointer that have a name, by their number in Linux's
/// input codes.
const BUTTONS: [(u32, &str); 8] = [
    (0x110, "button-left"),
    (0x111, "button-right"),
    (0x112, "button-middle"),
    (0x113, "button-side"),
    (0x114, "button-extra"),
    (0x115, "button-forward"),
    (0x116, "button-back"),
    (0x117, "button-task"),
];

/// What a button of the pointer is called in a combination, where a key's
/// XKB name would be: `button-left`, or `button-` and its number for one
/// with no name.
pub fn button(code: u32) -> String {
    BUTTONS
        .iter()
        .find(|(named, _)| *named == code)
        .map_or_else(|| format!("button-{code}"), |(_, name)| (*name).to_owned())
}

/// Put a key combination into one canonical form.
///
/// So that `shift+super+q` and `super+shift+q` are the same binding. Done in
/// one place and used both when binding and when dispatching, because two
/// spellings of the same key is a bug that only shows up for whoever spelled it
/// the other way.
pub fn normalise(combo: &str) -> String {
    let mut modifiers = Vec::new();
    let mut key = String::new();

    for part in combo.split('+') {
        let part = part.trim().to_ascii_lowercase();
        match part.as_str() {
            "" => {}
            "ctrl" | "control" => modifiers.push("ctrl"),
            "alt" | "meta" => modifiers.push("alt"),
            "shift" => modifiers.push("shift"),
            "super" | "logo" | "win" | "cmd" => modifiers.push("super"),
            // A button written by its number is the button of that name.
            _ => {
                key = match part.strip_prefix("button-").map(str::parse) {
                    Some(Ok(code)) => button(code),
                    _ => part,
                }
            }
        }
    }

    // A fixed order, and each modifier once.
    let mut canonical = String::new();
    for name in ["ctrl", "alt", "shift", "super"] {
        if modifiers.contains(&name) {
            canonical.push_str(name);
            canonical.push('+');
        }
    }
    canonical.push_str(&key);
    canonical
}

#[cfg(test)]
mod tests {
    use super::{button, normalise};

    #[test]
    fn a_combination_has_one_spelling() {
        assert_eq!(normalise("Shift+Super+Q"), "shift+super+q");
        assert_eq!(normalise("super+shift+q"), "shift+super+q");
        assert_eq!(normalise("logo+ctrl+alt+Delete"), "ctrl+alt+super+delete");
        assert_eq!(normalise("Return"), "return");
        assert_eq!(normalise("super+super+t"), "super+t");
    }

    #[test]
    fn a_button_has_one_spelling_by_name_or_by_number() {
        assert_eq!(button(0x110), "button-left");
        assert_eq!(button(0x11f), "button-287");
        assert_eq!(normalise("Super+Button-Left"), "super+button-left");
        assert_eq!(normalise("super+button-272"), "super+button-left");
        assert_eq!(normalise("button-287+shift"), "shift+button-287");
    }
}
