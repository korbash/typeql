local util = require("typeql.util")
local declarations=require('typeql.runtime.declarations')

local M = {}

local put_state, get_state, maybe_state = util.new_state_store("TypeQL Project")

local metatable = {
  __index = function(self, key)
    local state = get_state(self)
    if key == "name" or key == "dialect" then
      return state[key]
    end
    return nil
  end,
  __newindex = function()
    error("TypeQL Project is immutable", 2)
  end,
  __tostring = function(self)
    return "Project<" .. get_state(self).name .. ">"
  end,
  __metatable = false,
}


local implicit
function M.begin_request() implicit=nil end


local function construct(spec,model)
  local object = setmetatable({}, metatable)
  local state = {
    name = spec.name or "typeql",
    dialect = spec.dialect or "snowflake",
  }
  put_state(object, state)
  declarations.project(object,model)

  return object
end
function M.implicit()
  if not implicit then implicit=construct({},true) end
  return implicit
end



function M.state(project)
  return get_state(project)
end



return M
