-- Every menu as a drum: the wheel turns it, or Up and Down do, and a click
-- anywhere on it takes the item in front. A showcase example
-- (docs/showcase.md): copied beside user.lua and named there,
-- `config.effects.bend = require("drum")`.
return { {
    part = "popup",
    effect = { "drum", front = 16 },
    back = "#26262b",                            -- what is round the back, where the drum is open
    press = "front",
    drive = {
        front = {
            by = "wheel", per = 26,              -- a line of the menu
            min = 14, max = "height",
            keys = { "Up", "Down" },
        },
    },
} }
