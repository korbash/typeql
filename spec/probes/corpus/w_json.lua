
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
out.j = tq.tuple(deal.amt:lag{order_by = deal.id.key[1]}, deal.tag:lag{order_by = deal.id.key[1]})
out.o = tq.tuple{l = deal.amt:lag{order_by = deal.id.key[1]}, r = deal.id.key[1]:row_number{order_by = deal.amt}}
out.t = tq.tuple(deal.amt:lag{order_by = deal.id.key[1]}, deal.tag:lag{order_by = deal.id.key[1]}):count():at(tq.unit)
return out
