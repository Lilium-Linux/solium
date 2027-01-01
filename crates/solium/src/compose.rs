//! Dead keys and the compose key, for the keys a scene of Solium's is given.
//!
//! An application composes for itself, from the keys it is sent; a scene is
//! given characters, so the compositor does it: `dead_acute` and then `e`
//! types one `é`, and so does a sequence of the user's own in `~/.XCompose`.
//! The keys of Solium's own lock go through it too, or a password with an
//! `é` in it could not be typed there.

use smithay::input::keyboard::{Keysym, xkb};

/// What a press comes to once it is composed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Composed {
    /// The key is itself: it is no part of a sequence.
    Itself,
    /// It is part of a sequence, and types nothing of its own.
    Part,
    /// It ends one, which types this.
    Text(String),
}

/// The sequence under way.
#[derive(Default)]
pub(crate) struct Compose {
    /// `None` until it is read, and inside, `None` for a locale with no
    /// sequences.
    state: Option<Option<xkb::compose::State>>,
}

impl std::fmt::Debug for Compose {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        to.debug_struct("Compose")
            .field("read", &self.state.is_some())
            .finish_non_exhaustive()
    }
}

/// The locale whose sequences are read, as every toolkit chooses it.
fn locale(var: impl Fn(&str) -> Option<String>) -> String {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(var)
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "C".to_owned())
}

impl Compose {
    /// Read the locale's sequences. Once, at startup, since the file is half
    /// a megabyte and the first key a scene is given would wait for it.
    pub(crate) fn read(&mut self) {
        let locale = locale(|name| std::env::var(name).ok());
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let table = xkb::compose::Table::new_from_locale(
            &context,
            std::ffi::OsStr::new(&locale),
            xkb::compose::COMPILE_NO_FLAGS,
        );
        if table.is_err() {
            tracing::info!(locale, "no compose sequences for this locale");
        }
        self.state = Some(
            table
                .ok()
                .map(|table| xkb::compose::State::new(&table, xkb::compose::STATE_NO_FLAGS)),
        );
    }

    /// What pressing `sym` comes to. A modifier is no part of a sequence and
    /// does not end one.
    /// `tests::a_dead_key_and_a_letter_are_one_character`.
    pub(crate) fn press(&mut self, sym: Keysym) -> Composed {
        use xkb::compose::{FeedResult, Status};
        if self.state.is_none() {
            self.read();
        }
        let Some(state) = self.state.as_mut().and_then(Option::as_mut) else {
            return Composed::Itself;
        };
        if matches!(state.feed(sym), FeedResult::Ignored) {
            return Composed::Itself;
        }
        match state.status() {
            Status::Nothing => Composed::Itself,
            Status::Composing => Composed::Part,
            Status::Composed => {
                let text = state.utf8().unwrap_or_default();
                state.reset();
                if text.is_empty() {
                    Composed::Part
                } else {
                    Composed::Text(text)
                }
            }
            // A sequence no one has types nothing, its last key included, as
            // in every toolkit.
            Status::Cancelled => {
                state.reset();
                Composed::Part
            }
        }
    }

    /// Drop a sequence part of the way: another field has the keys.
    /// `tests::a_sequence_does_not_go_on_in_another_field`.
    pub(crate) fn reset(&mut self) {
        if let Some(Some(state)) = self.state.as_mut() {
            state.reset();
        }
    }

    /// A table of one test's own.
    #[cfg(test)]
    pub(crate) fn of(table: &str) -> Self {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let table = xkb::compose::Table::new_from_buffer(
            &context,
            table,
            "en_US.UTF-8",
            xkb::compose::FORMAT_TEXT_V1,
            xkb::compose::COMPILE_NO_FLAGS,
        )
        .expect("the sequences are read");
        Self {
            state: Some(Some(xkb::compose::State::new(
                &table,
                xkb::compose::STATE_NO_FLAGS,
            ))),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Compose, Composed, Keysym, locale};

    pub(crate) const TABLE: &str = "<dead_acute> <e> : \"é\" eacute\n\
                                    <Multi_key> <minus> <greater> : \"→\"\n";

    /// **A dead key and a letter are one character**, a longer sequence is
    /// what it types, Shift in the middle of one is no part of it, and one
    /// that is no sequence types nothing and leaves the next key itself.
    #[test]
    fn a_dead_key_and_a_letter_are_one_character() {
        let mut compose = Compose::of(TABLE);
        assert_eq!(compose.press(Keysym::e), Composed::Itself);
        assert_eq!(compose.press(Keysym::dead_acute), Composed::Part);
        assert_eq!(compose.press(Keysym::e), Composed::Text("é".to_owned()));
        assert_eq!(compose.press(Keysym::Multi_key), Composed::Part);
        assert_eq!(compose.press(Keysym::minus), Composed::Part);
        assert_eq!(compose.press(Keysym::Shift_L), Composed::Itself);
        assert_eq!(
            compose.press(Keysym::greater),
            Composed::Text("→".to_owned())
        );
        assert_eq!(compose.press(Keysym::dead_acute), Composed::Part);
        assert_eq!(compose.press(Keysym::x), Composed::Part);
        assert_eq!(compose.press(Keysym::e), Composed::Itself);
    }

    /// **A sequence does not go on in another field.**
    #[test]
    fn a_sequence_does_not_go_on_in_another_field() {
        let mut compose = Compose::of(TABLE);
        assert_eq!(compose.press(Keysym::dead_acute), Composed::Part);
        compose.reset();
        assert_eq!(compose.press(Keysym::e), Composed::Itself);
    }

    /// **The locale is the one a toolkit would choose**, an empty name passed
    /// over.
    #[test]
    fn the_locale_is_the_first_that_is_set() {
        let of = |set: &[(&str, &str)]| {
            locale(|name| {
                set.iter()
                    .find(|(known, _)| *known == name)
                    .map(|(_, value)| (*value).to_owned())
            })
        };
        assert_eq!(
            of(&[("LANG", "bg_BG.UTF-8"), ("LC_ALL", "")]),
            "bg_BG.UTF-8"
        );
        assert_eq!(
            of(&[("LC_CTYPE", "ru_RU.UTF-8"), ("LANG", "C")]),
            "ru_RU.UTF-8"
        );
        assert_eq!(of(&[]), "C");
    }
}
