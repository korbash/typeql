local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local F = G:filter(g.ok)
for i = 1, 24 do
  local v = F:with_namespace(s)
  F = F:filter(cal.id:inverse(v.ds:to_date()):with_namespace(s).name:ne("zz" .. i))
end
s.F = F
local f = s.F:with_namespace(s)
local out = s.F:with_namespace(O)
out.id = f.id
out.n = cal.id:inverse(f.ds:to_date()):with_namespace(s).name
return out
