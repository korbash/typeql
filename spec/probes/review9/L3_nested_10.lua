
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
local n = cal.id.key[1]:inverse(g.ds:to_date()):with_namespace(s).name
local e = G:case{{g.id.key[1]:eq(1), n}, default = "d"}
for k = 1, 10 do
  e = G:case{{g.id.key[1]:eq(3), e:upper()}, {g.k:eq(1), e:lower()}, default = e}
end
local out = G:with_namespace(O)
out.identifier = g.id.key[1]
out.e = e
return out
