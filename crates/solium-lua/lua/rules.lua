-- Window rules: what one application's windows are opened as (#56).
--
-- `config.windows.rules` is a list, and this file is what reads it: which
-- windows a rule is for (`sol.matcher`, the words and facts an effect rule
-- matches on too), and what every rule that matches says of one, the later
-- rule winning key by key. What is said is then done by whoever does it for
-- the keyboard and the mouse: `workspaces.lua` puts a window on a workspace,
-- `dialogs.lua` floats one and places it, `opening.lua` has the last word.
-- There is no rule in the compositor.
--
-- A rule is asked once, as the window opens, and the window is yours from
-- then on: moved off its workspace, it stays where you put it.
--
-- A key that cannot be read is left out, with the log saying why and
-- `solium --check` naming it; a `match` that cannot, the whole rule. A rule
-- with a mistake in it would otherwise take the whole configuration with it.
-- `a_window_rule_that_cannot_be_read_is_named_and_the_rest_still_apply`.

local config = require("config")
local nearest = require("nearest")
local monitors = require("monitors")
local dialogs = require("dialogs")

-- `said` is what the rules said of each window, by id, until it closes. Kept,
-- since a window is not asked about again after a reload. `waiting` is the
-- launched ones that have opened and whose application has not come yet.
local kept = sol.keep("rules", { said = {}, waiting = {} })
local rules = { said = kept.said, waiting = kept.waiting }

local function whole(value)
    return math.tointeger(value) ~= nil and value >= 1
end

local function yes_or_no(value)
    return type(value) == "boolean"
end

-- A number on each axis given, and at least one of them.
local function pair(value, one, other, fits)
    if type(value) ~= "table" or (value[one] == nil and value[other] == nil) then
        return false
    end
    for key, side in pairs(value) do
        if (key ~= one and key ~= other) or type(side) ~= "number" or not fits(side) then
            return false
        end
    end
    return true
end

-- What each key takes: whether a value is one, and what one is.
local KEYS = {
    workspace = { whole, "a workspace's number, from 1" },
    monitor = { function(v) return type(v) == "string" and v ~= "" end, "a monitor's name, such as \"DP-1\"" },
    float = { yes_or_no, "true or false" },
    size = {
        function(v)
            return pair(v, "w", "h", function(side) return side > 0 and side < math.huge end)
        end,
        "{ w = ..., h = ... }, each in pixels, or a share of the work area up to 1",
    },
    position = {
        function(v)
            return v == "center" or pair(v, "x", "y", function(at) return math.abs(at) < math.huge end)
        end,
        "\"center\" or { x = ..., y = ... } in pixels from the work area's corner, negative from its far side",
    },
    above = { yes_or_no, "true or false" },
    focus = { yes_or_no, "true or false" },
    fullscreen = { yes_or_no, "true or false" },
    maximized = { yes_or_no, "true or false" },
    frame = {
        function(v) return v == "prefer" or v == "force" or v == "allow" end,
        "\"prefer\", \"force\" or \"allow\", as in `frames`",
    },
    private = { yes_or_no, "true or false" },
    morph = {
        function(v) return type(v) == "string" and v ~= "" end,
        "the name an item of a scene has as its `Solium.morph.name`",
    },
    client_size = { function(v) return v == false end, "false, or left out" },
    pane = {
        function(v) return type(v) == "string" and v ~= "" end,
        "a pane style's name, as `pane` takes it",
    },
    values = {
        function(v) return type(v) == "table" and v[1] == nil end,
        "a table of the style's own keys, such as { thickness = 2 }",
    },
}

-- What the compositor is told of an application before there is a window to
-- ask about, so a rule with one of these matches by `app_id` and nothing else.
local BY_NAME = { "frame", "client_size" }

-- What another window manager, or another section, calls these.
local MEANT = {
    floating = "float",
    keep_above = "above",
    pin = "above",
    maximised = "maximized",
    maximize = "maximized",
    style = "pane",
    ["decoration"] = "frame",
    ["decorations"] = "frame",
    opacity = "effects.rules",
    output = "monitor",
    no_focus = "focus",
    move = "position",
}

local function left_out(where, meant, why)
    sol.unknown(where, meant)
    sol.log(string.format("%s: %s; it is left out", where, why))
end

local function only_app_id(match)
    return type(match) == "table" and match.app_id ~= nil and next(match, next(match)) == nil
end

local function read(rule, where)
    if type(rule) ~= "table" then
        left_out(where, nil, "a rule is a table such as { match = { app_id = \"mpv\" }, float = true }")
        return nil
    end
    local read_match, matches = pcall(sol.matcher, rule.match)
    if not read_match then
        -- The reason alone: where in this file it was asked says nothing.
        left_out(where .. ".match", nil, (tostring(matches):match("^[^\n]*"):gsub("^runtime error: ", "")))
        return nil
    end
    local says = {}
    for key, value in pairs(rule) do
        local at = where .. "." .. tostring(key)
        local known = KEYS[key]
        if known and known[1](value) then
            says[key] = value
        elseif known then
            left_out(at, nil, "it is " .. known[2])
        elseif key ~= "match" then
            local meant = MEANT[key] or nearest(tostring(key), KEYS, { match = true })
            left_out(at, meant and not meant:find(".", 1, true) and where .. "." .. meant or meant,
                "a window rule has no such key")
        end
    end
    for _, key in ipairs(BY_NAME) do
        if says[key] ~= nil and not only_app_id(rule.match) then
            says[key] = nil
            left_out(where .. "." .. key, nil, "it needs a rule of its own whose match is `app_id` alone")
        end
    end
    return { matches = matches, app_id = only_app_id(rule.match) and rule.match.app_id, says = says }
end

local list = {}
do
    local given = type(config.windows) == "table" and config.windows.rules or nil
    if given ~= nil and type(given) ~= "table" then
        left_out("windows.rules", nil, "it is a list of rules")
        given = nil
    end
    for index, rule in ipairs(given or {}) do
        list[#list + 1] = read(rule, string.format("windows.rules[%d]", index))
    end
end

-- Whether there is any rule at all.
function rules.any()
    return #list > 0
end

-- What every rule that matches `window` says of it, or nil when none does.
function rules.resolve(window)
    local out
    for _, rule in ipairs(list) do
        if next(rule.says) ~= nil and rule.matches(window) then
            out = out or {}
            for key, value in pairs(rule.says) do
                -- A style's parameters are each their own: a rule that says
                -- one leaves the ones an earlier rule said.
                if key == "values" and out.values then
                    local both = {}
                    for name, each in pairs(out.values) do
                        both[name] = each
                    end
                    for name, each in pairs(value) do
                        both[name] = each
                    end
                    value = both
                end
                out[key] = value
            end
        end
    end
    return out
end

-- `config.frames` with each rule's `frame` after its own rules, so the one
-- written here wins: `init.lua` hands this over, and the compositor decides
-- each frame by it as the application says what it wants.
-- `a_rules_frame_is_handed_over_after_the_frames_own_rules`.
function rules.frames(frames)
    local out, any = {}, false
    for key, value in pairs(type(frames) == "table" and frames or {}) do
        out[key] = value
    end
    local both = {}
    for _, rule in ipairs(type(out.rules) == "table" and out.rules or {}) do
        both[#both + 1] = rule
    end
    for _, rule in ipairs(list) do
        if rule.says.frame then
            any = true
            both[#both + 1] = { match = { app_id = rule.app_id }, policy = rule.says.frame }
        end
    end
    out.rules = both
    return any and out or frames
end

-- The applications whose own sizes are not believed, `client_size = false`,
-- beside `tiling.client_size_ignore`: `sizes.lua`.
function rules.unbelieved()
    local out = {}
    for _, rule in ipairs(list) do
        if rule.says.client_size == false then
            out[#out + 1] = rule.app_id
        end
    end
    return out
end

-- The workspace window `id` opens on, when a rule says.
function rules.workspace(id)
    local said = rules.said[id]
    return said and said.workspace
end

-- Whether window `id` is not to be given the keyboard for having opened. A
-- layout that focuses what it has just placed asks this first.
function rules.unfocused(id)
    local said = rules.said[id]
    return said ~= nil and said.focus == false
end

-- Say what the rules made of `window` to whoever places it, before they do.
function rules.tag(window, said)
    local id = window.id
    rules.said[id] = said
    -- The frame first: what it leaves of a window is what the layout fits.
    if said.pane then
        sol.pane(id, said.pane)
    end
    if said.values then
        sol.frame(id, said.values)
    end
    if said.monitor then
        monitors.send(id, said.monitor)
        -- And one that has gone fullscreen or maximised by itself already is
        -- so on that monitor, where a layout would leave it on its own.
        -- `a_rule_sends_a_window_that_opens_fullscreen_or_maximised_to_its_monitor`.
        sol.carry(id)
    end
    if said.float ~= nil then
        dialogs.lifted[id] = said.float
        dialogs.tiled[id] = not said.float or nil
    end
    if said.size or said.position then
        dialogs.asked[id] = { size = said.size, position = said.position }
    end
    if said.above ~= nil then
        sol.keep_above(id, said.above)
    end
    if said.focus == false then
        sol.focus_by_hand(id, true)
    end
    if said.private ~= nil then
        sol.private(id, said.private)
    end
    if said.morph then
        sol.morph(id, said.morph)
    end
end

-- Ahead of every layout's `open`, which is why `init.lua` requires this file
-- before them. Not a window still waiting for its application, which has no
-- name to match yet: that one is `opening.lua`'s, once it has.
sol.on("open", function(id)
    local window = dialogs.by_id(id)
    if window and not window.shown then
        rules.waiting[id] = true
        return
    end
    local said = window and rules.resolve(window)
    if said then
        rules.tag(window, said)
    end
end)

-- What a window looks like is the configuration's as it is now: a reload, which
-- starts every window's values afresh, asks the rules for its style and its
-- values again, so a look is worked on with the windows open. Where a window
-- went, and as what, is not asked again.
-- `a_reload_asks_the_rules_for_every_windows_look_again`.
sol.on("restore", function()
    for _, window in ipairs(sol.windows()) do
        local id = window.id
        local said = rules.said[id]
        local now = not rules.waiting[id] and rules.resolve(window) or {}
        -- With no name as well: a style an edited rule no longer says, or a
        -- script gave before, goes as every window's values have.
        sol.pane(id, now.pane)
        if now.values then
            sol.frame(id, now.values)
        end
        if said or now.pane or now.values then
            said = said or {}
            said.pane, said.values = now.pane, now.values
            rules.said[id] = said
        end
    end
end)

sol.on("close", function(id)
    rules.said[id] = nil
    rules.waiting[id] = nil
    monitors.send(id, nil)
end)

return rules
