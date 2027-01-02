//! The Windows model's rows, built from the panes. Roles carry where a window
//! lives, never where it is drawn this frame (Section 2, primitive 12).
//! `state::tests::real_client::reflow_on_close::hosted::a_window_row_carries_where_it_lives_and_its_focus`.

use std::collections::{BTreeMap, HashMap, HashSet};

use smithay::desktop::Window;

use super::diff::Row;
use crate::json::Json;
use crate::state::Solium;

/// One row per window a layout sees, in the order they opened.
/// `state::tests::real_client::reflow_on_close::hosted::a_window_row_carries_where_it_lives_and_its_focus`,
/// `state::tests::real_client::reflow_on_close::hosted::focus_order_is_most_recent_first`,
/// `state::tests::real_client::reflow_on_close::hosted::a_closed_window_leaves_no_gap_in_focus_order`.
pub(crate) fn rows(state: &Solium) -> Vec<Row> {
    // Only the windows, and not a whole snapshot: this runs every pass (#392).
    let windows = state.window_infos();
    // `focusOrder` counts only the windows listed, so a window that closed
    // leaves no gap, and one never focused is last.
    // `state::tests::real_client::reflow_on_close::hosted::a_closed_window_leaves_no_gap_in_focus_order`.
    let listed: HashSet<u64> = windows.iter().map(|info| info.id).collect();
    let ranks: HashMap<u64, usize> = state
        .focus_history
        .iter()
        .filter(|id| listed.contains(id))
        .enumerate()
        .map(|(rank, id)| (*id, rank))
        .collect();
    let mut rows: Vec<Row> = windows
        .iter()
        .filter_map(|info| {
            let pane = state.panes.by_script_id(info.id)?;
            let pane_id = pane.id();
            let client = pane.client();
            let (fullscreen, maximized) = client.map_or((false, false), window_states);
            let order = ranks.get(&info.id).copied().unwrap_or(ranks.len());
            let workspace = state
                .workspaces
                .as_ref()
                .and_then(|declared| declared.windows.get(&info.id))
                .and_then(|list| list.first().cloned())
                .unwrap_or_default();
            let number = |value: u64| {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "an id or a count, far below 2^53"
                )]
                let value = value as f64;
                Json::Number(value)
            };
            let shown = if client.is_none() {
                "loading"
            } else if info.leaving {
                "closing"
            } else {
                "shown"
            };
            // What the window calls itself, and until it can, the entry it was
            // launched from: a dock has its place for it from the first frame.
            // `state::tests::real_client::reflow_on_close::hosted::a_launched_window_says_its_application_while_it_loads`.
            let app_id = if client.is_none() && info.app_id.is_empty() {
                pane.launched_as().unwrap_or_default().to_owned()
            } else {
                info.app_id.clone()
            };
            Some(Row {
                key: info.id.to_string(),
                values: BTreeMap::from([
                    ("id", number(info.id)),
                    ("title", Json::Text(info.title.clone())),
                    ("appId", Json::Text(app_id)),
                    (
                        "pid",
                        info.pid
                            .map_or(Json::Number(-1.0), |pid| Json::Number(f64::from(pid))),
                    ),
                    (
                        "xwayland",
                        Json::Bool(client.is_some_and(|window| window.x11_surface().is_some())),
                    ),
                    ("monitor", Json::Text(info.monitor.clone())),
                    ("workspace", Json::Text(workspace)),
                    ("focused", Json::Bool(info.focused)),
                    (
                        "focusOrder",
                        number(u64::try_from(order).unwrap_or(u64::MAX)),
                    ),
                    ("urgent", Json::Bool(state.urgent.contains(&info.id))),
                    ("fullscreen", Json::Bool(fullscreen)),
                    ("maximized", Json::Bool(maximized)),
                    ("modal", Json::Bool(info.modal)),
                    (
                        "parent",
                        match info.parent {
                            crate::script::Parentage::Window(parent) => number(parent),
                            _ => Json::Number(0.0),
                        },
                    ),
                    ("state", Json::Text(shown.to_owned())),
                    ("minimized", Json::Bool(info.minimized)),
                    ("onStage", Json::Bool(state.pane_on_stage(pane_id))),
                ]),
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        a.key
            .len()
            .cmp(&b.key.len())
            .then_with(|| a.key.cmp(&b.key))
    });
    rows
}

/// Whether a window is fullscreen and maximised, as the compositor last set
/// it: `state::window_states`, which is how the compositor itself asks, so
/// nothing waits for the client (Section 2, rule 3).
/// `state::tests::real_client::reflow_on_close::hosted::a_maximised_window_reads_maximized_at_once`.
fn window_states(window: &Window) -> (bool, bool) {
    let states = crate::state::window_states(window);
    (states.fullscreen, states.maximized)
}

/// Which process a window belongs to, from what each side can tell. An X11
/// window's is `x11`, what its own X connection and its `_NET_WM_PID` say
/// (`Solium::window_pid`), and never its Wayland connection's, which is
/// Xwayland itself for every X11 window; any other window's is its
/// connection's.
/// `tests::an_x11_window_is_never_given_the_pid_of_its_connection`.
pub(crate) fn pid_of(
    x11: Option<Option<u32>>,
    connection: impl FnOnce() -> Option<u32>,
) -> Option<u32> {
    match x11 {
        Some(named) => named,
        None => connection(),
    }
}

#[cfg(test)]
mod tests {
    use super::pid_of;

    /// **An X11 window is never given the pid of its Wayland connection**,
    /// which is Xwayland's: a widget that ended `model.pid` would end every
    /// X11 application. It reads the one Xwayland named, or none.
    #[test]
    fn an_x11_window_is_never_given_the_pid_of_its_connection() {
        let xwayland = || Some(4242);
        assert_eq!(
            (
                pid_of(Some(Some(7)), xwayland),
                pid_of(Some(None), xwayland),
                pid_of(None, xwayland),
            ),
            (Some(7), None, Some(4242)),
            "(an X11 window Xwayland named, one it could not name, a Wayland window)"
        );
    }
}
