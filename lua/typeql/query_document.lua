local compiler = require("typeql.compiler")
local json = require("typeql.json")
local metric = require("typeql.metric")

local M = {}

function M.document(value, title, options)
  assert(not require("typeql.dimensions.set").is(value), "dimension display requires a saved file or expression scope; use Explorer display")
  options = options or {}
  local documentation = options.inspection or require("typeql.inspection").describe(value, { path = options.path, name = options.name, context = options.context, scope=options.scope })
  value=require("typeql.dimensions.core").unwrap(value)
  local original = metric.state(value)
  title = title or original.name or "Query preview"
  local compiled = compiler.query(value)
  return {
    version = 1,
    inspection = documentation,
    grouping = documentation.grouping,
    title = title,
    dialect = compiled.dialect,
    sql = compiled.sql,
    parameters = json.array(compiled.parameters),
  }
end

return M
