local probes = tq.namespace("union_tuple_lookup_probes")

probes.product = function(ns, display, tuple_role)
  local function base(name, keys, label)
    ns[name] = tq.dimension{key = tq.Integer}
    local d = ns[name]:with_namespace(ns)
    d.key = d.id.key[1]
    local rows = {}
    for i, key in ipairs(keys) do rows[i] = {KEY = key} end
    local source = tq.catalog{schema = ns[name], rows = rows}
    source.KEY = d.id.key[1]
    ns[name .. "s"] = source
    d:require_storage{from = {source}}
    d.identifier = label(d)
    if name == "A" or not tuple_role then ns[name]._value = d.identifier end
    return ns[name]
  end
  local A = base("A", {1, 2}, function(d) return d.key + 100 end)
  local B = base("B", {7, 8}, display)
  ns.P = A * B
  return ns.P
end
