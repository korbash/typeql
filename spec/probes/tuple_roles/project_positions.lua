local _, _, out, triple, pair = tq.use("tuple_role_probes").build()
out.flat_first = triple["1"]
out.middle = triple["2"]
out.nested_first = pair["1"]["1"]
return out
