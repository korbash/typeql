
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
out.c001 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 1)
out.c002 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 2)
out.c003 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 3)
out.c004 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 4)
out.c005 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 5)
out.c006 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 6)
out.c007 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 7)
out.c008 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 8)
out.c009 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 9)
out.c010 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 10)
out.c011 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 11)
out.c012 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 12)
out.c013 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 13)
out.c014 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 14)
out.c015 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 15)
out.c016 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 16)
out.c017 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 17)
out.c018 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 18)
out.c019 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 19)
out.c020 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 20)
return out
