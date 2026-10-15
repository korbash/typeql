local M = {}

local array_mt = { __typeql_json_kind = "array" }
local object_mt = { __typeql_json_kind = "object" }
local null = setmetatable({}, {
  __tostring = function()
    return "null"
  end,
})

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


local function decode_error(position, message)
  error("invalid JSON at byte " .. position .. ": " .. message, 0)
end


local function skip_space(source, position)
  local _, finish = source:find("^[ \t\r\n]*", position)
  return (finish or position - 1) + 1
end


local function decode_unicode_escape(source, position)
  local hexadecimal = source:sub(position, position + 3)
  if not hexadecimal:match("^%x%x%x%x$") then
    decode_error(position, "expected four hexadecimal digits")
  end
  return tonumber(hexadecimal, 16), position + 4
end


local function decode_string(source, position)
  position = position + 1
  local parts = {}
  local plain_start = position
  while position <= #source do
    local byte = source:byte(position)
    if byte == 34 then
      parts[#parts + 1] = source:sub(plain_start, position - 1)
      return table.concat(parts), position + 1
    elseif byte == 92 then
      parts[#parts + 1] = source:sub(plain_start, position - 1)
      local escape = source:sub(position + 1, position + 1)
      local replacements = {
        ['"'] = '"',
        ["\\"] = "\\",
        ["/"] = "/",
        b = "\b",
        f = "\f",
        n = "\n",
        r = "\r",
        t = "\t",
      }
      if replacements[escape] ~= nil then
        parts[#parts + 1] = replacements[escape]
        position = position + 2
      elseif escape == "u" then
        local codepoint
        codepoint, position = decode_unicode_escape(source, position + 2)
        if codepoint >= 0xD800 and codepoint <= 0xDBFF then
          if source:sub(position, position + 1) ~= "\\u" then
            decode_error(position, "expected a low surrogate")
          end
          local low
          low, position = decode_unicode_escape(source, position + 2)
          if low < 0xDC00 or low > 0xDFFF then
            decode_error(position - 4, "invalid low surrogate")
          end
          codepoint = 0x10000
            + (codepoint - 0xD800) * 0x400
            + (low - 0xDC00)
        elseif codepoint >= 0xDC00 and codepoint <= 0xDFFF then
          decode_error(position - 4, "unexpected low surrogate")
        end
        parts[#parts + 1] = utf8.char(codepoint)
      else
        decode_error(position, "invalid string escape")
      end
      plain_start = position
    elseif byte < 32 then
      decode_error(position, "unescaped control character in string")
    else
      position = position + 1
    end
  end
  decode_error(position, "unterminated string")
end


local decode_value


local function decode_array(source, position)
  local result = M.array()
  position = skip_space(source, position + 1)
  if source:sub(position, position) == "]" then
    return result, position + 1
  end
  while true do
    local value
    value, position = decode_value(source, position)
    result[#result + 1] = value
    position = skip_space(source, position)
    local delimiter = source:sub(position, position)
    if delimiter == "]" then
      return result, position + 1
    elseif delimiter ~= "," then
      decode_error(position, "expected ',' or ']'")
    end
    position = skip_space(source, position + 1)
  end
end


local function decode_object(source, position)
  local result = M.object()
  position = skip_space(source, position + 1)
  if source:sub(position, position) == "}" then
    return result, position + 1
  end
  while true do
    if source:sub(position, position) ~= '"' then
      decode_error(position, "expected an object key")
    end
    local key
    key, position = decode_string(source, position)
    position = skip_space(source, position)
    if source:sub(position, position) ~= ":" then
      decode_error(position, "expected ':'")
    end
    position = skip_space(source, position + 1)
    result[key], position = decode_value(source, position)
    position = skip_space(source, position)
    local delimiter = source:sub(position, position)
    if delimiter == "}" then
      return result, position + 1
    elseif delimiter ~= "," then
      decode_error(position, "expected ',' or '}'")
    end
    position = skip_space(source, position + 1)
  end
end


decode_value = function(source, position)
  position = skip_space(source, position)
  local first = source:sub(position, position)
  if first == '"' then
    return decode_string(source, position)
  elseif first == "[" then
    return decode_array(source, position)
  elseif first == "{" then
    return decode_object(source, position)
  elseif source:sub(position, position + 3) == "true" then
    return true, position + 4
  elseif source:sub(position, position + 4) == "false" then
    return false, position + 5
  elseif source:sub(position, position + 3) == "null" then
    return null, position + 4
  end

  local number = source:match("^-?%d+%.?%d*[eE]?[+-]?%d*", position)
  if number ~= nil and number ~= "" then
    local value = tonumber(number)
    if value ~= nil then
      return value, position + #number
    end
  end
  decode_error(position, "expected a value")
end


function M.decode(source)
  if type(source) ~= "string" then
    error("JSON source must be a string", 2)
  end
  local value, position = decode_value(source, 1)
  position = skip_space(source, position)
  if position <= #source then
    decode_error(position, "unexpected trailing content")
  end
  return value
end


return M
