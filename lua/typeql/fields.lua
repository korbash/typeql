local util = require("typeql.util")

local M = {}

local put_state, get_state, maybe_state = util.new_state_store("TypeQL FieldSet")

local methods = {}
local metatable = {
  __index = methods,
  __newindex = function()
    error("TypeQL FieldSet is immutable", 2)
  end,
  __len = function(self)
    return get_state(self).count
  end,
  __pairs = function(self)
    local state = get_state(self)
    local index = 0
    return function()
      index = index + 1
      local entry = state.entries[index]
      if entry ~= nil then
        return index, entry
      end
    end
  end,
  __metatable = false,
}


local function new(entries)
  local object = setmetatable({}, metatable)
  return put_state(object, {
    entries = entries,
    count = #entries,
  })
end


function M.is_fields(value)
  return type(value) == "table" and maybe_state(value) ~= nil
end


function M.new(raw_entries)
  if M.is_fields(raw_entries) then
    return raw_entries
  end
  if type(raw_entries) ~= "table" then
    error("tq.fields expects an array of { name, value, optional_doc } entries", 2)
  end

  local normalized_entries = raw_entries
  if raw_entries[1] == nil and next(raw_entries) ~= nil then
    normalized_entries = {}
    for _, name in ipairs(util.sorted_keys(raw_entries)) do
      normalized_entries[#normalized_entries + 1] = {
        name,
        raw_entries[name],
      }
    end
  end

  local entries = {}
  local names = {}
  for index, raw in ipairs(normalized_entries) do
    if type(raw) ~= "table" then
      error("field entry #" .. index .. " must be a table", 2)
    end

    -- Do not use #raw or ipairs(raw): raw[2] is intentionally allowed to be nil.
    local name = util.assert_name(raw[1], "field entry #" .. index .. " name")
    if names[name] then
      error("duplicate field name " .. string.format("%q", name), 2)
    end
    names[name] = true

    -- Lua nil is structural absence. An entry whose value is nil contributes
    -- no field, exactly like a missing key in a normal Lua table.
    if raw[2] == nil then
      goto continue
    end

    local description = raw[3]
    if description ~= nil and type(description) ~= "string" then
      error("description for field " .. name .. " must be a string or nil", 2)
    end

    entries[#entries + 1] = util.freeze({
      name = name,
      value = raw[2],
      description = description,
    }, "TypeQL field entry")
    ::continue::
  end
  return new(entries)
end


function methods:entries()
  return util.copy_array(get_state(self).entries)
end


function methods:get(name)
  for _, entry in ipairs(get_state(self).entries) do
    if entry.name == name then
      return entry
    end
  end
  return nil
end


function methods:names()
  local result = {}
  for index, entry in ipairs(get_state(self).entries) do
    result[index] = entry.name
  end
  return result
end


return setmetatable(M, {
  __call = function(_, entries)
    return M.new(entries)
  end,
})
