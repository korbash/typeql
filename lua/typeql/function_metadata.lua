-- Documentation only: functions remain ordinary Lua and enforce their own
-- contracts. Inspection never calls them to discover defaults.
local M = {}
local descriptions = setmetatable({}, { __mode = "k" })
function M.describe(fn, description)
  assert(type(fn) == "function", "expected a function")
  descriptions[fn] = description
  return fn
end
function M.get(fn) return descriptions[fn] end
function M.has_fallback(fn, name)
  local definitions=package.loaded['typeql.runtime.definitions']
  local saved=definitions and definitions.function_info(fn)
  if saved and saved.restored then return saved.fallbacks[name]==true end
  local info = debug.getinfo(fn, "S")
  if info.source:sub(1, 1) ~= "@" then return false end
  local path=info.source:sub(2)
  local source=definitions and definitions.loaded_source(path)
  if not source then
    local input=require('typeql.native').source_open(path,'rb')
    if input then source=input:read('*a');input:close() end
  end
  if type(source) ~= 'string' then return false end
  local lines, index = {}, 0
  for line in (source .. "\n"):gmatch("([^\n]*)\n") do
    index = index + 1
    if index >= info.linedefined and index <= info.lastlinedefined then lines[#lines + 1] = line end
    if index > info.lastlinedefined then break end
  end
  -- Recognize the common top-level Lua default idiom. Require a complete
  -- statement, rather than matching a mention in strings or comments.
  for _, line in ipairs(lines) do
    if line:match("^%s*" .. name .. "%s*=%s*" .. name .. "%s+or[%s{%(]") then return true end
  end
  return false
end
return M
