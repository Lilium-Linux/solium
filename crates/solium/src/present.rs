//! The presentation transform, and the one animation clock.
//!
//! The idea the rest of the compositor rests on: a window is *drawn* wherever
//! its presentation says, not where the layout put it. Overview, the app
//! switcher, peek and the icon→window genie then stop being five features and
//! become one operation with five different targets — see
//! `docs/architecture.md`.
//!
//! Two rules that must not be relaxed:
//!
//! * **A transform never changes real geometry.** Leaving a mode restores the
//!   layout exactly, because the layout was never touched. Everything here
//!   takes real geometry as an argument and never writes it back.
//! * **There is one clock**, ticked once per frame by the render loop. Not one
//!   per window, per subsystem or per script — separate clocks are how modes
//!   end up animating at subtly different speeds.
//!
//! The *timing* lives in `solium-animation` and the *shapes* in
//! `solium-effects`, both crates with no compositor in them, so curves,
//! springs and vertex deformations can be tested and previewed without
//! launching this. What stays here is the part that needs a compositor: which
//! rectangle a window is travelling between, and which rectangle an effect is
//! aimed at this frame.

use std::{cell::RefCell, time::Duration};

use crate::mat4::Mat4;

use crate::pane::Pane;
use smithay::utils::{Logical, Point, Rectangle};
pub(crate) use solium_animation::Curve;
use solium_animation::{Animation, Coast, lerp};

/// A monotonic clock, sampled once per frame.
///
/// Every animation reads the same instant, so two windows started together
/// stay together even if a frame takes longer than expected.
///
/// It runs at `rate` times real time: 1 but under `SOLIUM_CLOCK_RATE`, which
/// slows it for a nested capture (#501), every animation, QML's included, with
/// it.
#[derive(Debug)]
pub(crate) struct Clock {
    start: std::time::Instant,
    /// The time at `start`, which the real time since is added to.
    base: Duration,
    rate: f64,
}
impl Clock {
    pub(crate) fn new() -> Self {
        Self {
            start: std::time::Instant::now(),
            base: Duration::ZERO,
            rate: 1.0,
        }
    }

    /// Run at `rate` times real time from now on, without moving `now`.
    /// `tests::a_clock_at_a_quarter_moves_a_quarter_as_far_and_does_not_jump`.
    pub(crate) fn set_rate(&mut self, rate: f64) {
        self.base = self.now();
        self.start = std::time::Instant::now();
        self.rate = rate;
    }

    /// The time now.
    ///
    /// Read through, not sampled and cached. It used to be cached and refreshed
    /// once per frame, so that everything animating in one frame agreed about
    /// when "now" was — which is a real property, and it is kept where it
    /// matters by reading this once into a local at the top of a frame and
    /// passing that around.
    ///
    /// What a cached clock cannot survive is a compositor that only draws when
    /// something changed. On a still screen no frame is drawn, so the sample
    /// goes stale for exactly as long as the screen has been still, and a
    /// binding pressed then starts its animation at a time minutes in the past.
    /// The first frame that draws it evaluates it long past its end: no
    /// animation, just the result. It depended on how long you had left the
    /// screen alone, which is not a thing anyone would think to test.
    ///
    /// It could be fixed by sampling in every event source instead. That is the
    /// same discipline written down six times, and the seventh source added
    /// later would not know about it.
    pub(crate) fn now(&self) -> Duration {
        let real = self.start.elapsed();
        if self.rate == 1.0 {
            return self.base + real;
        }
        self.base + real.mul_f64(self.rate)
    }

    /// Pretend `by` more real time has passed than really has: `by` on the
    /// clock itself at the usual rate of 1.
    ///
    /// **Test-only, and the only way to test the hit test.** Most of this
    /// compositor takes `now` as an argument, which is what lets a test assert
    /// about a frame in the future without waiting for it. The four walks that
    /// decide who owns a press — `Solium::window_under`, `surface_under`,
    /// `pane_chrome` and `decorated_under` — cannot: they are called from input
    /// handlers that have no time to hand them, so they sample this clock
    /// themselves. Moving the origin back is the only lever a test has over
    /// them, short of really sleeping for the length of a close.
    ///
    /// `checked_sub` because `Instant` subtraction panics on underflow, and a
    /// panic in a compositor's own clock is a poor trade for a test fixture.
    /// Declining leaves the clock where it was, which fails the assertion that
    /// asked for the time rather than taking the process down.
    #[cfg(test)]
    pub(crate) fn advance(&mut self, by: Duration) {
        if let Some(start) = self.start.checked_sub(by) {
            self.start = start;
        }
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

/// A logical rectangle from plain numbers.
///
/// `Rectangle::new` takes a typed `Point` and `Size`, which is the right
/// discipline for a compositor and pure noise at the call sites doing the
/// arithmetic. The conversion happens here and nowhere else.
///
/// **A size is never negative, or NaN.** An animation's progress leaves 0..1
/// whenever its easing overshoots: a spring started with a finger's velocity
/// does so by design. Blending a window that shrinks from 800 px towards a
/// 100 px card at a progress of 1.2 gives a width of −40, and Smithay's `Size`
/// panics on that, taking the session with it: a fast swipe up on a Surface,
/// 2026-10-21 (#282). A side at or below zero is drawn at zero, for as long as
/// the overshoot lasts, and NaN (`f64::max` returns the other argument) is
/// zero too. `tests::an_overshooting_shrink_never_draws_a_negative_size`.
pub(crate) fn logical(loc: (f64, f64), size: (f64, f64)) -> Rectangle<f64, Logical> {
    Rectangle::new(loc.into(), (size.0.max(0.0), size.1.max(0.0)).into())
}

/// A rectangle in the form `solium-effects` takes.
///
/// The one seam between the compositor's typed geometry and a crate that has
/// no dependencies and therefore no Smithay. It is here rather than in the
/// crate because the conversion is the compositor's problem in both
/// directions: nothing in `crates/effects` should be able to name `Logical`.
pub(crate) fn for_effects(rect: Rectangle<f64, Logical>) -> solium_effects::Rect {
    solium_effects::Rect::new(rect.loc.x, rect.loc.y, rect.size.w, rect.size.h)
}

/// What a deformation is aimed at.
///
/// **An identity, not a rectangle**, and that is the whole of it. A dock icon
/// moves: it slides as its neighbours open and close, and it is itself being
/// animated by the same clock. A rectangle read out of a Lua table when the
/// binding was pressed aims at where that icon was when the animation started,
/// so a 500 ms genie lands where the icon used to be — the same drift the
/// design rules already forbid for mirrors.
///
/// So the identity is carried and the compositor resolves it once per frame,
/// in `Solium::aimed_at_for`. What can be named is deliberately small: a fixed
/// place on screen, which does not move and is honest about it, and two things
/// that do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Anchor {
    /// A fixed rectangle in the global logical space. Snapshotted, because
    /// there is nothing to resolve: the caller is naming a *place* — the
    /// bottom edge of a monitor, a corner — rather than a thing.
    Rect(Rectangle<f64, Logical>),
    /// A pane, by the id scripts hold it as. Resolved to where it is being
    /// *drawn*, so a genie aimed at a window that is itself animating follows
    /// it rather than its layout slot.
    Pane(u64),
    /// A surface a script declared — which is where a real dock icon lives.
    ///
    /// Resolved to where that surface is drawn on the window's own monitor,
    /// carried by whatever selection it is in. A surface declared
    /// `on = "every-monitor"` is several things wearing one name and this takes
    /// the one on the monitor the window is on, which is the one it is
    /// minimising into, wherever the pointer is (#143).
    /// `state::tests::real_client::a_genie_aimed_at_a_surface_aims_at_its_instance_on_the_windows_own_monitor`.
    ///
    /// A [`crate::scripted::SurfaceId`] and not the name the script wrote,
    /// because this type is inside a [`Frame`] and a `Frame` is `Copy`. That
    /// type's own documentation has the arithmetic.
    Surface(crate::scripted::SurfaceId),
    /// The window itself, where it is drawn: a deform aimed at nothing, which
    /// bends the window where it stands (`effects/curve`), and every
    /// transition's (`effects.on`).
    /// `state::tests::real_client::reflow_on_close::transitions::a_deform_with_no_to_is_aimed_at_the_window_itself`.
    Own,
}

/// What plays a geometry: a window manager's `present`, or one of the
/// transitions `effects.on` names. What each needs of the others -- whether
/// its end is nothing on screen, whether it is played back when it is
/// interrupted -- is asked of this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Plays {
    #[default]
    Present,
    Open,
    Close,
    Resize,
    Move,
    /// Nothing plays: it stands bent (`crate::bend`).
    Stand,
}

impl Plays {
    /// Whether its far end, progress 1, is the window gone: an opening's
    /// start and a closing's end.
    pub(crate) const fn leaves(self) -> bool {
        matches!(self, Self::Open | Self::Close)
    }
}

/// A geometry effect on a pane's frame: which folder (by id: a reload that
/// changes it draws the window flat for the rest of this transform, as an
/// unresolved anchor does, unless `on_reload` keeps the version it began
/// with), how far, its params and its pixels' params, its axis, resolved
/// once when it was presented, its seed, and what it draws when it cannot
/// be drawn (`failed`): `effects.present` and the call's `deform`.
/// `state::tests::real_client::a_present_deform_is_a_file`,
/// `state::tests::real_client::a_present_through_a_pixels_effect_reads_the_params_it_blends`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Geometry {
    pub(crate) effect: crate::effect::host::EffectId,
    pub(crate) progress: f64,
    pub(crate) params: crate::effect::geometry::Params,
    /// The params of the frag its warp draws (the folder's own `frag`, or
    /// the effect its `pixels` names), packed with that effect: the same as
    /// `params` for a folder's own frag (Task 29).
    pub(crate) pixels: crate::effect::geometry::Params,
    pub(crate) axis: solium_effects::Axis,
    pub(crate) seed: f64,
    pub(crate) failed: crate::effect::settings::PresentFailed,
    pub(crate) on_reload: crate::effect::settings::PresentReload,
    /// What plays it.
    pub(crate) plays: Plays,
    /// `sol_direction`: +1 arriving, -1 leaving, 0 a size change or a move.
    pub(crate) direction: f64,
    /// How far in front of the window the viewer is, logical pixels, for a
    /// mesh with a depth (`effects.perspective`).
    pub(crate) lens: f64,
    /// The room its pixels draw in past the window, logical pixels a side:
    /// captured with it, as its layers' bleed is.
    pub(crate) bleed: f64,
    /// `sol_grab` and `sol_lag`, a move's (`crate::transition::Sway`).
    pub(crate) grab: (f64, f64),
    pub(crate) lag: (f64, f64),
    /// What the side of it turned from the viewer shows.
    pub(crate) back: Back,
}

/// What the back of a mesh shows.
/// `warp::tests::a_back_is_cut_out_coloured_or_left_as_it_is`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Back {
    /// What is drawn on it, seen from behind.
    #[default]
    Mirrored,
    /// Nothing, and it is not pressed.
    Nothing,
    /// A colour in its shape: red, green, blue and how much it covers.
    Colour([f32; 4]),
    /// Another effect's pixels (`crate::bend::Bending::back`).
    Pixels,
}

/// The lens of a mesh with a depth when nothing says otherwise: a window a
/// third of a large monitor wide seen from an arm's length.
pub(crate) const LENS: f64 = 1400.0;

impl Geometry {
    /// At rest when it has not started: progress 0 or below, which the
    /// load-time contract makes the window where it is for every geometry
    /// file (`effect::geometry::at_rest`).
    /// `state::tests::a_deform_at_rest_is_aimed_at_nothing`.
    pub(crate) fn is_at_rest(self) -> bool {
        self.progress <= 0.0
    }

    fn at_rest(self) -> Self {
        Self {
            progress: 0.0,
            ..self
        }
    }

    /// Progress lerps, and the params and the pixels' params when both are
    /// the same effect's (as many of them); the effect, the axis, the seed,
    /// the policies and, for another effect's params, the params are the
    /// destination's.
    /// `tests::an_anchor_does_not_blend_halfway`,
    /// `tests::another_effects_params_are_the_destinations_not_a_blend`.
    fn mix(self, other: Self, t: f64) -> Self {
        let (params, pixels) = if self.effect == other.effect {
            (
                self.params.lerp(other.params, t),
                self.pixels.lerp(other.pixels, t),
            )
        } else {
            (other.params, other.pixels)
        };
        Self {
            progress: self.progress + (other.progress - self.progress) * t,
            params,
            pixels,
            lens: lerp(self.lens, other.lens, t),
            ..other
        }
    }

    /// A geometry under way, naming no effect, with `failed` as given.
    #[cfg(test)]
    pub(crate) fn for_test(failed: crate::effect::settings::PresentFailed) -> Self {
        Self {
            effect: crate::effect::host::EffectId::for_test(1),
            progress: 0.5,
            params: crate::effect::geometry::Params::default(),
            pixels: crate::effect::geometry::Params::default(),
            axis: solium_effects::Axis::Down,
            seed: 0.0,
            failed,
            on_reload: crate::effect::settings::PresentReload::Flat,
            plays: Plays::Present,
            direction: -1.0,
            lens: LENS,
            bleed: 0.0,
            grab: (0.5, 0.5),
            lag: (0.0, 0.0),
            back: Back::Mirrored,
        }
    }
}

/// A deformation a rectangle cannot express, and what it is aimed at.
///
/// The shape itself is an effect folder's `mesh` (`effects/genie/` ships),
/// named by id in a [`Geometry`], and run once a pass in `render::prepare`.
/// What stays on this side is the half that needs a compositor: the anchor,
/// and resolving it every frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Deform {
    /// The geometry effect, how far, and its params.
    pub(crate) effect: Geometry,
    /// Where it is pulling the window to, or out of.
    pub(crate) anchor: Anchor,
}

/// A deform with its anchor resolved: what the renderer can actually draw.
///
/// Separate from [`Deform`] so the resolution cannot be forgotten — there is no
/// way to hand `warp::mesh_part` an unresolved anchor, because it does not take
/// one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Aimed {
    pub(crate) effect: Geometry,
    /// The far end of the morph, in logical coordinates, this frame.
    pub(crate) to: Rectangle<f64, Logical>,
}

impl Deform {
    /// The same deform, doing nothing.
    fn at_rest(self) -> Self {
        Self {
            effect: self.effect.at_rest(),
            anchor: self.anchor,
        }
    }

    /// Blend two deforms, either of which may be absent.
    ///
    /// Absent means "not deformed", which for a genie is progress 0 -- so a
    /// script animating into one does not have to name the starting state, and
    /// clearing one animates back out of it.
    fn blend(from: Option<Self>, to: Option<Self>, progress: f64) -> Option<Self> {
        match (from, to) {
            (None, None) => None,
            (Some(one), None) => Some(one.mix(one.at_rest(), progress)),
            (None, Some(other)) => Some(other.at_rest().mix(other, progress)),
            (Some(one), Some(other)) => Some(one.mix(other, progress)),
        }
    }

    /// Blend towards another deform.
    ///
    /// The progress and the params blend ([`Geometry`]'s own rule); the
    /// anchor does not. There is no identity half
    /// way between one dock icon and another, and a rectangle interpolated
    /// between two of them is a place neither of them is — which is the
    /// snapshot problem back again, wearing a blend. The destination's anchor
    /// is what the whole animation aims at, which is what a script asking for
    /// one means.
    fn mix(self, other: Self, progress: f64) -> Self {
        Self {
            effect: self.effect.mix(other.effect, progress),
            anchor: other.anchor,
        }
    }
}

/// How a window is drawn for one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pub(crate) rect: Rectangle<f64, Logical>,
    pub(crate) opacity: f32,
    /// The client's opacity inside its pane (#296): multiplied into the
    /// client's surfaces, its popups and what stands in for it -- a loading
    /// scene, a departed client's remains -- and not into the pane style's
    /// layers, which keep `opacity` alone. What lets a style's `behind` layer
    /// show through as the window fades into it, while the pane goes on
    /// flying. 1.0 at rest.
    pub(crate) client_opacity: f32,
    /// A 4x4 applied about `pivot`, which is the rect's centre until a script
    /// moves it. Identity means flat, and flat stays on the cheap path — see
    /// `docs/spikes/2026-09-06-3d-presentation.md`.
    pub(crate) matrix: Mat4,
    /// A deformation that no rectangle and no matrix can express, such as a
    /// genie. `None` is the ordinary case and stays on the cheap path.
    pub(crate) deform: Option<Deform>,
    /// How deep this node is drawn. Higher is nearer the viewer.
    ///
    /// **Equal values keep the order the stack gave them**, which is what
    /// makes the default free: every window is 0.0, the sort is stable, and
    /// the list comes out exactly as it went in. A script lifting one card of
    /// a stack does not have to restack the whole session to do it.
    ///
    /// The hit tests walk the same order (`Solium::panes_front_first`), so a
    /// window raised above its neighbour is the one a press takes.
    pub(crate) z: f32,
    /// What `matrix` turns about, as a fraction of `rect`: `(0.5, 0.5)` is the
    /// centre, `(0.0, 0.0)` the top-left corner.
    ///
    /// A fraction and not pixels, so it survives the window being resized
    /// mid-animation — which is the case that made `scaled` carry it.
    ///
    /// It cannot be composed in `script.rs`: `translate(-p) · R · translate(p)`
    /// needs the window's size, and `transform_from` sees only the options
    /// table, so it would be right when a script passed an explicit rect and
    /// silently wrong otherwise. It is resolved in `warp.rs`, at the two lines
    /// that compute the centre.
    pub(crate) pivot: (f32, f32),
    /// How much `rect` is a *picture* of the pane rather than the pane: the
    /// drawn size over the size of the pane rectangle it shows, per axis.
    ///
    /// **1.0 for a pane drawn at a rectangle it really has**, which is a pane
    /// at rest and also every frame of a layout's glide from rest:
    /// `Solium::move_pane` animates from [`frame`] -- what is on screen, which
    /// for a pane at rest is `Frame::real` of the old tile -- to `Frame::real`
    /// of the new one, so the rectangle in between is the window part of the
    /// way there, not the new tile drawn larger. Below 1.0 at the start of an
    /// open, and whatever `present` makes it for a thumbnail.
    ///
    /// **From [`frame`] and not from `Frame::real`, since #128's review**, so a
    /// glide that begins part of the way through another animation begins at
    /// that animation's zoom rather than at 1.0: a window whose open, or whose
    /// return from a refused close, is under way when a new window's layout
    /// pass moves it goes on growing from where it had got to, and reaches 1.0
    /// as it lands.
    /// `a_layout_pass_part_way_through_an_open_or_a_return_keeps_the_window_cut`
    /// drives both.
    ///
    /// Carried rather than worked out from `rect` and the pane's own rectangle
    /// (#133). The renderer used to divide the one by the other, which reads a
    /// glide from a 1900-wide tile to a 950-wide one as the new tile drawn at
    /// up to 2x: a sweep that halved a window zoomed its contents from the
    /// first frame, where the frame before had drawn them 1:1. It measures, so a
    /// blend sweeps it -- from the open's scale up to `1.0`, and `1.0` all the
    /// way through a glide from rest. `a_glide_is_drawn_as_the_window_on_its_way`
    /// and `an_open_pictures_the_window_it_opens_at_every_frame` pin the two.
    pub(crate) zoom: (f64, f64),
}

/// Below this, a frame puts nothing on screen.
///
/// One step of an eight-bit channel, which is the smallest difference the
/// output can carry: at or under it the compositor is compositing a window
/// that no display can show. A threshold rather than `== 0.0` because an
/// easing's last sample is a float — `InOutQuad` at a progress of 0.9999
/// leaves an opacity of about 2e-8, which is exactly as invisible as zero and
/// is not zero.
const INVISIBLE: f32 = 1.0 / 255.0;

impl Frame {
    /// What its back shows, which only a mesh has.
    pub(crate) fn back(&self) -> Back {
        self.deform
            .map_or(Back::Mirrored, |deform| deform.effect.back)
    }

    /// The identity frame: drawn at real geometry, fully opaque.
    pub(crate) fn real(geometry: Rectangle<i32, Logical>) -> Self {
        Self {
            rect: geometry.to_f64(),
            opacity: 1.0,
            client_opacity: 1.0,
            matrix: Mat4::IDENTITY,
            deform: None,
            z: 0.0,
            pivot: (0.5, 0.5),
            zoom: (1.0, 1.0),
        }
    }

    /// Whether this frame draws a pane exactly at rest at `real`: its own
    /// rectangle, opaque with its client opaque inside it, flat, undeformed, unzoomed and at depth 0.
    /// `tests::a_held_transform_that_lands_on_the_panes_own_frame_is_released`.
    pub(crate) fn is_rest_of(&self, real: Rectangle<i32, Logical>) -> bool {
        let real = real.to_f64();
        let near = |a: f64, b: f64| (a - b).abs() <= 1e-6;
        near(self.rect.loc.x, real.loc.x)
            && near(self.rect.loc.y, real.loc.y)
            && near(self.rect.size.w, real.size.w)
            && near(self.rect.size.h, real.size.h)
            && self.opacity >= 1.0 - 1e-6
            && self.client_opacity >= 1.0 - 1e-6
            && self.matrix.is_identity()
            && self.deform.is_none_or(|deform| deform.effect.is_at_rest())
            && near(self.zoom.0, 1.0)
            && near(self.zoom.1, 1.0)
            && self.z.abs() <= 1e-6
    }

    /// The [`Self::zoom`] that draws a pane whose own rectangle is `real` at
    /// `rect`: a script's rectangle, read as a picture of the window it puts
    /// there.
    pub(crate) fn zoom_of(
        rect: Rectangle<f64, Logical>,
        real: Rectangle<i32, Logical>,
    ) -> (f64, f64) {
        (
            crate::render::ratio(rect.size.w, real.size.w),
            crate::render::ratio(rect.size.h, real.size.h),
        )
    }

    /// Whether this frame paints anything at all.
    ///
    /// On `opacity` alone, not `client_opacity` (#296): a pane whose client
    /// has faded out still draws its style's layers, and owns the pixels
    /// they are drawn on, as [`Self::covers`] asks.
    ///
    /// And nothing at the far end of an opening's or a closing's effect, which
    /// is the window not there, whatever its frag would draw: a window held
    /// there for its application's answer costs no capture and takes no click.
    /// `tests::a_window_at_the_far_end_of_its_closing_shows_nothing`.
    pub(crate) fn shows(&self) -> bool {
        self.opacity > INVISIBLE
            && !self.deform.is_some_and(|deform| {
                deform.effect.plays.leaves() && deform.effect.progress >= 1.0 - 1e-6
            })
    }

    /// The alpha the client's own pixels are drawn at on screen: the pane's
    /// opacity times the client's inside it (#296).
    pub(crate) fn client_alpha(&self) -> f32 {
        self.opacity * self.client_opacity
    }

    /// Whether the client's own pixels put anything on screen, by the same
    /// threshold as [`Self::shows`]: what lets the flat path draw no client
    /// at all once it has faded into its pane.
    pub(crate) fn shows_client(&self) -> bool {
        self.client_alpha() > INVISIBLE
    }

    /// Whether this frame covers `point` with something the user can see.
    ///
    /// **The hit test, and the reason it is one function rather than a
    /// `contains` at each of four call sites.** `rect.contains` alone is the
    /// question "is the point inside the rectangle this pane would be drawn
    /// at", which is not the question any caller is asking: `window_under`,
    /// `surface_under`, `pane_chrome` and `decorated_under` all want "does
    /// this pane own that pixel", and a pane at opacity zero owns no pixel
    /// anywhere. That is issue #127's review finding 1. `present::close`
    /// deliberately holds a pane at opacity 0 with `release: false` for the
    /// whole of `CLOSING` plus the grace period after the request — over a
    /// second — and for all of it the pane stayed the topmost hit at the
    /// rectangle it was closed at, while the sibling that had reflowed into
    /// that space was what the user could see. A click there went to the dead
    /// window, and so did everything typed after it.
    ///
    /// **The gate is "shows nothing", not "is leaving", and the two differ for
    /// a pane mid-fade.** Three reasons for the pixel question over the
    /// lifecycle one.
    ///
    /// * It is the rule the rest of this hit test already runs on.
    ///   `chrome_offered` states it outright — *covering is a fact about
    ///   pixels, offering chrome is a claim about what a press means* — and
    ///   that is what makes an unmanaged menu occlude while offering no resize
    ///   border. A pane painting nothing is not in the contest for a pixel at
    ///   all, whatever it is painting nothing *because of*.
    /// * `leaving()` would make a visibly fading window click-through for the
    ///   190 ms it is still on screen, which is the same defect with the sign
    ///   reversed: what you can see, you cannot click. Under this predicate a
    ///   closing pane keeps its clicks for exactly as long as it is visible
    ///   and loses them at the instant it stops being — which is also the
    ///   instant the layout has moved somebody else into that space.
    /// * `leaving()` would fix the close path only. Opacity reaches zero by
    ///   several other routes — a script's `present`, a group's alpha, a
    ///   mode that fades a pane out — and every one of them had the same black
    ///   hole. One predicate closes all of them.
    ///
    /// Note what this is *not* about: a client's own transparency. `opacity`
    /// is the compositor's presentation alpha, not the buffer's, so a terminal
    /// with a see-through background is `1.0` here and still takes its clicks.
    pub(crate) fn covers(&self, point: Point<f64, Logical>) -> bool {
        self.shows() && self.rect.contains(point)
    }

    /// Scaled about its own centre — what "smaller, in place" means, and the
    /// shape both the open animation and peek want.
    pub(crate) fn scaled(self, factor: f64) -> Self {
        let size = (self.rect.size.w * factor, self.rect.size.h * factor);
        let loc = (
            self.rect.loc.x + (self.rect.size.w - size.0) / 2.0,
            self.rect.loc.y + (self.rect.size.h - size.1) / 2.0,
        );
        Self {
            rect: logical(loc, size),
            opacity: self.opacity,
            client_opacity: self.client_opacity,
            matrix: self.matrix,
            deform: self.deform,
            z: self.z,
            pivot: self.pivot,
            // A smaller picture of the same pane.
            zoom: (self.zoom.0 * factor, self.zoom.1 * factor),
        }
    }

    /// The same frame, drawn through `matrix` about its own centre.
    ///
    pub(crate) fn with_matrix(mut self, matrix: Mat4) -> Self {
        self.matrix = matrix;
        self
    }

    pub(crate) fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// The same frame, its client at `client_opacity` inside the pane.
    #[cfg(test)]
    pub(crate) fn with_client_opacity(mut self, client_opacity: f32) -> Self {
        self.client_opacity = client_opacity;
        self
    }

    /// The same frame, moved. What a group's translation does to a member.
    pub(crate) fn shifted(self, dx: f64, dy: f64) -> Self {
        Self {
            rect: logical(
                (self.rect.loc.x + dx, self.rect.loc.y + dy),
                (self.rect.size.w, self.rect.size.h),
            ),
            ..self
        }
    }
}

impl Blend for Frame {
    fn blend(self, other: Self, progress: f64) -> Self {
        let mix = |a: f64, b: f64| lerp(a, b, progress);
        Self {
            rect: logical(
                (
                    mix(self.rect.loc.x, other.rect.loc.x),
                    mix(self.rect.loc.y, other.rect.loc.y),
                ),
                (
                    mix(self.rect.size.w, other.rect.size.w),
                    mix(self.rect.size.h, other.rect.size.h),
                ),
            ),
            #[expect(
                clippy::cast_possible_truncation,
                reason = "opacity is a small float either way"
            )]
            opacity: lerp(f64::from(self.opacity), f64::from(other.opacity), progress) as f32,
            #[expect(
                clippy::cast_possible_truncation,
                reason = "opacity is a small float either way"
            )]
            client_opacity: lerp(
                f64::from(self.client_opacity),
                f64::from(other.client_opacity),
                progress,
            ) as f32,
            // Element-wise, which is not how one rotates halfway between two
            // rotations — that needs the rotation pulled apart and blended as
            // an angle. It is right for the cases the compositor animates:
            // from identity into a transform, or between two of the same kind.
            // A script animating between two unrelated rotations gets
            // something that passes through a squashed middle, and should
            // animate the angle instead and rebuild the matrix per frame.
            matrix: self.matrix.blend(other.matrix, progress),
            deform: Deform::blend(self.deform, other.deform, progress),
            // These two select rather than measure, so they arrive at the first
            // frame and stay — the rule `Deform::mix` above already applies to
            // its anchor, and for a related reason: there is no meaningful
            // value part of the way between two of them.
            //
            // A depth is a sort key over a painter's-algorithm list, not a
            // coordinate in a depth buffer. Two windows swap which is drawn
            // over the other in one frame whatever the number does in between,
            // so a sweep buys no continuity at all and costs correctness for
            // the animation's whole duration: raise a window from 0.0 to 5.0
            // past a neighbour at 3.0 and a swept depth draws it *behind* that
            // neighbour for the first 60% of its own raise.
            //
            // A pivot is unobservable while `self.matrix` is identity, which is
            // the ordinary case of animating from rest into a rotation — so
            // taking the destination costs nothing there, where sweeping would
            // turn the card about an axis drifting from the centre to the edge.
            // The case that could notice the step needs a re-present part way
            // through a rotation, and there no policy is right, because the
            // matrix would have to be re-conjugated about the new pivot anyway.
            z: other.z,
            pivot: other.pivot,
            // Measures, so it sweeps, in the same progress as `rect`. That is
            // what keeps the rectangle being pictured exact through an open:
            // `rect` runs from `s * real` to `real` and this from `s` to `1`,
            // so their quotient is `real` at every frame.
            zoom: (
                mix(self.zoom.0, other.zoom.0),
                mix(self.zoom.1, other.zoom.1),
            ),
        }
    }
}

impl Frame {
    /// This, part-way toward `other` with each property on its own progress
    /// (#293): `x` and `y` move the rect's centre, `size` its width and height
    /// and, with them, `zoom`, which keeps the rectangle being pictured exact
    /// as [`Blend::blend`] says; `opacity` its opacity, and `client_opacity`
    /// its client's inside it (#296). The rest -- the matrix,
    /// the deform, and the depth and pivot that select rather than measure --
    /// go as `blend` takes them at `progress.rest`.
    ///
    /// The centre rather than the corner, so a window can close on a point
    /// ahead of its shrinking, as the iPad's does: with every property at one
    /// progress the two are the same rectangle, which
    /// `tests::a_frame_with_every_property_at_one_progress_is_the_plain_blend`
    /// asks.
    fn blend_channels(self, other: Self, progress: Progress) -> Self {
        let size = (
            lerp(self.rect.size.w, other.rect.size.w, progress.size),
            lerp(self.rect.size.h, other.rect.size.h, progress.size),
        );
        let centre = |rect: Rectangle<f64, Logical>| {
            (
                rect.loc.x + rect.size.w / 2.0,
                rect.loc.y + rect.size.h / 2.0,
            )
        };
        let (from, to) = (centre(self.rect), centre(other.rect));
        let centre = (
            lerp(from.0, to.0, progress.x),
            lerp(from.1, to.1, progress.y),
        );
        let rest = self.blend(other, progress.rest);
        Self {
            rect: logical((centre.0 - size.0 / 2.0, centre.1 - size.1 / 2.0), size),
            #[expect(
                clippy::cast_possible_truncation,
                reason = "opacity is a small float either way"
            )]
            opacity: lerp(
                f64::from(self.opacity),
                f64::from(other.opacity),
                progress.opacity,
            ) as f32,
            #[expect(
                clippy::cast_possible_truncation,
                reason = "opacity is a small float either way"
            )]
            client_opacity: lerp(
                f64::from(self.client_opacity),
                f64::from(other.client_opacity),
                progress.client_opacity,
            ) as f32,
            matrix: rest.matrix,
            deform: rest.deform,
            z: rest.z,
            pivot: rest.pivot,
            zoom: (
                lerp(self.zoom.0, other.zoom.0, progress.size),
                lerp(self.zoom.1, other.zoom.1, progress.size),
            ),
        }
    }
}

/// One present's timing per property (#293), for `present`'s `motion`:
/// `x` and `y` move the drawn rect's centre, `size` its width and height,
/// `opacity` its opacity, and `client_opacity` its client's inside it (#296).
/// What none of them names moves on the present's own timing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Channels<A> {
    pub(crate) x: A,
    pub(crate) y: A,
    pub(crate) size: A,
    pub(crate) opacity: A,
    pub(crate) client_opacity: A,
}

impl<A> Channels<A> {
    pub(crate) fn map<B>(self, mut f: impl FnMut(A) -> B) -> Channels<B> {
        Channels {
            x: f(self.x),
            y: f(self.y),
            size: f(self.size),
            opacity: f(self.opacity),
            client_opacity: f(self.client_opacity),
        }
    }
}

/// A present's timings per property, started now.
fn timed(
    channels: Option<Channels<(Duration, Curve)>>,
    now: Duration,
) -> Option<Channels<Animation>> {
    channels
        .map(|channels| channels.map(|(duration, easing)| Animation::new(now, duration, easing)))
}

/// How far each property of a frame has gone, for [`Frame::blend_channels`].
#[derive(Clone, Copy, Debug)]
struct Progress {
    x: f64,
    y: f64,
    size: f64,
    opacity: f64,
    client_opacity: f64,
    rest: f64,
}

/// Something that can be part-way between two of itself.
///
/// Two things are animated by this file's one clock and they are not the same
/// kind: a [`Frame`], which is how one window is drawn, and a
/// [`crate::group::Shift`], which is what a transform on a *selection* does to
/// every member of it. Both want the same three answers — where it was, where
/// it is going, and whether it has arrived — and getting those answers twice is
/// how two things animated by "the same clock" end up disagreeing about what
/// `progress` means at the edges.
///
/// So the holder below is generic and this is the one thing it needs.
pub(crate) trait Blend: Copy {
    /// This, `progress` of the way toward `other`.
    ///
    /// Not every field sweeps, and which do is not a matter of taste:
    ///
    /// * A field that **measures** is `self` exactly at `0.0` and moves —
    ///   [`Frame`]'s `rect`, `opacity` and `matrix`, and a [`Deform`]'s
    ///   parameters. Half way between two of these is a value in its own right.
    /// * A field that **selects** takes the destination's from the first frame
    ///   and holds it — a [`Deform`]'s anchor, and a [`Frame`]'s `z` and
    ///   `pivot`. Half way between two of these is nothing: no identity between
    ///   two dock icons, no position between two places in a stacking order,
    ///   and nothing observing a pivot while the matrix is still identity.
    ///
    /// So `0.0` is `self` in every field that has a half way, and the
    /// destination in the ones that do not.
    fn blend(self, other: Self, progress: f64) -> Self;
}

/// The speed a field leaves at when a transform whose own start moves it at
/// `own` takes over from one moving it at `carried`.
///
/// What it had, unless that is slower than `own` in `own`'s direction: a
/// curve that starts with a kick kicks a slower window up to its own start,
/// as it would from rest, so taking over never answers slower than starting
/// fresh. Moving the other way, the kick is less by the speed it had, so it
/// turns rather than reversing at once. Continuous in `carried` throughout,
/// and exactly `carried` when `own` is 0, which is a spring's start and an
/// in-out curve's.
fn leaving_at(carried: f64, own: f64) -> f64 {
    if own == 0.0 {
        return carried;
    }
    let (along, kick) = (carried * own.signum(), own.abs());
    let speed = if along >= kick {
        along
    } else if along >= 0.0 {
        kick
    } else {
        along + kick
    };
    speed * own.signum()
}

/// How many fields that measure a [`Carried`] thing has, at most.
const RATE_FIELDS: usize = 16;

/// How fast each field that measures is changing, per second, in the order
/// [`Carried::measures`] lists them.
pub(crate) type Rate = [f64; RATE_FIELDS];

/// Something whose speed one transform can hand to the next
/// ([`Transform::carrying`]).
///
/// Only the fields that measure carry a speed: a [`Frame`]'s rectangle, its
/// two opacities and its zoom, a [`crate::group::Shift`]'s displacement and
/// opacity. A matrix carries none: half way between two of its speeds is not
/// a rotation, and nothing the compositor animates turns fast enough to
/// show the seam.
pub(crate) trait Carried: Blend {
    /// The fields that measure, in a fixed order, unused ones 0.
    fn measures(self) -> Rate;
    /// This, with the fields that measure set to `fields`, each kept within
    /// what it can be (an opacity in 0..=1, a size not below 0).
    #[must_use]
    fn with_measures(self, fields: Rate) -> Self;
    /// What `transform` draws at `now`, with any timing of its own.
    fn drawn(transform: &Transform<Self>, now: Duration) -> Self
    where
        Self: Sized;
}

impl Carried for Frame {
    fn measures(self) -> Rate {
        [
            self.rect.loc.x,
            self.rect.loc.y,
            self.rect.size.w,
            self.rect.size.h,
            f64::from(self.opacity),
            f64::from(self.client_opacity),
            self.zoom.0,
            self.zoom.1,
            // An opening's or a closing's progress, so a close that catches a
            // window opening turns its effect round rather than stopping it
            // dead (`tests::a_close_mid_open_plays_the_opening_back_at_its_speed`).
            self.deform
                .filter(|deform| deform.effect.plays.leaves())
                .map_or(0.0, |deform| deform.effect.progress),
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
        ]
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "opacity is a small float either way"
    )]
    fn with_measures(
        self,
        [
            x,
            y,
            w,
            h,
            opacity,
            client_opacity,
            zoom_x,
            zoom_y,
            progress,
            ..,
        ]: Rate,
    ) -> Self {
        let deform = self.deform.map(|mut deform| {
            if deform.effect.plays.leaves() {
                deform.effect.progress = progress.clamp(0.0, 1.0);
            }
            deform
        });
        Self {
            deform,
            rect: logical((x, y), (w, h)),
            opacity: opacity.clamp(0.0, 1.0) as f32,
            client_opacity: client_opacity.clamp(0.0, 1.0) as f32,
            zoom: (zoom_x, zoom_y),
            ..self
        }
    }

    fn drawn(transform: &Transform<Self>, now: Duration) -> Self {
        transform.frame_at(now)
    }
}

/// An in-flight transform: where it was, where it is going, and when.
///
/// The when is `solium-animation`'s problem; this only knows the two ends.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Transform<T> {
    from: T,
    to: T,
    animation: Animation,
    /// A [`Frame`]'s own timing per property, when a present gave one (#293).
    /// `None` moves every property on `animation`.
    channels: Option<Channels<Animation>>,
    /// Drop the transform when it lands, so the thing goes back to being drawn
    /// where it lives with no per-frame cost. Set when leaving a mode.
    release: bool,
    /// The speed of the transform this one took over from, as much of it as
    /// this one's own start does not have, and how it dies away
    /// ([`Self::carrying`]). `None` for a start from rest.
    coast: Option<(Rate, Coast)>,
}

impl<T: Carried> Transform<T> {
    pub(crate) fn new(
        from: T,
        to: T,
        now: Duration,
        duration: Duration,
        easing: Curve,
        release: bool,
    ) -> Self {
        Self {
            from,
            to,
            animation: Animation::new(now, duration, easing),
            channels: None,
            release,
            coast: None,
        }
    }

    /// The value to use this instant.
    pub(crate) fn at(&self, now: Duration) -> T {
        self.coasted(self.from.blend(self.to, self.animation.progress(now)), now)
    }

    /// `value` with what the carried speed adds to it at `now`.
    fn coasted(&self, value: T, now: Duration) -> T {
        let Some((rate, coast)) = self.coast else {
            return value;
        };
        let seconds = coast.at(now);
        let mut fields = value.measures();
        for (field, rate) in fields.iter_mut().zip(rate) {
            *field += rate * seconds;
        }
        value.with_measures(fields)
    }

    /// How fast what this draws is moving at `now`, each field that measures
    /// per second; `None` once it has landed, held or not.
    ///
    /// Read off what it draws a millisecond either side, so it is the speed
    /// on screen whatever made it: the curve, a property's own timing, a speed
    /// carried in from before. In its first millisecond only forward, and over
    /// a microsecond, since before its start it was something else and a
    /// spring leaving from rest gathers speed within the millisecond.
    pub(crate) fn velocity(&self, now: Duration) -> Option<Rate> {
        const STEP: Duration = Duration::from_millis(1);
        const FIRST: Duration = Duration::from_micros(1);
        if self.finished(now) {
            return None;
        }
        let (before, after) = if now.saturating_sub(self.animation.start()) >= STEP {
            (now.saturating_sub(STEP), now + STEP)
        } else {
            (now, now + FIRST)
        };
        let seconds = after.saturating_sub(before).as_secs_f64();
        let (early, late) = (
            T::drawn(self, before).measures(),
            T::drawn(self, after).measures(),
        );
        let mut rate = [0.0; RATE_FIELDS];
        for ((rate, early), late) in rate.iter_mut().zip(early).zip(late) {
            *rate = (late - early) / seconds;
        }
        Some(rate)
    }

    /// Carry on at `velocity`, the speed of what this takes over from, so a
    /// motion handed over to the next does not lose the speed it had.
    ///
    /// Field by field, it leaves at the speed it had, except that it never
    /// answers slower than its own start would ([`leaving_at`]): a spring, or
    /// a curve that starts from rest, leaves at exactly the speed it had, and
    /// one going the other way slows and turns rather than turning in a
    /// frame; a curve that starts with a kick, such as `outCubic`, still kicks
    /// a window that was slower. The difference from this transform's own
    /// start coasts away on its timing ([`Coast`]), so it still lands where it
    /// is aimed, at rest. `None`, or nothing to make up, is a start from rest,
    /// exactly as it was.
    /// `tests::an_interrupted_spring_keeps_its_speed`,
    /// `tests::a_glide_sent_back_turns_and_lands_at_rest`,
    /// `tests::a_start_from_rest_is_what_it_was`.
    pub(crate) fn carrying(mut self, velocity: Option<Rate>) -> Self {
        // A thousandth of a pixel, or of an opacity, a second.
        const STILL: f64 = 1e-3;
        let Some(velocity) = velocity else {
            return self;
        };
        let start = self.animation.start();
        let own = self.velocity(start).unwrap_or([0.0; RATE_FIELDS]);
        let mut excess = [0.0; RATE_FIELDS];
        for ((excess, velocity), own) in excess.iter_mut().zip(velocity).zip(own) {
            *excess = leaving_at(velocity, own) - own;
        }
        if excess.iter().all(|rate| rate.abs() < STILL) {
            return self;
        }
        self.coast = Some((
            excess,
            Coast::new(start, self.animation.duration(), self.animation.curve()),
        ));
        self
    }

    /// Where it is headed, for whoever has to start again from here.
    pub(crate) const fn target(&self) -> T {
        self.to
    }

    /// Whether it is dropped on arrival rather than held.
    pub(crate) const fn releases(&self) -> bool {
        self.release
    }

    pub(crate) fn finished(&self, now: Duration) -> bool {
        self.animation.done(now)
            && self.coast.is_none_or(|(_, coast)| coast.done(now))
            && self.channels.is_none_or(|channels| {
                [
                    channels.x,
                    channels.y,
                    channels.size,
                    channels.opacity,
                    channels.client_opacity,
                ]
                .iter()
                .all(|animation| animation.done(now))
            })
    }
}

impl Transform<Frame> {
    /// The frame to draw this instant, each property on its own timing when
    /// the present gave one.
    pub(crate) fn frame_at(&self, now: Duration) -> Frame {
        match self.channels {
            None => self.at(now),
            Some(channels) => self.coasted(
                self.from.blend_channels(
                    self.to,
                    Progress {
                        x: channels.x.progress(now),
                        y: channels.y.progress(now),
                        size: channels.size.progress(now),
                        opacity: channels.opacity.progress(now),
                        client_opacity: channels.client_opacity.progress(now),
                        rest: self.animation.progress(now),
                    },
                ),
                now,
            ),
        }
    }
}

/// A pane's in-flight transform, and whether it has ever been on screen.
///
/// This lives on the pane rather than on the client's window for two reasons.
/// A pane can be on screen before it has a window at all, so there would be
/// nowhere to keep it; and it has to survive adoption untouched, or a window
/// would snap the instant its application arrived — which is the seam this
/// whole refactor exists to remove.
///
/// Interior mutability throughout, because every path that draws holds its
/// pane by shared reference. Opaque: the functions below are the only way in.
#[derive(Debug, Default)]
pub(crate) struct Slot {
    transform: RefCell<Option<Transform<Frame>>>,
    shown: std::cell::Cell<bool>,
    /// The two ends of the last transform [`settle`] retired, and when: what
    /// [`landed_course`] answers for a while after it.
    landed: std::cell::Cell<Option<Landed>>,
}

/// A retired transform's rectangles and the pass it was retired on.
#[derive(Clone, Copy, Debug)]
struct Landed {
    from: Rectangle<f64, Logical>,
    to: Rectangle<f64, Logical>,
    at: Duration,
}

/// Run `f` against a pane's transform, if nothing is already inside it.
///
/// `try_borrow_mut` rather than `borrow_mut`: a re-entrant borrow would panic,
/// and a compositor panic takes the session with it. Losing one frame of an
/// animation is the better failure.
fn with_slot<T>(pane: &Pane, f: impl FnOnce(&mut Option<Transform<Frame>>) -> T) -> Option<T> {
    match pane.drawn().transform.try_borrow_mut() {
        Ok(mut current) => Some(f(&mut current)),
        Err(_) => {
            tracing::warn!("transform slot was already borrowed, skipping");
            None
        }
    }
}

/// Leave a pane's transform slot borrowed, so every write to it declines from
/// here on.
///
/// **The only way to reach the `Err` arm above from a test**, and the reason it
/// exists at all. Every writer in this module answers "declined" by doing
/// nothing, which from the compositor's own side is indistinguishable from
/// having done the work — so the recovery a caller owes a declined write is
/// exactly the kind of claim that survives review by never being exercised.
/// Issue #127's review findings 5 and 3 are that claim, made twice. A test that
/// wants the decline has to create the one condition that produces it, and the
/// slot is deliberately opaque outside this module.
///
/// **`mem::forget` and not a returned guard, which is not a shortcut.** A
/// `RefMut` borrows the `Pane`, and therefore the whole `Solium` it lives in —
/// so a test could not hold one across the `&mut self` call it wants to see
/// decline, which is every call worth testing. Leaking the borrow token moves
/// the jam into the `RefCell` itself and leaves no Rust borrow behind. It is
/// one-way: nothing un-jams a slot, and a test that needs the slot back should
/// open another pane.
///
/// `borrow_mut` and not `try_borrow_mut`: a test that silently failed to take
/// the borrow would assert the ordinary path under the name of the hard one.
#[cfg(test)]
pub(crate) fn jam_slot(pane: &Pane) {
    std::mem::forget(pane.drawn().transform.borrow_mut());
}

/// Draw `pane` at `to`, animating from wherever it is being drawn right now.
///
/// Animating from the *current* frame rather than from real geometry is what
/// makes re-entering a mode mid-animation continuous instead of a snap.
///
/// `channels` times the centre, the size and the opacity apart from the rest
/// (#293); `None` moves everything on `duration` and `easing`.
pub(crate) fn present(
    pane: &Pane,
    real: Rectangle<i32, Logical>,
    to: Frame,
    now: Duration,
    duration: Duration,
    easing: Curve,
    channels: Option<Channels<(Duration, Curve)>>,
) {
    let from = frame(pane, real, now);
    with_slot(pane, |slot| {
        let velocity = slot.and_then(|transform| transform.velocity(now));
        let mut transform = Transform::new(from, to, now, duration, easing, false);
        transform.channels = timed(channels, now);
        *slot = Some(transform.carrying(velocity));
    });
}

/// Animate back to real geometry, then stop transforming this pane.
///
/// **Returns whether it happened**, which every other writer here can afford
/// to ignore and this one cannot. `with_slot` declines rather than panics when
/// the slot is already borrowed — the right trade for a compositor, and for
/// `present` or `from` it costs one frame of an animation that the next frame
/// restates. This call is not restated by anything: it is the only route out
/// of the non-releasing, opacity-zero transform `close` leaves behind, and its
/// caller retires the `asked_at` that would bring it back. Dropping the answer
/// meant a pane that stopped being `leaving()` while still holding that
/// transform — a live window, holding its place in the layout, permanently
/// invisible, with only a later `move_pane` sweep to rescue it and no sweep
/// coming at all in floating mode with no layout script. Issue #127's review
/// finding 5. See `Solium::give_back`.
#[must_use]
pub(crate) fn clear(
    pane: &Pane,
    real: Rectangle<i32, Logical>,
    now: Duration,
    duration: Duration,
    easing: Curve,
) -> bool {
    let from = frame(pane, real, now);
    with_slot(pane, |slot| {
        let velocity = slot.and_then(|transform| transform.velocity(now));
        *slot = Some(
            Transform::new(from, Frame::real(real), now, duration, easing, true).carrying(velocity),
        );
    })
    .is_some()
}

/// Keep a pane looking where it is while the transform *around* it changes.
///
/// The answer to the one question a selection raises that a single window never
/// did: **what happens to a window that joins or leaves a group.** A group's
/// shift is applied on top of a pane's own transform, so a window sent to
/// another workspace leaves one selection and joins another, and the difference
/// between the two shifts lands on it in the space of one frame. Without this
/// it is a jump — `super+shift+2` used to slide, and grouping would have made it
/// teleport.
///
/// `by` is the displacement that has just been applied to it from outside. The
/// pane is put back that far — so this frame draws it exactly where the last
/// one did — and animates to wherever it was already headed. That is the same
/// rule [`present`] follows for a window entering a mode, which is why
/// re-entering one mid-animation is continuous: **animate from what is on
/// screen, never from what the books say.**
///
/// The destination and the release flag are preserved rather than reset, so a
/// window that was on its way somewhere under its own transform keeps going
/// there, at the speed it had ([`Transform::carrying`]).
pub(crate) fn rebase(
    pane: &Pane,
    real: Rectangle<i32, Logical>,
    by: (f64, f64),
    now: Duration,
    duration: Duration,
    easing: Curve,
) {
    with_slot(pane, |slot| {
        let (drawn, to, release) = slot.map_or_else(
            || (Frame::real(real), Frame::real(real), true),
            |transform| {
                (
                    transform.frame_at(now),
                    transform.target(),
                    transform.releases(),
                )
            },
        );
        let velocity = slot.and_then(|transform| transform.velocity(now));
        *slot = Some(
            Transform::new(
                drawn.shifted(by.0, by.1),
                to,
                now,
                duration,
                easing,
                release,
            )
            .carrying(velocity),
        );
    });
}

/// Aim a window's glide at `real`, where the window now is, when something
/// moved it out from under the glide (#438): a frame that grows under a
/// floating window makes it taller and moves its client down, and a glide
/// still aimed where it started drew the window arriving at the rectangle it
/// no longer had, then let go onto the real one, a jump at the end. The rest
/// of the way from what is drawn, in what is left of the glide, so nothing on
/// screen jumps, at the speed it had, as [`rebase`]'s does.
///
/// Only a glide that lets go on arrival, the kind a placement plays, and with
/// one timing for every channel: a mode's transform is aimed at something
/// other than where the window is, and is not this one's to move.
pub(crate) fn reaim(pane: &Pane, real: Rectangle<i32, Logical>, now: Duration) {
    with_slot(pane, |slot| {
        let Some(transform) = slot
            .as_mut()
            .filter(|transform| transform.release && transform.channels.is_none())
            .filter(|transform| !transform.finished(now))
        else {
            return;
        };
        *transform = Transform::new(
            transform.frame_at(now),
            Frame::real(real),
            now,
            transform.animation.remaining(now),
            transform.animation.curve(),
            true,
        )
        .carrying(transform.velocity(now));
    });
}

/// Carry a window's glide `by` as far as a drag has just moved the window
/// (#452): both its ends, so it is drawn as far along as it was, that much
/// further over. A window restored by a drag shrinks from its maximised
/// rectangle into the one under the pointer, and the pointer goes on moving:
/// a glide aimed where the drag first put it drew the window there, behind
/// the pointer, and let go onto where the window had got to, a jump at the
/// end. The same for a layout's or an opening's glide a drag takes the
/// window in the middle of.
///
/// Only a glide that lets go on arrival, with one timing for every channel,
/// as [`reaim`]'s: a mode's transform is aimed at something other than where
/// the window is.
/// `state::tests::real_client::client_maximize::a_maximised_window_dragged_past_the_threshold_comes_off_under_the_pointer`.
pub(crate) fn carry(pane: &Pane, by: Point<f64, Logical>) {
    with_slot(pane, |slot| {
        if let Some(transform) = slot
            .as_mut()
            .filter(|transform| transform.release && transform.channels.is_none())
        {
            transform.from = transform.from.shifted(by.x, by.y);
            transform.to = transform.to.shifted(by.x, by.y);
        }
    });
}

/// A body takes a window (`crate::bodies`): its middle as it is drawn now and
/// the speed of it, when it is on a glide that lets go on arrival. The glide
/// ends here; what it still had to grow or shrink it does about its middle.
///
/// `None` for one that is nowhere but where it lives, and for one coming in,
/// going out or presented somewhere, which goes on with that.
/// `tests::a_body_takes_a_gliding_window_over_at_its_speed`.
pub(crate) fn taken_over(
    pane: &Pane,
    real: Rectangle<i32, Logical>,
    now: Duration,
) -> Option<((f64, f64), (f64, f64))> {
    if !gliding(pane, now) {
        return None;
    }
    with_slot(pane, |slot| {
        let transform = (*slot)?;
        let drawn = transform.frame_at(now);
        let rate = transform.velocity(now).unwrap_or_default();
        let (w, h) = (drawn.rect.size.w, drawn.rect.size.h);
        let middle = (drawn.rect.loc.x + w / 2.0, drawn.rect.loc.y + h / 2.0);
        let speed = (rate[0] + rate[2] / 2.0, rate[1] + rate[3] / 2.0);
        let size = real.size.to_f64();
        *slot = ((w - size.w).abs() > 0.5 || (h - size.h).abs() > 0.5).then(|| {
            // About the middle of where it lives, which the body moves from
            // the next pass on and this goes with ([`carry`]).
            let about = real.to_f64();
            let start = Frame {
                rect: logical(
                    (
                        about.loc.x + (size.w - w) / 2.0,
                        about.loc.y + (size.h - h) / 2.0,
                    ),
                    (w, h),
                ),
                ..drawn
            };
            Transform::new(
                start,
                Frame::real(real),
                now,
                transform.animation.remaining(now),
                transform.animation.curve(),
                true,
            )
        });
        Some((middle, speed))
    })
    .flatten()
}

/// A body lets a window go (`crate::bodies`): a glide from where it is drawn,
/// `by` off where it lives, back there, at the speed it had. What places it
/// next takes the glide over as it does any other. One that is coming in,
/// going out or presented somewhere goes on with that.
pub(crate) fn handed(
    pane: &Pane,
    real: Rectangle<i32, Logical>,
    by: (f64, f64),
    (dx, dy): (f64, f64),
    motion: solium_animation::AnimationSpec,
    now: Duration,
) {
    with_slot(pane, |slot| {
        if slot.is_some() {
            return;
        }
        let mut velocity = [0.0; RATE_FIELDS];
        velocity[0] = dx;
        velocity[1] = dy;
        *slot = Some(
            Transform::new(
                Frame::real(real).shifted(by.0, by.1),
                Frame::real(real),
                now,
                motion.duration,
                motion.easing,
                true,
            )
            .carrying(Some(velocity)),
        );
    });
}

/// The frame to draw this window in. Real geometry when nothing is animating.
pub(crate) fn frame(pane: &Pane, real: Rectangle<i32, Logical>, now: Duration) -> Frame {
    with_slot(pane, |slot| {
        slot.map_or_else(|| Frame::real(real), |transform| transform.frame_at(now))
    })
    .unwrap_or_else(|| Frame::real(real))
}

/// The rectangles a pane's transform runs from and to, while it has one.
///
/// What a glide's stationary edges are read from (#233,
/// `resizing::pins`): the layout's `move_pane` starts a glide at the frame on
/// screen and aims it at the new tile, so the two ends say which edges the
/// layout pinned. `None` for a pane at rest, which has no edge moving.
/// `state::tests::real_client::a_glide_that_shrinks_a_window_draws_its_answer_at_its_own_size`.
pub(crate) fn course(pane: &Pane) -> Option<(Rectangle<f64, Logical>, Rectangle<f64, Logical>)> {
    with_slot(pane, |slot| {
        slot.map(|transform| (transform.from.rect, transform.to.rect))
    })
    .flatten()
}

/// The rectangles the transform [`settle`] last retired ran from and to, for
/// `within` after the pass it landed on.
///
/// What a glide's stationary edges are still read from once it has landed
/// (#233): a client slower than the glide has not drawn at the new rectangle
/// yet, and its picture has to stay against the edge it stood against through
/// the glide, or it jumps to the corner the moment the transform is retired.
/// `within` is `resize.patience`, the time a drag's picture is held past its
/// release. A transform that is still running is [`course`]'s.
/// `state::tests::real_client::a_glide_that_lands_before_its_client_answers_keeps_its_picture_where_it_was`.
pub(crate) fn landed_course(
    pane: &Pane,
    now: Duration,
    within: Duration,
) -> Option<(Rectangle<f64, Logical>, Rectangle<f64, Logical>)> {
    pane.drawn()
        .landed
        .get()
        .filter(|landed| now < landed.at + within)
        .map(|landed| (landed.from, landed.to))
}

/// Retire finished transforms. Returns whether this window is still animating.
///
/// A releasing transform is dropped when it lands, and so is a held one that
/// lands on the pane's own rest frame: holding it would hold nothing and cost
/// a capture a frame for good (#140, §6.5 C3).
/// `tests::a_held_transform_that_lands_on_the_panes_own_frame_is_released`,
/// `tests::a_held_transform_away_from_rest_is_kept`.
pub(crate) fn settle(pane: &Pane, real: Rectangle<i32, Logical>, now: Duration) -> bool {
    with_slot(pane, |slot| {
        let Some(transform) = *slot else {
            return false;
        };
        if !transform.finished(now) {
            return true;
        }
        if transform.releases() || transform.target().is_rest_of(real) {
            *slot = None;
            pane.drawn().landed.set(Some(Landed {
                from: transform.from.rect,
                to: transform.to.rect,
                at: now,
            }));
        }
        false
    })
    .unwrap_or(false)
}

/// Stop transforming a pane now: from the next frame it is drawn as it is.
///
/// What an instant fullscreen or maximise leaves behind (#49). A transform of
/// no length would do the same one frame later, and draw its target on the
/// frame between: the new rectangle, with the client's old picture stretched
/// into it. `an_instant_change_draws_the_window_as_it_is_on_the_next_frame`.
pub(crate) fn release(pane: &Pane) {
    with_slot(pane, |slot| *slot = None);
}

/// Whether a pane is held where something presents it: a transform that is
/// not released when it lands, which is a mode's [`present`] -- the overview's
/// thumbnail -- until the mode clears it. A fullscreen or maximise glide
/// leaves such a window where the mode draws it (#49).
/// `a_window_a_mode_presents_stays_where_the_mode_draws_it`.
pub(crate) fn presented(pane: &Pane) -> bool {
    with_slot(pane, |slot| {
        slot.is_some_and(|transform| !transform.releases())
    })
    .unwrap_or(false)
}

/// The geometry effects a pane's transform still draws: its start's while
/// it is under way (a present clearing a genie draws the genie back out),
/// and its target's (held there once it lands). What a reload keeps wanted
/// (`state::tests::real_client::a_reload_that_leaves_a_presents_folder_unchanged_keeps_it`)
/// and what a pinned version is held for
/// (`state::tests::real_client::a_pinned_version_is_let_go_when_its_present_lands`).
///
/// A size change under way and a lag not settled are geometries of it too,
/// though not its transform's.
pub(crate) fn geometries(pane: &Pane, now: Duration) -> Vec<Geometry> {
    let mut drawn = of_transform(pane, now);
    drawn.extend(pane.swap().and_then(|swap| swap.geometry(now)));
    drawn.extend(pane.sway().and_then(|sway| sway.geometry((1.0, 1.0))));
    drawn
}

fn of_transform(pane: &Pane, now: Duration) -> Vec<Geometry> {
    with_slot(pane, |slot| {
        slot.map(|transform| {
            let start = (!transform.finished(now))
                .then_some(transform.from.deform)
                .flatten();
            start
                .into_iter()
                .chain(transform.to.deform)
                .map(|deform| deform.effect)
                .collect()
        })
    })
    .flatten()
    .unwrap_or_default()
}

/// Whether a pane is going out through a closing's effect, or coming in
/// through an opening's: its frames are drawn through a warp to the end.
/// `state::tests::real_client::reflow_on_close::transitions::a_client_that_goes_mid_effect_leaves_on_that_effect`.
pub(crate) fn through_effect(pane: &Pane) -> bool {
    with_slot(pane, |slot| {
        slot.is_some_and(|transform| {
            [transform.from.deform, transform.to.deform]
                .into_iter()
                .flatten()
                .any(|deform| deform.effect.plays.leaves())
        })
    })
    .unwrap_or(false)
}

/// The most room the effects a pane's transform draws it through draw in
/// past it, logical pixels.
/// `render::tests::an_effects_bleed_is_room_on_every_side`.
pub(crate) fn bleed(pane: &Pane) -> f64 {
    with_slot(pane, |slot| {
        slot.map_or(0.0, |transform| {
            [transform.from.deform, transform.to.deform]
                .into_iter()
                .flatten()
                .fold(0.0, |most: f64, deform| most.max(deform.effect.bleed))
        })
    })
    .unwrap_or(0.0)
}

/// Whether a transform on this pane is still under way: what keeps a
/// minimized window drawn while a present started on it plays out, so a genie
/// into a dock slot finishes before the window goes (#30). A transform that
/// has landed, held or not, is not playing.
/// `state::tests::real_client::reflow_on_close::minimize::a_minimized_window_is_drawn_until_its_present_lands`.
pub(crate) fn playing(pane: &Pane, now: Duration) -> bool {
    with_slot(pane, |slot| {
        slot.is_some_and(|transform| !transform.finished(now))
    })
    .unwrap_or(false)
}

/// Where a pane's transform is headed, for a test to read what a present
/// asked for.
#[cfg(test)]
pub(crate) fn target_of(pane: &Pane) -> Option<Frame> {
    with_slot(pane, |slot| slot.map(|transform| transform.target())).flatten()
}

/// Whether a pane holds a transform at all. A window at rest holds none, and
/// is drawn as a plain element, which is what lets a fullscreen game or video
/// be scanned out directly once its change has landed.
/// `a_window_glides_into_fullscreen_and_out_again`.
pub(crate) fn transformed(pane: &Pane) -> bool {
    with_slot(pane, |slot| slot.is_some()).unwrap_or(true)
}

/// Claim the first-show moment, returning whether this call won it.
///
/// The moment is the first commit that carries a buffer, not the map request:
/// before that commit the client has not been told its size, so there is no
/// geometry either to place it at or to animate to. Both happen here, once.
pub(crate) fn mark_shown(pane: &Pane) -> bool {
    !pane.drawn().shown.replace(true)
}

/// Whether [`mark_shown`] has claimed that moment for this pane: whether its
/// client has been shown at all. What the `window` rows call `shown`; see
/// `WindowInfo::shown`.
pub(crate) fn was_shown(pane: &Pane) -> bool {
    pane.drawn().shown.get()
}

/// Put a pane at `start` and animate it to where it actually lives.
///
/// The primitive behind every "appears from somewhere" animation. With a dock
/// icon's rectangle it is the icon-grows-into-a-window genie; with the window's
/// own rectangle shrunk a little it is an ordinary open; with a rectangle off
/// the edge of the screen it is something nobody has asked for yet. The
/// compositor does not decide which — see `docs/shell-boundary.md`.
///
/// `channels` times the centre, the size and the opacity apart, as
/// [`present`]'s does (#293): an icon's launch whose centre leads its size.
pub(crate) fn from(
    pane: &Pane,
    real: Rectangle<i32, Logical>,
    start: Frame,
    now: Duration,
    duration: Duration,
    easing: Curve,
    channels: Option<Channels<(Duration, Curve)>>,
) {
    with_slot(pane, |slot| {
        // Released on arrival: an opened window is an ordinary window.
        let mut transform = Transform::new(start, Frame::real(real), now, duration, easing, true);
        transform.channels = timed(channels, now);
        *slot = Some(transform);
    });
}

/// The animation a window plays when it first has something to show.
///
/// The fallback for when no script has an opinion. `lua/open.lua` normally
/// does.
pub(crate) fn open(pane: &Pane, real: Rectangle<i32, Logical>, now: Duration) {
    let target = Frame::real(real);
    with_slot(pane, |slot| {
        *slot = Some(Transform::new(
            target.scaled(0.88).with_opacity(0.0),
            target,
            now,
            Duration::from_millis(220),
            Curve::OutBack,
            true,
        ));
    });
}

/// How long a window takes to leave. The compositor waits this out before
/// telling the client to close, so the animation runs on a window that is
/// still alive and still able to paint.
pub(crate) const CLOSING: Duration = Duration::from_millis(190);

/// Animate a window out: away from the viewer, and gone.
///
/// The reverse of `open`, and deliberately not released when it lands -- the
/// window has to stay invisible for the moment between the animation ending
/// and the client acting on the close it is about to be sent, or it would
/// reappear at full size for a frame or two.
pub(crate) fn close(pane: &Pane, real: Rectangle<i32, Logical>, now: Duration) {
    let from = frame(pane, real, now);
    with_slot(pane, |slot| {
        // A window closed as it opens shrinks on from the speed it was
        // growing at, rather than stopping dead to shrink.
        let velocity = slot.and_then(|transform| transform.velocity(now));
        *slot = Some(
            Transform::new(
                from,
                from.scaled(0.86).with_opacity(0.0),
                now,
                CLOSING,
                Curve::InOutQuad,
                false,
            )
            .carrying(velocity),
        );
    });
}

/// How long an opening's or a closing's effect takes from where it is, at
/// `duration` for the whole of it: as much of it as is left to play, and no
/// less than a quarter, so one turned round near its end is not a jump.
fn left_of(duration: Duration, progress: f64) -> Duration {
    duration.mul_f64((1.0 - progress).clamp(0.25, 1.0))
}

/// Animate a window out through an effect: `through` from nothing of it to
/// all of it, where the window is drawn, its opacity its own. Held at the end,
/// as [`close`]'s is, where [`Frame::shows`] says nothing is drawn.
///
/// A window whose opening's effect is still playing plays *that* back to its
/// start instead, at the speed it had: two effects do not meet half way.
/// Answers how long it plays from now, or `None` when a present of the window
/// manager's has hold of the window's shape, and the plain fade is played.
/// `tests::a_close_mid_open_plays_the_opening_back_at_its_speed`.
pub(crate) fn close_through(
    pane: &Pane,
    real: Rectangle<i32, Logical>,
    now: Duration,
    through: Deform,
    (duration, easing): (Duration, Curve),
) -> Option<Duration> {
    let from = frame(pane, real, now);
    let under_way = from.deform.filter(|deform| !deform.effect.is_at_rest());
    let (mut target, begun) = match under_way {
        None => (through, 0.0),
        Some(deform) if deform.effect.plays.leaves() => (deform, deform.effect.progress),
        Some(_) => return None,
    };
    target.effect.progress = 1.0;
    let took = left_of(duration, begun);
    with_slot(pane, |slot| {
        let velocity = slot.and_then(|transform| transform.velocity(now));
        let to = Frame {
            deform: Some(target),
            ..from
        };
        *slot = Some(Transform::new(from, to, now, took, easing, false).carrying(velocity));
    });
    Some(took)
}

/// Bring a window in through an effect: `through` from all of it to none,
/// over the rectangle it lives in, from the first frame. Takes the place of
/// whatever the open's listeners presented, which is the plain opening
/// `effects.on.open` stands in for.
/// `state::tests::real_client::reflow_on_close::transitions::an_opening_plays_from_all_of_its_effect_to_none`.
pub(crate) fn open_through(
    pane: &Pane,
    real: Rectangle<i32, Logical>,
    now: Duration,
    mut through: Deform,
    (duration, easing): (Duration, Curve),
) {
    through.effect.progress = 1.0;
    let start = Frame {
        deform: Some(through),
        ..Frame::real(real)
    };
    from(pane, real, start, now, duration, easing, None);
}

/// How a window leaving through an effect comes back through it: in the
/// time it took to get as far as it is, or `None` for the plain fade's own.
/// `state::tests::real_client::reflow_on_close::transitions::a_refused_close_plays_its_effect_back`.
pub(crate) fn way_back(pane: &Pane, now: Duration) -> Option<(Duration, Curve)> {
    with_slot(pane, |slot| {
        let transform = (*slot)?;
        let gone = transform
            .frame_at(now)
            .deform
            .filter(|deform| deform.effect.plays.leaves())?
            .effect
            .progress;
        Some((
            left_of(transform.animation.duration(), 1.0 - gone),
            transform.animation.curve(),
        ))
    })
    .flatten()
}

/// Whether a pane is on a glide that lets go on arrival, a layout's or a
/// maximise's, and not coming in or going out.
/// `state::tests::real_client::reflow_on_close::transitions::a_gliding_window_sways_only_when_asked_to`.
pub(crate) fn gliding(pane: &Pane, now: Duration) -> bool {
    with_slot(pane, |slot| {
        slot.is_some_and(|transform| {
            transform.release
                && !transform.finished(now)
                && transform.from.deform.is_none()
                && transform.from.opacity >= 1.0
        })
    })
    .unwrap_or(false)
}

/// Aim the glide a pane's opening's effect is playing under at `real`,
/// keeping the effect where it is: what a later `present_from` of the plain
/// opening, a layout putting the window where it goes, comes to while one
/// plays. Whether one was.
/// `state::tests::real_client::reflow_on_close::transitions::a_layout_opening_a_window_elsewhere_keeps_its_effect`.
pub(crate) fn opening_elsewhere(pane: &Pane, real: Rectangle<i32, Logical>, now: Duration) -> bool {
    with_slot(pane, |slot| {
        let Some(transform) = slot.as_mut().filter(|transform| {
            transform.release
                && !transform.finished(now)
                && transform
                    .from
                    .deform
                    .is_some_and(|deform| deform.effect.plays == Plays::Open)
        }) else {
            return false;
        };
        let rest = Frame::real(real);
        transform.from = Frame {
            deform: transform.from.deform,
            ..rest
        };
        transform.to = rest;
        true
    })
    .unwrap_or(false)
}

/// Give up an opening's or a closing's effect that turned out not to run,
/// part of the way through it: the plain fade takes over from where it is.
/// Whether the pane is leaving is the caller's to say, as `leaving`; answers
/// how long the fade lasts from now, or `None` when no such effect plays.
/// `tests::an_effect_given_up_part_way_goes_on_as_the_plain_fade`.
pub(crate) fn give_up(
    pane: &Pane,
    real: Rectangle<i32, Logical>,
    now: Duration,
    leaving: bool,
) -> Option<Duration> {
    with_slot(pane, |slot| {
        let transform = (*slot)?;
        let drawn = transform.frame_at(now);
        let progress = drawn
            .deform
            .filter(|deform| deform.effect.plays.leaves())?
            .effect
            .progress
            .clamp(0.0, 1.0);
        // As far gone as the effect was: what of the window it would show.
        #[expect(clippy::cast_possible_truncation, reason = "an opacity")]
        let here = Frame {
            deform: None,
            opacity: drawn.opacity * (1.0 - progress) as f32,
            ..drawn
        };
        let (to, held, left) = if leaving {
            (
                here.scaled(0.86).with_opacity(0.0),
                true,
                CLOSING.mul_f64(1.0 - progress),
            )
        } else {
            (Frame::real(real), false, CLOSING.mul_f64(progress))
        };
        *slot = Some(Transform::new(here, to, now, left, Curve::InOutQuad, !held));
        Some(left)
    })
    .flatten()
}

/// Map a point in drawn space into a window's own coordinates.
///
/// The inverse of the transform, and the reason hit-testing keeps working in a
/// mode: a thumbnail must be clickable where it is drawn, and the client must
/// still receive coordinates in its own scale.
pub(crate) fn to_window_space(
    frame: Frame,
    real: Rectangle<i32, Logical>,
    point: Point<f64, Logical>,
) -> Point<f64, Logical> {
    let scale_x = if frame.rect.size.w == 0.0 {
        1.0
    } else {
        f64::from(real.size.w) / frame.rect.size.w
    };
    let scale_y = if frame.rect.size.h == 0.0 {
        1.0
    } else {
        f64::from(real.size.h) / frame.rect.size.h
    };
    Point::from((
        (point.x - frame.rect.loc.x) * scale_x + f64::from(real.loc.x),
        (point.y - frame.rect.loc.y) * scale_y + f64::from(real.loc.y),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pane at rest in its own rectangle.
    fn standing() -> (Pane, Rectangle<i32, Logical>) {
        let real = Rectangle::new((100, 100).into(), (400, 300).into());
        let pane = Pane::loading(
            "kitty",
            None,
            real,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );
        (pane, real)
    }

    /// A deform a transition plays, `progress` of the way.
    fn playing_through(plays: Plays, progress: f64) -> Deform {
        Deform {
            effect: Geometry {
                plays,
                progress,
                ..Geometry::for_test(crate::effect::settings::PresentFailed::Flat)
            },
            anchor: Anchor::Own,
        }
    }

    /// **A window at the far end of its closing's effect shows nothing**, and
    /// so takes no click and costs no capture, where a present's genie held
    /// in its target does; a step before it, it shows.
    #[test]
    fn a_window_at_the_far_end_of_its_closing_shows_nothing() {
        let real = Rectangle::new((0, 0).into(), (400, 300).into());
        let drawn = |plays, progress| Frame {
            deform: Some(playing_through(plays, progress)),
            ..Frame::real(real)
        };
        assert!(drawn(Plays::Close, 0.99).shows());
        assert!(!drawn(Plays::Close, 1.0).shows());
        assert!(!drawn(Plays::Close, 1.0).covers((200.0, 150.0).into()));
        assert!(!drawn(Plays::Open, 1.0).shows());
        assert!(drawn(Plays::Present, 1.0).shows());
    }

    /// **A close that catches a window opening plays the opening back, at the
    /// speed it had**: the opening's effect and not the closing's, from where
    /// it was, still opening for an instant before it turns.
    #[test]
    fn a_close_mid_open_plays_the_opening_back_at_its_speed() {
        let (pane, real) = standing();
        let ms = Duration::from_millis;
        open_through(
            &pane,
            real,
            ms(0),
            playing_through(Plays::Open, 1.0),
            (ms(400), Curve::Linear),
        );
        let progress = |at| {
            frame(&pane, real, at)
                .deform
                .map_or(0.0, |deform| deform.effect.progress)
        };
        let caught = progress(ms(200));
        assert!((caught - 0.5).abs() < 1e-6, "{caught}");
        let took = close_through(
            &pane,
            real,
            ms(200),
            playing_through(Plays::Close, 0.0),
            (ms(400), Curve::InOutQuad),
        );
        assert_eq!(took, Some(ms(200)), "half of it is left");
        let drawn = frame(&pane, real, ms(200)).deform.expect("a deform");
        assert_eq!(drawn.effect.plays, Plays::Open, "the one that was playing");
        assert!((drawn.effect.progress - caught).abs() < 1e-6, "no jump");
        assert!(
            progress(ms(204)) < caught,
            "it turns, and does not stop dead"
        );
        assert!(!frame(&pane, real, ms(900)).shows(), "and lands gone");
    }

    /// **An effect given up part of the way goes on as the plain fade**, as
    /// far gone as the effect had got, and lands where the fade does.
    #[test]
    fn an_effect_given_up_part_way_goes_on_as_the_plain_fade() {
        let (pane, real) = standing();
        let ms = Duration::from_millis;
        assert_eq!(give_up(&pane, real, ms(0), true), None, "nothing plays");
        close_through(
            &pane,
            real,
            ms(0),
            playing_through(Plays::Close, 0.0),
            (ms(400), Curve::Linear),
        );
        let left = give_up(&pane, real, ms(100), true).expect("given up");
        assert_eq!(left, CLOSING.mul_f64(0.75));
        let now = frame(&pane, real, ms(100));
        assert!(now.deform.is_none());
        assert!((now.opacity - 0.75).abs() < 1e-3, "{}", now.opacity);
        assert!(!frame(&pane, real, ms(100) + left).shows());
    }

    /// **A clock at a quarter moves a quarter as far, and does not jump**
    /// (#501): setting a rate leaves `now` where it was, and from then on a
    /// second of real time is a quarter of a second on the clock.
    #[test]
    fn a_clock_at_a_quarter_moves_a_quarter_as_far_and_does_not_jump() {
        let mut clock = Clock::new();
        clock.advance(Duration::from_secs(10));
        let before = clock.now();
        clock.set_rate(0.25);
        let after = clock.now();
        assert!(
            after >= before && after - before < Duration::from_millis(50),
            "setting the rate moved the clock from {before:?} to {after:?}"
        );
        clock.advance(Duration::from_secs(4));
        let moved = clock.now() - after;
        assert!(
            moved >= Duration::from_secs(1) && moved < Duration::from_millis(1050),
            "four real seconds at a quarter moved the clock {moved:?}"
        );
    }

    #[test]
    fn the_clock_advances_without_being_asked() {
        // It was a sample, refreshed once per *drawn* frame. Drawing waits for
        // something to have changed, so on a still screen no frame is drawn and
        // the sample freezes for as long as the screen is left alone. An
        // animation started against a frozen clock begins minutes in the past
        // and is already finished the first time anything evaluates it: the
        // window arrives at its destination with no animation at all.
        //
        // Which made it look intermittent -- it worked if you had been doing
        // something, and did nothing if you had not.
        let clock = Clock::new();
        let first = clock.now();
        std::thread::sleep(Duration::from_millis(2));
        assert!(
            clock.now() > first,
            "the clock must advance on its own, or an animation started \
             between two frames begins at the wrong instant"
        );
    }

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    /// A 400x300 window at `x`.
    fn window_at(x: i32) -> Frame {
        Frame::real(rect(x, 100, 400, 300))
    }

    /// How fast `transform` draws its window moving right at `now`, in pixels
    /// a second, from what it draws over the half millisecond after.
    fn going(transform: &Transform<Frame>, now: Duration) -> f64 {
        let after = now + Duration::from_micros(500);
        (transform.frame_at(after).rect.loc.x - transform.frame_at(now).rect.loc.x) / 0.0005
    }

    /// The spring the shipped desktop travels on (`default-config/motion.lua`).
    fn travel() -> Curve {
        Curve::Spring(solium_animation::Spring {
            stiffness: 600.0,
            damping: 49.0,
            epsilon: 0.0003,
            ..solium_animation::Spring::default()
        })
    }

    /// A glide from 0 to 1000 on `curve`, `millis` in: as drawn there, and
    /// as fast as it is moving.
    fn under_way(curve: Curve, millis: u64) -> (Frame, Option<Rate>, f64) {
        let glide = Transform::new(window_at(0), window_at(1000), ms(0), ms(300), curve, true);
        let velocity = glide.velocity(ms(millis));
        let speed = velocity.map_or(0.0, |rate| rate[0]);
        (glide.frame_at(ms(millis)), velocity, speed)
    }

    /// **An interrupted spring keeps its speed.** 60 ms into a glide on the
    /// travel spring the window is moving at its fastest. Sent on further, a
    /// new spring restarted from rest stopped it dead and set off again: a
    /// stall in the middle of a slide, every time a key was pressed twice.
    /// Carried, it leaves at the speed it had, from exactly where it was.
    #[test]
    fn an_interrupted_spring_keeps_its_speed() {
        let (drawn, velocity, speed) = under_way(travel(), 60);
        let restarted = Transform::new(drawn, window_at(1500), ms(60), ms(0), travel(), true);
        let carried = restarted.carrying(velocity);

        assert!(speed > 5000.0, "the glide was moving at only {speed} px/s");
        let stalled = going(&restarted, ms(60));
        assert!(
            stalled < 0.2 * speed,
            "a restart from rest should stall, or this proves nothing: {stalled} px/s"
        );
        let carried_on = going(&carried, ms(60));
        assert!(
            (carried_on - speed).abs() < 0.02 * speed,
            "carried, it left at {carried_on} px/s, from {speed}"
        );
        assert_eq!(
            carried.frame_at(ms(60)),
            drawn,
            "carried, it started somewhere else"
        );
        assert!(
            (carried.frame_at(ms(1500)).rect.loc.x - 1500.0).abs() < 1e-9,
            "it did not land on its target"
        );
    }

    /// **A spring sent back turns, rather than reversing in a frame,** and
    /// arrives where it is sent, at rest, without passing it.
    #[test]
    fn a_glide_sent_back_turns_and_lands_at_rest() {
        let (drawn, velocity, speed) = under_way(travel(), 60);
        let back =
            Transform::new(drawn, window_at(0), ms(60), ms(0), travel(), true).carrying(velocity);

        assert!(going(&back, ms(60)) > 0.95 * speed, "it reversed at once");
        assert!(
            back.frame_at(ms(70)).rect.loc.x > drawn.rect.loc.x,
            "10 ms after being sent back it had not carried on at all"
        );
        let mut millis = 60;
        while !back.finished(ms(millis)) {
            let x = back.frame_at(ms(millis)).rect.loc.x;
            assert!(x >= -0.001, "at {millis} ms it was past its target, at {x}");
            millis += 5;
            assert!(millis < 2000, "it never finished");
        }
        assert!(back.frame_at(ms(millis)).rect.loc.x.abs() < 1e-9);
        let landing = back
            .velocity(ms(millis.saturating_sub(10)))
            .map_or(0.0, |rate| rate[0]);
        assert!(
            landing.abs() < 0.01 * speed,
            "10 ms before it landed it was still at {landing} px/s"
        );
    }

    /// **A curve that kicks reverses slower than it would from rest.** Half
    /// way through an `outCubic` glide, moving at 2500 px/s, sent back: a
    /// fresh `outCubic` leaves at 8750 px/s the other way; carried, the speed
    /// it had is taken off that, so it turns at 6250.
    #[test]
    fn a_kicking_curve_sent_back_turns_slower() {
        let (drawn, velocity, speed) = under_way(Curve::OutCubic, 150);
        let fresh = Transform::new(drawn, window_at(0), ms(150), ms(300), Curve::OutCubic, true);
        let carried = fresh.carrying(velocity);
        let (kick, turned) = (going(&fresh, ms(150)), going(&carried, ms(150)));
        assert!(
            (speed - 2500.0).abs() < 25.0,
            "the glide was moving at {speed} px/s"
        );
        assert!(
            (turned - (kick + speed)).abs() < 0.02 * kick.abs(),
            "fresh it turned at {kick} px/s, carried at {turned}, having had {speed}"
        );
        assert!((carried.frame_at(ms(450)).rect.loc.x).abs() < 1e-9);
    }

    /// **A start from rest is what it always was.** Nothing to carry, or a
    /// speed too small to see, leaves a transform exactly as it was made.
    #[test]
    fn a_start_from_rest_is_what_it_was() {
        let plain = Transform::new(
            window_at(0),
            window_at(500),
            ms(0),
            ms(240),
            Curve::OutCubic,
            true,
        );
        let none = plain.carrying(None);
        let still = plain.carrying(Some([0.0; RATE_FIELDS]));
        for millis in [0, 30, 120, 239, 240] {
            assert_eq!(none.frame_at(ms(millis)), plain.frame_at(ms(millis)));
            assert_eq!(still.frame_at(ms(millis)), plain.frame_at(ms(millis)));
        }
        assert!(
            plain.velocity(ms(240)).is_none(),
            "a landed transform still had a speed"
        );
    }

    /// **The speed a transform reads is the speed it draws,** its own
    /// property timings included: a present whose centre moves on a slower
    /// curve than the rest is as fast as its centre moves.
    #[test]
    fn a_transforms_speed_is_what_it_draws() {
        let mut timed = Transform::new(
            window_at(0),
            window_at(800),
            ms(0),
            ms(200),
            Curve::OutCubic,
            true,
        );
        let slow = Animation::new(ms(0), ms(400), Curve::Linear);
        let rest = Animation::new(ms(0), ms(200), Curve::OutCubic);
        timed.channels = Some(Channels {
            x: slow,
            y: rest,
            size: rest,
            opacity: rest,
            client_opacity: rest,
        });
        let speed = timed.velocity(ms(100)).map_or(0.0, |rate| rate[0]);
        assert!(
            (speed - 2000.0).abs() < 1.0,
            "a linear 800 px in 400 ms read {speed} px/s"
        );
    }
    /// **An overshooting shrink never draws a negative size (#282).** A
    /// spring carrying a fast swipe's velocity takes progress past 1, and
    /// past 0 on the way back; blended there, a window shrinking to a card
    /// had a negative width, which Smithay panicked on.
    #[test]
    fn an_overshooting_shrink_never_draws_a_negative_size() {
        let from = Frame::real(rect(0, 0, 800, 600));
        let to = Frame::real(rect(300, 400, 100, 120));
        for progress in [-0.6, -0.3, 1.2, 1.3, 2.0, f64::NAN] {
            let size = from.blend(to, progress).rect.size;
            assert!(
                size.w >= 0.0 && size.h >= 0.0,
                "at progress {progress}: {size:?}"
            );
        }
        assert_eq!(
            logical((0.0, 0.0), (-18.0, 13.2)).size,
            (0.0, 13.2).into(),
            "the size in the panic, drawn at zero width"
        );
        assert_eq!(
            from.blend(to, 0.5).rect.size,
            (450.0, 360.0).into(),
            "and a size inside the animation is untouched"
        );
    }

    #[test]
    fn a_transform_starts_where_it_was_and_lands_on_its_target() {
        let from = Frame::real(rect(0, 0, 100, 100));
        let to = Frame::real(rect(500, 400, 50, 50));
        let transform = Transform::new(
            from,
            to,
            Duration::from_millis(1000),
            Duration::from_millis(200),
            Curve::OutCubic,
            false,
        );

        assert_eq!(transform.at(Duration::from_millis(1000)), from);
        assert_eq!(transform.at(Duration::from_millis(1200)), to);
        // Past the end it stays landed rather than overshooting off-screen.
        assert_eq!(transform.at(Duration::from_millis(5000)), to);
        assert!(transform.finished(Duration::from_millis(1200)));
        assert!(!transform.finished(Duration::from_millis(1100)));
    }

    #[test]
    fn a_zero_length_transform_is_immediately_at_its_target() {
        let to = Frame::real(rect(10, 10, 20, 20));
        let transform = Transform::new(
            Frame::real(rect(0, 0, 100, 100)),
            to,
            Duration::from_millis(500),
            Duration::ZERO,
            Curve::OutCubic,
            false,
        );
        assert_eq!(transform.at(Duration::from_millis(500)), to);
    }

    #[test]
    fn scaling_is_about_the_centre() {
        let frame = Frame::real(rect(0, 0, 100, 100)).scaled(0.5);
        assert_eq!(frame.rect.loc.x, 25.0);
        assert_eq!(frame.rect.loc.y, 25.0);
        assert_eq!(frame.rect.size.w, 50.0);
    }

    /// The identity frame is the one every undecorated, unanimated window on
    /// the machine gets, so its defaults are the whole of the cheap path.
    #[test]
    fn the_identity_frame_is_centred_and_at_depth_zero() {
        let frame = Frame::real(rect(10, 20, 300, 200));
        assert!(
            (frame.z - 0.0).abs() < f32::EPSILON,
            "depth zero, so nothing sorts"
        );
        assert!((frame.pivot.0 - 0.5).abs() < f32::EPSILON);
        assert!(
            (frame.pivot.1 - 0.5).abs() < f32::EPSILON,
            "the centre, as `matrix`'s doc has always said"
        );
    }

    /// `scaled` is what "smaller, in place" means and is used by the open
    /// animation and by peek. It must carry both new fields through, because a
    /// frame that loses its pivot mid-animation turns about a different point
    /// for one frame and jumps.
    ///
    /// The rect and the pivot are both asymmetric, so a `scaled` that read the
    /// two components the wrong way round fails here rather than passing on a
    /// square.
    #[test]
    fn scaling_a_frame_keeps_its_depth_and_its_pivot() {
        let mut frame = Frame::real(rect(10, 20, 300, 200));
        frame.z = 3.0;
        frame.pivot = (0.0, 1.0);
        let smaller = frame.scaled(0.5);
        assert!((smaller.z - 3.0).abs() < f32::EPSILON);
        assert_eq!(smaller.pivot, (0.0, 1.0));
    }

    /// **A blend has its destination's depth and pivot from the first frame.**
    /// These two *select* rather than *measure*, so they take the destination
    /// and hold it instead of sweeping — the rule `Deform::mix` already
    /// applies to its anchor, and the one [`Blend`] now states.
    ///
    /// A depth is a sort key over a painter's-algorithm list, not a coordinate
    /// in a depth buffer, so there is no smooth crossing to be had: two windows
    /// swap which is drawn over the other in one frame whatever the number does
    /// in between. Swept, a window raised from 0.0 past a neighbour at 3.0 is
    /// drawn *behind* that neighbour for the first 60% of its own raise, which
    /// is the opposite of what raising it means.
    ///
    /// Every value is distinct and both pivots are asymmetric, so taking
    /// `self`'s, sweeping between them, and reading `.0` and `.1` the wrong way
    /// round all fail here. `0.0` is the sample that discriminates; `0.3` and
    /// `1.0` only confirm the value is held for the whole animation rather than
    /// at its ends.
    #[test]
    fn a_blend_has_its_destinations_depth_and_pivot_from_the_first_frame() {
        let mut from = Frame::real(rect(10, 20, 300, 200));
        from.z = 2.0;
        from.pivot = (0.0, 1.0);
        let mut to = Frame::real(rect(10, 20, 300, 200));
        to.z = 9.0;
        to.pivot = (0.25, 0.75);

        for progress in [0.0, 0.3, 1.0] {
            let blended = from.blend(to, progress);
            assert!(
                (blended.z - 9.0).abs() < f32::EPSILON,
                "at {progress}: the depth it was aimed at, not one frame behind"
            );
            assert_eq!(
                blended.pivot,
                (0.25, 0.75),
                "at {progress}: the pivot it was aimed at, not one frame behind"
            );
        }
    }

    #[test]
    fn hit_testing_inverts_the_transform() {
        let real = rect(0, 0, 400, 300);
        // Drawn at half size, offset to the right.
        let drawn = Frame {
            rect: logical((500.0, 100.0), (200.0, 150.0)),
            opacity: 1.0,
            client_opacity: 1.0,
            matrix: Mat4::IDENTITY,
            deform: None,
            z: 0.0,
            pivot: (0.5, 0.5),
            zoom: (0.5, 0.5),
        };
        // The centre of the thumbnail is the centre of the window.
        let mapped = to_window_space(drawn, real, Point::from((600.0, 175.0)));
        assert!((mapped.x - 200.0).abs() < 1e-6, "got {}", mapped.x);
        assert!((mapped.y - 150.0).abs() < 1e-6, "got {}", mapped.y);
    }

    /// The rectangle a frame is a picture of: its drawn size undone by its
    /// zoom. See [`Frame::zoom`].
    fn pictured(frame: Frame) -> (f64, f64) {
        (
            frame.rect.size.w / frame.zoom.0,
            frame.rect.size.h / frame.zoom.1,
        )
    }

    /// **#133: a glide is drawn as the window on its way, not as its new tile
    /// zoomed.**
    ///
    /// `Solium::move_pane` starts every placement with `from`, from
    /// `Frame::real` of the rectangle the pane had to `Frame::real` of the one
    /// it has now. Every rectangle in between is a rectangle the window is
    /// passing through at its own size, so the zoom stays 1.0 on both axes
    /// the whole way -- including along an axis the glide does not change,
    /// and on a glide that changes the two axes by different amounts, which is
    /// the sibling a new window squeezes sideways. Reading such a frame as a
    /// scale of the destination is what drew the first frame of a sweep that
    /// halved a window at 2x.
    #[test]
    fn a_glide_is_drawn_as_the_window_on_its_way() {
        let was = rect(0, 0, 1900, 1000);
        let tile = rect(0, 0, 950, 1000);
        let pane = crate::pane::Pane::loading(
            "kitty",
            None,
            tile,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );
        let start = Duration::from_millis(100);
        from(
            &pane,
            tile,
            Frame::real(was),
            start,
            Duration::from_millis(240),
            Curve::OutCubic,
            None,
        );

        for at in [0, 30, 120, 240] {
            let drawn = frame(&pane, tile, start + Duration::from_millis(at));
            assert_eq!(
                drawn.zoom,
                (1.0, 1.0),
                "at {at}ms the glide is drawn at {:?}, which is a rectangle the \
                 window has on its way, at its own size",
                drawn.rect
            );
        }
        assert!(
            frame(&pane, tile, start + Duration::from_millis(30))
                .rect
                .size
                .w
                > 1000.0,
            "and the frame this test reads is really part of the way between \
             the two, or a zoom of 1.0 proves nothing"
        );
    }

    /// **And an open is a picture of the window it opens, at every frame.**
    ///
    /// The other side of the same field. `open` starts the window at 0.88 of
    /// its size and grows it to 1.0; `from` with a rectangle a script shrank
    /// is `sol.present_from`, which `open.lua` uses. Either way what is drawn
    /// is the whole window made smaller, so the rectangle it pictures is the
    /// window's own at every sample -- and the zoom is what the drawn size is
    /// over it, 0.88 on the first frame.
    #[test]
    fn an_open_pictures_the_window_it_opens_at_every_frame() {
        let real = rect(100, 50, 800, 400);
        let pane = crate::pane::Pane::loading(
            "kitty",
            None,
            real,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );
        let start = Duration::from_millis(100);
        open(&pane, real, start);

        let first = frame(&pane, real, start);
        assert!(
            (first.zoom.0 - 0.88).abs() < 1e-9 && (first.zoom.1 - 0.88).abs() < 1e-9,
            "the first frame of an open is the window at 0.88: {:?}",
            first.zoom
        );
        for at in [0, 40, 110, 220] {
            let drawn = frame(&pane, real, start + Duration::from_millis(at));
            let (w, h) = pictured(drawn);
            assert!(
                (w - 800.0).abs() < 1e-6 && (h - 400.0).abs() < 1e-6,
                "at {at}ms the open pictures {w}x{h}, which is not the window"
            );
        }

        // `sol.present_from`'s start, as `Solium::apply` builds it.
        let shrunk = logical((200.0, 100.0), (600.0, 300.0));
        let start_frame = Frame {
            rect: shrunk,
            zoom: Frame::zoom_of(shrunk, real),
            ..Frame::real(real)
        };
        from(
            &pane,
            real,
            start_frame,
            start,
            Duration::from_millis(200),
            Curve::OutCubic,
            None,
        );
        for at in [0, 50, 200] {
            let (w, h) = pictured(frame(&pane, real, start + Duration::from_millis(at)));
            assert!(
                (w - 800.0).abs() < 1e-6 && (h - 400.0).abs() < 1e-6,
                "at {at}ms a script's open pictures {w}x{h}, which is not the window"
            );
        }
    }

    /// **A window whose group changed is drawn where it was, and animates.**
    ///
    /// The other half of `group::Groups::declare`'s displacement: that says how
    /// far, this puts it back. Without it, `super+shift+2` — a shipped binding
    /// that used to slide, because `workspaces.lua` presented every window to an
    /// absolute rectangle — becomes a teleport the moment a desk is a selection,
    /// since the difference between two desks' offsets lands on the window
    /// between one frame and the next.
    #[test]
    fn a_window_that_changes_group_starts_where_it_was_drawn() {
        let real = rect(100, 200, 800, 600);
        let pane = crate::pane::Pane::loading(
            "kitty",
            None,
            real,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );

        // It was in no selection; it is now in one that is a screen to the left.
        let now = Duration::from_millis(500);
        rebase(
            &pane,
            real,
            (2560.0, 0.0),
            now,
            Duration::from_millis(300),
            Curve::Linear,
        );

        let start = frame(&pane, real, now);
        assert_eq!(
            start.rect.loc.x,
            100.0 + 2560.0,
            "its own transform has to hold it a screen to the right of where              its new desk puts it, so the sum is where it already looked"
        );
        assert_eq!(start.rect.size, real.to_f64().size, "and not resize it");
        assert_eq!(
            frame(&pane, real, Duration::from_millis(650)).rect.loc.x,
            100.0 + 1280.0,
            "half way, linearly"
        );
        assert_eq!(
            frame(&pane, real, Duration::from_millis(800)).rect,
            real.to_f64(),
            "and home, so the desk's offset is the whole of where it is drawn"
        );
        assert!(
            !settle(&pane, real, Duration::from_millis(800)),
            "and then it stops being transformed at all: a window that came              from nowhere goes back to costing nothing"
        );
        assert_eq!(
            frame(&pane, real, Duration::from_millis(900)).rect,
            real.to_f64()
        );
    }

    /// **A rebase keeps the destination a window was already heading for.**
    ///
    /// The case that would be silently lost by rebuilding the transform from
    /// real geometry: a window in a mode — an overview thumbnail, a card in a
    /// switcher — that changes desk mid-animation is still going to its slot,
    /// and only the route changes.
    #[test]
    fn a_rebase_does_not_throw_away_where_a_window_was_going() {
        let real = rect(0, 0, 400, 300);
        let pane = crate::pane::Pane::loading(
            "kitty",
            None,
            real,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );
        let slot = Frame::real(rect(1000, 40, 200, 150));
        present(
            &pane,
            real,
            slot,
            Duration::ZERO,
            Duration::from_millis(200),
            Curve::Linear,
            None,
        );

        rebase(
            &pane,
            real,
            (-500.0, 0.0),
            Duration::from_millis(100),
            Duration::from_millis(200),
            Curve::Linear,
        );
        assert_eq!(
            frame(&pane, real, Duration::from_millis(100)).rect.loc.x,
            500.0 - 500.0,
            "half way to the slot, held 500 to the left of it"
        );
        assert_eq!(
            frame(&pane, real, Duration::from_millis(300)).rect,
            slot.rect,
            "and it still arrives at the slot the mode chose"
        );
    }

    /// **A blend keeps the destination's anchor from the first frame.**
    ///
    /// The shape's parameters are `crates/effects`' business and it has its own
    /// tests for them. What is this file's is the anchor, and what it must not
    /// do is interpolate: half way between two dock icons is a place neither of
    /// them is, and aiming at it would put back the stale-rectangle problem
    /// that naming an identity exists to remove. Animating *out* of one and
    /// into another is two transforms, which a script can already write.
    #[test]
    fn an_anchor_does_not_blend_halfway() {
        let genie = |progress: f64, pane: u64| Deform {
            effect: Geometry {
                progress,
                ..Geometry::for_test(crate::effect::settings::PresentFailed::Flat)
            },
            anchor: Anchor::Pane(pane),
        };

        for progress in [0.0, 0.5, 1.0] {
            let blended = Deform::blend(Some(genie(1.0, 3)), Some(genie(1.0, 7)), progress);
            assert_eq!(
                blended.map(|deform| deform.anchor),
                Some(Anchor::Pane(7)),
                "at {progress} the anchor was not the destination's"
            );
        }

        // Clearing one still animates back out of it, at the anchor it had:
        // there is no destination to take one from.
        let clearing = Deform::blend(Some(genie(1.0, 3)), None, 0.5);
        assert_eq!(clearing.map(|deform| deform.anchor), Some(Anchor::Pane(3)));
        assert_eq!(
            clearing.map(|deform| deform.effect.progress),
            Some(0.5),
            "half way back to rest"
        );
    }

    /// **Another effect's params do not blend**: a geometry interrupted by
    /// another effect with as many params takes the destination's params
    /// whole, and only the same effect's lerp.
    #[test]
    fn another_effects_params_are_the_destinations_not_a_blend() {
        use crate::effect::geometry::Params;
        let geometry = |effect: u32, value: f32| Geometry {
            effect: crate::effect::host::EffectId::for_test(effect),
            params: Params::pack(&[value], 8).expect("one number"),
            pixels: Params::pack(&[value * 2.0], 8).expect("one number"),
            ..Geometry::for_test(crate::effect::settings::PresentFailed::Flat)
        };
        let other = geometry(1, 1.0).mix(geometry(2, 3.0), 0.25);
        assert_eq!(
            (other.params, other.pixels),
            (geometry(2, 3.0).params, geometry(2, 3.0).pixels),
            "another effect's params were lerped"
        );
        let same = geometry(1, 1.0).mix(geometry(1, 3.0), 0.25);
        assert_eq!(
            (same.params, same.pixels),
            (geometry(1, 1.5).params, geometry(1, 1.5).pixels),
            "the same effect's params did not lerp"
        );
    }

    /// **A held transform that lands on the pane's own frame is released**, so
    /// the pane is drawn where the layout puts it next, and costs nothing.
    #[test]
    fn a_held_transform_that_lands_on_the_panes_own_frame_is_released() {
        let real = rect(100, 100, 400, 300);
        let pane = crate::pane::Pane::loading(
            "kitty",
            None,
            real,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );
        present(
            &pane,
            real,
            Frame::real(real),
            Duration::ZERO,
            Duration::from_millis(100),
            Curve::OutCubic,
            None,
        );
        assert!(!settle(&pane, real, Duration::from_millis(200)), "landed");
        let moved = rect(600, 100, 400, 300);
        assert_eq!(
            frame(&pane, moved, Duration::from_millis(300)),
            Frame::real(moved),
            "still held at the old frame"
        );
    }

    /// The guard: a held transform away from rest is kept.
    #[test]
    fn a_held_transform_away_from_rest_is_kept() {
        let real = rect(100, 100, 400, 300);
        let pane = crate::pane::Pane::loading(
            "kitty",
            None,
            real,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );
        let dimmed = Frame::real(real).with_opacity(0.5);
        present(
            &pane,
            real,
            dimmed,
            Duration::ZERO,
            Duration::from_millis(100),
            Curve::OutCubic,
            None,
        );
        assert!(!settle(&pane, real, Duration::from_millis(200)));
        assert_eq!(
            frame(&pane, rect(600, 100, 400, 300), Duration::from_millis(300)),
            dimmed
        );
    }

    /// **Every property at one progress is the plain blend** (#293): the
    /// centre blended rather than the corner draws the same rectangle when
    /// the centre and the size go together, so a present with every motion
    /// alike draws what one with none did.
    #[test]
    fn a_frame_with_every_property_at_one_progress_is_the_plain_blend() {
        let from = Frame::real(rect(0, 0, 1600, 900));
        let to = Frame::real(rect(700, 300, 60, 60)).with_opacity(0.0);
        for progress in [0.0, 0.25, 0.5, 0.8, 1.0] {
            let plain = from.blend(to, progress);
            let split = from.blend_channels(
                to,
                Progress {
                    x: progress,
                    y: progress,
                    size: progress,
                    opacity: progress,
                    client_opacity: progress,
                    rest: progress,
                },
            );
            let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
            assert!(
                close(plain.rect.loc.x, split.rect.loc.x)
                    && close(plain.rect.loc.y, split.rect.loc.y)
                    && close(plain.rect.size.w, split.rect.size.w)
                    && close(plain.rect.size.h, split.rect.size.h)
                    && plain.opacity == split.opacity
                    && plain.client_opacity == split.client_opacity
                    && close(plain.zoom.0, split.zoom.0),
                "at {progress}: {plain:?} against {split:?}"
            );
        }
    }

    /// **Each property reaches its end on its own timing, and the present is
    /// done only when the last one is** (#293): the centre lands at 50 ms,
    /// the size at 100 ms, and the window stays drawn, fading, until its
    /// opacity lands at 400 ms -- the iPad's close, which is all window until
    /// late and all icon at the end.
    #[test]
    fn each_property_of_a_present_lands_on_its_own_timing() {
        let real = rect(0, 0, 1600, 900);
        let pane = crate::pane::Pane::loading(
            "kitty",
            None,
            real,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );
        let icon = Frame::real(rect(700, 300, 60, 60)).with_opacity(0.0);
        let linear = |ms| (Duration::from_millis(ms), Curve::Linear);
        present(
            &pane,
            real,
            icon,
            Duration::ZERO,
            Duration::from_millis(100),
            Curve::Linear,
            Some(Channels {
                x: linear(50),
                y: linear(50),
                size: linear(100),
                opacity: linear(400),
                client_opacity: linear(100),
            }),
        );
        let at = |ms| frame(&pane, real, Duration::from_millis(ms));
        let centre = |frame: Frame| {
            (
                frame.rect.loc.x + frame.rect.size.w / 2.0,
                frame.rect.loc.y + frame.rect.size.h / 2.0,
            )
        };
        let half = at(50);
        assert_eq!(centre(half), (730.0, 330.0), "the centre is there at 50 ms");
        assert_eq!(
            (half.rect.size.w, half.rect.size.h),
            (830.0, 480.0),
            "the size half way"
        );
        let landed = at(100);
        assert_eq!(
            (landed.rect.size.w, landed.rect.size.h, landed.opacity),
            (60.0, 60.0, 0.75),
            "the size is there at 100 ms, and the window still three quarters drawn"
        );
        assert!(
            settle(&pane, real, Duration::from_millis(100)),
            "still going"
        );
        assert!(
            settle(&pane, real, Duration::from_millis(399)),
            "still going"
        );
        assert!(!settle(&pane, real, Duration::from_millis(400)), "done");
        assert_eq!(at(400), icon);
    }

    /// **A frame at rest draws its client opaque** (#296), and a frame whose
    /// client is faded is not at rest, so a present that fades only the
    /// client is held where it lands rather than released.
    #[test]
    fn a_frame_at_rest_draws_its_client_opaque() {
        let real = rect(10, 20, 300, 200);
        let rest = Frame::real(real);
        assert!((rest.client_opacity - 1.0).abs() < f32::EPSILON);
        assert!(rest.is_rest_of(real));
        assert!(
            !rest.with_client_opacity(0.5).is_rest_of(real),
            "a faded client is not the pane at rest"
        );
        assert!(
            rest.with_client_opacity(0.0).shows(),
            "and the pane still shows: its layers are drawn"
        );
    }

    /// **The client's opacity blends on its own channel** (#296): apart from
    /// the pane's, in a plain blend as in a split one.
    #[test]
    fn client_opacity_blends_on_its_own_channel() {
        let real = rect(0, 0, 400, 300);
        let from = Frame::real(real);
        let to = Frame::real(real).with_client_opacity(0.0);
        let plain = from.blend(to, 0.25);
        assert!((plain.client_opacity - 0.75).abs() < 1e-6);
        assert!(
            (plain.opacity - 1.0).abs() < f32::EPSILON,
            "the pane's stays"
        );
        let split = from.with_opacity(0.0).blend_channels(
            to,
            Progress {
                x: 0.0,
                y: 0.0,
                size: 0.0,
                opacity: 0.5,
                client_opacity: 0.25,
                rest: 0.0,
            },
        );
        assert!(
            (split.client_opacity - 0.75).abs() < 1e-6,
            "on its own progress: {}",
            split.client_opacity
        );
        assert!(
            (split.opacity - 0.5).abs() < 1e-6,
            "and the pane's on its own"
        );
    }

    /// **A present is done only when its client's opacity lands** (#296):
    /// the window flies home in 100 ms and its client goes on fading into
    /// the icon behind it until 300.
    #[test]
    fn a_present_whose_client_opacity_lands_last_is_done_when_it_lands() {
        let real = rect(0, 0, 1600, 900);
        let pane = crate::pane::Pane::loading(
            "kitty",
            None,
            real,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );
        let icon = Frame::real(rect(700, 300, 60, 60)).with_client_opacity(0.0);
        let linear = |ms| (Duration::from_millis(ms), Curve::Linear);
        present(
            &pane,
            real,
            icon,
            Duration::ZERO,
            Duration::from_millis(100),
            Curve::Linear,
            Some(Channels {
                x: linear(100),
                y: linear(100),
                size: linear(100),
                opacity: linear(100),
                client_opacity: linear(300),
            }),
        );
        let at = |ms| frame(&pane, real, Duration::from_millis(ms));
        let flown = at(150);
        assert_eq!(flown.rect, icon.rect, "home at 100 ms");
        assert!(
            (flown.client_opacity - 0.5).abs() < 1e-6,
            "its client half faded at 150: {}",
            flown.client_opacity
        );
        assert!(
            settle(&pane, real, Duration::from_millis(299)),
            "still going"
        );
        assert!(!settle(&pane, real, Duration::from_millis(300)), "done");
        assert_eq!(at(300), icon);
    }

    /// A body takes a window gliding to a smaller tile: from the middle it is
    /// drawn at and the speed of that, its size going on to what it was.
    #[test]
    fn a_body_takes_a_gliding_window_over_at_its_speed() {
        let (from_rect, real) = (rect(0, 0, 400, 300), rect(1000, 0, 200, 300));
        let pane = crate::pane::Pane::loading(
            "kitty",
            None,
            real,
            std::path::PathBuf::new(),
            None,
            Duration::ZERO,
        );
        let ms = Duration::from_millis;
        from(
            &pane,
            real,
            Frame::real(from_rect),
            ms(0),
            ms(200),
            Curve::Linear,
            None,
        );
        let before = frame(&pane, real, ms(100));
        let ((x, _), (speed, _)) = taken_over(&pane, real, ms(100)).expect("it glides");
        assert!((x - (before.rect.loc.x + before.rect.size.w / 2.0)).abs() < 1e-6);
        assert!(
            (speed - 4500.0).abs() < 1.0,
            "the middle's own speed: {speed}"
        );
        let after = frame(&pane, real, ms(100));
        assert!(
            (after.rect.size.w - before.rect.size.w).abs() < 1e-6,
            "no pop"
        );
        assert!((after.rect.loc.x + after.rect.size.w / 2.0 - 1100.0).abs() < 1e-6);
        let _ = settle(&pane, real, ms(200));
        assert!(taken_over(&pane, real, ms(300)).is_none(), "at rest");
        // And given back with a speed it goes on with.
        handed(
            &pane,
            real,
            (0.25, 0.0),
            (600.0, 0.0),
            solium_animation::AnimationSpec {
                duration: ms(200),
                easing: Curve::InOutCubic,
            },
            ms(300),
        );
        let at = |now| frame(&pane, real, now).rect.loc.x;
        assert!((at(ms(300)) - 1000.25).abs() < 1e-6);
        assert!(at(ms(310)) > 1005.0, "{}", at(ms(310)));
        assert!((at(ms(500)) - 1000.0).abs() < 1e-6, "and back");
    }
}
