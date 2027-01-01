# curve

The window bent round a cylinder, in three dimensions and in perspective: its
edges come toward you like a curved monitor's, or its middle does. It is held
for as long as the present that asked for it is, so a window can live bent:
a wall of windows round the viewer, a card picked up and shown.

```lua
sol.animate({ duration = 420 })
sol.present(id, { deform = { effect = "curve", axis = "right", amount = 50 } })
-- and flat again
sol.present(id, { deform = { effect = "curve", axis = "right", progress = 0 } })
sol.present_clear(id)
```

There is no `to`: a deform without one bends the window where it is drawn,
with the rectangle and the matrix the same present gives it. A click lands on
what is drawn under the pointer, on the bent window.

| Param | Default | What it does |
|---|---|---|
| `amount` | `40` | how much of a circle the window is bent into, in degrees, −170 to 170; above 0 its edges come toward you, below 0 its middle does |

`axis` says which edges bend: `left` and `right` the left and right ones,
`up` and `down` the top and bottom. A length along the window is the same
length along the curve, so nothing on it is stretched but by the perspective.
`perspective` beside the params says how far away you are, in pixels
(`effects.perspective`, 1400 unless you change it): nearer bends harder to
the eye.
