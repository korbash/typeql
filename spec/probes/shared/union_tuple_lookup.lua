local probes = tq.namespace("union_tuple_lookup_probes")

probes.product = function(ns, id)
  local function base(name, keys, display)
    ns[name] = tq.dimension()
    local d = ns[name]:with_namespace(ns)
    d:declare("key", tq.Integer, {inverse = true})
    local rows = {}
    for i, key in ipairs(keys) do rows[i] = {KEY = key} end
    local source = tq.catalog{schema = ns[name], rows = rows}
    source.KEY = d.key
    ns[name .. "s"] = source
    d:require_storage{from = {source}}
    d.id = display(d)
    return ns[name]
  end
  local A = base("A", {1, 2}, function(d) return d.key + 100 end)
  local B = base("B", {7, 8}, id)
  ns.P = A * B
  return ns.P
end
