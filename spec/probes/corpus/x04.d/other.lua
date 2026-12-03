local tq = require("typeql")
local s = tq.namespace("s")
local m = tq.namespace("m4")
local deal = s.Deal:with_namespace(m)
local d = s.Deal:with_namespace(s)
deal.pair = tq.tuple{tag = d.tag, amt = d.amt}
deal.yr = d.day
deal.who = d.isu:choose(s.User:with_namespace(s).id:inverse(d.aid), s.Bot:with_namespace(s).id:inverse(d.aid))
