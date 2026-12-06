local _, _, out, triple, pair = tq.use("tuple_role_probes").build()
out.flat = triple
out.nested = pair
return out
