local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
local out = G:with_namespace(O)
out.id = g.id
local key = G:case{{g.ok, g.ds:to_date()}}
out.n = cal.id:inverse(key):with_namespace(s).name
out.t = tq.tuple(cal.id:inverse(key):with_namespace(s).name, g.id)
return out
