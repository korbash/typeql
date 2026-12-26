
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.V = Deal:filter(deal.isu)
local vv = s.V:with_namespace(s)
s.W = s.V:filter(vv.amt:lag{order_by = vv.id.key[1]}:gt(15))
local ww = s.W:with_namespace(s)
local out = s.W:with_namespace(O)
out.identifier = ww.id.key[1]
out.l = ww.amt:lag{order_by = ww.id.key[1]}
out.lv = vv.amt:lag{order_by = vv.id.key[1]}
out.n = s.W:count():at(tq.unit)
return out
