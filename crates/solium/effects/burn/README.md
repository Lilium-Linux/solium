# burn

The window eaten away by a fire that starts along its bottom edge: patches go
at their own moment, a rim glows where the fire is, the window is charred
just ahead of it, and embers fly up past its edges. Pixels alone, a `frag`
and no `mesh`, so the window stands where it is while it goes. Played
backwards, the same file brings a window in.

```lua
-- ~/.config/solium/user.lua
return { effects = { on = {
    open = "burn",
    close = { "burn", duration = 800, colour = { 0.3, 0.6, 1.0, 1 } },
} } }
```

Glass behind the window burns away with it: Solium asks the frag how much of
the window it leaves at each pixel, and draws the glass by that.

| Param | Default | What it does |
|---|---|---|
| `grain` | `90` | the size of a patch the fire eats, in the monitor's pixels |
| `rise` | `0.55` | 1 burns evenly from the bottom up, 0 in patches all over the window |
| `rim` | `0.07` | how wide the glow at the front is, against the whole burn |
| `colour` | `{ 1, 0.42, 0.08, 1 }` | the fire's colour, and last how bright it is |
| `embers` | `48` | how far past the window the embers fly, which is the effect's `bleed`; 0 throws none |

It plays for 650 ms on `inOutQuad` unless the configuration says otherwise.
Two windows never burn alike: `sol_seed` moves the patches.

To change it, copy this folder to `~/.config/solium/effects/burn/`: your copy
is used in its place. `solium --check ~/.config/solium/effects/burn` checks it
without starting anything.
