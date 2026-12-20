
local M = tq.namespace('sql_fixtures')

function M.queries(group)
  local namespace = 'sql.' .. group
  local registry = tq.namespace(namespace)
  return function(name, dimension, fields, prepared)
    if prepared then
      registry:with_fields_in(tq.namespace(namespace .. '.' .. name .. '.prepared'))[name] = dimension
    else
      registry[name] = dimension
    end
    local out = registry[name]:with_namespace(tq.namespace(namespace .. '.' .. name))
    for field, expr in pairs(fields) do out[field] = expr end
    return out
  end
end

-- Fill the columns of a local table (docs/reverse-sources.md «Таблица»).
-- Each entry is {COLUMN} (the metric of the same name), {COLUMN, 'metric'},
-- or {COLUMN, formula | tq.unused}. Metrics are read through `view`, the
-- dimension qualified by its schema namespace, so a helper needs no tq.use.
local function columns(t, view, list)
  for _, column in ipairs(list) do
    local name, value = column[1], column[2]
    if (value == nil and name == 'id') or (type(value) == 'string' and value == 'id') then
      t[name] = view.id.key[1]
    elseif value == nil then
      t[name] = view[name]
    elseif type(value) == 'string' then
      t[name] = view[value]
    else
      t[name] = value
    end
  end
end

-- Publish a table storing `dimension` as `namespace.NAME` and return the
-- published reference for a storage requirement.
function M.table(dimension, view, namespace, name, options, list)
  local t = dimension:materialized_as{
    database=options.database or 'fixture', table=options.table or name, key=options.key,
  }
  columns(t, view, list)
  local registry = tq.namespace(namespace)
  registry[name] = t
  return registry[name]
end

-- A finite catalog of `dimension` whose records are keyed by column names.
function M.rows(dimension, view, namespace, name, rows, list)
  local t = tq.catalog{schema=dimension, rows=rows}
  columns(t, view, list)
  local registry = tq.namespace(namespace)
  registry[name] = t
  return registry[name]
end

-- A base with an injective id and the given properties, recovered from a
-- catalog whose columns are named after the properties.
function M.catalog(schema, namespace, name, id_type, properties, rows)
  schema[name] = tq.dimension{key = id_type}
  local dimension = schema[name]
  local view = dimension:with_namespace(schema)
  view.identifier = view.id.key[1]
  local list = {{'id'}}
  local fields = {}
  for field in pairs(properties) do fields[#fields + 1] = field end
  table.sort(fields)
  for _, field in ipairs(fields) do
    view:declare(field, properties[field])
    list[#list + 1] = {field}
  end
  view:require_storage{from = {M.rows(dimension, view, namespace .. '.tables', name, rows, list)}}
  return dimension, view
end

return M
