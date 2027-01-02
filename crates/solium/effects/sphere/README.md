# sphere

![A terminal wrapped round a ball, its text running round it.](../../../../docs/media/ball.png)

The window wrapped round a ball, which turns and is still the window: what is
drawn on it is live, and a press lands on what is under the pointer, on the
side that faces you. Nothing plays it by itself; `effects.bend` holds a window
as one for as long as an entry matches:

```lua
return { effects = { bend = {
    { match = { app_id = "mpv" }, effect = { "sphere", tilt = 12 },
      drive = {
          turn = { by = "drag_x", with = "super+ctrl", per = 0.4 },
          tilt = { by = "drag_y", with = "super+ctrl", per = -0.3, min = -80, max = 80 },
      } },
} } }
```

Dragged, it turns under the hand, and let go of it runs on and stops. `by =
"wheel"` turns it a notch at a time. A window only partly wrapped,
`around = 180`, is a dome, and `back` in the entry says what its inside shows.

| Param | Default | What it does |
|---|---|---|
| `turn` | `0` | how far it has turned about its upright axis, in degrees, any number of times round |
| `tilt` | `0` | how far its top leans toward you, in degrees, −90 to 90 |
| `around` | `360` | how much of the way round the window goes, in degrees |
| `over` | `180` | how much of the way from pole to pole it goes, in degrees |
| `size` | `1` | how wide the ball is against the window's shorter side |
| `shade` | `0.5` | how dark its edge is; 0 draws the window's own colours to the edge |

The window's middle is in front at a `turn` of 0. Nothing at the poles can be
read: a window goes round in one line there.
