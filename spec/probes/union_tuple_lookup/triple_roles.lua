local ns = tq.use("union_tuple_triples")
local base = tq.use("probe_support").build(ns, tq.file_namespace("tables"))
local A = base("A", tq.Integer, {}, {{ID = 1}, {ID = 2}})
local B = base("B", tq.Integer, {}, {{ID = 10}})
local C = base("C", tq.Integer, {}, {{ID = 3}})
local D = base("D", tq.Integer, {}, {{ID = 30}, {ID = 40}})
local E = base("E", tq.Integer, {}, {{ID = 100}})
ns.P = (A * B * E) | (C * D * E)
local P = ns.P
local key = tq.tuple(P[1], P[2], P[3])
local img = key:image()
img.e = P[3].id.key[1]
img.n = P:count{by = key}
img.r1 = P[1]
return img
