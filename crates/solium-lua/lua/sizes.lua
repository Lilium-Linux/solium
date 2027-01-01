-- What a window's own application says about its size (#115), for the layouts.
--
-- `sol.windows()` carries `min` and `max` for every window whose application
-- limited them, frame included -- the same terms as the window's `w` and `h`,
-- so they compare with a tile directly. Whether a layout listens is a setting,
-- and it is one setting for both layouts because it is one question: does this
-- application get a say. The user's answer outranks the application's, and
-- these are where it is written down:
--
--   tiling.client_minimum      "respect" (the default) or "ignore"
--   tiling.client_maximum      "center" (the default) or "ignore"
--   tiling.client_size_ignore  applications, by app_id, whose sizes are not
--                              believed at all
--   floating.client_limits     "respect" (the default) or "ignore", for a
--                              floating window's edge drag
--
-- See config.lua for what each does to an arrangement.

local config = require("config")
local rules = require("rules")

local sizes = {}

-- The applications named by `tiling.client_size_ignore`, and by a window rule
-- with `client_size = false` (#56), each exact, `*`, or a prefix ending in `*`.
local unbelieved = rules.unbelieved()
for _, app in ipairs(type(config.tiling.client_size_ignore) == "table"
    and config.tiling.client_size_ignore or {}) do
    if type(app) == "string" and app ~= "" then
        unbelieved[#unbelieved + 1] = app
    end
end

-- A floating window's edge drag is held to its application's sizes by the
-- compositor, since no layout is asked about one: so the two settings that
-- say whether it may be are handed over, once, as this loads.
-- `client_size_ignore` is the same list the layouts read,
-- so an application not believed there is not believed here either. A
-- configuration from before `floating` existed has no such table, and is the
-- default. See `ClientSizes` in `script.rs`, and
-- `the_floating_setting_and_the_ignored_applications_reach_the_compositor`.
sol.client_sizes({
    floating = type(config.floating) == "table" and config.floating.client_limits or nil,
    ignore = unbelieved,
})

-- Whether this window's application is one the user has said not to believe.
--
-- A list that is not a list believes everyone, which is how tiling behaved
-- before the setting existed.
local disbelieved = {}
for index, app in ipairs(unbelieved) do
    disbelieved[index] = sol.matcher({ app_id = app })
end

local function ignored(window)
    if not window.app_id or window.app_id == "" then
        return false
    end
    for _, named in ipairs(disbelieved) do
        if named(window) then
            return true
        end
    end
    return false
end

-- Whether a tiling layout lets this window's application's own least size
-- count: anything but "ignore" in `tiling.client_minimum` is "respect". What
-- a box of `sol.arrange` says as `client_min`.
function sizes.counts_min(window)
    return config.tiling.client_minimum ~= "ignore" and not ignored(window)
end

-- And its largest, so a window that will not grow to its tile sits at that
-- size in the tile's middle: anything but "ignore" in
-- `tiling.client_maximum` is "center". A box's `client_max`.
function sizes.counts_max(window)
    return config.tiling.client_maximum ~= "ignore" and not ignored(window)
end

-- The smallest this window may be laid out, as its application says, or nil
-- when it said nothing or is not listened to. Anything but "ignore" is
-- "respect".
function sizes.floor(window)
    if config.tiling.client_minimum == "ignore" or ignored(window) then
        return nil
    end
    return window.min
end

-- The largest, likewise. Anything but "ignore" is "center".
function sizes.maximum(window)
    if config.tiling.client_maximum == "ignore" or ignored(window) then
        return nil
    end
    return window.max
end

-- Every window's floor, by id, as a layout's `options.floors` takes them.
function sizes.floors(windows)
    local out = {}
    for _, window in ipairs(windows or sol.windows()) do
        local floor = sizes.floor(window)
        if floor then
            out[window.id] = { w = floor.w, h = floor.h }
        end
    end
    return out
end

return sizes
