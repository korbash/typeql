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
local I = v:image()
I.n = Deal:count{by = v}
I.s = deal.amt:sum{by = v}
I.d = Deal:case{{deal.isu:is(true), deal.amt}, {deal.isu:is(false), deal.tag}}:uniq{by = v}
I.f = I:is(tq.Integer)
return I
