local Q, q, out, triple, pair = tq.use("tuple_role_probes").build()
local key = Q:case{{q.ok, triple}, default = pair}
out.equal = triple:eq(pair)
out.label = Q:case{{triple:eq(pair), "yes"}, default = "no"}
out.n = Q:count{by = key}:at(key)
return out
