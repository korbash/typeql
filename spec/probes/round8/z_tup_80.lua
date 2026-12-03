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
local out = s.V:with_namespace(O)
out.id = v.id
out.t = tq.tuple(v.ds:to_date(), (v.big * 2) + 1, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 4, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 7, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 10, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 13, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 16, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 19, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 22, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 25, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 28, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 31, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 34, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 37, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 40, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 43, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 46, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 49, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 52, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 55, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 58, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 61, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 64, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 67, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 70, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 73, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 76, v.at:to_timezone(v.zone):to_day(), v.ds:to_date(), (v.big * 2) + 79)
return out
