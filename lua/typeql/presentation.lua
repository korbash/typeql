local metric = require("typeql.metric")

local M = {}


local function model_name(name)
  name = name or "model"
  local parts = {}
  for part in name:gmatch("[A-Za-z0-9]+") do
    parts[#parts + 1] = part:sub(1, 1):upper() .. part:sub(2)
  end
  return #parts > 0 and table.concat(parts) or "Model"
end


function M.type_name(value, context)
  local d=require("typeql.dimensions.core")
  if d.is(value) then return context and d.display_type(d.type_of(value),context) or d.sets.name(d.type_of(value)) end
  if metric.is_metric(value) then
    local state = metric.state(value)
    if state.shape == "row" then
      return state.name or "Model"
    elseif state.shape == "struct" then
      return model_name(state.name)
    end
  end

  local value_type = metric.type_of(value)
  if metric.is_metric(value_type) then
    return M.type_name(value_type)
  end
  if require('typeql.dimensions.set').name(value_type) ~= nil then
    return require('typeql.dimensions.set').name(value_type)
  end
  return tostring(value_type)
end


function M.capability_name(name)
  name = tostring(name)
  local builtin = name:match("^typeql%.(.+)$")
  if builtin == nil then
    return name
  end
  return model_name(builtin)
end

return M
