//! A transform that names a selection.
//!
//! Everything the compositor draws was addressable one way — a pane, by the id
//! a script holds it as — and that one way is why `workspaces.lua` moved every
//! window in a loop while the wallpaper stayed where it was. A surface was
//! *drawn* and not *addressable*, so there was nothing to put in the same
//! sentence as the windows.
//!
//! ## The model
//!
//! **A transform names a selection, and selections compose.** A group is not a
//! new kind of thing on screen; it is a *name for a selection*, and the
//! transform on it composes with whatever its members are already doing:
//!
//! ```lua
//! group("desk-2", { windows = { 3, 7 }, surfaces = { "wallpaper-2" } })
//! present-group("desk-2", { x = -2560 }, { duration = 300 })
//! ```
//!
//! One call, one animation, one target. The wallpaper travels because it is in
//! the selection, **not because the compositor knows what a wallpaper is** — and
//! it still does not. `surface` is one primitive doing five jobs and that
//! stays true.
//!
//! Composition is the point rather than a detail. A window individually tilted
//! inside a moving desk stays tilted *within* it, which is the difference
//! between a desk and "every window, moved by hand, and hope".
//!
//! ## Where membership lives, and why here
//!
//! **On the group.** A `Group` owns its member list and its own in-flight
//! transform, and both leave when it does.
//!
//! The alternative — a field on `Pane`, or a table on `Solium` keyed by
//! `PaneId` — was rejected twice over. A sixth `HashMap<PaneId, _>` beside the
//! panes is exactly the shape the five changes before this one deleted: a table
//! that has to be reconciled by hand and is kept for ever when it is not. And a
//! field on `Pane` has nowhere to put the other two kinds of member: a
//! `scripted::Surface` would need the same field again, and a monitor is a
//! Smithay `Output` with no room for one at all. Membership on the group is the
//! only home all three kinds share.
//!
//! What a dead member costs here is a `u64` in a `Vec` the script itself
//! declared — not a table entry holding megabytes. A group naming a pane that
//! has closed resolves to nothing, draws nothing, and needs no sweep.
//!
//! ## What stays cheap
//!
//! A node in no group pays one `Vec::is_empty`. [`Shift::apply`] on an identity
//! shift returns the frame it was given, so a desktop with no groups emits
//! exactly the elements it emitted before, through the same path. That rule is
//! load-bearing: a compositor that routes every window through new arithmetic to
//! support a selection nobody has declared has made every frame worse.

use std::time::Duration;

use crate::{
    mat4::Mat4,
    present::{Blend, Curve, Frame, Transform},
    scripted::SurfaceId,
};

/// What a transform on a selection does to each member of it.
///
/// **Relative, where a [`Frame`] is absolute.** A group has no rectangle of its
/// own — "the windows on desk 2" is not a shape — so there is no destination to
/// animate towards, only a displacement to animate *by*. `{ x = -2560 }` is a
/// screen to the left of wherever each member already is, which is what lets one
/// call move a window, a wallpaper and a scrim that are nowhere near each other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shift {
    /// Logical pixels, added to where each member is drawn.
    pub(crate) dx: f64,
    pub(crate) dy: f64,
    /// Multiplied into each member's own opacity, so a half-faded window in a
    /// half-faded desk is a quarter there rather than a half.
    pub(crate) opacity: f32,
    /// Composed with each member's own matrix, the member's applied first.
    ///
    /// **About each member's own centre**, which is the honest limit of this
    /// stage: it tilts every window in the selection in place rather than
    /// turning the desk they sit on. A common pivot needs a rectangle for the
    /// group and a `pivot` on the node. **The node half now exists** — `z`,
    /// `pivot` and node alpha all landed — and the group rectangle still does
    /// not, so this limit is unchanged and is now the *only* thing standing in
    /// the way. It was never part of that item. What composes correctly today
    /// is the part
    /// that made this item worth doing first: the translation and the opacity,
    /// which is what a desk is made of.
    pub(crate) matrix: Mat4,
    /// The selection posed in three dimensions about one origin: its own,
    /// the numbers its motion moves. Turned into [`Self::world`] whenever it
    /// changes, and meaningless in a shift composed of several.
    pub(crate) pose: Pose,
    /// Every pose that carries a member, composed into one matrix in the
    /// compositor's logical space, its own group's first and then each
    /// parent's: what [`Self::apply`] draws a member through, about the one
    /// origin they share rather than each member's own centre.
    pub(crate) world: Mat4,
    /// Whether a member turned to face away from the viewer is hidden.
    pub(crate) backface: bool,
    /// How many times its own size the poses draw a member: their scales
    /// multiplied. A scene is captured at that many times its pixels, so a
    /// wall posed at twice its scene's size is as sharp as one made at it
    /// (`render::scene_capture_scale`).
    pub(crate) grow: f64,
}

/// A pose in three dimensions: what the protocol's `pose` says, kept as the
/// numbers a motion moves, so a turn from 0 to 90 degrees turns through
/// every angle between rather than blending two matrices through a squashed
/// middle. x runs right, y down and z toward the viewer; the screen is the
/// plane z = 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    /// How far it is moved, after it is turned and scaled.
    pub(crate) translate: [f64; 3],
    /// Degrees about x, then y, then z.
    pub(crate) rotate: [f64; 3],
    pub(crate) scale: f64,
    /// The point it is turned and scaled about.
    pub(crate) origin: [f64; 3],
    /// How far in front of the screen it is seen from, straight through the
    /// origin's x and y; 0 is no perspective.
    pub(crate) perspective: f64,
}

impl Pose {
    /// Where everything is already.
    pub(crate) const NONE: Self = Self {
        translate: [0.0; 3],
        rotate: [0.0; 3],
        scale: 1.0,
        origin: [0.0; 3],
        perspective: 0.0,
    };

    /// The pose as one matrix in logical space: scaled and turned about the
    /// origin, moved, then seen in perspective.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a matrix is f32, and every number here is screen-sized"
    )]
    pub(crate) fn matrix(&self) -> Mat4 {
        let [ox, oy, oz] = self.origin.map(|value| value as f32);
        let [x, y, z] = self.translate.map(|value| value as f32);
        // A whole turn more or less is the same pose, and the matrix of a
        // turn reduced to under 360 degrees is exact at its quarters: a cube
        // turned a hundred times is flat at rest as it was at the first.
        let [rx, ry, rz] = self
            .rotate
            .map(|degrees| degrees.rem_euclid(360.0).to_radians() as f32);
        let scale = self.scale as f32;
        let mut world = Mat4::translate(-ox, -oy, -oz)
            .then(Mat4::scale(scale, scale, scale))
            .then(Mat4::rotate_x(rx))
            .then(Mat4::rotate_y(ry))
            .then(Mat4::rotate_z(rz))
            .then(Mat4::translate(ox + x, oy + y, oz + z));
        if self.perspective > 0.0 {
            world = world
                .then(Mat4::translate(-ox, -oy, 0.0))
                .then(Mat4::perspective(self.perspective as f32))
                .then(Mat4::translate(ox, oy, 0.0));
        }
        world
    }

    fn blend(self, other: Self, progress: f64) -> Self {
        let lerp = |from: f64, to: f64| solium_animation::lerp(from, to, progress);
        let three = |from: [f64; 3], to: [f64; 3]| {
            [
                lerp(from[0], to[0]),
                lerp(from[1], to[1]),
                lerp(from[2], to[2]),
            ]
        };
        Self {
            translate: three(self.translate, other.translate),
            rotate: three(self.rotate, other.rotate),
            scale: lerp(self.scale, other.scale),
            origin: three(self.origin, other.origin),
            perspective: lerp(self.perspective, other.perspective),
        }
    }
}

/// Whether `world` leaves every point of the screen's plane where it is,
/// to within a hundredth of a pixel across the screen: the identity on x, y
/// and w, whatever it does along z. A desk at rest on the front of a cube is
/// seen through a perspective and turned by two rotations that cancel, to
/// a float's precision, and its windows stay on the cheap path.
fn flat(world: &Mat4) -> bool {
    let identity = Mat4::IDENTITY;
    let near = |index: usize, within: f32| (world.0[index] - identity.0[index]).abs() < within;
    [0, 1, 2, 3, 4, 5, 6, 7]
        .iter()
        .all(|&index| near(index, 1e-6))
        && [12, 13, 14].iter().all(|&index| near(index, 1e-2))
        && near(15, 1e-6)
}

/// Whether `frame`, drawn through its matrix, is seen from behind: the
/// viewer is on the back of the plane it lies in. Edge on is behind too,
/// which is where a turning face hides. One answer for the whole of it,
/// however much reaches behind the viewer: a wall beside the viewer that
/// runs past them faces them, and is drawn up to where the renderer cuts it
/// (`warp::mesh_grid`).
/// `tests::a_face_reaching_past_the_viewer_still_faces_them`.
fn faces_away(frame: &Frame) -> bool {
    frame.matrix.facing() <= 1e-6
}

/// How near the viewer `world` puts the point `(x, y)` of the screen: the
/// depth a member is ordered by, nearer higher.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a matrix is f32, and every number here is screen-sized"
)]
fn depth(world: &Mat4, x: f64, y: f64) -> f32 {
    let m = &world.0;
    let (x, y) = (x as f32, y as f32);
    let z = m[2] * x + m[6] * y + m[14];
    let w = m[3] * x + m[7] * y + m[15];
    let depth = if w.abs() < 1e-6 { z } else { z / w };
    // The renderer's depth sort keeps a member it cannot order where the
    // stack put it, and must never be handed a NaN to begin with.
    if depth.is_finite() { depth } else { 0.0 }
}

impl Shift {
    /// Doing nothing, which is what a node in no group gets.
    pub(crate) const NONE: Self = Self {
        dx: 0.0,
        dy: 0.0,
        opacity: 1.0,
        matrix: Mat4::IDENTITY,
        pose: Pose::NONE,
        world: Mat4::IDENTITY,
        backface: false,
        grow: 1.0,
    };

    /// This, posed: its pose and the matrix that is.
    pub(crate) fn posed(self, pose: Pose) -> Self {
        Self {
            pose,
            world: pose.matrix(),
            grow: pose.scale,
            ..self
        }
    }

    /// Whether this draws a member anywhere but flat where it is: a matrix
    /// of its own, or a pose. A scene it carries is then drawn through a
    /// capture, as a window is, and not as a rectangle.
    pub(crate) fn bends(&self) -> bool {
        !(self.matrix.is_identity() && flat(&self.world))
    }

    /// Whether this changes anything at all.
    ///
    /// The gate on the cheap path, and it is checked rather than assumed: a
    /// group declared and never presented has an identity shift, and a member of
    /// one must cost exactly what a member of none costs.
    pub(crate) fn is_identity(&self) -> bool {
        self.dx == 0.0
            && self.dy == 0.0
            && (self.opacity - 1.0).abs() < f32::EPSILON
            && self.matrix.is_identity()
            && flat(&self.world)
    }

    /// Both, for a node that is in two selections at once.
    ///
    /// Offsets add, opacities multiply, matrices compose with `self` first.
    /// Order matters only for the matrices, and the order is declaration order —
    /// stated rather than left to be discovered, because two groups with
    /// rotations in them is the one case where it is visible.
    fn and(self, then: Self) -> Self {
        Self {
            dx: self.dx + then.dx,
            dy: self.dy + then.dy,
            opacity: self.opacity * then.opacity,
            matrix: self.matrix.then(then.matrix),
            pose: Pose::NONE,
            world: self.world.then(then.world),
            backface: self.backface || then.backface,
            grow: self.grow * then.grow,
        }
    }

    /// One member's frame, as this selection has it drawn.
    ///
    /// Returns its argument untouched when there is nothing to do — see the
    /// module header for why that is a rule and not an optimisation.
    ///
    /// The world pose is applied about the one origin it names, so every
    /// member turns as part of one thing: expressed about the member's own
    /// pivot, which is what its matrix is applied about. A member posed is
    /// ordered by how near it comes, and one seen from behind is drawn at no
    /// opacity, so it is neither drawn nor hit.
    pub(crate) fn apply(self, frame: Frame) -> Frame {
        if self.is_identity() {
            return frame;
        }
        let mut drawn = Frame {
            opacity: frame.opacity * self.opacity,
            matrix: frame.matrix.then(self.matrix),
            ..frame.shifted(self.dx, self.dy)
        };
        if !(flat(&self.world) && drawn.matrix.is_identity()) {
            let pivot = (
                drawn.rect.loc.x + drawn.rect.size.w * f64::from(drawn.pivot.0),
                drawn.rect.loc.y + drawn.rect.size.h * f64::from(drawn.pivot.1),
            );
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a matrix is f32, and every number here is screen-sized"
            )]
            let (px, py) = (pivot.0 as f32, pivot.1 as f32);
            drawn.matrix = drawn
                .matrix
                .then(Mat4::translate(px, py, 0.0))
                .then(self.world)
                .then(Mat4::translate(-px, -py, 0.0));
            drawn.z += depth(&self.world, pivot.0, pivot.1);
        }
        if self.backface && faces_away(&drawn) {
            drawn.opacity = 0.0;
        }
        drawn
    }

    /// How far this displaces something, which is all a rebase needs.
    pub(crate) const fn offset(self) -> (f64, f64) {
        (self.dx, self.dy)
    }
}

impl Blend for Shift {
    fn blend(self, other: Self, progress: f64) -> Self {
        Self {
            dx: solium_animation::lerp(self.dx, other.dx, progress),
            dy: solium_animation::lerp(self.dy, other.dy, progress),
            #[expect(
                clippy::cast_possible_truncation,
                reason = "an opacity is a small float either way"
            )]
            opacity: solium_animation::lerp(
                f64::from(self.opacity),
                f64::from(other.opacity),
                progress,
            ) as f32,
            matrix: self.matrix.blend(other.matrix, progress),
            backface: if progress < 1.0 {
                self.backface || other.backface
            } else {
                other.backface
            },
            ..Self::NONE
        }
        .posed(self.pose.blend(other.pose, progress))
    }
}

impl crate::present::Carried for Shift {
    fn measures(self) -> crate::present::Rate {
        let pose = self.pose;
        [
            self.dx,
            self.dy,
            f64::from(self.opacity),
            pose.translate[0],
            pose.translate[1],
            pose.translate[2],
            pose.rotate[0],
            pose.rotate[1],
            pose.rotate[2],
            pose.scale,
            pose.perspective,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
        ]
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "an opacity is a small float either way"
    )]
    fn with_measures(
        self,
        [dx, dy, opacity, x, y, z, rx, ry, rz, scale, perspective, ..]: crate::present::Rate,
    ) -> Self {
        Self {
            dx,
            dy,
            opacity: opacity.clamp(0.0, 1.0) as f32,
            ..self
        }
        .posed(Pose {
            translate: [x, y, z],
            rotate: [rx, ry, rz],
            scale: scale.max(0.0),
            perspective: perspective.max(0.0),
            ..self.pose
        })
    }

    fn drawn(transform: &Transform<Self>, now: Duration) -> Self {
        transform.at(now)
    }
}

/// One thing a selection can name.
///
/// The vocabulary from the design's table, less the two that are not addressable
/// yet. A *layer* within a pane's style now exists — a style bundle declares
/// them and `Decoration` holds one scene each — but naming one still needs a way
/// to say *which* pane's, which no selection can spell; and a group naming
/// another group is recursion nobody has asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Member {
    /// A window, by the id scripts hold it as.
    Window(u64),
    /// A surface a script declared. See [`SurfaceId`] for why this is a number
    /// and not the name the script wrote.
    Surface(SurfaceId),
    /// Every node drawn on one monitor, by connector name.
    ///
    /// The selection that *is* an output — what a whole-screen transform or a
    /// global shader names. Live rather than expanded at declaration, so a
    /// window opened on that screen afterwards is in it.
    ///
    /// **Windows and scripted surfaces, not layer-shell clients.** A bar that
    /// is somebody else's client is drawn from its own layer map and reaches the
    /// frame without passing through a pane's transform at all; giving it one is
    /// its own change and the design defers it.
    Monitor(Box<str>),
}

/// Who is in a group.
///
/// `on` is here rather than on each surface because it is a property of the
/// *selection*: "desk 2 on DP-1" is one idea, and spelling the monitor out
/// against every surface in it is three chances to spell it differently. A
/// surface declared `on = "every-monitor"` is several things wearing one name,
/// and a desk wants one of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) members: Vec<Member>,
    /// Narrows the surfaces in this selection to one monitor's instance.
    /// `None` takes every instance, which is what a group that is not about a
    /// particular screen means.
    pub(crate) on: Option<Box<str>>,
}

impl Selection {
    fn holds_window(&self, id: u64, monitor: Option<&str>) -> bool {
        self.members.iter().any(|member| match member {
            Member::Window(each) => *each == id,
            Member::Monitor(name) => monitor == Some(&**name),
            Member::Surface(_) => false,
        })
    }

    fn holds_surface(&self, id: SurfaceId, monitor: &str) -> bool {
        if self.on.as_deref().is_some_and(|only| only != monitor) {
            return false;
        }
        self.members.iter().any(|member| match member {
            Member::Surface(each) => *each == id,
            Member::Monitor(name) => &**name == monitor,
            Member::Window(_) => false,
        })
    }

    /// The windows this names outright, for working out what has to be rebased.
    fn named_windows(&self) -> impl Iterator<Item = u64> + '_ {
        self.members.iter().filter_map(|member| match member {
            Member::Window(id) => Some(*id),
            Member::Surface(_) | Member::Monitor(_) => None,
        })
    }

    fn names_a_monitor(&self) -> bool {
        self.members
            .iter()
            .any(|member| matches!(member, Member::Monitor(_)))
    }
}

/// Turn the names a script wrote into the selection the compositor holds.
///
/// The one seam between `group`'s strings and [`Member`], and it is a free
/// function rather than a method on `Solium` because it needs exactly one thing
/// from the compositor — the name table — and a test proving the shipped
/// workspace slide carries its wallpaper has to make the same conversion the
/// compositor makes, not a second one that could drift from it.
///
/// A surface that has never been declared is dropped rather than interned: the
/// name table is what makes an id stable across a redeclaration, and feeding it
/// every misspelling a configuration contains would make it grow on typos. A
/// selection naming a surface that does not exist selects nothing, which is what
/// it means.
pub(crate) fn selection_of(
    asked: &crate::script::Selection,
    surfaces: &crate::scripted::Surfaces,
) -> Selection {
    let mut members =
        Vec::with_capacity(asked.windows.len() + asked.surfaces.len() + asked.monitors.len());
    members.extend(asked.windows.iter().copied().map(Member::Window));
    for name in &asked.surfaces {
        match surfaces.named(name) {
            Some(id) => members.push(Member::Surface(id)),
            None => tracing::warn!(
                surface = name,
                "a selection names a surface nothing has declared"
            ),
        }
    }
    members.extend(
        asked
            .monitors
            .iter()
            .map(|name| Member::Monitor(name.as_str().into())),
    );
    Selection {
        members,
        on: asked.on.as_deref().map(Into::into),
    }
}

/// A named selection, and where it is being carried.
#[derive(Debug)]
struct Group {
    name: Box<str>,
    selection: Selection,
    /// The group this one is in: its members are carried by this group and
    /// then by the parent, and its parent, as far up as there are parents.
    parent: Option<Box<str>>,
    /// `None` means "not moved", which is not the same as "moved by nothing":
    /// an identity shift still costs the fold below a visit, and a group that
    /// has landed and been released costs nothing at all.
    travel: Option<Transform<Shift>>,
    /// Where its body has it, which comes before its own shift.
    swing: Option<Swing>,
}

/// How a group's body carries its members (`crate::bodies`): `by` along the
/// plane they lie in, and turned about the middle the body began at.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Swing {
    pub(crate) middle: (f64, f64),
    pub(crate) by: (f64, f64),
    /// Radians, clockwise.
    pub(crate) angle: f64,
}

impl Swing {
    /// This and then `travel`, which an upright one only adds to.
    /// `tests::a_body_carries_a_group_before_its_own_shift`.
    fn then(self, travel: Shift) -> Shift {
        if self.angle == 0.0 {
            return Shift {
                dx: travel.dx + self.by.0,
                dy: travel.dy + self.by.1,
                ..travel
            };
        }
        // A member is moved by its shift before it is turned, so the middle
        // it turns about has moved as far.
        let (x, y) = (self.middle.0 + travel.dx, self.middle.1 + travel.dy);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a matrix is f32, and every number here is screen-sized"
        )]
        let world = Mat4::translate(-x as f32, -y as f32, 0.0)
            .then(Mat4::rotate_z(self.angle as f32))
            .then(Mat4::translate(
                (x + self.by.0) as f32,
                (y + self.by.1) as f32,
                0.0,
            ))
            .then(travel.world);
        Shift { world, ..travel }
    }
}

impl Group {
    fn shift(&self, now: Duration) -> Shift {
        let travel = self
            .travel
            .map_or(Shift::NONE, |transform| transform.at(now));
        match self.swing {
            None => travel,
            Some(swing) => swing.then(travel),
        }
    }

    /// Where it is being carried to: the shift [`Self::shift`] lands on.
    fn bound(&self) -> Shift {
        let travel = self
            .travel
            .map_or(Shift::NONE, |transform| transform.target());
        match self.swing {
            None => travel,
            Some(swing) => swing.then(travel),
        }
    }
}

/// The most parents a group's members are carried by: a loop of parents
/// climbs no further.
const DEEPEST: usize = 16;

/// Every selection a script has named.
///
/// A `Vec` and not a map: there are as many of these as a configuration writes
/// down — a handful — and every question asked of them walks all of them anyway,
/// because a node can be in more than one.
#[derive(Debug, Default)]
pub(crate) struct Groups {
    groups: Vec<Group>,
    /// Whether any selection names a monitor, so the compositor can skip working
    /// out which screen a window is on when nothing has asked.
    monitors_named: bool,
}

/// What a membership change displaces, and by how far.
///
/// Handed back rather than applied here, because putting a window back where it
/// was is `present::rebase`'s job and this module holds no panes.
pub(crate) type Displaced = Vec<(u64, (f64, f64))>;

impl Groups {
    /// Whether anything at all is grouped. The first gate on the cheap path.
    /// Every group's own shift at `now`, by its name, in the order they
    /// were declared: what a scene reads as `Solium.groups`
    /// (`models::groups`), so a scene can draw a world the window manager's
    /// poses move, its camera where theirs is.
    pub(crate) fn poses(&self, now: Duration) -> impl Iterator<Item = (&str, Shift)> {
        self.groups
            .iter()
            .map(move |group| (&*group.name, group.shift(now)))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Whether any selection names a monitor rather than its contents.
    ///
    /// Read before asking the compositor which screen a pane is on: that is a
    /// geometric search per pane per frame, and no shipped configuration pays
    /// for it.
    pub(crate) const fn names_monitors(&self) -> bool {
        self.monitors_named
    }

    fn find(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|group| &*group.name == name)
    }

    /// Name a selection, or say who is in one that already has a name.
    ///
    /// Re-declaring replaces the membership and **keeps the transform**, which
    /// is what makes a mode that rebuilds its groups every time it runs — which
    /// is every mode — not restart its own animation.
    ///
    /// Returns the windows whose total displacement changed as a result, so the
    /// caller can keep them looking where they are. See [`crate::present::rebase`] for
    /// why that matters: without it, sending a window to another workspace stops
    /// sliding and starts teleporting.
    pub(crate) fn declare(
        &mut self,
        name: &str,
        selection: Selection,
        parent: Option<&str>,
        now: Duration,
    ) -> Displaced {
        let parent: Option<Box<str>> = parent.map(Into::into);
        if self
            .find(name)
            .is_some_and(|group| group.selection == selection && group.parent == parent)
        {
            return Displaced::new();
        }
        let watched = self.watched(name, &selection);
        let before = self.offsets(&watched, now);
        match self.groups.iter_mut().find(|group| &*group.name == name) {
            Some(group) => {
                group.selection = selection;
                group.parent = parent;
            }
            None => self.groups.push(Group {
                name: name.into(),
                selection,
                parent,
                travel: None,
                swing: None,
            }),
        }
        self.refresh_monitors();
        self.displaced(&watched, &before, now)
    }

    /// Forget a selection. Its members go back to being drawn where they live.
    pub(crate) fn forget(&mut self, name: &str, now: Duration) -> Displaced {
        let Some(group) = self.find(name) else {
            return Displaced::new();
        };
        let watched: Vec<u64> = group.selection.named_windows().collect();
        let before = self.offsets(&watched, now);
        self.groups.retain(|group| &*group.name != name);
        self.refresh_monitors();
        self.displaced(&watched, &before, now)
    }

    /// Carry a named selection to `to`, over `duration`.
    ///
    /// Nothing happens to a name nobody has declared: a transform on a selection
    /// that does not exist has no members to apply it to, and inventing an empty
    /// group to hold it would mean a typo silently becoming a thing.
    pub(crate) fn present(
        &mut self,
        name: &str,
        to: Shift,
        now: Duration,
        duration: Duration,
        easing: Curve,
    ) -> bool {
        let Some(group) = self.groups.iter_mut().find(|group| &*group.name == name) else {
            return false;
        };
        let from = group
            .travel
            .map_or(Shift::NONE, |transform| transform.at(now));
        // At the speed it was going: a desk sliding away when another switch
        // comes slows and turns, rather than turning in a frame
        // (`tests::a_desk_switched_again_mid_slide_keeps_its_speed`).
        let velocity = group.travel.and_then(|transform| transform.velocity(now));
        // Never released: a selection asked to sit a screen to the left has to
        // stay there. What releases is `clear`, which is the call that means
        // "back to nothing".
        group.travel =
            Some(Transform::new(from, to, now, duration, easing, false).carrying(velocity));
        true
    }

    /// Whether a selection of this name is declared.
    pub(crate) fn holds(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    /// Have a body carry a selection, or no longer. `false` for a name
    /// nothing declared.
    pub(crate) fn swing(&mut self, name: &str, swing: Option<Swing>) -> bool {
        self.groups
            .iter_mut()
            .find(|group| &*group.name == name)
            .map(|group| group.swing = swing)
            .is_some()
    }

    /// What a body carried a selection `by` is the selection's own shift from
    /// now on, and goes on at the `speed` the body had, `on` further, as the
    /// motion comes to its end.
    /// `tests::a_group_lands_where_its_body_was_going`.
    pub(crate) fn land(
        &mut self,
        name: &str,
        by: (f64, f64),
        speed: (f64, f64),
        on: solium_bodies::Vector,
        motion: solium_animation::AnimationSpec,
        now: Duration,
    ) {
        let Some(group) = self.groups.iter_mut().find(|group| &*group.name == name) else {
            return;
        };
        let (mut from, mut to) = group
            .travel
            .map_or((Shift::NONE, Shift::NONE), |transform| {
                (transform.at(now), transform.target())
            });
        from.dx += by.0;
        from.dy += by.1;
        to.dx += by.0 + on.x;
        to.dy += by.1 + on.y;
        let mut velocity = group
            .travel
            .and_then(|transform| transform.velocity(now))
            .unwrap_or_default();
        velocity[0] += speed.0;
        velocity[1] += speed.1;
        group.travel = Some(
            Transform::new(from, to, now, motion.duration, motion.easing, false)
                .carrying(Some(velocity)),
        );
    }

    /// Carry a selection back to doing nothing, and then stop carrying it.
    pub(crate) fn clear(
        &mut self,
        name: &str,
        now: Duration,
        duration: Duration,
        easing: Curve,
    ) -> bool {
        let Some(group) = self.groups.iter_mut().find(|group| &*group.name == name) else {
            return false;
        };
        let Some(current) = group.travel else {
            return false;
        };
        group.travel = Some(
            Transform::new(current.at(now), Shift::NONE, now, duration, easing, true)
                .carrying(current.velocity(now)),
        );
        true
    }

    /// How a window is carried this instant, across every selection it is in.
    ///
    /// `monitor` is its screen's connector name, and only has to be worked out
    /// when [`Self::names_monitors`] says something asked.
    pub(crate) fn on_window(&self, id: u64, monitor: Option<&str>, now: Duration) -> Shift {
        self.fold(now, |group| group.selection.holds_window(id, monitor))
    }

    /// The names of every selection a window is in this instant, in
    /// declaration order: what a window whose client has gone keeps, so that
    /// [`Self::on_named`] can go on carrying it with its desk however the desk
    /// is redeclared after it. See `crate::pane::Left::groups`.
    pub(crate) fn holding_window(&self, id: u64, monitor: Option<&str>) -> Vec<Box<str>> {
        self.groups
            .iter()
            .filter(|group| group.selection.holds_window(id, monitor))
            .map(|group| group.name.clone())
            .collect()
    }

    /// How the selections with these names carry a node this instant, whoever
    /// they hold now.
    pub(crate) fn on_named(&self, names: &[Box<str>], now: Duration) -> Shift {
        self.fold(now, |group| names.contains(&group.name))
    }

    /// The same, for one monitor's instance of a scripted surface.
    pub(crate) fn on_surface(&self, id: SurfaceId, monitor: &str, now: Duration) -> Shift {
        self.fold(now, |group| group.selection.holds_surface(id, monitor))
    }

    /// Where a window's selections are carrying it: what [`Self::on_window`]
    /// is headed for, rather than where it has got to.
    ///
    /// **Not `on_window` asked late.** An animation's progress at its end is
    /// its curve's value at 1, which for a spring is `Spring::value_at` its
    /// settling time -- within the spring's epsilon of 1, and not 1. So a desk
    /// cleared with `easing = "spring"` is still a pixel or two away at any
    /// instant, however late, until [`Self::settle`] retires the travel; the
    /// target is exactly nothing from the frame the clear starts.
    /// `a_selection_cleared_on_a_spring_is_bound_for_nothing_before_it_gets_there`.
    pub(crate) fn bound_for_window(&self, id: u64, monitor: Option<&str>) -> Shift {
        if self.groups.is_empty() {
            return Shift::NONE;
        }
        self.groups
            .iter()
            .filter(|group| group.selection.holds_window(id, monitor))
            .fold(Shift::NONE, |so_far, group| {
                so_far.and(self.up(group, Group::bound))
            })
    }

    fn fold(&self, now: Duration, wanted: impl Fn(&Group) -> bool) -> Shift {
        if self.groups.is_empty() {
            return Shift::NONE;
        }
        self.groups
            .iter()
            .filter(|group| wanted(group))
            .fold(Shift::NONE, |so_far, group| {
                so_far.and(self.up(group, |group| group.shift(now)))
            })
    }

    /// How `group` carries its members, with each of its parents' after its
    /// own, as far up as there are parents and no further than
    /// [`DEEPEST`]: a parent named that nothing declared ends the climb, and
    /// so does a loop of parents.
    fn up(&self, group: &Group, shift: impl Fn(&Group) -> Shift) -> Shift {
        let mut carried = shift(group);
        let mut parent = group.parent.as_deref();
        for _ in 0..DEEPEST {
            let Some(above) = parent.and_then(|name| self.find(name)) else {
                break;
            };
            carried = carried.and(shift(above));
            parent = above.parent.as_deref();
        }
        carried
    }

    /// Retire transforms that have landed. Returns whether any is still moving.
    ///
    /// Every group is visited deliberately, exactly as `Solium::settle` visits
    /// every pane: a short-circuit would leave later selections carried for ever.
    pub(crate) fn settle(&mut self, now: Duration) -> bool {
        let mut animating = false;
        for group in &mut self.groups {
            let Some(travel) = group.travel else {
                continue;
            };
            if travel.finished(now) {
                if travel.releases() {
                    group.travel = None;
                }
            } else {
                animating = true;
            }
        }
        animating
    }

    /// The windows a declaration could move: the ones it names now, and the ones
    /// the selection of that name used to hold.
    ///
    /// Only windows named outright. A `Member::Monitor` selection changes what
    /// is on a screen when the *user* drags a window across a bezel, which no
    /// declaration observes — so there is nothing here a rebase could be honest
    /// about, and pretending otherwise would move windows nobody moved.
    fn watched(&self, name: &str, incoming: &Selection) -> Vec<u64> {
        let mut watched: Vec<u64> = incoming.named_windows().collect();
        if let Some(group) = self.find(name) {
            for id in group.selection.named_windows() {
                if !watched.contains(&id) {
                    watched.push(id);
                }
            }
        }
        watched
    }

    fn offsets(&self, windows: &[u64], now: Duration) -> Vec<(f64, f64)> {
        windows
            .iter()
            .map(|id| self.on_window(*id, None, now).offset())
            .collect()
    }

    /// What each watched window has to be put back by to stay where it looks.
    fn displaced(&self, windows: &[u64], before: &[(f64, f64)], now: Duration) -> Displaced {
        windows
            .iter()
            .zip(before)
            .filter_map(|(id, was)| {
                let now = self.on_window(*id, None, now).offset();
                let by = (was.0 - now.0, was.1 - now.1);
                (by.0 != 0.0 || by.1 != 0.0).then_some((*id, by))
            })
            .collect()
    }

    fn refresh_monitors(&mut self) {
        self.monitors_named = self
            .groups
            .iter()
            .any(|group| group.selection.names_a_monitor());
    }
}

#[cfg(test)]
mod tests {
    use super::{Group, Groups, Member, Selection, Shift};
    use crate::present::{Blend, Curve, Frame};
    use smithay::utils::{Logical, Rectangle};
    use std::time::Duration;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    fn by(dx: f64, dy: f64) -> Shift {
        Shift {
            dx,
            dy,
            ..Shift::NONE
        }
    }

    fn desk(windows: &[u64], surfaces: &[u32]) -> Selection {
        Selection {
            members: windows
                .iter()
                .map(|id| Member::Window(*id))
                .chain(
                    surfaces
                        .iter()
                        .map(|id| Member::Surface(crate::scripted::SurfaceId::from_raw(*id))),
                )
                .collect(),
            on: None,
        }
    }

    fn at(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    /// **A node in no group is drawn exactly as it was.**
    ///
    /// The rule the whole design rests on, asserted on the value rather than
    /// argued: an identity shift returns the frame it was handed, bit for bit,
    /// so a desktop that has declared nothing emits what it emitted before.
    #[test]
    fn nothing_grouped_costs_nothing() {
        let groups = Groups::default();
        assert!(groups.is_empty());
        assert!(!groups.names_monitors());

        let frame = Frame::real(rect(100, 200, 800, 600));
        let shift = groups.on_window(1, None, at(0));
        assert_eq!(shift, Shift::NONE);
        assert_eq!(shift.apply(frame), frame);

        // And a group that exists but has never been carried is the same.
        let mut declared = Groups::default();
        declared.declare("desk", desk(&[1], &[]), None, at(0));
        assert!(declared.on_window(1, None, at(0)).is_identity());
        assert_eq!(declared.on_window(1, None, at(0)).apply(frame), frame);
    }

    /// **A window and a surface in one selection move by the same amount, at
    /// every instant of the animation and not merely at the end.**
    ///
    /// This is the whole of "the workspace slide stops leaving the wallpaper
    /// behind", reduced to the arithmetic that makes it true. Checking only the
    /// destination would pass for two things animated separately on two clocks,
    /// which is exactly the bug — they arrive together and travel apart.
    #[test]
    fn a_window_and_a_surface_travel_as_one() {
        let mut groups = Groups::default();
        let wallpaper = crate::scripted::SurfaceId::from_raw(7);
        groups.declare("desk-2", desk(&[3, 9], &[7]), None, at(0));
        groups.present("desk-2", by(-2560.0, 0.0), at(0), at(300), Curve::OutCubic);

        let mut moved = false;
        for step in 0..=10 {
            let now = at(step * 30);
            let window = groups.on_window(3, None, now).offset();
            let other = groups.on_window(9, None, now).offset();
            let surface = groups.on_surface(wallpaper, "DP-1", now).offset();
            assert_eq!(
                window, surface,
                "at {now:?} the wallpaper was {surface:?} and the window {window:?}: \
                 one call, one animation, and they are already apart"
            );
            assert_eq!(window, other, "two windows in one selection disagreed");
            moved |= window.0 != 0.0;
        }
        assert!(moved, "nothing moved at all; the test proves nothing");
        assert_eq!(
            groups.on_surface(wallpaper, "DP-1", at(300)).offset(),
            (-2560.0, 0.0)
        );
    }

    /// **A desk switched again mid-slide keeps its speed.** Half way through a
    /// slide to the left, the switch is undone: the desk was moving left at
    /// its fastest, and in the next millisecond it must still be moving left
    /// at that speed, not already rushing right, as a slide restarted from
    /// rest did. And it still lands back where it started, and stops there.
    #[test]
    fn a_desk_switched_again_mid_slide_keeps_its_speed() {
        let spring = Curve::Spring(solium_animation::Spring {
            stiffness: 420.0,
            damping: 2.0 * 420.0_f64.sqrt(),
            ..solium_animation::Spring::default()
        });
        let mut groups = Groups::default();
        groups.declare("desk-2", desk(&[3], &[]), None, at(0));
        groups.present("desk-2", by(-2560.0, 0.0), at(0), at(0), spring);
        let speed = |groups: &Groups, millis: u64| {
            let before = groups.on_window(3, None, at(millis)).offset().0;
            let after = groups.on_window(3, None, at(millis + 1)).offset().0;
            (after - before) * 1000.0
        };

        let going = speed(&groups, 60);
        groups.present("desk-2", by(0.0, 0.0), at(61), at(0), spring);
        let turned = speed(&groups, 61);

        assert!(
            going < -1000.0,
            "the first slide was not under way: {going} px/s"
        );
        assert!(
            (turned - going).abs() < 0.05 * going.abs(),
            "switched back mid-slide, the desk went from {going} to {turned} px/s in a millisecond"
        );
        let end = at(1500);
        assert!(groups.on_window(3, None, end).offset().0.abs() < 0.5);
        assert!(speed(&groups, 1500).abs() < 1.0, "it did not come to rest");
    }

    /// **A surface a group narrows to one monitor moves only there.**
    ///
    /// `on = "every-monitor"` makes one name into several things, and a desk is
    /// about one screen. Without the narrowing, switching the left monitor's
    /// workspace slides the right monitor's wallpaper off too.
    #[test]
    fn a_monitor_scoped_selection_leaves_the_other_screen_alone() {
        let mut groups = Groups::default();
        let wallpaper = crate::scripted::SurfaceId::from_raw(7);
        let mut selection = desk(&[], &[7]);
        selection.on = Some("DP-1".into());
        groups.declare("desk-2@DP-1", selection, None, at(0));
        groups.present("desk-2@DP-1", by(-2560.0, 0.0), at(0), at(0), Curve::Linear);

        assert_eq!(
            groups.on_surface(wallpaper, "DP-1", at(0)).offset(),
            (-2560.0, 0.0)
        );
        assert_eq!(
            groups.on_surface(wallpaper, "HDMI-A-1", at(0)).offset(),
            (0.0, 0.0)
        );
    }

    /// **A member's own transform survives the group's, and composes with it.**
    ///
    /// The claim that makes a group different from a loop: a window tilted
    /// inside a moving desk stays tilted, and moves.
    #[test]
    fn a_members_own_transform_composes_rather_than_being_replaced() {
        let mut groups = Groups::default();
        groups.declare("desk", desk(&[1], &[]), None, at(0));
        groups.present("desk", by(-100.0, 25.0), at(0), at(0), Curve::Linear);

        let tilted = Frame {
            matrix: crate::mat4::Mat4::rotate_y(0.4),
            ..Frame::real(rect(10, 20, 300, 200))
        }
        .with_opacity(0.5);
        let drawn = groups.on_window(1, None, at(0)).apply(tilted);

        assert_eq!(drawn.rect.loc.x, -90.0);
        assert_eq!(drawn.rect.loc.y, 45.0);
        assert_eq!(
            drawn.rect.size, tilted.rect.size,
            "a translation must not resize anything"
        );
        assert_eq!(
            drawn.matrix, tilted.matrix,
            "the member's own tilt is still exactly its own tilt"
        );
        assert!((drawn.opacity - 0.5).abs() < f32::EPSILON);
    }

    /// **Two selections over one window both apply.**
    #[test]
    fn selections_compose() {
        let mut groups = Groups::default();
        groups.declare("desk", desk(&[1], &[]), None, at(0));
        groups.declare("screen", desk(&[1], &[]), None, at(0));
        groups.present("desk", by(-100.0, 0.0), at(0), at(0), Curve::Linear);
        groups.present(
            "screen",
            Shift {
                dx: 0.0,
                dy: -40.0,
                opacity: 0.5,
                ..Shift::NONE
            },
            at(0),
            at(0),
            Curve::Linear,
        );
        let shift = groups.on_window(1, None, at(0));
        assert_eq!(shift.offset(), (-100.0, -40.0));
        assert!((shift.opacity - 0.5).abs() < f32::EPSILON);
    }

    /// **A window that changes selection is put back where it was.**
    ///
    /// `super+shift+2` sends a window to another workspace, and with a group per
    /// desk that is a membership change rather than a transform. The difference
    /// between the two desks' offsets lands on the window in one frame, so
    /// without the displacement reported here it teleports — a shipped binding
    /// that used to slide.
    #[test]
    fn moving_between_selections_reports_what_has_to_be_put_back() {
        let mut groups = Groups::default();
        groups.declare("desk-1", desk(&[1], &[]), None, at(0));
        groups.declare("desk-2", desk(&[], &[]), None, at(0));
        groups.present("desk-2", by(-2560.0, 0.0), at(0), at(0), Curve::Linear);

        // Window 1 leaves desk 1 for desk 2, which is a screen to the left.
        let out = groups.declare("desk-1", desk(&[], &[]), None, at(0));
        assert!(out.is_empty(), "leaving a desk that is not carried is free");
        let displaced = groups.declare("desk-2", desk(&[1], &[]), None, at(0));
        assert_eq!(
            displaced,
            vec![(1, (2560.0, 0.0))],
            "the window has to be put a screen back to the right to stay \
             where it is looking"
        );
    }

    /// And nothing is reported when nothing actually moved.
    #[test]
    fn joining_a_selection_that_is_going_nowhere_displaces_nothing() {
        let mut groups = Groups::default();
        groups.declare("desk-1", desk(&[], &[]), None, at(0));
        assert!(
            groups
                .declare("desk-1", desk(&[1, 2], &[]), None, at(0))
                .is_empty()
        );
        // Re-declaring the same membership is not a change at all.
        assert!(
            groups
                .declare("desk-1", desk(&[1, 2], &[]), None, at(0))
                .is_empty()
        );
    }

    /// **Forgetting a selection puts its members back.**
    #[test]
    fn forgetting_a_selection_reports_the_way_back() {
        let mut groups = Groups::default();
        groups.declare("desk-2", desk(&[4], &[]), None, at(0));
        groups.present("desk-2", by(0.0, -1440.0), at(0), at(0), Curve::Linear);
        assert_eq!(
            groups.forget("desk-2", at(0)),
            vec![(4, (0.0, -1440.0))],
            "a window whose desk has gone is drawn where the desk left it, \
             and animates home from there"
        );
        assert!(groups.is_empty());
        assert!(groups.forget("desk-2", at(0)).is_empty());
    }

    /// **A selection that is a monitor takes what is on it, live.**
    ///
    /// "The whole screen", nameable — which is the other half of what this item
    /// exists for, and what a global shader will select with.
    #[test]
    fn a_monitor_is_a_selection() {
        let mut groups = Groups::default();
        groups.declare(
            "screen",
            Selection {
                members: vec![Member::Monitor("DP-1".into())],
                on: None,
            },
            None,
            at(0),
        );
        assert!(groups.names_monitors());
        groups.present("screen", by(0.0, 30.0), at(0), at(0), Curve::Linear);

        // A window nobody named, on that screen, is in it.
        assert_eq!(
            groups.on_window(99, Some("DP-1"), at(0)).offset(),
            (0.0, 30.0)
        );
        assert_eq!(
            groups.on_window(99, Some("HDMI-A-1"), at(0)).offset(),
            (0.0, 0.0)
        );
        // And so is a surface drawn there, without being named either.
        let bar = crate::scripted::SurfaceId::from_raw(2);
        assert_eq!(groups.on_surface(bar, "DP-1", at(0)).offset(), (0.0, 30.0));
        assert_eq!(
            groups.on_surface(bar, "HDMI-A-1", at(0)).offset(),
            (0.0, 0.0)
        );

        groups.forget("screen", at(0));
        assert!(
            !groups.names_monitors(),
            "the compositor must stop paying for a question nobody is asking"
        );
    }

    /// **A carried selection stops asking for frames when it lands.**
    ///
    /// The same shape `present::settle` has for a pane, and for the same reason:
    /// a group animates on the compositor's clock and damages nothing, so the
    /// next frame only comes because this said so — and a `true` that never
    /// becomes `false` is a compositor that never sleeps.
    #[test]
    fn a_selection_that_lands_lets_the_loop_go_idle() {
        let mut groups = Groups::default();
        groups.declare("desk", desk(&[1], &[]), None, at(0));
        groups.present("desk", by(-2560.0, 0.0), at(0), at(300), Curve::OutCubic);

        assert!(groups.settle(at(150)), "still travelling");
        assert!(!groups.settle(at(300)), "it has arrived");
        assert_eq!(
            groups.on_window(1, None, at(600)).offset(),
            (-2560.0, 0.0),
            "and it stays where it was carried; only `clear` brings it back"
        );

        groups.clear("desk", at(600), at(300), Curve::OutCubic);
        assert!(groups.settle(at(750)));
        assert!(!groups.settle(at(900)));
        assert!(
            groups.on_window(1, None, at(900)).is_identity(),
            "a cleared selection is back to costing nothing"
        );
    }

    /// **A selection cleared on a spring is bound for nothing before it gets
    /// there**, and gets there exactly.
    ///
    /// The desk a workspace switch goes to is cleared from a screen away. Its
    /// target is nothing from the start. On `outCubic` its progress at the
    /// end is exactly 1, and on a spring now too: it was the spring's value at
    /// its settling time, within its epsilon of 1 and no closer, so asked an
    /// hour later a desk was still a pixel or two off until `settle` dropped
    /// the travel (`solium_animation`'s `a_spring_lands_exactly_on_its_target`).
    #[test]
    fn a_selection_cleared_on_a_spring_is_bound_for_nothing_before_it_gets_there() {
        let spring = Curve::Spring(solium_animation::Spring::default());
        let mut groups = Groups::default();
        groups.declare("desk", desk(&[1], &[]), None, at(0));
        groups.present("desk", by(2035.2, 0.0), at(0), at(0), Curve::Linear);
        assert_eq!(
            groups.bound_for_window(1, None).offset(),
            (2035.2, 0.0),
            "a selection presented a screen away is bound for a screen away"
        );

        groups.clear("desk", at(0), at(300), spring);
        let an_hour_on = Duration::from_secs(60 * 60);
        let (late, _) = groups.on_window(1, None, an_hour_on).offset();
        assert!(
            late.abs() < f64::EPSILON,
            "a spring cleared an hour ago is still {late} off"
        );
        assert_eq!(
            groups.bound_for_window(1, None),
            Shift::NONE,
            "a selection being cleared is not bound for nothing"
        );
        // And the control: on `outCubic` the two answers agree.
        groups.present("desk", by(2035.2, 0.0), at(0), at(0), Curve::Linear);
        groups.clear("desk", at(0), at(300), Curve::OutCubic);
        assert_eq!(groups.on_window(1, None, an_hour_on).offset(), (0.0, 0.0));

        assert!(!groups.settle(an_hour_on), "it has landed, and is retired");
        assert_eq!(groups.bound_for_window(1, None), Shift::NONE);
        assert!(
            groups.bound_for_window(2, None).is_identity(),
            "a window in no selection is bound for nothing"
        );
    }

    /// A transform on a name nobody declared does nothing, rather than inventing
    /// an empty selection for a typo to live in.
    #[test]
    fn carrying_a_name_nobody_declared_does_nothing() {
        let mut groups = Groups::default();
        assert!(!groups.present("desk-9", by(10.0, 0.0), at(0), at(0), Curve::Linear));
        assert!(!groups.clear("desk-9", at(0), at(0), Curve::Linear));
        assert!(groups.is_empty());
    }

    /// Re-declaring a selection keeps it where it is rather than restarting it.
    ///
    /// Every mode rebuilds its groups each time it runs — `workspaces.apply`
    /// does exactly that — so a declaration that reset the transform would make
    /// a slide start over each time a window opened.
    #[test]
    fn redeclaring_a_selection_does_not_restart_its_animation() {
        let mut groups = Groups::default();
        groups.declare("desk", desk(&[1], &[]), None, at(0));
        groups.present("desk", by(-1000.0, 0.0), at(0), at(200), Curve::Linear);
        let midway = groups.on_window(1, None, at(100)).offset();
        assert_eq!(midway, (-500.0, 0.0));

        groups.declare("desk", desk(&[1, 2], &[]), None, at(100));
        assert_eq!(
            groups.on_window(1, None, at(100)).offset(),
            midway,
            "the slide carried on from where it was"
        );
        assert_eq!(groups.on_window(1, None, at(200)).offset(), (-1000.0, 0.0));
    }

    /// A blend of two shifts is what the holder in `present.rs` asks of it.
    #[test]
    fn a_shift_blends_every_part_of_itself() {
        let from = Shift::NONE;
        let to = Shift {
            dx: 100.0,
            dy: -50.0,
            opacity: 0.0,
            ..Shift::NONE
        };
        let half = from.blend(to, 0.5);
        assert_eq!(half.dx, 50.0);
        assert_eq!(half.dy, -25.0);
        assert!((half.opacity - 0.5).abs() < f32::EPSILON);
    }

    /// The `Group` type is private; this keeps the field in the test module's
    /// view so a future reader can see there is exactly one transform per group.
    #[test]
    fn a_group_holds_one_transform() {
        let group = Group {
            swing: None,
            name: "desk".into(),
            selection: Selection::default(),
            parent: None,
            travel: None,
        };
        assert!(group.shift(at(0)).is_identity());
    }

    use super::Pose;

    /// Where a frame's four corners are drawn: top left, top right, bottom
    /// right, bottom left, through its matrix about its pivot.
    fn corners(frame: &Frame) -> Vec<(f64, f64)> {
        let rect = frame.rect;
        let pivot = (
            rect.loc.x + rect.size.w * f64::from(frame.pivot.0),
            rect.loc.y + rect.size.h * f64::from(frame.pivot.1),
        );
        [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
            .iter()
            .map(|(u, v)| {
                #[expect(clippy::cast_possible_truncation, reason = "test numbers are small")]
                let (x, y) = frame
                    .matrix
                    .project(
                        (rect.loc.x + rect.size.w * u - pivot.0) as f32,
                        (rect.loc.y + rect.size.h * v - pivot.1) as f32,
                        0.0,
                    )
                    .expect("in front of the viewer");
                (f64::from(x) + pivot.0, f64::from(y) + pivot.1)
            })
            .collect()
    }

    fn near(got: &[(f64, f64)], want: &[(f64, f64)]) -> bool {
        got.iter()
            .zip(want)
            .all(|(a, b)| (a.0 - b.0).abs() < 1e-2 && (a.1 - b.1).abs() < 1e-2)
    }

    fn posed(pose: Pose) -> Shift {
        Shift::NONE.posed(pose)
    }

    /// **A pose turns every member about one origin**, as one thing: a
    /// quarter turn about the screen's origin puts a window's top-right
    /// corner where its bottom-left was, mirrored to the other side, rather
    /// than turning the window about its own centre.
    #[test]
    fn a_pose_turns_its_members_about_one_origin() {
        let window = Frame::real(rect(100, 0, 100, 50));
        let turned = posed(Pose {
            rotate: [0.0, 0.0, 90.0],
            ..Pose::NONE
        })
        .apply(window);
        // Turned a quarter about (0, 0), y down: (x, y) goes to (-y, x).
        assert!(
            near(
                &corners(&turned),
                &[(0.0, 100.0), (0.0, 200.0), (-50.0, 200.0), (-50.0, 100.0)]
            ),
            "{:?}",
            corners(&turned)
        );
    }

    /// **A child is carried by its own pose and then its parent's**: moved
    /// 100 to the right by itself, then turned a quarter about the origin
    /// by the parent, its window lands where the move put it, turned.
    #[test]
    fn a_child_is_carried_by_its_pose_and_then_its_parents() {
        let mut groups = Groups::default();
        groups.declare("room", Selection::default(), None, at(0));
        groups.declare("desk", desk(&[1], &[]), Some("room"), at(0));
        let now = at(0);
        let quick = Duration::ZERO;
        groups.present(
            "desk",
            posed(Pose {
                translate: [100.0, 0.0, 0.0],
                ..Pose::NONE
            }),
            now,
            quick,
            Curve::Linear,
        );
        groups.present(
            "room",
            posed(Pose {
                rotate: [0.0, 0.0, 90.0],
                ..Pose::NONE
            }),
            now,
            quick,
            Curve::Linear,
        );
        let drawn = groups
            .on_window(1, None, at(1))
            .apply(Frame::real(rect(0, 0, 100, 50)));
        // Moved to (100..200, 0..50), then turned about (0, 0).
        assert!(
            near(
                &corners(&drawn),
                &[(0.0, 100.0), (0.0, 200.0), (-50.0, 200.0), (-50.0, 100.0)]
            ),
            "{:?}",
            corners(&drawn)
        );
        assert!(
            groups.on_window(2, None, at(1)).is_identity(),
            "a window in neither is carried by neither"
        );
    }

    /// **A member seen from behind is hidden when the shift says so**, and
    /// drawn when it does not: turned half way round about its own middle,
    /// and a quarter, edge on, which is how a face of a turning cube hides.
    #[test]
    fn a_member_seen_from_behind_is_hidden_when_the_shift_says_so() {
        let window = Frame::real(rect(0, 0, 100, 50));
        for degrees in [180.0, 90.0, -90.0] {
            let pose = Pose {
                rotate: [0.0, degrees, 0.0],
                origin: [50.0, 25.0, 0.0],
                perspective: 1000.0,
                ..Pose::NONE
            };
            let hidden = Shift {
                backface: true,
                ..posed(pose)
            }
            .apply(window);
            assert!(!hidden.shows(), "turned {degrees} degrees and still drawn");
            let shown = posed(pose).apply(window);
            assert!(
                shown.shows(),
                "hidden at {degrees} degrees with no backface"
            );
        }
        let facing = Shift {
            backface: true,
            ..posed(Pose {
                rotate: [0.0, 30.0, 0.0],
                origin: [50.0, 25.0, 0.0],
                perspective: 1000.0,
                ..Pose::NONE
            })
        }
        .apply(window);
        assert!(
            facing.shows(),
            "turned 30 degrees, it still faces the viewer"
        );
    }

    /// **A face reaching past the viewer still faces them**: a wall to the
    /// viewer's left, its front toward them, running from in front of them to
    /// behind them, is drawn with the backface on, and the same wall to their
    /// right, its back toward them, is hidden. The eye is at (800, 450),
    /// 1000 in front of the screen.
    #[test]
    fn a_face_reaching_past_the_viewer_still_faces_them() {
        let wall = Frame::real(rect(200, 0, 3000, 900));
        let at = |x: f64| Shift {
            backface: true,
            ..posed(Pose {
                // A quarter turn about the eye's line puts the wall's front
                // toward +x and its length into the screen, from z = 600
                // to z = -2400; moved to x and 900 nearer, it runs from
                // z = 1500, behind the eye, to z = -1500.
                rotate: [0.0, 90.0, 0.0],
                origin: [800.0, 450.0, 0.0],
                translate: [x - 800.0, 0.0, 900.0],
                perspective: 1000.0,
                ..Pose::NONE
            })
        };
        assert!(at(200.0).apply(wall).shows(), "the left wall faces the eye");
        assert!(
            !at(1400.0).apply(wall).shows(),
            "the right wall is seen from behind"
        );
    }

    /// **A face at rest stays on the cheap path**: seen in perspective and
    /// turned by nothing, every point of the screen's plane stays where it
    /// is, so the window is drawn exactly as it was, at depth 0.
    #[test]
    fn a_face_at_rest_in_perspective_stays_flat() {
        let window = Frame::real(rect(10, 20, 300, 200));
        let at_rest = Shift {
            backface: true,
            ..posed(Pose {
                origin: [800.0, 450.0, -800.0],
                perspective: 1600.0,
                ..Pose::NONE
            })
        };
        assert!(at_rest.is_identity());
        assert_eq!(at_rest.apply(window), window);
    }

    /// **A turn passes through every angle**: half way from 0 to 90 degrees
    /// is a pose turned 45, not two matrices averaged into a squashed one.
    #[test]
    fn a_turn_passes_through_every_angle() {
        let from = posed(Pose::NONE);
        let to = posed(Pose {
            rotate: [0.0, 90.0, 0.0],
            ..Pose::NONE
        });
        let half = from.blend(to, 0.5);
        assert!((half.pose.rotate[1] - 45.0).abs() < 1e-9);
        assert_eq!(
            half.world,
            Pose {
                rotate: [0.0, 45.0, 0.0],
                ..Pose::NONE
            }
            .matrix()
        );
    }

    /// **The nearer of two members is drawn in front**: turned about the
    /// screen's middle, the window that swings toward the viewer comes out
    /// higher than the one swinging away.
    #[test]
    fn the_nearer_of_two_members_is_ordered_in_front() {
        let pose = posed(Pose {
            rotate: [0.0, 30.0, 0.0],
            origin: [500.0, 300.0, 0.0],
            perspective: 1500.0,
            ..Pose::NONE
        });
        let left = pose.apply(Frame::real(rect(0, 0, 200, 600)));
        let right = pose.apply(Frame::real(rect(800, 0, 200, 600)));
        // Turned +30 about y, x out to the left comes toward the viewer.
        assert!(left.z > right.z, "{} and {}", left.z, right.z);
    }

    /// **A loop of parents climbs no further than it can**: two groups each
    /// the other's parent are carried by both, and asking does not hang.
    #[test]
    fn a_loop_of_parents_ends() {
        let mut groups = Groups::default();
        groups.declare("a", desk(&[1], &[]), Some("b"), at(0));
        groups.declare("b", Selection::default(), Some("a"), at(0));
        groups.present("a", by(1.0, 0.0), at(0), Duration::ZERO, Curve::Linear);
        let carried = groups.on_window(1, None, at(1));
        assert!(carried.dx >= 1.0, "carried by its own group at least");
    }

    /// Three members in a row, turned a quarter about the middle one by the
    /// body of their group while its own shift takes them 100 across.
    #[test]
    fn a_body_carries_a_group_before_its_own_shift() {
        use super::Swing;
        let mut groups = Groups::default();
        groups.declare("row", desk(&[1], &[]), None, Duration::ZERO);
        assert!(groups.holds("row") && !groups.holds("other"));
        assert!(!groups.swing("other", None));
        groups.present("row", by(100.0, 0.0), at(0), at(0), Curve::Linear);
        let middle = (200.0, 200.0);
        let drawn = |groups: &Groups, frame| groups.on_window(1, None, at(10)).apply(frame);
        let member = Frame::real(rect(350, 150, 100, 100));
        groups.swing(
            "row",
            Some(Swing {
                middle,
                by: (0.0, 50.0),
                angle: 0.0,
            }),
        );
        let moved = drawn(&groups, member);
        assert!(moved.matrix.is_identity(), "upright, it is only moved");
        assert_eq!(moved.rect.loc, (450.0, 200.0).into());
        groups.swing(
            "row",
            Some(Swing {
                middle,
                by: (0.0, 50.0),
                angle: std::f64::consts::FRAC_PI_2,
            }),
        );
        let turned = drawn(&groups, member);
        // Its middle was 200 right of the row's, which has gone to 300, 250:
        // it is 200 below that now. Where the matrix, about its own middle,
        // takes its middle is how far it goes from its rectangle's.
        let to = (
            turned.rect.loc.x + 50.0 + f64::from(turned.matrix.0[12]),
            turned.rect.loc.y + 50.0 + f64::from(turned.matrix.0[13]),
        );
        assert!(
            (to.0 - 300.0).abs() < 0.1 && (to.1 - 450.0).abs() < 0.1,
            "{to:?}"
        );
    }

    /// Taken away, a body leaves its group where it was going.
    #[test]
    fn a_group_lands_where_its_body_was_going() {
        use super::Swing;
        let mut groups = Groups::default();
        groups.declare("row", desk(&[1], &[]), None, Duration::ZERO);
        let swing = Swing {
            by: (30.0, 0.0),
            ..Swing::default()
        };
        groups.swing("row", Some(swing));
        let before = groups.on_window(1, None, at(0)).offset();
        groups.swing("row", None);
        groups.land(
            "row",
            swing.by,
            (600.0, 0.0),
            solium_bodies::Vector::new(40.0, 0.0),
            solium_animation::AnimationSpec {
                duration: at(200),
                easing: Curve::OutCubic,
            },
            at(0),
        );
        let x = |now| groups.on_window(1, None, now).offset().0;
        assert!((x(at(0)) - before.0).abs() < 1e-9, "no jump");
        let speed = (x(at(1)) - x(at(0))) * 1e3;
        assert!((speed - 600.0).abs() < 15.0, "at its speed: {speed}");
        assert!((x(at(200)) - 70.0).abs() < 1e-9);
    }
}

/// **The shipped workspace slide, driven end to end without a compositor.**
///
/// The mechanism above is arithmetic, and arithmetic can be right about a thing
/// nobody is using. What this module answers is the question the whole item was
/// ordered for: *does `workspaces.lua` still leave the wallpaper behind?*
///
/// So it runs the **real shipped scripts** — `wallpaper.lua` and
/// `workspaces.lua`, from `lua/`, resolved through the same `package.path` the
/// compositor sets — against a snapshot of two monitors' worth of windows,
/// drains the commands they produce, and applies them to a real
/// [`Groups`] and a real [`crate::scripted::Surfaces`] through
/// [`selection_of`], which is the same conversion `Solium::apply` makes.
///
/// What is *not* here is a renderer: a `Frame` is where a group's shift meets a
/// window, and `Shift::apply` has its own tests for that. What these prove is
/// the half no unit test could — that the scripts people actually run name the
/// wallpaper and the windows in one selection, and carry them with one call.
#[cfg(test)]
mod desk {
    use super::{Groups, Shift, selection_of};
    use crate::{
        script::{Command, MonitorInfo, Rect, Scripts, Snapshot, WindowInfo},
        scripted::Surfaces,
    };
    use std::time::Duration;

    /// A configuration and an entry point, written where a test can reach them.
    ///
    /// `package.path` is set in the script rather than left to `Scripts::load`,
    /// which prepends the *developer's* `~/.config/solium` — so on a machine
    /// with a user configuration this would silently test that instead.
    fn scripts(name: &str, config: &str) -> Scripts {
        // A directory per test. `cargo test` runs them in one process on
        // several threads, and two tests sharing one `config.lua` is one test
        // reading the other's configuration -- which fails in whichever order
        // the scheduler picks, so it looks like flakiness rather than sharing.
        let directory = std::env::temp_dir().join(format!("solium-desk-{name}"));
        let _ = std::fs::create_dir_all(&directory);
        std::fs::write(directory.join("config.lua"), config).expect("writing the config");
        let entry = directory.join("init.lua");
        std::fs::write(
            &entry,
            format!(
                "package.path = {here:?} .. \"/?.lua;\" .. {shipped:?} .. \"/?.lua\"\n\
                 require(\"wallpaper\")\n\
                 require(\"workspaces\")\n",
                here = directory.to_string_lossy(),
                shipped = concat!(env!("CARGO_MANIFEST_DIR"), "/../solium-lua/lua"),
            ),
        )
        .expect("writing the entry point");
        Scripts::load(&entry).expect("loading the shipped scripts")
    }

    /// Two workspaces in a row, each with its own picture, on one screen.
    ///
    /// `spread = 1.0` so the arithmetic below is a screen width exactly and a
    /// failure reads as a wrong place rather than a wrong number.
    const CONFIG: &str = r#"
        return {
            wallpaper = { "one.png", "two.png" },
            workspaces = {
                per_monitor = true,
                arrangement = "horizontal",
                columns = 2,
                rows = 1,
                spread = 1.0,
                motion = { duration = 300, easing = "linear" },
                follow_new_windows = true,
            },
        }
    "#;

    const WIDTH: f64 = 2560.0;

    fn monitor() -> MonitorInfo {
        MonitorInfo {
            name: "DP-1".to_owned(),
            area: Rect {
                x: 0.0,
                y: 0.0,
                w: WIDTH,
                h: 1440.0,
            },
            whole: Rect {
                x: 0.0,
                y: 0.0,
                w: WIDTH,
                h: 1440.0,
            },
            scale: 1.0,
            focused: true,
            primary: true,
            transform: "normal".to_owned(),
            off: false,
        }
    }

    fn window(id: u64, focused: bool) -> WindowInfo {
        WindowInfo {
            icon: None,
            client_side: false,
            blur_region: false,
            insets: crate::decoration::Insets::default(),
            id,
            rect: Rect {
                x: 100.0,
                y: 100.0,
                w: 800.0,
                h: 600.0,
            },
            drawn: crate::script::Drawn::default(),
            title: format!("window {id}"),
            focused,
            monitor: "DP-1".to_owned(),
            modal: false,
            parent: crate::script::Parentage::None,
            leaving: false,
            minimized: false,
            above: false,
            app_id: String::new(),
            min: None,
            max: None,
            cramped: false,
            shown: true,
            fullscreen: false,
            maximized: false,
            style: String::new(),
            x11_type: None,
            accepts_input: true,
            class: None,
            instance: None,
            content_type: "none",
            pid: None,
        }
    }

    /// The desktop as a handler sees it, with `focused` holding the keyboard.
    ///
    /// Which window is focused is not decoration here: `workspaces.send` sends
    /// *the focused window*, and that is the only way a test can put one window
    /// on one desk and another on another.
    fn snapshot(ids: &[u64], focused: u64) -> Snapshot {
        Snapshot {
            now: std::time::Duration::ZERO,
            windows: ids.iter().map(|id| window(*id, *id == focused)).collect(),
            monitors: vec![monitor()],
            work_area: monitor().area,
            ..Snapshot::default()
        }
    }

    /// The compositor's half of a dispatch, less everything that needs a screen.
    ///
    /// `Command::Group`, `PresentGroup` and `ClearGroup` are applied exactly as
    /// `Solium::apply` applies them, through the same `selection_of`. The
    /// displacement `declare` reports is collected rather than acted on: putting
    /// a window back where it was is `present::rebase`'s job and needs a pane,
    /// which is tested where panes exist.
    #[derive(Default)]
    struct Desktop {
        surfaces: Surfaces,
        groups: Groups,
        displaced: Vec<(u64, (f64, f64))>,
    }

    impl Desktop {
        fn apply(&mut self, commands: Vec<Command>, now: Duration) {
            for command in commands {
                match command {
                    Command::Surface(declared) => {
                        let _ = self.surfaces.declare(*declared);
                    }
                    Command::SurfaceGone(name) => {
                        self.surfaces.remove(&name);
                    }
                    Command::Group {
                        name, selection, ..
                    } => {
                        let moved = match selection {
                            Some(selection) => {
                                let selection = selection_of(&selection, &self.surfaces);
                                self.groups.declare(&name, selection, None, now)
                            }
                            None => self.groups.forget(&name, now),
                        };
                        self.displaced.extend(moved);
                    }
                    Command::PresentGroup {
                        name,
                        to,
                        animation,
                    } => {
                        self.groups
                            .present(&name, to, now, animation.duration, animation.easing);
                    }
                    Command::ClearGroup { name, animation } => {
                        self.groups
                            .clear(&name, now, animation.duration, animation.easing);
                    }
                    _ => {}
                }
            }
        }

        /// Where a desk's wallpaper is being carried, by the name the shipped
        /// `wallpaper.lua` gives it.
        fn background(&self, desk: usize, now: Duration) -> (f64, f64) {
            let name = format!("wallpaper-{desk}");
            let id = self
                .surfaces
                .named(&name)
                .unwrap_or_else(|| panic!("the shipped wallpaper.lua declared no {name}"));
            self.groups.on_surface(id, "DP-1", now).offset()
        }

        fn window(&self, id: u64, now: Duration) -> (f64, f64) {
            self.groups.on_window(id, Some("DP-1"), now).offset()
        }
    }

    /// **`workspaces.lua` stops leaving the wallpaper behind.**
    ///
    /// The acceptance test for this whole item, and the reason it was ordered
    /// where it was. Two windows, one on each desk, and a wallpaper per desk.
    /// Switching to workspace 2 must carry desk 1 off to the left — *including
    /// its background* — and bring desk 2's in from the right, together, at
    /// every instant and not merely at the end.
    ///
    /// Sampled across the animation rather than at its ends, because two things
    /// animated separately on two clocks agree perfectly at both ends and
    /// nowhere in between, and "in between" is the whole of what anybody sees.
    #[test]
    fn the_shipped_workspace_slide_carries_its_wallpaper() {
        let mut scripts = scripts("slide", CONFIG);
        let mut desktop = Desktop::default();
        // The configuration's own top level: `wallpaper.lua` declaring two
        // surfaces, one per desk.
        desktop.apply(scripts.startup().commands, Duration::ZERO);
        assert!(
            desktop.surfaces.named("wallpaper-1").is_some()
                && desktop.surfaces.named("wallpaper-2").is_some(),
            "a list of images should be one background per desk"
        );

        // The monitor arrives, which is when the desks can first be built.
        let commands = scripts.monitors_changed(snapshot(&[1, 2], 1)).commands;
        desktop.apply(commands, Duration::ZERO);
        assert!(
            !desktop.groups.is_empty(),
            "the shipped workspaces.lua declared no selections at all"
        );

        // One window pinned to each desk. A window nobody has assigned is on
        // whatever its monitor is showing, so both would follow the view and
        // there would be nothing to be left behind.
        let commands = scripts.key("super+shift+1", snapshot(&[1, 2], 1)).commands;
        desktop.apply(commands, Duration::ZERO);
        let commands = scripts.key("super+shift+2", snapshot(&[1, 2], 2)).commands;
        desktop.apply(commands, Duration::ZERO);

        // And now switch to workspace 2.
        let at = Duration::from_millis(1000);
        let outcome = scripts.key("super+2", snapshot(&[1, 2], 1));
        assert!(
            outcome.handled,
            "super+2 is not bound by the shipped scripts"
        );
        desktop.apply(outcome.commands, at);

        let mut travelled = false;
        for step in 0..=10 {
            let now = at + Duration::from_millis(step * 30);
            let leaving = desktop.window(1, now);
            let arriving = desktop.window(2, now);
            assert_eq!(
                leaving,
                desktop.background(1, now),
                "at {step}/10 the window on desk 1 was at {leaving:?} and its \
                 wallpaper somewhere else: the slide has left it behind again"
            );
            assert_eq!(
                arriving,
                desktop.background(2, now),
                "at {step}/10 desk 2's window and its wallpaper were apart"
            );
            travelled |= leaving.0 != 0.0;
        }
        assert!(travelled, "nothing moved; this test proves nothing");

        let landed = at + Duration::from_millis(300);
        assert_eq!(
            desktop.window(1, landed),
            (-WIDTH, 0.0),
            "desk 1 should be exactly one screen to the left"
        );
        assert_eq!(
            desktop.background(1, landed),
            (-WIDTH, 0.0),
            "and its wallpaper with it"
        );
        assert_eq!(
            desktop.window(2, landed),
            (0.0, 0.0),
            "desk 2 is the one in view"
        );
        assert_eq!(desktop.background(2, landed), (0.0, 0.0));
    }

    /// **Sending a window to another workspace is a membership change, and the
    /// compositor is told how far it has to be put back.**
    ///
    /// `super+shift+2` used to slide, because `workspaces.apply` presented every
    /// window to an absolute rectangle. As a selection it is a window leaving one
    /// group for another, and the difference between the two offsets would land
    /// on it in one frame. The displacement reported here is what
    /// `present::rebase` spends to keep it looking where it is.
    #[test]
    fn sending_a_window_to_another_desk_reports_the_distance_it_has_to_slide() {
        let mut scripts = scripts("send", CONFIG);
        let mut desktop = Desktop::default();
        desktop.apply(scripts.startup().commands, Duration::ZERO);
        let commands = scripts.monitors_changed(snapshot(&[1], 1)).commands;
        desktop.apply(commands, Duration::ZERO);
        desktop.displaced.clear();

        let commands = scripts.key("super+shift+2", snapshot(&[1], 1)).commands;
        desktop.apply(commands, Duration::from_millis(500));
        assert_eq!(
            desktop.displaced,
            vec![(1, (-WIDTH, 0.0))],
            "the window has to be held a screen to the left of where its new \
             desk puts it, and animate from there"
        );
    }

    /// **The slide, drawn.** Set `SOLIUM_DESK_SVG` to a directory and this
    /// writes `desk-slide.svg` into it: five frames of the switch above, side
    /// by side, with every rectangle placed by the numbers the test asserts on.
    ///
    /// The compositor cannot be started here, so this is the equivalent of
    /// `crates/effects`' preview page for a mechanism that has no crate of its
    /// own to preview: the shipped scripts drive the real `Groups`, and what
    /// comes out is drawn rather than described. An assertion can say two
    /// numbers are equal; it cannot say the picture is a desk sliding.
    ///
    /// ```sh
    /// SOLIUM_DESK_SVG=$HOME cargo test the_slide_can_be_looked_at
    /// ```
    ///
    /// Silent and passing when the variable is unset, which is every gate run:
    /// a test that writes files by default is a test that fails in somebody
    /// else's sandbox.
    #[test]
    fn the_slide_can_be_looked_at() {
        let Some(into) = std::env::var_os("SOLIUM_DESK_SVG") else {
            return;
        };
        let mut scripts = scripts("svg", CONFIG);
        let mut desktop = Desktop::default();
        desktop.apply(scripts.startup().commands, Duration::ZERO);
        let commands = scripts.monitors_changed(snapshot(&[1, 2], 1)).commands;
        desktop.apply(commands, Duration::ZERO);
        let commands = scripts.key("super+shift+1", snapshot(&[1, 2], 1)).commands;
        desktop.apply(commands, Duration::ZERO);
        let commands = scripts.key("super+shift+2", snapshot(&[1, 2], 2)).commands;
        desktop.apply(commands, Duration::ZERO);
        let start = Duration::from_millis(1000);
        let commands = scripts.key("super+2", snapshot(&[1, 2], 1)).commands;
        desktop.apply(commands, start);

        const FRAMES: u64 = 5;
        const GAP: f64 = 120.0;
        let (screen_w, screen_h) = (WIDTH, 1440.0);
        let width = (screen_w + GAP) * FRAMES as f64 - GAP;
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {height}\"              width=\"{width}\" height=\"{height}\">\n             <rect width=\"100%\" height=\"100%\" fill=\"#14161c\"/>\n",
            height = screen_h + 160.0,
        );
        for frame in 0..FRAMES {
            let now = start + Duration::from_millis(frame * 75);
            let origin = (screen_w + GAP) * frame as f64;
            // The monitor: everything outside it is off screen, which is the
            // whole point of the picture.
            svg.push_str(&format!(
                "<g transform=\"translate({origin},120)\">\
                 <clipPath id=\"screen{frame}\">                 <rect width=\"{screen_w}\" height=\"{screen_h}\"/></clipPath>\n                 <text x=\"0\" y=\"-40\" fill=\"#9aa4b2\" font-family=\"monospace\"                  font-size=\"64\">{millis} ms</text>\n                 <g clip-path=\"url(#screen{frame})\">\n",
                millis = frame * 75,
            ));
            for (desk, wall, window) in [(1_usize, "#3b4a6b", "#8fb4ff"), (2, "#6b3b4a", "#ff9fb4")]
            {
                let (bx, by) = desktop.background(desk, now);
                svg.push_str(&format!(
                    "<rect x=\"{bx}\" y=\"{by}\" width=\"{screen_w}\"                      height=\"{screen_h}\" fill=\"{wall}\"/>\n"
                ));
                let (wx, wy) = desktop.window(desk as u64, now);
                svg.push_str(&format!(
                    "<rect x=\"{}\" y=\"{}\" width=\"800\" height=\"600\" rx=\"18\"                      fill=\"{window}\" stroke=\"#101218\" stroke-width=\"6\"/>\n",
                    100.0 + wx,
                    100.0 + wy,
                ));
            }
            svg.push_str("</g>\n<rect width=\"");
            svg.push_str(&format!(
                "{screen_w}\" height=\"{screen_h}\" fill=\"none\" stroke=\"#5a6478\"                  stroke-width=\"8\"/>\n</g>\n"
            ));
        }
        svg.push_str("</svg>\n");

        let path = std::path::Path::new(&into).join("desk-slide.svg");
        std::fs::write(&path, svg).expect("writing the filmstrip");
        eprintln!("wrote {}", path.display());
    }

    /// **A single wallpaper is still a single wallpaper, in no selection.**
    ///
    /// The shipped default, and the case that must not start paying for this.
    /// One picture behind every desk belongs to the *monitor*, so it does not
    /// travel — and a slide that carried it would be pixel-identical to one that
    /// did not, for the price of one screen-sized rasterisation per workspace.
    #[test]
    fn one_picture_belongs_to_the_monitor_and_does_not_travel() {
        let mut scripts = scripts(
            "one-picture",
            r#"
            return {
                wallpaper = "solium",
                workspaces = {
                    per_monitor = true, arrangement = "horizontal",
                    columns = 2, rows = 1, spread = 1.0,
                    motion = { duration = 300, easing = "linear" },
                    follow_new_windows = true,
                },
            }
            "#,
        );
        let mut desktop = Desktop::default();
        desktop.apply(scripts.startup().commands, Duration::ZERO);
        assert!(
            desktop.surfaces.named("wallpaper").is_some(),
            "one image is one surface, under the name it has always had"
        );
        assert!(
            desktop.surfaces.named("wallpaper-1").is_none(),
            "and no per-desk ones to pay for"
        );

        let commands = scripts.monitors_changed(snapshot(&[1], 1)).commands;
        desktop.apply(commands, Duration::ZERO);
        // Pinned to desk 1, or it would simply follow the view.
        let commands = scripts.key("super+shift+1", snapshot(&[1], 1)).commands;
        desktop.apply(commands, Duration::ZERO);
        let commands = scripts.key("super+2", snapshot(&[1], 1)).commands;
        desktop.apply(commands, Duration::ZERO);

        let wallpaper = desktop
            .surfaces
            .named("wallpaper")
            .expect("the wallpaper is declared");
        let landed = Duration::from_millis(300);
        assert_eq!(
            desktop
                .groups
                .on_surface(wallpaper, "DP-1", landed)
                .offset(),
            (0.0, 0.0),
            "the monitor's own background stayed where it was"
        );
        assert_eq!(
            desktop.window(1, landed),
            (-WIDTH, 0.0),
            "and the desk still slid"
        );
    }

    /// **The desk in view is carried by nothing at all.**
    ///
    /// The cheap path, asserted through the shipped scripts rather than argued:
    /// `workspaces.lua` clears the selection in front of you rather than
    /// presenting it at zero, so it is released when it lands and a window on it
    /// is a window in a group with no transform — which `Shift::apply` returns
    /// untouched.
    #[test]
    fn the_desk_in_view_is_carried_by_nothing() {
        let mut scripts = scripts("in-view", CONFIG);
        let mut desktop = Desktop::default();
        desktop.apply(scripts.startup().commands, Duration::ZERO);
        let commands = scripts.monitors_changed(snapshot(&[1], 1)).commands;
        desktop.apply(commands, Duration::ZERO);

        assert_eq!(desktop.window(1, Duration::ZERO), (0.0, 0.0));
        assert_eq!(
            desktop.groups.on_window(1, Some("DP-1"), Duration::ZERO),
            Shift::NONE,
            "a window on the desk you are looking at must be identical to a \
             window on a desktop that has never heard of workspaces"
        );
    }
}
