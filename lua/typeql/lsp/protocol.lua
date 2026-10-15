local json = require("typeql.json")

local M = {}


function M.read(input)
  local content_length
  while true do
    local line = input:read("*l")
    if line == nil then
      return nil
    end
    line = line:gsub("\r$", "")
    if line == "" then
      break
    end
    local name, value = line:match("^([^:]+):%s*(.-)%s*$")
    if name ~= nil and name:lower() == "content-length" then
      content_length = tonumber(value)
    end
  end
  if content_length == nil or content_length < 0 or content_length % 1 ~= 0 then
    error("LSP message is missing a valid Content-Length header", 2)
  end
  local body = input:read(content_length)
  if body == nil or #body ~= content_length then
    error("unexpected end of LSP message body", 2)
  end
  return json.decode(body)
end


function M.write(output, message)
  local body = json.encode(message)
  output:write("Content-Length: ", #body, "\r\n\r\n", body)
  output:flush()
end


return M
