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
  if not original.materialization and original.project and original.name then
    -- Builders keep the original local while materialized_as returns a clone.
    -- Match that exact object, never another model with the same name (or a
    -- selected/filtered derivative), using the completed project's registry.
    local physical = original.project:_materialization(original.name)
    if physical and rawequal(metric.state(physical).materialization_origin, value) then
      value = physical
      original = metric.state(value)
    end
  end
  if original.materialization then
    -- A physical model previews its declared storage, not its semantic inputs.
    -- Ingestion fields marked unused are not part of the queryable interface.
    local names = {}
    for _, field in ipairs(original.fields_ordered) do
      local state = metric.state(field)
      if not state.unused then names[#names + 1] = state.name end
    end
    value = metric.materialization_read(value):select(names)
  end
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
