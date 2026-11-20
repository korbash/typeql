local M = {}

local host=require('typeql._host')
local array_mt=host.array_metatable
local object_mt={__typeql_json_kind='object'}
local null=host.null

M.null = null


function M.array(value)
  return setmetatable(value or {}, array_mt)
end


function M.object(value)
  return setmetatable(value or {}, object_mt)
end


local escape_characters = {
  ['"'] = '\\"',
  ["\\"] = "\\\\",
  ["\b"] = "\\b",
  ["\f"] = "\\f",
  ["\n"] = "\\n",
  ["\r"] = "\\r",
  ["\t"] = "\\t",
}


local function encode_string(value)
  return '"' .. value:gsub('[%z\1-\31\\"]', function(character)
    return escape_characters[character]
      or string.format("\\u%04x", character:byte())
  end) .. '"'
end


local function table_kind(value)
  local metatable = getmetatable(value)
  if metatable == array_mt then
    return "array"
  elseif metatable == object_mt then
    return "object"
  end

  local count = 0
  local maximum = 0
  for key in pairs(value) do
    if type(key) ~= "number" or key < 1 or key % 1 ~= 0 then
      return "object"
    end
    count = count + 1
    maximum = math.max(maximum, key)
  end
  if count > 0 and maximum == count then
    return "array"
  end
  return "object"
end


local function encode_value(value, visiting)
  if value == null or value == nil then
    return "null"
  end
  local value_type = type(value)
  if value_type == "boolean" then
    return value and "true" or "false"
  elseif value_type == "number" then
    if value ~= value or value == math.huge or value == -math.huge then
      error("cannot encode a non-finite JSON number", 3)
    end
    return tostring(value)
  elseif value_type == "string" then
    return encode_string(value)
  elseif value_type ~= "table" then
    error("cannot encode JSON value of type " .. value_type, 3)
  end

  if visiting[value] then
    error("cannot encode a cyclic JSON value", 3)
  end
  visiting[value] = true

  local parts = {}
  if table_kind(value) == "array" then
    for index = 1, #value do
      parts[index] = encode_value(value[index], visiting)
    end
    visiting[value] = nil
    return "[" .. table.concat(parts, ",") .. "]"
  end

  for key, item in pairs(value) do
    if type(key) ~= "string" then
      error("JSON object keys must be strings", 3)
    end
    parts[#parts + 1] = encode_string(key)
      .. ":"
      .. encode_value(item, visiting)
  end
  table.sort(parts)
  visiting[value] = nil
  return "{" .. table.concat(parts, ",") .. "}"
end


function M.encode(value)
  return encode_value(value, {})
end


return M
