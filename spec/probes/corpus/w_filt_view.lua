
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.F = Deal:filter(deal.amt:lag{order_by = deal.id.key[1]}:gt(25))
local fv = s.F:with_namespace(s)
local out = s.F:with_namespace(O)
out.identifier = fv.id.key[1]
out.rn = fv.id.key[1]:row_number{order_by = fv.id.key[1]}
out.l = fv.amt:lag{order_by = fv.id.key[1]}
out.g = deal.amt:lag{order_by = deal.id.key[1]}
return out
