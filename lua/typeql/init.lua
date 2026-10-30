local dimensions = require("typeql.dimensions.core")
local schema = require("typeql.dimensions.schema")
local metric = require("typeql.metric")
local project = require("typeql.project")
local M = {
  project = project.new,
  fields = require("typeql.fields").new,
  tuple = dimensions.tuple,
  product = dimensions.product,
  pair = dimensions.pair,
  result = schema.result,
  one_of = schema.union,
  returns = schema.returns,
  undefined = schema.unused,
  use = require("typeql.namespaces").use,
  unit = dimensions.unit,
  witness = dimensions.witness,
  membership = dimensions.membership,
  contains = dimensions.contains,
  get_matrix = dimensions.matrix,
  value = dimensions.value,
  is_dimension = dimensions.sets.is,
  is_metric = dimensions.is_expr,
  source_of = dimensions.source_of,
  Any = dimensions.sets.any, Empty = dimensions.sets.empty, null = dimensions.null,
}

for _, name in ipairs { "String", "Number", "Integer", "Bool", "Date", "DateTime", "Time", "TimeOfDay", "Second", "Minute", "Hour", "Day", "Week", "Month", "Quarter", "Year", "Duration", "Seconds", "Minutes", "Hours", "Days", "Weeks", "CalendarDuration", "Months", "Quarters", "Years", "Null", "Unit", "True", "False" } do
  M[name] = dimensions.sets[name]
end
for _, name in ipairs { "Seconds", "Minutes", "Hours", "Days", "Weeks", "Months", "Quarters", "Years" } do
  M[name:lower()] = function(value) return dimensions.temporal.duration(name, value) end
end
for _, period in ipairs { "second", "minute", "hour", "day", "week", "month", "quarter", "year" } do
  M[period] = function(value) value=dimensions.expression(value);return value["to_" .. period](value) end
end

function M.dimension(name, representation)
  return M.project():dimension(name, representation)
end
function M.metric(domain, name, returns, options)
  assert(dimensions.sets.is(domain), "tq.metric expects a dimension, name and return dimension")
  return dimensions.declare(dimensions.state(domain).project, domain, name, returns, options)
end
function M.case(branches, default)
  local converted={};local anchor
  for i,branch in ipairs(branches) do
    local condition=rawget(branch,'when');if condition==nil then condition=branch[1] end
    local value=rawget(branch,'then_value');if value==nil then value=rawget(branch,'then_') end;if value==nil then value=branch[2] end
    converted[i]={dimensions.expression(condition),dimensions.expression(value)}
    for _,v in ipairs(converted[i]) do if dimensions.source_of(v) then anchor=anchor or v end end
  end
  local fallback=dimensions.expression(default)
  anchor=anchor or (dimensions.source_of(fallback) and fallback)
  for _,branch in ipairs(converted) do
    for i,v in ipairs(branch) do branch[i]=dimensions.unwrap(dimensions.expression(v,anchor)) end
  end
  return dimensions.wrap(metric.case(converted, dimensions.unwrap(dimensions.expression(fallback,anchor))))
end
function M.type_of(value)
  if rawequal(value, M.null) then return M.Null end
  return dimensions.type_of(value)
end
function M.is_subtype(candidate, expected) return dimensions.sets.subtype(candidate, expected) end
function M.intersect_types(left, right) return dimensions.sets.intersection(left, right) end
function M.is_group_key(value)
  return dimensions.is_expr(value) and metric.is_group_key(dimensions.unwrap(value))
end
function M.defined(value) return dimensions.expression(value):defined() end
function M.as_type(value, dimension) return dimensions.expression(value):as_type(dimension) end
function M.literal(anchor, value, dimension) return anchor:literal(value, dimension) end

local function owner(value)
  assert(dimensions.is(value), "expected a TypeQL dimension or metric")
  local raw = dimensions.unwrap(value)
  return assert(metric.state(raw).project, "value is not attached to a TypeQL project"), raw
end
function M.compile_sql(value)
  local p, raw = owner(value)
  return p:compile_sql(raw)
end
function M.compile(value)
  local p, raw = owner(value)
  return p:compile(raw)
end
function M.parameters(value)
  local p, raw = owner(value)
  return p:parameters(raw)
end
return require('typeql.util').freeze(M,'TypeQL API',true)
