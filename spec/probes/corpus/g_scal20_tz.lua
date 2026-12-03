local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.id = g.id
local x = G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}
out.c001 = x
out.c002 = x
out.c003 = x
out.c004 = x
out.c005 = x
out.c006 = x
out.c007 = x
out.c008 = x
out.c009 = x
out.c010 = x
out.c011 = x
out.c012 = x
out.c013 = x
out.c014 = x
out.c015 = x
out.c016 = x
out.c017 = x
out.c018 = x
out.c019 = x
out.c020 = x
return out
