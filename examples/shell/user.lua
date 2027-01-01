-- A small shell of one surface for the bar and one for a switcher, which is
-- the bar's pill grown into a card. Nothing here is special to Solium's own
-- configuration: copy the folder's files to ~/.config/solium and change them.

-- Both scenes read `Solium.data.switcher`; only this file sets it.
local open = false
local function show(on)
    open = on
    sol.publish("switcher", open)
end
show(false)

sol.surface("pill", {
    scene = "PillBar.qml",
    layer = "top",
    interactive = true,
    reserve = { top = 44 },
})
sol.surface("switcher", {
    scene = "Switcher.qml",
    layer = "overlay",
    interactive = true,
})

sol.on("surface", function(_, action, data)
    if action == "switcher" then
        show(data)
    elseif action == "switch-to" then
        show(false)
        sol.focus(data)
    end
end)

return {
    bindings = {
        ["super+space"] = function() show(not open) end,
    },
}
