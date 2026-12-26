local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.S = tq.dimension{key = tq.Integer}
local S = n.S:with_namespace(n)

S:declare("a", tq.Integer)
local b = n.S:materialized_as{database = "fixture", table = "R3_G"}
b.ID = S.id.key[1]
b.A = S.a
w.B_INPUTS = b
local t = n.S:materialized_as{database = "fixture", table = "R3_G"}
t.ID = S.id.key[1]
local c, d = S.a, S.a * 2
for k = 1, 20 do
  c, d = c + d, c - d
  t[string.format("C%02d", k)] = c
  t[string.format("D%02d", k)] = d
end
w.A_STORED = t
S:require_storage{from = {w.A_STORED, w.B_INPUTS}}
local o = n.S:with_namespace(O)
o.identifier = S.id.key[1]
o.c = c
return o
