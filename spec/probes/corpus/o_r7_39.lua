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
local m = deal.isu:choose(deal.amt, deal.amt / 2)
local I = v:image()
I.mx = m:max{by = v}
I.mn = m:min{by = v}
I.show = deal.isu:choose(user.id:inverse(deal.aid), deal.tag):uniq{by = v}
return I
