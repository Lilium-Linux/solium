-- The end of a window's opening, by its rules (#56): what can only be done
-- once the layouts have placed it, and a window that opened before its
-- application had a name. Required after every layout, so its `open` is heard
-- after theirs. What the rules say is `rules.lua`'s.

local rules = require("rules")
local monitors = require("monitors")
local dialogs = require("dialogs")
local modes = require("modes")
local workspaces = require("workspaces")

local function finish(window, said)
    local id = window.id
    local monitor = monitors.on(window)
    local hidden = not workspaces.on_active(id, monitor)
    -- The layouts place the floating windows they can see, and a floating one
    -- put on a hidden workspace is placed here, or it would be somewhere else
    -- when you get there.
    -- `a_rule_sends_a_floating_window_to_its_workspace_at_its_size`.
    if hidden and modes.current() ~= "floating" and dialogs.floats(window) then
        dialogs.place({ window }, monitors.named, {})
    end
    for key, toggle in pairs({ fullscreen = sol.toggle_fullscreen, maximized = sol.toggle_maximize }) do
        if said[key] ~= nil and said[key] ~= window[key] then
            toggle(id)
        end
    end
    -- `focus = true` on a workspace nobody is looking at is asking to be
    -- taken there. One waiting for its first frame is given the keyboard at
    -- it, now that it can be seen; one that is on screen is given it anyway.
    if said.focus == true and hidden then
        workspaces.go(workspaces.at(id, monitor), monitor)
        if window.shown then
            sol.focus(id)
        end
    end
end

sol.on("open", function(id)
    local said = rules.said[id]
    local window = said and dialogs.by_id(id)
    if window then
        finish(window, said)
    end
end)

local function same(a, b)
    if type(a) ~= "table" or type(b) ~= "table" then
        return a == b
    end
    for key, value in pairs(a) do
        if not same(value, b[key]) then
            return false
        end
    end
    for key in pairs(b) do
        if a[key] == nil then
            return false
        end
    end
    return true
end

-- A program you launch has its window before it has run, in the place the
-- layout gave it, with nothing to match a rule by. Its name comes before its
-- first frame, so the rules are asked then, and the window goes where they say
-- before there is anything of it to see. Its title may come after its name,
-- and it is asked again; once it has been shown, it is yours.
-- `a_rule_reaches_a_launched_window_once_its_application_has_a_name`.
--
-- Listened for only when there is a rule: an application may change its title
-- many times a second, and each is a dispatch.
local function renamed(id)
    local window = dialogs.by_id(id)
    if not window or window.shown or window.leaving then
        return
    end
    local said = rules.resolve(window)
    if not said or same(said, rules.said[id]) then
        return
    end
    rules.tag(window, said)
    local monitor = monitors.on(window)
    if said.workspace or said.monitor then
        workspaces.rehome(id, said.workspace or workspaces.on(monitor))
    end
    local layout = modes.registered[modes.current()]
    if layout then
        layout.apply()
    else
        local floating = package.loaded.floating
        if type(floating) == "table" and floating.settle then
            floating.settle(id)
        end
    end
    finish(window, said)
end
if rules.any() then
    sol.on("rename", renamed)
end

-- Taken by hand, a window is where the hand puts it.
sol.on("drag", function(id, phase)
    if phase == "begin" then
        monitors.send(id, nil)
        dialogs.asked[id] = nil
    end
end)
