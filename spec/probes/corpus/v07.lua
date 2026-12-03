local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local D2, d2 = (function() return Deal, deal end)()
Deal._value = deal:case{{deal.isu:is(true), deal.day}, default = deal.tag}
local out = tq.Unit:with_namespace(O)
out.n = Deal:count()
local I = deal.id:inverse(deal.id):image()
return I
