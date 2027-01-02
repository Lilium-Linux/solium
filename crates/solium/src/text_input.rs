//! `zwp_text_input_v3` (text-input-unstable-v3): where the focused text field
//! is, and where its caret is.
//!
//! A client with a text field focused says so with `enable`, and says where
//! its caret is with `set_cursor_rectangle`, in the coordinates of the surface
//! it was told it has text-input focus on; both are applied on `commit`. That
//! is all this keeps: which text field is live, on which window, and its caret.
//! The compositor publishes it as data, in the global space for the
//! configuration (``text-field` change, `text-input`) and in a
//! pane's own space for its decoration (`caret`), and draws nothing of its own
//! with it. `tests::an_enabled_field_has_its_caret_in_the_global_space`.
//!
//! ## When the configuration is told
//!
//! `text-input end)` hears three things, each
//! named by `why`: a field enabled, or enabled again on its window getting
//! the keyboard back (`"field"`); its caret moved, as its client says it
//! (`"caret"`); and its window starting or stopping being drawn in a frame,
//! as one going fullscreen does (`"framed"`). Once a pass of the event loop
//! at most, before the frame is decided, as the most that changed in it: a
//! client may commit its caret several times between two frames, and kitty
//! enables its field with no caret and sends one a few milliseconds later,
//! with its first key. [`Solium::settle_text_input`];
//! `tests::text_input_is_told_when_the_caret_moves_once_a_pass`,
//! `tests::text_input_is_told_when_the_fields_window_is_framed_or_bare`.
//! A window moving with its field in it is not a caret moving, and is not
//! told.
//!
//! ## Why not smithay's
//!
//! Smithay 0.7 has a text-input module, `wayland/text_input/`, and it is half
//! of an input method: it discards every request while no input method client
//! is connected (`text_input_handle.rs`, "discarding text-input request
//! without IME running"), sends `enter` only once there is one, and hands the
//! cursor rectangle to the input method's popup and to nobody else. With no
//! input method, a client could never enable a field and its caret would never
//! be known. So the protocol is answered here, from the generated bindings:
//! text-input focus follows the keyboard (`enter` and `leave`), and the rest
//! is double-buffered requests. An input method is bridged to these same
//! objects by `crate::input_method`.

use smithay::{
    desktop::{PopupManager, Window, find_popup_root_surface},
    reexports::{
        wayland_protocols::wp::text_input::zv3::server::{
            zwp_text_input_manager_v3::{self, ZwpTextInputManagerV3},
            zwp_text_input_v3::{self, ChangeCause, ContentHint, ContentPurpose, ZwpTextInputV3},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
            backend::{ClientId, GlobalId, ObjectId},
            protocol::wl_surface::WlSurface,
        },
    },
    utils::{Logical, Point, Rectangle},
    wayland::compositor::{SubsurfaceCachedState, get_parent, with_states},
};

use crate::{pane::PaneId, state::Solium};

/// The global, every text-input object a client holds, and the surface they
/// follow.
#[derive(Debug)]
pub(crate) struct TextInputs {
    #[expect(
        dead_code,
        reason = "registers zwp_text_input_manager_v3; dropping it would remove the global"
    )]
    global: GlobalId,
    instances: Vec<Instance>,
    /// The surface the keyboard is on, which text-input focus follows.
    focus: Option<WlSurface>,
    /// The caret in the pane-local space of the pane whose window has it, as
    /// last worked out for the decorations: once a frame, by
    /// [`Solium::settle_caret`].
    pane_caret: Option<(PaneId, Rectangle<i32, Logical>)>,
    /// What the configuration is owed a `text_input` event for since the
    /// last pass, the most of it: [`Solium::settle_text_input`] tells it.
    /// `tests::text_input_is_told_when_the_caret_moves_once_a_pass`.
    owed: Option<Why>,
    /// The pane of the focused field as the last pass saw it, and whether
    /// its window was framed then, so a window going bare or framed under a
    /// field is told.
    /// `tests::text_input_is_told_when_the_fields_window_is_framed_or_bare`.
    seen_framed: Option<(PaneId, bool)>,
}

/// Why the configuration is told `text_input`, as its second argument names
/// it. In the order of how much it says, so that a pass in which several
/// happened is told the most of them, once: a field enabled is news of its
/// caret and its frame too.
/// `tests::text_input_is_told_when_the_caret_moves_once_a_pass`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Why {
    /// The field's caret moved, as its client says it.
    Caret,
    /// There is no field any more: it was disabled, or its window lost the
    /// keyboard. Never owed: [`Solium::settle_text_input`] finds it out.
    /// `crate::input_method::tests::a_field_going_away_is_told_as_gone`.
    Gone,
    /// The field's window started or stopped being drawn in a frame.
    Framed,
    /// A field was enabled, or enabled again on its window getting the
    /// keyboard back.
    Field,
}

impl Why {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Caret => "caret",
            Self::Gone => "gone",
            Self::Framed => "framed",
            Self::Field => "field",
        }
    }
}

/// One `zwp_text_input_v3`.
#[derive(Debug)]
struct Instance {
    object: ZwpTextInputV3,
    /// What the requests since the last `commit` asked for.
    pending: Pending,
    /// Whether its last commit left it enabled, so a text field is focused.
    enabled: bool,
    /// The caret its last commit left, in the coordinates of `entered`.
    cursor: Option<Rectangle<i32, Logical>>,
    /// The surface it was sent `enter` for and not yet `leave`. Requests from
    /// an object that has none are ignored, as the protocol says.
    entered: Option<WlSurface>,
    /// Every `commit` it has sent, which is the serial `done` answers with.
    commits: u32,
    /// How many of them enabled it: each is a field anew.
    epoch: u32,
    /// The text around the caret, with the caret's and the anchor's byte
    /// offsets in it, when the client says.
    surrounding: Option<(String, i32, i32)>,
    cause: ChangeCause,
    content: Content,
}

/// What kind of field a client says it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Content {
    pub(crate) hints: ContentHint,
    pub(crate) purpose: ContentPurpose,
}

impl Default for Content {
    fn default() -> Self {
        Self {
            hints: ContentHint::empty(),
            purpose: ContentPurpose::Normal,
        }
    }
}

impl Content {
    /// The purpose's name, as the window manager is told it.
    pub(crate) fn purpose_name(self) -> &'static str {
        match self.purpose {
            ContentPurpose::Alpha => "alpha",
            ContentPurpose::Digits => "digits",
            ContentPurpose::Number => "number",
            ContentPurpose::Phone => "phone",
            ContentPurpose::Url => "url",
            ContentPurpose::Email => "email",
            ContentPurpose::Name => "name",
            ContentPurpose::Password => "password",
            ContentPurpose::Pin => "pin",
            ContentPurpose::Date => "date",
            ContentPurpose::Time => "time",
            ContentPurpose::Datetime => "datetime",
            ContentPurpose::Terminal => "terminal",
            _ => "normal",
        }
    }

    /// The names of the hints set.
    pub(crate) fn hint_names(self) -> impl Iterator<Item = &'static str> {
        [
            (ContentHint::Completion, "completion"),
            (ContentHint::Spellcheck, "spellcheck"),
            (ContentHint::AutoCapitalization, "auto_capitalization"),
            (ContentHint::Lowercase, "lowercase"),
            (ContentHint::Uppercase, "uppercase"),
            (ContentHint::Titlecase, "titlecase"),
            (ContentHint::HiddenText, "hidden_text"),
            (ContentHint::SensitiveData, "sensitive_data"),
            (ContentHint::Latin, "latin"),
            (ContentHint::Multiline, "multiline"),
        ]
        .into_iter()
        .filter(move |(hint, _)| self.hints.contains(*hint))
        .map(|(_, name)| name)
    }

    /// Whether what is typed here is a secret: no input method is given its
    /// keys or its text.
    pub(crate) fn secret(self) -> bool {
        matches!(self.purpose, ContentPurpose::Password | ContentPurpose::Pin)
            || self
                .hints
                .intersects(ContentHint::HiddenText | ContentHint::SensitiveData)
    }
}

/// The focused field as an input method is told of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MethodField {
    pub(crate) id: ObjectId,
    pub(crate) epoch: u32,
    pub(crate) commits: u32,
    /// Never a secret field's.
    pub(crate) surrounding: Option<(String, i32, i32)>,
    pub(crate) cause: ChangeCause,
    pub(crate) content: Content,
}

/// What an input method, or `type-text`, does to the focused field at once.
#[derive(Debug, Default)]
pub(crate) struct Edit {
    pub(crate) preedit: Option<(String, i32, i32)>,
    pub(crate) commit: Option<String>,
    /// Bytes before and after the caret.
    pub(crate) delete: Option<(u32, u32)>,
}

/// Double-buffered state, applied on `commit`.
#[derive(Debug, Default)]
struct Pending {
    enable: Option<bool>,
    cursor: Option<Rectangle<i32, Logical>>,
    surrounding: Option<(String, i32, i32)>,
    cause: Option<ChangeCause>,
    content: Option<Content>,
}

/// The focused text field, as the configuration is told it: the window it is
/// in, by the id scripts hold windows by, and its caret in the global space,
/// once the client has said where that is.
/// `tests::an_enabled_field_has_its_caret_in_the_global_space`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Field {
    pub(crate) window: u64,
    pub(crate) caret: Option<Rectangle<f64, Logical>>,
    /// Whether the window is drawn in a frame of the compositor's, or will be
    /// once its frame is built; false for a window drawn bare -- fullscreen,
    /// one that draws its own decorations, every window under the style
    /// `"none"`. A pane style's layers are drawn only around a framed window,
    /// so what draws at the caret from a pane asks this first.
    /// `tests::a_field_says_whether_its_window_is_framed`.
    pub(crate) framed: bool,
    /// The kind of field, as its client says.
    pub(crate) content: Content,
}

impl TextInputs {
    /// Registers `zwp_text_input_manager_v3` for every client: a client saying
    /// where its caret is grants it nothing.
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self {
            global: display.create_global::<Solium, ZwpTextInputManagerV3, _>(1, ()),
            instances: Vec::new(),
            focus: None,
            pane_caret: None,
            owed: None,
            seen_framed: None,
        }
    }

    /// The enabled text input on the surface with text-input focus, and that
    /// surface.
    fn active(&self) -> Option<(&Instance, &WlSurface)> {
        let focus = self.focus.as_ref()?;
        self.instances
            .iter()
            .find(|instance| instance.enabled && instance.entered.as_ref() == Some(focus))
            .map(|instance| (instance, focus))
    }

    /// The focused field for an input method, and its surface.
    pub(crate) fn method_field(&self) -> Option<(MethodField, &WlSurface)> {
        let (instance, surface) = self.active()?;
        let content = instance.content;
        Some((
            MethodField {
                id: instance.object.id(),
                epoch: instance.epoch,
                commits: instance.commits,
                surrounding: instance.surrounding.clone().filter(|_| !content.secret()),
                cause: instance.cause,
                content,
            },
            surface,
        ))
    }

    /// The focused field's surface and its caret in that surface.
    pub(crate) fn caret_on_surface(&self) -> Option<(&WlSurface, Option<Rectangle<i32, Logical>>)> {
        let (instance, surface) = self.active()?;
        Some((surface, instance.cursor))
    }

    /// Whether the focused field's text is a secret.
    pub(crate) fn secret(&self) -> bool {
        self.active()
            .is_some_and(|(instance, _)| instance.content.secret())
    }

    /// Put `edit` into the focused field, and say `done`. Whether there was a
    /// field to take it.
    pub(crate) fn edit(&self, edit: Edit) -> bool {
        let Some((instance, _)) = self.active() else {
            return false;
        };
        let object = &instance.object;
        if let Some((text, begin, end)) = edit.preedit {
            object.preedit_string(Some(text), begin, end);
        }
        if let Some(text) = edit.commit {
            object.commit_string(Some(text));
        }
        if let Some((before, after)) = edit.delete {
            object.delete_surrounding_text(before, after);
        }
        object.done(instance.commits);
        true
    }
}

impl GlobalDispatch<ZwpTextInputManagerV3, ()> for Solium {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpTextInputManagerV3>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpTextInputManagerV3, ()> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        _manager: &ZwpTextInputManagerV3,
        request: zwp_text_input_manager_v3::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let zwp_text_input_manager_v3::Request::GetTextInput { id, .. } = request else {
            return;
        };
        let object = data_init.init(id, ());
        // A client may bind late, after its surface already has the keyboard,
        // and is told so at once.
        // `tests::a_text_input_made_after_the_keyboard_arrived_is_entered_at_once`.
        let entered = state
            .text_inputs
            .focus
            .clone()
            .filter(|focus| focus.id().same_client_as(&object.id()));
        if let Some(surface) = entered.as_ref() {
            object.enter(surface);
        }
        state.text_inputs.instances.push(Instance {
            object,
            pending: Pending::default(),
            enabled: false,
            cursor: None,
            entered,
            commits: 0,
            epoch: 0,
            surrounding: None,
            cause: ChangeCause::InputMethod,
            content: Content::default(),
        });
    }
}

impl Dispatch<ZwpTextInputV3, ()> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        object: &ZwpTextInputV3,
        request: zwp_text_input_v3::Request,
        (): &(),
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let Some(instance) = state
            .text_inputs
            .instances
            .iter_mut()
            .find(|instance| &instance.object == object)
        else {
            return;
        };
        match request {
            // Enabling is a new field, so it starts with no caret.
            zwp_text_input_v3::Request::Enable => {
                instance.pending = Pending {
                    enable: Some(true),
                    ..Pending::default()
                };
            }
            zwp_text_input_v3::Request::Disable => instance.pending.enable = Some(false),
            zwp_text_input_v3::Request::SetCursorRectangle {
                x,
                y,
                width,
                height,
            } => {
                instance.pending.cursor =
                    Some(Rectangle::new((x, y).into(), (width, height).into()));
            }
            zwp_text_input_v3::Request::SetSurroundingText {
                text,
                cursor,
                anchor,
            } => instance.pending.surrounding = Some((text, cursor, anchor)),
            zwp_text_input_v3::Request::SetTextChangeCause { cause } => {
                instance.pending.cause = cause.into_result().ok();
            }
            zwp_text_input_v3::Request::SetContentType { hint, purpose } => {
                let hints = match hint {
                    WEnum::Value(hints) => hints,
                    WEnum::Unknown(bits) => ContentHint::from_bits_truncate(bits),
                };
                instance.pending.content = Some(Content {
                    hints,
                    purpose: purpose.into_result().unwrap_or(ContentPurpose::Normal),
                });
            }
            zwp_text_input_v3::Request::Commit => {
                instance.commits = instance.commits.wrapping_add(1);
                let pending = std::mem::take(&mut instance.pending);
                // Not focused, nothing it says is applied.
                // `tests::a_field_whose_window_loses_the_keyboard_is_gone`.
                if instance.entered.is_none() {
                    return;
                }
                let was = (instance.enabled, instance.cursor);
                let kind = instance.content;
                if let Some(enable) = pending.enable {
                    (instance.enabled, instance.cursor) = (enable, None);
                    instance.surrounding = None;
                    instance.content = Content::default();
                    instance.epoch = instance.epoch.wrapping_add(u32::from(enable));
                }
                if pending.surrounding.is_some() {
                    instance.surrounding = pending.surrounding;
                }
                instance.cause = pending.cause.unwrap_or(ChangeCause::InputMethod);
                instance.content = pending.content.unwrap_or(instance.content);
                if instance.enabled && pending.cursor.is_some() {
                    instance.cursor = pending.cursor;
                }
                tracing::debug!(
                    enabled = instance.enabled,
                    cursor = ?instance.cursor,
                    "a text field committed"
                );
                let changed = was != (instance.enabled, instance.cursor);
                // A field of another kind is news of the field, as enabling
                // one is.
                let why = if instance.enabled
                    && (pending.enable == Some(true) || instance.content != kind)
                {
                    Some(Why::Field)
                } else if instance.cursor.is_some() && instance.cursor != was.1 {
                    Some(Why::Caret)
                } else {
                    None
                };
                state.text_field_changed(changed, why);
                state.settle_input_method();
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _client: ClientId, object: &ZwpTextInputV3, (): &()) {
        let before = state.text_inputs.active().is_some();
        state
            .text_inputs
            .instances
            .retain(|instance| &instance.object != object);
        // `tests::a_field_whose_window_loses_the_keyboard_is_gone`.
        let gone = before && state.text_inputs.active().is_none();
        state.text_field_changed(gone, None);
        state.settle_input_method();
    }
}

impl Solium {
    /// Text-input focus follows the keyboard: `leave` for the surface it is
    /// leaving, which takes every field there away, and `enter` for every
    /// text input of the client it arrives at. Called from the seat's
    /// `focus_changed`, and from `give_keyboard` for the keyboard left on
    /// nothing, which smithay never tells `focus_changed` of; so wherever the
    /// keyboard goes, this goes.
    /// `tests::a_field_whose_window_loses_the_keyboard_is_gone`,
    /// `tests::a_field_whose_window_leaves_the_keyboard_on_nothing_is_gone`.
    pub(crate) fn text_input_focus(&mut self, focused: Option<&WlSurface>) {
        if self.text_inputs.focus.as_ref() == focused {
            return;
        }
        let had = self.text_inputs.active().is_some();
        self.text_inputs.focus = focused.cloned();
        for instance in &mut self.text_inputs.instances {
            if let Some(left) = instance.entered.take() {
                instance.object.leave(&left);
            }
            instance.enabled = false;
            instance.cursor = None;
            instance.pending = Pending::default();
            if let Some(surface) = focused
                && surface.id().same_client_as(&instance.object.id())
            {
                instance.object.enter(surface);
                instance.entered = Some(surface.clone());
            }
        }
        self.text_field_changed(had, None);
        self.settle_input_method();
    }

    /// What a text field changing means: a frame, so a decoration drawing
    /// at the caret moves with it, and a `text_input` event owed to the
    /// configuration for `why`, told at the end of the pass.
    /// `tests::text_input_is_told_when_a_field_is_enabled_and_when_it_is_focused`,
    /// `tests::text_input_is_told_when_the_caret_moves_once_a_pass`.
    fn text_field_changed(&mut self, changed: bool, why: Option<Why>) {
        if changed || why.is_some() {
            self.redraw = true;
        }
        self.text_inputs.owed = self.text_inputs.owed.max(why);
    }

    /// Once a pass of the event loop, before the frame is decided: tell the
    /// configuration what the focused field owes it, once, as the most that
    /// happened since the last pass, and only while there is a field to
    /// tell it about. A window that went bare or framed under the field
    /// since the last pass is owed `"framed"`; that is looked at here, where
    /// every way a window loses or regains its frame has already happened,
    /// rather than at each of those ways.
    /// `tests::text_input_is_told_when_the_caret_moves_once_a_pass`,
    /// `tests::text_input_is_told_when_the_fields_window_is_framed_or_bare`.
    pub(crate) fn settle_text_input(&mut self) {
        self.settle_input_method();
        self.settle_input_popup();
        let framed = self.field_framed();
        let gone = self.text_inputs.seen_framed.is_some() && framed.is_none();
        let reframed = matches!(
            (self.text_inputs.seen_framed, framed),
            (Some(was), Some(now)) if was.0 == now.0 && was.1 != now.1
        );
        self.text_inputs.seen_framed = framed;
        let owed = self
            .text_inputs
            .owed
            .take()
            .max(reframed.then_some(Why::Framed));
        if gone {
            self.trigger_text_input(Why::Gone);
        } else if let Some(why) = owed
            && framed.is_some()
        {
            self.trigger_text_input(why);
        }
    }

    /// Run the `text_input` listeners, and apply what they asked for.
    fn trigger_text_input(&mut self, why: Why) {
        let snapshot = self.snapshot();
        let Some(mut scripts) = self.scripts.take() else {
            return;
        };
        let outcome = scripts.text_input(why.name(), snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }

    /// The pane of the focused field, and whether its window is drawn in a
    /// frame: what [`Field::framed`] says, without working out the caret.
    fn field_framed(&self) -> Option<(PaneId, bool)> {
        let (_, surface) = self.text_inputs.active()?;
        let (window, _) = surface_in_window(self, surface)?;
        let id = self.panes.id_of(&window)?;
        let pane = self.panes.get(id)?;
        Some((id, framed(pane)))
    }

    /// The focused text field, with its caret in the global space: the
    /// caret's place in its window, through the window's place on screen and
    /// the scale it is drawn at, presentation transforms included, the way a
    /// press is mapped back into it. A 3D tilt is not followed, as a press
    /// is not. `None` when no window has a text field enabled.
    /// `tests::an_enabled_field_has_its_caret_in_the_global_space`,
    /// `tests::the_caret_follows_its_window_moved_and_presented`.
    pub(crate) fn text_field(&self) -> Option<Field> {
        let (instance, surface) = self.text_inputs.active()?;
        let (window, offset) = surface_in_window(self, surface)?;
        let id = self.panes.id_of(&window)?;
        let pane = self.panes.get(id)?;
        let caret = instance.cursor.map(|cursor| {
            let outer = self.pane_outer(pane);
            let frame = self.drawn(id, outer);
            let placed =
                crate::render::place_client(self, pane, &frame, outer.size, window.geometry().size);
            let factor = placed.fit.factor;
            let at = offset + cursor.loc;
            Rectangle::new(
                (
                    placed.origin.x + f64::from(at.x) * factor.x,
                    placed.origin.y + f64::from(at.y) * factor.y,
                )
                    .into(),
                (
                    f64::from(cursor.size.w) * factor.x,
                    f64::from(cursor.size.h) * factor.y,
                )
                    .into(),
            )
        });
        Some(Field {
            window: id.get(),
            caret,
            framed: framed(pane),
            content: instance.content,
        })
    }

    /// The caret in its pane's own space, the space a decoration is laid out
    /// in: past the frame's insets, and before any presentation transform,
    /// which the decoration is drawn through with its window. Worked out
    /// once a frame, for every decoration to ask [`Self::caret_in`].
    /// `tests::only_the_pane_whose_window_has_the_caret_is_given_it`.
    pub(crate) fn settle_caret(&mut self) {
        self.text_inputs.pane_caret = self.pane_caret();
    }

    fn pane_caret(&self) -> Option<(PaneId, Rectangle<i32, Logical>)> {
        let (instance, surface) = self.text_inputs.active()?;
        let cursor = instance.cursor?;
        let (window, offset) = surface_in_window(self, surface)?;
        let id = self.panes.id_of(&window)?;
        let insets = self.insets_of(id);
        let at = offset + cursor.loc + Point::from((insets.left, insets.top));
        Some((id, Rectangle::new(at, cursor.size)))
    }

    /// The caret, if it is in this pane's window, in the pane's own space.
    /// `tests::only_the_pane_whose_window_has_the_caret_is_given_it`.
    pub(crate) fn caret_in(&self, pane: PaneId) -> Option<Rectangle<i32, Logical>> {
        self.text_inputs
            .pane_caret
            .filter(|(id, _)| *id == pane)
            .map(|(_, caret)| caret)
    }
}

/// Whether `pane`'s window is drawn in a frame of the compositor's, or will be
/// once its frame is built: [`Field::framed`].
/// `tests::a_field_says_whether_its_window_is_framed`.
fn framed(pane: &crate::pane::Pane) -> bool {
    !matches!(pane.frame(), crate::pane::Frame::None)
}

/// The window `surface` belongs to, and where the surface's origin is in that
/// window's own space, the one its geometry is measured from: down through
/// every subsurface to its root, and from a popup's root to the toplevel it
/// was opened from, as the renderer places them.
/// `tests::a_caret_in_a_subsurface_is_where_the_subsurface_is`,
/// `tests::a_caret_in_a_popup_is_where_the_popup_is`.
pub(crate) fn surface_in_window(
    state: &Solium,
    surface: &WlSurface,
) -> Option<(Window, Point<i32, Logical>)> {
    let mut offset = Point::<i32, Logical>::default();
    let mut root = surface.clone();
    while let Some(parent) = get_parent(&root) {
        offset += with_states(&root, |states| {
            states
                .cached_state
                .get::<SubsurfaceCachedState>()
                .current()
                .location
        });
        root = parent;
    }
    if let Some(window) = state.window_for(&root) {
        let geometry = window.geometry().loc;
        return Some((window, offset - geometry));
    }
    let popup = state.popups.find_popup(&root)?;
    let toplevel = find_popup_root_surface(&popup).ok()?;
    let window = state.window_for(&toplevel)?;
    let (_, at) =
        PopupManager::popups_for_surface(&toplevel).find(|(each, _)| each.wl_surface() == &root)?;
    Some((window, offset + at - popup.geometry().loc))
}

#[cfg(test)]
pub(crate) mod tests;
