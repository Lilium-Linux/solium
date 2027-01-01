# crossfade

A window whose size changes, shown as it was and as it is now, the one fading
into the other while it glides to its new size. It is played by
`effects.on.resize`, for a size a layout, a maximise or a fullscreen gave the
window; an edge dragged by hand is not one.

```lua
-- ~/.config/solium/user.lua
return { effects = { on = { resize = "crossfade" } } }
```

Without it a window that grows is drawn with its old picture against a corner
and `resize.background` beyond it until its application has drawn at the new
size. With it both pictures are stretched over the window's rectangle as it
glides, and the old one is gone by the time it lands. **It waits for nothing**:
the picture from before is taken on the first frame of the change, the one it
fades into is the window live, and an application that draws late is seen
drawing late, under a picture that is fading all the same.

Another size change part of the way through starts from what is on the
screen: what was left of the picture from before is mixed into the new one.

It has no params, and no duration of its own: it lasts as long as the glide
does, on the glide's curve, unless the link gives a `duration` or an `easing`.

A crossfade of your own reads the two the same way: `inputs = ["self",
"old"]`, then `sol_tex(uv)`, `sol_old(uv)` and `sol_progress`, which goes
from 1, all as it was, to 0.
