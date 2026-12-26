local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.G = tq.dimension{key = tq.Integer}
local G = n.G:with_namespace(n)

local sets = {}
for i = 1, 32 do
  local name = string.format("S%02d", i)
  n[name] = tq.dimension{key = tq.Integer}
  local Si = n[name]:with_namespace(n)

  sets[i] = Si
end
for i = 1, 32 do
  G:declare(string.format("r%02d", i), n[string.format("S%02d", i)] | nil)
end
local g = n.G:materialized_as{database = "fixture", table = "R3_GD"}
g.ID = G.id.key[1]
for i = 1, 32 do
  local Si = sets[i]
  Si.cnt = n.G:count{by = G[string.format("r%02d", i)]}
  local s = n[string.format("S%02d", i)]:materialized_as{database = "fixture", table = "R3_GS"}
  s.ID = Si.id.key[1]
  s.CNT = Si.cnt
  w[string.format("S%02d", i)] = s
  Si:require_storage{from = {w[string.format("S%02d", i)]}}
  g[string.format("R%02d", i)] = G[string.format("r%02d", i)].id.key[1]
end
w.GD = g
G:require_storage{from = {w.GD}}
local o = n.G:with_namespace(O)
o.identifier = G.id.key[1]
for i = 1, 32 do
  o[string.format("v%02d", i)] = G[string.format("r%02d", i)].cnt
end
return o
