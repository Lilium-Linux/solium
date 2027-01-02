# drum

![A browser's context menu on a drum, a few lines down, the item in front lit.](../../../../docs/media/drum.png)

A menu on a drum lying on its side, a little of it in front of you and the
rest round the back. The wheel turns it, or its two keys, and a click takes
the item in front. For `effects.bend`, which bends each menu of a window by
itself:

```lua
return { effects = { bend = {
    { part = "popup", effect = "drum", back = "#26262b", press = "front",
      drive = { front = { by = "wheel", per = 28, min = 14, max = "height",
                          keys = { "Up", "Down" } } } },
} } }
```

`per` is a line of the menu: about 28 pixels in most. With `press = "front"` a
press anywhere on the drum is one on the item in front, and so is the pointer
resting on it, so the application lights that item and its own Return takes
it. Without it the item under the pointer is taken, as on a flat menu. `back`
covers what would be read backwards where the drum is open.

| Param | Default | What it does |
|---|---|---|
| `front` | `24` | which line of the menu is in front, in pixels from its top |
| `around` | `220` | how much of the way round the menu goes, in degrees: a smaller number is a larger drum, flatter and with more of the menu in sight |
| `stand` | `0.5` | where the drum stands in the height the flat menu takes: 0 at its top, 1 at its foot |
| `shade` | `0.75` | how dark what turns away gets |
