-- A window as a ball: the terminal wrapped round one, leaning a little toward
-- you. Drag it with super and ctrl held and it turns under the hand, runs on
-- when let go of and comes to rest; typed and clicked in as it ever was. A
-- showcase example (docs/showcase.md): copied beside user.lua and named there,
-- `config.effects.bend = require("ball")`.
return { {
    match = { app_id = "kitty" },
    effect = { "sphere", tilt = 14 },
    drive = {
        turn = { by = "drag_x", with = "super+ctrl", per = 0.4 },
        tilt = { by = "drag_y", with = "super+ctrl", per = -0.3, min = -80, max = 80 },
    },
} }
