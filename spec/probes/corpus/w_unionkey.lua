
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local l = deal.amt:lag{order_by = deal.id.key[1]}
local k1 = tq.tuple{l = l, t = tq.unit}
local k2 = tq.tuple{l = tq.unit, t = deal.tag}
local I1 = k1:image()
I1.n = Deal:count{by = k1}
local I2 = k2:image()
I2.n = Deal:count{by = k2}
local U = tq.one_of{I1, I2}
local out = tq.Unit:with_namespace(O)
out.c = U:count()
out.n1 = I1:count()
out.n2 = I2:count()
return out
