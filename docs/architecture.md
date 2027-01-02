# Architecture

Solium is a standalone Wayland compositor. Rust provides window state,
protocols and rendering primitives; a window manager, which is a separate
program, provides policy; QML provides window frames and hosted desktop
scenes. Effects are user-editable folders of a TOML description and GLSL. A separate desktop
environment is not required.

The window manager Solium ships runs the Lua configuration. Another one, in
any language, takes its place by being named in `wm.toml`:
[Writing a window manager](window-managers.md).

This page describes the current implementation. [Known limitations](gaps.md)
covers incomplete behavior; the [roadmap](roadmap.md) covers future work.

## The one idea

A window's layout geometry and its presentation are separate. Overview,
layout transitions and a genie transform all place a window's texture somewhere
other than its layout rectangle and animate between the two.

The window manager composes these primitives into modes. **If a new mode
needs new Rust, the transform layer is missing something:** extend the generic
primitive rather than hardcoding the mode. Floating, tiling, scrolling and
overview ship as Lua modules of the shipped window manager, and so does their
geometry: the dwindle tree, the scrolling strip and the overview grid are
`lua/layouts/`, configuration like the modes that use them.

## Layers

| Layer | Responsibility | Main sources |
|---|---|---|
| Configuration | Bindings, modes, workspaces, shell policy | `crates/solium-lua/lua/` |
| Window manager | Runs the configuration, in a process of its own | `crates/solium-lua/`, or the program `wm.toml` names |
| Protocol | What the compositor and a window manager say to each other | `crates/wm-protocol/` |
| Desktop UI | Frames, wallpaper, reusable QML types | `crates/solium/qml/` |
| Effect definitions | Geometry and fragment effects | `crates/solium/effects/` |
| Compositor | Protocols, state, input, the window manager's connection, scene hosting, frame scheduling | `crates/solium/src/` |
| Reusable calculations | Animation, deformation and effect formats | `crates/animation/`, `crates/effects/` |
| External probes | Protocol checks from a separate Wayland client, and window-manager checks from a separate X11 one | `crates/wl-probe/`, `crates/x11-probe/`, `dev/` |

The animation, layout and effects crates keep calculations independent of the
compositor. They do not choose desktop policy.

## A window is a pane, not a client's surface

A pane has a stable identity and a layout slot. Its content can be a QML scene,
a mapped client or the retained picture of a closing window. The pane can exist
before an application connects, so launching reserves its place immediately.
When the matching client maps, it takes over the same pane, held at the pane's
slot until it has drawn at the size it was told. A first window that names one
size and only one, a splash, cannot fill the slot: it is shown over the pane
instead, and the pane waits for the next window.

Launch matching uses activation tokens and process ancestry. Relaunching an
existing single-instance application activates its existing window and removes
the unused launch pane. X11 launch adoption still has an open limitation; see
[gaps](gaps.md#session-and-reliability).

Resizing follows the requested rectangle while the client's last buffer fills
it. Closing can release the layout slot while the old picture animates out.
An application that refuses to close must be restored; this path still has
known issues. The architecture aims to respond immediately without requiring a
client to redraw first.

Smithay's `Space` retains mapped-client stacking and damage bookkeeping.
`sync_panes` reconciles it with the pane view. See `pane.rs`, `state/open.rs`,
`launch.rs` and `state/` for lifecycle handling.

## Configuration and scripting

The compositor and the window manager are two processes, joined by one Unix
socket. The compositor tells the window manager what changed on the desktop
and what happened, in batches; the window manager answers each with commands.
Commands request changes; subsequent state and events report the result. No
state of the compositor's is ever borrowed by a window manager, so its idea of
a window's geometry cannot drift from the compositor's, and a window manager
that is slow, hangs or crashes never holds a frame: the compositor waits one
frame for an answer, applies a late one when it comes, and starts a window
manager that stopped again with the state it kept.

The protocol is defined once, in WIT, in `crates/wm-protocol/wit/`. What is
on the wire is protobuf. That crate's Rust types and their encoding are
generated from the WIT, and so is `proto/solium_wm.proto`, which says the same
in protobuf's own language for a window manager in any other; the
[protocol reference](generated/reference/protocol.md) is the WIT's comments. In
the compositor, `wm/` holds the connection (`link.rs`), who is waited for and
for how long (`scripts.rs`), what a window manager is told (`events.rs`,
`diff.rs`) and what `wm.toml` chose (`chosen.rs`); `script/` holds the
commands and the settings sections as the compositor's own types. The
compositor links no window manager's code and names none of its files: it
starts the program `wm.toml` names, or `solium-lua`, with no arguments; a
window manager finds its own configuration and says in `hello-answer` where it
is. The compositor runs no Lua at all: `mlua` is a dependency of its tests
alone, and the test `the_compositor_names_nothing_of_the_lua_window_manager`
refuses it, the Lua API's names, the Lua window manager's files and its
variables anywhere in the compositor's production source.

The shipped window manager is `solium-lua` (`crates/solium-lua/`): the `sol`
API, the Lua runtime, and its configuration in `crates/solium-lua/lua/`. Its
`init.lua` loads configuration and modes; `~/.config/solium/user.lua`
supplies overrides; `config.lua` sends every setting of the compositor's with
its default and documentation. Both programs find their shipped files the same
way (`crates/paths`): a packager's `SOLIUM_DATADIR`, the build tree, then
`share/solium` beside the binary.

Presentation commands work on stable window IDs and selections. Arrangements
are configuration too: the dwindle tree, the scrolling strip and the overview
grid are Lua in `lua/layouts/`, and the modes decide when to apply them. No
arrangement is written in Rust, in the compositor or in the window manager's
runtime. What the compositor gives an arrangement is generic and runs every
frame without asking the window manager: a tree of boxes it solves into
rectangles with each application's own least and largest size, and whose
seams it moves while an edge is dragged (`arrange`, solved by
`crates/wm-protocol/src/space.rs`). A dwindle tree is told to it as nested
two-way splits. Configuration reload
keeps existing layout state where supported, and a failed load keeps the
previous configuration. `solium --check` validates loading and declared QML
scenes without starting a session.

The [configuration guide](ricing.md) covers usage. The Lua API's source
reference is [meta/sol.lua](../crates/solium-lua/lua/meta/sol.lua).

## Presentation, animation and input

`present.rs` represents presentation separately from layout geometry.
`crates/animation` supplies curves and springs, including initial velocity for
momentum. `crates/effects` supplies mesh/deformation calculations. Animations,
QML animations and QML timers share the compositor clock.

One stacking order serves rendering and pointer targeting. `render::drawn_on`
decides which output draws a window; `state/hit_test.rs` owns the hit test;
`focus.rs` owns keyboard focus changes. Hosted scenes take input only where
their live item trees claim it, with explicit pointer grabs and keyboard
requests. This lets windows remain interactive beneath unused shell regions.

Touch uses that same stacking order and live item hit test. Each slot captures
its lock surface, hosted grab or scene, frame control, move/resize operation,
script input grab or client at touch-down and keeps it until release or cancel.
Compositor contacts never enter the client seat, and pointer capture remains
independent. Hosted scenes and frame layers receive real Qt touch events;
move/resize operations share the pointer's geometry and completion paths.
Lua observes routed touch outside seat callbacks, with lock contacts excluded
even when unlocking cancels them. System gesture recognition is separate work
in [#252](https://github.com/Lilium-Linux/solium/issues/252).

## Rendering

Solium uses Smithay's concrete `GlesRenderer`. DRM sessions use hardware
outputs; the winit backend draws a nested compositor window. This is a GLES
implementation, not a renderer-independent backend or a Vulkan compositor.

Ordinary surfaces use the direct element path where possible. Rounded corners
are per-surface fragment programs and do not require a window capture.
Mesh transforms use cached captures of the window's surface tree. A capture
keeps a stable identity and is redrawn when its inputs change. It is taken at
the resolution the transform draws the window at, in steps down to an eighth,
so a window flying into an icon is not captured at full size while it is small;
a present's pixel shader is still told the full size the capture stands for. A
capture holds what the window's style paints past it, its layers' bleed, and
its mesh is built over that larger rectangle. Popups have
separate captures so they can extend beyond the window while following its
transform. `render.rs`, `clip.rs`, `warp/`, `capture.rs` and `pool.rs` contain
these paths.

User effects load from folders in two phases: their `effect.toml`
descriptions at configuration load, then GL programs when a render context is
available, a geometry's `.vert` among them, run on the GPU. Shipped effects
include blur, glass, shade and genie, and the ones a window may open, close,
move and change size through (`effects.on`). Backdrop effects and capture-based effects
have different costs; [the effects reference](../crates/solium/effects/README.md)
documents the stages, sources, caching, budgets and fallback behavior.

GLES-specific code includes mesh drawing, surface fragment programs, user
effect passes and Qt's EGL/dmabuf imports. Another renderer would require a
port of these pieces. The [Vulkan spike](spikes/2026-08-27-vulkan-on-smithay.md)
records the earlier investigation; it is not the current implementation.

Explicit DRM synchronization uses Smithay's timeline protocol and buffer
ownership. Each acquire point blocks its surface transaction through an eventfd
source in the compositor event loop; it never waits on the render thread.
Composed frames retain their source buffers through a GPU completion fence,
including offscreen captures and retained pictures of departed clients. DRM
scanout keeps Smithay's own buffer ownership through page flips. The global is
advertised only alongside dmabuf on a device with syncobj-eventfd support;
nested uses the renderer's render node and never opens a primary node.

## Hosted scenes and models

Qt Quick runs inside the compositor through a C ABI shim and
`QQuickRenderControl`. There is one QML engine, but each scene has its own
`QQuickWindow` and scene graph. Shared engine state makes a common theme and
live compositor data available; it does not make cross-scene reparenting work.

On hardware, a child-process startup probe selects GPU rendering when it
succeeds. Qt renders into GBM-allocated buffers imported as dmabufs. Software
rendering uploads changed images instead; it is also the nested default.
The render loop advances Qt with the compositor clock. Qt's poll descriptors
and timers join the compositor event loop so an idle desktop can wake for a
QML update without continuous redraw.

`sol.surface` creates hosted scenes, optionally per monitor. Scene size and
reserved work area are separate: a full-monitor scene can reserve just a bar's
edge. `import Solium` exposes attached properties, input/grab types and models.
Published data includes monitors, windows, workspaces, keyboard and pointer
state, applications (`Apps`) and desktop-folder entries (`Folder`). Keyed model
updates are batched into Qt before the scene renders.

The default configuration uses these APIs for its taskbar, quick search,
titlebar and desktop. Users can change it or host another shell. External
`wlr-layer-shell` clients remain supported, but have the protocol limitations
listed in [gaps](gaps.md#external-shells-and-desktop-tools).
[Shell hosting and integration](shell-boundary.md) is the detailed API guide.

## Backends and session services

Nested development uses winit inside an existing desktop. Hardware sessions
use DRM, libseat and libinput. XWayland supplies X11 compatibility. Native
protocol handlers live in `state/` and the corresponding protocol modules.

The installed session wrapper integrates with systemd, D-Bus and XDG autostart.
The session lock is Solium's own by default (#281): a QML scene per monitor
(`lock.scene`), built at session start and kept quiet between locks, with the
shipped scene and then a compiled-in fallback standing in for one that fails,
never the desktop. Taken, it holds input and refuses captures at once, while
its scenes come down over the still-drawn desktop for at most
`lock.enter_ms`; `locked` waits for that entry to end. The password is typed
into Rust and checked by the `solium-auth` PAM helper; only its yes, or
logind's `Unlock`, ends the lock, and the scene then plays its exit over the
unlocked desktop for at most `lock.exit_ms`. Before any of that, a
configuration's own gesture can pull the scenes down over the unlocked,
interactive desktop with `sol.lock_peek`, a picture that locks nothing; a
lock taken from it continues the entry from there. Every way of locking goes
through one function, `Solium::lock_now` (before sleep, with no entry):
logind's `Lock` and `PrepareForSleep`, `idle.lock_after`,
`sol.lock_now` and the shipped `super+ctrl+l`. It takes the native lock, or,
when `lock.command` names an external locker, runs it, and that locker holds
the lock through session-lock. Before sleep, logind's delay inhibitor is
released when either kind of lock is confirmed on every monitor. Idle
notifications, inhibitors and monitor power are distinct from locking.

Programs launched by Solium inherit the environment saved before Qt modifies
it, with the session's display and activation variables added. The current
fallback desktop identifier is still `Lilium`; it is a legacy session/portal
integration name, not a dependency on a desktop environment. The full setup is
in [session integration](shell-boundary.md#how-the-rest-of-the-desktop-starts).

## Design rules

- **One authority for each state.** Models expose compositor state rather than
  maintaining another window manager beside it.
- **One clock.** Window animation, QML animation and timers use compositor time.
- **Geometry and pixels stay together.** An animation must not use independently
  updated copies of a scene's geometry.
- **Commands are not state.** A request is followed by the resulting state/event.
- **Generic primitives, editable policy.** Modes belong in Lua, window frames
  in QML and effects in TOML and GLSL. Rust supplies the mechanism.
- **A protocol has one concern.** A difficult interface name often signals
  unrelated responsibilities.
- **Window-coupled UI is hosted.** Decorations share the compositor's state and
  scheduling. Ordinary desktop applications may run as separate clients.

See [contribution rules](../CONTRIBUTING.md#rules-learned-the-hard-way) for the
review criteria behind these boundaries.

## Form factors

The goal is one compositor for desktop, laptop, tablet and phone, with different
configuration and input profiles. `SOLIUM_FORM_FACTOR` currently selects input
defaults; it does not supply a complete phone or tablet experience.

Client touch input exists, but compositor touch interaction, configurable
gestures and gesture-driven modes remain open. Cross-scene flights, morphs and
live icon anchors are also planned rather than implemented. See the
[roadmap](roadmap.md) for these directions.

## Non-goals

- Hyprland plugin compatibility or reuse of the old fork's implementation.
- A separate process painting Solium's window decorations.
- A different compositor or animation engine for each device class.
