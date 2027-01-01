//! The events the compositor tells the window manager: each entry point
//! `state/` calls builds one [`wire::Event`] and sends it in a
//! [`wire::Batch`] with what changed since the last.
//!
//! What an entry point hands back is the [`wire::Answer`] as an [`Outcome`]
//! when it came in time ([`crate::wm::Scripts`] says how long that is), and
//! otherwise the compositor's own answer: nothing, for most, and where an
//! event's answer decides what becomes of it (a key, a wheel turn, a new
//! window), what its entry point says. The window manager's own is applied
//! when it comes.

use solium_wm_protocol as wire;

use crate::script::*;
use crate::wm::{Scripts, Wait};
use solium_wm_protocol::Ask;

impl Scripts {
    /// Run whatever a key combination is bound to. Handled when a binding
    /// ran; an unbound key, or one whose binding failed, belongs to the
    /// focused client.
    ///
    /// At the lock screen, nothing the answer asks that reaches past the
    /// lock is applied, whatever the window manager let through.
    ///
    /// Unanswered in time, a bound key is the window manager's all the same:
    /// it is not typed into the focused client, and what its binding asks
    /// for is applied when it comes.
    pub(crate) fn key(&mut self, combo: &str, snapshot: Snapshot) -> Outcome {
        let locked = snapshot.locked;
        let event = wire::Event::Key(self.spelled(combo));
        match self.event(Some(snapshot), event, Wait::Frame, locked, false) {
            Some((_, outcome)) => outcome,
            None => Outcome {
                handled: self.has_binding(combo),
                ..Outcome::default()
            },
        }
    }

    /// The window manager's first moment: what it asked for as it loaded
    /// has been applied, and this tells it the desktop as that left it.
    /// Sent whatever it listens to, since a window manager that has heard
    /// nothing yet knows of no monitor to put anything on.
    pub(crate) fn started(&mut self, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Startup)
    }

    /// Tell scripts a window has appeared.
    ///
    /// Every listener runs. Returns whether any of them did: nothing happening
    /// is a valid answer, and the compositor then uses its own plain animation
    /// rather than leaving a window to pop into existence.
    ///
    /// Unanswered in time, the window gets the compositor's plain placement,
    /// and the window manager's moves it from there.
    pub(crate) fn opened(&mut self, id: u64, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Opened(id))
    }

    /// A window went fullscreen, or left it: `(id, entering)`. Its answer
    /// carries the motion the change is drawn with: the compositor's own
    /// when it is late.
    pub(crate) fn fullscreen(&mut self, id: u64, entering: bool, snapshot: Snapshot) -> Outcome {
        self.change(
            snapshot,
            wire::Event::Fullscreen(wire::WindowChange { id, entering }),
        )
    }

    /// A window was maximised, or let out of it: `(id, entering)`, as
    /// [`Self::fullscreen`] is told.
    pub(crate) fn maximize(&mut self, id: u64, entering: bool, snapshot: Snapshot) -> Outcome {
        self.change(
            snapshot,
            wire::Event::Maximize(wire::WindowChange { id, entering }),
        )
    }

    /// A press while a mode holds input.
    pub(crate) fn click(&mut self, x: f64, y: f64, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Click(wire::Point { x, y }))
    }

    /// A finger, routed to the scripts.
    pub(crate) fn touch(&mut self, event: TouchEvent, snapshot: Snapshot) -> Outcome {
        self.notice(
            snapshot,
            wire::Event::Touch(wire::TouchEvent {
                kind: event.kind.to_owned(),
                slot: event.slot,
                x: event.x,
                y: event.y,
                output: event.output,
                target: event.target.to_owned(),
                window: event.window,
                control: event.control,
                edges: event.edges.map(str::to_owned),
                time: event.time,
                t: event.t,
                vx: event.velocity.0,
                vy: event.velocity.1,
            }),
        )
    }

    /// Focus moved to a window: `(id, source, changed)`, `source` the word
    /// of what moved it.
    pub(crate) fn focused(
        &mut self,
        id: u64,
        source: FocusSource,
        changed: bool,
        snapshot: Snapshot,
    ) -> Outcome {
        self.send(
            snapshot,
            wire::Event::Focused(wire::FocusMoved {
                id,
                cause: crate::wm::convert::focus_cause(source),
                changed,
            }),
        )
    }

    /// The keyboard's layout or a lock changed: `changed` says which.
    pub(crate) fn keyboard_changed(
        &mut self,
        changed: &'static str,
        snapshot: Snapshot,
    ) -> Outcome {
        self.send(snapshot, wire::Event::KeyboardChanged(changed.to_owned()))
    }

    /// The session locked, or unlocked: `state` says which.
    pub(crate) fn lock_changed(&mut self, state: &'static str, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::LockChanged(state.to_owned()))
    }

    /// A text field took the keyboard, moved its caret, or let go.
    pub(crate) fn text_input(&mut self, why: &'static str, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::TextInput(why.to_owned()))
    }

    /// A window asked to be activated, and why.
    pub(crate) fn activated(&mut self, id: u64, why: &'static str, snapshot: Snapshot) -> Outcome {
        self.send(
            snapshot,
            wire::Event::Activated(wire::Activation {
                id,
                why: why.to_owned(),
            }),
        )
    }

    /// A window's title, or its application's name, changed.
    pub(crate) fn renamed(&mut self, id: u64, snapshot: Snapshot) -> Outcome {
        self.notice(snapshot, wire::Event::Renamed(id))
    }

    /// A window's application drew it at a size of its own, and the window
    /// has taken it: the size, frame included.
    pub(crate) fn sized(&mut self, id: u64, size: (i32, i32), snapshot: Snapshot) -> Outcome {
        let size = wire::Size {
            w: size.0,
            h: size.1,
        };
        self.send(snapshot, wire::Event::Sized(wire::WindowSize { id, size }))
    }

    /// A window's own resize moved an edge to `edge_at`.
    ///
    /// A layout that takes it moves a seam, and the compositor resizes the
    /// window itself when none does. Unanswered in time, it is taken as the
    /// last one was, a drag being a run of them.
    pub(crate) fn resized(
        &mut self,
        id: u64,
        edge_at: (f64, f64),
        sides: (Option<&'static str>, Option<&'static str>),
        snapshot: Snapshot,
    ) -> Outcome {
        let event = wire::Event::Resized(wire::Resized {
            id,
            x: edge_at.0,
            y: edge_at.1,
            horizontal: sides.0.map(str::to_owned),
            vertical: sides.1.map(str::to_owned),
        });
        match self.event(Some(snapshot), event, Wait::Frame, false, false) {
            Some((_, outcome)) => {
                self.took.resize = outcome.handled && !outcome.commands.is_empty();
                outcome
            }
            None => Outcome {
                handled: self.took.resize,
                ..Outcome::default()
            },
        }
    }

    /// A seam of a tree the window manager arranged was left here.
    pub(crate) fn seam_moved(
        &mut self,
        key: String,
        id: u64,
        shares: Vec<f64>,
        snapshot: Snapshot,
    ) -> Outcome {
        self.send(
            snapshot,
            wire::Event::SeamMoved(wire::SeamMoved { key, id, shares }),
        )
    }

    pub(crate) fn closed(&mut self, id: u64, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Closed(id))
    }

    pub(crate) fn closing(&mut self, id: u64, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Closing(id))
    }

    pub(crate) fn close_landed(&mut self, id: u64, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::CloseLanded(id))
    }

    pub(crate) fn refused(&mut self, id: u64, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Refused(id))
    }

    /// A notification arriving, for `notification` to decide its
    /// fate; `None` when no decider said anything.
    ///
    /// Unanswered in time, nothing was decided, and the notification is
    /// shown as one nobody decided about is.
    pub(crate) fn notification_decision(
        &mut self,
        arrival: &crate::json::Json,
        snapshot: Snapshot,
    ) -> (Option<crate::json::Json>, Outcome) {
        let event = wire::Event::Notification(arrival.render());
        let (decision, outcome) = self
            .event(Some(snapshot), event, Wait::Frame, false, false)
            .unwrap_or_default();
        (
            decision.and_then(|text| crate::json::Json::parse(&text)),
            outcome,
        )
    }

    /// Something happened to a notification (#346): `added`, `replaced`,
    /// `closed`, `invoked`, `dnd` or `owner`, for `notifications`.
    pub(crate) fn notifications_event(
        &mut self,
        event: &crate::json::Json,
        snapshot: Snapshot,
    ) -> Outcome {
        self.notice(snapshot, wire::Event::Notifications(event.render()))
    }

    pub(crate) fn audio_event(&mut self, event: &crate::json::Json, snapshot: Snapshot) -> Outcome {
        self.notice(snapshot, wire::Event::Audio(event.render()))
    }

    pub(crate) fn tray_event(&mut self, event: &crate::json::Json, snapshot: Snapshot) -> Outcome {
        self.notice(snapshot, wire::Event::Tray(event.render()))
    }

    pub(crate) fn media_event(&mut self, event: &crate::json::Json, snapshot: Snapshot) -> Outcome {
        self.notice(snapshot, wire::Event::Media(event.render()))
    }

    /// Something changed in one of the machine's own services, or an action
    /// on it was refused (#167).
    pub(crate) fn service_event(
        &mut self,
        name: &str,
        event: &crate::json::Json,
        snapshot: Snapshot,
    ) -> Outcome {
        self.notice(
            snapshot,
            wire::Event::Service(wire::ServiceEvent {
                name: name.to_owned(),
                event: event.render(),
            }),
        )
    }

    /// The notifications of the configuration's own that are gone, whose
    /// action functions are let go.
    pub(crate) fn notify_forget(&mut self, tokens: &[u64]) {
        let event = wire::Event::NotifyForget(tokens.to_vec());
        // Nothing to apply: what it asked for while forgetting, if
        // anything, is applied with the next answer.
        if let Some((_, outcome)) = self.event(None, event, Wait::Frame, false, false) {
            self.late.push_back(crate::wm::Late {
                outcome,
                change: false,
            });
        }
    }

    /// One of the configuration's own notifications was acted on.
    pub(crate) fn notify_action(&mut self, token: u64, key: &str, snapshot: Snapshot) -> Outcome {
        self.send(
            snapshot,
            wire::Event::NotifyAction(wire::NotifyChosen {
                token,
                key: key.to_owned(),
            }),
        )
    }

    pub(crate) fn minimized(&mut self, id: u64, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Minimized(id))
    }

    pub(crate) fn unminimized(&mut self, id: u64, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Unminimized(id))
    }

    pub(crate) fn monitors_changed(&mut self, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::MonitorsChanged)
    }

    pub(crate) fn problems_changed(&mut self, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::ProblemsChanged)
    }

    pub(crate) fn restored(&mut self, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Restored)
    }

    /// An action a window's frame sent, with its data.
    pub(crate) fn frame_action(
        &mut self,
        id: u64,
        name: &str,
        data: &crate::json::Json,
        snapshot: Snapshot,
    ) -> Outcome {
        self.send(
            snapshot,
            wire::Event::FrameAction(wire::FrameAction {
                id,
                action: name.to_owned(),
                data: data.render(),
            }),
        )
    }

    /// An action a scene sent with `Solium.send`, with its data.
    pub(crate) fn surface_action(
        &mut self,
        name: &str,
        action: &str,
        data: &crate::json::Json,
        snapshot: Snapshot,
    ) -> Outcome {
        self.send(
            snapshot,
            wire::Event::SurfaceAction(wire::SurfaceAction {
                surface: name.to_owned(),
                action: action.to_owned(),
                data: data.render(),
            }),
        )
    }

    /// What `act` attempts came to.
    pub(crate) fn attempts_settled(&mut self, settled: &[Settled], snapshot: Snapshot) -> Outcome {
        self.send(
            snapshot,
            wire::Event::AttemptsSettled(
                settled
                    .iter()
                    .map(|each| wire::Settled {
                        attempt: each.attempt,
                        ok: each.ok,
                        reason: each.reason.map(str::to_owned),
                    })
                    .collect(),
            ),
        )
    }

    /// What `run{}`'s programs printed, and how they ended.
    pub(crate) fn runs_heard(
        &mut self,
        heard: &[crate::runs::Heard],
        snapshot: Snapshot,
    ) -> Outcome {
        use crate::runs::{Heard, Stream};
        let heard = heard
            .iter()
            .map(|each| match each {
                Heard::Line {
                    id,
                    stream: Stream::Stdout,
                    line,
                } => wire::RunHeard::Stdout(wire::RunLine {
                    id: *id,
                    line: line.clone(),
                }),
                Heard::Line {
                    id,
                    stream: Stream::Stderr,
                    line,
                } => wire::RunHeard::Stderr(wire::RunLine {
                    id: *id,
                    line: line.clone(),
                }),
                Heard::Done { id, ended } => wire::RunHeard::Done(wire::RunEnded {
                    id: *id,
                    code: ended.code,
                    signal: ended.signal,
                    timed_out: ended.timed_out,
                    truncated: ended.truncated,
                    stdout: ended.stdout.clone(),
                    stderr: ended.stderr.clone(),
                    error: ended.error.clone(),
                }),
            })
            .collect();
        self.notice(snapshot, wire::Event::Runs(heard))
    }

    /// The timers due, each with whether this is its last time.
    pub(crate) fn timers_due(&mut self, due: &[(u64, bool)], snapshot: Snapshot) -> Outcome {
        self.notice(
            snapshot,
            wire::Event::Timers(
                due.iter()
                    .map(|(id, last)| wire::TimerDue {
                        id: *id,
                        last: *last,
                    })
                    .collect(),
            ),
        )
    }

    /// A program called with `solium msg` (#476): call `id`, of the name it
    /// gave, or of none to be told the names there are. Answered by
    /// `answer-call`, in time or not.
    pub(crate) fn called(
        &mut self,
        id: u64,
        name: Option<String>,
        arguments: Vec<String>,
        snapshot: Snapshot,
    ) -> Outcome {
        self.notice(
            snapshot,
            wire::Event::Called(wire::Call {
                id,
                name,
                arguments,
            }),
        )
    }

    /// A scene asked for something and waits (#474): answered by
    /// `answer-scene`, in time or not.
    pub(crate) fn scene_asked(
        &mut self,
        ask: crate::qml::data::Ask,
        snapshot: Snapshot,
    ) -> Outcome {
        self.notice(
            snapshot,
            wire::Event::SceneAsked(wire::SceneAsk {
                id: ask.id,
                monitor: ask.monitor,
                action: ask.action,
                data: ask.data.render(),
            }),
        )
    }

    /// What the configuration's reads, writes and watches came to (#473),
    /// in the order heard.
    pub(crate) fn files_heard(
        &mut self,
        heard: &[crate::files::Heard],
        snapshot: Snapshot,
    ) -> Outcome {
        use crate::files::{Heard, Kind};
        let heard = heard
            .iter()
            .map(|each| match each {
                Heard::Read { id, result } => wire::FileHeard::Read(wire::ReadEnded {
                    id: *id,
                    outcome: match result {
                        Ok(data) => wire::ResultBytes::Ok(data.clone()),
                        Err(err) => wire::ResultBytes::Error(err.clone()),
                    },
                }),
                Heard::Wrote { id, error } => wire::FileHeard::Wrote(wire::WriteEnded {
                    id: *id,
                    error: error.clone(),
                }),
                Heard::Watched { id, kind, path } => wire::FileHeard::Watched(wire::WatchHeard {
                    id: *id,
                    change: match kind {
                        Kind::Changed => wire::FileChange::Changed,
                        Kind::Created => wire::FileChange::Created,
                        Kind::Removed => wire::FileChange::Removed,
                    },
                    path: path.clone(),
                }),
                Heard::WatchEnded { id } => wire::FileHeard::WatchEnded(*id),
            })
            .collect();
        self.notice(snapshot, wire::Event::Files(heard))
    }

    pub(crate) fn relayout(&mut self, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Relayout)
    }

    /// How a drag of `id` has got on.
    pub(crate) fn dragged(
        &mut self,
        id: u64,
        phase: &'static str,
        x: f64,
        y: f64,
        snapshot: Snapshot,
    ) -> Outcome {
        self.notice(
            snapshot,
            wire::Event::Dragged(wire::PointerMove {
                id,
                phase: phase.to_owned(),
                x,
                y,
            }),
        )
    }

    /// How a resize of `id` has got on.
    pub(crate) fn resizing(
        &mut self,
        id: u64,
        phase: &'static str,
        x: f64,
        y: f64,
        snapshot: Snapshot,
    ) -> Outcome {
        self.notice(
            snapshot,
            wire::Event::Resizing(wire::PointerMove {
                id,
                phase: phase.to_owned(),
                x,
                y,
            }),
        )
    }

    pub(crate) fn dropped(&mut self, id: u64, x: f64, y: f64, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::Dropped(wire::Dropped { id, x, y }))
    }

    /// A modified wheel turn, offered to the scripts.
    ///
    /// One nobody takes goes on to the window under the pointer. Unanswered
    /// in time, it is taken as the last one was, a scroll being a run of
    /// them.
    pub(crate) fn scrolled(&mut self, dx: f64, dy: f64, snapshot: Snapshot) -> Outcome {
        let event = wire::Event::Scrolled(wire::Scrolled { dx, dy });
        match self.event(Some(snapshot), event, Wait::Frame, false, false) {
            Some((_, outcome)) => {
                self.took.scroll = outcome.handled;
                outcome
            }
            None => Outcome {
                handled: self.took.scroll,
                ..Outcome::default()
            },
        }
    }

    /// What an application asks of its own window: handled when the window
    /// manager takes it on itself. Unanswered in time, it is taken as the
    /// last of its kind was, and the first is the compositor's to do.
    /// `script::tests::waits::a_late_request_is_taken_as_the_last_of_its_kind_was`.
    pub(crate) fn requested(
        &mut self,
        id: u64,
        what: wire::Request,
        snapshot: Snapshot,
    ) -> Outcome {
        let kind = what.case();
        let event = wire::Event::Requested(wire::ClientRequest { id, what });
        match self.event(Some(snapshot), event, Wait::Frame, false, false) {
            Some((_, outcome)) => {
                self.took.requests.insert(kind, outcome.handled);
                outcome
            }
            None => Outcome {
                handled: self.took.requests.get(kind).copied().unwrap_or_default(),
                ..Outcome::default()
            },
        }
    }

    /// The key or button of a binding came up.
    pub(crate) fn key_released(&mut self, combo: &str, snapshot: Snapshot) -> Outcome {
        let event = wire::Event::KeyReleased(self.spelled(combo));
        self.told(snapshot, event)
    }

    /// The window manager's own pointer operation: what it did, where the
    /// pointer is, and how far it went in all.
    pub(crate) fn operation(
        &mut self,
        phase: wire::OperationPhase,
        (x, y): (f64, f64),
        (dx, dy): (f64, f64),
        snapshot: Snapshot,
    ) -> Outcome {
        let event = wire::Event::Operation(wire::OperationTold {
            phase,
            x,
            y,
            dx,
            dy,
        });
        self.told(snapshot, event)
    }

    /// The pointer is over another window, or none, and somewhere else.
    pub(crate) fn pointer(
        &mut self,
        over: Option<Option<u64>>,
        at: Option<(f64, f64)>,
        snapshot: Snapshot,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        let events = [
            over.map(wire::Event::PointerOver),
            at.map(|(x, y)| wire::Event::PointerMoved(wire::Point { x, y })),
        ];
        for event in events.into_iter().flatten() {
            let told = self.told(snapshot.clone(), event);
            outcome.commands.extend(told.commands);
        }
        outcome
    }

    /// What became of an application's drag and drop, picked up from `source`
    /// and over `target`. `told` has nothing of the data in it, and so this
    /// has not.
    pub(crate) fn drag_and_drop(
        &mut self,
        told: &crate::drag::Told,
        source: Option<u64>,
        target: Option<u64>,
        snapshot: Snapshot,
    ) -> Outcome {
        use crate::drag::Phase;
        let event = wire::Event::DragAndDrop(wire::DragTold {
            phase: match told.phase {
                Phase::Start => wire::DragPhase::Start,
                Phase::Over => wire::DragPhase::Over,
                Phase::Drop => wire::DragPhase::Drop,
                Phase::Cancel => wire::DragPhase::Cancel,
            },
            state: told.state.name().to_owned(),
            action: told.action.name().to_owned(),
            mime_types: told.mime_types.clone(),
            x: told.at.x,
            y: told.at.y,
            icon: told.icon.map(|size| wire::Size {
                w: size.w,
                h: size.h,
            }),
            source,
            target,
        });
        self.notice(snapshot, event)
    }

    /// What the bodies did, each with where it is now.
    pub(crate) fn bodies(
        &mut self,
        told: Vec<(crate::bodies::Of, crate::bodies::Did, crate::script::Rect)>,
        snapshot: Snapshot,
    ) -> Outcome {
        use crate::bodies::{Did, Met};
        let told = told
            .into_iter()
            .map(|(of, did, place)| wire::BodyTold {
                of: named(&of),
                did: match did {
                    Did::Hit { with, speed, at } => wire::BodyDid::Hit(wire::BodyHit {
                        with: match with {
                            Met::Body(other) => wire::BodyMet::Body(named(&other)),
                            Met::Wall(side) => wire::BodyMet::Wall(side.to_owned()),
                            Met::Block(index) => {
                                wire::BodyMet::Block(u32::try_from(index).unwrap_or(u32::MAX))
                            }
                        },
                        speed,
                        x: at.x,
                        y: at.y,
                    }),
                    Did::Rest => wire::BodyDid::Rest(wire::Rect {
                        x: place.x,
                        y: place.y,
                        w: place.w,
                        h: place.h,
                    }),
                    Did::Left => wire::BodyDid::Left,
                    Did::Back => wire::BodyDid::Back,
                },
            })
            .collect();
        self.notice(snapshot, wire::Event::Bodies(told))
    }

    /// A monitor's next frame (`crate::frame_clock`).
    pub(crate) fn frame_coming(&mut self, told: wire::FrameTold, snapshot: Snapshot) -> Outcome {
        self.notice(snapshot, wire::Event::FrameComing(told))
    }

    /// A notice; or at the lock screen, an event whose answer is held to
    /// what a binding may do there, since it is a key's or a button's.
    fn told(&mut self, snapshot: Snapshot, event: wire::Event) -> Outcome {
        if !snapshot.locked {
            return self.notice(snapshot, event);
        }
        self.event(Some(snapshot), event, Wait::Frame, true, false)
            .map(|(_, outcome)| outcome)
            .unwrap_or_default()
    }

    /// Ask for the stores that changed, to save them: every
    /// `files.store_interval` on the compositor's clock.
    pub(crate) fn save_stores(&mut self, snapshot: Snapshot) -> Outcome {
        self.send(snapshot, wire::Event::SaveStores)
    }

    /// [`Self::save_stores`], before the configuration is loaded again and
    /// at the compositor's end: waited for the longest, since nothing comes
    /// after it to apply a late answer.
    pub(crate) fn save_stores_at_last(&mut self, snapshot: Snapshot) -> Outcome {
        self.event(
            Some(snapshot),
            wire::Event::SaveStores,
            Wait::Last,
            false,
            false,
        )
        .map(|(_, outcome)| outcome)
        .unwrap_or_default()
    }

    /// Tell an event nothing waits on (the module's notices): it goes out
    /// with the next batch of them, and what the window manager asks for
    /// in answer is applied when it comes. A test, which waits for every
    /// answer, is told it at once instead.
    fn notice(&mut self, snapshot: Snapshot, event: wire::Event) -> Outcome {
        #[cfg(test)]
        if self.patient {
            return self.send(snapshot, event);
        }
        if self.hears(&event) && !self.down() {
            self.queue(snapshot, event);
        }
        Outcome::default()
    }

    /// Send one event, with what changed since the last batch: its answer,
    /// or an empty one when it is late.
    fn send(&mut self, snapshot: Snapshot, event: wire::Event) -> Outcome {
        self.event(Some(snapshot), event, Wait::Frame, false, false)
            .map(|(_, outcome)| outcome)
            .unwrap_or_default()
    }

    /// Send a window's fullscreen or maximise, whose answer is applied as
    /// one whenever it comes.
    fn change(&mut self, snapshot: Snapshot, event: wire::Event) -> Outcome {
        self.event(Some(snapshot), event, Wait::Frame, false, true)
            .map(|(_, outcome)| outcome)
            .unwrap_or_default()
    }

    /// Send one event in a batch of its own, with what changed since the
    /// last when there is a snapshot to tell it from: its decision and its
    /// outcome when the answer came within `wait`.
    fn event(
        &mut self,
        snapshot: Option<Snapshot>,
        event: wire::Event,
        wait: Wait,
        at_the_lock: bool,
        change: bool,
    ) -> Option<(Option<String>, Outcome)> {
        // An event the window manager does not listen to is not sent, and
        // is answered as one nobody handled: what changed with it goes
        // with the next batch that is.
        if !self.hears(&event) {
            return Some((None, Outcome::default()));
        }
        // The notices before it go first, in a batch of their own: the
        // answer to this one is about this event alone.
        self.fly();
        let batch = self.batch_of(snapshot.as_ref(), vec![event]);
        let answers = self.answers(snapshot);
        self.send_batch(batch, answers, at_the_lock, change, wait)
    }
}

/// Take out of an answer to a binding fired at the lock screen what would
/// reach past the lock (#224): the compositor holds to the rule whatever the
/// window manager does.
pub(crate) fn refuse_past_the_lock(answer: &mut wire::Answer) {
    answer.commands.retain(|command| {
        let reaches = crate::wm::convert::reaches_past_the_lock(command);
        if reaches {
            tracing::warn!(
                ?command,
                "a binding at the lock screen asked past the lock; refused"
            );
        }
        !reaches
    });
}

/// An answer as the compositor applies it: its commands converted in
/// [`crate::wm::convert::commands_of`], whether a mode holds input and the
/// status line read out of them, the motion as the compositor's.
pub(crate) fn outcome_of(answer: wire::Answer) -> Outcome {
    let mut outcome = Outcome {
        handled: answer.handled,
        ..Outcome::default()
    };
    for command in answer.commands {
        match command {
            wire::Command::Grab(grab) => outcome.grab = Some(grab),
            wire::Command::Status(status) => outcome.status = Some(status),
            // Kept by [`Scripts`], not applied: what the window manager
            // declares, what it listens to, and what it keeps.
            wire::Command::Declare(_) | wire::Command::Listen(_) | wire::Command::Keep(_) => {}
            command => outcome
                .commands
                .extend(crate::wm::convert::commands_of(command)),
        }
    }
    outcome.motion = answer
        .motion
        .and_then(|motion| crate::wm::convert::animation(&motion).ok());
    outcome
}

/// The compositor's answers, in the same process: its own predicates over
/// the snapshot a dispatch was handed, when there is one, and the stores'
/// files.
#[derive(Debug)]
pub(crate) struct Answers {
    pub(crate) snapshot: Option<Snapshot>,
    pub(crate) stores: std::rc::Rc<crate::wm::stores::StoreReads>,
}

impl Answers {
    /// Answers over `snapshot`, with stores read for nobody in particular.
    #[cfg(test)]
    pub(crate) fn over(snapshot: Snapshot) -> Self {
        Self {
            snapshot: Some(snapshot),
            stores: std::rc::Rc::default(),
        }
    }
}

/// A body's name on the wire.
fn named(of: &crate::bodies::Of) -> wire::BodyOf {
    match of {
        crate::bodies::Of::Window(id) => wire::BodyOf::Window(*id),
        crate::bodies::Of::Group(name) => wire::BodyOf::Group(name.clone()),
    }
}

impl Ask for Answers {
    fn ask(&self, query: wire::Query) -> Option<wire::Reply> {
        match query {
            // Asked exactly as the compositor asks it, through
            // `crate::state::owns`, the predicate `Solium::window_under`
            // walks with: on a screen that draws the window, and inside what
            // it paints there. No row of a snapshot is what is left of a
            // window whose client has gone, and a minimized window is under
            // no point, even while a present on it plays out (#30).
            wire::Query::WindowAt(wire::WindowAt {
                x,
                y,
                passing: skip,
            }) => {
                let snapshot = self.snapshot.as_ref()?;
                let point = smithay::utils::Point::<f64, smithay::utils::Logical>::from((x, y));
                Some(wire::Reply::Window(
                    snapshot
                        .windows
                        .iter()
                        .find(|window| {
                            Some(window.id) != skip
                                && !window.minimized
                                && crate::state::owns(
                                    window.drawn.slot,
                                    false,
                                    window.drawn.frame,
                                    point,
                                    &snapshot.screens,
                                )
                        })
                        .map(|window| window.id),
                ))
            }
            wire::Query::Styles => Some(wire::Reply::Styles(
                crate::decoration::available()
                    .into_iter()
                    .map(|offered| wire::Style {
                        name: offered.name,
                        kind: match offered.kind {
                            crate::decoration::StyleKind::Bundle => wire::StyleKind::Bundle,
                            crate::decoration::StyleKind::File => wire::StyleKind::File,
                        },
                    })
                    .collect(),
            )),
            wire::Query::Body(of) => {
                let of = crate::wm::convert::body_of(of);
                let seen = self
                    .snapshot
                    .as_ref()?
                    .bodies
                    .iter()
                    .find(|seen| seen.of == of);
                Some(wire::Reply::Body(seen.map(|seen| wire::BodyState {
                    x: seen.state.at.x,
                    y: seen.state.at.y,
                    angle: seen.state.angle.to_degrees(),
                    speed_x: seen.state.speed.x,
                    speed_y: seen.state.speed.y,
                    spin: seen.state.spin.to_degrees(),
                    resting: seen.state.resting,
                    held: seen.held,
                })))
            }
            wire::Query::Store(wire::StoreRead { name, max }) => {
                Some(wire::Reply::Store(self.stores.read(&name, max)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use solium_wm_protocol as wire;

    /// A window manager that lets a binding at the lock act on a window is
    /// refused by the compositor: the rule is not the window manager's to
    /// keep.
    #[test]
    fn the_compositor_refuses_what_reaches_past_the_lock_whatever_the_window_manager_sends() {
        let mut answer = wire::Answer {
            serial: 1,
            handled: true,
            commands: vec![
                wire::Command::Close(7),
                wire::Command::Act(wire::Act {
                    attempt: 1,
                    action: "audio.mute".to_owned(),
                    data: "{}".to_owned(),
                    cause: wire::FocusCause::Binding,
                }),
                wire::Command::Quit,
            ],
            motion: None,
            decision: None,
        };
        super::refuse_past_the_lock(&mut answer);
        assert_eq!(
            answer.commands,
            [wire::Command::Act(wire::Act {
                attempt: 1,
                action: "audio.mute".to_owned(),
                data: "{}".to_owned(),
                cause: wire::FocusCause::Binding,
            })]
        );
    }
}
