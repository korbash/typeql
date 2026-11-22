local tq = require('typeql')
local M = {}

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

function M.bind(target, storage, decode, identity)
  local decoder = tq.namespace(storage.namespace .. '.decoder')
  local source = storage.source
  target:from(source, function(read)
    local raw = read:with_namespace(source.columns)
    local out = read:with_namespace(decoder)
    decode(out, raw)
    return out
  end, {identity=identity or 'id'})
end

function M.catalog(schema, namespace, name, id_type, properties, rows)
  schema[name] = tq.dimension()
  local dimension = schema[name]
  local view = dimension:with_namespace(schema)
  view:declare('id', id_type, {inverse=true})
  for field, dtype in pairs(properties) do view:declare(field, dtype) end
  local source = tq.catalog{schema=view, rows=rows}
  M.bind(view, {source=source,namespace=namespace .. '.' .. name}, function(out, raw)
    out.id = raw.id
    for field in pairs(properties) do out[field] = raw[field] end
  end)
  return dimension, view
end

function M.storage(base, namespace, table_name, fields)
  local view = base:with_namespace(tq.namespace(namespace))
  for name, expr in pairs(fields) do view[name] = expr end
  return {
    namespace=namespace,
    source=view:materialized_as{database='fixture', table=table_name},
  }
end

return M
