
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.c001 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 1)
out.c002 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 2)
out.c003 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 3)
out.c004 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 4)
out.c005 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 5)
out.c006 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 6)
out.c007 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 7)
out.c008 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 8)
out.c009 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 9)
out.c010 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 10)
out.c011 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 11)
out.c012 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 12)
out.c013 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 13)
out.c014 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 14)
out.c015 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 15)
out.c016 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 16)
out.c017 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 17)
out.c018 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 18)
out.c019 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 19)
out.c020 = tq.tuple(user.id.key[1]:inverse(deal.aid):lag{order_by = deal.id.key[1]}, 20)
return out
