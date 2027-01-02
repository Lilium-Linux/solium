//! What an application drags, for `Solium.drag` (`crate::drag`): its state,
//! the action, the types it is offered as, whether it has an icon and how big
//! that is, and while one of `drag.scene`'s is configured, its speed and how
//! far it is through its coming or going, which change in every frame.
//!
//! Sent only when it changed, so a session with no drag sends nothing at all
//! (`tests::nothing_is_published_until_there_is_a_drag`), and what is dragged
//! is never in it, since the compositor does not have it. At the lock screen
//! there is none: a lock's scene is told nothing of the session behind it
//! (`tests::a_drag_is_published_by_its_facts`).

use std::collections::BTreeMap;
use std::time::Duration;

use crate::json::Json;
use crate::state::Solium;

/// What Qt last took; empty while that is what it began with.
pub(crate) type Published = BTreeMap<String, Json>;

/// Send the drag if it changed since Qt last took it.
pub(crate) fn publish(state: &mut Solium, now: Duration, apply: fn(&str) -> bool) {
    let values = match state.drag.drag() {
        // Not before it is drawn: its size would be told as nothing first.
        Some(drag) if state.lock.is_none() && !drag.placing() => values(state, now),
        // None, and none was told of.
        _ if state.drag.published.is_empty() => return,
        _ => Published::new(),
    };
    if values == state.drag.published {
        return;
    }
    let sent = if values.is_empty() {
        none()
    } else {
        values.clone()
    };
    if apply(&Json::Object(sent).render()) {
        state.drag.published = values;
    }
}

fn point(x: f64, y: f64) -> Json {
    Json::Object(BTreeMap::from([
        ("x".to_owned(), Json::Number(x)),
        ("y".to_owned(), Json::Number(y)),
    ]))
}

fn text(text: &str) -> Json {
    Json::Text(text.to_owned())
}

/// What there is between drags. Its size stays what it was, so a scene that
/// is fading out is not laid out again at nothing.
fn none() -> Published {
    BTreeMap::from([
        ("state".to_owned(), text("none")),
        ("action".to_owned(), text("none")),
        ("mimeTypes".to_owned(), Json::List(Vec::new())),
        ("icon".to_owned(), Json::Bool(false)),
        ("velocity".to_owned(), point(0.0, 0.0)),
        ("progress".to_owned(), Json::Number(1.0)),
    ])
}

fn values(state: &Solium, now: Duration) -> Published {
    let Some(drag) = state.drag.drag() else {
        return Published::new();
    };
    let size = state
        .drag_placed()
        .map_or_else(Default::default, |placed| placed.size);
    let mut values = BTreeMap::from([
        ("state".to_owned(), text(drag.state().name())),
        ("action".to_owned(), text(drag.action().name())),
        (
            "mimeTypes".to_owned(),
            Json::List(drag.mime_types().iter().map(|mime| text(mime)).collect()),
        ),
        ("icon".to_owned(), Json::Bool(drag.icon_size().is_some())),
        ("width".to_owned(), Json::Number(f64::from(size.w))),
        ("height".to_owned(), Json::Number(f64::from(size.h))),
        (
            "margin".to_owned(),
            Json::Number(state.drag.hosted.margin()),
        ),
    ]);
    if state.drag.hosted.any() {
        let velocity = drag.velocity();
        values.insert("velocity".to_owned(), point(velocity.x, velocity.y));
        values.insert("progress".to_owned(), Json::Number(drag.progress(now)));
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static SENT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn take(json: &str) -> bool {
        SENT.with(|sent| sent.borrow_mut().push(json.to_owned()));
        true
    }

    fn sent() -> Vec<String> {
        SENT.with(|sent| std::mem::take(&mut *sent.borrow_mut()))
    }

    fn state() -> (smithay::reexports::wayland_server::Display<Solium>, Solium) {
        let display = smithay::reexports::wayland_server::Display::<Solium>::new()
            .expect("creating a test wayland display");
        let state = Solium::new(display.handle());
        (display, state)
    }

    #[test]
    fn nothing_is_published_until_there_is_a_drag() {
        let (_display, mut state) = state();
        publish(&mut state, Duration::ZERO, take);
        publish(&mut state, Duration::from_secs(1), take);
        assert!(sent().is_empty());
    }

    /// Once as it begins, nothing while nothing of it changes, and once more
    /// when it has gone.
    #[test]
    fn a_drag_is_published_by_its_facts() {
        let (_display, mut state) = state();
        state.drag_started(None, None);
        publish(&mut state, Duration::ZERO, take);
        publish(&mut state, Duration::from_millis(4), take);
        let begun = sent();
        assert_eq!(begun.len(), 1, "{begun:?}");
        assert!(
            begun[0].contains(r#""state":"carrying""#) && !begun[0].contains("velocity"),
            "and no speed with no scene to read it: {begun:?}"
        );
        state.drag_ended(None, false);
        publish(&mut state, Duration::from_millis(8), take);
        publish(&mut state, Duration::from_millis(12), take);
        let gone = sent();
        assert_eq!(gone.len(), 1, "{gone:?}");
        assert!(gone[0].contains(r#""state":"none""#), "{gone:?}");
    }
}
