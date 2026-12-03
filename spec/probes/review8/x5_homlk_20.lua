local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
local arms = {}
for i = 1, 20 do
  arms[#arms + 1] = {g.k:eq(100 + i), cal.id:inverse(g.ds:to_date()):with_namespace(s).name}
end
arms[#arms + 1] = {g.id:eq(1), cal.id:inverse(g.ds:to_date()):with_namespace(s).name}
local out = G:with_namespace(O)
out.id = g.id
out.c = G:case(arms)
return out
