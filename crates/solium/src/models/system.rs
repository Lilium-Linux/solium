//! The machine's own services (#167) for the scenes: each one's values and
//! its lists, sent when its view is another than Qt has; and how much is
//! typed for a network's password, never what.

use std::rc::Rc;

use super::{diff, publish};
use crate::{
    qml::hosted::{self, Model},
    services::system::{View, Which},
    state::Solium,
};

/// What Qt last took, by `Which`'s number.
#[derive(Debug, Default)]
pub(crate) struct Published {
    views: [Option<Rc<View>>; Which::ALL.len()],
    lists: [Vec<diff::Row>; 7],
    typed: Option<(usize, bool, bool)>,
}

/// Every list, whose it is, and the model it is.
const LISTS: [(Which, &str, Model); 7] = [
    (Which::Network, "devices", Model::NetworkDevices),
    (Which::Network, "accessPoints", Model::AccessPoints),
    (Which::Network, "vpns", Model::Vpns),
    (Which::Bluetooth, "devices", Model::BluetoothDevices),
    (Which::Power, "batteries", Model::Batteries),
    (Which::Brightness, "panels", Model::Panels),
    (Which::Session, "inhibitors", Model::Inhibitors),
];

/// A row by its id, which every one of theirs has, as text.
fn row(values: &crate::services::system::Row) -> Option<diff::Row> {
    Some(diff::Row {
        key: values.get("id")?.as_str()?.to_owned(),
        values: values.clone(),
    })
}

/// Nothing at all for a service nobody asked for: its view is the one it was
/// made with, which is what Qt has of it.
pub(super) fn publish_system(state: &mut Solium) {
    let published = &mut state.published.system;
    for (which, view) in state.services.system.views().iter() {
        let held = &mut published.views[which as usize];
        if held.as_ref().is_some_and(|held| Rc::ptr_eq(held, view))
            || (held.is_none() && !view.available)
        {
            continue;
        }
        let mut taken = hosted::set_service(which as u8, &view.state_json().render());
        for (at, (whose, name, model)) in LISTS.into_iter().enumerate() {
            if whose == which {
                let rows = view.list(name).iter().filter_map(row).collect();
                taken &= publish(model, &mut published.lists[at], rows, hosted::apply_rows);
            }
        }
        if taken {
            *held = Some(Rc::clone(view));
        }
    }
    let typed = &state.services.system.typed;
    let (length, selected) = typed.shown();
    let now = (length, selected, typed.asked());
    let before = published.typed.unwrap_or_default();
    if now != before && hosted::set_typed(now.0, now.1, now.2) {
        published.typed = Some(now);
    }
}
