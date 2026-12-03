local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local a = tq.tuple(1, tq.tuple(deal.tag, deal.isu))
local b = tq.tuple(1, deal.tag, deal.isu)
local c = tq.tuple(tq.tuple(1, deal.tag), deal.isu)
local out = Deal:with_namespace(O)
out.id = deal.id
out.ab = a:eq(b)
out.ac = a:eq(c)
out.bc = b:eq(c)
out.a = a
out.b = b
out.c = c
return out
