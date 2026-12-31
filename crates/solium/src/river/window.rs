//! A window as the river window manager knows it: what it was told, and
//! what it asked for.

use solium_wm_protocol as wire;

use super::protocol::window_management::{
    river_node_v1::RiverNodeV1,
    river_window_v1::{DecorationHint, RiverWindowV1},
};

/// What the river window manager last said of a window being fullscreen.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Full {
    /// Nothing, or the compositor has since changed it: as its row says.
    Unsaid,
    /// To be, on the output of this name.
    On(String),
    /// Not to be.
    Off,
}

/// Where a window is asked to be: its rectangle, and whether that is a tile
/// its application is held to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    tile: bool,
}

#[derive(Debug)]
pub(super) struct RiverWindow {
    pub(super) resource: RiverWindowV1,
    pub(super) node: Option<RiverNodeV1>,
    /// What it was told, so a change is told once. Each begins as river's
    /// protocol has it for a window nothing was said of.
    title: Option<String>,
    app_id: Option<String>,
    limits: (i32, i32, i32, i32),
    hint: Option<DecorationHint>,
    pub(super) parent: Option<u64>,
    /// The size it proposed last; 0 is the window's own choice.
    pub(super) proposed: Option<(i32, i32)>,
    /// The size the application took in place of the one proposed.
    pub(super) took: Option<(i32, i32)>,
    /// A proposal or a fullscreen request not answered with dimensions
    /// yet: river owes one for each, the size changed or not.
    pub(super) owed: bool,
    /// The size it was last told the window has.
    pub(super) told: Option<(i32, i32)>,
    pub(super) full: Full,
    /// Where it put the window's node.
    pub(super) position: Option<(i32, i32)>,
    /// Where the compositor was last asked to place it.
    pub(super) placed: Option<Placed>,
    /// It asked for the window to be hidden.
    pub(super) hidden: bool,
    /// The window is drawn: every window there is when the river window
    /// manager starts, and a new one once it has been placed.
    pub(super) revealed: bool,
    /// The compositor said it is gone, and `closed` was sent.
    pub(super) closed: bool,
    /// The border it asked for, and the one the compositor was asked for.
    pub(super) border: wire::Border,
    pub(super) bordered: wire::Border,
}

impl RiverWindow {
    pub(super) fn new(id: u64, resource: RiverWindowV1) -> Self {
        let border = wire::Border {
            id,
            ..wire::Border::default()
        };
        Self {
            resource,
            node: None,
            title: None,
            app_id: None,
            limits: (0, 0, 0, 0),
            hint: None,
            parent: None,
            proposed: None,
            took: None,
            owed: false,
            told: None,
            full: Full::Unsaid,
            position: None,
            placed: None,
            hidden: false,
            revealed: false,
            closed: false,
            border: border.clone(),
            bordered: border,
        }
    }

    /// Tell what changed of it, but for its parent, which may be a window
    /// told of after it.
    pub(super) fn tell(&mut self, row: &wire::Window) {
        let title = (!row.title.is_empty()).then(|| row.title.clone());
        if self.title != title {
            self.resource.title(title.clone());
            self.title = title;
        }
        let app_id = (!row.app_id.is_empty()).then(|| row.app_id.clone());
        if self.app_id != app_id {
            self.resource.app_id(app_id.clone());
            self.app_id = app_id;
        }
        let limits = limits(row);
        if self.limits != limits {
            self.resource
                .dimensions_hint(limits.0, limits.1, limits.2, limits.3);
            self.limits = limits;
        }
        let hint = if row.client_side {
            DecorationHint::PrefersCsd
        } else {
            DecorationHint::NoPreference
        };
        if self.hint != Some(hint) {
            self.resource.decoration_hint(hint);
            self.hint = Some(hint);
        }
    }

    /// It is out of fullscreen: placed again, at the size it is asked to have.
    pub(super) fn leave_fullscreen(&mut self) {
        self.full = Full::Off;
        self.took = None;
        self.placed = None;
    }

    /// Whether the river window manager has said how large it is to be:
    /// until then a new window is not drawn.
    pub(super) fn decided(&self) -> bool {
        self.revealed || self.proposed.is_some() || matches!(self.full, Full::On(_))
    }

    /// Whether the compositor says where it is, and a place would only be
    /// kept for later: fullscreen, or maximised by something else.
    pub(super) fn covers(&self, row: &wire::Window) -> bool {
        match self.full {
            Full::On(_) => true,
            Full::Off => false,
            Full::Unsaid => row.fullscreen || row.maximized,
        }
    }

    /// Whether both sides were proposed. A window left either is not held
    /// to a tile, so it can take the size it chooses.
    pub(super) fn tiled(&self) -> bool {
        matches!(self.proposed, Some((w, h)) if w > 0 && h > 0)
    }

    /// The size it is asked to have: its output's while fullscreen, and
    /// otherwise each side as proposed, or the window's own where that is 0
    /// or there is none. None while a side it chooses is not known, before
    /// its application has drawn.
    fn asked(&self, row: &wire::Window, monitors: &[wire::Monitor]) -> Option<(i32, i32)> {
        if let Full::On(name) = &self.full {
            let monitor = monitors.iter().find(|monitor| &monitor.name == name)?;
            return Some((rounded(monitor.whole.w), rounded(monitor.whole.h)));
        }
        let own = |side: f64| row.shown.then(|| rounded(side)).filter(|side| *side > 0);
        let (width, height) = match self.proposed {
            Some(proposed) if !self.covers(row) => proposed,
            _ => (0, 0),
        };
        let side = |proposed: i32, now: f64| Some(proposed).filter(|side| *side > 0).or(own(now));
        Some((side(width, row.rect.w)?, side(height, row.rect.h)?))
    }

    /// The size it has, as the river window manager is told it: the one it
    /// took, once it has taken another than the one asked of it.
    pub(super) fn size(
        &self,
        row: &wire::Window,
        monitors: &[wire::Monitor],
    ) -> Option<(i32, i32)> {
        self.took.or_else(|| self.asked(row, monitors))
    }

    /// Where it is to be placed, at the size it is *asked* to have: placed
    /// at the size it took, an application that rounds down every time
    /// would shrink a step with each.
    pub(super) fn place(&self, row: &wire::Window, monitors: &[wire::Monitor]) -> Option<Placed> {
        if self.covers(row) {
            return None;
        }
        let ((x, y), (w, h)) = (self.position?, self.asked(row, monitors)?);
        Some(Placed {
            x,
            y,
            w,
            h,
            tile: self.tiled(),
        })
    }
}

/// Whether a row changed in what the river window manager is told of it in
/// a manage sequence.
pub(super) fn managed_differs(before: &wire::Window, after: &wire::Window) -> bool {
    before.title != after.title
        || before.app_id != after.app_id
        || before.parent != after.parent
        || before.min != after.min
        || before.max != after.max
        || before.client_side != after.client_side
}

/// Window `id` placed where a river window manager put it.
pub(super) fn place(id: u64, at: Placed) -> wire::Command {
    wire::Command::Place(wire::Place {
        id,
        rect: wire::Rect {
            x: f64::from(at.x),
            y: f64::from(at.y),
            w: f64::from(at.w),
            h: f64::from(at.h),
        },
        tile: at.tile,
        ..wire::Place::default()
    })
}

/// The command that lets window `id` out of fullscreen.
pub(super) fn out_of_fullscreen(id: u64) -> wire::Command {
    wire::Command::SetFullscreen(wire::SetFullscreen {
        id,
        on: false,
        monitor: None,
    })
}

/// The command that keeps a window from being drawn.
pub(super) fn hidden(id: u64) -> wire::Command {
    wire::Command::Present(wire::Present {
        id,
        opacity: Some(0.0),
        pivot: wire::Pivot { x: 0.5, y: 0.5 },
        ..wire::Present::default()
    })
}

/// The one that has it drawn again.
pub(super) fn drawn(id: u64) -> wire::Command {
    wire::Command::Clear(wire::Clear {
        id,
        motion: wire::Motion::default(),
    })
}

pub(super) fn rounded(value: f64) -> i32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a place on the desktop is a few thousand pixels"
    )]
    let rounded = value.round() as i32;
    rounded
}

pub(super) fn rect(rect: &wire::Rect) -> (i32, i32, i32, i32) {
    (
        rounded(rect.x),
        rounded(rect.y),
        rounded(rect.w),
        rounded(rect.h),
    )
}

/// A window's least and greatest size, as river's `dimensions_hint` says
/// them: 0 for no limit, and a greatest never under the least, which river
/// forbids and an application may still say.
fn limits(row: &wire::Window) -> (i32, i32, i32, i32) {
    let min = row.min.as_ref().map_or((0, 0), |size| (size.w, size.h));
    let max = row.max.as_ref().map_or((0, 0), |size| (size.w, size.h));
    let most = |max: i32, min: i32| if max > 0 { max.max(min) } else { 0 };
    (min.0, min.1, most(max.0, min.0), most(max.1, min.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_greatest_size_is_never_told_under_the_least() {
        let size = |w, h| Some(wire::Size { w, h });
        let row = |min, max| wire::Window {
            min,
            max,
            ..wire::Window::default()
        };
        assert_eq!(limits(&row(None, None)), (0, 0, 0, 0));
        assert_eq!(limits(&row(size(50, 60), None)), (50, 60, 0, 0));
        assert_eq!(limits(&row(size(50, 60), size(40, 80))), (50, 60, 50, 80));
    }
}
