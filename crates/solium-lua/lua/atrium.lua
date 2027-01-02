-- Atrium: the desktop as a stage and a strip, part of floating (#449, #85).
--
-- The window you are using, and the windows grouped with it, stay where they
-- live: on the stage, live and whole. Every other group on the desk is a card
-- in a strip down the left of the work area, most recent at the top, or along
-- its bottom, most recent on the left (`floating.atrium.side`), drawn from
-- the real window in perspective -- still live, never a screenshot.
-- Choosing a card brings its group onto the stage, and the group that was
-- there springs into the strip. Apple calls this Stage Manager; an atrium is
-- the hall of a Roman house the rooms open off.
--
-- It is part of floating rather than a mode of its own: floating is "no layout
-- in charge" (`floating.lua` says why that absence matters), and atrium never
-- places anything. The stage windows are floating windows. The cards are
-- `sol.present`s -- where a window is *drawn*, not where it lives -- so turning
-- atrium off, or switching to tiling, is a `sol.present_clear` and every
-- window springs back to exactly where it was.
--
-- **Focus decides the stage.** A click on a card, Alt+Tab, a taskbar button,
-- the overview and an application asking to come forward all end in `focus`,
-- so one rule covers them: the group holding the focused window takes the
-- stage. Nothing here needs to know about any of them.
--
-- **Groups are per desk** (a workspace on a monitor), and start out as one
-- per application. A card shift-clicked, or dragged onto the stage, joins the
-- stage's group; a stage window dropped on the strip leaves it.
--
-- The strip's clicks are taken by its own scene, `qml/atrium/Strip.qml`,
-- declared over the strip alone: it draws each group's app icons under its
-- card and tells this file what was picked. Everywhere else the pointer goes
-- to the windows, so the stage stays live -- there is no `sol.grab_input`.

local config = require("config")
local modes = require("modes")
local monitors = require("monitors")

local atrium = {}

-- Across `super+shift+r`: the groups are not something the screen can tell a
-- fresh Lua state, and neither is which windows this file is drawing as cards.
--
--   on         `super+a`'s answer, or nil to follow `floating.atrium.enabled`
--   desks      groups of window ids by desk, most recent first; the first is
--              the stage, and in each group the most recent window is first
--   presented  windows this file has a present on, by `tostring(id)`, so it
--              only ever clears its own -- never a genie `minimize.lua` plays
--   surfaces   the strip scenes declared, by name
--   peek       monitors whose hidden strip the pointer has brought back
--   hover      the card under the pointer, by monitor
--   aside      another overlay (the overview, Alt+Tab, the desk stack) is up
--   drag       the card being dragged out: its desk, number and where on its
--              front window it was picked up
--   moving     the stage window being dragged towards the strip
local kept = sol.keep("atrium", {
    desks = {},
    presented = {},
    surfaces = {},
    peek = {},
    hover = {},
})
kept.desks = kept.desks or {}
kept.presented = kept.presented or {}
kept.surfaces = kept.surfaces or {}
kept.peek = kept.peek or {}
kept.hover = kept.hover or {}
-- Nothing holds the input and nothing is being dragged at a load: an overlay
-- up across a reload grabs again as it comes back, and a drag in flight lost
-- its press with the scene that held it.
kept.aside = nil
kept.drag = nil
kept.moving = nil
kept.covered = kept.covered or {}
kept.carded = kept.carded or {}
-- When each window joined the group it is in, as a count: a group's icons
-- stand in the order their applications joined it, so a card dropped onto
-- another puts its icons after the ones already there.
kept.joined = kept.joined or {}
kept.joins = kept.joins or 0
local function joined_now(id)
    kept.joins = kept.joins + 1
    kept.joined[tostring(id)] = kept.joins
end
local function joined_at(id)
    if not kept.joined[tostring(id)] then
        joined_now(id)
    end
    return kept.joined[tostring(id)]
end

atrium.desks = kept.desks

-- `config.floating.atrium`, each value checked and the shipped one in its
-- place when it is not something this file can draw with.
local function settings()
    local given = type(config.floating.atrium) == "table" and config.floating.atrium or {}
    local function number(value, fallback, low)
        if type(value) ~= "number" or value ~= value or value < (low or 0) then
            return fallback
        end
        return value
    end
    local motion = type(given.motion) == "table" and given.motion or {}
    local away = type(given.hide_motion) == "table" and given.hide_motion or {}
    local hover = type(given.hover) == "table" and given.hover or {}
    local card = type(given.card) == "table" and given.card or {}
    local drag = type(given.drag) == "table" and given.drag or {}
    return {
        enabled = given.enabled ~= false,
        side = given.side == "bottom" and "bottom" or "left",
        strip = number(given.strip, 220, 80),
        cards = math.floor(number(given.cards, 6, 1)),
        tilt = number(given.tilt, 26, -89),
        perspective = number(given.perspective, 1100, 100),
        fan = number(given.fan, 14),
        hide = (given.hide == "never" or given.hide == "overlap" or given.hide == "stage") and given.hide or "edge",
        linger = number(given.linger, 3000),
        aspect = number(card.aspect, 0.72, 0.1),
        spacing = number(card.spacing, 64),
        behind = math.min(1, number(card.behind, 0.92)),
        icon = math.floor(number(card.icon, 48, 8)),
        lift = number(hover.lift, 1.2, 0.1),
        hover_tilt = number(hover.tilt, 0),
        shift = number(hover.shift, 28, -1000),
        part = number(hover.part, 20, -1000),
        threshold = number(drag.threshold, 8),
        reach = number(drag.reach, 320, 1),
        smooth = number(drag.smooth, 70) / 1000,
        steady = number(drag.steady, 12) / 1000,
        turn = number(drag.turn, 150) / 1000,
        motion = {
            stiffness = number(motion.stiffness, 300, 1),
            damping = number(motion.damping, 32, 1),
        },
        hide_motion = {
            stiffness = number(away.stiffness, 120, 1),
            damping = number(away.damping, 22, 1),
        },
    }
end

function atrium.enabled()
    if kept.on ~= nil then
        return kept.on
    end
    return settings().enabled
end

-- Whether atrium is arranging anything right now.
function atrium.running()
    return atrium.enabled() and modes.current() == "floating" and not kept.aside
end

-- ## Desks and groups

-- The desk a window is on: its workspace on its monitor, as `workspaces.lua`
-- names its selections. Asked of `package.loaded` for the reason
-- `overview.lua` gives: a configuration without workspaces has one desk per
-- monitor.
local function desk_of(window)
    local workspaces = package.loaded["workspaces"]
    local index = workspaces and workspaces.at(window.id, monitors.on(window)) or 1
    return index .. "@" .. monitors.on(window)
end

-- The desk a monitor is showing.
local function showing(monitor)
    local workspaces = package.loaded["workspaces"]
    local index = workspaces and workspaces.on(monitor) or 1
    return index .. "@" .. monitor
end

-- Windows that belong in a group. A dialog goes with the window it belongs
-- to, a window kept above the rest (a picture-in-picture) stays above them,
-- and a window closing or minimized is on its way out, and comes back as a
-- newcomer if it is refused or shown again.
local function grouped(window)
    return not window.leaving
        and not window.minimized
        and not window.modal
        and not window.parent
        and not window.above
end

local function find(id)
    for key, groups in pairs(kept.desks) do
        for index, group in ipairs(groups) do
            for at, each in ipairs(group) do
                if each == id then
                    return key, index, at
                end
            end
        end
    end
    return nil
end

-- The index of the first of `groups` holding a window of `app`.
local function group_of_app(groups, app, by_id)
    if not app or app == "" then
        return nil
    end
    for index, group in ipairs(groups) do
        for _, id in ipairs(group) do
            local window = by_id[id]
            if window and window.app_id == app then
                return index
            end
        end
    end
    return nil
end

-- Make the groups agree with the windows: a window gone, closing, minimized
-- or moved to another desk leaves its group, and a group left empty goes --
-- which is how the next group comes forward when the stage empties. A window
-- this file has not seen joins its application's group on its desk, or is a
-- group of its own: at the back when the desk is being set up for the first
-- time (so the strip comes out in stacking order), and on the stage otherwise.
local function reconcile(windows, by_id)
    local where = {}
    for _, window in ipairs(windows) do
        if grouped(window) then
            where[window.id] = desk_of(window)
        end
    end
    for key, groups in pairs(kept.desks) do
        for index = #groups, 1, -1 do
            local group = groups[index]
            for at = #group, 1, -1 do
                if where[group[at]] ~= key then
                    -- Closed, or closing: the stage stays where it is, bare
                    -- once its last window has gone, rather than the next
                    -- card coming forward in its place (Illia, 2026-11-01).
                    local window = by_id[group[at]]
                    if index == 1 and (window == nil or window.leaving) then
                        group.bare = true
                    end
                    table.remove(group, at)
                end
            end
            if #group == 0 and not (index == 1 and group.bare) then
                table.remove(groups, index)
            end
        end
        if #groups == 0 or (#groups == 1 and #groups[1] == 0) then
            kept.desks[key] = nil
        end
    end
    local fresh = {}
    for _, window in ipairs(windows) do
        local key = where[window.id]
        if key and not find(window.id) then
            if fresh[key] == nil then
                fresh[key] = kept.desks[key] == nil
            end
            local groups = kept.desks[key] or {}
            kept.desks[key] = groups
            local app = group_of_app(groups, window.app_id, by_id)
            if app then
                local group = groups[app]
                group[#group + 1] = window.id
            elseif fresh[key] then
                groups[#groups + 1] = { window.id }
            else
                table.insert(groups, 1, { window.id })
            end
        end
    end
    -- A stage left bare on purpose stays bare only until something takes it;
    -- anywhere but the stage, an empty group is nothing.
    for _, groups in pairs(kept.desks) do
        for index = #groups, 2, -1 do
            if #groups[index] == 0 then
                table.remove(groups, index)
            end
        end
        if groups[1] and #groups[1] > 0 then
            groups[1].bare = nil
        end
    end
end

-- Group `index` of desk `key` onto the stage, and window `id` to the front of
-- it. True when anything moved. The two trade places: the group that was on
-- the stage takes the card the other one left, and every other card stays
-- where it is, so nothing in the strip moves but the two that swapped.
local function to_stage(key, index, id)
    local groups = kept.desks[key]
    if not groups or not groups[index] then
        return false
    end
    local moved = false
    if index > 1 then
        groups[1], groups[index] = groups[index], groups[1]
        -- A bare stage traded for a card leaves no empty card behind.
        if #groups[index] == 0 then
            table.remove(groups, index)
        end
        moved = true
    end
    local group = groups[1]
    for at, each in ipairs(group) do
        if each == id and at > 1 then
            table.insert(group, 1, table.remove(group, at))
            break
        end
    end
    return moved
end

-- ## Where things are drawn

-- Which side of the work area the strip is on: "left", a column down it, or
-- "bottom", a row along it. Everything that measures towards the stage
-- measures across the strip: rightwards from a strip on the left, upwards
-- from one along the bottom.
local function along_bottom(set)
    return set.side == "bottom"
end

function atrium.side()
    return settings().side
end

-- How a card stands, added to `turn` for `sol.present`: turned `tilt`
-- degrees about its edge on the strip's side, standing in a column on the
-- left and leaning back in a row along the bottom, and seen from
-- `perspective` pixels times `grown`, how many times larger than its card it
-- is drawn. A window on its way into a card so leans as its card will,
-- rather than as a wall the size of the window would.
local function stand(turn, set, tilt, grown)
    turn.perspective = set.perspective * math.max(1, grown or 1)
    if along_bottom(set) then
        turn.rotate_x, turn.pivot_y = tilt, 1
    else
        turn.rotate_y, turn.pivot_x = tilt, 0
    end
    return turn
end

-- How far in from each end of the work area window snapping's corners reach
-- (`floating.snap.drag.corner`). Asked of `package.loaded`, as `snap.lua`
-- asks for this file: a configuration without snapping has no corners.
local function corners()
    local snap = package.loaded["snap"]
    return snap and snap.corner and snap.corner() or 0
end

-- Along the bottom, a row of `shown` cards centred along the work area: each
-- card box's size, the room around it, and the row's left end and width.
-- Narrowed, the cards closer together, rather than reach within half a strip
-- of snapping's corners.
local function row_of(area, set, shown)
    local pad = math.floor(set.strip * 0.1)
    local h = math.max(1, set.strip - pad - set.spacing)
    local w = math.floor(h / set.aspect)
    local room = math.max(w, area.w - 2 * (corners() + math.floor(set.strip / 2)))
    local pitch = math.min(w + 2 * pad, math.floor(room / math.max(shown, 1)))
    return {
        pad = pad, w = w, h = h, pitch = pitch,
        x = area.x + math.floor((area.w - shown * pitch) / 2), width = shown * pitch,
    }
end

-- The strip on a monitor's work area: its column, or its row. Along the
-- bottom, only as wide as a full row of cards, so the bottom corners and the
-- sides stay window snapping's: a window dragged to them is not turned into
-- a card on its way, nor dropped into the strip.
local function strip_of(area, set)
    if along_bottom(set) then
        local row = row_of(area, set, set.cards)
        return { x = row.x, y = area.y + area.h - set.strip, w = row.width, h = set.strip }
    end
    return { x = area.x, y = area.y, w = set.strip, h = area.h }
end

-- The strip's scene: the strip, and `drag.reach` past it towards the stage,
-- as far as a card can be dragged and still be a card, so the icons of one
-- in the hand go with it.
local function scene_of(area, set)
    local deep = set.strip + set.reach
    if along_bottom(set) then
        return { x = area.x, y = area.y + area.h - deep, w = area.w, h = deep }
    end
    return { x = area.x, y = area.y, w = deep, h = area.h }
end

-- How far `x`, `y` is out of the strip towards the stage, from its inner
-- edge: negative inside the strip. Along the bottom, past either end of the
-- row counts too, as the straight distance to its nearest point, the way
-- along stretched so it is `drag.reach` where snapping's corner begins: a
-- window dragged to a corner or a side to snap is not turned into a card.
local function out_of_strip(area, set, x, y)
    if along_bottom(set) then
        local strip = strip_of(area, set)
        local up = strip.y - y
        local fall = math.max(24, math.min(set.reach, strip.x - area.x - corners()))
        local aside = math.max(strip.x - x, x - (strip.x + strip.w), 0) * set.reach / fall
        if up <= 0 then
            return aside > 0 and aside or up
        end
        return math.sqrt(up * up + aside * aside)
    end
    return x - (area.x + set.strip)
end

-- What is left of the work area for the stage: where `floating.lua` opens a
-- new window while atrium is on, so it does not cover the strip at once.
function atrium.stage_area(area)
    if not area or not atrium.running() then
        return area
    end
    local set = settings()
    if along_bottom(set) then
        return { x = area.x, y = area.y, w = area.w, h = math.max(1, area.h - set.strip) }
    end
    local width = set.strip
    return { x = area.x + width, y = area.y, w = math.max(1, area.w - width), h = area.h }
end

local function overlaps(a, b)
    return a.x < b.x + b.w and b.x < a.x + a.w and a.y < b.y + b.h and b.y < a.y + a.h
end

-- The card boxes of a strip holding `count` cards: the same size each,
-- spaced evenly and centred down the work area, with room under each for its
-- icons. Along the bottom, centred along it in a row as high as the strip
-- leaves room for under them, so it stays clear of the corners a window is
-- snapped into: the most recent on the left, as the column's is at the top.
-- In order, so a card coming or going only slides the others along; from the
-- middle out, one side and then the other, a card leaving would send every
-- card after it across to the other side, through the ones there.
local function slots(area, set, count)
    if along_bottom(set) then
        local shown = math.min(count, set.cards)
        local row = row_of(area, set, shown)
        local y = area.y + area.h - set.strip + row.pad
        local out = {}
        for k = 1, shown do
            out[k] = {
                x = row.x + (k - 1) * row.pitch + math.floor((row.pitch - row.w) / 2),
                y = y, w = row.w, h = row.h,
            }
        end
        return out
    end
    local pad = math.floor(set.strip * 0.1)
    local w = set.strip - 2 * pad
    local h = math.floor(w * set.aspect)
    local shown = math.min(count, set.cards)
    local pitch = math.min(h + set.spacing, math.floor((area.h - 48) / math.max(shown, 1)))
    local top = area.y + math.floor((area.h - shown * pitch) / 2)
    local out = {}
    for k = 1, shown do
        out[k] = { x = area.x + pad, y = top + (k - 1) * pitch + math.floor((pitch - h) / 2), w = w, h = h }
    end
    return out
end

-- The card of a strip holding `count` cards whose place is under `x`, `y`,
-- its icons' room under it included, other than `except`; nil for none.
local function card_at(area, set, count, x, y, except)
    for k, box in ipairs(slots(area, set, count)) do
        if k ~= except and x >= box.x - 12 and x < box.x + box.w + 12
            and y >= box.y - 12 and y < box.y + box.h + set.icon / 2
        then
            return k
        end
    end
    return nil
end

-- Where each window of a group is drawn inside its card box. One scale for the
-- whole group, so a large window stays larger than a small one beside it, as
-- they are on the stage; the most recent in front, the rest fanned up and to
-- the right behind it, as macOS fans them, the set centred in the box.
local function fanned(group, by_id, box, fan)
    local wide, tall = 1, 1
    for _, id in ipairs(group) do
        local window = by_id[id]
        if window then
            wide = math.max(wide, window.w)
            tall = math.max(tall, window.h)
        end
    end
    local spread = fan * (#group - 1)
    local scale = math.min((box.w - spread) / wide, (box.h - spread) / tall, 1)
    local cx, cy = box.x + box.w / 2, box.y + box.h / 2
    local out = {}
    for at, id in ipairs(group) do
        local window = by_id[id]
        if window then
            local shift = spread / 2 - fan * (at - 1)
            local w, h = window.w * scale, window.h * scale
            out[at] = { id = id, x = cx - shift - w / 2, y = cy + shift - h / 2, w = w, h = h }
        end
    end
    return out
end

-- The windows one `arrange` has drawn or let go, so what it did not touch
-- can be let go of after it.
local touched = {}

-- Set while an arrangement answers a `maximize` or `fullscreen`, where
-- `sol.animate` would also time the window's own change: each present then
-- names its own spring instead, and the batch's timing is left alone.
local quiet = nil

local function present(id, options)
    touched[id] = true
    kept.presented[tostring(id)] = true
    if quiet and not options.motion then
        local spring = { easing = { spring = quiet } }
        options.motion = { x = spring, y = spring, size = spring, opacity = spring }
    end
    sol.present(id, options)
end

-- The windows atrium draws are told so through their frames, as
-- `atrium = { card, scale, stiffness, damping }`: `card` whether it is a card
-- or on the stage, `scale` how small it is drawn (1 on the stage), and the
-- spring it gets there on (`floating.atrium.motion`), the one its picture
-- rides. A style can then cast a shadow that stays the same on screen as a
-- window flies from the stage into its card and back, following the window
-- on its own spring. Told only when it changes, the scale in twentieths.
local function tell_frame(id, card, scale)
    local key = tostring(id)
    local said = card and scale or "stage"
    if kept.carded[key] ~= said then
        kept.carded[key] = said
        local spring = settings().motion
        sol.frame(id, { atrium = {
            card = card, scale = scale, stiffness = spring.stiffness, damping = spring.damping,
        } })
    end
end

local function as_card(id, scale)
    tell_frame(id, true, math.max(0.05, math.floor(scale * 20 + 0.5) / 20))
end

local function as_stage(id)
    tell_frame(id, false, 1)
end

local function not_card(id)
    local key = tostring(id)
    if kept.carded[key] then
        kept.carded[key] = nil
        sol.frame(id, { atrium = false })
    end
end

-- Drawn where it lives again: its present let go of.
local function unpresent(id)
    if kept.presented[tostring(id)] then
        kept.presented[tostring(id)] = nil
        sol.present_clear(id)
    end
end

local function release(id)
    touched[id] = true
    not_card(id)
    unpresent(id)
end

-- Every card back where its window lives, and the strips taken down. The
-- groups are kept, for the next time atrium is on.
local function release_all()
    for key in pairs(kept.presented) do
        local id = tonumber(key)
        kept.presented[key] = nil
        if id then
            not_card(id)
            sol.present_clear(id)
        end
    end
    -- And the stage's windows are atrium's no longer either.
    for key in pairs(kept.carded) do
        local id = tonumber(key)
        if id then
            not_card(id)
        end
    end
    for name in pairs(kept.surfaces) do
        sol.surface(name, false)
        kept.surfaces[name] = nil
    end
    kept.peek = {}
    kept.hover = {}
end

-- The theme's name for an application's icon: its desktop entry's, when one
-- is installed under the window's app id, and the id itself otherwise, which
-- is a theme icon name for most applications.
local icons = nil
local function icon_of(app)
    if not app or app == "" then
        return ""
    end
    if icons == nil then
        icons = {}
        for _, entry in ipairs(sol.apps() or {}) do
            if entry.icon and entry.icon ~= "" then
                icons[entry.id:lower()] = entry.icon
                icons[(entry.id:match("([^.]+)$") or entry.id):lower()] = entry.icon
                if entry.name then
                    icons[entry.name:lower()] = icons[entry.name:lower()] or entry.icon
                end
            end
        end
    end
    local lower = app:lower()
    return icons[lower] or icons[(lower:match("([^.]+)$") or lower)] or app
end

-- Whether the strip slides away: always but at the edge (`hide` "edge"),
-- while the stage holds a window ("stage"), or only while one covers it
-- ("overlap"); never with "never". The strip's icons
-- are drawn over every window, its cards under the stage, so a strip left out
-- under a stage window would show its icons on top of it.
local function covering(groups, by_id, strip, set)
    if set.hide == "never" then
        return false
    end
    if set.hide == "edge" then
        return true
    end
    for _, id in ipairs(groups[1] or {}) do
        local window = by_id[id]
        if window and id ~= kept.moving and (set.hide == "stage" or overlaps(window, strip)) then
            return true
        end
    end
    return false
end

-- The windows that were cards before this arrangement drew any.
local was_card = {}

-- One desk's strip: every group but the stage as a card, the groups past
-- `cards` waiting off the edge, all of them slid away while a stage window
-- covers the strip. Returns what the strip scene draws, for a desk in view.
local function arrange_desk(key, area, by_id, set, children)
    local groups = kept.desks[key] or {}
    local monitor = key:match("@(.*)$")
    local strip = strip_of(area, set)
    local scene = scene_of(area, set)
    local bottom = along_bottom(set)

    for _, id in ipairs(groups[1] or {}) do
        if id == kept.moving then
            -- Being dragged: the tick draws it, nearer a card the nearer the
            -- strip it is.
            touched[id] = true
        else
            touched[id] = true
            -- Back from its card over the strip, where it was let go into
            -- it: out of the strip's way, just past its inner edge, on the
            -- glide that brings it from its card.
            local window = by_id[id]
            if was_card[tostring(id)] and window and overlaps(window, strip) then
                local place = { x = strip.x + strip.w + 24, y = window.y }
                if bottom then
                    place = { x = window.x, y = math.max(area.y, strip.y - window.h - 24) }
                end
                sol.place(id, { x = place.x, y = place.y, w = window.w, h = window.h, tile = false })
            end
            unpresent(id)
            as_stage(id)
        end
        for _, child in ipairs(children[id] or {}) do
            release(child)
        end
    end

    local covered = covering(groups, by_id, strip, set)
    kept.covered[key] = covered
    local in_view = showing(monitor) == key
    local peeking = covered and in_view and kept.peek[monitor] == true
    local hidden = covered and not peeking
    local hovered = in_view and kept.hover[monitor] or nil

    local boxes = slots(area, set, #groups - 1)
    local cards = {}
    local held = kept.drag and kept.drag.key == key and kept.drag.card or nil
    for index = 2, #groups do
        local k = index - 1
        local box = boxes[k]
        local waiting = box == nil
        box = box or boxes[#boxes]
        -- The card under the pointer comes forward: flat, larger, and out
        -- towards the stage; the cards beside it part. Along the bottom the
        -- neighbours are told by where they stand, not by their number.
        local lift, tilt, dx, dy = 1, set.tilt, 0, 0
        if hovered and not hidden then
            if hovered == k then
                lift, tilt = set.lift, set.tilt * set.hover_tilt
                if bottom then
                    dy = -set.shift
                else
                    dx = set.shift
                end
            elseif bottom then
                local there = boxes[hovered]
                dx = (there and box.x < there.x) and -set.part or set.part
            elseif k < hovered then
                dy = -set.part
            else
                dy = set.part
            end
        end
        local drawn = fanned(groups[index], by_id, box, set.fan)
        local front = drawn[1]
        for at, card in ipairs(drawn) do
            -- Grown from the front window's edge on the strip's side and its
            -- middle the other way, so the card reaches towards the stage
            -- rather than spreading both ways.
            local w, h = card.w * lift, card.h * lift
            local x, y
            if bottom then
                x = front.x + front.w / 2 + (card.x - front.x - front.w / 2) * lift + dx
                y = front.y + front.h + (card.y - front.y - front.h) * lift + dy
            else
                x = front.x + (card.x - front.x) * lift + dx
                y = front.y + front.h / 2 + (card.y - front.y - front.h / 2) * lift + dy
            end
            local opacity = at == 1 and 1 or set.behind
            if held == k then
                -- Being dragged: `drag` draws it, following the pointer, and
                -- it is kept as it is drawn rather than let go of.
                touched[card.id] = true
                for _, child in ipairs(children[card.id] or {}) do
                    touched[child] = true
                end
            else
                local away = nil
                if hidden or waiting then
                    if bottom then
                        y = y + set.strip
                    else
                        x = x - set.strip
                    end
                    opacity = 0
                    -- Out of the way unhurried, on a softer spring.
                    local soft = { easing = { spring = set.hide_motion } }
                    away = { x = soft, y = soft, size = soft, opacity = soft }
                end
                -- Behind the stage while the strip is out beside it; over it
                -- when it has been brought back over it, and while it slides
                -- away, so it is seen going even off a maximised window.
                local z = ((peeking or hidden or waiting) and 100 or 0) - k - at * 0.1
                present(card.id, stand({ x = x, y = y, w = w, h = h,
                    opacity = opacity, z = z, motion = away }, set, tilt, lift))
                local window = by_id[card.id]
                if window and window.w > 0 then
                    as_card(card.id, w / window.w)
                end
                -- A dialog goes into its window's card, out of sight.
                for _, child in ipairs(children[card.id] or {}) do
                    present(child, { x = x, y = y, w = w, h = h, opacity = 0, z = z })
                end
            end
        end
        if not waiting and in_view then
            -- One icon an application, in the order its windows stand, each
            -- named by that application's front window in the group: an icon
            -- belongs to a window, so when its window moves to another card
            -- the same icon goes along to its new place there.
            local badges, seen = {}, {}
            for _, id in ipairs(groups[index]) do
                local window = by_id[id]
                local app = window and window.app_id or ""
                local at = joined_at(id)
                if not seen[app] then
                    seen[app] = { key = tostring(id), icon = icon_of(app), at = at }
                    -- A window just come off the stage: its icon starts at
                    -- its corner there and goes with it into the card.
                    if window and not was_card[tostring(id)] then
                        seen[app].fromX = window.x - scene.x
                        seen[app].fromY = window.y + window.h - scene.y
                    end
                    badges[#badges + 1] = seen[app]
                else
                    seen[app].at = math.min(seen[app].at, at)
                end
            end
            table.sort(badges, function(a, b)
                return a.at < b.at
            end)
            -- The group's oldest window names it, whichever is in front.
            local name = math.huge
            for _, id in ipairs(groups[index]) do
                name = math.min(name, id)
            end
            -- Where it is picked (its slot, which never moves under the
            -- pointer, so a card growing out from under it does not flicker)
            -- and where its icons go (under its front window as drawn).
            local fx, fy
            if bottom then
                fx = front.x + front.w / 2 - front.w * lift / 2 + dx
                fy = front.y + front.h - front.h * lift + dy
            else
                fx = front.x + dx
                fy = front.y + front.h / 2 - front.h * lift / 2 + dy
            end
            cards[#cards + 1] = {
                card = k,
                key = name,
                x = box.x - scene.x,
                y = box.y - scene.y,
                w = box.w,
                h = box.h,
                ix = fx - scene.x,
                iy = fy + front.h * lift - scene.y,
                badges = badges,
            }
        end
    end
    if not in_view then
        return nil
    end
    return { cards = cards, hidden = hidden, peeking = peeking, hovered = hovered or 0 }
end

-- Where a held card's icons are, kept for its monitor's scene: its front
-- window's bottom-left corner as drawn, and how much of a card it still is.
kept.held_badges = {}

-- The strip's scene on one monitor, declared with `properties`: as wide as a
-- card can be dragged and still be a card, so the icons of one in the hand go
-- with it, though only the cards take the pointer.
local function strip_scene(monitor, area, set, properties)
    sol.surface("atrium@" .. monitor, {
        scene = "atrium/Strip.qml",
        layer = "top",
        on = scene_of(area, set),
        interactive = true,
        properties = properties,
    })
end

-- The strip's scene on one monitor: up while atrium is, on the desk in view.
-- With no cards it takes no clicks, and only ticks while a window is dragged,
-- so a window can be dropped into an empty strip.
local function declare_strip(monitor, area, set, drawn)
    local name = "atrium@" .. monitor
    if not drawn then
        if kept.surfaces[name] then
            sol.surface(name, false)
            kept.surfaces[name] = nil
        end
        return
    end
    kept.surfaces[name] = true
    strip_scene(monitor, area, set, {
        cards = drawn.cards,
        hidden = drawn.hidden,
        peeking = drawn.peeking,
        hovered = drawn.hovered,
        held = kept.held_badges[monitor] or false,
        strip = set.strip,
        side = set.side,
        motion = set.motion,
        softMotion = set.hide_motion,
        iconSize = set.icon,
        leaveDelay = set.linger,
        dragThreshold = set.threshold,
        lift = set.lift,
    })
end

-- Lay out every desk: the stage released, the strip drawn, the scenes told.
-- `own_timing`: each present names its spring rather than `sol.animate`
-- setting the batch's, for a listener whose batch timing means something else.
function atrium.arrange(own_timing)
    if not atrium.running() then
        return
    end
    local set = settings()
    quiet = own_timing and set.motion or nil
    local windows = sol.windows()
    local by_id = {}
    local children = {}
    for _, window in ipairs(windows) do
        by_id[window.id] = window
        if window.parent then
            local list = children[window.parent] or {}
            children[window.parent] = list
            list[#list + 1] = window.id
        end
    end
    reconcile(windows, by_id)
    was_card = {}
    for key, said in pairs(kept.carded) do
        was_card[key] = type(said) == "number"
    end
    if not quiet then
        sol.animate({ easing = { spring = set.motion } })
    end
    touched = {}
    for _, monitor in ipairs(sol.monitors()) do
        local drawn = nil
        for key in pairs(kept.desks) do
            if key:match("@(.*)$") == monitor.name then
                local this = arrange_desk(key, monitor, by_id, set, children)
                drawn = drawn or this
            end
        end
        declare_strip(monitor.name, monitor, set, drawn)
    end
    -- A card whose window has left every group: closing or minimized, it is
    -- someone else's to draw now (the fade where it stood, the genie), so it
    -- is only forgotten; anything else -- kept above, gone fullscreen -- is
    -- let go of, back to where it lives.
    for key in pairs(kept.presented) do
        local id = tonumber(key)
        if id and not touched[id] then
            kept.presented[key] = nil
            not_card(id)
            local window = by_id[id]
            if window and not window.leaving and not window.minimized then
                sol.present_clear(id)
            end
        end
    end
    -- And a stage window that has left every group is atrium's no longer.
    for key in pairs(kept.carded) do
        local id = tonumber(key)
        if id and not touched[id] then
            not_card(id)
        end
    end
    quiet = nil
end

-- Atrium on or off within floating: `super+a` (`floating.atrium.key`).
function atrium.toggle()
    kept.on = not atrium.enabled()
    if kept.on then
        atrium.arrange()
    else
        sol.animate({ easing = { spring = settings().motion } })
        release_all()
    end
end

-- Group `index` of the desk `monitor` is showing onto the stage, or with
-- `join`, into the stage's group.
local function pick(monitor, card, join)
    local key = showing(monitor)
    local groups = kept.desks[key]
    local index = (tonumber(card) or 0) + 1
    if not groups or index < 2 or not groups[index] then
        return
    end
    local chosen = groups[index]
    if join then
        table.remove(groups, index)
        for _, id in ipairs(chosen) do
            table.insert(groups[1], 1, id)
            joined_now(id)
        end
    else
        to_stage(key, index, chosen[1])
    end
    -- The strip stays out while the pointer is on it, and goes as it would
    -- from any stage, once the pointer has left it.
    kept.hover[monitor] = nil
    atrium.arrange()
    sol.focus(chosen[1])
end

-- ## Dragging a card out

-- How far a dragged window has turned into a card, from 0 (a window, as any
-- window being dragged is) to 1 (a card), by how near the pointer at `x`, `y`
-- is to the strip: 1 over the strip, falling to 0 at `drag.reach` pixels past
-- its edge towards the stage. One measure for both ways across, so a card pulled out and a window
-- pushed in change the same way at the same place.
function atrium.closeness(area, x, y)
    local set = settings()
    return math.max(0, math.min(1, (set.reach - out_of_strip(area, set, x, y)) / set.reach))
end

-- Where a group is drawn while it is dragged with its front window's point
-- (`fx`, `fy`, shares of the window) under the pointer at `x`, `y`: the card,
-- at `t` 1, the windows at their own size and as they stand to one another,
-- at `t` 0, and in between, everything between. The point held slides with
-- `t` from where the card was pressed to the front window's centre, so a
-- window pulled out is carried by its middle, and never jumps there.
local function morph(group, by_id, card_rects, x, y, fx, fy, t)
    local front = by_id[group[1]]
    local card = card_rects[1]
    if not front or not card then
        return {}
    end
    local scale = (card.w / front.w) * t + (1 - t)
    local fw, fh = front.w * scale, front.h * scale
    fx = fx * t + 0.5 * (1 - t)
    fy = fy * t + 0.5 * (1 - t)
    local fx0, fy0 = x - fx * fw, y - fy * fh
    local out = {}
    for at, id in ipairs(group) do
        local window = by_id[id]
        local each = card_rects[at]
        if window and each then
            local live_x, live_y = (window.x - front.x) * scale, (window.y - front.y) * scale
            local card_x = (each.x - card.x) * (fw / card.w)
            local card_y = (each.y - card.y) * (fh / card.h)
            out[at] = {
                id = id,
                x = fx0 + live_x * (1 - t) + card_x * t,
                y = fy0 + live_y * (1 - t) + card_y * t,
                w = window.w * scale,
                h = window.h * scale,
            }
        end
    end
    return out
end

-- A card's rects as a hovered card is drawn (`arrange_desk`): `lift` times
-- larger about its front window's edge on the strip's side and its middle
-- the other way, `shift` out towards the stage.
local function lifted(rects, lift, shift, bottom)
    local front = rects[1]
    if not front or (lift == 1 and shift == 0) then
        return rects
    end
    local out = {}
    for at, each in ipairs(rects) do
        local x, y
        if bottom then
            x = front.x + front.w / 2 + (each.x - front.x - front.w / 2) * lift
            y = front.y + front.h + (each.y - front.y - front.h) * lift - shift
        else
            x = front.x + (each.x - front.x) * lift + shift
            y = front.y + front.h / 2 + (each.y - front.y - front.h / 2) * lift
        end
        out[at] = { id = each.id, x = x, y = y, w = each.w * lift, h = each.h * lift }
    end
    return out
end

-- The group of card `card` on the desk `monitor` shows, with what dragging it
-- needs: the desk, the work area, the windows by id and its card's rects.
local function dragged_group(monitor, card)
    local key = showing(monitor)
    local groups = kept.desks[key]
    local index = (tonumber(card) or 0) + 1
    local area = monitors.named(monitor)
    if not groups or index < 2 or not groups[index] or not area then
        return nil
    end
    local set = settings()
    local by_id = {}
    for _, window in ipairs(sol.windows()) do
        by_id[window.id] = window
    end
    local boxes = slots(area, set, #groups - 1)
    local box = boxes[index - 1] or boxes[#boxes]
    return {
        key = key, index = index, area = area, by_id = by_id, set = set,
        group = groups[index], rects = fanned(groups[index], by_id, box, set.fan),
    }
end

-- The point a held card or window is drawn following, kept in `state`: easing
-- after the pointer with a time constant of `floor` seconds while the window
-- is flat, and more the further it is turned (`turned`, 0 to 1, at the eased
-- point or the pointer, whichever is further: easing into the turn as much as
-- out of it), up to `smooth` at a full card. Eased here, a frame of `dt`
-- seconds at a time, rather than by a spring: a present's spring starts again
-- from rest at every new target.
--
-- Never quite on the pointer, even flat: a mouse is heard every 8 ms or so
-- and a fast screen draws two or three frames between, so a window drawn
-- exactly on the pointer moves, stops and moves again. `drag.steady`, a
-- little more than that, smooths the steps away and lags by about one.
local function follow(state, pointer, dt, turned, smooth, floor)
    local eased = state.eased
    if not eased then
        eased = { x = pointer.x, y = pointer.y }
        state.eased = eased
        return eased
    end
    local tau = floor + (smooth - floor) * math.max(turned(eased), turned(pointer))
    local share = 1
    if tau > 0.0005 then
        share = 1 - math.exp(-dt / tau)
    end
    eased.x = eased.x + (pointer.x - eased.x) * share
    eased.y = eased.y + (pointer.y - eased.y) * share
    return eased
end

-- How far a held card or window has turned this frame: `want`, the turn at
-- the point it follows, reached from `was`, last frame's, no faster than all
-- the way in `drag.turn` seconds.
local function turning(was, want, dt, set)
    if was == nil or set.turn <= 0 then
        return want
    end
    local step = dt / set.turn
    return math.max(was - step, math.min(was + step, want))
end

-- How long the frame a tick draws is, in seconds, as the scene measured it.
local function frame_time(data)
    local dt = type(data) == "table" and tonumber(data.dt) or nil
    if not dt or dt ~= dt then
        return 1 / 120
    end
    return math.max(0.0005, math.min(0.05, dt))
end

-- A card being dragged: the group follows the pointer, held by the point it
-- was picked up at, turning from card into windows as it leaves the strip and
-- back as it returns.
--
-- The card in the hand, drawn where the pointer is now: once a frame, from
-- the strip's tick, and never from the scene's own pointer events, which
-- arrive unevenly between frames. Only letting go springs.
local function draw_held(dt)
    local held = kept.drag
    local it = held and dragged_group(held.monitor, held.card)
    if not it then
        return
    end
    local set = it.set
    -- Over another card, that card comes forward: let go there and the two
    -- are one group.
    local real = held.at or sol.cursor()
    local groups = kept.desks[it.key] or {}
    local onto = card_at(it.area, set, #groups - 1, real.x, real.y, held.card)
    if onto ~= kept.hover[held.monitor] then
        kept.hover[held.monitor] = onto
        atrium.arrange()
    end
    local pointer = follow(held, real, dt or 1 / 120, function(point)
        return atrium.closeness(it.area, point.x, point.y)
    end, set.smooth, set.steady)
    local t = turning(held.t, atrium.closeness(it.area, pointer.x, pointer.y), dt or 1 / 120, set)
    held.t = t
    sol.animate({ duration = 0 })
    local rects = lifted(it.rects, held.lift, held.shift, along_bottom(set))
    local drawn = morph(it.group, it.by_id, rects, pointer.x, pointer.y, held.fx, held.fy, t)
    -- Its icons go with it, fading as it turns into its windows: named by
    -- the windows they belong to, as the cards name theirs.
    local front = drawn[1]
    if front and kept.surfaces["atrium@" .. held.monitor] then
        local keys, icons, seen = {}, {}, {}
        local order = {}
        for _, id in ipairs(it.group) do
            local window = it.by_id[id]
            local app = window and window.app_id or ""
            if not seen[app] then
                seen[app] = { key = tostring(id), icon = icon_of(app), at = joined_at(id) }
                order[#order + 1] = seen[app]
            else
                seen[app].at = math.min(seen[app].at, joined_at(id))
            end
        end
        table.sort(order, function(a, b)
            return a.at < b.at
        end)
        for _, each in ipairs(order) do
            keys[#keys + 1] = each.key
            icons[#icons + 1] = each.icon
        end
        local name = math.huge
        for _, id in ipairs(it.group) do
            name = math.min(name, id)
        end
        local badges = {
            keys = keys,
            icons = icons,
            group = name,
            ix = front.x - scene_of(it.area, set).x,
            iy = front.y + front.h - scene_of(it.area, set).y,
            fade = math.max(0, math.min(1, (t - 0.3) / 0.5)),
        }
        kept.held_badges[held.monitor] = badges
        strip_scene(held.monitor, it.area, set, { held = badges })
    end
    local grown = rects[1] and rects[1].w > 0 and front and front.w / rects[1].w or 1
    for at, each in ipairs(drawn) do
        present(each.id, stand({
            x = each.x, y = each.y, w = each.w, h = each.h,
            opacity = at == 1 and 1 or (1 - t) + set.behind * t, z = 200 - at * 0.1,
        }, set, held.tilt * t, grown))
        local window = it.by_id[each.id]
        if window and window.w > 0 then
            as_card(each.id, each.w / window.w)
        end
    end
end

-- A card the scene says is being dragged, at `x`, `y` of the strip's scene:
-- picked up the first time, and drawn from then on by the tick, where the
-- scene last said -- a finger's drag as much as the pointer's.
local function drag(monitor, card, x, y)
    local area = monitors.named(monitor)
    local scene = area and scene_of(area, settings())
    local at = scene and { x = scene.x + (tonumber(x) or 0), y = scene.y + (tonumber(y) or 0) } or sol.cursor()
    local held = kept.drag
    if held and held.monitor == monitor and held.card == tonumber(card) then
        held.at = at
        return
    end
    local it = dragged_group(monitor, card)
    if not it then
        return
    end
    local set = it.set
    -- Picked up as it is drawn: a hovered card lifted, out towards the
    -- stage and flat, and held by the point of its front window the pointer
    -- is on now, as shares of it -- not where the press began, which the
    -- pointer has left by the drag threshold, so the card does not hop to
    -- catch up.
    local hovered = kept.hover[monitor] == it.index - 1
    held = {
        key = it.key, card = it.index - 1, monitor = monitor,
        lift = hovered and set.lift or 1,
        shift = hovered and set.shift or 0,
        tilt = hovered and set.tilt * set.hover_tilt or set.tilt,
    }
    local front = lifted(it.rects, held.lift, held.shift, along_bottom(set))[1]
    local ax, ay = at.x, at.y
    held.fx = math.max(0, math.min(1, (ax - front.x) / front.w))
    held.fy = math.max(0, math.min(1, (ay - front.y) / front.h))
    held.at = at
    kept.drag = held
    kept.hover[monitor] = nil
    atrium.arrange()
    draw_held()
end

-- A dragged card let go at `x`, `y`. Over the strip it goes back into its
-- place. Anywhere past it, its windows live where they were let go, at their
-- own size, and join the stage: they were already drawn there, more or less
-- grown, and grow the rest of the way.
local function drop(monitor, card, x, y)
    local held = kept.drag
    kept.drag = nil
    -- Its icons are let go where they were, and spring from there to the
    -- card they end up on.
    kept.held_badges[monitor] = nil
    local it = dragged_group(monitor, card)
    if not it or not held then
        atrium.arrange()
        return
    end
    local scene = scene_of(it.area, it.set)
    local gx, gy = scene.x + (tonumber(x) or 0), scene.y + (tonumber(y) or 0)
    kept.hover[monitor] = nil
    if out_of_strip(it.area, it.set, gx, gy) < 0 then
        -- Onto another card: its group takes the dragged one's windows, in
        -- front, so they settle over the windows already there, and the
        -- stage is left as it is. Anywhere else in the strip, it goes back
        -- to its place.
        local groups = kept.desks[it.key]
        local onto = card_at(it.area, it.set, #groups - 1, gx, gy, it.index - 1)
        if onto and groups[onto + 1] then
            local into = groups[onto + 1]
            for at = #it.group, 1, -1 do
                table.insert(into, 1, it.group[at])
            end
            for _, id in ipairs(it.group) do
                joined_now(id)
            end
            table.remove(groups, it.index)
        end
        atrium.arrange()
        return
    end
    local rects = lifted(it.rects, held.lift or 1, held.shift or 0, along_bottom(it.set))
    for _, each in ipairs(morph(it.group, it.by_id, rects, gx, gy, held.fx, held.fy, 0)) do
        sol.place(each.id, { x = math.floor(each.x), y = math.floor(each.y),
            w = math.floor(each.w), h = math.floor(each.h), tile = false })
    end
    local groups = kept.desks[it.key]
    table.remove(groups, it.index)
    for at = #it.group, 1, -1 do
        table.insert(groups[1], 1, it.group[at])
    end
    for _, id in ipairs(it.group) do
        joined_now(id)
    end
    atrium.arrange()
    sol.focus(it.group[1])
end

-- ## Dragging a window in

-- A window dragged off the stage towards the strip turns into a card as it
-- comes, by the same measure (`atrium.closeness`) a card pulled out turns into
-- its windows, so the two are one movement in two directions.
--
-- The compositor moves the window -- by its titlebar, by its application's
-- own, by `super` and a drag -- and tells Lua only where it was let go. So the
-- strip's scene ticks once a frame, on the compositor's clock, while a button
-- is held over its monitor, and each tick looks: the window the press began
-- on, if it is on the stage and its rectangle has moved exactly as far as the
-- pointer has, is being dragged, and is drawn where it is, scaled and turned
-- about the point the pointer holds it by.
local press = nil

local function row(id)
    for _, window in ipairs(sol.windows()) do
        if window.id == id then
            return window
        end
    end
    return nil
end

local function tick(dt)
    if not atrium.running() then
        return
    end
    if kept.drag then
        draw_held(dt)
        return
    end
    local pointer = sol.cursor()
    if not press then
        press = { id = false }
        local id = sol.window_at(pointer.x, pointer.y)
        local key, index = nil, nil
        if id then
            key, index = find(id)
        end
        local window = key and index == 1 and row(id)
        if window and window.w > 0 and window.h > 0 then
            local area = monitors.named(window.monitor)
            press = {
                id = id, key = key, x = pointer.x, y = pointer.y, wx = window.x, wy = window.y,
                -- How near the strip it was picked up: it turns from there,
                -- so one picked up close to the strip does not jump smaller
                -- at its first move.
                from = area and atrium.closeness(area, pointer.x, pointer.y) or 0,
                fx = (pointer.x - window.x) / window.w, fy = (pointer.y - window.y) / window.h,
                misses = 0,
            }
        end
        return
    end
    if not press.id then
        return
    end
    local window = row(press.id)
    local area = window and monitors.named(window.monitor)
    if not area then
        return
    end
    local dx, dy = pointer.x - press.x, pointer.y - press.y
    if kept.moving ~= press.id then
        if math.abs(dx) + math.abs(dy) < 3 then
            return
        end
        -- Moved with the pointer, or not: a drag, or a press that selects
        -- text, resizes, or scrolls. The compositor may be a frame behind.
        if math.abs(window.x - press.wx - dx) > 2 or math.abs(window.y - press.wy - dy) > 2 then
            press.misses = press.misses + 1
            if press.misses > 4 then
                press.id = false
            end
            return
        end
        kept.moving = press.id
    end
    local set = settings()
    local function turned(point)
        if press.from >= 1 then
            return 0
        end
        return math.max(0, (atrium.closeness(area, point.x, point.y) - press.from) / (1 - press.from))
    end
    -- Drawn by atrium only near the strip, and until the eased point has
    -- caught the pointer up again on the way back out: then the window is
    -- handed back to the compositor's own drag exactly where it is.
    local real = pointer
    local drawn = kept.presented[tostring(press.id)] == true
    local near = drawn or turned(real) > 0
    pointer = follow(press, real, dt, turned, set.smooth, near and set.steady or 0)
    local t = turning(press.t, turned(pointer), dt, set)
    press.t = t
    if t <= 0 and (not drawn or (math.abs(pointer.x - real.x) < 0.5 and math.abs(pointer.y - real.y) < 0.5)) then
        press.eased = nil
        if kept.held_badges[window.monitor] then
            kept.held_badges[window.monitor] = nil
            if kept.surfaces["atrium@" .. window.monitor] then
                strip_scene(window.monitor, area, set, { held = false })
            end
        end
        if drawn then
            sol.animate({ duration = 0 })
            release(press.id)
        end
        return
    end
    -- Over the strip's reach: the strip comes back to be dropped onto.
    local monitor = window.monitor
    if t > 0 and not kept.peek[monitor] then
        kept.peek[monitor] = true
        atrium.arrange()
    end
    local groups = kept.desks[press.key] or {}
    local box = slots(area, set, math.max(1, #groups - 1))[1]
    local card = box and math.min(box.w / window.w, box.h / window.h, 1) or 1
    local scale = 1 + (card - 1) * t
    local w, h = window.w * scale, window.h * scale
    -- At the eased point, drawn there this frame: no spring on top of it.
    sol.animate({ duration = 0 })
    local x, y = pointer.x - press.fx * w, pointer.y - press.fy * h
    present(press.id, stand({ x = x, y = y, w = w, h = h, z = 300 }, set, set.tilt * t, scale / card))
    as_card(press.id, scale)
    -- Its icon comes out at its corner as it turns into a card, held with it
    -- as a card's are, and drawn into a card it is brought near.
    if kept.surfaces["atrium@" .. monitor] then
        local badges = {
            keys = { tostring(press.id) },
            icons = { icon_of(window.app_id) },
            group = -press.id,
            ix = x - scene_of(area, set).x,
            iy = y + h - scene_of(area, set).y,
            fade = math.max(0, math.min(1, (t - 0.3) / 0.5)),
        }
        kept.held_badges[monitor] = badges
        strip_scene(monitor, area, set, { held = badges })
    end
end

-- The button is up: whatever was dragged has been let go. The compositor's
-- `drop` has said where, or is about to; either way the arrangement is laid
-- out again with nothing held.
local function released()
    local moving = kept.moving
    press = nil
    kept.held_badges = {}
    if moving == nil then
        return
    end
    kept.moving = nil
    for monitor in pairs(kept.peek) do
        kept.peek[monitor] = nil
    end
    atrium.arrange()
end

-- ## What atrium is told

-- Whether stage window `id` covers the strip now as it did when the strip
-- was last laid out, and laid out again if not: `own_timing` as `arrange`.
local function recheck_cover(id, own_timing)
    if not atrium.running() then
        return
    end
    local key, index = find(id)
    local area = key and index == 1 and monitors.named(key:match("@(.*)$"))
    if not area then
        return
    end
    local by_id = {}
    for _, window in ipairs(sol.windows()) do
        by_id[window.id] = window
    end
    local set = settings()
    if covering(kept.desks[key], by_id, strip_of(area, set), set) ~= (kept.covered[key] == true) then
        atrium.arrange(own_timing)
    end
end

sol.on("open", function(id)
    if not atrium.running() then
        return
    end
    local by_id, window = {}, nil
    for _, each in ipairs(sol.windows()) do
        by_id[each.id] = each
        if each.id == id then
            window = each
        end
    end
    if window and grouped(window) and not find(id) then
        local key = desk_of(window)
        local groups = kept.desks[key] or {}
        kept.desks[key] = groups
        if groups[1] and group_of_app({ groups[1] }, window.app_id, by_id) then
            table.insert(groups[1], 1, id)
        else
            table.insert(groups, 1, { id })
        end
    end
    atrium.arrange()
    -- A launched window comes in at its launch's size, the work area less a
    -- margin, which covers any strip, and `floating.lua`'s own `open`, after
    -- this one, puts it in its place on the stage. So once every listener has
    -- run, whether it covers the strip is asked again, of where it is: under
    -- `hide = "overlap"` a strip it does not cover comes back.
    sol.after(0, function()
        recheck_cover(id)
    end)
end)

sol.on("focus", function(id, source)
    if not atrium.running() or not id then
        return
    end
    local key, index = find(id)
    -- A close handing the keyboard on (`focus.after_close`) changes no stage:
    -- the stage's own next window takes it, and with none left the stage
    -- stays bare.
    if source == "settle" and key and index > 1 then
        local stage = kept.desks[key][1]
        if stage and stage[1] then
            sol.focus(stage[1])
        end
        return
    end
    if not key then
        -- Shown again, or refused a close: a newcomer, which the groups take
        -- in before it is brought forward.
        atrium.arrange()
        key, index = find(id)
    end
    if key and to_stage(key, index, id) then
        atrium.arrange()
    end
end)

for _, event in ipairs({ "closing", "refused", "close", "minimize", "unminimize", "layout", "monitors" }) do
    sol.on(event, function()
        atrium.arrange()
    end)
end

-- A stage window maximised, made fullscreen or put back may cover the strip
-- or uncover it. The change is told with the window already at its new rect,
-- and timed by whatever listener calls `sol.animate`, so the cards move on
-- their own springs.
for _, event in ipairs({ "maximize", "fullscreen" }) do
    sol.on(event, function()
        atrium.arrange(true)
    end)
end

-- An edge dragged may take a stage window over the strip, or off it. Told
-- as the edge moves, so only a change in that is laid out.
sol.on("resize", function(id)
    recheck_cover(id, true)
end)

-- A stage window let go over the strip leaves its group, as a card of its own
-- just under the stage, or into the card it is let go on. Where it lives is
-- left as it is: a window moved while it is drawn as a card glides to where
-- it was moved, its card undone, so it is moved out of the strip's way only
-- as it comes back to the stage (`arrange_desk`). Any other drop may have
-- moved a window over the strip, or off it, which the arrangement checks.
sol.on("drop", function(id, x, y)
    if not atrium.running() then
        return
    end
    local key, index = find(id)
    local set = settings()
    local area = monitors.named(key and key:match("@(.*)$") or "")
    local strip = area and strip_of(area, set)
    if key and index == 1 and strip
        and x >= strip.x and x < strip.x + strip.w and y >= strip.y and y < strip.y + strip.h
    then
        local groups = kept.desks[key]
        for at, each in ipairs(groups[1]) do
            if each == id then
                table.remove(groups[1], at)
                break
            end
        end
        -- The only window on the stage leaves it bare, the desktop showing,
        -- until a card or a new window takes it.
        if #groups[1] == 0 then
            groups[1].bare = true
        end
        -- Onto a card: it joins that card's group, in front, its icon after
        -- the ones already there. Anywhere else, a card of its own.
        local onto = card_at(area, set, #groups - 1, x, y, nil)
        if onto and groups[onto + 1] then
            table.insert(groups[onto + 1], 1, id)
        else
            table.insert(groups, 2, { id })
        end
        joined_now(id)
    end
    atrium.arrange()
end)

sol.on("surface", function(surface, action, data)
    local monitor = type(surface) == "string" and surface:match("^atrium@(.*)$")
    if not monitor or not atrium.running() then
        return
    end
    data = type(data) == "table" and data or {}
    if action == "tick" then
        tick(frame_time(data))
    elseif action == "released" then
        released()
    elseif action == "pick" then
        pick(monitor, data.card, data.join == true)
    elseif action == "drag" then
        drag(monitor, data.card, data.x, data.y)
    elseif action == "drop" then
        drop(monitor, data.card, data.x, data.y)
    elseif action == "hover" then
        local card = tonumber(data.card) or 0
        kept.hover[monitor] = card > 0 and card or nil
        atrium.arrange()
    elseif action == "edge" then
        kept.peek[monitor] = true
        atrium.arrange()
    elseif action == "leave" then
        kept.peek[monitor] = nil
        kept.hover[monitor] = nil
        atrium.arrange()
    end
end)

-- A window sent to another workspace changes desk without any event of the
-- window's own; `workspaces.moved` is the one place that says so.
local workspaces = package.loaded["workspaces"]
if workspaces and workspaces.moved then
    workspaces.moved(function()
        atrium.arrange()
    end)
end

-- Floating in charge again, or not: the cards are a floating desktop's.
modes.watch(function(name)
    if name == "floating" then
        atrium.arrange()
    else
        release_all()
    end
end)

-- Another overlay up -- the overview, Alt+Tab, the desk stack -- presents the
-- windows itself, and clears every one of them as it leaves. Each holds the
-- input while it is up (`sol.grab_input`), and nothing else does, so that is
-- what atrium listens to: it stands aside, its strip down, while one is up,
-- and lays the cards out again once it has let go. Wrapped here rather than
-- asked of each overlay, so one written after this file, or in a
-- configuration, is stood aside for too. Not `sol.status`: a workspace
-- switch names itself there too, and is no overlay.
local grab_input = sol.grab_input
sol.grab_input = function(grabbed)
    grab_input(grabbed)
    if grabbed and not kept.aside then
        kept.aside = true
        kept.drag = nil
        kept.held_badges = {}
        for name in pairs(kept.surfaces) do
            sol.surface(name, false)
            kept.surfaces[name] = nil
        end
    elseif not grabbed and kept.aside then
        kept.aside = nil
        -- The overlay cleared every window it presented, cards included.
        kept.presented = {}
        -- And the window it chose was focused while atrium stood aside, so
        -- its group is brought onto the stage now.
        atrium.arrange()
        for _, window in ipairs(sol.windows()) do
            if window.focused then
                local key, index = find(window.id)
                if key and to_stage(key, index, window.id) then
                    atrium.arrange()
                end
            end
        end
    end
end

-- Put back after a reload: the groups and the presents survived it, and the
-- strip scenes are declared again from them.
sol.on("restore", function()
    atrium.arrange()
end)

return atrium
