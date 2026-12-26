local ns = tq.use("r2_products")
local base = tq.use("probe_support").build(ns, tq.file_namespace("tables"))
local A = base("A", tq.Integer, {}, {{ID = 1}, {ID = 2}})
local B = base("B", tq.Integer, {}, {{ID = 10}})
local C = base("C", tq.Integer, {}, {{ID = 100}, {ID = 200}})
ns.Product = ((A * B) | (A * C)) * C
local P = ns.Product
local out = P:with_namespace(tq.file_namespace("output"))
out.first = P[1].id.key[1]
out.from_b = P[2]:is(B)
out.third = P[3].id.key[1]
return out
