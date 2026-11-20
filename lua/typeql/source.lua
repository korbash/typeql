-- Opaque physical handles contain syntax references, never rows or values.
local M={}
local sources=setmetatable({}, {__mode='k'})
function M.state(value) return sources[value] end
function M.new(key)
  local value=setmetatable({}, {__index=function(self,name)
    if name=='columns' then return require('typeql.namespaces').source_columns(self) end
  end,__newindex=function() error('physical sources are immutable',2) end,__metatable=false})
  sources[value]={key=key};return value
end
return M
