//! The keys and buttons a river window manager binds.

use super::protocol::window_management::river_pointer_binding_v1::RiverPointerBindingV1;
use super::protocol::xkb_bindings::river_xkb_binding_v1::RiverXkbBindingV1;

/// River's modifiers, as `river_seat_v1.modifiers` numbers them, and the
/// word a combination spells each with. Mod3 and Mod5 have no word in a
/// combination, so a binding that needs one is not declared.
const MODIFIERS: &[(u32, &str)] = &[(1, "shift"), (4, "ctrl"), (8, "alt"), (64, "super")];

/// The object a river window manager hears its binding on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BindingOf {
    Key(RiverXkbBindingV1),
    Button(RiverPointerBindingV1),
}

/// A binding the river window manager asked for.
#[derive(Debug)]
pub(super) struct Binding {
    pub(super) of: BindingOf,
    /// Its combination, as the compositor spells it; none for one that
    /// needs a modifier a combination has no word for.
    pub(super) combo: Option<String>,
    pub(super) enabled: bool,
    /// Pressed, and not let go yet.
    pub(super) down: bool,
}

impl Binding {
    pub(super) fn press(&mut self) {
        // Held already: the compositor never repeats one of these, and
        // river's `pressed` is a key's going down.
        if std::mem::replace(&mut self.down, true) {
            return;
        }
        match &self.of {
            BindingOf::Key(binding) => binding.pressed(),
            BindingOf::Button(binding) => binding.pressed(),
        }
    }

    /// Let go of, once: whether it was held.
    pub(super) fn release(&mut self) -> bool {
        if !std::mem::take(&mut self.down) {
            return false;
        }
        match &self.of {
            BindingOf::Key(binding) => binding.released(),
            BindingOf::Button(binding) => binding.released(),
        }
        true
    }
}

/// A river binding's combination, as the compositor spells one: its
/// modifiers' words and the name of its key or button.
fn spell(key: &str, modifiers: u32) -> Option<String> {
    let known: u32 = MODIFIERS.iter().map(|(bit, _)| bit).sum();
    if modifiers & !known != 0 {
        return None;
    }
    let mut spelled = String::new();
    for (bit, word) in MODIFIERS {
        if modifiers & bit != 0 {
            spelled.push_str(word);
            spelled.push('+');
        }
    }
    spelled.push_str(key);
    Some(solium_wm_protocol::combo::normalise(&spelled))
}

/// A key's, by its keysym.
pub(super) fn key(keysym: u32, modifiers: u32) -> Option<String> {
    let name = smithay::input::keyboard::xkb::keysym_get_name(keysym.into());
    if name.is_empty() || name == "NoSymbol" {
        return None;
    }
    spell(&name, modifiers)
}

/// A button's, by its evdev code.
pub(super) fn button(code: u32, modifiers: u32) -> Option<String> {
    spell(&solium_wm_protocol::combo::button(code), modifiers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_river_binding_is_spelled_as_the_compositor_spells_a_combination() {
        // super+q: Mod4 is 64, `q` is 0x71.
        assert_eq!(key(0x71, 64).as_deref(), Some("super+q"));
        // shift+super+Return: Return is 0xff0d.
        assert_eq!(key(0xff0d, 64 | 1).as_deref(), Some("shift+super+return"));
        // ctrl+alt+Escape.
        assert_eq!(key(0xff1b, 4 | 8).as_deref(), Some("ctrl+alt+escape"));
        // Mod5 (128) has no word in a combination.
        assert_eq!(key(0x71, 128), None);
        // The left button, and one with no name of its own.
        assert_eq!(button(0x110, 64).as_deref(), Some("super+button-left"));
        assert_eq!(button(0x120, 0).as_deref(), Some("button-288"));
        assert_eq!(button(0x110, 128), None);
    }
}
