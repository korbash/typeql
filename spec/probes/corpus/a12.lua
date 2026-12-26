
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local out = T:with_namespace(O)
out.identifier = t.id.key[1]
local mp = deal.amt:sum{by = deal.day}
out.a = mp:asof(t.n)
out.u = mp:asof(user.id.key[1]:inverse(t.big):with_namespace(s).score)
return out
