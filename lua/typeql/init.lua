local dimensions = require("typeql.dimensions.core")
local M = {
  namespace = require("typeql.namespaces").namespace,
  file_namespace = require("typeql.namespaces").file_namespace,
  tuple = dimensions.tuple,
  product = dimensions.product,
  one_of = function(values) return require("typeql.runtime.declarations").union(values) end,
  use = require("typeql.namespaces").use,
  set_default_namespace = require("typeql.namespaces").set_default_namespace,
  unit = dimensions.unit,
  witness = dimensions.witness,
  value = dimensions.value,
  Any = dimensions.sets.any, Empty = dimensions.sets.empty,
}

for _, name in ipairs { "String", "Number", "Integer", "Bool", "Date", "DateTime", "Time", "TimeOfDay", "Second", "Minute", "Hour", "Day", "Week", "Month", "Quarter", "Year", "Duration", "Seconds", "Minutes", "Hours", "Days", "Weeks", "CalendarDuration", "Months", "Quarters", "Years", "Unit", "True", "False" } do
  M[name] = dimensions.sets[name]
end
for _, name in ipairs { "Seconds", "Minutes", "Hours", "Days", "Weeks", "Months", "Quarters", "Years" } do
  M[name:lower()] = function(value) return require("typeql.runtime.declarations").duration(name, value) end
end

function M.dimension(...)
  return require('typeql.runtime.declarations').virtual_dimension(...)
end
M.catalog = require('typeql.native').file_access(function(path,options)
  if type(path)=='table' then return require('typeql.runtime.declarations').invalid(path.message,path.site) end
  return require('typeql.runtime.declarations').catalog(options,path)
end,'tq.catalog')

return require('typeql.util').freeze(M,'TypeQL API',true,function(key)
  return require('typeql.runtime.declarations').unknown_api(key)
end)
