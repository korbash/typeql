local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
s.V2 = s.V:filter(v.ds:to_date():gt(tq.value(tq.Day, "2025-12-30")))
local v2 = s.V2:with_namespace(s)
local out = s.V2:with_namespace(O)
out.id = v2.id
out.c000 = v2.ds:to_date()
out.c001 = (v2.big * 2) + 1
out.c002 = v2.at:to_timezone(v2.zone):to_day()
out.c003 = v2.ds:to_date()
out.c004 = (v2.big * 2) + 4
out.c005 = v2.at:to_timezone(v2.zone):to_day()
out.c006 = v2.ds:to_date()
out.c007 = (v2.big * 2) + 7
out.c008 = v2.at:to_timezone(v2.zone):to_day()
out.c009 = v2.ds:to_date()
out.c010 = (v2.big * 2) + 10
out.c011 = v2.at:to_timezone(v2.zone):to_day()
out.c012 = v2.ds:to_date()
out.c013 = (v2.big * 2) + 13
out.c014 = v2.at:to_timezone(v2.zone):to_day()
out.c015 = v2.ds:to_date()
out.c016 = (v2.big * 2) + 16
out.c017 = v2.at:to_timezone(v2.zone):to_day()
out.c018 = v2.ds:to_date()
out.c019 = (v2.big * 2) + 19
return out
