
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local out = tq.Unit:with_namespace(O)
local l = deal.amt:lag{order_by = deal.id.key[1]}
out.s = (l * 2 + 1):sum()
out.c = (l * 2 + 1):count()
out.m = (l - 5):max()
return out
