-- Parse one logical record at a time inside the program's VM budget.
local api, invalid = ...
local function quoted(line, start, next_line)
    local parts = {}
    while true do
        local stop = line:find('"', start, true)
        if not stop then
            parts[#parts+1] = line:sub(start) .. '\n'
            line, start = next_line(), 1
            if not line then invalid() end
        elseif line:sub(stop+1, stop+1) == '"' then
            parts[#parts+1] = line:sub(start, stop)
            start = stop+2
        else
            parts[#parts+1] = line:sub(start, stop-1)
            return table.concat(parts), line, stop+1
        end
    end
end

local function record(next_line, sep)
    local line, number = next_line()
    if not line then return end
    if number == 1 then line = line:gsub('^\239\187\191', '') end
    local fields, start = {}, 1
    while true do
        if line:sub(start, start) == '"' then
            fields[#fields+1], line, start = quoted(line, start+1, next_line)
        else
            local stop = line:find(sep, start, true) or (#line+1)
            local value = line:sub(start, stop-1)
            if value:find('"', 1, true) then invalid() end
            fields[#fields+1], start = value, stop
        end
        if start > #line then return fields, number end
        if line:sub(start, start) ~= sep then invalid() end
        start = start+1
    end
end

return function(path, format)
    format = (format or path:match('%.([^.]+)$') or ''):lower()
    local next_line = api.each_line(path)
    if format == 'jsonl' or format == 'ndjson' then
        return function()
            local line, n = next_line()
            if line then return api.json.decode(line), n end
        end
    end
    local sep = ({csv=',', tsv='\t'})[format]
    if not sep then invalid() end
    local names, seen = record(next_line, sep), {}
    if not names then invalid() end
    for _, name in ipairs(names) do
        if not name:find('%S') or seen[name] then invalid() end
        seen[name] = true
    end
    return function()
        local fields, n = record(next_line, sep)
        if not fields then return end
        if #fields ~= #names then invalid() end
        local row = api.json.object()
        for i, name in ipairs(names) do row[name] = fields[i] end
        return row, n
    end, names
end
