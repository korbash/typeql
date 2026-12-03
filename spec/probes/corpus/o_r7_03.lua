local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local s42 = Deal:case{{deal.tag:is("a"), "42"}, default = "x"}
local v = Deal:case{{deal.isu:is(true), deal.aid}, {deal.isu:is(false), s42}}
local out = Deal:with_namespace(O)
out.id = deal.id
out.v = v
out.e42 = v:eq(42)
out.es = v:eq("42")
out.i42 = v:is(42)
out.is = v:is("42")
return out
