-- Scrolling: columns and a moving view, as niri does it.
--
-- Behaviour modelled on niri's scrolling layout, with no niri code. The strip
-- itself -- columns, the view offset and how the view follows focus -- is
-- `layouts/scroller.lua`; this file decides which strip a window goes in and
-- when.
--
-- The unit is a column, not a window. A column holds a stack sharing its
-- width, and that width is a share of the *view* — so opening a tenth window
-- never makes the first nine thinner. The strip simply gets longer and the
-- view moves. That is the difference between a scroller and a row of windows
-- squeezed to fit, and it is why this works the same on a laptop and an
-- ultrawide.
--
-- The view is measured from the active column rather than from the left end
-- of the strip, so focus and view cannot drift apart.

local config = require("config")
local workspaces = require("workspaces")
local modes = require("modes")
local monitors = require("monitors")
local dialogs = require("dialogs")
local sizes = require("sizes")
local direction = require("direction")
local follow = require("follow")
local rules = require("rules")
local scroller = require("layouts.scroller")

-- `views` is the arrangement, one strip per desk (see `view_for`), and
-- `sol.keep` holds it so that it outlives `super+shift+r`: a reload is a change
-- of configuration, not of arrangement. A strip is plain data, which the host
-- carries across whole -- which windows share a column, the columns' order
-- and widths, which one is focused and where the view sits. Before it did,
-- `adopt` built each strip in view again from `sol.windows()`, a column per
-- window in stacking order at the width a column opens at, and a strip out of
-- view not at all (#118). See `a_reload_leaves_every_scrolling_strip_as_it_was`
-- in `script.rs`.
--
-- `exiled` is the ids this layout has taken out of its strips because they are
-- modal dialogs, and it is what makes `unset_modal` reversible: only a window
-- that was taken out is ever put back. Same table, same reason, same name as
-- `tiling.lua` -- see `dialogs.settle`.
--
-- `leaving` is, for each window being closed, which strip it was in and the
-- windows either side of it there: what a refused close puts it back beside.
-- See the `closing` and `refused` handlers.
--
-- `minimized` is the same for each window minimized out of a strip (#30): what
-- it is put back beside when it is shown again. Kept beside the strips, so it
-- outlives a reload as they do.
local kept = sol.keep("scrolling", { views = {}, minimized = {} })
kept.minimized = kept.minimized or {}
local scrolling = {
    active = false,
    views = kept.views,
    exiled = {},
    leaving = {},
    minimized = kept.minimized,
}

-- A line in the log the first time it is said, and never again until the
-- next reload: the widths are read for every strip, and one wrong number
-- would otherwise be said once per desk.
local told = {}
local function once(message)
    if not told[message] then
        told[message] = true
        sol.log(message)
    end
end

-- A strip that came across a reload keeps its columns and takes this file's
-- widths. `scrolling.widths` and `default_width` are configuration, read where
-- a strip is made (#117), and a strip carried across is not made again. See
-- `a_reload_keeps_the_strip_and_takes_the_widths_the_file_now_names`. One that
-- comes back as something else is left out, and its desk laid out again from
-- the windows on it, by `adopt`.
for key, view in pairs(kept.views) do
    kept.views[key] = scroller.adopt(view)
    if kept.views[key] then
        kept.views[key]:configure(config.scrolling, once)
    else
        sol.log("scrolling: what was kept for " .. tostring(key) .. " is not a strip; that desk is laid out again")
    end
end

-- When the strip closes the gap a window being closed leaves: "immediate",
-- "when_landed" or "when_gone", read when each event arrives, like
-- `tiling.lua`'s. See `reflow_on_close` in config.lua; anything else is
-- "immediate".
local function reflow_on_close()
    local said = config.scrolling.reflow_on_close
    if said == "when_landed" or said == "when_gone" then
        return said
    end
    return "immediate"
end

-- One strip per workspace per monitor.
--
-- Per workspace because scrolling on one must not move another. Per monitor
-- because a column's width is a share of *the view*, and the view is one
-- screen -- a shared strip on a 2560 and a 1920 beside it would have columns
-- that are the right width on neither.
-- Takes only the monitor: which workspace that screen is showing belongs to
-- `workspaces`, and threading the index through every call site is how one of
-- them ends up asking for the wrong screen's workspace.
local function view_for(monitor)
    monitor = monitor or (monitors.active() or {}).name
    local key = monitors.key(workspaces.on(monitor), monitor)
    if not scrolling.views[key] then
        -- The whole section, not a repackaging of it: `scroller.new` reads
        -- `widths` and `default_width` and ignores the rest. Handed over here,
        -- once per strip, rather than through `options()` -- which is rebuilt
        -- on every keystroke, and the widths cannot change between two of
        -- them.
        scrolling.views[key] = scroller.new(config.scrolling, once)
    end
    return scrolling.views[key]
end

local function options(monitor)
    local area = monitor and monitors.named(monitor) or sol.monitor()
    -- A copy: the monitor table belongs to the snapshot and the layout adds
    -- keys to what it is handed.
    local out = { x = area.x, y = area.y, w = area.w, h = area.h }
    out.gap = config.gap
    -- Each window's own minimum (#115), under the same two settings tiling
    -- reads: a column is never laid out narrower than the widest in it. See
    -- `sizes.lua`, and `a_scrolling_column_is_as_wide_as_its_windows_minimum`
    -- in `script.rs`.
    out.floors = sizes.floors()
    return out
end

-- The strip a window is in, and the monitor it belongs to.
local function view_of(id)
    local monitor = monitors.of(id)
    return view_for(monitor), monitor
end

-- A modal dialog is in no strip, and one that stops being modal rejoins.
--
-- The same three lines as `tiling.lua`'s, over a different container, which is
-- exactly the shape `dialogs.settle` exists to keep honest: what differs is
-- how a window joins and leaves a strip, and nothing else.
local function settle_dialogs(windows)
    dialogs.settle(
        scrolling.exiled,
        windows,
        function(id)
            -- Every strip, not just this window's monitor's: a window dragged
            -- to the other screen and then made modal is still in the strip it
            -- left, and one window in two strips gets two slots.
            for _, view in pairs(scrolling.views) do
                view:remove(id)
            end
        end,
        function(id)
            local monitor = monitors.of(id)
            local view = view_for(monitor)
            if not view:contains(id) then
                view:insert(id, options(monitor))
            end
        end
    )
end

function scrolling.apply(animation)
    if not scrolling.active then
        return
    end
    local visible = workspaces.visible()
    settle_dialogs(visible)

    sol.animate(animation or config.scrolling.motion)
    -- One `sol.animate` for every screen: two strips moving at once is one
    -- movement. See docs/animation.md.
    local screens = monitors.each(visible)
    -- What the strips decided, by window id, for the same reason tiling
    -- collects it: a dialog is centred on its parent, and the snapshot says
    -- where that parent was before this pass moved it.
    local placed = {}
    for _, each in ipairs(screens) do
        local view = view_for(each.monitor.name)
        for _, slot in ipairs(view:layout(options(each.monitor.name))) do
            sol.place(slot.id, slot)
            placed[slot.id] = slot
        end
    end
    -- A second pass, because a dialog on one screen may belong to a window on
    -- another. Dialogs are in no strip, so this is the only thing that places
    -- them.
    --
    -- `options` itself rather than one screen's: a dialog goes onto its
    -- *parent's* monitor, and handing it this screen's area is what pinned a
    -- cross-screen dialog to the wrong edge. See `dialogs.place`.
    dialogs.place(visible, options, placed)
end

-- Follow the strip's own idea of focus, so the keyboard goes where the view
-- went.
--
-- The *active* monitor's strip: with two screens there are two focused
-- columns, and the keyboard belongs to the one you are looking at.
--
-- Only while this layout is in charge. `open` is heard whether or not it is,
-- and its handler settles, so a strip nobody was using focused every window
-- that opened: its new column. That was harmless while every window opened in
-- view, and it stopped being when tiling's `follow_overflow = false` began
-- parking a window on another workspace -- the strip took the keyboard there
-- (#134 review; `with_follow_overflow_off_the_window_opens_there_and_the_view_stays`
-- and `a_layout_not_in_charge_sends_nothing_to_another_workspace` in
-- `script.rs`, which load this file beside tiling as `init.lua` does). Every
-- other caller already asks `scrolling.active` first.
local function settle(animation)
    if not scrolling.active then
        return
    end
    scrolling.apply(animation)
    local active = monitors.active()
    local focused = view_for(active and active.name):focused()
    if focused then
        sol.focus(focused)
    end
end

-- Every desk's strip, not just the ones in view, for the reason `tiling.adopt`
-- gives: measured against the desks in view, a hidden desk's strip lost every
-- window on every `monitors` event, and so on every reload (#129). See
-- `a_reload_leaves_every_scrolling_strip_as_it_was` in `script.rs`.
function scrolling.adopt()
    -- Also how a window that moved between monitors settles: missing from its
    -- new screen's strip, still in its old one's, and both fixed here.
    local present = {}
    for _, each in ipairs(monitors.each(sol.windows())) do
        local name = each.monitor.name
        for _, window in ipairs(each.windows) do
            -- A window being closed is already gone to a strip that closes up
            -- before the application has gone, and only `refused` puts it
            -- back: neither inserted nor present, so the sweep below takes it
            -- out of a strip that still has it. The same rule, for the same
            -- reason, as `tiling.adopt`.
            if window.leaving and reflow_on_close() ~= "when_gone" then
                -- Nothing: see above.
            -- A minimized window is in no strip, for the same reason, and
            -- `unminimize` is what puts it back (#30).
            elseif window.minimized then
                -- Nothing: see above.
            -- A dialog is deliberately absent from every strip, so `adopt` --
            -- whose whole job is to put back whatever is missing -- has to be
            -- told that this one is missing on purpose.
            elseif not dialogs.floats(window) then
                -- Its own workspace's strip on the screen it is on.
                local key = monitors.key(workspaces.at(window.id, name), name)
                present[window.id] = key
                local view = scrolling.views[key] or scroller.new(config.scrolling, once)
                scrolling.views[key] = view
                if not view:contains(window.id) then
                    view:insert(window.id, options(name))
                end
            end
        end
    end
    for key, view in pairs(scrolling.views) do
        for _, window in ipairs(sol.windows()) do
            if view:contains(window.id) and present[window.id] ~= key then
                view:remove(window.id)
            end
        end
    end
end

function scrolling.started()
    scrolling.adopt()
    settle()
end

function scrolling.toggle()
    modes.use("scrolling")
end

modes.register("scrolling", scrolling)

-- A new window opens in its own column beside the active one, and the view
-- follows it.
-- The compositor changed how much room windows get -- a decoration that
-- reserves a different amount, most likely. The slots are unchanged; what
-- fits inside them is not, so the arithmetic is redone.
-- A monitor arrived or went away.
--
-- `apply` walks the monitors that exist, so a window on one that has gone is
-- in a view nothing iterates: it keeps a slot that is now off every
-- screen, and it comes back on that screen when the monitor does. `adopt` is
-- already the function that re-homes a window whose monitor changed -- it was
-- only ever called when the mode was switched on.
sol.on("monitors", function()
    scrolling.adopt()
end)

sol.on("layout", function()
    scrolling.apply()
end)

-- The strip a window belongs in now, its key and its monitor: its own
-- workspace's, on the monitor it is on. See `tiling.lua`'s `home_of`.
local function home_of(id)
    local monitor = monitors.of(id)
    local key = monitors.key(workspaces.at(id, monitor), monitor)
    if not scrolling.views[key] then
        scrolling.views[key] = scroller.new(config.scrolling, once)
    end
    return scrolling.views[key], key, monitor
end

-- Lay out the strip kept under `key`, a desk that is not in view, as
-- `tiling.lua`'s `arrange_hidden` does a tree: `apply` walks only the desks
-- in view. Nothing for a desk in view.
local function arrange_hidden(key)
    local monitor = monitors.of_key(key)
    local view = scrolling.views[key]
    if not view or not monitor or key == monitors.key(workspaces.on(monitor), monitor) then
        return
    end
    for _, slot in ipairs(view:layout(options(monitor))) do
        sol.place(slot.id, slot)
    end
end

sol.on("open", function(id)
    -- A dialog joins no strip. `apply` places it over its parent and records
    -- it as exiled, so there is nothing to insert.
    --
    -- `apply` rather than `settle`, and that is the point of the branch:
    -- `settle` hands the keyboard to whatever the strip thinks is focused, and
    -- the strip has never heard of this dialog -- so a save prompt would open,
    -- be focused by the compositor, and have the focus taken straight back off
    -- it by the layout. A dialog that cannot be typed into is worse than one
    -- in the wrong place.
    if dialogs.floating(id) then
        scrolling.apply(config.scrolling.snap)
        return
    end
    local view, monitor = view_of(id)
    -- One a rule opened on a workspace that is not in view (#56) joins the
    -- strip there, and the keyboard stays with the one in front of you.
    if not workspaces.on_active(id, monitor) then
        local key
        view, key = home_of(id)
        view:insert(id, options(monitor))
        if scrolling.active then
            arrange_hidden(key)
        end
        return
    end
    local was = view:focused()
    view:insert(id, options(monitor))
    -- And one that is not to have the keyboard is a column beside the one
    -- that has it, which stays where it is.
    -- `a_rule_opens_a_column_without_the_keyboard`.
    if rules.unfocused(id) then
        if was then
            view:focus_window(was, options(monitor))
        end
        scrolling.apply(config.scrolling.snap)
        return
    end
    settle(config.scrolling.snap)
end)

-- A window being closed leaves the strip the moment the close is asked for, and
-- the strip closes the gap while the window fades where it stood -- the same
-- rule as `tiling.lua`'s, for the same reason (#128). Which columns move to do
-- it is exactly what `close` would have moved; `script.rs`'s
-- `closing_reflows_the_survivors_as_close_would_have` compares the two.
-- `reflow_on_close = "when_landed"` does it from `close_landed`, once the fade
-- has played, and "when_gone" leaves it all to `close`.
--
-- `apply` and not `settle`, as `close` has always been: the keyboard leaves a
-- closing window when its animation lands, which is the compositor's to decide
-- (`config.focus.after_close`), and a layout handing it to a neighbour now
-- would take it off the window the user is still looking at.
--
-- Only while this layout is in charge, for the reason `tiling.lua` gives: a
-- strip nobody is using is not on screen, and one rearranged anyway comes back
-- with its focus on the refused window -- which `scrolling.started` hands the
-- keyboard to when the user switches here.
--
-- `into` is where its neighbours are kept: `scrolling.leaving` for a close,
-- and `scrolling.minimized` for a window minimized (#30).
local function take_out(id, into)
    local kept
    for key, view in pairs(scrolling.views) do
        if view:contains(id) then
            local order = view:windows()
            for index, other in ipairs(order) do
                if other == id then
                    kept = { view = key, left = order[index - 1], right = order[index + 1] }
                end
            end
        end
        view:remove(id)
    end
    -- Only for a window this took out of a strip, so a second `take_out` --
    -- the setting changed between `closing` and `close_landed` -- does not
    -- forget where the first found it.
    if kept then
        (into or scrolling.leaving)[id] = kept
    end
    scrolling.apply(config.scrolling.snap)
end

sol.on("closing", function(id)
    if scrolling.active and reflow_on_close() == "immediate" then
        take_out(id)
    end
end)

-- The close has played and the application is being asked to go: the moment
-- "when_landed" closes up. `with_reflow_on_close_when_landed_the_grid_waits_for_the_close_to_land`.
sol.on("close_landed", function(id)
    if scrolling.active and reflow_on_close() == "when_landed" then
        take_out(id)
    end
end)

-- The application declined, and the window is back: in the strip it left, in a
-- column after the window that came before it there -- the one on its left, or
-- above it in a column they shared -- or in front of the one after it when it
-- was the first. A column it shared comes back as a column of its own, and at
-- the width a new one opens at, because `remove` kept neither.
--
-- `apply` and never `settle`. `settle` hands the keyboard to whatever the strip
-- has focused, which after `insert` is this window -- and the usual reason for a
-- refusal is a "save your changes?" dialog that has the keyboard and must keep
-- it. For the same reason this is not `open`, whose handler settles.
--
-- Put back by the same rule as `tiling.lua`'s: taken out by `closing` or
-- `close_landed`, whatever the setting says now, or missing from a strip that
-- is in charge; beside its old neighbours only if it still belongs in the strip
-- it left.
--
-- A minimized window shown again comes back by the same rule (#30), beside
-- the neighbours `minimize` found: `bring_back`.
local function bring_back(id, kept)
    if not kept and not scrolling.active then
        return
    end
    local window = dialogs.by_id(id)
    -- A window refused its close while minimized stays put away, out of
    -- the arrangement until `unminimize` (#30).
    if not window or window.minimized or dialogs.floats(window) then
        return
    end
    for _, view in pairs(scrolling.views) do
        if view:contains(id) then
            return
        end
    end
    local view, key, monitor = home_of(id)
    if kept and kept.view ~= key then
        kept = nil
    end
    local area = options(monitor)
    if kept and kept.left and view:contains(kept.left) then
        view:focus_window(kept.left, area)
        view:insert(id, area)
    elseif kept and kept.right and view:contains(kept.right) then
        -- `insert` opens a column to the right of the focused one, so a window
        -- that was first goes in after its old right-hand neighbour and then
        -- changes places with it.
        view:focus_window(kept.right, area)
        view:insert(id, area)
        view:move_column(-1, area)
    else
        view:insert(id, area)
    end
    scrolling.apply(config.scrolling.snap)
end

sol.on("refused", function(id)
    local kept = scrolling.leaving[id]
    scrolling.leaving[id] = nil
    bring_back(id, kept)
end)

-- Minimized (#30): out of its strip, which closes up, as for a close. Only
-- while this layout is in charge, as there.
sol.on("minimize", function(id)
    if scrolling.active then
        take_out(id, scrolling.minimized)
    end
end)

-- Shown again: back beside its old neighbours.
-- `the_layouts_leave_a_minimized_window_out_and_take_it_back_where_it_was`.
sol.on("unminimize", function(id)
    local kept = scrolling.minimized[id]
    scrolling.minimized[id] = nil
    bring_back(id, kept)
end)

-- The window is gone. Unchanged by `reflow_on_close`: this is the one event
-- every layout hears for every window that goes, including one that closed
-- itself and was never `closing`.
sol.on("close", function(id)
    for _, view in pairs(scrolling.views) do
        view:remove(id)
    end
    -- Ids are never reused, so a stale entry here would not put the wrong
    -- window back -- it would simply accumulate for the life of the session.
    scrolling.exiled[id] = nil
    scrolling.leaving[id] = nil
    scrolling.minimized[id] = nil
    dialogs.forget(id)
    scrolling.apply(config.scrolling.snap)
end)

-- A window moved to another workspace (#400, #401) leaves the strip of the
-- desk it was on for its new workspace's strip on the monitor it is on, in a
-- column of its own -- or, dropped over a window there, in that window's
-- column, as a drop on its own desk goes. Then, while scrolling is in charge,
-- both strips are laid out, as `tiling.lua` lays out both trees. A window in
-- no strip -- a dialog, one floated, minimized or being closed -- has no column
-- to carry. `a_window_sent_from_a_scrolling_strip_leaves_it_for_the_other_workspaces`.
workspaces.moved(function(id, _, to, why, x, y)
    local left
    for key, view in pairs(scrolling.views) do
        if view:contains(id) then
            left = key
            view:remove(id)
        end
    end
    if not left then
        return
    end
    local monitor = monitors.of(id)
    local key = monitors.key(to, monitor)
    local view = scrolling.views[key] or scroller.new(config.scrolling, once)
    scrolling.views[key] = view
    local area = options(monitor)
    view:insert(id, area)
    local target = why == "dropped" and sol.window_at(x, y, id)
    if target and view:contains(target) then
        view:move_to_column_of(id, target, area)
    end
    if not scrolling.active then
        return
    end
    scrolling.apply(config.scrolling.snap)
    arrange_hidden(left)
    arrange_hidden(key)
end)

-- Dropping a window on another column moves it there; dropped anywhere else
-- it slides back. Without this a drag in a scrolling layout could not move a
-- window at all, only pick it up and put it down again.
sol.on("drop", function(id, x, y)
    if not scrolling.active then
        return
    end
    -- Let go over a desk of another workspace, it moves to that workspace,
    -- and the move has put a window in a strip into its new desk's and laid
    -- out both.
    local moved = workspaces.drop(id, x, y)
    -- A dialog stays where it was dropped, and joins no strip: it is in none,
    -- and the insert below is the one way it could end up in one. `dropped`
    -- records the drag so the next pass does not undo it -- as an offset from
    -- the parent, so the dialog still follows the window it belongs to.
    if dialogs.dropped(id) then
        scrolling.apply(config.scrolling.snap)
        return
    end
    if moved then
        return
    end
    -- Where it *landed*: a window dragged across the boundary belongs to the
    -- other screen's strip, so it leaves every strip and joins that one.
    local landed = monitors.of(id)
    local view = view_for(landed)
    local target = sol.window_at(x, y, id)
    if not view:contains(id) then
        for _, each in pairs(scrolling.views) do
            each:remove(id)
        end
        view:insert(id, options(landed))
    end
    if target and view:contains(target) and view:contains(id) then
        view:move_to_column_of(id, target, options(landed))
    end
    settle(config.scrolling.snap)
end)

-- Clicking or hovering a column that is only half on screen brings it fully
-- into view. Without this a column can hold focus while hanging off the edge,
-- which is the state that makes a scroller feel like it is fighting you.
sol.on("focus", function(id)
    if not scrolling.active then
        return
    end
    local view, monitor = view_of(id)
    if view:contains(id) then
        view:focus_window(id, options(monitor))
        scrolling.apply(config.scrolling.snap)
    end
end)

-- An edge drag changes the column's width rather than one window's size:
-- every window in a column shares its width, so there is nothing else it
-- could mean.
--
-- The second argument is a **screen x coordinate**, and has never once been the
-- delta this handler divides as though it were. It has been two different
-- coordinates and not one of them a delta: it was `event.location.x` -- the
-- pointer -- for the whole life of the event, which #120 corrected the
-- compositor's doc about without changing the value; and since #124 it is
-- where the *dragged edge* should come to rest. On a drag that moves no
-- horizontal edge at all -- a top or bottom border -- there is no such edge and
-- the pointer's own x comes through instead, exactly as before.
--
-- The arithmetic below is untouched by all three, and still wrong. `view:widen`
-- takes a delta, and there is no way to feed it an absolute position without
-- giving the scroller a set-the-width call; that is a change to this layout
-- rather than to the resize gesture, so it belongs to #122 and not to the
-- branch that happens to be passing through. Named honestly so the next reader
-- sees the defect instead of inheriting the belief: dividing a screen
-- coordinate by the monitor's width does not give a fraction of anything, and
-- an edge drag in the scrolling layout still jumps the column wide on the first
-- motion. Tracked as #122.
sol.on("resize", function(id, edge_x, _)
    -- `edge_x == 0` is doing duty as "no drag", and it does not mean that: it
    -- means the dragged edge belongs at screen x 0.
    --
    -- **That is a likelier accident since #124, not a less likely one.** While
    -- this was the pointer, hitting it needed the cursor on the exact column of
    -- pixels at x=0 -- rare, and it took a moving hand to get there. `edge_x` is
    -- a fixed edge now: the left edge of a column laid out at x=0 *is* zero, so
    -- a left-edge drag on the leftmost column of the leftmost monitor trips this
    -- deterministically, on the first frame and every frame after, and the
    -- handler does nothing for the whole gesture.
    --
    -- Left as it is all the same, because the fix is to give this handler
    -- arithmetic that matches its input and that is #122, not this branch.
    -- Written down rather than quietly tidied, so the next reader does not have
    -- to rediscover that the condition is a sentinel wearing a coordinate's
    -- clothes -- and does not inherit an assessment of how often it fires that
    -- was true of a value this no longer receives.
    if not scrolling.active or edge_x == 0 then
        return
    end
    local view, monitor = view_of(id)
    if view:contains(id) then
        -- A share of *this window's* monitor: the same drag means a different
        -- fraction on a 2560 than on a 1920 beside it.
        view:widen(id, edge_x / math.max(options(monitor).w, 1), options(monitor))
        scrolling.apply({ duration = 0 })
    end
end)

-- Super plus the wheel moves the view. Unmodified, the wheel still belongs to
-- whatever is under the cursor.
sol.on("scroll", function(_, dy)
    if not scrolling.active or dy == 0 then
        return
    end
    -- The strip under the pointer: the wheel scrolls the screen you are
    -- pointing at, which is the only thing it could reasonably mean.
    local active = monitors.active()
    local name = active and active.name
    view_for(name):focus_sideways(dy > 0 and 1 or -1, options(name))
    settle(config.scrolling.snap)
end)

-- A key the strip handles, on the active monitor's strip. One that `moves`
-- the focused window -- a column moved, a window pushed out of its column --
-- keeps the keyboard on it, so no `focus` takes the pointer along: it goes
-- after the window here instead, as a move by direction does in
-- `direction.lua`, by `focus.cursor.follows.move` (#220). A key that only
-- resizes, such as `super+r`, takes it nowhere.
-- `in_scrolling_a_key_takes_the_pointer_along_only_if_it_moves_the_keyboard_or_its_window`.
local function bind(combo, action, moves)
    sol.bind(combo, function()
        if not scrolling.active then
            return
        end
        local active = monitors.active()
        local view = view_for(active and active.name)
        action(view, active and active.name)
        settle(config.scrolling.snap)
        if moves then
            follow.window(view:focused(), "move")
        end
    end)
end

sol.bind("super+s", scrolling.toggle)

-- Move between columns, and within one.
bind("super+bracketleft", function(view, on) view:focus_sideways(-1, options(on)) end)
bind("super+bracketright", function(view, on) view:focus_sideways(1, options(on)) end)
bind("super+ctrl+bracketleft", function(view, on) view:move_column(-1, options(on)) end, true)
bind("super+ctrl+bracketright", function(view, on) view:move_column(1, options(on)) end, true)
bind("super+shift+bracketleft", function(view) view:focus_vertically(-1) end)
bind("super+shift+bracketright", function(view) view:focus_vertically(1) end)

-- Stack a window into this column, or push it back out into its own.
bind("super+comma", function(view) view:consume() end)
bind("super+period", function(view, on) view:expel(options(on)) end, true)

-- Cycle the column through the preset widths.
bind("super+r", function(view, on) view:cycle_width(options(on)) end)

-- ## By direction (#150)
--
-- The strip's own keys, from `direction.lua`: left and right are the columns
-- -- `super+bracketleft` and `super+ctrl+bracketleft` -- and up and down the
-- windows in one, focused or traded as niri's `move-window-up` does. Past the
-- end of the strip is the next monitor that way: focus goes to the window its
-- strip has focused, and a move takes the window alone into a column of its
-- own there, on no workspace in particular if it was on none.
-- `in_scrolling_the_directions_are_the_strips_own_keys` and
-- `a_window_on_no_workspace_is_on_none_after_crossing`.
local STEP = { left = -1, right = 1, up = -1, down = 1 }

-- The focused window, its strip, its monitor and its row in `sol.windows()`,
-- which is what the next monitor that way is reckoned from; or nil when the
-- keyboard is on a window no strip holds, which then gets the floating answer
-- to a focus and does not move.
-- `a_window_the_layout_does_not_arrange_gets_the_floating_answer` and
-- `of_two_monitors_that_way_the_one_level_with_the_window_is_next`.
local function focused_in_strip()
    for _, window in ipairs(sol.windows()) do
        if window.focused then
            local view, monitor = view_of(window.id)
            if view:contains(window.id) then
                return window.id, view, monitor, window
            end
            return nil
        end
    end
    return nil
end

function scrolling.focus_direction(dir)
    local id, view, monitor, window = focused_in_strip()
    if not id then
        return false
    end
    local area = options(monitor)
    view:focus_window(id, area)
    if dir == "left" or dir == "right" then
        view:focus_sideways(STEP[dir], area)
    else
        view:focus_vertically(STEP[dir])
    end
    local to = view:focused()
    if to == id then
        local next = direction.beside(monitor, dir, window)
        to = next and view_for(next.name):focused()
    end
    scrolling.apply(config.scrolling.snap)
    if to and to ~= id then
        sol.focus(to)
    end
    return true
end

function scrolling.move_direction(dir)
    local id, view, monitor, window = focused_in_strip()
    if not id then
        return true
    end
    local area = options(monitor)
    view:focus_window(id, area)
    local moved
    if dir == "left" or dir == "right" then
        moved = view:move_column(STEP[dir], area)
    else
        moved = view:move_vertically(STEP[dir])
    end
    if not moved then
        local next = direction.beside(monitor, dir, window)
        if not next then
            return true
        end
        for _, each in pairs(scrolling.views) do
            each:remove(id)
        end
        view_for(next.name):insert(id, options(next.name))
        workspaces.carry(id, next.name)
    end
    scrolling.apply(config.scrolling.snap)
    return true
end

return scrolling
