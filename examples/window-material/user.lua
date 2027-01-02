-- A window as a thing of your own making. Copy the folder's files to
-- ~/.config/solium.

-- The window that is out of its place, or 0.
local out = 0
local function take(id)
    out = id
    sol.publish("ball", out)
end
take(0)

sol.surface("ball", { scene = "Ball.qml", layer = "overlay", interactive = true })

sol.on("surface", function(_, action)
    if action == "ball-home" then take(0) end
end)

return {
    bindings = {
        ["super+o"] = function()
            local window = sol.focused()
            take(out == 0 and window and window.id or 0)
        end,
    },
}
