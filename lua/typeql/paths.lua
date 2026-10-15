-- File paths and file URIs have different escaping rules. Normalize paths at
-- the boundary so declaration locations and editor buffers use the same keys.
local M = { windows = package.config:sub(1,1) == '\\' }
function M.normalize(path)
  path = path:gsub('\\', '/')
  path = path:gsub('^//%?/UNC/', '//'):gsub('^//%?/', '')
  path = path:gsub('^(%a):/', function(drive) return drive:upper() .. ':/' end)
  return path
end
function M.is_absolute(path)
  path = M.normalize(path)
  return path:sub(1,1) == '/' or path:match('^%a:/') ~= nil
end
function M.from_uri(uri)
  local path = uri:match('^file://([^#?]*)')
  if not path then return nil end
  if path:sub(1,1) ~= '/' then
    local host, rest = path:match('^([^/]+)(/.*)$')
    if not host then return nil end
    path = host == 'localhost' and rest or '//' .. host .. rest
  end
  path = path:gsub('%%(%x%x)', function(hex) return string.char(tonumber(hex,16)) end)
  if path:find('\0',1,true) then return nil end
  return M.normalize(path:gsub('^/(%a:/)', '%1'))
end
function M.source(path)
  path = path:gsub('^@','')
  return M.from_uri(path) or M.normalize(path)
end
function M.absolute(path)
  path = M.source(path)
  if M.is_absolute(path) then return path end
  return M.normalize(os.getenv('PWD') or '.') .. '/' .. path:gsub('^%./','')
end
function M.to_uri(path)
  path = M.absolute(path)
  local prefix = path:sub(1,2) == '//' and 'file:' or (path:match('^%a:/') and 'file:///' or 'file://')
  return prefix .. path:gsub('[^%w%-%._~/:]', function(c) return ('%%%02X'):format(c:byte()) end)
end
M.executable_suffix = M.windows and '.exe' or ''
-- Lua uses .so for C modules on both Linux and macOS; Cargo's macOS .dylib
-- is copied to that module name during the build.
M.native_filename = M.windows and '_native.dll' or '_native.so'
return M
