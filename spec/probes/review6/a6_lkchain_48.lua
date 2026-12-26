
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local F = G:filter(g.ok)
for i = 1, 48 do
  local v = F:with_namespace(s)
  F = F:filter(cal.id.key[1]:inverse(v.ds:to_date()):with_namespace(s).name:ne("zz" .. i))
end
s.F = F
local f = s.F:with_namespace(s)
local out = s.F:with_namespace(O)
out.identifier = f.id.key[1]
out.n = cal.id.key[1]:inverse(f.ds:to_date()):with_namespace(s).name
return out
