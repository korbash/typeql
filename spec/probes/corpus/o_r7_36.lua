local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local v = Deal:case{{deal.isu:is(true), deal.id:literal(42, tq.Integer)}, {deal.isu:is(false), deal.id:literal('42', tq.String)}}
local key = tq.tuple{v = v, w = user.id:inverse(deal.aid)}
local I = key:image()
I.n = Deal:count{by = key}
return I
