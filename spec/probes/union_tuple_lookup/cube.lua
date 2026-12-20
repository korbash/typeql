local ns = tq.use("union_tuple_product")
local probes = tq.use("union_tuple_lookup_probes")
local cube = tq.use("probe_cube")
local P = probes.product(ns, function(d) return tq.tuple(d.key, d.key:eq(7)) end, true)
return cube.build(P, nil, function(p)
  return {r = p[1].key:eq(1):choose(tq.tuple(p[1], p[2]:with_namespace(ns).identifier), tq.unit)}
end, {"r"}, {{}, {"r"}}, {
  n = function(p, key) return p:count{by = key} end,
})
