# Effect folders

An effect is a folder of a description and GLSL: `effects/<name>/effect.toml`,
which says what the effect takes and how it runs, as data, and the shader
files beside it that draw it. No effect is written into the compositor, and
none runs code of its own on the CPU: Solium reads the description and runs
it. Solium gives every effect the same generic pieces to build from, and the
effects that ship with it are folders like any other, here, to read, copy and
change. Yours go in `~/.config/solium/effects/<name>/`
(`$XDG_CONFIG_HOME/solium/effects/` when that is set), and a folder of yours
shadows the shipped one of the same name, name by name, as a pane style's
does: copy a shipped folder there, change it, and everything that names it
uses your copy. A folder with no `effect.toml` in it is skipped, so an empty
one made and not filled yet does not cost you the shipped effect of that
name. Effects were once described in Lua, in an `effect.lua`: a folder of
yours with only that is skipped too, and named on the overlay as needing an
`effect.toml`.

A name is lower-case letters, digits, `-` and `_`: `blur`, `soft-glow`,
`fade_2`. It is a name and never a path, because an effect is named in rules
and by other effects, where a path would mean nothing: `Blur`, `my/blur` and
`../blur` name no effect.

An install puts the shipped folders in `share/solium/effects/`, beside the
shipped QML and Lua: `/usr/share/solium/effects/` for the Fedora package,
`~/.local/share/solium/effects/` for `dev/install.sh`.

## Nothing changes until you name one

A folder on disk changes nothing by being there. Solium loads only the effects
your configuration names, in a rule, in `effects.on` or in a binding, and the
effects those name in turn. Every other folder is left alone, yours and the
shipped ones alike.

A folder only `sol.present` plays is named when the first present names it,
so that present finds it not yet loaded and draws the window flat. Name it in
`effects.load` and it loads with the configuration instead, before anything
plays it:

```lua
sol.effects({ load = { "genie" } })
```

## Rules

A rule puts an effect in a slot of a part of a window, or of a surface. Rules
go in your configuration, in `effects.rules` (in `user.lua`, a list that
replaces the shipped empty one whole), and `init.lua` hands them over with
`sol.effects`:

```lua
return {
    effects = {
        rules = {
            { match = { app_id = "mpv" }, part = "client", slot = "replace",
              effect = { "blur", source = "self", passes = 2 } },
        },
    },
}
```

| Key | What it takes |
|---|---|
| `match` | `"*"`, or a table of what to match: `app_id`, `title`, `monitor`, `style` (a bare window's is `"none"`), `focused`, `fullscreen` (such a window has no frame, so its `style` is `"none"`, and one with its monitor to itself has no effects either unless `fullscreen.scanout = false`), `maximized`, `floating` (no layout holds the window in a tile) and `tiled` (one does, and it is neither maximised nor fullscreen), `client_side` (its application draws its own titlebar, and the style draws its client-side frame) and `blur_region` (its client asked for what is behind it to be blurred, #78) as `true` or `false`, and `values`, a table of what the configuration handed the window with `sol.frame(id, { ... })` (each key equal to the boolean, number or word given, and `false` also matching a key never handed: `values = { snapped = false }`), for a window's parts; `surface`, `monitor` and `fullscreen` (whether a window fills its monitor) for a hosted scene's `region:<name>`; `surface` for a scripted surface's; `layer_shell` and `blur_region` for a layer surface's; `state` (`carrying`, `accepts`, `refuses`, `dropping` or `returning`), `action` (`none`, `copy`, `move` or `ask`), `mime` (true of any type it is offered as) and `monitor` for a drag. A word is exact, `"*"`, or a prefix ending in `*` (`"org.gnome.*"`); there are no Lua patterns. A key of another kind of part's is refused. `focused` is whether the window is drawn focused, `fullscreen` and `maximized` whether Solium last told it to be, and `sol.windows()` gives every one of a window's keys, so you can see what a rule will match |
| `part` | `pane` (the window's frame and client, not its popups), `client`, `popup` (all of a window's popups at once), `layer:<name>` (a pane style's layer), `region:titlebar` (the band along the one side a pane style reserves most for: the window's full width above or below the client, its two outer corners rounded as the client's largest, or square down a side between those; a style that reserves its most on two sides or more, such as `border`, or nothing, and a bare window have none; its own pixels, which `self` reads, are the band of the layer its slots go around, and what that layer draws round it within the effect's reach; a `replace` takes the band out of that layer), `region:<name>` (an item of a hosted scene that says `Solium.region: "<name>"`, or a prefix ending in `*`: its rounded rectangle where the scene draws it this frame; the rule beats the item's own `Solium.material`), `surface:<name>` (one scripted surface on one monitor), `layer_shell:<namespace>` or `drag` (what an application drags, its icon or the scene in its place: [Your own drag](../../../docs/ricing.md#your-own-drag)) |
| `slot` | `behind` the part, in `front` of it, or `replace` it. A `pane`'s go around its frame and client and under its popups, so a menu stays on top; a `client`'s between the pane style's layers and the client; a `popup`'s around the popups; `region:titlebar`'s around the pane style's layer named `bar` (else its first `frame` layer) and a `layer:<name>`'s around that layer; a scripted or layer surface's just under and over it; a `drag`'s just under and over its icon, between `drag.scene`'s two |
| `effect` | an effect's name; a link, `{ "blur", passes = 3 }`, with the effect's params beside its name, or `{ effect = "blur", passes = 3 }`, the same with the name under its own key (a TOML or JSON table cannot hold both a list and keys); a chain of links, run in order, each reading the last one's result, `{ { "blur", source = "self" }, { "tint", amount = 0.1 } }`; or `false`, which empties the slot |
| `source` | what the chain's first input reads in place of its own: `"self"`, the part's own pixels; for an effect reading the `backdrop`, `"xray"` (the default: the layers below the part's band, the wallpaper first), or `"live"`, everything drawn beneath the part, the windows under a bar included (T3, below). `"auto"` is read as `"live"`: what is beneath a part with no window under it is the xray picture, kept until it changes. On the rule or in its first link, never a later one |
| `mask` | how the result is cut: `"shape"`, the part's own shape (the default: the client's own rectangle and rounded corners for `client`; the whole window rounded at its largest corner for `pane`; the band, as above, for `region:titlebar`; the rectangle for the rest), `"alpha"`, the alpha of the part's own pixels, which needs `source = "self"`, or `"region"`, the region the part's client asked to have blurred through ext-background-effect (#78), and nothing where it asked for none: a window's `client` or a layer surface |
| `memo` | `false` shares nothing of this rule's chain per monitor: each part runs its whole chain over xray, whatever `effects.memo.split` says (see *The memo*). `true` unless you say so |
| `cut` | which xray a chain reading the `backdrop` reads: `"below"` (the default), every layer `effects.xray.layers` names below the part's own; or `"background"`, the wallpaper alone, even where `layers` has `"bottom"` |
| `fade` | how the slot comes and goes as the rule starts and stops matching (a window gaining or losing the keyboard, say): `{ duration = 240, easing = "outCubic" }`, a duration in milliseconds from 0 to 60000 and a curve by name, `outCubic` when not given. The slot's result is drawn at an opacity that eases from 0 to 1 when the rule starts to fill the slot, and from 1 to 0 when it stops, the result drawn as it is and nothing run again for it; a `replace` instead crossfades from its part's own pixels to its result and back (*Crossfades*, below), so nothing behind the part shows through it on the way; turned round part of the way, it goes back from where it got to. When the rule takes the slot over from another rule that has a `fade` too, the slot crossfades from that rule's result to its own over this rule's fade (*Crossfades*, below). Left out, or `false`, the slot is filled and emptied at once, and taken over at once |

A link may also give `reach` and `bleed`, in pixels, in place of the
effect's own. A chain reads as far around its part as its first link
reaches, and draws as far beyond it as all its links bleed together. It runs
over one box, its part grown on every side by the further of the two, since
what it draws is the size of what it reads: a border drawn just outside a
window needs `bleed = 3` and no `reach`, and reads nothing it did not ask for
but transparency there. Whatever the box, `mask = "shape"` still cuts the
result to its part's shape unless the chain reads `shape`, so an effect that
draws outside its part reads `shape` and owns its edges.

`sol.effects` may be called again at any time, and the rules it hands over
replace the running ones. When they are the same rules with nothing changed
but their links' params (an animated radius, say), every slot keeps what it
captured and only its chain runs again at the new params, so a configuration
may animate a param by handing its rules over each step. Anything else, a rule
added or reordered, another effect, or a param that makes an effect run other
passes, starts every slot afresh.

A pane style may give rules of its own, for the windows it frames, in an
`effects.toml` beside its `Pane.qml`
([pane styles](../qml/panes/README.md#effectstoml)). For one part and one slot
the later rule wins: a pane style's rules first, then yours, so yours win
over a style's, and a later one of yours over an earlier one. `effect = false` in a later rule empties the slot an earlier one
filled. The part itself is always drawn: `behind` and `front` only add, and a
`replace` whose effect fails draws the part as if no rule named it. A part's
`replace` takes the part's place and nothing else: its `behind` and `front`
are drawn around it still, so an outline in a `client`'s `front` goes over
a window whose own pixels a `replace` made see-through.

Rules are applied whole. When your configuration loads, every effect a rule
names is loaded and every link bound with its params, and one rule that
cannot be (a key misspelled, a part or a slot that does not exist, an effect
nobody ships, a param it does not have, a shader that fails its checks) keeps
the whole set out: the rules that ran before stay, and what is wrong is on
the overlay, by the rule's number and key, or at the effect's own file and
line when the effect is what failed. `solium --check` fails on it too.

Some of what a rule can say waits for a later part of Solium, and is refused
until then, by name: regions other than the
titlebar, `part = "output"`, `keep`, a `surface` match naming a plane, and an
alpha mask without `source = "self"` likewise. This build reads, checks and
binds rules, names a broken one on the overlay, and draws an effect in its
slot, as far as its tier allows, below.

### Crossfades

When one rule takes a slot over from another, a window's `replace` with
the keyboard handing over to its `replace` without, say, and both rules
have a `fade`, the slot crossfades from the first rule's result to the
second's over the second's fade. Both rules' results are kept, each
captured and run as it would be alone, for as long as that takes; turned
round part of the way (the keyboard back before it is done), it goes back
from where it got to. So a window's own pixels can be eased between two
opacities as it gains and loses the keyboard, while a blur `behind` it
stays solid:

```lua
local function see_through(focused, amount)
    return {
        match = { focused = focused }, part = "client", slot = "replace",
        source = "self", effect = { "alpha", amount = amount },
        fade = { duration = 200, easing = "outCubic" },
    }
end
return { effects = { rules = { see_through(true, 0.95), see_through(false, 0.80) } } }
```

(`alpha` is an effect of your own: `return sol_tex(uv) * p_amount;`.)

The two results are mixed before they are drawn, each pixel the one
result's and the other's weighted by how far the crossfade has got, and
that drawn in the slot's place once; a `replace` draws nothing of its part
under it. Not one over the other at opposite weights: the one on top would
cover the one below as well as add to it, so the same window at 0.95 and
0.80 would meet half way at 0.69, below both, and dip on every change of
focus. Mixed, it passes through 0.875 there, and through every opacity
between the two. Under a warp (a tilt, a genie) a `behind` slot drawn
beneath it lays its two results one over the other, and dips so for as
long as a crossfade and a warp meet.

A `replace` whose rule comes or goes, with no other rule to hand over to
or from, crossfades with its part's own pixels the same way: a window
going fullscreen, where a rule on `fullscreen = false` stops matching,
passes from its see-through result to its own pixels, whole, over the
rule's fade, and leaving fullscreen back again, never through nothing and
with nothing popping in at the end. Once the crossfade is done nothing is
left on the part, so a fullscreen window with no rule is drawn straight
from its own buffers again. A `behind` or a `front` only adds to its part,
so it fades from and to nothing.

A rule without a `fade` takes its slot over at once, as one with a `fade`
does from a rule without one: that rule's result is not kept, so the slot
comes in as if it had held no rule. A third rule taking the slot part of
the way through crossfades from the rule being crossfaded to.

## When a window opens, closes, moves or changes size

`effects.on` names what the compositor plays on a window's whole picture, its
frame, its shadow and its open menus with it:

```lua
-- ~/.config/solium/user.lua
return { effects = { on = {
    open = { "fold", panels = 2 },
    close = { "burn", duration = 800 },
    resize = "crossfade",
    move = "cloth",
} } }
```

Each is a link as a rule writes it, a name or `{ "burn", its params }`, or
`false`, which every one is until you say otherwise: the motion is then
exactly what it is without any of this, and costs nothing. To play one on
some windows only, write a list of entries; a `match` takes what a rule's for
the `pane` part does (`app_id`, `title`, `focused`, `monitor`, `style` and
the rest), and **the later entry that matches wins**:

```lua
close = {
    { effect = "burn" },
    { match = { app_id = "kitty" }, effect = { "fold", axis = "right" } },
    { match = { app_id = "mpv" }, effect = false },   -- the plain fade
},
```

A link gives the engine these beside its effect's own params. What it leaves
out is the folder's, and then Solium's:

| Key | What it is |
|---|---|
| `duration` | how long it plays, in milliseconds, up to 10000; a size change's is its glide's when nothing says. Not a move's, which lasts as long as its spring does |
| `easing` | its curve, by name, as in [docs/animation.md](../../../docs/animation.md) |
| `axis` | `down`, `up`, `left` or `right`: what `sol_axis` and `sol_phase` say; `down` when nothing does |
| `bleed` | how far past the window its pixels draw |
| `perspective` | how far away the viewer is, in logical pixels, for a mesh with depth; `effects.perspective`, 1400, when nothing says |
| `stiffness`, `damping` | `move` only: the spring that pulls the lag back, 420 and whatever settles soonest without swinging past |
| `glide` | `move` only: `true` sways the windows a layout glides as well, about their middle |

An effect may be pixels alone (a `frag` and no `mesh`: the window stays where
it is, and the frag draws in a picture `bleed` larger than it), a shape alone
(a `mesh`), or both. It is told how far it has gone the same way each time:
**`sol_progress` is 0 where the window is at rest and 1 at the far end**, so
one folder both opens and closes.

| Event | `sol_progress` | `sol_direction` | What else it reads |
|---|---|---|---|
| `open` | 1 to 0, from the window's first frame, its loading scene included | +1 | |
| `close` | 0 to 1 | −1 | |
| `resize` | 1, as it was, to 0, as it is | 0 | `sol_old(uv)`, the window from before, for a frag whose `inputs` are `["self", "old"]` |
| `move` | how long the lag is against the window's diagonal | 0 | `sol_grab` and `sol_lag` |

**A close does not wait for its effect.** The layout moves the other windows
at once, the keyboard goes to the next one, and the application is asked to
close 190 ms in, as without an effect, or as the effect ends if that is
sooner; the effect plays on over the window's picture, live while the
application draws and its last one once it has gone. A window whose own
application closes it plays the same, whole. An application that refuses has
its window back through the same effect, run back to none, and a close
interrupted part of the way starts back from where it was. A window closed
while it is still opening goes out by playing its opening back. One closed
before its application arrived has nobody to ask, and goes as its effect ends;
until the application arrives a `match` on `app_id` reads the name of the
program it was launched as.
`close_landed` is sent when the effect has ended.

**A size change waits for nothing.** The picture from before is taken on the
change's first frame and held until the effect ends, and `sol_tex` is the
window live. An edge dragged by hand is no size change here: it is under
your hand on every frame.

**A move is a spring.** `sol_grab` is where on the window it is held, and
`sol_lag` how far behind that what hangs from it is, in pixels; the spring is
worked out exactly for the time since the last frame, so it is the same at 60
Hz and at 260, and is drawn on every frame. With no lag the window is drawn
as any window; once it has settled no frame is asked for.

One effect is drawn at a time: a `sol.present` with a `deform`, then an
opening or a closing, then a size change, then a move. None cuts in on
another: a window still lagging behind a hand changes size without its
`resize`, and one dragged while another effect plays begins to lag when that
is over, from nothing. One whose shader does
not compile, whose params do not bind or whose folder is missing is named on
the overlay, and the plain motion is played in its place; one that fails part
of the way goes on as the plain motion from where it was. `solium --check`
binds each.

Glass behind a window follows it through all of this: it is drawn on the same
mesh, and a frag that takes some of the window away takes as much of the glass
behind it. Solium finds out how much by running the frag once more on the
glass's pixels, for a window that has any and only while it plays.

## Tiers

What a rule's chain reads decides what it costs, and which tier it is in. The
tier is fixed when the rules are applied: a reload is what changes it.

| Tier | What the chain reads | What it costs | In this build |
|---|---|---|---|
| T0 | nothing of the frame: only `shape` and its own states (a border, a glow, a gradient) | no capture. It runs once, and again only when its params or the part's size change, whatever the window draws under it: on every pass the part changes size (a drag on its edge), unless `effects.motion_hz` caps how many times a second (its last result stretched over the part between). Its `sol_tex` reads a transparent texel | runs |
| T1 | the part's own pixels: `self`, or its first input given `source = "self"` | a capture of the part, padded by the chain's `reach` or its `bleed`, whichever is further, drawn again only when the part commits. The chain runs again only then, or when its params or the part's size change; otherwise its last result is placed as it was | runs |
| T2 | the `backdrop`, what is behind the part, from xray: a sharp picture of the layers below the part's own, per monitor (`effects.xray`) | xray is drawn only on a monitor a T2 part is on, and again only when what is in it changes. The chain's start that reads only the backdrop (a blur) runs once per monitor and is shared (*The memo*); the rest runs per part, at the part's own size, again only when the part moves, its params change or xray is redrawn. A plain blur runs nothing per part: each part is a crop of the shared result | runs |
| T3 | the live backdrop, with `source = "live"` or `"auto"`: everything drawn beneath the part, the windows under a bar included, not only the layers below its band | a cut of its own, per part and monitor, drawn as xray's are (at `effects.xray.scale`, kept for `keep_ms`) and again only when something beneath the part changes: a window moving under a bar draws it each frame it moves, and a still desktop draws it once. The chain then runs as T2's does, from its memo and per part. On a monitor showing one, nothing is scanned out on an overlay plane, which the cut could not hold. A window beneath is held as it is drawn without effects of its own | runs |

A rule in a tier this build cannot run is an error, not an effect that draws
nothing: the rules that ran stay, the overlay names it, and `solium --check`
fails on it, so a rule that cannot work yet says so. The shipped `blur` reads
the backdrop, so `{ "blur" }` behind a translucent window blurs what is behind
it (T2), `{ "blur", source = "live" }` blurs the windows behind it as well
(T3), and `{ "blur", source = "self" }` blurs the part's own pixels (T1).
An effect that reads its part's own pixels always captures the part for now,
a tint or a dim included; drawing one inline, with no capture, comes later.

A part on `background` has nothing below it to read, so a T2 rule there
wants no slot and is no problem either. A window across two monitors has a
T2 result on each, each from that monitor's xray, with a seam at the edge
(`effects.xray.straddle = "own"` keeps only its own monitor's). While the
session is locked no rule's slot is wanted at all: nothing of the session is
captured, run or read behind the lock.

### Moving and warped parts

A T2 part reads the backdrop where it is drawn, on every pass. Through a
glide or a drag (a relayout, `sol.place`, `sol.present` with a rectangle) a
plain blur only moves its crop of the shared result and runs nothing, and a
chain with steps of its own per part runs them again on every pass its box
moves, and not at rest, so what shows through it is where the part is on
every frame. `effects.motion_hz` (0, every pass, unless you change it) is a
cap for a weak GPU: at 10 to 1000 the steps run at most that many times a
second, the last result drawn where the part is between, so what shows
through lags where the part is by up to that long's worth of its motion (at
60 on a 260 Hz monitor, about four frames) and is where it is again within
one tick of its stopping. A backdrop redrawn under it, or its params
changed, runs it at once either way. Under a warp (a tilt, a genie, an open or close that
warps) the part's `behind` slot is drawn beneath the warp, through the same
mesh, each pixel reading the backdrop under it on the screen, and the
window's own picture keeps a hole in the part's shape there, so what is
behind the window shows through it as it does at rest. A chain whose steps
per part read the part's shape (a refraction) runs them over the warp's
bounding box, not the bent outline. A `front` or `replace` T2 slot, and every
T0 and T1 slot, stays in the window's picture at rest and bends with it; a T1
slot is live already, since its capture is drawn again on every commit.
`effects.xray.warped = "rest"` keeps every warped slot in the window's
picture, reading the backdrop where the window rests: cheaper, and bent with
it.

### The memo

A T2 chain is split when the rules are applied: its start, as far as it reads
only the `backdrop` and earlier such steps, is run once per monitor and xray
cut and shared by every part whose chain starts the same way (five frosted
titlebars are one blur); the rest runs per part and reads each shared result
as the input `memo:<step>`. A step that reads anything only a part has
(`sol_content`, `sol_shape`, `self` and the rest), or a stage marked
`per_part = true`, ends the shared start. In a shared step `uv` spans the
monitor and `sol_size` is the monitor's, so positional work belongs in a
part's step. With nothing left per part (a plain blur) a part runs no pass at
all: it is drawn as a crop of the shared result.

`effects.memo` says how: `split = "resize"` (the default) shares up to the
last step that changes size, so a trailing tint stays per part;
`"longest"` shares the tint too, and `"off"` shares nothing. A rule's
`memo = false` is `"off"` for that rule alone. A shared result nobody reads
is given back after `keep_passes` passes (0 by default), and `budget_mib`
caps what they hold together (0, no cap, by default): past it a part that
cannot be given its shared results runs its whole chain itself, a part that
read them the pass before keeps them, and the first refusal at a cap is said
in Solium's log. `SOLIUM_XRAY_REBUILD=always` draws xray and runs every shared
result on every pass, for measuring; the PACING line and the trace count both
(`xray_builds`, `memo_runs`).

Whatever the tier, an effect that fails, in its description, its checks, its compile
or on the GPU, leaves its part drawn as if no rule named it: a `replace` draws
the part and a `behind` or `front` draws nothing. With no rules, nothing is
resolved, captured or run, and a window is drawn exactly as it would be
without effects at all, a fullscreen one straight from its own buffers.

## When it is read, and when it compiles

An effect's folder is read when your configuration loads, and again at every
reload, with no GPU: its `effect.toml`, its params and the checks of its
shaders below. Its shaders are compiled on the GPU just before the next frame.
An effect whose files have not changed is kept as it is, compiled and all, so
a reload that changes something else rebuilds nothing. A new version that
fails, in its description, its checks or its compile, leaves the version that ran
before it running; an effect that has never compiled is left out, as if it
were not named. A shader that failed to compile is not compiled again until
its file changes, or until a reload, which tries every failure once more.

## When something is wrong

What is broken is named with its file and line in the top-right corner of
your primary monitor, for as long as it is broken: a mistake in an
`effect.toml`, a check of a shader that fails, a compile the GPU refused, a
mesh that does not rest where the window is ([below](#writing-a-vert)), a
rule that cannot be applied (above), a
pane style's `effects.toml` that does not read or a rule of it that cannot
be bound, a key of `effects` outside its
bounds (which keeps the rules and keys that ran). A
configuration that fails to reload is listed there too, at its own line, and
the configuration that was running before it keeps running. The list goes
when a reload leaves nothing broken. A version of an effect that fails keeps
the one that ran, as above, and a reload tries every recorded failure once
more.

The list is configuration like the rest. The compositor hands the rows to Lua
as `sol.problems()` and tells a `problems` listener when they change;
`lua/problems.lua` and `qml/problems.qml` draw them, and a configuration that
leaves out `require("problems")` has no overlay.

## Checking a folder

```sh
solium --check ~/.config/solium/effects/<name>
```

checks one effect folder and starts nothing: its `effect.toml`, every key in
it, the checks of its shaders below, and the effects it
names in turn (`pixels`, a `fallback` naming an effect, a `use` stage),
looked for beside it
first and then among the shipped folders, as when it runs, so a copy of a
shipped effect that names another shipped one passes.
Errors are printed at their file and line and exit 1; warnings are printed
and pass. `solium --check .` inside the folder does the same.

Its shaders are compiled on this machine's GPU, on the first render node, and
only there: a compile says what this machine's driver accepts and nothing
more. NVIDIA's accepts GLSL that Mesa's refuses, such as a loop bound that is
not a constant, or an `int` where a `float` is wanted, so an effect meant for
other machines is worth checking on one with Mesa as well. The same GPU is
asked whether it can draw into `rgba16f`, so an effect whose every version
needs it fails there. With no render node it says `shaders not compiled: no
render node` and `formats not checked: no render node`, keeps every version,
and that is not a failure.

Plain `solium --check` checks every folder in your `effects/` this way,
named or not, and every effect your configuration's rules name, and then
binds each rule as the compositor would, so a rule it would refuse fails
there too. Rules that do not parse fail by their number and key, and are not
bound; nor are the rules of a `sol.effects` whose own keys (`limits`, `present`, `xray`, `memo`) are refused, which fails naming the
key, since the session refuses that whole call: it says `rules not checked:
they did not parse, or their sol.effects was refused`. A folder with no
`effect.toml` fails (one with only an old `effect.lua` says so), and so does one whose name cannot
name an effect, such as `Blur`, since nothing could use it. The
`effects.toml` of each pane style of your own is read too, and fails on what
the overlay would name.

## What `effect.toml` says

`effect.toml` is a [TOML](https://toml.io) document. Every key in it is
checked, and a key Solium does not know is refused by name, with the key you
probably meant, at its line, so a typo never quietly means a default. Blur,
as it ships:

```toml
api = 2
inputs = ["backdrop"]
reach = "ceil(offset * 2 ^ (passes + 1))"
fallback = [{ passes = 2 }, { passes = 1 }]

[params]
passes = { default = 3, min = 1, max = 6, int = true }
offset = { default = 3, min = 0 }

[[stages]]
repeat = "passes"
pass = "down.frag"
scale = 0.5

[[stages]]
repeat = "passes"
pass = "up.frag"
scale = 2
```

| Key | What it is |
|---|---|
| `api` | `2`, the version of this format |
| `inputs` | what the effect reads: `self`, `backdrop`, `shape`, `old`, or `state:<name>` of its own |
| `params` | its knobs, below |
| `frag` | a one-pass effect's shader, a file in the folder |
| `stages` | a many-pass effect's passes, `[[stages]]` tables, below |
| `pixels` | another effect's name, whose `frag` draws this one's pixels |
| `mesh` | a geometry effect's `.vert`, a file in the folder, [below](#writing-a-vert) |
| `grid` | a geometry effect's grid: `{ along = 48, across = 8 }`, which turns with the direction the window moves in, or a fixed `[cols, rows]` |
| `reach` | how far beyond its part the effect reads, in pixels: a number, or an [expression](#expressions) of the params |
| `bleed` | how far beyond its part the effect draws, likewise |
| `opaque` | `true`, or an expression of the params that is not 0, when the effect leaves no pixel of its part's shape see-through. What lies under it is then not drawn there, which for a stack of windows over glass is most of the frame. Say it only when it holds at every pixel: a hole shows whatever was in the buffer |
| `opacity` | an expression of the params, 0 to 1, for an effect that does nothing but draw its input at that opacity. A `replace` on a window then draws the window itself at it, without taking a picture of the window each time it changes; a window of several surfaces still goes through the shader, since those would show through each other |
| `animate` | `true`, or an expression of the params that is not 0, when the effect moves by itself, by `sol_time`. It is then run again for every frame of its monitor in which its last result was seen, and for none while nothing of it is: covered, on another workspace, or on a monitor that is off. An effect whose `animate` comes out as 0 (`animate = "speed"` at `speed = 0`) is run as one that says nothing. Of a chain, any link's makes the whole chain run again |
| `fallback` | cheaper versions to fall back to, in order: each a table of params, or another effect's name |
| `duration` | how long it plays, in milliseconds |
| `easing` | its curve, by name: `outBack`, `inOutQuad` and the rest of Solium's curves |

An effect draws something, and says how once: `frag` or `stages`, not both,
or a `mesh`, or `pixels`. `motion` is refused until motion tokens exist; give `duration`
and `easing`. `image:` inputs are not read yet, and are refused.

### Fallbacks

```toml
fallback = [{ passes = 2 }, { passes = 1 }, "frost"]
```

Wherever the effect is used, its stages are put in place for the params it
was given, and again for each `fallback` in order: a table of params given
over those, or another effect at its defaults. That happens when the
configuration loads, never once a frame. A GPU that cannot draw into
`rgba16f` drops every version with a pass or a state in that format, so the
effect starts at the first version that does not; if none is left, the
effect is not drawn and is named on the overlay. Until Solium's first frame
has asked the GPU, every version is kept. An effect a `fallback` names is
loaded with it, and an effect draws only once the shaders of every version
compiled.

### Params

```toml
[params]
passes = { default = 3, min = 1, max = 6, int = true }
offset = 3
tint = [0, 0, 0, 0.3]
```

A param is its default, or `{ default =, min =, max =, int = }`, and its
default's kind is the param's: a number (a whole one with `int = true`;
`3` without it is the number 3.0), four numbers, or `true` or `false`.
There are no word params: nothing in an effect reads one, neither an
expression nor a shader. Its name is lower-case letters, digits and `_`,
and it may not be one of the words said beside params where an effect is
used: `source`, `mask`, `keep`, `effect`, `geometry`, `pixels`,
`decoration`, `duration`, `easing`, `motion`, `from`, `to`, `axis`, `reach`
and `bleed`. Params are read in the order of their names, whatever order
the file gives them in.

Where the effect is used its params can be given, as in
`{ "blur", passes = 2 }`. A param the effect does not have is refused, with
the one you probably meant; a value of another kind is refused; a whole
number is a fine value for a fractional param; and a value outside `min` and
`max` is clamped, with a warning. An expression of the params, such as
`reach`, is worked out from the params as they were bound.

A geometry effect played by `sol.present` packs its params into numbers (a
number, a whole one, a boolean as 0 or 1, four numbers as four), so a
present can blend them between two presents: at most
`effects.limits.params` of them (8 unless you change it, up to 64), and no
word param. One with more, or a word, is named on the overlay and the
window drawn undeformed; nothing is cut.

### Stages

A many-pass effect lists its passes as `[[stages]]` tables, in order. Each
says its kind with one key:

| Stage | What it does |
|---|---|
| `pass = "<file>.frag"` | draws one shader into a texture of its own. `sol_tex` reads the last result, or the effect's first input in the first pass. `scale` sizes it against what it reads, rounded up to whole pixels, 1 when not given; `format` is `"rgba8"`, the default, or `"rgba16f"`; `uses = [ … ]` lists the other textures it reads, by name, at most seven, since a pass reads eight textures with its `sol_tex`; `input` names what `sol_tex` reads in place of the last result; `per_part = true` says it must run for each part alone: a pass that reads only the backdrop may otherwise run once for a whole monitor and be shared by every part on it, and one whose `.frag` reads a part's own names (`sol_content`, `sol_shape`, `sol_progress`, `sol_self` and the like) never is |
| `save = "<name>"`, `get = "<name>"` | names the last result; makes a named result the last one again |
| `use = "<effect>"` | runs another effect's stages here, on the last result, with `params = { … }`: each a value, or an [expression](#expressions) of this effect's params. The names it saves are its own, and where it reads its first input by name it reads what it was given. It is put in place when the effect is loaded, so it costs nothing while the effect draws |
| `state = "<name>"` | a texture kept from one run to the next, made by its own `stages = [ … ]` from the effect's inputs and the states before it, and made again only when what it `depends` on changes: `"shape"`, `"params"`, or `"self"`, a commit of the part's own surface; and when its size changes with the part's, or a state it reads is made again. Later stages read it by its name. `format` and `scale` as for a pass |
| `stages = [ … ]` alone | the stages in it, in its place: how one `when` or `repeat` covers several |

Any stage may also say:

| Key | What it does |
|---|---|
| `repeat` | how many times the stage runs: a whole number, or an expression giving one, from 0 to 256 (`repeat = "passes"`); or `{ over = [64, 32, …], as = "<name>" }`, once for each number in `over` with `p_<name>` set to that number in its shaders, a new name, not one of the effect's params |
| `when` | an expression: the stage runs only when it is not 0 (`when = "soften_passes >= 1"`) |

Both are worked out when the effect is loaded and where it is used with other
params, never once a frame, so a stage repeated `passes` times costs nothing
while the effect draws.

A pass with a `scale` above 1 after passes below 1 is the size of what the
matching smaller pass read, so a blur that halves a window three times and
doubles it three times comes back to its exact size, odd or not. Every stage
is checked as the file's own keys are, and a key a stage does not take is
refused with the one you probably meant. A name an effect saves or makes a
state is a new GLSL name, because every pass reads it as `sol_<name>`:
lower-case letters, digits and `_`, not one of the `sol_` names below, and
not another of its names followed by `_box`, `_clamp` or `_sampler`. An effect may not
use itself, directly or through others, and one effect runs at most 256
passes, its states' included. `depends = "region"`, an outline a region publishes, waits
for regions, and is refused.

### Expressions

Where a number is worked out from the params, in `reach`, `bleed`, a stage's
`repeat` and `when`, and a `use`'s params, it is written as a string:

```toml
reach = "(soften_passes >= 1) * ceil(soften_offset * 2 ^ (soften_passes + 1)) + 1"
```

An expression has numbers, the effect's params by name, `+ - * / ^`,
the comparisons `< <= > >= == ~=` (and `!=`), `and`, `or`, `not`,
parentheses, and the functions `min`, `max`, `clamp(x, low, high)`,
`floor`, `ceil`, `abs` and `sqrt`; nothing else, so it cannot loop or
call anything, and Solium works every one out itself, in microseconds,
whenever params are bound. Operators bind as in Lua: `^` first (from the
right: `2 ^ 3 ^ 2` is 512), then a unary `-` and `not`, `*` and `/`, `+`
and `-`, the comparisons, `and`, `or`. Every value is a number: a
comparison is 1 or 0, a param that is `true` is 1, and `and`, `or`, `not`
and `when` take anything but 0 as true. A param that is four numbers is
no number and is refused in an expression, as is a name that is not a
param, with the one you probably meant. A value that is not a number of
pixels, or a `repeat` that is not a whole number of times, is refused
where the effect is bound, naming the stage.

## Writing a `.frag`

A shader file is GLSL ES 1.00 (`#version 100`), the language every program in
Solium is written in, the warp's included. It defines one function, which is
called for every pixel the pass draws:

```glsl
vec4 sol_effect(vec2 uv) {
    vec4 c = sol_tex(uv);
    return vec4(mix(c.rgb, vec3(c.a), p_amount), c.a);
}
```

`uv` runs from 0 to 1 across the box the pass draws, (0, 0) at its top-left.
Every texture a pass reads is sampled linearly, so a read between two texels
blends them, as a blur's taps want, and `sol_tex` past its edge reads the
edge texel itself.
Your file is compiled as it is, between a prelude Solium writes for the pass
and a few lines that call `sol_effect`, and it stays a source string of its
own, so the line numbers Solium reports from the compiler are your file's own
lines, however the driver counts them. Do not
write `#version`, a `precision` or a `uniform` named `p_…` or `sol_…`: the
prelude has them, and a `uniform` of yours with one of those names is an
error at its line.

| Name | What it is |
|---|---|
| `sol_tex(uv)` | the pass's input: the previous pass's result, or the effect's first input in the first pass, clamped at its edge |
| `sol_texel`, `sol_size` | one texel of that input, in `uv`; the size of what the pass draws, in pixels |
| `p_<param>` | each of the effect's params, declared from `params`: a number is a `float` (an `int` with `int = true`), a boolean an `int` 0 or 1, four numbers a `vec4`; a word has none |
| `sol_<name>(uv)`, `SOL_HAS_<name>` | another texture the effect reads, by name: `sol_self`, `sol_backdrop`, a name it saved, or a state's. A read past its picture's edge reads that edge, as `sol_tex` does. One the pass does not list in its `uses` reads transparent and its `SOL_HAS_<name>` is 0, so one file can be written for both cases |
| `sol_shape(uv)`, `sol_sdf(px)` | the part's shape: its coverage, and its signed distance in pixels, negative inside, exact for a rounded box with arc corners. Where the part's corners ease into its sides (`sol_smoothing`), both follow them, and the distance is exact on the straight sides and a close estimate beside the corners |
| `sol_content`, `sol_to_content(uv)`, `sol_to_uv(px)`, `sol_sdf_rrect(px, size, radii)` | the part's rectangle inside the box the pass draws, the maps between `uv` and the part's pixels, and the rounded-box distance itself |
| `sol_box_px`, `sol_radii` | the box the pass draws, in pixels, and the part's four corner radii in pixels, top-left, top-right, bottom-left and bottom-right, which `sol_sdf` rounds it by |
| `sol_smoothing` | how far those corners ease into the sides, 0 to 1: an item's `Solium.smoothing`, and 0, arcs, for every other part. `sol_sdf`, `sol_sdf_rrect` and `sol_shape` follow it by themselves, for radii of your own too; at `s`, a corner of radius `r` leaves each side `r * (1 + s)` from the box's corner, or from the side's middle where it is shorter, and its middle stays on the circle of radius `r` |
| `sol_progress`, `sol_clamped`, `sol_direction`, `sol_seed`, `sol_time` | in a transition: its progress, which a spring may carry past 1; the same clamped to 0..1; +1 arriving, −1 leaving, 0 resizing; a random number fixed for the transition; seconds, starting again from 0 every hour so that they stay as fine as a frame. An effect whose picture depends on `sol_time` says `animate`, or it shows the time it last happened to run at; for a loop with no seam, make its period divide an hour. A step that reads it is never shared per monitor |
| `sol_old(uv)` | in the warp, for an effect whose `inputs` are `["self", "old"]`: the window as it was before its size changed, stretched over the window as it is |
| `sol_grab`, `sol_lag` | in the warp, of a window being moved: where it is held, in its unit square, and how far behind that the rest hangs, in pixels |
| `sol_scale` | the monitor's scale in the warp, 1 in a pass: a param in logical pixels times this is one in the window's own |
| `sol_axis`, `sol_phase(uv)` | in the warp, as a `.vert` reads them; `sol_phase` takes the window's own square, `sol_phase(sol_to_pane(uv))` |
| `sol_part`, `sol_to_pane(uv)` | in the warp, the part of the window's unit square the picture is, `(u0, v0, u1, v1)` (the window's own, grown by what its style's layers paint past it, or a menu's past it), and `uv` taken to the window's own square, so noise drawn in it runs on across a window and its menus; in a pass the whole square |
| `sol_noise(p)`, `sol_hash(p)` | value noise, and the hash in [0, 1) it is made from |

A `p_` name the effect has no param for, and a `sol_` name that is none of
these, are errors at their line, with the param you probably meant; reading a
texture the pass does not list in its `uses` is a warning, since it reads
transparent. Comments are skipped.

## Writing a `.vert`

A geometry effect moves the window's picture rather than its pixels: its
`mesh` places a grid of points, and the window is drawn stretched across
them. The `mesh` is a `.vert`, one GLSL function the GPU runs once for every
point of the grid, giving the point's place in global logical pixels. This
one leaves the window where it is:

```toml
api = 2
grid = { along = 48, across = 8 }
mesh = "flat.vert"
```

```glsl
vec2 sol_mesh(vec2 uv) {
    return sol_at(sol_from, uv);
}
```

`sol_mesh(uv)` is told the point's `uv`, where it is in the window's unit
square, `(0, 0)` its top-left corner; a grid over a window's shadow or its
menus reaches past 0 and 1. `grid` says how many cells, from `grid`: one
given as `along` and `across` runs `along` the way the window is pulled,
and a fixed one is `[cols, rows]`. The file is GLSL ES 3.00 (`#version
300 es`, `highp`), which Solium runs it in so the points can be read
back; a GPU with GLES 2 alone runs no mesh. Everything else it reads is
the engine's to declare:

| Name | What it is |
|---|---|
| `sol_from`, `sol_to` | the window's rectangle, and the one it is pulled toward (its own when there is none), each `vec4(x, y, w, h)` |
| `sol_monitor` | the window's monitor's rectangle |
| `sol_part` | the part of the window's unit square the grid covers, `vec4(u0, v0, u1, v1)` |
| `sol_grid` | the grid's columns and rows |
| `sol_progress`, `sol_clamped` | how far the effect has gone: 0 where the window rests, 1 at the far end, which a spring may carry past; the same clamped to 0..1 |
| `sol_direction` | +1 arriving, −1 leaving, 0 resizing |
| `sol_axis` | which way the window is pulled: 0 down, 1 up, 2 left, 3 right |
| `sol_grab`, `sol_lag` | where a window being moved is held, in its unit square, and how far what hangs from it is behind, in pixels: zero at rest, and in every other effect |
| `sol_seed`, `sol_scale` | a number in [0, 1) fixed for one transition; the monitor's scale |
| `p_<param>` | each param, as a frag reads it: a `float`, an `int` (a boolean is 0 or 1), or a `vec4` |
| `sol_phase(uv)` | how far through the sweep along `sol_axis` the point at `uv` is, 0 leading and 1 following |
| `sol_at(rect, uv)` | the point at `uv` of a rectangle: `rect.xy + uv * rect.zw` |

A `p_` name that is not a param, or a `sol_` name that is none of these, is
an error at its line, with the one you probably meant, as in a `.frag`.

### In three dimensions

`sol_mesh` may return a `vec3` instead: `x` and `y` in the same logical
pixels, and `z` how far the point has come toward the viewer, negative for
into the screen. Solium projects it, from in front of the window's pivot, the
viewer `perspective` pixels away (the link's or the deform's, or
`effects.perspective`), and samples the window's picture with the perspective
undone, so text on a panel leaning away stays straight:

```glsl
// A door hinged on its left edge.
vec3 sol_mesh(vec2 uv) {
    vec2 at = sol_at(sol_from, uv);
    float across = at.x - sol_from.x;
    float angle = radians(90.0) * sol_progress;
    return vec3(sol_from.x + across * cos(angle), at.y, -across * sin(angle));
}
```

At progress 0 every depth must be 0, as every point must be where the window
is. A window that folds over itself draws what is nearer the viewer over what
is farther, sorted by the mesh's triangles: two that pass through each other
are cut where they meet only with [`effects.depth`](#windows-that-cross). Under a `sol.present` that tilts the window with
a `perspective` of its own, the depth is seen from the nearer of the two.

### Windows that cross

Windows and scenes in three dimensions, tilted, posed by a group or bent by a
mesh with a depth, are drawn one over the other, the nearest last. Two that
pass through each other are then drawn as if they did not. `depth = true`
in `sol.effects`, `effects.depth` of the default configuration, draws every
run of them, with nothing flat between, as one scene with a depth buffer: each
pixel is the nearest window's there, a ball stands in front of the wall it is
before and a folded window covers itself. What is see-through is drawn over
what is solid, the farthest first, so two see-through windows that cross are
each drawn whole over the other's pixels; one with glass behind it is solid in
its own shape. `depth = { samples = 8 }` takes eight samples of a pixel where
`true` takes four, which smooth the line two windows meet in and every edge of
the scene. A run in which nothing can cross anything is drawn as without it,
and no buffer is held while there is none.

### How much of a far window is drawn

A window under a tilt or a pose is captured at its own size however small it
is seen. `detail = true` in `sol.effects`, `effects.detail` of the default
configuration, captures it at the size it is seen at where it is largest, in
steps from an eighth up, and goes down a step only once clear of it, so a
window that hovers about one is not captured at each crossing. `detail =
{ most = 2 }` goes on past its own size: one that stays nearer than that for
a fifth of a second has its application asked for a scale up to twice its
monitor's, by the protocols a monitor of that scale would use, and its old one
back when it has gone. An application that answers to neither draws what it
drew.

### What stands bent

A `.vert` bends a window for as long as a transition or a `sol.present`
plays. `bend` in `sol.effects`, `effects.bend` of the default configuration,
holds one for as long as an entry matches, on any part that is drawn:

```lua
effects = { bend = {
    -- a player as a ball, turned by dragging it with super and ctrl held
    { match = { app_id = "mpv" }, effect = "sphere",
      drive = { turn = { by = "drag_x", with = "super+ctrl", per = 0.4 } } },
    -- every context menu as a drum the wheel turns
    { part = "popup", effect = "drum", back = "#26262b", press = "front",
      drive = { front = { by = "wheel", per = 28, min = 14, max = "height",
                          keys = { "Up", "Down" } } } },
} }
```

| Key | What it says |
|---|---|
| `part` | `"pane"`, the window with its frame and its menus, when it is left out; `"popup"`, each menu of a window by itself; `"surface:<name>"`, a scripted surface; `"layer_shell:<namespace>"`, another program's panel; `"drag"`, what a drag carries |
| `match` | which ones, as a rule's for that part; every one when it is left out |
| `effect` | an effect with a `mesh`, by name or as `{ "sphere", tilt = 20, perspective = 1200 }`; `false` leaves the part flat where an entry before this one bends it |
| `back` | what the side turned away shows: `"mirrored"`, what is drawn on it seen from behind; `"none"`, nothing, and then it is not pressed either; a colour, `"#26262b"`, or `"#26262b80"` to cover half; or another effect's `frag`, by name or with params |
| `spring` | `{ stiffness = 260, damping = …, mass = 1 }`: what bends it and what its params follow; the damping that stops soonest without swinging past when it is left out |
| `drive` | which param is moved by what, below |
| `at_once` | `true`: bent from the first frame, and not from flat |
| `press` | a menu's alone. `"under"`, the default, takes the item drawn under the pointer; `"front"` the one nearest you, wherever on the menu the press is |

Of the entries that match a part the last decides, whole. When an entry begins
to match, the part goes from flat to bent on the spring, and when none does,
back; the same entry with another number in `effect` takes the param there
from where it is, with the speed it has. So a configuration that calls
`sol.effects` from a timer, or changes the entry on an event, moves the mesh,
and a hand on it does as well:

| Key of a `drive` | What it says |
|---|---|
| `by` | `"wheel"`, over the part; `"drag_x"`, `"drag_y"`, a drag that began on it, which let go of goes on with its speed; `"pointer_x"`, `"pointer_y"`, where over the part the pointer is, from `min` to `max` |
| `with` | the modifiers held for it, such as `"super"`. Without any, the wheel or the press over the part is this one's, and its application does not hear it |
| `per` | how far a notch or a dragged pixel moves the param; 1 |
| `min`, `max` | where it ends, in the param's own units, or `"width"` and `"height"`, the part's own |
| `step` | it comes to rest at a whole number of these; a touchpad's pixels add up to one |
| `keys` | two keys that take it one `per` back and on: a menu's or a window's while it has the keyboard, which an open context menu takes and a tooltip does not. Only the two are taken |

The mesh is placed again for each frame the params moved in and for no other,
and the picture on it is captured again only when the part draws something
new; still, a bent part costs its warp and the desktop sleeps. One effect is
drawn on a window at a time: a `sol.present`'s `deform`, and the `open` of
`effects.on`, draw instead of its bend while they play, while `move` and
`resize` play nothing on a window that stands bent, and it closes by fading.
A menu of a window that is itself bent or tilted stays on that window's mesh.
A menu whose application holds the pointer cannot be turned by a drag.

### Clicks on a bent window

The pointer and a finger land on what is drawn under them: Solium looks the
point up in the mesh it drew last, and the window, its frame and its buttons
are asked at the place on the flat window that was drawn there. A point the
window has bent away from belongs to what shows there, and where a window
folds over itself the part nearest you is the one. Its menus bend on a mesh
of their own, and are asked through it. A press held goes on through the mesh
as it moves, past its edge as the edge was going, and a window bending under
a still pointer tells its application where the pointer is on it now. Its
resize border is the few pixels outside its edge, measured along the mesh.

A window tilted by `rotate_x`, `rotate_y` or `rotate_z`, and one a group
poses, is asked the same way on the plane it lies in, and dragged along it.
`sol.window_at` alone goes by the window's rectangle.

What the GPU placed is read back and checked before a point of it is drawn:
every number finite, and every point inside a box four monitors wide and
four high, centred on the window's monitor (one and a half monitors beyond
each of its edges). A grid that fails is refused, and the window is not
drawn through it. Once the `.vert` compiled, before its version runs, it is
run at progress 0 and 1, on all four axes, arriving, leaving and resizing,
and at progress 0 it must put every point where the window is, within a
hundredth of a pixel, over the window and over a part inside it: an effect
starts and ends with the window at rest, and a mesh that ignores its `uv`
(placing points from the cell it is in rather than where the window is)
would squeeze a menu past the window's edge onto it. One that fails is not
run, and is named on the overlay at its `.vert`. Nothing of it runs on the
CPU: Solium waits for no effect's code, and a `.vert` that loops forever is
the GPU's to stop, as a `.frag`'s is.

`sol.present` plays one: `deform = { effect = "genie", to = …, progress =
0.5 }` names the folder, its params beside it, and how far the window is
pulled into `to` (`t.direction` is −1). Without a `to` the window is bent
where it is, and held so for as long as the present is: `deform = { effect =
"curve", axis = "right", amount = 50 }`. A window whose application has not
arrived yet is drawn through it too, its loading scene in the
application's place, so a launch played as a deform has its shape from
the first frame. Its grid is built once a frame
whatever the number of monitors, and again only when something it depends
on moves: the effect, its params, the part, the grid, the axis, the
progress, the seed, the window's and the target's rectangles, the monitor.
A grid that is refused draws the window by the present's `failed`
(`effects.present.failed`, `"flat"` unless you change it: the window
undeformed; or `"hide"`), and so does a refused grid of its open menus,
which reach past the window: each is said once a present in Solium's log.
A folder a reload finds changed while a present plays draws it flat for
the rest of the move, or on the version it began with under `on_reload =
"keep"`; a reload that leaves the folder as it was changes nothing.

A geometry's pixels are drawn in the same warp, one pass: a folder with a
`frag` beside its `mesh` draws the window's picture through it, and one
whose `pixels` names another effect through that effect's `frag`. In the
warp, `uv` runs across the window's picture (or its menus'), `sol_tex` is
that picture, `sol_size` and `sol_box_px` its size in pixels, and
`sol_progress`, `sol_clamped`, `sol_direction` (−1 under `sol.present`) and
`sol_seed` the present's. The window's picture holds what its pane style's
layers paint past it, a shadow around it or a title above it, so it may be
larger than the window: `sol_content` is where the window is inside it,
which `sol_to_content(uv)` and `sol_shape` measure from, and `sol_part`
reaches past the window's unit square by as much. A menus' picture is its
own subject, `sol_content` the whole of it. Its `p_<param>`s are the frag's effect's: under
`sol.present` a param given beside the effect's name goes to the geometry
when it has it and to its `pixels` effect when that one has it, and both
blend from one present to the next. The frag compiles with the effect, which
runs once it has; until then, and if it never compiles, the effect is not
the one drawn, and a present follows its `failed`.

The shipped [`genie`](genie/README.md) is a whole one in four lines: how
far the point's row (its column, when the window is pulled sideways) has
gone, smoothstepped, and the point that far from where it is toward where
it goes. It places every point from the window's own `uv`, so a part
reaching past the window bends whatever lies beyond it with the window.

## The shipped folders

| Folder | What it is |
|---|---|
| [`burn`](burn/README.md) | a fire eats the window away from the bottom up, with a glowing rim and embers past its edges; pixels alone, for `open` and `close` |
| [`cloth`](cloth/README.md) | a window being moved hangs from where it is held and the rest follows softly, in three dimensions; for `move` |
| [`crossfade`](crossfade/README.md) | the window from before its size changed fading into the window as it is; for `resize` |
| [`drum`](drum/README.md) | a menu on a drum lying on its side, turned by the wheel or its keys, the item in front taken by a click; for `effects.bend` |
| [`sphere`](sphere/README.md) | the window wrapped round a ball that can be turned and still used; for `effects.bend` |
| [`curve`](curve/README.md) | the window bent round a cylinder by `amount` degrees and held so, in three dimensions; for `sol.present` |
| [`fold`](fold/README.md) | the window folded up like a paper screen, in three dimensions; for `open` and `close` |
| [`blur`](blur/README.md) | a dual Kawase blur, `passes` halvings and as many doublings back at `offset` texels; its input is the backdrop, what is behind the part from xray, or the part's own pixels with `source = "self"` |
| [`genie`](genie/README.md) | the window pulled into its target like a sheet through a letterbox, the edge nearest the target first, `spread` drawing the tail out behind it; a geometry effect, held to Solium's Rust genie within 10⁻⁹ |
| [`glass`](glass/README.md) | liquid glass, dark by default: the backdrop blurred and veiled, bent round the part's rounded edge across a rim, with a highlight along the edges facing the light; the `glass` pane style puts it behind every window it frames |
| [`shade`](shade/README.md) | a thin edge just inside the part's rounded outline, darkest at the very edge; T0, from the part's shape alone. The `glass` pane style puts it in front of a window without the keyboard, faded in and out with the focus by its rule's `fade` |
