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
out.v = G:case{{g.ok, G:case{{g.z:ne(119), G:case{{g.z:ne(118), G:case{{g.z:ne(117), G:case{{g.z:ne(116), G:case{{g.z:ne(115), G:case{{g.z:ne(114), G:case{{g.z:ne(113), G:case{{g.z:ne(112), G:case{{g.z:ne(111), G:case{{g.z:ne(110), G:case{{g.z:ne(109), G:case{{g.z:ne(108), G:case{{g.z:ne(107), G:case{{g.z:ne(106), G:case{{g.z:ne(105), G:case{{g.z:ne(104), G:case{{g.z:ne(103), G:case{{g.z:ne(102), G:case{{g.z:ne(101), G:case{{g.z:ne(100), g.ds:to_date()}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}, default = g.at:to_timezone(g.zone):to_day()}}}
return out
