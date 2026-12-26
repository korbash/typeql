local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.S = tq.dimension{key = tq.Integer}
local S = n.S:with_namespace(n)

S:declare("a", tq.Integer)
local b = n.S:materialized_as{database = "fixture", table = "MS_GROWTH"}
b.ID = S.id.key[1]
b.A = S.a
w.B_INPUTS = b
local t = n.S:materialized_as{database = "fixture", table = "MS_GROWTH"}
t.ID = S.id.key[1]
local size = 100
local f = {}
for i = 1, size do
  f[i] = S.a + i
  t[string.format("F%03d", i)] = f[i]
end
w.A_STORED = t
-- 100 scalar formulas stored in A_STORED, their input in B_INPUTS: both
-- cost one read, A_STORED is first by name and every column is read.
S:require_storage{from = {w.A_STORED, w.B_INPUTS}}
local o = n.S:with_namespace(O)
o.identifier = S.id.key[1]
for i = 1, size do
  o[string.format("f%03d", i)] = f[i]
end
return o
