local tq = require('typeql')
local M = {}

function M.queries(group)
  local namespace = 'sql.' .. group
  local registry = tq.namespace(namespace)
  return function(name, dimension, fields)
    registry[name] = dimension
    local out = dimension.with_namespace(tq.namespace(namespace .. '.' .. name))
    for field, expr in pairs(fields) do out[field] = expr end
    return out
  end
end

function M.bind(target, storage, decode, identity)
  local decoder = tq.namespace(storage.namespace .. '.decoder')
  local source = storage.source
  target:from(source, function(read)
    local raw = read.with_namespace(source.columns)
    local out = read.with_namespace(decoder)
    decode(out, raw)
    return out
  end, {identity=identity or 'id'})
end

function M.storage(base, namespace, table_name, fields)
  local view = base.with_namespace(tq.namespace(namespace))
  for name, expr in pairs(fields) do view[name] = expr end
  return {
    namespace=namespace,
    source=view:materialized_as{database='fixture', table=table_name},
  }
end

return M
