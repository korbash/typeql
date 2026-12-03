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
out.c001 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 1)
out.c002 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 2)
out.c003 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 3)
out.c004 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 4)
out.c005 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 5)
out.c006 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 6)
out.c007 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 7)
out.c008 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 8)
out.c009 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 9)
out.c010 = tq.tuple(user.id:inverse(deal.aid):lag{order_by = deal.id}, 10)
return out
