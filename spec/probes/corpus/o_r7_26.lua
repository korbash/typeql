local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local v = deal.isu:choose(deal.id:literal('2024-05-01', tq.Day), deal.id:literal('2024-05-01T12:30:00Z', tq.Time))
local D = deal.day:image()
D.mx = v:max{by = deal.day}
D.mn = v:min{by = deal.day}
return D
