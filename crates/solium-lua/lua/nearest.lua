-- What a key nobody reads was probably meant to be, for `config.lua` and for
-- `rules.lua`, which read what somebody wrote by hand.

-- How many single-character edits turn one word into the other.
--
-- Plain Levenshtein, two rows. Cheap enough not to think about: it runs only
-- on a key that is already known to be wrong, against a handful of candidates
-- of a dozen characters each, once per configuration load.
local function distance(from, to)
    local previous = {}
    for column = 0, #to do
        previous[column] = column
    end
    for row = 1, #from do
        local current = { [0] = row }
        for column = 1, #to do
            local substitution = previous[column - 1]
            if from:sub(row, row) ~= to:sub(column, column) then
                substitution = substitution + 1
            end
            current[column] = math.min(previous[column] + 1, current[column - 1] + 1, substitution)
        end
        previous = current
    end
    return previous[#to]
end

-- The nearest key that does exist, when one is near enough to be worth naming.
--
-- Two edits, which is `tilling` to `tiling` and `scal` to `scale` but not
-- `dock` to `pane`. A suggestion that is wrong is worse than none: it sends
-- somebody to rewrite a line that was not the problem.
local function nearest(key, base, accepted)
    local best, best_distance = nil, 3
    local function consider(candidate)
        if type(candidate) ~= "string" then
            return
        end
        local apart = distance(key:lower(), candidate:lower())
        if apart < best_distance then
            best, best_distance = candidate, apart
        end
    end
    for candidate in pairs(base) do
        consider(candidate)
    end
    if type(accepted) == "table" then
        for candidate in pairs(accepted) do
            consider(candidate)
        end
    end
    return best
end

return nearest
