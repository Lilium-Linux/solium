//! `focus_mode`: how a click and the pointer move the keyboard, and where it
//! goes when the window that has it closes.

use std::time::Duration;

use crate::script::doc::{Doc, describe};
use crate::successor::Successor;

/// The section, each key as given or `None` for the machine's own answer.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct FocusMode {
    pub(crate) click: Option<bool>,
    pub(crate) follow: Option<bool>,
    pub(crate) clear_on_empty_click: Option<bool>,
    pub(crate) after_close: Option<Vec<Successor>>,
    pub(crate) activation_timeout: Option<Duration>,
}

/// Read the section. A key left out, or of the wrong kind, which the log
/// names, is the machine's own answer, not the one a call before left.
pub(crate) fn parse(options: &Doc) -> FocusMode {
    let flag = |key: &str| -> Option<bool> {
        match options.get(key) {
            Doc::Bool(on) => Some(*on),
            Doc::Nil => None,
            other => {
                tracing::warn!(
                    key,
                    value = describe(other),
                    "focus_mode: true, false or nil; leaving it unchanged"
                );
                None
            }
        }
    };
    FocusMode {
        click: flag("click"),
        follow: flag("follow"),
        clear_on_empty_click: flag("clear_on_empty_click"),
        after_close: after_close(options.get("after_close")),
        activation_timeout: activation_timeout(options.get("activation_timeout")),
    }
}

/// `activation_timeout`: how long after a key or a press a window may still be
/// brought forward with it, in milliseconds (#136). Anything but a number of 0
/// or more is named in the log and read as nil, the compositor's own.
/// `sol_focus_mode_reads_the_activation_timeout`.
fn activation_timeout(value: &Doc) -> Option<Duration> {
    if *value == Doc::Nil {
        return None;
    }
    let read = value
        .number()
        .and_then(|millis| Duration::try_from_secs_f64(millis / 1000.0).ok());
    if read.is_none() {
        tracing::warn!(
            value = describe(value),
            "focus_mode: activation_timeout is milliseconds, 0 or more; reading it as nil"
        );
    }
    read
}

/// `after_close`: one word of [`Successor`], or a list of them in order
/// (#128).
///
/// A word it does not know is named in the log and left out, and the rest
/// still count; what is left can be nothing at all, which leaves the keyboard
/// on nothing when the window that has it closes, as asked. `nil` is `None`,
/// the compositor's own rule, and anything else is named and read as `nil`.
/// `sol_focus_mode_reads_after_close_word_by_word`.
fn after_close(value: &Doc) -> Option<Vec<Successor>> {
    let word = |each: &Doc| -> Option<Successor> {
        let parsed = match each {
            Doc::Text(text) => Successor::parse(text),
            _ => None,
        };
        if parsed.is_none() {
            tracing::warn!(
                word = describe(each),
                known = ?Successor::WORDS,
                "focus_mode: after_close names something that is not one of its words; \
                 leaving it out"
            );
        }
        parsed
    };
    match value {
        Doc::Nil => None,
        Doc::Text(_) => Some(word(value).into_iter().collect()),
        Doc::Table(table) => Some(table.list.iter().filter_map(word).collect()),
        other => {
            tracing::warn!(
                value = describe(other),
                "focus_mode: after_close is a word or a list of words; reading it as nil, the compositor's own rule"
            );
            None
        }
    }
}
