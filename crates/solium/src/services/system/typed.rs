//! What is being typed into a `SecretField` of a session's scene: the
//! password of the network that is asked for.
//!
//! As at the lock, the characters go from the keyboard into a `Secret` here
//! and nowhere else: the scene is told how many there are, and no scene and
//! no script can read them
//! (`input::tests::a_network_password_is_typed_past_the_scene`). The keys
//! come here only while something asks and the scene holding the keyboard
//! shows a `SecretField`.

use solium_auth::Secret;

use crate::lock_auth::Edit;

#[derive(Default)]
pub(crate) struct Typed {
    asked: bool,
    secret: Secret,
    selected: bool,
}

/// Never what is typed.
impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typed")
            .field("asked", &self.asked)
            .finish_non_exhaustive()
    }
}

impl Typed {
    /// Whether a key is an edit of what is typed: every one but an Escape with
    /// nothing typed, which is the scene's, to close what it has open.
    pub(crate) fn takes(&self, edit: &Edit) -> bool {
        self.asked && !(matches!(edit, Edit::Clear) && self.secret.is_empty())
    }

    /// Whether something asks for a password, and whether it asks anew,
    /// which starts it over.
    pub(crate) fn ask(&mut self, asked: bool, anew: bool) {
        if !asked || anew {
            self.secret.clear();
            self.selected = false;
        }
        self.asked = asked;
    }

    pub(crate) fn asked(&self) -> bool {
        self.asked
    }

    /// What a `SecretField` may know: how many characters, and whether they
    /// are all selected.
    pub(crate) fn shown(&self) -> (usize, bool) {
        (self.secret.chars(), self.selected)
    }

    /// One key. Whether it was Enter, which answers.
    /// `tests::typing_edits_what_is_held_and_enter_answers`.
    pub(crate) fn edit(&mut self, edit: &Edit) -> bool {
        if !self.asked {
            return false;
        }
        match *edit {
            Edit::Submit => return !self.secret.is_empty(),
            Edit::SelectAll => self.selected = !self.secret.is_empty(),
            Edit::Type(c) => {
                if std::mem::take(&mut self.selected) {
                    self.secret.clear();
                }
                let mut bytes = [0_u8; 4];
                let _ = self.secret.push_str(c.encode_utf8(&mut bytes));
                crate::lock_auth::wipe(&mut bytes);
            }
            Edit::Erase if !self.selected => {
                self.secret.pop_char();
            }
            Edit::Erase | Edit::EraseAll | Edit::Clear => {
                self.selected = false;
                self.secret.clear();
            }
        }
        false
    }

    /// What was typed, for the service; nothing is left here.
    pub(crate) fn take(&mut self) -> Secret {
        self.selected = false;
        std::mem::take(&mut self.secret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(typed: &mut Typed, text: &str) {
        for c in text.chars() {
            assert!(!typed.edit(&Edit::Type(c)));
        }
    }

    #[test]
    fn typing_edits_what_is_held_and_enter_answers() {
        let mut typed = Typed::default();
        assert!(!typed.takes(&Edit::Type('a')), "nothing asks");
        typed.ask(true, true);
        assert!(!typed.edit(&Edit::Submit), "nothing typed");
        assert!(!typed.takes(&Edit::Clear), "Escape is the scene's");
        write(&mut typed, "паrole");
        assert_eq!(typed.shown(), (6, false));
        assert!(typed.takes(&Edit::Clear));
        typed.edit(&Edit::Erase);
        assert_eq!(typed.shown(), (5, false));
        assert!(typed.edit(&Edit::Submit));
        assert!(!format!("{typed:?}").contains("aрol"));
        typed.edit(&Edit::SelectAll);
        assert_eq!(typed.shown(), (5, true));
        write(&mut typed, "xy");
        assert_eq!(typed.shown(), (2, false));
        assert_eq!(typed.take().expose(), b"xy");
        assert_eq!(typed.shown(), (0, false));
        // The same question still up keeps what is typed; a new one does not.
        write(&mut typed, "abc");
        typed.ask(true, false);
        assert_eq!(typed.shown(), (3, false));
        typed.ask(true, true);
        assert_eq!(typed.shown(), (0, false));
        write(&mut typed, "abc");
        typed.ask(false, false);
        assert_eq!(typed.shown(), (0, false));
    }
}
