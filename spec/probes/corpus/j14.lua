local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.id = deal.id
out.const = tq.tuple(1, "x")
out.units = tq.tuple(tq.unit, tq.unit)
out.bools = tq.tuple{t = true, f = false}
out.deep = tq.tuple(tq.tuple(tq.tuple(tq.tuple(deal.id, 1), 2), 3), tq.tuple{z = tq.tuple{y = deal.tag, x = 0}, w = 1})
out.ten = tq.tuple{a1 = 1, a2 = 2, a3 = 3, a4 = 4, a5 = 5, a6 = 6, a7 = 7, a8 = 8, a9 = 9, a10 = deal.id}
out.u = tq.unit
return out
