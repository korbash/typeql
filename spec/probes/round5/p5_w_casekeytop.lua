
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
local l = deal.amt:lag{order_by = deal.id.key[1]}
local k = Deal:case{{l:gt(25), deal.tag}, default = "low"}
out.t = k:top{by = l, limit = 1, other = "O"}
out.c = Deal:count{by = k}:at(k)
return out
