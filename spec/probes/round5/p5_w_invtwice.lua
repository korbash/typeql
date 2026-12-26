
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
s.W = s.V:filter(vv.amt:gt(15))
local ww = s.W:with_namespace(s)
local u = user.id.key[1]:inverse(ww.aid:lag{order_by = ww.id.key[1]})
local out = s.W:with_namespace(O)
out.identifier = ww.id.key[1]
out.n = u:with_namespace(s).name
out.c = s.W:count{by = u}:at(u)
return out
