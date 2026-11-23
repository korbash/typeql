-- Opaque physical handles contain syntax references, never rows or values.
local M={}
local sources=setmetatable({}, {__mode='k'})
function M.state(value) return sources[value] end
function M.new(key)
  local sets=require('typeql.dimensions.set')
  local value=setmetatable({}, sets.install_operators({__index=function(self,name)
    if name=='columns' then return require('typeql.namespaces').source_columns(self) end
    local declarations=require('typeql.runtime.declarations')
    local member=declarations.text(name)
    return declarations.invalid(member and ('no physical source member '..member) or 'physical source member name must be a string')
  end,__newindex=function() error('physical sources are immutable',2) end,__metatable=false},'physical source'))
  sources[value]={key=key};return value
end
return M
