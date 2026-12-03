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
out.j = tq.tuple(deal.amt:lag{order_by = deal.id}, deal.tag:lag{order_by = deal.id})
out.o = tq.tuple{l = deal.amt:lag{order_by = deal.id}, r = deal.id:row_number{order_by = deal.amt}}
out.t = tq.tuple(deal.amt:lag{order_by = deal.id}, deal.tag:lag{order_by = deal.id}):count():at(tq.unit)
return out
