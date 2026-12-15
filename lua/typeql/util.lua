local M = {}
local traversable_frozen=setmetatable({}, {__mode='k'})
function M.is_plain(value)
  return type(value)=='table' and (traversable_frozen[value] or getmetatable(value)==nil or getmetatable(value)=='TypeQL registry')
end


local function copy_map(values)
  local result = {}
  for key, value in pairs(values or {}) do
    result[key] = value
  end
  return result
end


function M.freeze(values, label, traversable, missing)
  local data = copy_map(values)
  local proxy = {}
  local metatable = {
    __index = missing and function(_, key)
      local value=data[key]
      if value~=nil then return value end
      return missing(key)
    end or data,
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

-- Only model and --run VMs opt in. Standard string methods and module
-- copies of the string library do not include these binary keys.
local markers_installed=false
function M.install_syntax_markers(declarations)
  if markers_installed then return end
  setmetatable(string,{__index={
    ['\0typeql.syntax.dot']=declarations.dot_read,
    ['\0typeql.syntax.index']=declarations.index,
    ['\0typeql.syntax.declare']=declarations.declare_site,
    ['\0typeql.syntax.write']=declarations.write_site,
  }})
  markers_installed=true
end

return M
