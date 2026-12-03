local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local Cal, cal = W.Cal, W.cal
local O = tq.file_namespace("output")
local n = cal.id:inverse(g.ds:to_date()):with_namespace(s).name
local out = G:with_namespace(O)
out.id = g.id
out.c = G:case{{g.id:eq(1), n}, {g.id:eq(5), n:upper()}, {g.id:eq(3), n:lower()}, default = "x"}
return out
