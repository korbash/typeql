local M = {}

-- Source plans refer to their canonical declared dimension. The registry keeps
-- Lua source handles available when Rust formulas return plan references.
local type_by_model = setmetatable({}, { __mode = "k" })
local sources=setmetatable({}, {__mode='k'})
local model_by_type = setmetatable({}, { __mode = "kv" })


function M.register(model, value_type)
  if type_by_model[model] ~= nil then
    error("TypeQL base model already has an identity type", 2)
  end
  local previous = model_by_type[value_type]
  if previous ~= nil then
    local engine=require('typeql.metric')
    local before,after=engine.state(previous).plan,engine.state(model).plan
    if not before or not after or before.id~=after.id then
      error("TypeQL identity type already belongs to a base model", 2)
    end
  end
  local project=require('typeql.metric').state(model).project
  sources[project]=sources[project] or setmetatable({}, {__mode='v'})
  sources[project][require('typeql.dimensions.set').state(value_type).key]=model
  require("typeql.ast").bind_target(value_type,require("typeql.metric").state(model).plan)
  type_by_model[model] = value_type
  model_by_type[value_type] = model
  return model
end


function M.type_of(value)
  return type_by_model[value]
end
function M.restore(model,value_type)
  local project=require('typeql.metric').state(model).project
  if project then
    sources[project]=sources[project] or setmetatable({}, {__mode='v'})
    sources[project][require('typeql.dimensions.set').state(value_type).key]=model
  end
  type_by_model[model]=value_type;model_by_type[value_type]=model
  require('typeql.ast').register_plan(require('typeql.metric').state(model).plan,value_type)
end


function M.model(value_type,project)
  return model_by_type[value_type] or project and sources[project] and sources[project][require('typeql.dimensions.set').state(value_type).key]
end

function M.resolve(value, types)
  if types.is_type(value) then
    return value
  end
  return type_by_model[value]
end


return M
