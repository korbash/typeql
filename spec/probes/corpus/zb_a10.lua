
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
out.c001 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 1):lag{order_by = deal.id.key[1]}
out.c002 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 2):lag{order_by = deal.id.key[1]}
out.c003 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 3):lag{order_by = deal.id.key[1]}
out.c004 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 4):lag{order_by = deal.id.key[1]}
out.c005 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 5):lag{order_by = deal.id.key[1]}
out.c006 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 6):lag{order_by = deal.id.key[1]}
out.c007 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 7):lag{order_by = deal.id.key[1]}
out.c008 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 8):lag{order_by = deal.id.key[1]}
out.c009 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 9):lag{order_by = deal.id.key[1]}
out.c010 = tq.tuple(ref:lag{order_by = deal.id.key[1]}, deal.amt / 10):lag{order_by = deal.id.key[1]}
return out
