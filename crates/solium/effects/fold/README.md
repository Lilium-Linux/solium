# fold

The window folded up like a paper screen: its panels turn, one toward you and
the next away, until it is edge on and there is nothing left of it. Geometry
in three dimensions, projected in perspective, with a frag that lights each
panel by how it has turned. Played backwards, the same file unfolds a window
as it opens.

```lua
-- ~/.config/solium/user.lua
return { effects = { on = {
    open = { "fold", panels = 2 },
    close = { "fold", axis = "right", duration = 600 },
} } }
```

| Param | Default | What it does |
|---|---|---|
| `panels` | `4` | how many panels it folds into, 1 to 12; 2, 3, 4, 6, 8 and 12 crease exactly where the grid does |
| `spread` | `0.6` | how long after the first panel the last one starts: 0 folds them all at once |
| `shade` | `0.45` | how dark a panel gets as it turns from you, 0 to 1 |

`axis` says which edge goes first: `down` (the bottom, and the default), `up`,
`left` or `right`, and so whether it folds into a horizontal line or a vertical
one. `perspective` beside them says how far away you are, in pixels.

It plays for 480 ms on `inOutCubic` unless the configuration says otherwise.
