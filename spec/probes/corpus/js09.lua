local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = require("w2")(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local out = Deal:with_namespace(O)
out.id = deal.id
out.a = tq.tuple(tq.tuple{x = deal.id, y = deal.tag}, deal.amt)
out.b = tq.tuple{p = tq.tuple(deal.id, deal.tag), q = tq.tuple{r = deal.isu}}
out.c = tq.tuple(tq.tuple(deal.id, 1), tq.tuple(deal.tag, 2))
return out
