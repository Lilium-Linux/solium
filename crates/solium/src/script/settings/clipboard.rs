//! `clipboard`: how much text a scene takes from an application.

use crate::script::doc::{Doc, describe};

/// `max_text`, in bytes: the default when left out, and when of the wrong
/// kind, named in the log.
pub(crate) fn max_text(options: &Doc) -> usize {
    match options.get("max_text") {
        Doc::Nil => crate::exchange::MAX_TEXT,
        Doc::Int(bytes) if *bytes >= 0 => usize::try_from(*bytes).unwrap_or(usize::MAX),
        value => {
            tracing::warn!(
                value = describe(value),
                "clipboard.max_text is a whole number of bytes, 0 or more; keeping the \
                 default, 4194304"
            );
            crate::exchange::MAX_TEXT
        }
    }
}
