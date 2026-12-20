
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.U = Deal:filter(deal.isu)
local uv = s.U:with_namespace(s)
local l = uv.amt:lag{order_by = uv.id.key[1]}
local I = l:image()
I.n = s.U:count{by = l}
I.s = uv.amt:sum{by = l}
return I
