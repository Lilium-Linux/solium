# Animation

There is one animation engine and one clock. Every window that moves — a tiling
rearrangement, entering overview, a window opening or closing, the genie
`super+m` plays as it minimizes a window — moves through the same code. That is not tidiness: it is why
modes cannot animate inconsistently with each other, which is the usual way a
desktop ends up feeling assembled rather than designed.

## The shape of it

An animation is a **duration** and a **curve**, and it is set on the batch
rather than on the window:

```lua
sol.animate({ duration = 240, easing = "outCubic" })
sol.place(a.id, slot_a)
sol.place(b.id, slot_b)
sol.place(c.id, slot_c)
```

Everything queued after `sol.animate` uses it. Three windows rearranging is one
movement over one interval on one clock — set the feel per window and you get
three animations that happen to overlap, which looks like it.

`duration` is milliseconds. Leave either key out and that half keeps what it
had.

## Curves

![The six named curves, each plotted from start to end: linear, outCubic, outBack, inOutQuad, inOutCubic and spring](animation-curves.png)

Sampled from the engine itself rather than drawn to illustrate it, so what is
plotted is what runs: each panel is `Curve::at` from `crates/animation`, for
every curve `Curve::all()` names. The five with a fixed shape are drawn over
400 ms, and would take whatever duration they are given; the spring is drawn
over the 445 ms `Spring::settle_time` says it takes, which for a spring is an
outcome rather than a setting. `dev/preview` plots any of them live from the
same engine, one at a time, and is the thing to reach for.

Six have names:

| name | |
|---|---|
| `linear` | no easing; for things that should look mechanical |
| `outCubic` | fast start, soft landing — the default, and right most of the time |
| `outBack` | overshoots slightly and settles back; for things *appearing* |
| `inOutQuad` | slow at both ends; for things that *move* rather than appear |
| `inOutCubic` | the same, harder: a longer wind-up and settle, which reads as weight |
| `spring` | physical, and settles when it settles rather than on a schedule |

The distinction between `outBack` and `inOutQuad` is the one worth internalising.
A window arriving wants a little overshoot — it reads as landing. A window
travelling from one place to another wants easing at both ends — overshoot on
something that was already on screen reads as a wobble.

`inOutCubic` is `inOutQuad` with more of both ends: it holds back longer at each
and crosses the middle faster. Reach for it when the distance *is* the point —
the `super+m` genie pulls a window across most of the screen into a strip at
its bottom edge as it minimizes it (`minimize.motion` in `config.lua`), and
wants to feel like it — and for `inOutQuad` when a window
is only moving between two slots.

`spring` ignores `duration` entirely; a spring arrives when it arrives. The
name alone is the default spring, which settles in a little under half a
second (445 ms) with a small overshoot. A table sets its parameters:

```lua
sol.animate({ easing = { spring = { stiffness = 600, damping = 49, epsilon = 0.0003 } } })
```

`stiffness` is how hard it pulls, `damping` how much it resists, `mass` how
heavy it is, `initial_velocity` a throw (a share of the distance a second),
and `epsilon` how close counts as landed, as a share of the distance: the
last step there is that small, since a spring lands on its target exactly
when it settles. A damping of twice the square root of `stiffness × mass` is
critical, the fastest that never overshoots; below it, it rings.

## Interrupted, it carries on

A motion taken over before it lands, by a key pressed again, a mode left on
the way in, a layout changing under a gliding window, starts where the window
is drawn and at the speed it is moving. On a spring, or a curve that starts
from rest (`inOutQuad`, `inOutCubic`), it carries that speed exactly: a desk
sent back half way through a slide slows, turns and comes back, rather than
reversing in a frame or stopping dead. A curve that starts with a kick
(`outCubic`, `outBack`, `linear`, most beziers) still kicks a window that was
slower, so taking over never answers slower than starting fresh, and its kick
is less by whatever speed the window had the other way. Either way the
difference dies away on the new motion's own timing, so it lands where it is
sent, at rest. That is a reason to put anything a key can repeat on a spring.

## Any curve at all

Four numbers instead of a name, and they are the two control points of a cubic
bezier from (0,0) to (1,1):

```lua
sol.animate({ duration = 220, easing = { 0.34, 1.56, 0.64, 1 } })
```

These are exactly the four numbers CSS calls `cubic-bezier`, so a feel you found
on any easing site transfers directly by pasting it. The named curves above are
the ones worth a name; this exists so that a feel nobody anticipated does not
need a compositor release.

`y` may leave 0..1 — that is what overshoot *is*. `x` is clamped to 0..1,
because x outside that is not a curve a clock can walk along: time would have to
run backwards to reach it.

Give it something that is neither a name nor four numbers and it warns and keeps
the default rather than failing. Give it an unknown name and the same. A wrong
easing should cost you a line in the log, not the session.

## One curve per property

A `sol.present` moves everything on the batch's one curve unless it says
otherwise. `motion` gives the drawn rectangle's centre (`x`, `y`), its size
and its opacity a timing of their own, each `{ duration, easing }` as
`sol.animate` takes it, a spring included; what it leaves out is the
batch's:

```lua
sol.present(id, { x = icon.x, y = icon.y, w = icon.w, h = icon.h, opacity = 0,
    motion = {
        -- The centre gets there ahead of the size, so the window closes on
        -- the icon rather than shrinking in a straight line onto it.
        x = { easing = { spring = { stiffness = 520, damping = 46 } } },
        y = { easing = { spring = { stiffness = 520, damping = 46 } } },
        size = { easing = { spring = { stiffness = 320, damping = 36 } } },
        -- Opaque for most of the way, then gone into the icon.
        opacity = { duration = 420, easing = { 0.55, 0, 0.9, 0.45 } },
    } })
```

`x` and `y` apart are also what carries a flick: give each a spring whose
initial velocity is the finger's on that axis, and the window curves the way
the throw went before it settles on its target. The present is done when the
last of them is. `sol.present_from` takes the same `motion`, which is how a
launch's window grows out of its icon with its centre ahead of its size; its
`deform` is the shape it starts in, relaxed to the plain window as it lands.

`client_opacity` fades the window's content inside its pane and leaves the
pane's style alone, and `motion.client_opacity` gives it a curve of its own.
A pane style with a layer `behind` the client that draws the app's icon then
turns the window into its icon as it flies home, as one shape, with nothing
drawn beside it:

```lua
sol.present(id, { x = icon.x, y = icon.y, w = icon.w, h = icon.h,
    client_opacity = 0,
    motion = {
        x = { easing = { spring = { stiffness = 520, damping = 46 } } },
        y = { easing = { spring = { stiffness = 520, damping = 46 } } },
        size = { easing = { spring = { stiffness = 320, damping = 36 } } },
        -- The app until late, then the icon its layer draws.
        client_opacity = { duration = 360, easing = { 0.55, 0, 0.9, 0.45 } },
    } })
```

A launch runs it backwards: `sol.present_from` with `client_opacity = 0`
starts at the icon and fades the app in as it grows.

## Where the feel actually lives

Almost none of it should be in your mode. `config.lua` declares it, and your
mode reads it:

```lua
tiling = {
    motion = { duration = 240, easing = "outCubic" },
    -- The shorter feel for a window snapping back after a drag.
    snap = { duration = 180, easing = "outCubic" },
},
scrolling = {
    motion = { duration = 260, easing = "outCubic" },
    snap = { duration = 200, easing = "outCubic" },
},
workspaces = { motion = { duration = 300, easing = "outCubic" } },
open      = { motion = { duration = 220, easing = "outBack" }, scale = 0.88 },
loading   = { fade = 180 },
fullscreen = { animate = { duration = 260, easing = "outCubic" }, instant = { app_id = {} } },
maximize   = { animate = { duration = 220, easing = "outCubic" }, instant = { app_id = {} } },
```

These defaults come from `config.lua`. Each mode reads its motion settings
and passes them to the shared animation engine. The old `dock.morph` setting
was unused and has been removed; `--check` rejects it. Live-anchor and
launch-morph integration with a dock is still planned.

So changing how tiling feels is one line in `~/.config/solium/user.lua`:

```lua
return { tiling = { motion = { duration = 160, easing = "outBack" } } }
```

A mode that hardcodes its own durations is a mode nobody can tune, which is the
whole reason these are here rather than in the Lua that uses them. `tiling.lua`
takes `config.tiling.motion` and passes it straight to `sol.animate`; that is
the pattern to copy.

The shipped desktop (`crates/solium/default-config`) does not take these
defaults: its `motion.lua` names each kind of motion once, and `user.lua` and
the desktop's own modules move with them. The view travelling (a workspace
switch, scrolling, Alt+Tab, the overview) and windows reflowing where they are
(tiling, maximise, fullscreen) ride critically damped springs, so a key
pressed again on the way turns them; a window let go after a drag settles on a
softer one; a window opening decelerates into place without overshooting; a
change in place, such as how see-through a window is, fades on `inOutQuad`;
and a window going into the taskbar takes the journey on `inOutCubic`. The
wallpaper pans on the workspaces' own spring, so it lands with the windows.

Two of the defaults are worth explaining because the *reason* for the number
is not obvious:

- **`snap` is shorter than `motion`.** A window returning after a drag is
  answering something you just did with your hand, and a long animation there
  reads as lag rather than polish.
- **`open` overshoots, and is the only one that does.** `outBack` goes past the
  window's real size and settles back, which is why it starts at 0.88 rather
  than nearer 1 — a small overshoot needs somewhere to have come from.

## Closing

A window you close shrinks to 0.86 of its size and fades out over 190 ms, on
`inOutQuad` (`present::CLOSING`). The compositor plays that before it tells the
application to close, so the window can still paint while it goes, and by
default the layout moves the other windows into its place at once
(`reflow_on_close`, which can also wait for the fade to land or for the
application to go; [modes.md](modes.md) has the events). A window whose own
application closes it fades the same way, from the last picture it drew
(#126), and so does a loading window whose application never arrives, once
`loading.patience` runs out.

An application is asked first, and its window waits for the answer for
`close.patience`, 100 ms. One that goes fades from that moment, which for an
application that simply closes is the next frame or two. One that draws its
answer in the window itself, as a terminal asking "are you sure?" does, keeps
its window exactly as it is: nothing fades. One that says nothing for that
long fades anyway.

A window that has started fading can still be refused: by a dialog, by a
late answer drawn in the window, or by saying nothing for a second. Then the
window comes back. A layout that puts
it back moves it over the layout's own duration; if nothing places it, it fades
back in where it vanished over 150 ms, on `outCubic`.

Those numbers are the plain fade's, and it is what plays until you name
something else. To tune a close, or an opening, a move or a size change, give
it an effect of its own in `effects.on`: how long it takes and how it is eased
are then yours, and so is what it looks like.

```lua
-- ~/.config/solium/user.lua
return { effects = { on = {
    open = { "fold", duration = 400, easing = "outCubic" },
    close = { "burn", duration = 700 },
    resize = "crossfade",
    move = { "cloth", stiffness = 300 },
} } }
```

A longer close keeps nobody waiting: the other windows move at once, the
application is still asked to close 190 ms in (or as a shorter effect ends),
and the effect plays on over the window's last picture. An application that
refuses gets its window back through the same effect, backwards.
[The effects reference](../crates/solium/effects/README.md) has every key, how
to play one on some windows only, and how to write your own. To keep the
shrink and the fade but change how long they take is a folder of your own too:
a `.vert` and a `.frag` of a line each.

Overview's 260 and 200 ms are the exception that is left; they live in
`overview.lua`.

## Animations you should not write

Some things must not be animated, and the reasons are worth knowing before you
try:

**A resize you are dragging.** `input/resize.rs` says it in a comment: the
window has to be under the pointer's corner *this frame*. An animation puts it
where the pointer was a hundred milliseconds ago, which reads as lag rather
than as polish. `tiling.lua` passes `{ duration = 0 }` while a seam is being
dragged for exactly this reason. Animate motion the user did not personally
drag.

**A locked pointer.** Nothing to animate — the cursor does not move at all,
which is the point of a lock.

**A scene fading itself out.** The dissolve from a loading window to its
application is the compositor's, not the scene's. Whether a window is
see-through is a presentation transform, like where it is and how big, so the
compositor applies it to the scene's picture as it draws it. On the software
renderer a scene could not do it anyway: Qt repaints only what it thinks
changed, onto the pixels already there, so each half-transparent frame lands on
its own opaque previous one and nothing fades. `loading.fade` is the setting.

## What it costs

Drawing is damage-driven: a still screen draws nothing at all. An animation
therefore has to *ask* for the next frame, and everything in the engine does —
but it means an animation that never ends is a compositor that never stops
drawing. The `pulse` pane style animates continuously while its window is
focused, and keeps the compositor drawing for as long as it does. That is a
fair trade you are making knowingly; making it by accident is not.

The clock is read fresh rather than sampled once per frame, and there is a test
asserting so. That is not an optimisation, it is a correctness property: a
cached clock froze whenever the screen was still, so a binding pressed after a
quiet minute started its animation a minute in the past and was already finished
by the time anything drew it. Animations that work only if you have been doing
something are worse than none.

QML runs on the same clock. An animation in a pane style, a `sol.surface`
scene or a hosted shell advances on the compositor's clock, which each frame
brings up to date before Qt's events are delivered, so it cannot drift against
the window transforms beside it. Between frames, the compositor's own event
loop serves Qt's timers and the descriptors Qt waits on, on that same clock.
So a QML `Timer` fires on time on an idle desktop, and costs a frame only when
it changes what the scene draws (#164). The keyboard pill's timed hide is such
a `Timer`.

See also: **[modes.md](modes.md)** for what to animate,
**[ricing.md](ricing.md)** for the settings file.
