local Q, _, out, triple, pair = tq.use("tuple_role_probes").build()
out.n = Q:count{by = triple}:at(pair)
return out
