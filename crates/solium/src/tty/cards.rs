//! Which graphics card Solium runs on, of a machine with several (#63).
//!
//! One card draws the desktop and lights the monitors plugged into it. Which
//! one is `session.gpu`; without it, udev's primary one, which is the card the
//! firmware started on. A monitor in another card stays dark, and the log says
//! which, and on which card.

use std::path::{Path, PathBuf};

/// One card: its device, the driver that runs it, and what is plugged in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Card {
    pub(super) path: PathBuf,
    pub(super) driver: String,
    pub(super) connected: Vec<String>,
}

/// The cards at `paths`, as `class` (`/sys/class/drm`) has them.
pub(super) fn all(paths: &[PathBuf], class: &Path) -> Vec<Card> {
    let mut plugs: Vec<PathBuf> = std::fs::read_dir(class)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    plugs.sort();
    paths
        .iter()
        .map(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let mine = format!("{name}-");
            let driver = std::fs::canonicalize(class.join(&*name).join("device/driver"))
                .ok()
                .and_then(|driver| Some(driver.file_name()?.to_string_lossy().into_owned()))
                .unwrap_or_default();
            let connected = plugs
                .iter()
                .filter(|plug| {
                    std::fs::read_to_string(plug.join("status"))
                        .is_ok_and(|status| status.trim() == "connected")
                })
                .filter_map(|plug| {
                    let plug = plug.file_name()?.to_string_lossy();
                    plug.strip_prefix(&mine).map(str::to_owned)
                })
                .collect();
            Card {
                path: path.clone(),
                driver,
                connected,
            }
        })
        .collect()
}

/// The card `asked` names, by its device (`/dev/dri/card1`, or a link to it
/// such as those in `/dev/dri/by-path`, which stay the same from one start to
/// the next), or by its driver (`amdgpu`, `nvidia`). `primary` when nothing is
/// asked, or nothing here is called that.
/// `tests::a_card_is_named_by_its_device_or_its_driver`.
pub(super) fn choose(cards: &[Card], primary: PathBuf, asked: Option<&str>) -> PathBuf {
    let Some(asked) = asked.map(str::trim).filter(|asked| !asked.is_empty()) else {
        return primary;
    };
    let device = std::fs::canonicalize(asked).unwrap_or_else(|_| PathBuf::from(asked));
    let named = cards
        .iter()
        .find(|card| card.path == device)
        .or_else(|| cards.iter().find(|card| card.driver == asked));
    match named {
        Some(card) => card.path.clone(),
        None => {
            tracing::warn!(
                asked,
                cards = ?cards
                    .iter()
                    .map(|card| format!("{} ({})", card.path.display(), card.driver))
                    .collect::<Vec<_>>(),
                using = %primary.display(),
                "session.gpu: no such card here"
            );
            primary
        }
    }
}

/// The monitors that stay dark with `chosen` running the desktop, each with
/// its card.
/// `tests::a_monitor_in_another_card_is_told_of`.
pub(super) fn dark<'a>(cards: &'a [Card], chosen: &Path) -> Vec<(&'a str, &'a Path)> {
    cards
        .iter()
        .filter(|card| card.path != chosen)
        .flat_map(|card| {
            card.connected
                .iter()
                .map(|plug| (plug.as_str(), card.path.as_path()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(path: &str, driver: &str, connected: &[&str]) -> Card {
        Card {
            path: PathBuf::from(path),
            driver: driver.to_owned(),
            connected: connected.iter().map(|&plug| plug.to_owned()).collect(),
        }
    }

    #[test]
    fn a_card_is_named_by_its_device_or_its_driver() {
        let cards = [
            card("/nowhere/card0", "amdgpu", &["eDP-1"]),
            card("/nowhere/card1", "nvidia", &[]),
        ];
        let chosen = |asked| choose(&cards, PathBuf::from("/nowhere/card0"), asked);
        for (asked, path) in [
            (None, "/nowhere/card0"),
            (Some(""), "/nowhere/card0"),
            (Some("/nowhere/card1"), "/nowhere/card1"),
            (Some("nvidia"), "/nowhere/card1"),
            (Some("i915"), "/nowhere/card0"),
        ] {
            assert_eq!(chosen(asked), PathBuf::from(path), "{asked:?}");
        }
    }

    #[test]
    fn a_monitor_in_another_card_is_told_of() {
        let class = std::env::temp_dir().join(format!("solium-cards-{}", std::process::id()));
        for (plug, status) in [
            ("card0-eDP-1", "connected"),
            ("card1-DP-1", "connected"),
            ("card1-DP-2", "disconnected"),
            ("card10-DP-3", "connected"),
        ] {
            std::fs::create_dir_all(class.join(plug)).expect("a plug");
            std::fs::write(class.join(plug).join("status"), status).expect("written");
        }
        let cards = all(
            &[
                PathBuf::from("/dev/dri/card0"),
                PathBuf::from("/dev/dri/card1"),
            ],
            &class,
        );
        let _ = std::fs::remove_dir_all(&class);
        assert_eq!(cards[0].connected, ["eDP-1"]);
        assert_eq!(
            dark(&cards, Path::new("/dev/dri/card0")),
            [("DP-1", Path::new("/dev/dri/card1"))]
        );
    }
}
