//! What scenes and applications give each other (#369): the session's
//! clipboard, and what is dragged from one to the other.
//!
//! **The clipboard.** Qt's own is a store in this process, which every field
//! of a scene copies to and pastes from at once. While a scene holds the
//! keyboard it is kept the session's: what an application copied is read into
//! it before the paste that asks for it can come, and what a scene copies is
//! offered to applications as the compositor's own selection. Only then: an
//! application is asked for nothing on behalf of a scene nobody types into.
//! Behind the lock there is none, in Qt's store either.
//!
//! **A drag.** One an application began is told to the `DropArea` under it,
//! and the application is asked for its files and its text as it first comes
//! over one, so they are there as it is let go. One a scene began, with
//! `Solium.startDrag`, is offered to the applications it is dragged over by
//! the compositor, and to scenes the same way.
//!
//! Nothing here waits for an application: each pipe is read and written by
//! the event loop as it is ready, and [`settle`], once a pass, acts on what
//! has come.

use std::{
    cell::RefCell,
    io::{Read as _, Write as _},
    os::fd::{AsFd as _, OwnedFd},
    rc::Rc,
    sync::Arc,
};

use smithay::{
    input::{pointer, touch},
    output::Output,
    reexports::{
        calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic},
        wayland_server::protocol::{
            wl_data_device_manager::DndAction, wl_data_source::WlDataSource, wl_surface::WlSurface,
        },
    },
    utils::{IsAlive as _, Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::selection::{
        SelectionTarget,
        data_device::{
            SourceMetadata, clear_data_device_selection, request_data_device_client_selection,
            set_data_device_selection, start_dnd, with_source_metadata,
        },
    },
};

use crate::{
    json::Json,
    qml::{
        data::Ask,
        exchange::{DragKind, Dragged, Pinch},
        hosted::Asking,
    },
    scripted::SurfaceId,
    state::Solium,
};

/// How much text a scene takes when `clipboard.max_text` does not say: 4 MiB.
pub(crate) const MAX_TEXT: usize = 4 * 1024 * 1024;

/// The request a scene's `Solium.startDrag` is (`qml/attached.cpp`).
const START_DRAG: &str = "solium:drag";

const URIS: &str = "text/uri-list";

/// The names a text is offered by, and looked for by, the surest first.
const TEXTS: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "TEXT",
    "STRING",
];

/// Who has the clipboard the compositor itself offers.
#[derive(Clone, Debug)]
pub(crate) enum Held {
    /// An X11 client, which is asked each time.
    X11,
    /// A scene copied this.
    Scene(Arc<str>),
}

/// What is on the clipboard.
#[derive(Debug)]
enum Offered {
    Client(Vec<String>),
    X11(Vec<String>),
    Scene(Arc<str>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    Clipboard,
    DragText,
    DragUris,
}

/// A pipe's bytes as they come, and whether that is all of them.
#[derive(Debug, Default)]
struct Got {
    bytes: Vec<u8>,
    done: bool,
}

#[derive(Debug)]
struct Reading {
    what: What,
    /// The clipboard or the drag it is of: another has come since if the
    /// numbers differ, and it is nobody's.
    of: u64,
    got: Rc<RefCell<Got>>,
}

/// Whose drag it is.
#[derive(Debug)]
enum Carried {
    /// An application's, or one that keeps what it drags to itself.
    Client(Option<WlDataSource>),
    Scene {
        ask: u64,
        /// What the application under it chose to do.
        action: DndAction,
    },
}

/// Where a drag is over a scene.
#[derive(Clone, Debug)]
struct Over {
    surface: SurfaceId,
    output: Output,
    area: Rectangle<i32, Logical>,
}

/// How a drag ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// It was let go, and who takes it is not said yet.
    LetGo,
    /// No application took it.
    Refused,
    /// An application has done with it.
    Finished,
}

#[derive(Debug)]
struct Drag {
    carried: Carried,
    dragged: Dragged,
    number: u64,
    at: Point<f64, Logical>,
    over: Option<Over>,
    /// Its data was asked for, and how many parts of it are still to come.
    asked: bool,
    coming: usize,
    end: Option<End>,
}

/// The whole of it, in [`Solium`].
#[derive(Debug)]
pub(crate) struct Exchange {
    /// `clipboard.max_text`: a longer text is no scene's.
    pub(crate) max_text: usize,
    offered: Option<Offered>,
    /// Qt's clipboard is the session's.
    same: bool,
    /// Counts what has been on the clipboard, and the drags.
    clipboards: u64,
    drags: u64,
    drag: Option<Drag>,
    readings: Vec<Reading>,
    to_read: Vec<(std::io::PipeReader, Rc<RefCell<Got>>)>,
    to_write: Vec<(OwnedFd, Arc<[u8]>)>,
    /// What stands for Qt's clipboard in a state test, which has no Qt: what
    /// is in it, and what a scene has just copied.
    #[cfg(test)]
    pub(crate) qt: (Option<String>, Option<String>),
    /// The scene two fingers on a touchpad pinch, how many there are, and the
    /// scale it was last told.
    pinched: Option<(Over, u32, f64)>,
}

impl Default for Exchange {
    fn default() -> Self {
        Self {
            max_text: MAX_TEXT,
            offered: None,
            same: true,
            clipboards: 0,
            drags: 0,
            drag: None,
            readings: Vec::new(),
            to_read: Vec::new(),
            to_write: Vec::new(),
            #[cfg(test)]
            qt: (None, None),
            pinched: None,
        }
    }
}

/// The name a text is offered by here, if it is offered at all.
fn text_mime(mimes: &[String]) -> Option<&str> {
    TEXTS
        .into_iter()
        .find(|name| mimes.iter().any(|mime| mime == name))
}

impl Exchange {
    /// A pipe to have `what` written into, its end for whoever writes it.
    fn read(&mut self, what: What) -> Option<OwnedFd> {
        let pipe = std::io::pipe().and_then(|(reader, writer)| {
            smithay::reexports::rustix::io::ioctl_fionbio(&reader, true)?;
            Ok((reader, writer))
        });
        let (reader, writer) = match pipe {
            Ok(ends) => ends,
            Err(err) => {
                tracing::warn!(?err, "no pipe to read a selection from");
                return None;
            }
        };
        let got = Rc::new(RefCell::new(Got::default()));
        self.readings.push(Reading {
            what,
            of: if what == What::Clipboard {
                self.clipboards
            } else {
                self.drags
            },
            got: Rc::clone(&got),
        });
        self.to_read.push((reader, got));
        Some(writer.into())
    }

    /// Write `bytes` into an application's pipe, as it reads them.
    pub(crate) fn write(&mut self, fd: OwnedFd, bytes: Arc<[u8]>) {
        self.to_write.push((fd, bytes));
    }

    fn fill_qt(&mut self, text: Option<&str>) {
        #[cfg(not(test))]
        crate::qml::exchange::set_clipboard(text);
        #[cfg(test)]
        {
            self.qt.0 = text.map(str::to_owned);
        }
    }

    fn copied_in_qt(&mut self) -> Option<String> {
        #[cfg(not(test))]
        return crate::qml::exchange::take_copied();
        #[cfg(test)]
        return self.qt.1.take();
    }

    /// Whether a drag is under way that scenes are told of.
    pub(crate) fn dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.end.is_none())
    }
}

/// Read a pipe to its end, or to one byte past the most that is wanted, and
/// register what was asked to be read or written since the last pass. Then act
/// on what has come. Once a pass, in both backends, before what is drawn.
/// `state::tests::real_client::exchange::what_an_application_copied_is_in_a_scenes_clipboard_before_it_pastes`.
pub(crate) fn settle<D: 'static>(solium: &mut Solium, handle: &LoopHandle<'static, D>) {
    let most = solium.exchange.max_text;
    for (reader, got) in std::mem::take(&mut solium.exchange.to_read) {
        let into = Rc::clone(&got);
        let source = Generic::new(reader, Interest::READ, Mode::Level);
        let watched = handle.insert_source(source, move |_, reader, _| {
            let mut got = into.borrow_mut();
            let mut chunk = [0_u8; 65536];
            loop {
                match (&**reader).read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => got
                        .bytes
                        .extend_from_slice(chunk.get(..read).unwrap_or_default()),
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        return Ok(PostAction::Continue);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
                if got.bytes.len() > most {
                    break;
                }
            }
            got.done = true;
            Ok(PostAction::Remove)
        });
        if let Err(err) = watched {
            tracing::warn!(%err, "a selection could not be read");
            got.borrow_mut().done = true;
        }
    }
    for (fd, bytes) in std::mem::take(&mut solium.exchange.to_write) {
        if let Err(err) = smithay::reexports::rustix::io::ioctl_fionbio(&fd, true) {
            tracing::warn!(?err, "a selection could not be written");
            continue;
        }
        let source = Generic::new(std::fs::File::from(fd), Interest::WRITE, Mode::Level);
        let mut at = 0;
        let watched = handle.insert_source(source, move |_, file, _| {
            loop {
                let rest = bytes.get(at..).unwrap_or_default();
                if rest.is_empty() {
                    return Ok(PostAction::Remove);
                }
                match (&**file).write(rest) {
                    Ok(0) => return Ok(PostAction::Remove),
                    Ok(wrote) => at += wrote,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        return Ok(PostAction::Continue);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    // Whoever asked for it has gone.
                    Err(_) => return Ok(PostAction::Remove),
                }
            }
        });
        if let Err(err) = watched {
            tracing::warn!(%err, "a selection could not be written");
        }
    }
    solium.settle_exchange();
}

impl Solium {
    /// Act on what has come, and ask for what a scene may want next.
    fn settle_exchange(&mut self) {
        if !self.exchange.readings.is_empty() {
            let done = {
                let all = std::mem::take(&mut self.exchange.readings);
                let (done, left): (Vec<_>, Vec<_>) = all
                    .into_iter()
                    .partition(|reading| reading.got.borrow().done);
                self.exchange.readings = left;
                done
            };
            for reading in done {
                let bytes = std::mem::take(&mut reading.got.borrow_mut().bytes);
                self.came(&reading, &bytes);
            }
        }
        // What a scene copied. Nothing behind the lock copies for the session.
        if let Some(text) = self.exchange.copied_in_qt()
            && self.lock.is_none()
        {
            self.copied(text);
        }
        if !self.exchange.same && self.lock.is_none() && self.holds_keys() {
            self.exchange.same = true;
            self.fetch_clipboard();
        }
        self.settle_drag();
    }

    /// A text that was asked for.
    fn came(&mut self, reading: &Reading, bytes: &[u8]) {
        let text = if bytes.len() > self.exchange.max_text {
            tracing::info!(
                max = self.exchange.max_text,
                "a text longer than clipboard.max_text is not given to a scene"
            );
            None
        } else {
            Some(String::from_utf8_lossy(bytes).into_owned())
        };
        match reading.what {
            What::Clipboard => {
                if reading.of == self.exchange.clipboards && self.lock.is_none() {
                    self.exchange.fill_qt(text.as_deref());
                }
            }
            What::DragText | What::DragUris => {
                let Some(drag) = self
                    .exchange
                    .drag
                    .as_mut()
                    .filter(|drag| drag.number == reading.of)
                else {
                    return;
                };
                drag.coming = drag.coming.saturating_sub(1);
                if reading.what == What::DragText {
                    drag.dragged.text = text;
                } else {
                    drag.dragged.uris = text;
                }
            }
        }
    }

    /// An application, X11 or not, has the clipboard now, or nobody has.
    /// `state::tests::real_client::exchange::what_an_application_copied_is_in_a_scenes_clipboard_before_it_pastes`.
    pub(crate) fn clipboard_changed(&mut self, mimes: Option<Vec<String>>, x11: bool) {
        self.exchange.offered = mimes.map(|mimes| {
            if x11 {
                Offered::X11(mimes)
            } else {
                Offered::Client(mimes)
            }
        });
        self.exchange.clipboards += 1;
        self.exchange.same = false;
    }

    /// The lock has come: Qt's clipboard is emptied, so nothing of the
    /// session's can be pasted at it, and is filled again after it.
    /// `state::tests::real_client::exchange::nothing_of_the_clipboard_is_behind_the_lock`.
    pub(crate) fn seal_exchange(&mut self) {
        self.exchange.clipboards += 1;
        self.exchange.same = false;
        self.exchange.fill_qt(None);
        if let Some(over) = self
            .exchange
            .drag
            .as_mut()
            .and_then(|drag| drag.over.take())
        {
            self.leave_drag(&over);
        }
    }

    /// Have Qt's clipboard filled with the session's.
    fn fetch_clipboard(&mut self) {
        let text = match self.exchange.offered.as_ref() {
            Some(Offered::Scene(text)) => {
                let text = Arc::clone(text);
                self.exchange.fill_qt(Some(&text));
                return;
            }
            Some(Offered::Client(mimes)) => text_mime(mimes).map(|mime| (mime.to_owned(), false)),
            Some(Offered::X11(mimes)) => text_mime(mimes).map(|mime| (mime.to_owned(), true)),
            None => None,
        };
        let Some((mime, x11)) = text else {
            self.exchange.fill_qt(None);
            return;
        };
        let Some(writer) = self.exchange.read(What::Clipboard) else {
            return;
        };
        if x11 {
            self.pending_selection
                .push_back((SelectionTarget::Clipboard, mime, writer));
        } else if let Err(err) = request_data_device_client_selection(&self.seat, mime, writer) {
            tracing::debug!(?err, "the clipboard's owner has gone");
        }
    }

    /// A scene copied `text`: it is the session's clipboard.
    /// `state::tests::real_client::exchange::what_a_scene_copied_is_pasted_into_an_application`.
    fn copied(&mut self, text: String) {
        let display = self.display_handle.clone();
        self.exchange.clipboards += 1;
        self.exchange.same = true;
        if text.is_empty() {
            self.exchange.offered = None;
            clear_data_device_selection(&display, &self.seat);
            self.offer_to_x11(SelectionTarget::Clipboard, None);
            return;
        }
        let text: Arc<str> = text.into();
        let mimes: Vec<String> = TEXTS.iter().map(|name| (*name).to_owned()).collect();
        self.exchange.offered = Some(Offered::Scene(Arc::clone(&text)));
        set_data_device_selection(&display, &self.seat, mimes.clone(), Held::Scene(text));
        self.offer_to_x11(SelectionTarget::Clipboard, Some(mimes));
    }

    /// Write what a scene copied for whoever asks, if that is what the
    /// clipboard is.
    pub(crate) fn serve_scenes_clipboard(&mut self, fd: OwnedFd) -> Result<(), OwnedFd> {
        let Some(Offered::Scene(text)) = self.exchange.offered.as_ref() else {
            return Err(fd);
        };
        let bytes = Arc::from(text.as_bytes());
        self.exchange.write(fd, bytes);
        Ok(())
    }

    /// An application's drag has begun.
    pub(crate) fn application_drags(&mut self, source: Option<&WlDataSource>) {
        let mimes = source
            .and_then(|source| with_source_metadata(source, |meta| meta.mime_types.clone()).ok())
            .unwrap_or_default();
        self.carry(
            Carried::Client(source.cloned()),
            Dragged {
                mimes,
                ..Dragged::default()
            },
            source.is_some(),
        );
    }

    fn carry(&mut self, carried: Carried, dragged: Dragged, told: bool) {
        if let Some(before) = self.exchange.drag.take()
            && let Some(over) = before.over.as_ref()
        {
            self.leave_drag(over);
        }
        if !told {
            return;
        }
        self.exchange.drags += 1;
        self.exchange.drag = Some(Drag {
            carried,
            dragged,
            number: self.exchange.drags,
            at: Point::default(),
            over: None,
            asked: false,
            coming: 0,
            end: None,
        });
    }

    /// A drag moved to `at`, over `under`. Where a `DropArea` of a scene's is
    /// over every application there, it is the scene that is told, and nobody
    /// else: what is returned is what is left for the applications.
    /// `state::tests::real_client::exchange::a_file_dragged_out_of_an_application_is_dropped_in_a_scene`.
    pub(crate) fn drag_over(
        &mut self,
        at: Point<f64, Logical>,
        under: Option<(WlSurface, Point<f64, Logical>)>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if !self.exchange.dragging() || self.lock.is_some() {
            return under;
        }
        let over = self
            .surface_claiming(true, at, Asking::Drop)
            .or_else(|| self.surface_claiming(false, at, Asking::Drop))
            .map(|(output, surface, area)| Over {
                surface,
                output,
                area,
            });
        self.ask_for_dragged(over.is_some());
        let Some(drag) = self.exchange.drag.as_mut() else {
            return under;
        };
        drag.at = at;
        let before = std::mem::replace(&mut drag.over, over.clone());
        if let Some(before) = before
            && over
                .as_ref()
                .is_none_or(|over| over.surface != before.surface || over.output != before.output)
        {
            self.leave_drag(&before);
        }
        let Some(over) = over else {
            return under;
        };
        self.tell_scene_drag(&over, DragKind::Over);
        None
    }

    /// Ask the application for its files and its text, the first time its
    /// drag is over a scene.
    fn ask_for_dragged(&mut self, over: bool) {
        let source = match self.exchange.drag.as_mut() {
            Some(drag) if over && !drag.asked => {
                drag.asked = true;
                match &drag.carried {
                    Carried::Client(source) => source.clone(),
                    Carried::Scene { .. } => None,
                }
            }
            _ => None,
        };
        let Some(source) = source.filter(|source| source.alive()) else {
            return;
        };
        let mimes = self
            .exchange
            .drag
            .as_ref()
            .map(|drag| drag.dragged.mimes.clone())
            .unwrap_or_default();
        let wanted = [
            (What::DragText, text_mime(&mimes)),
            (
                What::DragUris,
                mimes.iter().any(|mime| mime == URIS).then_some(URIS),
            ),
        ];
        for (what, mime) in wanted {
            let Some(mime) = mime else { continue };
            if let Some(writer) = self.exchange.read(what) {
                source.send(mime.to_owned(), writer.as_fd());
                if let Some(drag) = self.exchange.drag.as_mut() {
                    drag.coming += 1;
                }
            }
        }
    }

    fn tell_scene_drag(&mut self, over: &Over, kind: DragKind) -> bool {
        let modifiers = self
            .seat
            .get_keyboard()
            .map(|keyboard| crate::qml::keys::qt_modifiers(&keyboard.modifier_state()))
            .unwrap_or_default();
        // Qt's left button, which a drag is made with.
        let buttons = u32::from(kind == DragKind::Over);
        self.redraw = true;
        let Some(drag) = self.exchange.drag.as_ref() else {
            return false;
        };
        // Where it is on a scene that stands in space.
        let at = self
            .on_scene(over.surface, &over.output, over.area, drag.at)
            .map_or(drag.at, |on| on.at);
        self.surfaces.get_mut(over.surface).is_some_and(|surface| {
            surface.drag(
                &over.output,
                over.area,
                at,
                kind,
                &drag.dragged,
                (buttons, modifiers),
            )
        })
    }

    fn leave_drag(&mut self, over: &Over) {
        self.redraw = true;
        if let Some(surface) = self.surfaces.get_mut(over.surface) {
            surface.drag(
                &over.output,
                over.area,
                Point::default(),
                DragKind::Leave,
                &Dragged::default(),
                (0, 0),
            );
        }
    }

    /// Whether a scene is what a drag is over now, which takes it if it is let
    /// go here.
    pub(crate) fn drag_over_scene(&self) -> bool {
        self.exchange
            .drag
            .as_ref()
            .is_some_and(|drag| drag.over.is_some())
    }

    /// The drag was let go, heard from inside smithay's grab: acted on in
    /// [`Self::settle_drag`], once the grab has returned.
    pub(crate) fn drag_let_go(&mut self) {
        if let Some(drag) = self.exchange.drag.as_mut()
            && drag.end.is_none()
        {
            drag.end = Some(End::LetGo);
        }
    }

    /// What applications say of a drag a scene began.
    pub(crate) fn application_drag_ended(&mut self, finished: bool) {
        if let Some(drag) = self.exchange.drag.as_mut() {
            drag.end = Some(if finished {
                End::Finished
            } else {
                End::Refused
            });
        }
    }

    pub(crate) fn drag_chose(&mut self, chosen: DndAction) {
        if let Some(Drag {
            carried: Carried::Scene { action, .. },
            ..
        }) = self.exchange.drag.as_mut()
        {
            *action = chosen;
        }
    }

    /// Write what a scene drags for the application it was dropped on.
    /// `state::tests::real_client::exchange::a_file_dragged_out_of_a_scene_is_dropped_on_an_application`.
    pub(crate) fn serve_drag(&mut self, mime: &str, fd: OwnedFd) {
        let Some(drag) = self.exchange.drag.as_ref() else {
            return;
        };
        let what = if mime == URIS {
            drag.dragged.uris.as_ref()
        } else {
            drag.dragged.text.as_ref()
        };
        if let Some(bytes) = what.map(|text| Arc::from(text.as_bytes())) {
            self.exchange.write(fd, bytes);
        }
    }

    /// A drag that was let go: over a scene it is dropped there, once what
    /// it carries has come, and a scene that began it is told how it went.
    fn settle_drag(&mut self) {
        let Some(drag) = self.exchange.drag.as_ref() else {
            return;
        };
        let Some(end) = drag.end else { return };
        let mut done = None;
        if let Some(over) = drag.over.clone() {
            if drag.coming > 0 {
                return;
            }
            let taken = self.tell_scene_drag(&over, DragKind::Drop);
            done = Some(if taken { "copy" } else { "" });
        } else if matches!(drag.carried, Carried::Client(_)) {
            done = Some("");
        }
        let Some(drag) = self.exchange.drag.as_ref() else {
            return;
        };
        let Carried::Scene { ask, action } = &drag.carried else {
            self.exchange.drag = None;
            return;
        };
        let done = match (done, end) {
            (Some(done), _) => done,
            (None, End::Refused) => "",
            (None, End::Finished) if *action == DndAction::Move => "move",
            (None, End::Finished) => "copy",
            // The application has it and is reading it.
            (None, End::LetGo) => return,
        };
        let ask = *ask;
        self.exchange.drag = None;
        self.data
            .answer(ask, Ok(Some(Json::Text(done.to_owned()).render())));
        self.redraw = true;
    }

    /// Two fingers on a touchpad: the scene under the pointer as they come
    /// down hears them until they lift, a scale being how large against then.
    /// `state::tests::real_client::exchange::a_touchpad_pinch_is_the_scenes_it_began_over`.
    pub(crate) fn scene_pinch(&mut self, pinch: Pinch, fingers: u32) {
        if pinch == Pinch::Begin {
            self.exchange.pinched = None;
            let Some(at) = self
                .seat
                .get_pointer()
                .map(|pointer| pointer.current_location())
                .filter(|_| self.lock.is_none())
            else {
                return;
            };
            self.exchange.pinched = self
                .grab_at(at)
                .map(|(grab, _)| (grab.output, grab.surface, grab.area))
                .or_else(|| self.surface_claiming(true, at, Asking::Press))
                .or_else(|| self.surface_claiming(false, at, Asking::Press))
                .map(|(output, surface, area)| {
                    let over = Over {
                        surface,
                        output,
                        area,
                    };
                    (over, fingers, 1.0)
                });
        }
        let Some((over, fingers, last)) = self.exchange.pinched.as_mut() else {
            return;
        };
        let (over, fingers) = (over.clone(), *fingers);
        let told = match pinch {
            Pinch::Update { scale, degrees } => {
                let since = if *last > 0.0 { scale / *last } else { 1.0 };
                *last = scale;
                Pinch::Update {
                    scale: since,
                    degrees,
                }
            }
            Pinch::Begin | Pinch::End => pinch,
        };
        if pinch == Pinch::End {
            self.exchange.pinched = None;
        }
        let at = self
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .unwrap_or_default();
        let time = u64::try_from(self.clock.now().as_millis()).unwrap_or(u64::MAX);
        let at = self
            .on_scene(over.surface, &over.output, over.area, at)
            .map_or(at, |on| on.at);
        if let Some(surface) = self.surfaces.get_mut(over.surface) {
            surface.pinch(&over.output, over.area, at, told, fingers, time);
        }
        self.redraw = true;
    }

    /// Whether `ask` is a scene's `Solium.startDrag`, which is begun here.
    /// `state::tests::real_client::exchange::a_file_dragged_out_of_a_scene_is_dropped_on_an_application`.
    pub(crate) fn scene_drags(&mut self, ask: &Ask) -> bool {
        if ask.action != START_DRAG {
            return false;
        }
        self.data.asked(ask.id);
        if let Err(why) = self.start_scene_drag(ask) {
            self.data.answer(ask.id, Err(why.to_owned()));
        }
        self.redraw = true;
        true
    }

    fn start_scene_drag(&mut self, ask: &Ask) -> Result<(), &'static str> {
        let text = ask.data.get("text").and_then(Json::as_str);
        let uris = match ask.data.get("uris") {
            Some(Json::List(uris)) => uris
                .iter()
                .filter_map(Json::as_str)
                .map(|uri| format!("{uri}\r\n"))
                .collect::<String>(),
            _ => String::new(),
        };
        let mut mimes = Vec::new();
        if !uris.is_empty() {
            mimes.push(URIS.to_owned());
        }
        if text.is_some() {
            mimes.extend(TEXTS.iter().map(|name| (*name).to_owned()));
        }
        if mimes.is_empty() {
            return Err("a drag carries `text`, `uris` or both");
        }
        if self.lock.is_some() || self.exchange.dragging() {
            return Err("nothing can be dragged now");
        }
        // What holds it: the press the scene has, or a finger on it.
        let pressed = self.scene_press.is_some();
        let finger = self
            .touches
            .iter()
            .filter(|(_, contact)| contact.on_a_scene())
            .map(|(slot, contact)| (*slot, contact.place()))
            .find(|(_, (output, _))| ask.monitor.is_empty() || *output == ask.monitor)
            .map(|(slot, (_, location))| (slot, location));
        if !pressed && finger.is_none() {
            return Err("a drag begins while the item is pressed");
        }
        let metadata = SourceMetadata {
            mime_types: mimes.clone(),
            dnd_action: DndAction::Copy | DndAction::Move,
        };
        let dragged = Dragged {
            mimes,
            text: text.map(str::to_owned),
            uris: (!uris.is_empty()).then_some(uris),
        };
        if self.hosted_grab.is_some() {
            self.dismiss_hosted_grab();
        }
        let (display, seat) = (self.display_handle.clone(), self.seat.clone());
        let serial = SERIAL_COUNTER.next_serial();
        let carried = Carried::Scene {
            ask: ask.id,
            action: DndAction::Copy,
        };
        if pressed {
            let location = self
                .seat
                .get_pointer()
                .map(|pointer| pointer.current_location())
                .unwrap_or_default();
            self.let_go_of_scene_press();
            self.carry(carried, dragged, true);
            let start = pointer::GrabStartData {
                focus: None,
                // The left button; any one it is held by lets it go.
                button: 0x110,
                location,
            };
            start_dnd(&display, &seat, self, serial, Some(start), None, metadata);
        } else if let Some((slot, location)) = finger {
            crate::input::touch::take_from_scene(self, slot);
            self.carry(carried, dragged, true);
            let start = touch::GrabStartData {
                focus: None,
                slot: u32::try_from(slot).ok().into(),
                location,
            };
            start_dnd(&display, &seat, self, serial, None, Some(start), metadata);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{TEXTS, text_mime};

    /// **A text is asked for by the surest name it is offered by**, and what
    /// is offered as no text is not asked for.
    #[test]
    fn a_text_is_asked_for_by_the_surest_name() {
        let of = |mimes: &[&str]| {
            let mimes: Vec<String> = mimes.iter().map(|mime| (*mime).to_owned()).collect();
            text_mime(&mimes).map(str::to_owned)
        };
        assert_eq!(
            of(&["STRING", "text/plain", "text/plain;charset=utf-8"]).as_deref(),
            Some(TEXTS[0])
        );
        assert_eq!(of(&["STRING", "image/png"]).as_deref(), Some("STRING"));
        assert_eq!(of(&["image/png", "text/html"]), None);
    }
}
