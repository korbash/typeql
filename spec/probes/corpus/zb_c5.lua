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
out.c001 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 1)
out.c002 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 2)
out.c003 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 3)
out.c004 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 4)
out.c005 = tq.tuple(ref:lag{order_by = deal.id}, deal.amt / 5)
return out
