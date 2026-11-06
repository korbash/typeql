local metric = require("typeql.metric")
local model_reference = require("typeql.model_reference")
local sets = require('typeql.dimensions.set')
local types = require("typeql.types")
local paths = require('typeql.paths')

local M = {}


local function model_name(name)
  name = name or "model"
  local parts = {}
  for part in name:gmatch("[A-Za-z0-9]+") do
    parts[#parts + 1] = part:sub(1, 1):upper() .. part:sub(2)
  end
  return #parts > 0 and table.concat(parts) or "Model"
end


local function file_uri(definition)
  if type(definition) ~= "table"
    or type(definition.path) ~= "string"
    or type(definition.line) ~= "number"
  then
    return nil
  end
  return paths.to_uri(definition.path) .. "#L" .. tostring(definition.line)
end


local function type_definition(value)
  local value_type = model_reference.resolve(value, types) or value
  if types.is_type(value_type) then
    return types.state(value_type).definition
  end
  return nil
end


local function public_type_name(value)
  local value_type = model_reference.resolve(value, types) or value
  if types.is_type(value_type) then
    return require('typeql.dimensions.set').name(value_type)
  elseif metric.is_metric(value) then
    return M.type_name(value)
  end
  return value.name or tostring(value)
end


local function markdown_type(name, definition)
  local uri = file_uri(definition)
  if uri ~= nil then
    return "[`" .. name .. "`](" .. uri .. ")"
  end
  return "`" .. name .. "`"
end


local function source_definition(source, name, visited)
  if type(source) ~= "table" or visited[source] then
    return nil
  end
  visited[source] = true
  if source.name == name and source.definition ~= nil then
    return source.definition
  end
  local definition = source_definition(source.input, name, visited)
  if definition ~= nil then
    return definition
  end
  for _, branch in ipairs(source.branches or {}) do
    definition = source_definition(branch, name, visited)
    if definition ~= nil then
      return definition
    end
  end
  return nil
end


local function project_model_definition(value, source_name)
  local state = metric.state(value)
  local project = state.project
  if type(project) ~= "table" or type(project.models) ~= "function" then
    return nil
  end
  local ok, models = pcall(project.models, project)
  local model = ok and models[source_name] or nil
  if not metric.is_metric(model) then
    return nil
  end
  return metric.state(model).definition
end


function M.is_model(value)
  if not metric.is_metric(value) then
    return false
  end
  local shape = metric.state(value).shape
  return shape == "row" or shape == "struct"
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


function M.type_markdown(value)
  if metric.is_metric(value) then
    local state = metric.state(value)
    if state.shape == "row" or state.shape == "struct" then
      return markdown_type(M.type_name(value), state.definition)
    end
    value = metric.type_of(value)
  end

  if (sets.is(value) and sets.state(value).tag=='union') then
    local alternatives = {}
    for index, alternative in ipairs(types.alternatives(value)) do
      alternatives[index] = markdown_type(
        public_type_name(alternative),
        type_definition(alternative)
      )
    end
    return table.concat(alternatives, " | ")
  end

  local value_type = model_reference.resolve(value, types) or value
  local name = types.is_type(value_type) and require('typeql.dimensions.set').name(value_type)
    or public_type_name(value)
  return markdown_type(name, type_definition(value))
end


function M.source_markdown(value)
  if not metric.is_metric(value) then
    return nil
  end
  local source = metric.state(value).source
  if type(source) ~= "table" or type(source.name) ~= "string" then
    return nil
  end
  local definition = metric.state(value).source_definition
    or source_definition(source, source.name, {})
    or project_model_definition(value, source.name)
  return markdown_type(
    source.name,
    definition
  )
end


function M.alternatives_markdown(value)
  local value_type = model_reference.resolve(value, types) or value
  if not types.is_type(value_type) or sets.state(value_type).tag~='union' then
    return {}
  end
  local alternatives = {}
  for index, alternative in ipairs(types.state(value_type).alternatives) do
    alternatives[index] = markdown_type(
      public_type_name(alternative),
      type_definition(alternative)
    )
  end
  return alternatives
end


function M.capability_name(name)
  name = tostring(name)
  local builtin = name:match("^typeql%.(.+)$")
  if builtin == nil then
    return name
  end
  return model_name(builtin)
end


function M.capability_markdown(name)
  name = tostring(name)
  local builtin = name:match("^typeql%.(.+)$")
  local rendered = M.capability_name(name)
  local value_type = builtin and types[builtin] or nil
  if types.is_type(value_type) then
    return markdown_type(rendered, types.state(value_type).definition)
  end
  return "`" .. rendered .. "`"
end


M.reference_markdown = markdown_type

return M
