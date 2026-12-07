local ns = tq.use("r2_products")
local pair = tq.tuple(1, "b"):image()
local three = tq.tuple(1, "b", true):image()
ns.Product = (pair | three) * tq.Unit
local P = ns.Product
local out = P:with_namespace(tq.file_namespace("output"))
out.is_pair = P[1]:is(pair)
out.is_three = P[1]:is(three)
out.unit = P[2]:is(tq.Unit)
return out
