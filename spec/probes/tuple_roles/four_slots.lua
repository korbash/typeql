local Q, q, out, triple = tq.use("tuple_role_probes").build()
local late = q.id.key[1]:gt(3)
local four = tq.tuple(q.a, q.b, q.c, late)
local nested = tq.tuple(triple, late)
local right = tq.tuple(q.a, tq.tuple(q.b, q.c))
local key = Q:case{{q.ok, four}, default = nested}
out.equal = four:eq(nested)
out.right = triple:eq(right)
out.n = Q:count{by = key}:at(key)
return out
