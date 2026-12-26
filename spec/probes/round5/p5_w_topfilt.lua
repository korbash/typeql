
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.V = Deal:filter(deal.amt:gt(15))
local vv = s.V:with_namespace(s)
local t = vv.tag:top{by = vv.amt:lag{order_by = vv.id.key[1]}, limit = 2, other = "O"}
local I = t:image{"tag"}
I.n = s.V:count{by = t}
return I
