local ns = tq.use("r2_products")
local U = tq.tuple(1, "b"):image() | tq.tuple(1, "c"):image()
ns.Filtered = U:filter(U[2]:eq("c"))
ns.Product = ns.Filtered * tq.Unit
local P = ns.Product
local out = P:with_namespace(tq.file_namespace("output"))
out.first = P[1]
out.middle = P[2]
out.last = P[3]:is(tq.Unit)
return out
