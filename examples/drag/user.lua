-- What an application drags, held like a card: it lifts as it is picked up,
-- leans into the way it is carried, glows by what is under it, says what would
-- be done with it, turns to ash over what will not take it, and flies back
-- when it is let go there. README.md beside this file says how to try it.
return {
    drag = {
        opacity = 0.96,
        pick_up = { duration = 180, scale = 0.82, opacity = 0 },
        tilt = { turn = 22, lean = 5 },
        drop = { duration = 180, scale = 0.6 },
        refused = { duration = 340, opacity = 0 },
        scene = {
            behind = "~/.config/solium/drag/Glow.qml",
            front = "~/.config/solium/drag/Label.qml",
            margin = 48,
        },
        -- The box of a drag that has no icon, which the two are drawn round.
        size = { w = 72, h = 72 },
    },
    effects = {
        rules = {
            -- `state`, `action` and `mime` match a drag, as `app_id` and the
            -- rest match a window.
            {
                match = { state = "refuses" },
                part = "drag",
                slot = "replace",
                effect = { "ashes", amount = 0.9 },
                source = "self",
                mask = "alpha",
                fade = { duration = 160 },
            },
        },
    },
}
