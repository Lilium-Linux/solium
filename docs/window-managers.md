# Writing a window manager

Solium is a display server and an engine: it speaks Wayland, draws every
frame, reads the input devices, runs the animations, the effects and the QML
scenes, and keeps the session's services. It does not decide where a window
goes or what a key does. A **window manager** decides that, and it is a
separate program, as it is under an X server.

The window manager Solium ships is `solium-lua`, which runs the Lua
configuration. Any program that speaks the same protocol can take its place,
in any language, and nobody rebuilds Solium to change it.

This page says how such a program is started, how the conversation with the
compositor goes, what happens when it is slow or stops, and how each value is
written on the socket. Every message and type is listed, with what it means,
in [the protocol reference](generated/reference/protocol.md).

Use this guide by task:

- [Run another window manager](#choosing-the-window-manager).
- [Follow the conversation](#the-conversation), from `hello` to `goodbye`.
- [Know how long the compositor waits](#how-long-the-compositor-waits) and
  [what it does when a window manager stops](#when-a-window-manager-stops).
- [Encode and decode the messages](#the-wire-format) without generated code.
- Start from an example, [in Rust](#a-window-manager-in-rust) or
  [in C#](#a-window-manager-in-another-language).

## What each side does

| Solium | The window manager |
|---|---|
| Wayland and X11 clients, their surfaces and buffers | Where each window lives (`place`), and where it is drawn (`present`) |
| Solving a tree of boxes into rectangles, with each application's own least and largest size, and moving its seams while an edge is dragged | How the room is shared: the tree (`arrange`), and where a seam was left (`seam-moved`) |
| Rendering, frame timing, every frame of every animation | How a motion moves: its duration and easing, or a spring |
| Keyboard, pointer and touch devices; which window has the keyboard | Which keys are its own (`declare`), and what each does |
| QML scenes: it loads and draws them | Which scenes are on the desktop (`surface`), and their properties |
| Effects: their descriptions read, their shaders run on the GPU | Which effect applies to what (the `effects` settings) |
| Starting programs, timers, reading and writing files | Asking for each (`spawn`, `run`, `timer`, `file-read`) |
| Notifications, audio, the tray, media players | Showing them, and deciding a notification's fate |

A window manager never draws and never keeps time. It says where something
goes and how it gets there, and the compositor moves it: a window follows the
pointer in the compositor, at the display's refresh rate, whatever the window
manager is doing. How it gets there is a motion, or, for a desktop that
behaves like things with weight, a [body](#bodies) the compositor moves by
itself; for a motion neither can say, a window manager can work out each frame
on the [frame clock](#the-frame-clock).

## Choosing the window manager

`~/.config/solium/wm.toml` says which program is started. It is the one file
of the configuration that Solium reads for itself, because it is read before
any window manager runs.

```toml
# ~/.config/solium/wm.toml
command = ["my-wm", "--rules", "~/.config/my-wm/rules"]
cpu_weight = 1000
```

| Key | What it is |
|---|---|
| `command` | The program and its arguments, run exactly as written. A program with no directory in its name is looked for on `PATH`, and a leading `~/` in the program or an argument is your home directory. Without this key, the shipped `solium-lua` runs. |
| `protocol` | What the program speaks: `"solium"`, this page's protocol, on its standard input (the default), or `"river"`, river's window management protocol, as an ordinary Wayland client. See [a window manager written for river](#a-window-manager-written-for-river). |
| `cpu_weight` | The CPU weight of the systemd scope the window manager is put in, from 1 to 10000, where 100 is what an ordinary program has. 1000 unless you say. |

The program is started with the socket to the compositor as its **standard
input**, as Solium starts every program: with the environment Solium itself
was started with, in a session of its own, and holding no file descriptor but
its standard input, output and error. It gets no arguments but the ones you
wrote, and the compositor names none of its files: a window manager finds its
own configuration, wherever it keeps it, and says in `hello-answer` where that
is. The shipped one, `solium-lua`, is started with no arguments and reads
`SOLIUM_LUA_INIT`, else `~/.config/solium/init.lua`, else its own shipped
`init.lua`; named in `command`, it takes the file to load as its one
argument. What a window manager writes to its standard error goes to the
compositor's log (`~/.local/state/solium/session.log`).

- The file is read each time a window manager is started. After you change
  `command`, a reload starts the new program; if it will not start, the one
  that was running goes on.
- A key the file gets wrong is shown on the desktop's problems overlay and
  fails `solium --check`, which also names the program it would start.
- A program that cannot be started, or that says `goodbye` instead of
  answering `hello`, is replaced by the shipped window manager, started safe,
  with the reason on the overlay. See
  [when a window manager stops](#when-a-window-manager-stops).

When Solium is the session (started by its session file), it asks systemd to
put the window manager's process in a scope of its own, `solium-wm-<pid>.scope`
in `session.slice`, at `cpu_weight`. A window manager answers in microseconds
and then sleeps, so the weight costs nothing and keeps its answers inside a
frame while every core is busy. Started nested or by hand, Solium asks systemd
for nothing and the window manager stays a plain child process.

## The conversation

Everything is a **message**, one per frame on the socket. The names below are
the protocol's own; each is described in [the reference](generated/reference/protocol.md).

### 1. Hello

The compositor speaks first:

- `hello` carries the protocol's `version`, whether the session is in debug
  mode, `keeps`: what the window manager this one takes the place of asked
  the compositor to hold (nothing, at the start of a session), and `safe`:
  whether it is started in place of one that kept stopping or would not
  start. A window manager started safe reads none of the user's own
  configuration, so the session has keys that work and the user can mend
  what stopped the last one.

The window manager answers with one of:

- `hello-answer`: the version it was built for, the commands that set the
  desktop up before its first frame, and `source`, the file its
  configuration is in when it has one. The commands usually include
  `declare` (its key bindings), `listen` (the events it wants) and
  `configure` (settings). `source` is the file a problem with what it asked
  for names, such as a setting the compositor refused, and a change in that
  file's directory reloads it (`auto_reload`), as a change under
  `~/.config/solium` does.
- `goodbye`, with why it cannot run. The compositor then runs the shipped
  window manager in its place, started safe.

Two versions speak to each other when their major numbers are equal. Before
1.0, the minor numbers must be equal too: `0.1.3` speaks to `0.1.0` and not to
`0.2.0`. A window manager refuses a compositor of another version in its
answer to `hello`, and the compositor refuses a `hello-answer` of another
version.

The compositor waits `wm.load_ms` (10 seconds) for the answer to `hello`.

### 2. Batches and answers

From then on the compositor sends a `batch` whenever something the window
manager listens to happens. A batch has:

- a `serial`;
- `at`: what the compositor's clock read, in milliseconds;
- `changes`: what changed on the desktop since the last batch. A window or a
  monitor is sent whole when any field of it changed. Apply these first, to
  your own copy of the desktop, so each event is handled with the desktop as
  it was when it happened;
- `events`: what happened, in order.

The window manager answers **every batch once, in the order they came**, with
an `answer` naming the batch's serial:

- `handled`: whether the batch's key, press or scroll was the window
  manager's. One it did not take goes to the window under it. For an `opened`
  event, `handled` with a `place` command means the window manager placed the
  window; otherwise the compositor places it, centred and cascaded.
- `commands`: applied in order, all at once, on the next frame at the latest.
- `motion`: for a `fullscreen` or `maximize` event, how the window's picture
  moves to its new place.
- `decision`: for a `notification` event, what becomes of it.

The first batch is `startup`, sent once `hello-answer`'s commands are applied:
its changes are the whole desktop, every window and monitor there is. If one
of those commands caused an event the window manager listens to (settings for
the monitors cause `relayout`), that event comes first, and the whole desktop
with it.

A window is the window manager's to place from its `opened` event, and the
answer to that event is where to place it. A window's row can come in an
earlier batch, while its application has not drawn yet (`shown` says whether
it has): a `place` sent then is overridden when the window opens.

A window placed in a tile is drawn in that rectangle from the next frame,
whatever its application has drawn: the compositor fits the picture it has
into it (the setting `resize.fill`) until the application draws the new size.
Nothing waits for the application. One that draws a size of its own instead,
or nothing for as long as `resize.patience`, is then drawn at the size it has,
cut to its tile, and the `sized` event says which size that is.

A window manager's picture of the desktop is as fresh as the last batch. What
changed comes only with a batch, and a batch is sent only for an event it
listens to, so one that wants to know of every window listens to `opened` and
`closed`, and one that reads titles listens to `renamed`.

### 3. Listening

A window manager is sent only the events it named in its last `listen`
command, which lists all of them each time. Until it has sent one, it listens
to none. An event nobody listens to is not sent at all: the compositor treats
it as one nobody handled and does its own thing.

Ten events need no listening, because each answers something the window
manager itself asked for, or is the moment it starts: `startup`, `key`,
`timers`, `runs`, `files`, `attempts-settled`, `notify-action`,
`notify-forget`, `operation` and `frame-coming`.

Listen to what you use. A window manager that listens to `dragged` is woken
for every motion of a dragged window and must answer each one, and one that
listens to `pointer-moved` for every frame the pointer moves in.

### 4. Key bindings

The key combinations that are the window manager's are **declared**, in the
`declare` command, so the compositor answers a key without asking: one that is
declared is the window manager's, and any other goes to the focused window.

A combination is any of the modifiers `ctrl`, `alt`, `shift` and `super` and
one key by its XKB name, joined by `+`, in any order and either case:
`super+shift+e`. When it is pressed, the window manager is sent `key` with the
combination spelled as it declared it. The compositor does the matching, so a
binding works whichever keyboard layout is live.

A binding can also be `repeating` (fired again while held), `locked` (fired at
the lock screen) and `inhibited` (fired over a window that holds the
compositor's shortcuts, as a virtual machine does). `declare` is sent whole
each time it changes.

The key may be a **button** of the pointer: `super+button-left`,
`button-side`, or `button-` and its number in Linux's input codes. A bound
button is the window manager's wherever the pointer is, over a window, a bar
or the desk, and no application hears it. So bind one with a modifier: a bare
`button-left` takes every click there is.

A window manager that listens to `key-released` is told when a bound key or
button comes up, once for each press, by the combination it was told then:
`super+t` is released when `t` is, whether or not super is still held.

### 5. Commands of its own

A window manager can send `submit`, a list of commands, at any time, with no
batch asking for them: what a timer or a socket of its own led to. They are
applied in the order they come.

For timing, prefer the compositor's clock: the `timer` command sets one, and
the `timers` event says when it falls due. That clock is the one animations
run on, and every batch's `at` is a reading of it: a timer the compositor
was late for is told once, however many times it fell due, and `at` says how
late.

### 6. Trees of boxes

A window manager that divides room -- tiling, a row of columns, anything that
shares a space out -- can hand the compositor a tree of boxes (`arrange`)
rather than placing each window. The compositor solves it into rectangles,
places each window in its box, and keeps it solved:

- a **split** shares its room among its children by their shares, with a gap
  between each two, each child at least a twentieth of it;
- a box may hold **least** room (`min`), and a window may let its
  application's own least and largest size count (`client-min`,
  `client-max`): a split gives a window its least while its siblings have room
  to spare, a window given less anyway is `cramped` in its row, and one that
  will not grow to its box sits at its own largest size in the box's middle;
- a **free** box puts each child where its `at` says;
- when an application says another size, the tree is solved again with no
  question to the window manager;
- when a window's edge is dragged and a resizable split's seam lies along that
  side, the compositor moves the seam on every frame of the drag and sends
  nothing until the button comes up: then `seam-moved` says where it was left,
  as each child's share. The window manager keeps those shares, so its next
  `arrange` of that tree moves nothing. `grow` moves a seam from a key the
  same way. An edge with no seam along it is asked about (`resized`) as
  before.

The tree is a flat list, root first, each box naming the box it is in by its
place in the list, because WIT has no recursive types. `crates/wm-protocol`'s
`space` module is the arithmetic, for a window manager in Rust that wants the
answer before it lands; one in another language needs nothing of it, since the
rectangles come back in the window rows. `layouts/dwindle.lua` is a dwindle
layout told this way, and `tiny_wm.rs` a row of columns in one `arrange`.

### 7. Groups in three dimensions

A `group` names windows (and scenes and monitors) that move as one, and
`present-group` moves it. Its `shift` can carry a `pose`: the group turned,
moved and scaled about one origin, and seen in perspective, so a desk turns as
a face of a cube rather than each window about its own middle. A group with a
`parent` is carried by its own shift and then by the parent's, so a cube's
faces turn together, and a camera is a parent of the whole room. The numbers
of a pose are what a motion moves: a spring retargeted part of the way through
a turn keeps its speed, and a turn passes through every angle between.

- **What is drawn in front** is what comes nearer the viewer: windows a pose
  carries are ordered by depth.
- **With `backface`**, a window turned away is neither drawn nor takes the
  pointer. That is how a turning cube shows only the faces toward you, and
  how only the front face takes clicks at rest. Turned away means the viewer
  is behind the plane it lies in, however much of it reaches behind them: a
  wall beside you that runs past you still faces you.
- **What reaches behind the viewer is cut away** where it comes too near, and
  the rest drawn: a floor running under your feet is drawn up to them, and a
  window wholly behind you is not drawn at all.
- **Scenes turn with their group** as windows do. A scene in a posed group is
  drawn into a texture and that is bent, at as many times its pixels as its
  poses enlarge it (no more than four monitors' worth), so a wall posed at
  twice its scene's size is as sharp as a scene that big. A scene is placed
  on its monitor, so one larger than a monitor is declared smaller and posed
  larger. Within a layer, the scene declared first is drawn on top.
- **At rest**, a window whose pose leaves it exactly where it lives (a front
  face, a docked window) is drawn as any window is, on the cheap path, and is
  used as any window is.
- **It is used where it is seen.** A press, a motion, a scroll and a finger go
  to the nearest window or scene drawn under them, and its application is told
  the point of itself that is there: its menus, its frame and its resize
  border too. A press held while the pose moves goes on being told where it
  is, and a window turning under a still pointer says so. Dragging a window
  and its edges goes along the plane it is posed in.
- **A window is drawn on the screen it lives on**, whatever its pose: a
  window manager posing windows into a room keeps their places on the screen
  and moves them with the pose.

A scene can draw a world the poses move: `Solium.groups` gives every QML
scene each group's pose at the instant the frame is drawn at, by its name
([The boundary](shell-boundary.md#a-world-the-window-manager-moves)), so a
room in Qt Quick 3D whose camera is where a window manager's camera groups
are has its walls where the windows the groups hang on them are.

`examples/space` is a window manager in C# with three such desktops: four
desks on a cube, every window a card on a ring, and a furnished room in Qt
Quick 3D with the windows hung on its walls, which you walk through as in a
game, using a window from across the room with a click or stepping up to it.

### Bodies

A motion goes from one place to another in a time. A **body** has no such
plan: it is a weight given to a window, or to a group, and the compositor works
out where it is for every frame it draws, from what pulls and pushes it. It
falls, slides, swings on springs, pushes other bodies, leans, is thrown and
comes to rest, at the monitor's rate, and asks the window manager nothing on
the way.

`world` describes what bodies are in, by a name: the `gravity`, the `walls`
that keep them in and which of its sides are `open`, and `blocks` that never
move. Bodies of two worlds do not meet, so each monitor or desk can have its
own. `body` gives a window or a group a body in one:

| In a `body` | What it does |
|---|---|
| `mass`, `fixed` | How hard it is to move, or that only a hand moves it |
| `friction`, `restitution` | How its edges slide along another's, and how much of a collision's speed it gives back; nothing bounces until it says |
| `drag`, `spin-drag`, `brake` | How it slows by itself: by a share of its speed a second, or by so much a second as a thing on a table does |
| `turns`, `upright`, `max-angle` | Whether it turns at all, what stands it up again, and how far it may lean |
| `springs` | Springs from a place on it to a point, to the pointer, or to a place on another body |
| `max-speed`, `max-spin` | Limits |
| `area` | Where its middle is to be: told when it leaves and when it comes back |
| `ghost` | The others go through it, as while it is on its way somewhere |
| `grip` | The spring a drag holds it by; without one it is exactly under the pointer |

- **A window lives where its body is.** Its rectangle moves, so the pointer
  finds it there, and every batch says where that is. It is drawn between
  pixels and turned on the way, and on a whole pixel once it is at rest.
  A press lands on the point of it that is seen there, however it is turned.
- **It begins as it is**: a window part of the way through a glide goes on from
  there as a body, at the speed it had. It leaves its tree or its tile.
- **Said again, it is changed on its way.** A `body` for what has one already
  replaces what it is made of and nothing else: it keeps its place, its speed
  and its turn. Put a spring in, and it is drawn to somewhere; take it out, and
  it flies on.
- **A drag holds it.** The compositor's own move, by a titlebar, a modifier or
  a finger, takes the body in the hand. It pushes the others, swings about the
  hand if it `turns`, and when it is let go it goes on at the speed of the hand.
- **`place` and `arrange` end it.** The motion the window is placed with starts
  where it is drawn, at the speed it has, and stands it up. `body-gone` ends it
  with no new place: it slows to a stop where its speed takes it.
- **A window that covers its monitor or is minimized** is out of its world
  until it is back.
- **Held still, it sleeps** like one at rest, until the hand moves.
- **Walls are not a monitor's.** When a monitor changes or goes, its world is
  still what it was: describe it again, or give its bodies to another, on
  `monitors-changed`.
- **A group's body** carries the group's members about in the group's own
  plane, before its pose, so a desk posed in space can have its windows
  swinging on it. It needs a `rect`, since a group has no place of its own.

`push` adds speed. The `bodies` event tells a window manager that listens what
happened, all of a frame together: a body met another, a wall or a block, at
what speed and where; it came to rest, and where that is; it left its `area`
or came back. The `body` question answers where one is this moment.

The same bodies, given the same commands at the same times, go the same way on
a 60 Hz monitor and on a 260 Hz one: they move in steps of their own, 2 ms
long, and are drawn between two of them. Once all in a world have been still
for `rest-ms`, it costs nothing until something moves one; with no bodies there
is nothing to cost.

[`examples/weight`](../examples/weight/README.md) is a window manager in C#
made of them: windows that are thrown, lean, and tidy themselves onto a grid
with a key.

### The frame clock

For a motion no easing, spring or body can say, a window manager can work out
every frame itself. `frame-clock` asks for a monitor's frames, and from then on
`frame-coming` is sent as each frame is drawn, about the one after it: when it
will be on screen (`at`, on the clock of a batch's own `at`), which one it is,
and how long the monitor shows a frame.

Work out where things are at `at`, and say so with motions of no length:

- what is there when the frame is begun is in that frame. That is nearly a
  whole refresh after the event was sent: 3.8 ms at 260 Hz, 16 ms at 60 Hz;
- what comes later is in the next one. No frame waits for it;
- one answer, or one `submit`, is never split between two frames;
- a window manager that has not answered yet is not sent more of them: it is
  sent the latest once it has, and `number` says how many it missed.

A frame is drawn for as long as the clock is on, whether or not anything
moved. Turn it off when the motion is over, and the desktop sleeps again.
It ends with the window manager that asked.

Everything a motion or a body can do is better left to them: those go on at the
monitor's rate when the window manager does not.

### 8. Questions

In the middle of a batch, a window manager can ask the compositor something it
cannot know from its own copy of the desktop, with `query`, and gets a `reply`
with the same serial:

- `window-at`: the topmost window drawn at a point;
- `store`: a saved document, read from its file;
- `styles`: the window frame styles this machine has;
- `body`: where a [body](#bodies) is this moment, and how it moves.

The compositor may already have sent the next batch when it reads the
question, so other messages can arrive before the reply. Keep them, and handle
them after the batch you are in.

### Calls from outside

`solium msg <name> [<argument>...]` calls into the running window manager from
a script (#476). Listen to `called`, and each is told with an `id`, the `name`
and the `arguments`; one with no `name` asks which names there are. Answer with
the command `answer-call`, with the same `id`, in this answer or any later one:
a `value`, as JSON text, or an `error`, which the program is told. What came
before it in the same answer has been applied when the program reads it. The
compositor knows no names of its own, and a window manager that does not listen
is not asked: the program is told that nothing answers. It is told at the lock
screen too, where the commands a lock refuses are refused as always. A call
that is never answered waits until the window manager goes or loads again.

### Values for the scenes

The scenes the compositor hosts, a bar or a window's frame, read what a window
manager publishes (#474). The command `publish` sets a `name`, a plain
identifier, to a `value` as JSON text, and every scene reads it as
`Solium.data.<name>`; no value takes it away. Publish whenever it may have
changed: a value equal to the one before is not told. They are forgotten when
the window manager loads again.

A scene asks with `Solium.request(action, data, callback)`. Listen to
`scene-asked`, and each is told with an `id`, the `monitor` its scene is on,
the `action` and the `data`, as JSON text. Answer with `answer-scene`, with the
same `id`, in this answer or any later one: a `value`, as JSON text, or an
`error`. A window manager that does not listen is not asked, and the scene is
told that nothing answers.

### Scenes that are windows, and windows that are items

The command `scene-window` opens a scene as an ordinary window: a `name`, the
QML `scene`, a `title`, an `app-id`, a `width` and a `height`, `properties` as
an object and, if it is one, the `morph` it is an end of. It is told of, asked
about and placed as an application's window is, by its `app-id`. The same name
again gives the open one the properties that changed and the keyboard, and
`scene-window-gone` closes it. What its scene sends is told as a surface's is,
under the window's name.

`window-morph` says that the window `id` is an end of the thing an item of a
scene names as its `Solium.morph.name`, or with no `name` of none. Sent in the
answer to the window's `open` it opens out of that item. From then on it closes
and minimizes into it, and the compositor carries it
([shell-boundary.md](shell-boundary.md#window-morph)): nothing more is asked of
a window manager. The section `morph` of `configure` is how it goes.

### 9. Moving and resizing with the pointer

By default the compositor moves and resizes windows itself, and tells of it
with `dragged` and `resizing`. A window manager that wants to do it takes the
pointer for an **operation**:

1. Something starts it: a bound button, or an application whose titlebar was
   pressed ([below](#11-what-applications-ask)).
2. It sends `operation-start`, with the cursor to show. From then on no
   application has the pointer.
3. It is told `operation` as the pointer moves, at most once a pass of the
   compositor's loop and only the latest when it is behind: where the pointer is, and `dx` and `dy`, **how far that is from where the
   operation began**. The whole way and not the last step, so one that was
   never sent loses nothing: add it to where the window was at the start.
4. The button comes up, and it is told the phase `released`, with the last
   figures. When the session locks, or something else has the pointer, the
   phase is `cancelled` instead.

`operation-end` ends it early. An operation started by a key has no button to
wait for: with `free` it goes on until the next click.

Moving a window with super and the left button is this, in Rust:

```rust
Event::Key(combo) if combo == "super+button-left" => {
    let over = mirror.pointer_window.and_then(|id| mirror.window(id));
    if let Some(window) = over {
        held = Some((window.id, window.rect.clone()));
        commands.push(Command::OperationStart(Operation { cursor: None, free: false }));
    }
}
Event::Operation(told) => {
    if let Some((id, start)) = held.clone() {
        let rect = Rect { x: start.x + told.dx, y: start.y + told.dy, ..start };
        commands.push(Command::Place(Place { id, rect, ..Place::default() }));
    }
    if told.phase != OperationPhase::Moved {
        held = None;
    }
}
```

The desktop says which window the pointer is over (`pointer-window`), and
`pointer-over` when that changes, which is what focus that follows the mouse
needs. `pointer-moved` tells every place it goes; an operation does not need
it.

### 10. Order and borders

The window the keyboard moves to is raised over the others, unless the window
manager says the order: `stack` lists the windows, the lowest first, and holds
until it is sent again. A window not in the list is over those that are. An
empty list gives the order back to the compositor.

Three things stay over the order whatever it says: a modal dialog over the
window it belongs to, a window kept above over those that are not, and the
focused window, with its dialogs, while it is fullscreen.

`border` draws a band of one colour round a window, as wide on each side as
it says, outside the window's rectangle. It moves and fades with the window
and takes no input. The window is placed as if it had none, so **leave room
for it** between two windows, or it is drawn over the neighbour. For anything
richer than a band there are frame styles, which are QML
([making it yours](ricing.md)).

A reload forgets both: say them again in `loaded`.

### 11. What applications ask

An application can ask to be fullscreen, maximised or minimized, and one that
draws its own titlebar asks to be moved or resized when that is pressed. The
compositor does these by itself. A window manager that listens to `requested`
is asked first:

- answered `handled`, the request is the window manager's, to do or to leave
  undone: `set-fullscreen` for a fullscreen, `operation-start` for a move or a
  resize;
- otherwise the compositor does it, as with no window manager listening.

`set-fullscreen` says how a window is to be, and on which monitor. Prefer it to
`toggle-fullscreen`, which turns round whatever the window is by the time the
command arrives.

### 12. Reload

`reload` asks the window manager to load its configuration again, from
wherever it found it: the user pressed the reload key, or a file changed under
`~/.config/solium` or beside its `source`. It carries nothing. It answers
`reloaded`:

- `loaded`, with an answer whose commands set the desktop up as
  `hello-answer`'s did. What the window manager declared and listened to
  before is forgotten, so say both again;
- `failed`, with why. Nothing changes, and the reason is shown on the overlay.

A window manager with no configuration of its own to read answers `loaded`
with what it said at the start.

### 13. Goodbye

Either side may say `goodbye`, with why. The compositor says it as the session
ends, waits a second for the window manager to exit, and then stops it.

## How long the compositor waits

A window manager that is slow never holds a frame. The compositor tells an
event in one of two ways.

### What it asks

Some events decide what the compositor does next, or a handler goes on from
their answer: a bound key, a window opening or closing, a fullscreen or a
maximise, what an application asks of its window, a notification, a press
while the window manager holds input, a modified wheel turn, a window's own
resize, a scene's or a frame's action.
Each is sent at once, in a batch of its own, and its answer is waited for:

- The compositor waits **one frame**: `wm.ask_ms`, 4 ms, which is a frame at
  260 Hz. The socket itself takes about 20 microseconds there and back, so
  how long an answer takes is how long the window manager works on it, and
  one that is late is a window manager that is busy or stuck.
- When the answer is late the compositor goes on, and does what it would do
  with no window manager:

  | The batch was | The compositor |
  |---|---|
  | a bound key | does not type it into the focused window |
  | a window opening | places it plainly, centred and cascaded |
  | a notification | shows it |
  | a fullscreen or maximise | moves the window with its default motion |
  | a wheel turn, a window's own resize, or what an application asks | does as it did for the last one |
  | anything else | nothing |

- The late answer is **applied when it comes**. A window the compositor placed
  plainly then moves to where the window manager wanted it.
- While an answer has been owed for that long, **no later batch is waited
  for at all**. So a slow window manager costs one frame once, not one frame
  for each event. Once it has answered everything, the next batch is waited
  for again.

### What it only tells

Other events can come many times a frame, and nothing waits on one where it
happens: `touch`, `dragged`, `resizing`, `operation`, `pointer-over`,
`pointer-moved`, `key-released`, `drag-and-drop`, `timers`, `runs`, `files`,
`renamed`, and the
services' `notifications`, `audio`, `tray` and `media`. These are
notices:

- **They are sent together.** The notices of one pass of the compositor's
  loop are one batch, so a batch's `events` can hold several. Answer it once,
  as any batch.
- **Only one batch of them is unanswered at a time**, unless something is
  asked meanwhile: those that wait are sent ahead of it, so everything is told
  in its order. While one is, the next ones wait for its answer, and a later
  position takes the place of an earlier one: an `operation` that moved, a
  `pointer-moved`, a `pointer-over`, a `touch` of kind `motion` for the same finger, a `dragged` or
  a `resizing` of phase `move` for the same window, a `renamed` for the same
  window. A finger going down or lifting, and a drag's beginning and end, are
  each told. So a window manager that is slow is sent fewer batches, and
  never a backlog: what it reads is where the finger is, not where it was.
- **A frame waits for them once.** Before a frame is drawn the compositor
  gives the window manager what is left of `wm.ask_ms` to answer the batch
  in flight, so a window it moves for a finger is there in that frame. When
  the last batch took longer than `wm.ask_ms`, the next is not waited for:
  the answer is drawn a frame later, and the frames keep their time.

`bodies` and `frame-coming` are notices too, sent the same way, and no frame
waits for the answer to a batch of only those: a body goes on by itself, and
the answer to a frame clock is for the frame after. A later `frame-coming` for
the same monitor takes the place of an earlier one not sent yet.

A window manager on a slow machine, or in a language that stops now and then
to collect its garbage, is therefore late with a window by a frame or two,
and never the reason a frame was missed.

The window manager sets these with the `wm` settings section
(`configure("wm", …)`):

| Key | Default | What it is |
|---|---|---|
| `ask_ms` | 4 | How long an answer is waited for, and how long a frame waits for a batch of notices. |
| `hard_ms` | 1000 | How long without a word, with a batch unanswered, counts once against the window manager. |
| `strikes` | 3 | How many of those in a row mean it has stopped. |
| `load_ms` | 10000 | How long `hello` and `reload` are waited for. |
| `restarts` | 3 | How many times it may stop inside `restart_window_s` before the shipped configuration takes its place. |
| `restart_window_s` | 60 | The window those are counted in. |

## When a window manager stops

A window manager has stopped when its socket closes, a read or a write on it
fails, it says `goodbye`, or it has sent nothing at all for `strikes` ×
`hard_ms` (3 seconds) while a batch waits for its answer. Any byte it sends,
a question included, counts as a word.

Then:

1. **Every window stays where it is.** The compositor goes on drawing, and
   clients are told nothing.
2. The same program is **started again**, about a tenth of a second later,
   and a problem on the overlay says what happened.
3. It is handed, in `hello`, **what the last one kept**: every document it
   sent with `keep`. A window manager that keeps its layout this way comes
   back with every window where it was.
4. It is told the desktop from the start (every window and monitor, as
   changes), and sent `restored`.

What the one that stopped had asked for goes with it: its timers, runs and
file watches, its key bindings, its trees of boxes, the order of the windows
and their borders, and a pointer operation.

While the new one starts, until it answers `hello`, no frame is drawn: a
program that takes a second to start is a second in which nothing moves. The
same goes for `reload`.

A window manager that stops more than `wm.restarts` times inside
`wm.restart_window_s` is not started again. The **shipped window manager** runs in its
place, started safe (`hello.safe`), so it reads nothing of yours, and the
overlay says so. A reload tries yours again. If the shipped one stops as
often, none runs.

The same happens at the start of a session: a window manager that will not
start gives way to the shipped one, started safe, so there is always a key
that opens a terminal.

### Bodies in flight

A window manager that crashes, hangs or is replaced has nothing of its desktop
in its own hands, and neither have its bodies: the compositor moves them, and
goes on moving them. They land, and come to rest where they would have. While
the next one starts no frame is drawn, as [above](#when-a-window-manager-stops),
and they are seen to go on from there when it has: a start of up to a quarter
of a second is made up for, and the rest of a longer one is let go of.

What is started in its place may give the same windows and groups bodies again.
Each then goes on from where it is at the speed it has, so a desktop in the air
stays in the air through a reload or a restart. What nobody has taken on by the
time it is at rest, or after five seconds, is an ordinary window where it
stands, and one that was falling past the edge of everything stops with its
middle on a monitor. A frame clock ends at once.

### Keeping state

`keep(name, document)` asks the compositor to hold a document under a name.
Send it whenever the state changes, or when the compositor sends
`save-stores`, which it does every `files.store_interval` (a second) to a
window manager that listens to it. The compositor holds the latest of each
name and hands them all back in the next `hello`.

A reload forgets them: the window manager is the same process and still has
its state.

## Settings

Every setting of the compositor is set with `configure(section, document)`:
the section's name (`input`, `idle`, `monitors`, `effects`, `lock` and the
rest) and a document of its keys. The sections and their keys are the ones in
[the configuration reference](generated/reference/configuration.md), which
writes each as the Lua table the shipped window manager sends.

A **document** is a tree of tables, numbers, text and booleans, flattened into
a list because WIT has no recursive types: the first node is the root, and a
table names its children by their index in the list. A table has a list part
(the values at 1, 2, 3…), named fields, and numbered fields.

A section the compositor cannot read is left as it was, and the log says why,
with the key named. A mistake in `effects` is also a problem on the overlay.

## Everything Lua can do

The shipped window manager is a program like any other, and has no way of its
own into the compositor: every `sol` function ends in what is on this page, or
is worked out in the window manager without asking. This is which. The words in
the second column are the WIT's.

| In Lua | In the protocol |
|---|---|
| `sol.windows`, `sol.monitors()`, `sol.monitor`, `sol.cursor` | The changes `window`, `window-gone`, `stacking`, `monitors`, `work-area` and `cursor`, kept by the window manager |
| `sol.keyboard()`, `sol.text_input`, `sol.problems` | The changes `keyboard`, `text-field` and `problems` |
| `sol.apps`, `sol.notifications()`, `sol.audio()`, `sol.tray()`, `sol.media()` | The change `service`, one document for each |
| `sol.network`, `sol.bluetooth`, `sol.power`, `sol.brightness`, `sol.night_light()`, `sol.sensors()` | The change `service` as well, and the event `service` for what was refused or began; what is done to them is an `act` |
| `sol.window_at`, `sol.decorations` | The questions `window-at` and `styles` |
| `sol.on` | `listen`, and the events |
| `sol.bind`, `sol.unbind` | `declare`, the whole list each time |
| `sol.place`, `sol.carry` | `place`, whose `moved` is what `sol.carry` says |
| `sol.unplace` | `unplace` |
| `sol.arrange`, `sol.grow` | `arrange`, `grow` |
| `sol.present`, `sol.present_from`, `sol.present_clear` | `present`, `present-from`, `clear`: an effect, its params and its anchor are the `deform` |
| `sol.group`, `sol.present_group`, `sol.present_group_clear` | `group`, `present-group`, `clear-group` |
| `sol.animate` | The `motion` of each command; for a `fullscreen` or a `maximize`, the answer's own |
| `sol.body`, `sol.body_gone`, `sol.push`, `sol.body_state` | `body`, `body-gone`, `push`, and the question `body` |
| `sol.world`, `sol.world_gone` | `world`, `world-gone` |
| `sol.frame_clock` | `frame-clock` |
| `sol.focus`, `sol.warp`, `sol.focus_by_hand` | `focus`, `warp`, `focus-by-hand` |
| `sol.keep_above` | `keep-above` |
| `sol.close`, `sol.toggle_fullscreen`, `sol.toggle_maximize` | `close`, `toggle-fullscreen`, `toggle-maximize` |
| `sol.minimize`, `sol.unminimize`, `sol.show_minimized` | `minimize`, `unminimize`, `show-minimized` |
| `sol.drag_hold`, `sol.drag_grip`, `sol.resize_hold` | `drag-hold`, `drag-grip`, `resize-hold` |
| `sol.touch`, `sol.click`, `sol.press`, `sol.type`, `sol.grab_input` | `touch`, `click`, `press`, `type-text`, `grab` |
| `sol.release_pointer`, `sol.take_shortcuts_back` | `release-pointer`, `take-shortcuts-back` |
| `sol.pane`, `sol.pane_values`, `sol.frame` | `decoration` for every window and `window-decoration` for one; `pane-values`; `frame-values` for one window |
| `sol.surface` | `surface`, with its `properties`; `surface-gone` |
| `sol.window` | `scene-window`, `scene-window-gone`, and its scene's `surface-action` events |
| `sol.morph` | `window-morph`; with a table, `configure` with `morph` |
| `sol.private` | `private` |
| `sol.status` | `status` |
| `sol.publish` | `publish` |
| `sol.answer` | The event `scene-asked`, and `answer-scene` |
| `sol.act` | `act`, and the event `attempts-settled` |
| `sol.notify` | `notify`, and the events `notify-action` and `notify-forget` |
| `sol.spawn`, `sol.run` | `spawn`, `run-detached`, `run`, and the event `runs` |
| `sol.after`, `sol.every` | `timer`, `timer-cancel`, and the event `timers` |
| `sol.read`, `sol.write`, `sol.watch` | `file-read`, `file-write`, `watch`, `watch-cancel`, and the event `files` |
| `sol.keep`, `sol.store` | `keep`, handed back in `hello`; `store`, with the question `store` and the event `save-stores` |
| `sol.ipc` | The event `called`, and `answer-call` |
| `sol.monitor_power` | `power` |
| `sol.lock_now`, `sol.lock_peek` | `lock-now`, `lock-peek` |
| `sol.reload`, `sol.quit` | `reload`, `quit` |
| `sol.effects` | `configure` with `effects`: the settings, `on`, which is what plays on a window as it opens, closes, moves and changes size, and the rules with their params |
| `sol.monitors{}`, `sol.workspaces`, `sol.workspaces_offered`, `sol.output_management` | `configure` with `monitors` (a virtual monitor is a row with `virtual` in it), `workspaces`, `workspaces_offered`, `output_management` |
| `sol.input`, `sol.seats`, `sol.clipboard`, `sol.idle`, `sol.lock`, `sol.layer_shell`, `sol.frames`, `sol.toplevels`, `sol.x11`, `sol.focus_mode`, `sol.pane_build`, `sol.close_patience`, `sol.pane_change`, `sol.loading`, `sol.client_sizes`, `sol.resize`, `sol.fullscreen`, `sol.cursor_theme`, `sol.startup`, `sol.auto_reload`, `sol.files`, `sol.wm`, `sol.qml`, `sol.session` | `configure` with the section of that name |
| `sol.keyboard{}`, `sol.notifications{}`, `sol.audio{}`, `sol.tray{}`, `sol.media{}`, `sol.night_light{}`, `sol.sensors{}` | `configure` with the section of that name |
| `sol.drag_and_drop` | `configure` with `drag`, and the event `drag-and-drop` |
| `sol.debug_mode` | `debug`, in `hello` |

And what the protocol has no word for, with the reason:

| In Lua | Why it is the window manager's own |
|---|---|
| `sol.matcher` | Window rules are the window manager's: it has every window's row, and says what becomes of one with the commands above. An effect's rules are matched by the compositor, and are in `effects` |
| `sol.focus_direction`, `sol.move_direction` | Which window lies that way is a layout's to say. They tell the configuration's own listeners |
| `sol.solve` | The arithmetic of a tree of boxes, for a layout that wants the answer before it lands. The compositor solves every tree it is given; `solium_wm_protocol::space` is the same in Rust |
| `sol.list` | Marks a table as a list as its JSON is written, which a language with lists of its own has no need of |
| `sol.focus_source` | The cause of the event being handled, which is in the event |
| `sol.bound`, `sol.unknown` | What this configuration has bound, and a setting of it nothing reads |
| `sol.run_defaults` | What its `sol.run` fills in. A `run` command says its own |
| `sol.which` | Looks along `PATH`, which a program can do for itself |
| `sol.log` | A window manager's standard error is in the compositor's log |

Three things go the other way, a window manager's in another language and not
in Lua: an order for the whole stack (`stack`), borders (`border`), and the
pointer taken for an operation of its own (`operation-start`). The shipped
configuration raises, frames and drags by the compositor's own.

## The wire format

The socket is a Unix stream socket: the window manager's standard input. Both
directions use it.

What is on it is [protobuf](https://protobuf.dev).
[`crates/wm-protocol/proto/solium_wm.proto`](https://github.com/Lilium-Linux/solium/blob/stage/crates/wm-protocol/proto/solium_wm.proto)
describes every message. It is generated from the WIT, so it says the same
thing in the language protobuf's generators read: give it to the generator
for your language and you have every type on this page, with its encoding.

A **frame** is a byte count as a varint, followed by that many bytes: one
`Message`. This is protobuf's own "delimited" framing, which most of its
libraries read and write whole: `ParseDelimitedFrom` and `WriteDelimitedTo`
in C#, `sizeDelimitedDecodeStream` in protobuf-es, `protodelim` in Go. A frame
of more than 16 MiB closes the connection.

How the WIT reads as protobuf:

| WIT | protobuf |
|---|---|
| `bool` | `bool` |
| `u8`, `u16`, `u32`, `char` | `uint32` |
| `u64` | `uint64` |
| `s8`, `s16`, `s32` | `sint32` |
| `s64` | `sint64` |
| `f32`, `f64` | `float`, `double` |
| `string` | `string` |
| `list<u8>` | `bytes` |
| `list<T>` | `repeated T`, numbers packed |
| `option<T>` | `optional T` |
| `record` | A message. Its fields are numbered from 1, in the WIT's order. |
| `variant` | A message with one `oneof kind`. Its cases are numbered from 1, in the WIT's order, and a case that carries nothing is an empty `Unit`. |
| `enum` | An enum. Its cases are numbered from 0 and named after it, as protobuf's style has them: `FOCUS_CAUSE_CLICK`. |

A `oneof` can hold neither a list nor an optional value, so a variant's case
that is one goes in a small message of its own: `spawn` is a `StringList`
with `items`, and `decoration` an `OptionalString` with `value`.

For example, this answer:

```text
answer { serial: 300, handled: true, commands: [unplace(5), quit] }
```

is these sixteen bytes, and the frame is `10` and then them:

| Bytes | What |
|---|---|
| `22 0e` | `message`'s field 4, `answer`: fourteen bytes |
| `08 ac 02` | field 1, `serial`: 300 |
| `10 01` | field 2, `handled`: true |
| `1a 02 70 05` | field 3, a command: its field 14, `unplace`, 5 |
| `1a 03 aa 03 00` | field 3, a command: its field 53, `quit`, which carries nothing |

Its `motion` and `decision` are not set, so they are not sent.

### Older and newer

Either side may be newer than the other:

- A field the reader does not know is passed over.
- A field that was not sent is its type's default: 0, false, empty text, an
  empty list, none, a variant's first case. So a `place` needs only what you
  mean to say; its `motion` left out is no motion.
- A command, a change or an event in a case the reader does not have is left
  out of its list, and the rest is read. The compositor says in its log what
  it left out.

That is why the protocol is only ever added to, at the end of a record, a
variant or an enum, and why what is there keeps its place. `hello` still says
the version: a window manager and a compositor of the same major version
(before 1.0, the same minor one) speak to each other.

## A window manager in Rust

The crate `solium-wm-protocol` (`crates/wm-protocol`) is the WIT as Rust
types, with their encoding as protobuf, generated from the same files. It depends on
nothing of the compositor's. Beside the types it has:

- `client::Client`: the conversation. `hello`, `ready`, `next`, `reply`,
  `submit`, `query`, `reloaded`;
- `mirror::Mirror`: a copy of the desktop, kept by applying each batch's
  changes.

[`crates/wm-protocol/examples/tiny_wm.rs`](../crates/wm-protocol/examples/tiny_wm.rs)
is a whole window manager in one file of about two hundred lines: it tiles
windows into equal columns and binds five keys. Its loop is the whole shape of
one:

```rust
client.hello()?;
client.ready(setup(), None)?;      // declare the bindings, listen to three events
loop {
    match client.next()? {
        Heard::Batch(batch) => {
            mirror.apply_all(batch.changes);
            let (handled, commands) = handle(batch.events);
            client.reply(batch.serial, handled, commands)?;
        }
        Heard::Reload => client.reloaded(/* what `setup()` said */)?,
        Heard::Goodbye(_) => return Ok(()),
    }
}
```

Build it and name it in `wm.toml`:

```sh
cargo build -p solium-wm-protocol --example tiny_wm
```

```toml
command = ["/path/to/solium/target/debug/examples/tiny_wm"]
```

## A window manager in another language

Nothing above needs Rust. Any language with a protobuf library can speak
the protocol, and there is one for nearly every language:

1. Give
   [`solium_wm.proto`](https://github.com/Lilium-Linux/solium/blob/stage/crates/wm-protocol/proto/solium_wm.proto)
   to protobuf's generator for your language. That is every type on this
   page, with its encoding, and nothing to write by hand.
2. Open file descriptor 0 as a socket: it is one, and it is used both ways.
   In Python that is `socket.socket(fileno=0)`, in Node
   `new net.Socket({ fd: 0 })`, in Go `net.FileConn(os.Stdin)`. Standard
   output and standard error stay yours to print to.
3. Read and write `Message`s, each with its length before it as a varint,
   which your protobuf library has a call for
   ([the wire format](#the-wire-format)).
4. Answer `hello` with a `hello_answer`, and from then on every `batch` with
   an `answer` of the same serial, having applied its changes to your own
   copy of the desktop first.

What a field you do not set means is its default, so a command is as short
as what you mean to say.

### C#

[`sdk/csharp`](https://github.com/Lilium-Linux/solium/tree/stage/sdk/csharp)
is steps 1 to 4 done: the generated types, the connection, the desktop kept
current, and the conversation. A window manager derives from `WindowManager`
and writes two methods, what it asks for and what it does with a batch.
[`Tiny`](https://github.com/Lilium-Linux/solium/blob/stage/sdk/csharp/Tiny/Program.cs)
there is the same window manager as `tiny_wm.rs`, in about a hundred lines.

[`examples/bad-apple`](../examples/bad-apple/README.md) is a larger one on
the same package: it plays a black and white film with real terminals, the
light parts of each frame covered with light ones and the dark parts with
dark ones, by moving and resizing those whose part of the picture changed,
twenty-four times a second. Its README lists which parts of the protocol it
uses and why.

### How fast a window manager has to be

Not very. The compositor never waits for one longer than a frame
([how long the compositor waits](#how-long-the-compositor-waits)), what
happens many times a frame is sent to it together, and while it is busy it
is sent the latest position of a finger or a drag, not every one. A window
manager that takes a millisecond to answer costs a millisecond a frame at
most, and one that takes ten is a frame or two behind the finger and holds
nothing up.

A language that compiles as it runs is slow the first time it handles each
kind of event. The C# window managers here answer their first batch in a
tenth to a third of a second and settle to well under a millisecond; until
then the compositor places a window plainly and moves it when the answer
comes.

An event is listened to by its name, as the WIT spells it (`monitors-changed`).
The generated Rust types list the names in the WIT's order:
`solium_wm_protocol::Event::CASES` and `Command::CASES`.

## A window manager written for river

A window manager written for [river](https://codeberg.org/river/river)'s
`river-window-management-v1` protocol runs on Solium unchanged:

```toml
# ~/.config/solium/wm.toml
command = ["rrwm"]
protocol = "river"
```

The program is started as an ordinary Wayland client of Solium's, and binds
`river_window_manager_v1` (version 4), `river_xkb_bindings_v1` (version 2) and
`river_layer_shell_v1` (version 1). Only that program, or one it starts, is
answered; any other client that binds the global is told `unavailable`. Inside
the compositor a bridge speaks this page's protocol for it, so waiting,
restarting and the problems overlay work as for any window manager. It tells
the river window manager the desktop as river's windows, outputs and seat, and
turns its manage and render sequences into this page's commands:

| In river | Here |
|---|---|
| `propose_dimensions`, `set_position` | `place` |
| `place_top`, `place_above` and the other orders of a node | `stack` |
| `set_borders` | `border` |
| `get_xkb_binding`, `get_pointer_binding` | `declare` |
| `op_start_pointer`, `op_delta`, `op_release`, `op_end` | `operation-start`, `operation`, `operation-end` |
| `fullscreen_requested`, `pointer_move_requested` and the other requests | `requested` |
| `fullscreen`, `exit_fullscreen` | `set-fullscreen` |
| `focus_window`, `clear_focus` | `focus`, `unfocus` |
| `non_exclusive_area` | what bars leave of the monitor |

A window manager that breaks river's protocol gets river's protocol error, and
one that never finishes a sequence counts as stopped after `strikes` ×
`hard_ms`, as any other.

Where Solium is not river:

- **Nothing waits for an application.** River tells a window's new dimensions
  once the application has taken them; Solium draws a tiled window in its
  rectangle at once, so a render sequence is told the dimensions proposed, and
  a size the application takes of its own starts another one.
- **A window left to its own size** (proposed 0) that changes it later is told
  so with the next thing there is to tell, and not at once.
- **X11 applications** are not heard asking to be moved or resized by the
  pointer.
- **Some things stay over the order of the nodes**: a modal dialog over its
  window, and the focused window while it is fullscreen.
- **Frames are QML.** Windows are drawn bare, with river's borders. Decoration
  surfaces, shell surfaces and clip boxes are taken and not drawn.
- **What a window is told it is** (`inform_maximized`, `set_tiled`,
  `set_capabilities`, `use_csd` and the rest) is Solium's to say, from where
  the window is.
- **Not carried out:** a binding's `set_layout_override`, eating the next key
  (`ensure_next_key_eaten`), a layer surface's `set_default`, and operations
  by touch.
- **Not sent:** a `river_output_v1`'s or `river_seat_v1`'s `wl_output` and
  `wl_seat` names, which the Wayland library Solium is built on cannot give
  from there. A window manager that draws a bar of its own finds its output by
  position instead.
- **Not offered:** `river-input-management-v1` and `river-xkb-config-v1`. A
  window manager that needs one for input settings or a keymap does without
  it.

## Checking and debugging

- `solium --check` starts the window manager `wm.toml` names, lists the
  bindings it declared, and exits 1 if it would not start or the file has a
  mistake. It needs no display.
- To try a window manager without touching your session, run Solium nested
  with a configuration directory of its own:

  ```sh
  XDG_CONFIG_HOME=/tmp/try ./target/debug/solium
  ```

  with `/tmp/try/solium/wm.toml` naming it.
- Every session's log ends with one line on how the window manager did: how
  many batches it answered, the time half of the answers and 99 in 100 came
  within, the slowest, how many came after the compositor had gone on, and
  which events there were most of. A window manager that handles a batch in
  tens of microseconds costs a frame nothing.
- `RUST_LOG=info,solium::wm=debug` logs each answer that came late and how
  long it took.
