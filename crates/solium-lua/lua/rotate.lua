-- The screen turned as the machine is held, when `config.sensors.rotate`
-- names its monitor: the word is the `sensors` service's, and the turning
-- `sol.monitors`'s. Nothing is followed without it.
local config = require("config")

local rotate = {}

-- What the monitor is turned by for each way up, anticlockwise: the edge that
-- is named is the one at the top.
rotate.turns = {
    ["normal"] = "normal",
    ["left-up"] = "90",
    ["bottom-up"] = "180",
    ["right-up"] = "270",
}

function rotate.follow()
    local name = (config.sensors or {}).rotate
    if not name then return end
    local turn = rotate.turns[sol.sensors().orientation or ""]
    if not turn or turn == rotate.held then return end
    rotate.held = turn
    -- As the configuration has it, but for the turn.
    local row = { name = name }
    for _, each in ipairs((config.monitors or {})) do
        if each.name == name then
            for key, value in pairs(each) do row[key] = value end
        end
    end
    row.transform = turn
    sol.monitors({ row })
end

if (config.sensors or {}).rotate then
    sol.on("sensors", rotate.follow)
    sol.on("restore", rotate.follow)
end

return rotate
