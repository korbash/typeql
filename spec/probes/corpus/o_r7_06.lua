local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local sv = Deal:case{{deal.tag:is("a"), "42"}, default = "s1"}
local v = Deal:case{{deal.isu:is(true), user.id:inverse(deal.aid)}, {deal.isu:is(false), bot.id:inverse(deal.aid)}, default = svc.id:inverse(sv)}
local out = tq.Unit:with_namespace(O)
out.u = v:uniq()
out.c = v:count()
return out
