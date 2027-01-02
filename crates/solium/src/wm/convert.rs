//! The protocol's commands as the compositor's own, converted in this one
//! place so that what a window manager asks for is applied as a script's
//! request always was.

use solium_wm_protocol as wire;

/// A settings document off the wire as the compositor's own, or why it is
/// not one: a node index past the end, a table that holds itself, or a node
/// in two tables, which a few hundred bytes of would be read as billions.
pub(crate) fn doc(nodes: &[wire::DocNode]) -> Result<crate::script::Doc, String> {
    let mut unread = nodes.len();
    doc_at(nodes, 0, 0, &mut unread)
}

/// How deep a document is followed: the depth its Lua conversion allows.
const DOC_DEPTH: usize = 32;

/// `unread` is how many more nodes a tree of these could still have: each
/// is in one table, so none is read twice.
fn doc_at(
    nodes: &[wire::DocNode],
    at: u32,
    depth: usize,
    unread: &mut usize,
) -> Result<crate::script::Doc, String> {
    use crate::script::{Doc, DocTable};
    if depth > DOC_DEPTH {
        return Err(format!("a document nested deeper than {DOC_DEPTH}"));
    }
    let node = usize::try_from(at)
        .ok()
        .and_then(|at| nodes.get(at))
        .ok_or_else(|| format!("a document's node {at} is past its end"))?;
    *unread = unread
        .checked_sub(1)
        .ok_or("a document with a node in two tables")?;
    Ok(match node {
        wire::DocNode::Nil => Doc::Nil,
        wire::DocNode::Boolean(on) => Doc::Bool(*on),
        wire::DocNode::Integer(whole) => Doc::Int(*whole),
        wire::DocNode::Number(number) => Doc::Num(*number),
        wire::DocNode::Text(text) => Doc::Text(text.clone()),
        wire::DocNode::Other(kind) => Doc::Other(other_kind(kind)),
        wire::DocNode::Table(table) => {
            let mut read = DocTable::default();
            for item in &table.list {
                read.list.push(doc_at(nodes, *item, depth + 1, unread)?);
            }
            for field in &table.fields {
                read.fields.insert(
                    field.name.clone(),
                    doc_at(nodes, field.node, depth + 1, unread)?,
                );
            }
            for numbered in &table.numbered {
                read.numbered.insert(
                    numbered.key,
                    doc_at(nodes, numbered.node, depth + 1, unread)?,
                );
            }
            Doc::Table(read)
        }
    })
}

/// A kind of value a setting cannot be, by the name its language gives it,
/// as the `'static` name a [`crate::script::Doc::Other`] holds.
fn other_kind(kind: &str) -> &'static str {
    match kind {
        "function" => "function",
        "userdata" => "userdata",
        "thread" => "thread",
        "lightuserdata" => "lightuserdata",
        "string that is not UTF-8" => "string that is not UTF-8",
        _ => "value",
    }
}

pub(crate) use solium_wm_protocol::lock::reaches_past_the_lock;

#[cfg(test)]
thread_local! {
    /// Each tree a window manager on this thread last arranged, by key: what
    /// a test drags a seam in, as the compositor would.
    static ARRANGED: std::cell::RefCell<
        std::collections::BTreeMap<String, Option<solium_wm_protocol::space::Tree>>,
    > = std::cell::RefCell::default();
}

/// The tree a window manager on this thread last arranged `window` in, and
/// its key.
#[cfg(test)]
pub(crate) fn arranged_holding(window: u64) -> Option<(String, solium_wm_protocol::space::Tree)> {
    ARRANGED.with(|arranged| {
        arranged.borrow().iter().find_map(|(key, tree)| {
            tree.as_ref()
                .filter(|tree| tree.contains(window))
                .map(|tree| (key.clone(), tree.clone()))
        })
    })
}

/// A command off the wire as the compositor's own commands, which may be
/// none, one or several: a settings section becomes the commands that apply
/// it. One that cannot be applied is named in the log and left out.
pub(crate) fn commands_of(command: wire::Command) -> Vec<crate::script::Command> {
    match command {
        wire::Command::Configure(wire::Configure {
            section,
            settings: nodes,
        }) => match doc(&nodes).and_then(|options| configure(&section, &options)) {
            Ok(commands) => commands,
            Err(why) => {
                tracing::warn!(
                    section,
                    why,
                    "a settings section that cannot be read; left as it was"
                );
                Vec::new()
            }
        },
        command => vec![match runtime(command) {
            Ok(command) => command,
            Err(why) => {
                tracing::warn!(why, "a command the compositor cannot apply; left out");
                return Vec::new();
            }
        }],
    }
}

/// A command that acts on the desktop as the compositor's own, or why it
/// cannot be.
fn runtime(command: wire::Command) -> Result<crate::script::Command, String> {
    use crate::script::Command;
    use wire::Command as W;
    Ok(match command {
        W::Close(id) => Command::Close { id },
        W::Unplace(id) => Command::Unplace { id },
        W::ToggleFullscreen(id) => Command::ToggleFullscreen { id },
        W::ToggleMaximize(id) => Command::ToggleMaximize { id },
        W::Minimize(id) => Command::Minimize { id },
        W::Unminimize(id) => Command::Unminimize { id },
        W::ShowMinimized(wire::WindowFlag { id, on: shown }) => {
            Command::ShowMinimized { id, shown }
        }
        W::KeepAbove(wire::KeepAbove { id, on }) => Command::KeepAbove { id, on },
        W::Private(wire::WindowFlag { id, on }) => Command::Private { id, on },
        W::FocusByHand(wire::WindowFlag { id, on }) => Command::FocusByHand { id, on },
        W::Stack(order) => Command::Stack(order),
        W::OperationStart(wire::Operation { cursor, free }) => Command::OperationStart {
            cursor: match cursor {
                None => crate::input::grab::SHAPE,
                Some(name) => name
                    .parse()
                    .map_err(|_| format!("`{name}` is not a cursor's name"))?,
            },
            free,
        },
        W::OperationEnd => Command::OperationEnd,
        W::SetFullscreen(wire::SetFullscreen { id, on, monitor }) => {
            Command::SetFullscreen { id, on, monitor }
        }
        W::Unfocus => Command::Unfocus,
        W::TypeText(text) => Command::TypeText(text),
        W::Border(border) => a_border(border)?,
        W::DragHold(wire::WindowFlag { id, on: held }) => Command::DragHold { id, held },
        W::ResizeHold(wire::WindowFlag { id, on: held }) => Command::ResizeHold { id, held },
        W::DragGrip(grip) => Command::DragGrip {
            id: grip.id,
            along: (
                number("a grip", grip.share_x)?,
                number("a grip", grip.share_y)?,
            ),
            by: (number("a grip", grip.dx)?, number("a grip", grip.dy)?),
        },
        W::Click(wire::Point { x, y }) => Command::Click {
            x: place("a click", x)?,
            y: place("a click", y)?,
        },
        W::Power(wire::Power { monitor, on }) => Command::Power { monitor, on },
        W::Decoration(name) => Command::Decoration { name },
        W::WindowDecoration(wire::WindowDecoration { id, name }) => {
            Command::WindowDecoration { id, name }
        }
        W::SurfaceGone(name) => Command::SurfaceGone(name),
        W::Spawn(mut argv) => {
            if argv.is_empty() {
                return Err("spawn needs a program to run".to_owned());
            }
            let program = argv.remove(0);
            Command::Spawn {
                program,
                args: argv,
            }
        }
        W::Present(present) => Command::Present {
            id: present.id,
            rect: present.rect.map(rect).transpose()?,
            opacity: opacity(present.opacity)?,
            client_opacity: opacity(present.client_opacity)?,
            matrix: present.matrix.map(matrix).transpose()?,
            deform: present.deform.map(deform).transpose()?,
            // An infinite one sorts: over everything, or under it.
            // `script::tests::present::a_depth_or_a_pivot_that_cannot_be_drawn_with_falls_back`.
            z: if present.z.is_nan() {
                return Err("a depth that is no number".to_owned());
            } else {
                present.z
            },
            pivot: (
                number("a pivot", present.pivot.x)?,
                number("a pivot", present.pivot.y)?,
            ),
            animation: animation(&present.motion)?,
            channels: channels(&present.channels, &present.motion)?,
        },
        W::PresentFrom(present) => Command::PresentFrom {
            id: present.id,
            rect: rect(present.rect)?,
            opacity: opacity(present.opacity)?,
            client_opacity: opacity(present.client_opacity)?,
            animation: animation(&present.motion)?,
            channels: channels(&present.channels, &present.motion)?,
            deform: present.deform.map(deform).transpose()?,
        },
        W::Clear(wire::Clear { id, motion }) => Command::Clear {
            id,
            animation: animation(&motion)?,
        },
        W::Group(wire::Group {
            name,
            selection,
            motion,
            parent,
        }) => Command::Group {
            name,
            parent,
            selection: selection.map(|selection| crate::script::Selection {
                windows: selection.windows,
                surfaces: selection.surfaces,
                monitors: selection.monitors,
                on: selection.on,
            }),
            animation: animation(&motion)?,
        },
        W::PresentGroup(wire::PresentGroup {
            name,
            shift,
            motion,
        }) => Command::PresentGroup {
            name,
            to: crate::group::Shift {
                dx: shift.dx,
                dy: shift.dy,
                opacity: shift.opacity,
                matrix: matrix(shift.matrix)?,
                backface: shift.backface,
                ..crate::group::Shift::NONE
            }
            .posed(
                shift
                    .pose
                    .map(pose)
                    .transpose()?
                    .unwrap_or(crate::group::Pose::NONE),
            ),
            animation: animation(&motion)?,
        },
        W::ClearGroup(wire::ClearGroup { name, motion }) => Command::ClearGroup {
            name,
            animation: animation(&motion)?,
        },
        W::Place(place) => Command::Place {
            id: place.id,
            rect: rect(place.rect)?,
            animation: animation(&place.motion)?,
            tile: place.tile,
            moved: place.moved,
        },
        W::World(world) => Command::World(world.name.clone(), space(world)?),
        W::WorldGone(name) => Command::WorldGone(name),
        W::Body(body) => Command::Body(Box::new(a_body(body)?)),
        W::BodyGone(wire::BodyGone { of, motion }) => Command::BodyGone {
            of: body_of(of),
            animation: animation(&motion)?,
        },
        W::Push(wire::Push { of, x, y, spin }) => Command::Push {
            of: body_of(of),
            speed: vector("a push", x, y)?,
            spin: place("a push", spin)?.to_radians(),
        },
        W::FrameClock(wire::FrameClock { monitor, on }) => Command::FrameClock { monitor, on },
        W::Arrange(arrange) => {
            let tree = if arrange.boxes.is_empty() {
                None
            } else {
                Some(
                    solium_wm_protocol::space::Tree::new(&arrange)
                        .map_err(|why| format!("the tree `{}` is not one: {why}", arrange.key))?,
                )
            };
            #[cfg(test)]
            ARRANGED.with(|arranged| {
                arranged
                    .borrow_mut()
                    .insert(arrange.key.clone(), tree.clone());
            });
            Command::Arrange {
                tree,
                animation: animation(&arrange.motion)?,
                moved: arrange.moved,
                key: arrange.key,
            }
        }
        W::Grow(wire::Grow {
            window,
            axis,
            by,
            motion,
        }) => {
            if !by.is_finite() {
                return Err(format!(
                    "growing window {window} by {by}, which is not a share"
                ));
            }
            Command::Grow {
                window,
                axis,
                by,
                animation: animation(&motion)?,
            }
        }
        W::Focus(wire::Focus {
            id,
            cause,
            warp: to,
        }) => Command::Focus {
            id,
            source: focus_source(cause),
            warp: to.map(warp).transpose()?,
        },
        W::Warp(to) => Command::Warp(warp(to)?),
        W::Touch(wire::TouchClaim { slot, action }) => Command::Touch {
            slot,
            action: match action {
                wire::TouchAction::Capture => crate::script::TouchAction::Capture,
                wire::TouchAction::Move(id) => crate::script::TouchAction::Move(id),
                wire::TouchAction::Resize(wire::TouchResize { id, edges }) => {
                    crate::script::TouchAction::Resize(
                        id,
                        resize_edge(&edges).ok_or_else(|| format!("`{edges}` is not an edge"))?,
                    )
                }
            },
        },
        W::Press(wire::PressOn { id, press, cause }) => Command::Press {
            id,
            press: match press {
                wire::Press::Button(button) => crate::script::Press::Button(button),
                wire::Press::Keys(names) => crate::script::Press::Keys(
                    names
                        .iter()
                        .map(|name| keysym(name))
                        .collect::<Result<_, _>>()?,
                ),
            },
            source: focus_source(cause),
        },
        W::Act(wire::Act {
            attempt,
            action,
            data,
            cause,
        }) => Command::Act {
            attempt,
            action,
            data: json(&data)?,
            source: focus_source(cause),
        },
        W::PaneValues(values) => Command::PaneValues(object(&values)?),
        W::FrameValues(wire::FrameValues { id, values }) => Command::FrameValues {
            id,
            fields: object(&values)?,
        },
        W::Surface(surface) => Command::Surface(Box::new(declaration(surface)?)),
        W::RunDetached(mut argv) => {
            if argv.is_empty() {
                return Err("run needs a program to run".to_owned());
            }
            let program = argv.remove(0);
            Command::Run {
                program,
                args: argv,
            }
        }
        W::Run(run) => Command::RunRead(crate::runs::Request {
            id: run.id,
            argv: run.argv,
            cwd: run.cwd,
            env: run
                .env
                .into_iter()
                .map(|change| (change.name, change.value))
                .collect(),
            timeout: duration(run.timeout_ms)?,
            max_output: usize::try_from(run.max_output).unwrap_or(usize::MAX),
            lines: run.lines,
        }),
        W::Timer(timer) => Command::Timer {
            id: timer.id,
            after: duration(timer.after_ms)?,
            period: timer.period_ms.map(duration).transpose()?,
        },
        W::TimerCancel(id) => Command::TimerCancel(id),
        W::FileRead(read) => Command::FileRead(crate::files::ReadRequest {
            id: read.id,
            path: read.path.into(),
            max: usize::try_from(read.max).unwrap_or(usize::MAX),
        }),
        W::FileWrite(write) => Command::FileWrite(crate::files::WriteRequest {
            id: write.id,
            path: write.path.into(),
            data: write.data,
            report: write.report,
        }),
        W::Watch(watch) => Command::Watch {
            id: watch.id,
            path: watch.path.into(),
            shown: watch.shown,
        },
        W::WatchCancel(id) => Command::WatchCancel(id),
        W::Store(wire::Store {
            name,
            content: text,
        }) => Command::StoreSave {
            name,
            value: json(&text)?,
        },
        W::Notify(notify) => {
            use crate::services::notifications::model::Urgency;
            Command::Notify(crate::services::notifications::Own {
                summary: notify.summary,
                body: notify.body,
                icon: notify.icon,
                urgency: match notify.urgency.as_str() {
                    "low" => Urgency::Low,
                    "normal" => Urgency::Normal,
                    "critical" => Urgency::Critical,
                    other => return Err(format!("`{other}` is not an urgency")),
                },
                actions: notify
                    .actions
                    .into_iter()
                    .map(|action| (action.key, action.label))
                    .collect(),
                token: notify.token,
                expire_timeout: notify.expire_timeout,
            })
        }
        W::LockNow => Command::LockNow,
        W::LockPeek(progress) => {
            Command::LockPeek(progress.map(|progress| progress.clamp(0.0, 1.0)))
        }
        W::TakeShortcutsBack => Command::TakeShortcutsBack,
        W::ReleasePointer => Command::ReleasePointer,
        W::AnswerCall(wire::CallAnswer { id, value, error }) => Command::AnswerCall {
            id,
            outcome: error.map_or(Ok(value), Err),
        },
        W::Publish(wire::Published { name, value }) => {
            let plain = |name: &str| {
                name.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
                    && name
                        .chars()
                        .all(|each| each.is_ascii_alphanumeric() || each == '_')
            };
            if !plain(&name) {
                return Err(format!("{name:?} is no name to publish under"));
            }
            let value = match value {
                None => None,
                Some(text) => Some(
                    crate::json::Json::parse(&text)
                        .ok_or_else(|| format!("what is published as {name} is not JSON"))?,
                ),
            };
            Command::Publish { name, value }
        }
        W::AnswerScene(wire::SceneAnswer { id, value, error }) => Command::AnswerScene {
            id,
            outcome: error.map_or(Ok(value), Err),
        },
        W::SceneWindow(window) => Command::SceneWindow(Box::new(scene_window(window)?)),
        W::SceneWindowGone(name) => Command::SceneWindowGone(name),
        W::WindowMorph(wire::WindowMorph { id, name }) => Command::WindowMorph { id, name },
        W::Reload => Command::Reload,
        W::Quit => Command::Quit,
        other => return Err(format!("{other:?} is not applied yet")),
    })
}

/// A section that is one flag.
fn flag(options: &crate::script::Doc) -> Result<bool, String> {
    match options {
        crate::script::Doc::Bool(on) => Ok(*on),
        other => Err(format!(
            "true or false, not {}",
            crate::script::doc::describe(other)
        )),
    }
}

/// Why a settings section is refused, if it is: what `solium --check`
/// reports of a configuration's sections.
pub(crate) fn refusal(command: &wire::Command) -> Option<String> {
    let wire::Command::Configure(wire::Configure {
        section,
        settings: nodes,
    }) = command
    else {
        return None;
    };
    doc(nodes)
        .and_then(|options| configure(section, &options))
        .err()
        .map(|why| format!("the `{section}` section is refused: {why}"))
}

/// A settings section as the commands that apply it, each read as the
/// configuration reference documents it, or why it cannot be read, in which
/// case it applies nothing.
fn configure(
    section: &str,
    options: &crate::script::Doc,
) -> Result<Vec<crate::script::Command>, String> {
    use crate::script::settings;
    use crate::script::{Command, Doc};
    Ok(match section {
        "idle" => vec![Command::Idle(settings::idle::parse(options))],
        "auto_reload" => vec![Command::AutoReload(settings::reload::parse(options))],
        "input" => {
            let (config, shortcuts) = settings::input::parse(options)?;
            vec![Command::Input(config), Command::ShortcutsInhibit(shortcuts)]
        }
        "lock" => {
            let (settings, auth, scene) = settings::lock::parse(options);
            vec![
                Command::Lock(settings),
                Command::LockAuth(auth),
                Command::LockScene(scene),
            ]
        }
        "layer_shell" => vec![Command::LayerShell(settings::layer_shell::parse(options))],
        "frames" => vec![Command::Frames(
            settings::frames::parse(options).unwrap_or_else(|reason| {
                tracing::warn!(reason, "frames: keeping the default");
                crate::framing::Settings::default()
            }),
        )],
        "toplevels" => vec![Command::Toplevels(settings::toplevels::parse(options))],
        "x11" => vec![Command::X11(settings::x11::parse(options))],
        "focus_mode" => {
            let settings::focus::FocusMode {
                click,
                follow,
                clear_on_empty_click,
                after_close,
                activation_timeout,
            } = settings::focus::parse(options);
            vec![Command::FocusMode {
                click,
                follow,
                clear_on_empty_click,
                after_close,
                activation_timeout,
            }]
        }
        "pane_build" => settings::pane::build_budget(options)
            .map(Command::PaneBuild)
            .into_iter()
            .collect(),
        "close_patience" => settings::pane::close_patience(options)
            .map(Command::ClosePatience)
            .into_iter()
            .collect(),
        "pane_change" => settings::pane::change(options)
            .map(Command::PaneChange)
            .into_iter()
            .collect(),
        "loading" => vec![Command::Loading(settings::pane::loading(options)?)],
        "client_sizes" => vec![Command::ClientSizes(settings::client_sizes::parse(options))],
        "resize" => vec![Command::Resize(settings::resize::parse(options))],
        "fullscreen" => {
            let (covers, policy) = settings::fullscreen::parse(options);
            vec![Command::Fullscreen(covers, policy)]
        }
        "drag" => vec![Command::Drag(settings::drag::parse(options))],
        "cursor_theme" => vec![Command::Cursor(settings::cursor::parse(options))],
        "effects" => {
            let (rules, settings) = settings::effects::parse(options, true);
            vec![Command::Effects { rules, settings }]
        }
        "startup" => vec![Command::Startup(crate::warm::startup(options))],
        "keyboard" => {
            let request = settings::keyboard::parse(options)?;
            if request == crate::keymap::Request::default() {
                Vec::new()
            } else {
                vec![Command::Keyboard(request)]
            }
        }
        "notifications" => vec![Command::Notifications(settings::services::notifications(
            options,
        ))],
        "tray" => vec![Command::Tray(settings::services::tray(options))],
        "media" => vec![Command::Media(settings::services::media(options))],
        "follow" => vec![Command::Follow(settings::services::follow(options)?)],
        "sensors" => vec![Command::Sensors(settings::services::sensors(options))],
        "night_light" => vec![Command::NightLight(settings::services::night_light(
            options,
        ))],
        "audio" => vec![Command::Audio(match options {
            Doc::Nil => None,
            options => Some(settings::services::audio(options)),
        })],
        "monitors" => vec![Command::Monitors(crate::monitor::Arrangement::new(
            settings::monitors::parse(options)?,
        ))],
        "workspaces" => vec![Command::Workspaces(settings::workspaces::parse(options)?)],
        "output_management" => vec![Command::OutputManagement(flag(options)?)],
        "morph" => vec![Command::Morph(settings::morph::settings(options))],
        "seats" => vec![Command::Seats(settings::seats::parse(options)?)],
        "clipboard" => vec![Command::ClipboardMax(settings::clipboard::max_text(
            options,
        ))],
        "files" => vec![Command::StoreInterval(settings::files::store_interval(
            options,
        ))],
        "workspaces_offered" => vec![Command::WorkspacesOffered(flag(options)?)],
        // Read once, before Qt and the session start, from the commands the
        // window manager loaded with ([`crate::script::Scripts::qml`]); a
        // later one changes nothing that is running.
        "qml" | "session" => Vec::new(),
        // The connection's own, read where an answer arrives
        // ([`crate::wm::Scripts`]): how long the next one is waited for.
        "wm" => Vec::new(),
        other => return Err(format!("`{other}` is not a settings section")),
    })
}

/// The furthest from the first monitor's corner anything is put, and the
/// largest anything is made, in logical pixels: far past any desktop, and
/// near enough that the compositor's own whole numbers hold it, with its
/// sums. A division by a monitor of no width is a place past it.
const FARTHEST: f64 = solium_wm_protocol::space::FARTHEST;

/// A number of the window manager's, or why it is none.
fn number<T: Into<f64> + Copy>(what: &str, value: T) -> Result<T, String> {
    if value.into().is_finite() {
        Ok(value)
    } else {
        Err(format!("{what} of {}", value.into()))
    }
}

fn opacity<T: Into<f64> + Copy>(value: Option<T>) -> Result<Option<T>, String> {
    value.map(|value| number("an opacity", value)).transpose()
}

/// A coordinate or a length on the desktop.
fn place(what: &str, value: f64) -> Result<f64, String> {
    if value.abs() <= FARTHEST {
        Ok(value)
    } else {
        Err(format!("{what} at {value}, which is no place"))
    }
}

fn rect(rect: wire::Rect) -> Result<crate::script::Rect, String> {
    let wire::Rect { x, y, w, h } = rect;
    if [x, y, w, h].iter().all(|side| side.abs() <= FARTHEST) {
        Ok(crate::script::Rect { x, y, w, h })
    } else {
        Err(format!(
            "a rectangle of {w} by {h} at {x}, {y}, which is no place"
        ))
    }
}

/// The widest side a border may have, in logical pixels: a mistake in a
/// window manager covers no monitor with it.
const WIDEST_BORDER: i32 = 1024;

/// A window's plain border, its colour multiplied by its alpha as it is
/// drawn. A channel past 0 or 1 is the nearer of them; one that is no number
/// refuses the command.
/// `tests::a_border_is_held_to_what_can_be_drawn`.
fn a_border(border: wire::Border) -> Result<crate::script::Command, String> {
    let wire::Border {
        id,
        width,
        colour: wire::Colour { r, g, b, a },
    } = border;
    if ![r, g, b, a].iter().all(|channel| channel.is_finite()) {
        return Err(format!(
            "the colour of window {id}'s border is not a colour"
        ));
    }
    let a = a.clamp(0.0, 1.0);
    let side = |width: i32| width.clamp(0, WIDEST_BORDER);
    Ok(crate::script::Command::Border {
        id,
        widths: crate::decoration::Insets {
            top: side(width.top),
            right: side(width.right),
            bottom: side(width.bottom),
            left: side(width.left),
        },
        colour: [
            r.clamp(0.0, 1.0) * a,
            g.clamp(0.0, 1.0) * a,
            b.clamp(0.0, 1.0) * a,
            a,
        ],
    })
}

fn curve(easing: &wire::Easing) -> crate::present::Curve {
    use crate::present::Curve;
    match easing {
        wire::Easing::Linear => Curve::Linear,
        wire::Easing::OutCubic => Curve::OutCubic,
        wire::Easing::OutBack => Curve::OutBack,
        wire::Easing::InOutQuad => Curve::InOutQuad,
        wire::Easing::InOutCubic => Curve::InOutCubic,
        wire::Easing::Bezier(wire::Bezier { x1, y1, x2, y2 }) => Curve::Bezier {
            x1: *x1,
            y1: *y1,
            x2: *x2,
            y2: *y2,
        },
        wire::Easing::Spring(spring) => Curve::Spring(solium_animation::Spring {
            stiffness: spring.stiffness,
            damping: spring.damping,
            mass: spring.mass,
            initial_velocity: spring.initial_velocity,
            epsilon: spring.epsilon,
        }),
    }
}

/// A duration that crossed as milliseconds, read back to the nanosecond.
fn duration(millis: f64) -> Result<std::time::Duration, String> {
    let nanos = (millis * 1e6).round();
    if !(0.0..=u64::MAX as f64).contains(&nanos) {
        return Err(format!("{millis} ms is not a duration"));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "rounded, and checked to be within u64"
    )]
    Ok(std::time::Duration::from_nanos(nanos as u64))
}

/// JSON text as a value, or why it is not JSON.
fn json(text: &str) -> Result<crate::json::Json, String> {
    crate::json::Json::parse(text).ok_or_else(|| "data that is not JSON".to_owned())
}

/// JSON text as an object's fields.
fn object(text: &str) -> Result<std::collections::BTreeMap<String, crate::json::Json>, String> {
    match json(text)? {
        crate::json::Json::Object(fields) => Ok(fields),
        _ => Err("values that are not a JSON object".to_owned()),
    }
}

/// A scene surface's declaration as the compositor's.
fn declaration(surface: wire::Surface) -> Result<crate::scripted::Declaration, String> {
    use crate::scripted::{Declaration, Edges, KeyPolicy, Layer, On, Outside, OutsideClick};
    let outside = |outside: wire::Outside| match outside {
        wire::Outside::Swallow => Outside::Swallow,
        wire::Outside::Pass => Outside::Pass,
    };
    // Found where scenes live; one that is not there is named, since a
    // surface that silently does not appear is the hardest kind of
    // configuration mistake to find.
    let scene = crate::scripted::find_scene(&surface.scene).ok_or_else(|| {
        tracing::error!(
            surface = surface.name,
            scene = surface.scene,
            "no such QML scene"
        );
        format!("no such QML scene: {}", surface.scene)
    })?;
    Ok(Declaration {
        name: surface.name,
        scene,
        layer: match surface.layer {
            wire::Layer::Background => Layer::Background,
            wire::Layer::Bottom => Layer::Bottom,
            wire::Layer::Top => Layer::Top,
            wire::Layer::Overlay => Layer::Overlay,
        },
        on: match surface.on {
            wire::Placement::EveryMonitor => On::EveryMonitor,
            wire::Placement::Primary => On::Primary,
            wire::Placement::Monitor(name) => On::Monitor(name),
            wire::Placement::Rect(wire::PixelRect { x, y, w, h }) => {
                On::Rect(smithay::utils::Rectangle::new((x, y).into(), (w, h).into()))
            }
        },
        properties: crate::scripted::Properties::new(object(&surface.properties)?),
        interactive: surface.interactive,
        reserve: Edges {
            top: surface.reserve.top,
            right: surface.reserve.right,
            bottom: surface.reserve.bottom,
            left: surface.reserve.left,
        },
        outside_click: OutsideClick {
            default: outside(surface.outside_click.default),
            named: surface
                .outside_click
                .named
                .into_iter()
                .map(|named| (named.name, outside(named.outside)))
                .collect(),
        },
        keyboard: match surface.keyboard {
            wire::KeyPolicy::ExceptClaimed => KeyPolicy::ExceptClaimed,
            wire::KeyPolicy::All => KeyPolicy::All,
            wire::KeyPolicy::NoBindings => KeyPolicy::NoBindings,
        },
    })
}

/// A scene's window as the compositor's.
fn scene_window(window: wire::SceneWindow) -> Result<crate::window_scene::Declared, String> {
    let scene = crate::scripted::find_scene(&window.scene).ok_or_else(|| {
        tracing::error!(
            window = window.name,
            scene = window.scene,
            "no such QML scene"
        );
        format!("no such QML scene: {}", window.scene)
    })?;
    let side = |side: u32| i32::try_from(side).unwrap_or(i32::MAX).clamp(1, 16384);
    Ok(crate::window_scene::Declared {
        name: window.name,
        scene,
        title: window.title,
        app_id: window.app_id,
        size: (side(window.width), side(window.height)).into(),
        properties: object(&window.properties)?,
        morph: window.morph,
        keep: window.keep || window.wait,
        wait: window.wait,
    })
}

/// A motion's timing, or why it is none: a duration that is not a number
/// of milliseconds of zero or more. `tests::a_motion_crosses_to_the_nanosecond`.
pub(crate) fn animation(motion: &wire::Motion) -> Result<crate::script::AnimationSpec, String> {
    // Read back to the nanosecond, rounded, so a duration that crossed as
    // milliseconds is the duration that was sent, not one a float's last
    // digit away from it.
    let duration = duration(motion.duration_ms)?;
    Ok(crate::script::AnimationSpec {
        duration,
        easing: curve(&motion.easing),
    })
}

/// A group's pose off the wire, or why it is not one: every number finite,
/// a scale and a perspective of nothing or more.
fn pose(pose: wire::Pose) -> Result<crate::group::Pose, String> {
    let scale = pose.scale.unwrap_or(1.0);
    let numbers = [
        pose.x,
        pose.y,
        pose.z,
        pose.rotate_x,
        pose.rotate_y,
        pose.rotate_z,
        scale,
        pose.origin_x,
        pose.origin_y,
        pose.origin_z,
        pose.perspective,
    ];
    if !numbers.iter().all(|number| number.is_finite()) {
        return Err("a pose with a number that is not one".to_owned());
    }
    if scale < 0.0 || pose.perspective < 0.0 {
        return Err("a pose's scale and perspective are nothing or more".to_owned());
    }
    Ok(crate::group::Pose {
        translate: [pose.x, pose.y, pose.z],
        rotate: [pose.rotate_x, pose.rotate_y, pose.rotate_z],
        scale,
        origin: [pose.origin_x, pose.origin_y, pose.origin_z],
        perspective: pose.perspective,
    })
}

pub(crate) fn body_of(of: wire::BodyOf) -> crate::bodies::Of {
    match of {
        wire::BodyOf::Window(id) => crate::bodies::Of::Window(id),
        wire::BodyOf::Group(name) => crate::bodies::Of::Group(name),
    }
}

fn vector(what: &str, x: f64, y: f64) -> Result<solium_bodies::Vector, String> {
    Ok(solium_bodies::Vector::new(place(what, x)?, place(what, y)?))
}

fn area(of: wire::Rect) -> Result<solium_bodies::Area, String> {
    let crate::script::Rect { x, y, w, h } = rect(of)?;
    Ok(solium_bodies::Area {
        left: x,
        top: y,
        right: x + w.max(0.0),
        bottom: y + h.max(0.0),
    })
}

/// What a world is, for the solver.
fn space(world: wire::World) -> Result<solium_bodies::Space, String> {
    let usual = solium_bodies::Space::default();
    let open = world.open;
    Ok(solium_bodies::Space {
        gravity: vector("gravity", world.gravity.x, world.gravity.y)?,
        walls: world.walls.map(area).transpose()?,
        sides: [!open.top, !open.right, !open.bottom, !open.left],
        blocks: world
            .blocks
            .into_iter()
            .map(area)
            .collect::<Result<_, _>>()?,
        tell_hits_from: match world.hits_from {
            Some(speed) => amount("hits-from", speed)?,
            None => usual.tell_hits_from,
        },
        sleep_after: world.rest_ms.map_or(Ok(usual.sleep_after), duration)?,
    })
}

/// The stiffest spring and the heaviest damping a body is given: past these
/// a spring is a rod, and one that is no such number is a mistake.
const STIFFEST: f64 = 1e5;

/// A number of a body's that is nothing or more, and no larger than makes
/// sense.
fn amount(what: &str, value: f64) -> Result<f64, String> {
    if (0.0..=FARTHEST).contains(&value) {
        Ok(value)
    } else {
        Err(format!("a body whose {what} is {value}"))
    }
}

fn spring(stiffness: f64, damping: f64) -> Result<(f64, f64), String> {
    Ok((
        amount("stiffness", stiffness)?.min(STIFFEST),
        amount("damping", damping)?.min(STIFFEST),
    ))
}

/// A body, for the solver, or why it cannot be one.
/// `tests::a_body_that_cannot_be_is_refused`.
fn a_body(body: wire::Body) -> Result<crate::bodies::Declared, String> {
    use crate::bodies::{Declared, End, Spring};
    let usual = solium_bodies::Stuff::default();
    let mass = body.mass.unwrap_or(1.0);
    if !(1e-3..=1e6).contains(&mass) {
        return Err(format!("a body whose mass is {mass}"));
    }
    let share = |at: wire::Pivot| {
        Ok::<_, String>(solium_bodies::Vector::new(
            f64::from(number("a place on a body", at.x)?),
            f64::from(number("a place on a body", at.y)?),
        ))
    };
    Ok(Declared {
        of: body_of(body.of),
        world: body.world,
        springs: body
            .springs
            .into_iter()
            .map(|each| {
                let (stiffness, damping) = spring(each.stiffness, each.damping)?;
                Ok::<_, String>(Spring {
                    at: share(each.at)?,
                    to: match each.to {
                        wire::BodyEnd::Point(wire::Point { x, y }) => {
                            End::Point(vector("a spring", x, y)?)
                        }
                        wire::BodyEnd::Pointer => End::Pointer,
                        wire::BodyEnd::Body(wire::BodyPlace { of, at }) => {
                            End::Body(body_of(of), share(at)?)
                        }
                    },
                    stiffness,
                    damping,
                    length: amount("spring's length", each.length)?,
                })
            })
            .collect::<Result<_, _>>()?,
        rect: body.rect.map(rect).transpose()?,
        stuff: solium_bodies::Stuff {
            mass,
            fixed: body.fixed,
            friction: amount("friction", body.friction.unwrap_or(usual.friction))?,
            restitution: amount("restitution", body.restitution)?.min(1.0),
            drag: amount("drag", body.drag)?,
            spin_drag: amount("spin-drag", body.spin_drag)?,
            brake: amount("brake", body.brake)?,
            turns: body.turns,
            collides: !body.ghost,
            upright: body
                .upright
                .map(|upright| {
                    let (stiffness, damping) = spring(upright.stiffness, upright.damping)?;
                    Ok::<_, String>(solium_bodies::Upright {
                        angle: number("an angle", upright.angle)?.to_radians(),
                        stiffness,
                        damping,
                    })
                })
                .transpose()?,
            tethers: Vec::new(),
            max_speed: body
                .max_speed
                .map_or(Ok(usual.max_speed), |most| amount("max-speed", most))?
                .min(usual.max_speed),
            max_spin: body
                .max_spin
                .map_or(Ok(usual.max_spin), |most| {
                    amount("max-spin", most).map(f64::to_radians)
                })?
                .min(usual.max_spin),
            max_angle: body
                .max_angle
                .map(|most| amount("max-angle", most).map(f64::to_radians))
                .transpose()?,
            area: body.area.map(area).transpose()?,
            grip: body
                .grip
                .map(|grip| spring(grip.stiffness, grip.damping))
                .transpose()?,
        },
    })
}

fn matrix(matrix: wire::Matrix) -> Result<crate::mat4::Mat4, String> {
    let values: [f32; 16] = matrix
        .try_into()
        .map_err(|values: Vec<f32>| format!("a matrix of {} numbers, not 16", values.len()))?;
    if !values.iter().all(|value| value.is_finite()) {
        return Err("a matrix with a number that is not one".to_owned());
    }
    Ok(crate::mat4::Mat4(values))
}

/// A motion of its own for each property: every one named, those left out
/// moving by the command's own motion.
fn channels(
    named: &[wire::Channel],
    motion: &wire::Motion,
) -> Result<Option<Box<crate::present::Channels<crate::script::AnimationSpec>>>, String> {
    if named.is_empty() {
        return Ok(None);
    }
    let of = |property: &str| -> Result<crate::script::AnimationSpec, String> {
        let own = named
            .iter()
            .find(|channel| channel.name == property)
            .map_or(motion, |channel| &channel.motion);
        animation(own)
    };
    if let Some(channel) = named
        .iter()
        .find(|channel| !crate::script::PRESENT_MOTIONS.contains(&channel.name.as_str()))
    {
        return Err(format!(
            "`{}` is not a property a present moves",
            channel.name
        ));
    }
    Ok(Some(Box::new(crate::present::Channels {
        x: of("x")?,
        y: of("y")?,
        size: of("size")?,
        opacity: of("opacity")?,
        client_opacity: of("client_opacity")?,
    })))
}

pub(crate) fn deform(deform: wire::Deform) -> Result<crate::script::DeformSpec, String> {
    use crate::effect::settings::{PresentFailed, PresentReload};
    let params = doc(&deform.params)?;
    let mut read = Vec::new();
    if let crate::script::Doc::Table(table) = &params {
        for (name, value) in &table.fields {
            let value = value
                .plain()
                .as_ref()
                .and_then(crate::effect::param_value)
                .ok_or_else(|| format!("a deform's `{name}` is not a param's value"))?;
            read.push((name.clone(), value));
        }
    }
    let word = |word: Option<&str>, words: &[&str]| -> Result<(), String> {
        match word {
            Some(word) if !words.contains(&word) => {
                Err(format!("`{word}` is not one of {words:?}"))
            }
            _ => Ok(()),
        }
    };
    word(deform.failed.as_deref(), &PresentFailed::WORDS)?;
    word(deform.on_reload.as_deref(), &PresentReload::WORDS)?;
    Ok(crate::script::DeformSpec {
        effect: deform.effect,
        params: read,
        axis: deform.axis,
        progress: deform.progress,
        aim: match deform.aim {
            wire::Aim::Rect(at) => crate::script::Aim::Rect(rect(at)?),
            wire::Aim::Window(id) => crate::script::Aim::Window(id),
            wire::Aim::Surface(name) => crate::script::Aim::Surface(name),
            wire::Aim::Itself => crate::script::Aim::Own,
        },
        seed: deform.seed,
        failed: deform.failed.as_deref().and_then(PresentFailed::from_word),
        on_reload: deform
            .on_reload
            .as_deref()
            .and_then(PresentReload::from_word),
        perspective: deform
            .perspective
            .filter(|away| crate::effect::transitions::LENSES.contains(away)),
    })
}

fn warp(warp: wire::Warp) -> Result<crate::script::Warp, String> {
    use crate::script::{Interrupt, WarpTo};
    Ok(crate::script::Warp {
        to: match warp.to {
            wire::WarpTo::Point(wire::Point { x, y }) => WarpTo::Point {
                x: place("a warp", x)?,
                y: place("a warp", y)?,
            },
            wire::WarpTo::Window(wire::WindowSpot { id, x, y }) => WarpTo::Window {
                id,
                at: (number("a warp", x)?, number("a warp", y)?),
            },
        },
        motion: warp.motion.as_ref().map(animation).transpose()?,
        interrupt: match warp.interrupt {
            wire::Interrupt::Pointer => Interrupt::Pointer,
            wire::Interrupt::Picture => Interrupt::Picture,
        },
    })
}

/// What moved the keyboard, as the protocol says it.
pub(crate) const fn focus_cause(source: crate::script::FocusSource) -> wire::FocusCause {
    use crate::script::FocusSource as F;
    match source {
        F::Binding => wire::FocusCause::Binding,
        F::Direction => wire::FocusCause::Direction,
        F::Move => wire::FocusCause::Move,
        F::Click => wire::FocusCause::Click,
        F::Scroll => wire::FocusCause::Scroll,
        F::Drop => wire::FocusCause::Drop,
        F::Touch => wire::FocusCause::Touch,
        F::Hover => wire::FocusCause::Hover,
        F::Surface => wire::FocusCause::Surface,
        F::Open => wire::FocusCause::Open,
        F::Activate => wire::FocusCause::Activate,
        F::Settle => wire::FocusCause::Settle,
        F::Script => wire::FocusCause::Script,
    }
}

fn focus_source(cause: wire::FocusCause) -> crate::script::FocusSource {
    use crate::script::FocusSource as F;
    match cause {
        wire::FocusCause::Binding => F::Binding,
        wire::FocusCause::Direction => F::Direction,
        wire::FocusCause::Move => F::Move,
        wire::FocusCause::Click => F::Click,
        wire::FocusCause::Scroll => F::Scroll,
        wire::FocusCause::Drop => F::Drop,
        wire::FocusCause::Touch => F::Touch,
        wire::FocusCause::Hover => F::Hover,
        wire::FocusCause::Surface => F::Surface,
        wire::FocusCause::Open => F::Open,
        wire::FocusCause::Activate => F::Activate,
        wire::FocusCause::Settle => F::Settle,
        wire::FocusCause::Script => F::Script,
    }
}

/// A combination's keysyms, in the order they go down: its modifiers, as
/// [`crate::script::normalise_combo`] orders them and as the left-hand keys, then its key.
/// `None` for a combination with no key, or a key no keysym is called.
pub(crate) fn combo_keysyms(combo: &str) -> Option<Vec<smithay::input::keyboard::Keysym>> {
    use smithay::input::keyboard::{Keysym, xkb};
    let canonical = crate::script::normalise_combo(combo);
    let (modifiers, key) = canonical
        .rsplit_once('+')
        .unwrap_or(("", canonical.as_str()));
    if key.is_empty() {
        return None;
    }
    let mut keysyms: Vec<Keysym> = modifiers
        .split('+')
        .filter_map(|modifier| match modifier {
            "ctrl" => Some(Keysym::Control_L),
            "alt" => Some(Keysym::Alt_L),
            "shift" => Some(Keysym::Shift_L),
            "super" => Some(Keysym::Super_L),
            _ => None,
        })
        .collect();
    let keysym = xkb::keysym_from_name(key, xkb::KEYSYM_CASE_INSENSITIVE);
    if keysym == Keysym::NoSymbol {
        return None;
    }
    keysyms.push(keysym);
    Some(keysyms)
}

/// A key by its xkb name, exactly as xkb writes it.
fn keysym(name: &str) -> Result<smithay::input::keyboard::Keysym, String> {
    use smithay::input::keyboard::{Keysym, xkb};
    match xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS) {
        Keysym::NoSymbol => Err(format!("`{name}` is not a key")),
        key => Ok(key),
    }
}

/// The edge or corner a finger resizes a window from, by its name.
pub(crate) fn resize_edge(
    name: &str,
) -> Option<smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge> {
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge;
    Some(match name {
        "top" => ResizeEdge::Top,
        "bottom" => ResizeEdge::Bottom,
        "left" => ResizeEdge::Left,
        "right" => ResizeEdge::Right,
        "top_left" => ResizeEdge::TopLeft,
        "top_right" => ResizeEdge::TopRight,
        "bottom_left" => ResizeEdge::BottomLeft,
        "bottom_right" => ResizeEdge::BottomRight,
        _ => return None,
    })
}

/// The deform `present(id, { deform = <lua> })` carries, for a state
/// test to apply as the command would.
#[cfg(test)]
pub(crate) fn deform_for_test(lua: &str) -> crate::script::DeformSpec {
    let state = mlua::Lua::new();
    let options: mlua::Table = state
        .load(format!("return {{ deform = {lua} }}"))
        .eval()
        .expect("the test's deform");
    let asked = crate::script::lua::deform_from(&options)
        .expect("a deform")
        .expect("a deform given");
    deform(asked).expect("the compositor reads it")
}

#[cfg(test)]
mod tests {
    use solium_wm_protocol as wire;

    /// Every edge the protocol names is one the compositor resizes from.
    #[test]
    fn every_resize_edge_the_protocol_names_is_one_the_compositor_knows() {
        for edge in wire::touch::RESIZE_EDGES {
            assert!(super::resize_edge(edge).is_some(), "{edge}");
        }
    }

    /// **A border is held to what can be drawn**: its colour multiplied by
    /// its alpha, a channel past 1 at 1, a side below nothing none, and one
    /// wider than a monitor held; a colour with no number in it is refused.
    #[test]
    fn a_border_is_held_to_what_can_be_drawn() {
        let border = |width: i32, r: f32| {
            super::commands_of(wire::Command::Border(wire::Border {
                id: 7,
                width: wire::Insets {
                    top: width,
                    left: -4,
                    ..wire::Insets::default()
                },
                colour: wire::Colour {
                    r,
                    g: 0.5,
                    b: 0.0,
                    a: 0.5,
                },
            }))
        };
        match border(2_000_000, 7.0).as_slice() {
            [crate::script::Command::Border { id, widths, colour }] => {
                assert_eq!((*id, widths.top, widths.left), (7, 1024, 0));
                assert_eq!(*colour, [0.5, 0.25, 0.0, 0.5]);
            }
            other => panic!("one border, not {other:?}"),
        }
        assert!(border(3, f32::NAN).is_empty(), "no colour");
    }

    /// **A place that is none is refused, and named**: a window manager
    /// that divides by a monitor of no width asks for one at infinity, which
    /// the compositor's whole numbers do not hold.
    #[test]
    fn a_rectangle_that_is_no_place_is_refused() {
        let place = |x: f64, w: f64| {
            super::commands_of(wire::Command::Place(wire::Place {
                id: 1,
                rect: wire::Rect {
                    x,
                    y: 0.0,
                    w,
                    h: 600.0,
                },
                motion: wire::Motion::default(),
                tile: true,
                moved: false,
            }))
            .len()
        };
        assert_eq!(place(f64::INFINITY, 800.0), 0);
        assert_eq!(place(f64::NAN, 800.0), 0);
        assert_eq!(place(0.0, 1e12), 0);
        assert_eq!(place(-5000.0, 800.0), 1, "off every screen is a place");
    }

    /// **A document is a tree**: tables that share their children are a few
    /// nodes that would be read as a million.
    #[test]
    fn a_document_with_a_node_in_two_tables_is_refused() {
        let table = |list: Vec<u32>| {
            wire::DocNode::Table(wire::DocTable {
                list,
                fields: Vec::new(),
                numbered: Vec::new(),
            })
        };
        let mut shared: Vec<_> = (1..=20).map(|next| table(vec![next, next])).collect();
        shared.push(wire::DocNode::Nil);
        assert!(super::doc(&shared).is_err());
        let tree = [table(vec![1, 2]), wire::DocNode::Nil, table(Vec::new())];
        assert!(super::doc(&tree).is_ok());
    }

    #[test]
    fn a_motion_crosses_to_the_nanosecond() {
        for duration in [0, 1, 240, 333, 1_000, 86_400_000] {
            let sent = crate::script::AnimationSpec {
                duration: std::time::Duration::from_millis(duration),
                easing: crate::present::Curve::OutBack,
            };
            let crossed = crate::script::lua::to_wire::motion(sent);
            assert_eq!(super::animation(&crossed), Ok(sent), "{duration} ms");
        }
        let odd = std::time::Duration::from_nanos(16_666_667);
        let crossed = crate::script::lua::to_wire::motion(crate::script::AnimationSpec {
            duration: odd,
            easing: crate::present::Curve::Linear,
        });
        assert_eq!(
            super::animation(&crossed).map(|spec| spec.duration),
            Ok(odd)
        );
        assert!(
            super::animation(&wire::Motion {
                duration_ms: -1.0,
                easing: wire::Easing::Linear
            })
            .is_err()
        );
    }

    /// A number that is none, a weight of nothing and a spring that is none
    /// are refused whole, and what is left out is what the protocol says.
    #[test]
    fn a_body_that_cannot_be_is_refused() {
        let plain = super::a_body(wire::Body::default()).expect("everything left out");
        assert_eq!(plain.stuff, solium_bodies::Stuff::default());
        for broken in [
            wire::Body {
                mass: Some(0.0),
                ..wire::Body::default()
            },
            wire::Body {
                drag: f64::NAN,
                ..wire::Body::default()
            },
            wire::Body {
                restitution: -1.0,
                ..wire::Body::default()
            },
            wire::Body {
                springs: vec![wire::BodySpring {
                    stiffness: f64::INFINITY,
                    ..wire::BodySpring::default()
                }],
                ..wire::Body::default()
            },
        ] {
            let said = format!("{broken:?}");
            assert!(super::a_body(broken).is_err(), "{said}");
        }
        let space = super::space(wire::World {
            open: wire::OpenSides {
                top: true,
                ..wire::OpenSides::default()
            },
            ..wire::World::default()
        });
        assert_eq!(
            space.map(|space| space.sides),
            Ok([false, true, true, true])
        );
    }
}
