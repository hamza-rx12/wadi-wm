-- Lua's default module search probes files with a blocking fopen. Delegate
-- file access to Wadi and keep Lua's require, cache and preload semantics.
local read = ...
local compile, raise, packages = load, error, package
local loaded, files = package.loaded, {}

local function replace(text, part, replacement)
    if part == "" then return text end
    local pattern = part:gsub("(%W)", "%%%1")
    return (text:gsub(pattern, function() return replacement end))
end

local function search(name, path, sep, dirsep)
    local module = replace(name, sep or ".", dirsep or "/")
    local missing = {}
    for template in path:gmatch("[^;]+") do
        local file = replace(template, "?", module)
        local source, err = read(file)
        if source then return file, source end
        if err then return nil, err end
        missing[#missing + 1] = "no file '" .. file .. "'"
    end
    return nil, table.concat(missing, "\n\t")
end

function packages.searchpath(...)
    local file, result = search(...)
    if file then return file end
    return nil, result
end

packages.searchers[2] = function(name)
    local file, result = search(name, packages.path)
    if not file then return result end
    local chunk, err = compile(result, "@" .. file, "t")
    if not chunk then raise(err, 0) end
    files[name] = true
    return chunk, file
end

function loadfile(file, mode, ...)
    if not file then return nil, "loadfile requires a file name" end
    if mode and not mode:find("t", 1, true) then
        return nil, "Wadi only loads Lua source text"
    end
    local source, err = read(file)
    if not source then return nil, err or ("no file '" .. file .. "'") end
    return compile(source, "@" .. file, "t", ...)
end

function dofile(file)
    local chunk, err = loadfile(file)
    if not chunk then raise(err, 0) end
    return chunk()
end

-- Run a setup or the local settings. Its require looks in its own folder
-- first. It neither sees nor leaves a module that another part has loaded.
return function(dir, chunk)
    local path, outer, kept = packages.path, files, {}
    for name in pairs(outer) do
        kept[name], loaded[name] = loaded[name], nil
    end
    files = {}
    packages.path = dir .. "/?.lua;" .. dir .. "/?/init.lua;" .. path
    chunk()
    packages.path = path
    for name in pairs(files) do loaded[name] = nil end
    for name, value in pairs(kept) do loaded[name] = value end
    files = outer
end
