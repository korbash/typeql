local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.G = tq.dimension{key = tq.Integer}
local G = n.G:with_namespace(n)

G:declare("a", tq.Integer)
local g = n.G:materialized_as{database = "fixture", table = "R_G"}
g.ID = G.id.key[1]
g.A = G.a
w.G = g
n.G:require_storage{from = {w.G}}
local size = 100
local k = G.a
local I = k:image{"v"}
for i = 1, size do
  I[string.format("c%03d", i)] = (G.id.key[1] + i):sum{by = k}
end
local mn = tq.namespace("mn")
n:with_fields_in(mn).S = I
local view = n.S:with_namespace(mn)
local t = n.S:materialized_as{database = "fixture", table = "R_MEAS"}
t.V = view.v
for i = 1, size do
  local suffix = string.format("%03d", i)
  t["C" .. suffix] = view["c" .. suffix]
end
w.MEAS = t
view:require_storage{from = {w.MEAS}}
local o = n.G:with_namespace(O)
o.identifier = G.id.key[1]
for i = 1, size do
  o[string.format("c%03d", i)] = (G.id.key[1] + i):sum{by = k}:at(k)
end
return o
