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
  unused = require("typeql.table").unused,
  witness = dimensions.witness,
  value = dimensions.value,
  Any = dimensions.sets.any, Empty = dimensions.sets.empty,
}

for _, name in ipairs { "String", "Number", "Integer", "NonZeroNumber", "Bool", "Date", "DateTime", "Time", "TimeOfDay", "Second", "Minute", "Hour", "Day", "Week", "Month", "Quarter", "Year", "Duration", "Seconds", "Minutes", "Hours", "Days", "Weeks", "CalendarDuration", "Months", "Quarters", "Years", "Unit", "True", "False" } do
  M[name] = dimensions.sets[name]
end
for _, name in ipairs { "Seconds", "Minutes", "Hours", "Days", "Weeks", "Months", "Quarters", "Years" } do
  M[name:lower()] = function(value) return require("typeql.runtime.declarations").duration(name, value) end
end

---Declare a root with `tq.dimension{key=tq.Integer}` or a subset with `tq.dimension(parent)`.
---A root key is a primitive, a flat product of primitives, or `tq.Unit`. Subsets preserve `.id`.
---Use `.id.type` for the concrete type and `.id.key[1]` for the first key component.
function M.dimension(...)
  return require('typeql.runtime.declarations').virtual_dimension(...)
end

---@class TypeQLFamilyOptions
---@field name string Unique qualified family name.
---@field key table Stable key type.
---@field revision table Non-null, totally ordered scalar type.
---@field versions? integer[] Decoder priority. Defaults to {1}. Optional 0 permits pending objects.

---@class TypeQLFamily
---@field states table Accepted states, identified by key and revision.
---@field objects table Known objects, identified by key.

---Declare a family and its two populations. Declare input fields on the states.
---@param ... TypeQLFamilyOptions Exactly one options table.
---@return TypeQLFamily
function M.family(...)
  return require('typeql.runtime.declarations').family(...)
end

---@class TypeQLHistory
---@field id table Non-null ID type with all roles required.
---@field revision table Non-null, totally ordered scalar type shared by all branches.

---Declare one family of states. Publish its live branches and one deletion branch with tq.one_of.
---@param ... TypeQLHistory Exactly one table with the ID and revision types.
---@return fun(label: integer|'deleted'): table Positive live version or the system deletion branch.
function M.history(...)
  return require('typeql.runtime.declarations').history(...)
end

-- Column formulas read metrics in the file scope of the table.
M.catalog = require('typeql.native').file_access(function(path,options)
  if type(path)=='table' then return require('typeql.runtime.declarations').invalid(path.message,path.site) end
  return require('typeql.runtime.declarations').catalog(options)
end,'tq.catalog')

-- Each model module receives its own frozen proxy (semantics §3.3); rawset on
-- one proxy never reaches the SDK's API or another module.
local function missing(key) return require('typeql.runtime.declarations').unknown_api(key) end
package.loaded['typeql.api']=function() return require('typeql.util').freeze(M,'TypeQL API',true,missing) end
return package.loaded['typeql.api']()
