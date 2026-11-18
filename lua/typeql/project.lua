local metric = require("typeql.metric")
local util = require("typeql.util")
local declarations=require('typeql.runtime.declarations')

local M = {}

local put_state, get_state, maybe_state = util.new_state_store("TypeQL Project")

local methods = {}
local restored=setmetatable({}, {__mode='v'})
local metatable = {
  __index = function(self, key)
    local method = methods[key]
    if method ~= nil then
      return method
    end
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


function M.is_project(value)
  return type(value) == "table" and maybe_state(value) ~= nil
end
function M.restore(id,spec)
  if restored[id] then return restored[id] end
  assert(spec,'missing persisted project metadata '..tostring(id))
  local object=setmetatable({},metatable)
  put_state(object,{native_id=id,name=spec.name,dialect=spec.dialect,models={},restored=true})
  restored[id]=object
  return object
end
function M.from_engine(id) return restored[id] end
function M.resolve(value,id)
  get_state(value).native_id=id;restored[id]=value
  require('typeql.dimensions.core').resolve_project(value,id)
end
local implicit
function M.begin_request() restored=setmetatable({}, {__mode='v'});implicit=nil end


local function construct(spec,model)
  local object = setmetatable({}, metatable)
  local state = {
    name = spec.name or "typeql",
    dialect = spec.dialect or "snowflake",
    models = {},
  }
  put_state(object, state)
  state.native_id=declarations.project(object,state,model)
  restored[state.native_id]=object

  return object
end
function M.implicit()
  if not implicit then implicit=construct({},true) end
  return implicit
end



function methods:compile_sql(value)
  value=require("typeql.dimensions.core").unwrap(value)
  return require("typeql.compiler").compile(value, {
    dialect = get_state(self).dialect,
  })
end


function methods:compile(value)
  value=require("typeql.dimensions.core").unwrap(value)
  return require("typeql.compiler").query(value, {
    dialect = get_state(self).dialect,
  })
end


function methods:parameters(value)
  return require("typeql.compiler").parameters(require("typeql.dimensions.core").unwrap(value))
end


function M.state(project)
  return get_state(project)
end



return M
