local ns = tq.use("r2_products")
ns.Key = tq.tuple(1, "b"):image()
ns.Product = ns.Key * tq.Unit
local P = ns.Product
local out = P:with_namespace(tq.file_namespace("output"))
out.first = P[1]
out.middle = P[2]
out.last = P[3]:is(tq.Unit)
return out
