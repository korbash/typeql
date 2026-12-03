local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local d = deal.isu:choose(nil, deal.id:literal('2024-05-01', tq.Day))
local t = deal.isu:choose(deal.id:literal('2024-05-01T12:30:00Z', tq.Time), nil)
local v = d:coalesce(t)
local I = v:image()
I.n = Deal:count{by = v}
local D = deal.day:image()
D.mx = v:max{by = deal.day}
return I
