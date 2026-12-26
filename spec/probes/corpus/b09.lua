
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local ct = deal:case{{deal.isu:eq(true), tq.tuple(deal.tag, deal.amt)}}
local lr = ct:lag{order_by = 0 - deal.id.key[1]}
local out = tq.Unit:with_namespace(O)
out.g = Deal:count{by = lr}:count()
out.c = lr:count()
out.nn = Deal:count{by = ct}:count()
return out
