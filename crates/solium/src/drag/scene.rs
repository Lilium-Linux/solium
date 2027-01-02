//! The scenes of a drag: `drag.scene`'s `behind`, `front` and `replace`,
//! hosted as a shell's surface is ([`ShellSurface`]), so each is read again
//! when its file is edited, animates on the compositor's clock and asks for
//! frames only while it does. They read `Solium.drag`
//! (`crate::models::drag`).
//!
//! Built once, when the configuration names them and not when a drag
//! begins, so the first frame of a drag has them, and kept between drags. A
//! scene that will not build is said once in the log, and the drag is drawn
//! without it until the configuration is loaded again.

use std::path::PathBuf;

use super::Scenes;
use crate::surface::ShellSurface;

/// Where a scene is drawn from the icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Behind,
    Front,
    Replace,
}

#[derive(Debug, Default)]
enum Slot {
    #[default]
    None,
    Unbuilt(PathBuf),
    Built(PathBuf, Box<ShellSurface>),
    Failed,
}

impl Slot {
    /// The same file keeps its scene, which reads its own edits; anything
    /// else is built again, one that failed included.
    fn configure(&mut self, name: Option<&str>) -> bool {
        let Some(name) = name else {
            return !matches!(std::mem::take(self), Self::None);
        };
        let Some(source) = crate::scripted::find_scene(name) else {
            tracing::warn!(scene = name, "drag.scene: no such QML file");
            *self = Self::Failed;
            return true;
        };
        if matches!(self, Self::Built(held, _) | Self::Unbuilt(held) if *held == source) {
            return false;
        }
        *self = Self::Unbuilt(source);
        true
    }

    fn build(&mut self) {
        let Self::Unbuilt(source) = self else {
            return;
        };
        if !crate::scripted::builds_here() {
            return;
        }
        let source = std::mem::take(source);
        *self = match ShellSurface::new(source.clone(), "{}") {
            Ok(scene) => Self::Built(source, Box::new(scene)),
            Err(err) => {
                tracing::error!(scene = %source.display(), ?err, "a drag's scene did not load");
                Self::Failed
            }
        };
    }
}

/// The three, and how far past the icon's box they reach.
#[derive(Debug, Default)]
pub(crate) struct Hosted {
    behind: Slot,
    front: Slot,
    replace: Slot,
    margin: f64,
}

impl Hosted {
    /// The configuration was loaded: true when what is drawn changed.
    pub(super) fn configure(&mut self, scenes: &Scenes) -> bool {
        let changed = [
            self.behind.configure(scenes.behind.as_deref()),
            self.front.configure(scenes.front.as_deref()),
            self.replace.configure(scenes.replace.as_deref()),
        ];
        let margin = std::mem::replace(&mut self.margin, scenes.margin.round());
        changed.contains(&true) || (margin - self.margin).abs() > f64::EPSILON
    }

    /// Build what is named and not built: nothing at all with no scene.
    pub(super) fn build(&mut self) {
        for slot in [&mut self.behind, &mut self.front, &mut self.replace] {
            slot.build();
        }
    }

    pub(crate) fn has(&self, place: Place) -> bool {
        let slot = match place {
            Place::Behind => &self.behind,
            Place::Front => &self.front,
            Place::Replace => &self.replace,
        };
        matches!(slot, Slot::Built(..))
    }

    pub(crate) fn any(&self) -> bool {
        self.has(Place::Behind) || self.has(Place::Front) || self.has(Place::Replace)
    }

    pub(crate) fn scene(&mut self, place: Place) -> Option<&mut ShellSurface> {
        let slot = match place {
            Place::Behind => &mut self.behind,
            Place::Front => &mut self.front,
            Place::Replace => &mut self.replace,
        };
        match slot {
            Slot::Built(_, scene) => Some(scene),
            _ => None,
        }
    }

    /// How far past the icon's box the scenes reach, in logical pixels of the
    /// icon's own size; 0 with none.
    pub(crate) fn margin(&self) -> f64 {
        if self.any() { self.margin } else { 0.0 }
    }
}
