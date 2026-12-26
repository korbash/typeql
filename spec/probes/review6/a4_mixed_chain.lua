
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local F = G:filter(g.ok)
for i = 1, 16 do
  local v = F:with_namespace(s)
  if i % 4 == 0 then F = F:filter(v.ds:to_date():gt(tq.value(tq.Day, "2000-01-" .. (10 + i // 4))))
  elseif i % 4 == 1 then F = F:filter((v.a / v.z):is_not())
  else F = F:filter(v.id.key[1]:ne(100 + i)) end
end
s.F = F
local f = s.F:with_namespace(s)
local out = s.F:with_namespace(O)
out.identifier = f.id.key[1]
out.d = f.ds:to_date()
return out
