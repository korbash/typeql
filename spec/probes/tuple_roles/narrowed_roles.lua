local Q, _, _, triple = tq.use("tuple_role_probes").build()
local key = Q:case{{triple:ne(tq.tuple(1, 2, 3)), triple}}
local image = key:image{"x", "y", "z"}
image.n = Q:count{by = key}
return image
