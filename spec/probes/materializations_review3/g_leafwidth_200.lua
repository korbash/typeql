local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.S = tq.dimension()
local S = n.S:with_namespace(n)
S:declare("id", tq.Integer, {inverse = true})
S:declare("a", tq.Integer)
local b = n.S:materialized_as{database = "fixture", table = "R3_G"}
b.ID = S.id
b.A = S.a
w.B_INPUTS = b
local t = n.S:materialized_as{database = "fixture", table = "R3_G"}
t.ID = S.id
local size = 200
local f = {}
for i = 1, size do
  f[i] = (S.a + i):lag{order_by = S.id}
  t[string.format("L%03d", i)] = f[i]
end
w.A_STORED = t
S:require_storage{from = {w.A_STORED, w.B_INPUTS}}
local o = n.S:with_namespace(O)
o.id = S.id
for i = 1, size do
  o[string.format("l%03d", i)] = f[i]
end
return o
