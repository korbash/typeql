local M = {}
local traversable_frozen=setmetatable({}, {__mode='k'})
function M.is_plain(value)
  return type(value)=='table' and (traversable_frozen[value] or getmetatable(value)==nil or getmetatable(value)=='TypeQL registry')
end


function M.pack(...)
  local packed = { n = select("#", ...) }
  for index = 1, packed.n do
    packed[index] = select(index, ...)
  end
  return packed
end


function M.copy_array(values, count)
  local result = {}
  local size = count or #values
  for index = 1, size do
    result[index] = values[index]
  end
  return result
end


function M.copy_map(values)
  local result = {}
  for key, value in pairs(values or {}) do
    result[key] = value
  end
  return result
end


function M.sorted_keys(values)
  local result = {}
  for key in pairs(values or {}) do
    result[#result + 1] = key
  end
  table.sort(result, function(left, right)
    if type(left) == type(right) then
      return left < right
    end
    return tostring(left) < tostring(right)
  end)
  return result
end


function M.array_contains(values, candidate)
  for _, value in ipairs(values or {}) do
    if rawequal(value, candidate) or value == candidate then
      return true
    end
  end
  return false
end


function M.assert_name(value, label)
  if type(value) ~= "string" or value == "" then
    error((label or "name") .. " must be a non-empty string", 3)
  end
  return value
end


function M.new_state_store(label)
  local states = setmetatable({}, { __mode = "k" })

  local function put(object, state)
    states[object] = state
    return object
  end

  local function get(object)
    local state = states[object]
    if state == nil then
      error("expected " .. label, 3)
    end
    return state
  end

  local function maybe(object)
    return states[object]
  end

  return put, get, maybe
end


function M.freeze(values, label, traversable)
  local data = M.copy_map(values)
  local proxy = {}
  local metatable = {
    __index = data,
    __newindex = function()
      error((label or "value") .. " is immutable", 2)
    end,
    __pairs = function()
      return pairs(data)
    end,
    __len = function()
      return #data
    end,
    __metatable = false,
  }
  if traversable then traversable_frozen[proxy]=true end
  return setmetatable(proxy, metatable)
end


local function stable_atom(value)
  local kind = type(value)
  if kind == "nil" then
    return "nil"
  elseif kind == "boolean" then
    return value and "true" or "false"
  elseif kind == "number" then
    return string.format("%.17g", value)
  elseif kind == "string" then
    return string.format("%q", value)
  end
  return nil
end


function M.stable_key(value, seen)
  local atom = stable_atom(value)
  if atom ~= nil then
    return atom
  end
  if type(value) ~= "table" then
    return tostring(value)
  end

  seen = seen or {}
  if seen[value] then
    return "<cycle>"
  end
  seen[value] = true

  local parts = {}
  for _, key in ipairs(M.sorted_keys(value)) do
    parts[#parts + 1] = M.stable_key(key, seen)
      .. ":"
      .. M.stable_key(value[key], seen)
  end
  seen[value] = nil
  return "{" .. table.concat(parts, ",") .. "}"
end


return M
