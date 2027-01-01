# cloth

A window being moved hangs from the point it is held by, and the rest of it
follows softly, a little behind and a little back into the screen. Let go, it
settles flat and everything stops.

```lua
-- ~/.config/solium/user.lua
return { effects = { on = { move = "cloth" } } }
-- or looser, and with the windows a layout moves swaying too
return { effects = { on = {
    move = { "cloth", stiffness = 180, glide = true, most = 160 },
} } }
```

| Param | Default | What it does |
|---|---|---|
| `soft` | `420` | how far from the hand the window gives all of its way, in pixels: smaller is a softer cloth |
| `most` | `110` | the farthest any of it is ever behind, in pixels, however fast it is thrown |
| `lift` | `1.1` | how far back into the screen it swings, against how far behind it is; 0 keeps it flat |

How far behind it is, is Solium's to say, by a spring: `stiffness` (420) and
`damping` in the link, critically damped unless you give a `damping`, so it
comes to rest without swinging past. It is worked out exactly at every frame
of the monitor, whatever its rate, and the point under the pointer is never
behind. `glide = true` has it sway on a layout's glides too, about its middle.

A `.vert` of your own reads `sol_grab`, where it is held in the window's unit
square, and `sol_lag`, how far what hangs from it is behind, in pixels: put the
window where it is when `sol_lag` is zero, and it rests.
