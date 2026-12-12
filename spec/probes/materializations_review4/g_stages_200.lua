local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.G = tq.dimension()
local G = n.G:with_namespace(n)
G:declare("id", tq.Integer, {inverse = true})
G:declare("a", tq.Integer)
local g = n.G:materialized_as{database = "fixture", table = "R_G"}
g.ID = G.id
g.A = G.a
w.G = g
n.G:require_storage{from = {w.G}}
local size = 200
local o = n.G:with_namespace(O)
o.id = G.id
for i = 1, size do
  local k = G.a + i
  local suffix = string.format("%03d", i)
  local I = k:image{"v" .. suffix}
  I["c" .. suffix] = n.G:count{by = k}
  local ns = tq.namespace("g" .. suffix)
  ns:with_fields_in(ns).S = I
  local view = ns.S:with_namespace(ns)
  local t = ns.S:materialized_as{database = "fixture", table = "R_STAGES"}
  t["V" .. suffix] = view["v" .. suffix]
  t["C" .. suffix] = view["c" .. suffix]
  w["T" .. suffix] = t
  view:require_storage{from = {w["T" .. suffix]}}
  o["c" .. suffix] = n.G:count{by = k}:at(k)
end
return o
