local probes = tq.use("product_display_probes")
local fields = tq.namespace("product_display_model")
tq.use(fields)
local A, a = probes.base(fields, "A", 1, 101)
local B = probes.base(fields, "B", 2, 202)
local C = probes.base(fields, "C", 3, 303)
local D, d = probes.base(fields, "D", 4, 404)
local E, e = probes.base(fields, "E", 5, 505)
fields.Product = ((A * B) | (C * D)) * E
local P = fields.Product
local Q = (A * B * E) | (C * D * E)
local out = P:with_namespace(tq.file_namespace("output"))
local fact = tq.tuple(P[1], P[2], P[3])
out.distributed = fact:is(Q)
out.fact = fact
out.forbidden = tq.tuple(a.key:inverse(1), d.key:inverse(4), e.key:inverse(5)):is(P)
out.third = P[3].identifier
return out
