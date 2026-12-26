
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local key = tq.tuple(deal.tag:lag{order_by = deal.id.key[1]}, deal.day:lag{order_by = deal.id.key[1]})
local out = tq.Unit:with_namespace(O)
out.g = Deal:count{by = key}:count()
out.u = key:uniq()
out.c = key:count()
return out
