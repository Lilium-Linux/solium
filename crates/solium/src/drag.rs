//! A client's drag and drop, as the compositor sees and draws it: the icon
//! the application gave it, where that is held and how it moves
//! ([`motion`]), what is under it and whether that would take it
//! ([`offer`]), and the scenes and effects drawn with it ([`scene`],
//! [`draw`]).
//!
//! **What is dragged is never here.** A drag's facts, for a scene
//! (`Solium.drag`) and for the window manager (the `drag-and-drop` event),
//! are what state it is in, the action, the *names* of the types it is
//! offered as, its icon's size, where it is and how fast it goes. The data
//! goes from one application to the other through a pipe the compositor only
//! passes on, and nothing here opens it
//! (`state::tests::real_client::dnd::a_drags_facts_never_hold_what_is_dragged`).
//!
//! **A session that configures nothing draws what it always did**: the icon
//! at the hand, flat, with no scene, no capture and no frame asked for
//! (`motion::tests::with_nothing_configured_the_icon_is_exactly_at_the_hand`);
//! only the offset is new, which is the application's own (#110).
//!
//! X11 applications' drags do not come this way: smithay 0.7 has no bridge
//! from Xdnd to `wl_data_device`, and an X client draws its icon as a window
//! of its own, which Solium draws as it draws any override-redirect window.

use std::time::Duration;

use smithay::{
    backend::input::TouchSlot,
    desktop::utils::bbox_from_surface_tree,
    output::Output,
    reexports::wayland_server::{
        Resource as _,
        backend::ObjectId,
        protocol::{
            wl_data_device_manager::DndAction, wl_data_source::WlDataSource, wl_surface::WlSurface,
        },
    },
    utils::{IsAlive as _, Logical, Point, Rectangle, Size},
    wayland::{
        compositor::{SurfaceAttributes, with_states},
        selection::data_device::with_source_metadata,
    },
};

use crate::state::Solium;

pub(crate) mod draw;
pub(crate) mod motion;
pub(crate) mod offer;
pub(crate) mod scene;

/// The configuration's `drag` table, its motions, and the scenes it names.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    pub(crate) motions: motion::Motions,
    /// The box of a drag with no icon, which its scenes and effects are drawn
    /// round. With none said, one with a scene is [`BARE`].
    pub(crate) size: Option<(i32, i32)>,
    pub(crate) scenes: Scenes,
    /// How long an icon's application is given to put it where it belongs
    /// before it is drawn wherever it is ([`Drag::placing`]).
    pub(crate) wait: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            motions: motion::Motions::default(),
            size: None,
            scenes: Scenes::default(),
            wait: Duration::from_millis(50),
        }
    }
}

/// The box of a drag that has no icon but has a scene, in logical pixels.
const BARE: (i32, i32) = (64, 64);

/// The QML files named, as they were written.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Scenes {
    pub(crate) behind: Option<String>,
    pub(crate) front: Option<String>,
    pub(crate) replace: Option<String>,
    /// How far each reaches past the icon's box on every side.
    pub(crate) margin: f64,
}

impl Scenes {
    fn any(&self) -> bool {
        self.behind.is_some() || self.front.is_some() || self.replace.is_some()
    }
}

/// What a drag is doing.
/// `state::tests::real_client::dnd::a_drag_says_what_is_under_it_and_what_that_answered`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// Over nothing that could take it, or over something that has not said.
    Carrying,
    /// Let go here, it is taken.
    Accepts,
    /// Let go here, it is not.
    Refuses,
    /// Let go and taken, its going still on screen.
    Dropping,
    /// Let go and not taken, or called off, its going still on screen.
    Returning,
}

impl State {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Carrying => "carrying",
            Self::Accepts => "accepts",
            Self::Refuses => "refuses",
            Self::Dropping => "dropping",
            Self::Returning => "returning",
        }
    }
}

/// What would be done with it, as the two applications settled it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Action {
    #[default]
    None,
    Copy,
    Move,
    Ask,
}

impl Action {
    pub(crate) fn of(chosen: DndAction) -> Self {
        if chosen.contains(DndAction::Copy) {
            Self::Copy
        } else if chosen.contains(DndAction::Move) {
            Self::Move
        } else if chosen.contains(DndAction::Ask) {
            Self::Ask
        } else {
            Self::None
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Copy => "copy",
            Self::Move => "move",
            Self::Ask => "ask",
        }
    }
}

/// Whose hand it is in. A drag begun with a finger is the finger's for its
/// whole length, wherever the mouse is.
/// `state::tests::real_client::dnd::a_drag_begun_with_a_finger_is_at_the_finger`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Carrier {
    Pointer,
    Finger(TouchSlot),
}

/// What the surface under it has answered since it was entered.
#[derive(Clone, Debug, Default)]
struct Target {
    surface: Option<WlSurface>,
    /// The offers made to it, which alone speak for it.
    offers: Vec<ObjectId>,
    /// Whether it named a type it takes. `None` until it says either way:
    /// smithay takes silence for a yes, and so the end does, but a scene is
    /// told only what was said.
    accepted: Option<bool>,
    action: Action,
    /// Whether it has answered at all.
    answered: bool,
}

/// One drag, from its start to the end of its going.
#[derive(Debug)]
pub(crate) struct Drag {
    icon: Option<WlSurface>,
    /// How far the application has moved the icon since the drag began,
    /// `wl_surface.offset` commit by commit (#110).
    offset: Point<i32, Logical>,
    carrier: Carrier,
    /// Where the hand was when last heard of: what the end is played from,
    /// since it is told from under the pointer's own lock.
    hand: Point<f64, Logical>,
    /// Whether another application can take it at all: without a source the
    /// drag is its own application's business, and nothing says what it does
    /// with it.
    offered: bool,
    mime_types: Vec<String>,
    /// The window it was picked up from.
    from: Option<WlSurface>,
    target: Target,
    motion: motion::Motion,
    ended: Option<motion::End>,
    /// Until when its application may still be putting the icon in place.
    ///
    /// An application can move an icon only once it is one, and some have
    /// drawn it by then: Qt does, and its first frame was the icon with its
    /// corner at the hand, which jumped by the whole hotspot in the next. So
    /// an icon is drawn from its application's first commit to it since the
    /// drag began, which is the offset for one and the first buffer for
    /// another; some never commit one, and those are drawn once the wait the
    /// configuration gives is over. `None` once it is drawn.
    /// `state::tests::real_client::dnd::an_icon_is_first_drawn_where_its_client_puts_it`.
    placing: Option<Duration>,
    /// The icon as it was last drawn, kept while an ending is configured to
    /// play, since it outlives the icon's surface: applications destroy that
    /// there and then ([`Solium::drag_drawn`]).
    picture: Option<crate::remains::Picture>,
    /// The icon's box round its surface's corner, as last measured.
    bounds: Rectangle<i32, Logical>,
}

impl Drag {
    pub(crate) fn state(&self) -> State {
        match self.ended {
            Some(motion::End::Dropped) => State::Dropping,
            Some(motion::End::Refused) => State::Returning,
            None if !self.offered || self.target.surface.is_none() => State::Carrying,
            // A surface whose application was given no offer takes nothing.
            None if self.target.offers.is_empty() => State::Refuses,
            None if !self.target.answered => State::Carrying,
            None if self.target.accepted != Some(false) && self.target.action != Action::None => {
                State::Accepts
            }
            None => State::Refuses,
        }
    }

    pub(crate) fn action(&self) -> Action {
        self.target.action
    }

    pub(crate) fn mime_types(&self) -> &[String] {
        &self.mime_types
    }

    /// The icon's surface, while the application keeps it.
    fn surface(&self) -> Option<&WlSurface> {
        self.icon.as_ref().filter(|icon| icon.alive())
    }

    /// The icon's own size, before any scale: nothing for a drag without one.
    pub(crate) fn icon_size(&self) -> Option<Size<i32, Logical>> {
        (self.bounds.size.w > 0 && self.bounds.size.h > 0).then_some(self.bounds.size)
    }

    /// How big what it goes as is, its surfaces' textures, topmost first.
    #[cfg(test)]
    pub(crate) fn picture_sizes(&self) -> Option<Vec<(u32, u32)>> {
        self.picture
            .as_ref()
            .map(crate::remains::Picture::dummy_sizes)
    }

    /// Whether its application may still be putting the icon in place, and
    /// nothing of the drag is drawn or told to a scene yet.
    pub(crate) fn placing(&self) -> bool {
        self.placing.is_some()
    }

    /// The icon is in its place: it is picked up now, and not as long ago as
    /// that took.
    fn place(&mut self, now: Duration) {
        if self.placing.take().is_some() {
            self.motion.show(self.hand, now);
        }
    }

    /// Measure the icon again, its application having committed to it. One
    /// that has gone, or was taken down as the drag ended, keeps its last
    /// size, which is its picture's.
    fn measure(&mut self) {
        let Some(icon) = self.surface() else {
            return;
        };
        let bounds = bbox_from_surface_tree(icon, (0, 0));
        if self.ended.is_none() || (bounds.size.w > 0 && bounds.size.h > 0) {
            self.bounds = bounds;
        }
    }
}

/// What happened to a drag, kept until it can be told: most of it is heard
/// from under the pointer's own lock, where the desktop cannot be looked at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Told {
    pub(crate) phase: Phase,
    pub(crate) state: State,
    pub(crate) action: Action,
    pub(crate) mime_types: Vec<String>,
    pub(crate) at: Point<f64, Logical>,
    pub(crate) icon: Option<Size<i32, Logical>>,
    pub(crate) from: Option<WlSurface>,
    pub(crate) over: Option<WlSurface>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Start,
    Over,
    Drop,
    Cancel,
}

/// Everything the compositor keeps of drags.
#[derive(Debug, Default)]
pub(crate) struct Drags {
    settings: Settings,
    pub(crate) hosted: scene::Hosted,
    drag: Option<Drag>,
    told: Vec<Told>,
    /// Captures of a leaning drag, one per monitor ([`draw`]).
    pub(crate) captures: draw::Captures,
    /// What `Solium.drag` was last told.
    pub(crate) published: crate::models::drag::Published,
    /// The action smithay settled on, between the offer's request and the
    /// answer to it ([`offer`]).
    chosen: Option<Action>,
}

/// How a drag is drawn at one instant, in the global space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    /// The icon's box as drawn.
    pub(crate) rect: Rectangle<f64, Logical>,
    /// Its own size, before any scale.
    pub(crate) size: Size<i32, Logical>,
    pub(crate) scale: f64,
    /// The scale it is at when nothing moves it, which its effects and its
    /// capture are made at.
    pub(crate) settled: f64,
    pub(crate) opacity: f32,
    pub(crate) matrix: crate::mat4::Mat4,
    /// The point it turns about, as a share of `rect`.
    pub(crate) pivot: (f32, f32),
}

impl Drags {
    /// The configuration was loaded. True when something to draw changed. A
    /// drag under way keeps the motions it began with, and the next has the
    /// new ones.
    pub(crate) fn configure(&mut self, settings: Settings) -> bool {
        let scenes = self.hosted.configure(&settings.scenes);
        let changed = scenes || self.settings != settings;
        self.settings = settings;
        changed
    }

    pub(crate) fn drag(&self) -> Option<&Drag> {
        self.drag.as_ref()
    }

    fn tell(&mut self, phase: Phase) {
        let Some(drag) = &self.drag else {
            return;
        };
        let told = Told {
            phase,
            state: drag.state(),
            action: drag.action(),
            mime_types: drag.mime_types.clone(),
            at: drag.hand,
            icon: drag.icon_size(),
            from: drag.from.clone(),
            over: drag.target.surface.clone(),
        };
        // The same over again says nothing.
        if phase == Phase::Over
            && self.told.last().is_some_and(|last| {
                Told {
                    at: told.at,
                    icon: told.icon,
                    ..last.clone()
                } == told
            })
        {
            return;
        }
        self.told.push(told);
    }

    pub(crate) fn take_told(&mut self) -> Vec<Told> {
        std::mem::take(&mut self.told)
    }

    /// What is to be told at the end of a pass: each moment once, and of the
    /// answers one surface gave within it only the last. A toolkit answers
    /// with two requests, an action and a type, and one that had refused was
    /// heard to refuse once more, with the new action, in the same instant it
    /// accepted.
    /// `state::tests::real_client::dnd::an_answer_half_given_is_not_told`.
    pub(crate) fn take_settled(&mut self) -> Vec<Told> {
        let mut settled: Vec<Told> = Vec::new();
        for told in self.take_told() {
            if told.phase == Phase::Over
                && let Some(last) = settled.last_mut()
                && last.phase == Phase::Over
                && last.over == told.over
                && last.state != State::Carrying
            {
                *last = told;
            } else {
                settled.push(told);
            }
        }
        settled
    }

    /// The client storage the icon's last picture is drawn from, for a frame
    /// that reads it ([`crate::explicit_sync::snapshot`]).
    pub(crate) fn picture_buffers(
        &self,
    ) -> impl Iterator<Item = smithay::backend::renderer::utils::Buffer> + '_ {
        self.drag
            .as_ref()
            .and_then(|drag| drag.picture.as_ref())
            .into_iter()
            .flat_map(crate::remains::Picture::buffers)
    }

    /// What smithay chose for the offer whose request is being answered.
    pub(crate) fn chose(&mut self, chosen: DndAction) {
        self.chosen = Some(Action::of(chosen));
    }

    /// An offer's application answered: it takes one of the types or none,
    /// and what it would do. Only the surface under the drag speaks, an
    /// offer it left behind does not.
    /// `state::tests::real_client::dnd::a_drag_says_what_is_under_it_and_what_that_answered`.
    fn answered(&mut self, offer: &ObjectId, accepted: Option<bool>) -> bool {
        let chosen = self.chosen.take();
        let Some(drag) = self
            .drag
            .as_mut()
            .filter(|drag| drag.ended.is_none() && drag.target.offers.contains(offer))
        else {
            return false;
        };
        let before = (drag.state(), drag.action());
        if accepted.is_some() {
            drag.target.accepted = accepted;
        }
        if let Some(chosen) = chosen {
            drag.target.action = chosen;
        }
        // The first of the two requests alone may only look like a refusal:
        // a type taken says nothing until there is an action too.
        drag.target.answered |= chosen.is_some() || accepted == Some(false);
        let changed = before != (drag.state(), drag.action());
        if changed {
            self.tell(Phase::Over);
        }
        changed
    }

    /// The box everything of a drag is drawn round: the icon's, or for one
    /// without, the size configured.
    fn bounds(&self, drag: &Drag) -> Option<Rectangle<i32, Logical>> {
        if drag.icon_size().is_some() {
            return Some(drag.bounds);
        }
        let bare = self
            .settings
            .size
            .or_else(|| self.settings.scenes.any().then_some(BARE))?;
        Some(Rectangle::from_size(bare.into()))
    }

    /// Where and how the drag is drawn, the hand at `hand`; `None` with no
    /// drag, or one with nothing to draw.
    fn placed(&self, hand: Point<f64, Logical>) -> Option<Placed> {
        let drag = self.drag.as_ref().filter(|drag| !drag.placing())?;
        let bounds = self.bounds(drag)?;
        let motions = drag.motion.motions();
        // A drag nothing moves is at the whole logical pixel the pointer is
        // on, where it always was; one that glides is where it has got to.
        // `state::tests::real_client::dnd::an_icon_is_where_its_client_moved_it`.
        let hand = if drag.motion.still() {
            hand.to_i32_round::<i32>().to_f64()
        } else {
            hand
        };
        let pose = drag.motion.pose(hand);
        let corner = motions.anchor.to_corner(bounds, drag.offset);
        let rect = Rectangle::<f64, Logical>::new(
            (
                pose.at.x + corner.x * pose.scale,
                pose.at.y + corner.y * pose.scale,
            )
                .into(),
            (
                f64::from(bounds.size.w) * pose.scale,
                f64::from(bounds.size.h) * pose.scale,
            )
                .into(),
        );
        #[expect(clippy::cast_possible_truncation, reason = "an opacity and a share")]
        let (opacity, pivot) = (
            pose.opacity as f32,
            (
                (-corner.x / f64::from(bounds.size.w)) as f32,
                (-corner.y / f64::from(bounds.size.h)) as f32,
            ),
        );
        Some(Placed {
            rect,
            size: bounds.size,
            scale: pose.scale,
            settled: motions.scale,
            opacity,
            matrix: pose.matrix,
            pivot,
        })
    }
}

/// The corner `surface`'s application moved it by with the commit just
/// applied, taken so it is counted once.
fn taken_offset(surface: &WlSurface) -> Point<i32, Logical> {
    with_states(surface, |states| {
        states
            .cached_state
            .get::<SurfaceAttributes>()
            .current()
            .buffer_delta
            .take()
            .unwrap_or_default()
    })
}

impl Solium {
    /// The configuration's `drag` table.
    pub(crate) fn apply_drag_settings(&mut self, settings: Settings) {
        if self.drag.configure(settings) {
            self.redraw = true;
        }
    }

    /// A drag began, with the icon its application gave it.
    pub(crate) fn drag_started(&mut self, source: Option<&WlDataSource>, icon: Option<WlSurface>) {
        let pointer = self
            .seat
            .get_pointer()
            .filter(smithay::input::pointer::PointerHandle::is_grabbed);
        let finger = self
            .seat
            .get_touch()
            .and_then(|touch| touch.grab_start_data());
        let (carrier, hand, from) = match (&pointer, finger) {
            (None, Some(finger)) => {
                let slot = i32::from(finger.slot);
                let at = self
                    .touches
                    .get(&slot)
                    .map_or(finger.location, |contact| contact.location);
                let from = finger.focus.map(|(surface, _)| surface);
                (Carrier::Finger(finger.slot), at, from)
            }
            _ => {
                let pointer = pointer.or_else(|| self.seat.get_pointer());
                (
                    Carrier::Pointer,
                    pointer
                        .as_ref()
                        .map(|pointer| pointer.current_location())
                        .unwrap_or_default(),
                    pointer.and_then(|pointer| pointer.current_focus()),
                )
            }
        };
        // What was moved before the drag was the icon's is not the drag's:
        // it begins with the icon's corner on the hand.
        if let Some(icon) = &icon {
            let _ = taken_offset(icon);
        }
        let mime_types = source
            .and_then(|source| {
                with_source_metadata(source, |metadata| metadata.mime_types.clone()).ok()
            })
            .unwrap_or_default();
        let now = self.clock.now();
        let motion = motion::Motion::new(self.drag.settings.motions, hand, now);
        let mut drag = Drag {
            icon,
            offset: Point::default(),
            carrier,
            hand,
            offered: source.is_some(),
            mime_types,
            from,
            target: Target::default(),
            motion,
            ended: None,
            placing: None,
            picture: None,
            bounds: Rectangle::default(),
        };
        drag.measure();
        // Nothing to wait for with no icon, or with one that is drawn already
        // and held where the configuration says, whatever its application does.
        let placed_by_client = self.drag.settings.motions.anchor == motion::Anchor::Client;
        if drag.icon.is_some()
            && !self.drag.settings.wait.is_zero()
            && (placed_by_client || drag.icon_size().is_none())
        {
            drag.placing = Some(now + self.drag.settings.wait);
        }
        self.drag.drag = Some(drag);
        self.drag.tell(Phase::Start);
        // The icon appears at the pointer on the next frame and nothing else
        // on screen has changed, so without this a drag started without moving
        // the mouse would draw nothing until something unrelated redrew.
        self.redraw = true;
    }

    /// The drag ended, over `target`, which took it or did not.
    ///
    /// Called from under the pointer's own lock (or the finger's), so nothing
    /// here asks the seat anything: where the hand was is what was last heard.
    pub(crate) fn drag_ended(&mut self, target: Option<&WlSurface>, validated: bool) {
        // The icon was drawn last frame and may not be this one. Nothing else
        // damages that region, so a drop onto a still window would otherwise
        // leave the icon on screen until the next unrelated frame.
        self.redraw = true;
        let now = self.clock.now();
        let locked = self.lock.is_some();
        let Some(drag) = self.drag.drag.as_mut().filter(|drag| drag.ended.is_none()) else {
            return;
        };
        // A drag with no source is its application's own: it says nothing of
        // what became of it, and one let go over that application is a drop.
        // No other application is told of it, so over one it is let go over
        // nothing.
        // `state::tests::real_client::dnd::a_drag_of_its_own_application_is_dropped_only_on_it`.
        let own = |target: &WlSurface| {
            drag.from
                .as_ref()
                .is_some_and(|from| from.id().same_client_as(&target.id()))
        };
        let end = if validated || (!drag.offered && target.is_some_and(own)) {
            motion::End::Dropped
        } else {
            motion::End::Refused
        };
        drag.ended = Some(end);
        // One let go before it was ever drawn has nothing to go.
        let plays = !locked && !drag.placing() && drag.motion.end(end, drag.hand, now);
        if plays {
            drag.measure();
            let textures = self.textures.as_ref();
            // The newest buffer, where it has been drawn: an icon that animates
            // may have committed since, and that one has no texture yet. Then
            // it is the picture the last frame showed
            // (`state::tests::real_client::dnd::an_icon_let_go_between_its_frames_is_still_seen_to_go`).
            if let Some(last) = drag
                .surface()
                .map(|icon| crate::remains::Picture::of_surface(icon, drag.bounds, textures))
                .filter(crate::remains::Picture::drawable)
            {
                drag.picture = Some(last);
            }
        }
        // Told as it was let go: what was under it, and the action.
        self.drag.tell(match end {
            motion::End::Dropped => Phase::Drop,
            motion::End::Refused => Phase::Cancel,
        });
        if !plays {
            self.drag.drag = None;
        }
    }

    /// The icon was drawn, its buffers' textures made: keep the picture of it
    /// if its going is to be seen. With no ending configured, nothing is kept.
    /// `state::tests::real_client::dnd::an_icon_let_go_between_its_frames_is_still_seen_to_go`.
    pub(crate) fn drag_drawn(&mut self) {
        let textures = self.textures.as_ref();
        let Some(drag) = self.drag.drag.as_mut().filter(|drag| {
            let motions = drag.motion.motions();
            drag.ended.is_none() && (motions.drop.is_some() || motions.refused.is_some())
        }) else {
            return;
        };
        let drawn = drag
            .surface()
            .map(|icon| crate::remains::Picture::of_surface(icon, drag.bounds, textures))
            .filter(crate::remains::Picture::drawable);
        if drawn.is_some() {
            drag.picture = drawn;
        }
    }

    /// The icon's surface, while there is a drag and its application keeps
    /// it: what is told to draw again ([`crate::power`]).
    ///
    /// **A dead surface is no surface.** A client that dies mid-drag never
    /// reaches the drag's end: the grab is unset when the buttons come up,
    /// and the pointer stays grabbed until they do. So the icon can outlive
    /// its client, and a destroyed surface handed to the renderer is a tree
    /// with no buffer in it: nothing drawn, for ever.
    pub(crate) fn dnd_icon(&self) -> Option<WlSurface> {
        self.drag.drag.as_ref()?.surface().cloned()
    }

    /// A surface committed: if it is the icon, or under it, where its
    /// application moved it and how big it is now.
    /// `state::tests::real_client::dnd::an_icon_is_where_its_client_moved_it`.
    pub(crate) fn drag_committed(&mut self, surface: &WlSurface) {
        let now = self.clock.now();
        let Some(drag) = self.drag.drag.as_mut() else {
            return;
        };
        let Some(icon) = drag.surface().cloned() else {
            return;
        };
        if *surface == icon {
            let moved = taken_offset(surface);
            // Let go, it is where it was let go.
            if drag.ended.is_none() {
                drag.offset += moved;
            }
        } else {
            let mut root = surface.clone();
            while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
                root = parent;
            }
            if root != icon {
                return;
            }
        }
        drag.measure();
        if *surface == icon && drag.icon_size().is_some() {
            drag.place(now);
        }
    }

    /// Where the hand that carries the drag is.
    fn drag_hand(&self, drag: &Drag) -> Point<f64, Logical> {
        if drag.ended.is_some() {
            return drag.hand;
        }
        match drag.carrier {
            Carrier::Pointer => self
                .seat
                .get_pointer()
                .map_or(drag.hand, |pointer| pointer.current_location()),
            Carrier::Finger(slot) => self
                .touches
                .get(&i32::from(slot))
                .map_or(drag.hand, |contact| contact.location),
        }
    }

    /// Where and how the drag is drawn now, if there is one with anything to
    /// draw.
    pub(crate) fn drag_placed(&self) -> Option<Placed> {
        let drag = self.drag.drag.as_ref()?;
        self.drag.placed(self.drag_hand(drag))
    }

    /// The monitor the hand is on, which paces the icon's application.
    pub(crate) fn drag_output(&self) -> Option<Output> {
        let drag = self.drag.drag.as_ref()?;
        self.output_at(self.drag_hand(drag).to_i32_round())
    }

    /// Deliver a motion with `deliver`, over `focus`, noting what a drag
    /// under way has come over. With no drag, only the motion.
    ///
    /// smithay makes the offer to the surface the drag enters inside that
    /// motion and tells nobody, so what it made is what was not there
    /// before ([`offer::offers_of`]), and only asked for as the drag crosses
    /// from one surface to another.
    pub(crate) fn carry_over(
        &mut self,
        focus: Option<&WlSurface>,
        by: Option<TouchSlot>,
        deliver: impl FnOnce(&mut Self),
    ) {
        let crossed = match &self.drag.drag {
            Some(drag)
                if drag.ended.is_none()
                    && match drag.carrier {
                        Carrier::Pointer => by.is_none(),
                        Carrier::Finger(slot) => by == Some(slot),
                    } =>
            {
                (drag.target.surface.as_ref() != focus).then(|| focus.cloned())
            }
            _ => {
                deliver(self);
                return;
            }
        };
        let before = crossed
            .as_ref()
            .and_then(Option::as_ref)
            .map(|surface| offer::offers_of(&self.display_handle, surface));
        deliver(self);
        let hand = {
            let Some(drag) = &self.drag.drag else {
                return;
            };
            self.drag_hand(drag)
        };
        let offers = match (&crossed, before) {
            (Some(Some(surface)), Some(before)) => {
                let mut offers = offer::offers_of(&self.display_handle, surface);
                offers.retain(|offer| !before.contains(offer));
                for made in &offers {
                    offer::watch(&self.display_handle, made);
                }
                offers
            }
            _ => Vec::new(),
        };
        let Some(drag) = self.drag.drag.as_mut().filter(|drag| drag.ended.is_none()) else {
            return;
        };
        drag.hand = hand;
        if let Some(surface) = crossed {
            drag.target = Target {
                surface,
                offers,
                ..Target::default()
            };
            self.drag.tell(Phase::Over);
        }
    }

    /// The window `surface` is part of, as the window manager names it.
    pub(crate) fn drag_window(&self, surface: Option<&WlSurface>) -> Option<u64> {
        let mut root = surface.filter(|surface| surface.alive())?.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
            root = parent;
        }
        self.window_for(&root).map(|window| self.window_id(&window))
    }
}

/// Once a pass, at its instant and before the scenes' tick: the drag stepped
/// to it, what it is now published to `Solium.drag`, and the next frame asked
/// for while it moves.
pub(crate) fn tick(state: &mut Solium, now: Duration) {
    state.drag.hosted.build();
    let hand = state.drag.drag.as_ref().map(|drag| state.drag_hand(drag));
    let watched = state.drag.hosted.any();
    if let (Some(drag), Some(hand)) = (state.drag.drag.as_mut(), hand) {
        drag.hand = hand;
        if let Some(until) = drag.placing {
            if now >= until {
                drag.place(now);
            } else {
                state.redraw = true;
            }
        }
        drag.motion.watch(watched);
        if !drag.motion.still() || watched {
            drag.motion.step(hand, now);
            if drag.motion.over(now) {
                state.drag.drag = None;
            } else if drag.motion.moving() {
                state.redraw = true;
            }
        }
    }
    crate::models::drag::publish(state, now, crate::qml::drag::publish);
}

impl Drag {
    pub(crate) fn velocity(&self) -> Point<f64, Logical> {
        self.motion.velocity()
    }

    pub(crate) fn progress(&self, now: Duration) -> f64 {
        self.motion.progress(now)
    }
}
