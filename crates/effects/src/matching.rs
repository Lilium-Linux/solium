//! How a rule's `match` names a window: the words and the facts an effect
//! rule and a window rule both match on.
//!
//! Here so that there is one answer: the compositor asks it of every frame
//! for an effect rule, and a window manager asks it once, as a window opens.

/// A string match: exact, `*`, or a prefix ending in `*`; no Lua patterns,
/// which could not be evaluated per frame in Rust (Ruling 13).
/// `tests::match_star_matches_everything_and_a_trailing_star_is_a_prefix`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Glob {
    Any,
    Exact(String),
    Prefix(String),
}

impl Glob {
    /// Exact, `*`, or a prefix ending in `*` (Ruling 13).
    /// `tests::match_star_matches_everything_and_a_trailing_star_is_a_prefix`.
    pub fn parse(text: &str) -> Self {
        match text.strip_suffix('*') {
            Some("") => Self::Any,
            Some(prefix) => Self::Prefix(prefix.to_owned()),
            None => Self::Exact(text.to_owned()),
        }
    }

    /// A word of a rule's, refused where its `*` is anywhere but at the end
    /// of a prefix (Ruling 13).
    /// `tests::a_star_anywhere_but_the_end_is_refused`.
    pub fn word(text: &str) -> Result<Self, String> {
        if text.trim_end_matches('*').contains('*') || text.ends_with("**") {
            return Err(format!(
                "`{text}`: `*` only ends a prefix, such as `org.gnome.*`; there are no other patterns"
            ));
        }
        Ok(Self::parse(text))
    }

    /// `tests::match_star_matches_everything_and_a_trailing_star_is_a_prefix`.
    pub fn matches(&self, value: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(exact) => value == exact,
            Self::Prefix(prefix) => value.starts_with(prefix.as_str()),
        }
    }
}

/// The keys of a window both kinds of rule match on whose values are words,
/// each a [`Glob`].
pub const WINDOW_WORDS: [&str; 4] = ["app_id", "title", "monitor", "style"];

/// And those that are true or false.
pub const WINDOW_FLAGS: [&str; 5] = [
    "focused",
    "fullscreen",
    "maximized",
    "client_side",
    "blur_region",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_star_matches_everything_and_a_trailing_star_is_a_prefix() {
        assert!(Glob::parse("*").matches("anything"));
        assert!(Glob::parse("*").matches(""));
        assert!(Glob::parse("org.gnome.*").matches("org.gnome.Nautilus"));
        assert!(!Glob::parse("org.gnome.*").matches("org.kde.dolphin"));
        assert!(Glob::parse("mpv").matches("mpv"));
        assert!(!Glob::parse("mpv").matches("mpv2"));
    }

    #[test]
    fn a_star_anywhere_but_the_end_is_refused() {
        assert!(Glob::word("a*b").is_err());
        assert!(Glob::word("a**").is_err());
        assert_eq!(Glob::word("a*"), Ok(Glob::Prefix("a".to_owned())));
    }
}
