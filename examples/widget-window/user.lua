-- A widget in a bar that opens as a window, out of its place in the bar and
-- back into it. Copy the folder's files to ~/.config/solium.

local function toggle()
    for _, window in ipairs(sol.windows()) do
        if window.app_id == "solium.clock" and not window.leaving then
            return sol.window("clock", false)
        end
    end
    sol.window("clock", {
        scene = "Clock.qml", title = "Clock", w = 300, h = 360,
        morph = "clock", -- the item's `Solium.morph.name`
    })
end

sol.surface("clock-bar", {
    scene = "ClockBar.qml", layer = "top", interactive = true, reserve = { top = 48 },
})
sol.on("surface", function(_, action)
    if action == "clock" then toggle() end
end)

return {
    bindings = { ["super+c"] = toggle },
}
