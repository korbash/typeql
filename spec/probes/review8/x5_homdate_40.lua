
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
local arms = {}
for i = 1, 40 do
  arms[#arms + 1] = {g.k:eq(100 + i), g.ds:to_date()}
end
arms[#arms + 1] = {g.id.key[1]:eq(1), g.ds:to_date()}
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.c = G:case(arms)
return out
