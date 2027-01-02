-- Monitors with no connector, made and taken away while the session runs
-- (#246): for a tablet a stream is sent to, a second screen on a television
-- across the room, or a recording at a size no monitor here has.
--
-- One that should always be there is a row of `config.monitors`, with
-- `virtual = true`. These two are for a script, which asks with `solium msg`:
--
--     solium msg virtual-monitor.add TABLET 2388x1668@120 scale=2 right_of=DP-1
--     solium msg virtual-monitor.add TABLET 2388x1668@120 scale=2 alone
--     solium msg virtual-monitor.remove TABLET
--
-- After the name come its mode and any key a row of `config.monitors` takes,
-- as `key=value`. `alone` turns every other monitor off for as long as it is
-- there. Added again under the same name it is resized where it is, its
-- windows still on it. When the command returns, the monitor is there.
--
-- What is added is kept over `super+shift+r` and lost with the session.
-- Arranging the monitors is `config.monitors` with these on top, so a monitor
-- added or removed puts the rest back where the configuration has them,
-- whatever a program had arranged (`output_management.lua`).
--
-- See `state/tests/real_client/virtual_monitors.rs`, and `examples/sunshine`
-- for a stream that uses it.

local config = require("config")

local virtual = {}

-- `rows`: each monitor added, by name. `off`: the monitors there were when one
-- was added `alone`, which is how those the configuration never names are
-- turned off, and still are after a reload, when nothing lists them.
local kept = sol.keep("virtual_monitors", { rows = {}, off = {} })

-- A position: a whole number the compositor can hold. It refuses the whole
-- arrangement over any other, and a row kept here is arranged again with every
-- reload, so the configuration's own monitors would be lost with it.
local function position(text)
    local at = math.tointeger(tonumber(text))
    return at and math.abs(at) < 2 ^ 31 and at or nil
end

-- What a word of the command may set, and what its value is read as.
local keys = {
    scale = tonumber,
    x = position,
    y = position,
    right_of = tostring,
    left_of = tostring,
    above = tostring,
    below = tostring,
    align = tostring,
    transform = tostring,
    primary = function(text)
        if text == "true" or text == "false" then
            return text == "true"
        end
    end,
}

-- Refused here, where whoever asked is told, and not where the monitor is
-- made, which has only the log to tell: with `alone`, every other screen
-- would already be off. The bounds are the compositor's
-- (`virtual_monitors.rs`).
local function mode(text)
    local w, h, refresh = text:match("^(%d+)x(%d+)@?(%d*)$")
    w, h, refresh = tonumber(w), tonumber(h), tonumber(refresh) or 60
    if not w or w < 1 or w > 16384 or h < 1 or h > 16384 or refresh < 1 or refresh > 1000 then
        error(text .. " is not a mode: write it as 2560x1600@120", 0)
    end
    return { w = w, h = h, refresh = refresh }
end

-- The rows for `sol.monitors`: the configuration's, then what was added.
function virtual.rows()
    local alone = false
    for _, row in pairs(kept.rows) do
        alone = alone or row.alone
    end

    local rows, named = {}, {}
    for _, monitor in ipairs(config.monitors or {}) do
        if not kept.rows[monitor.name] then
            local row = {}
            for key, value in pairs(monitor) do
                row[key] = value
            end
            if alone then
                row.enabled = false
            end
            rows[#rows + 1] = row
            named[row.name] = true
        end
    end

    local added = {}
    for name in pairs(kept.rows) do
        added[#added + 1] = name
        named[name] = true
    end
    if alone then
        for _, name in ipairs(kept.off) do
            if not named[name] then
                rows[#rows + 1] = { name = name, enabled = false }
            end
        end
    end
    table.sort(added)
    for _, name in ipairs(added) do
        local row = { name = name, virtual = true }
        for key, value in pairs(kept.rows[name]) do
            if key ~= "alone" then
                row[key] = value
            end
        end
        rows[#rows + 1] = row
    end
    return rows
end

-- Arrange the monitors. `init.lua` calls it where it would call
-- `sol.monitors(config.monitors)`.
function virtual.apply()
    sol.monitors(virtual.rows())
end

-- Whether `name` is a monitor that was there without being added here.
local function taken(name)
    if kept.rows[name] then
        return false
    end
    for _, monitor in ipairs(config.monitors or {}) do
        if monitor.name == name then
            return true
        end
    end
    for _, monitor in ipairs(sol.monitors()) do
        if monitor.name == name then
            return true
        end
    end
    return false
end

function virtual.add(name, size, ...)
    if not name or name == "" or not size then
        error("say a name and a mode: virtual-monitor.add TABLET 2560x1600@120", 0)
    end
    if taken(name) then
        error("there is a monitor called " .. name .. " already", 0)
    end
    local row = { mode = mode(size) }
    for _, word in ipairs({ ... }) do
        local key, text = word:match("^([%w_]+)=(.+)$")
        if word == "alone" then
            row.alone = true
        elseif key and keys[key] then
            row[key] = keys[key](text)
            if row[key] == nil then
                error(text .. " is not a value for " .. key, 0)
            end
        else
            error("no such setting: " .. word, 0)
        end
    end
    if next(kept.rows) == nil then
        kept.off = {}
    end
    local off = {}
    for _, known in ipairs(kept.off) do
        off[known] = true
    end
    for _, monitor in ipairs(sol.monitors()) do
        if not off[monitor.name] and not kept.rows[monitor.name] then
            kept.off[#kept.off + 1] = monitor.name
        end
    end
    kept.rows[name] = row
    virtual.apply()
end

function virtual.remove(name)
    if not kept.rows[name or ""] then
        error("no virtual monitor was added as " .. tostring(name), 0)
    end
    kept.rows[name] = nil
    virtual.apply()
end

sol.ipc("virtual-monitor.add", virtual.add)
sol.ipc("virtual-monitor.remove", virtual.remove)

return virtual
