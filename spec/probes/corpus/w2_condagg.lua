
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
out.s = Deal:case{{l:gt(20), deal.amt}}:sum()
out.c = Deal:case{{l:gt(20), deal.amt}}:count()
out.a = l:coalesce(0):avg()
out.v = l:avg()
out.u = deal.tag:lag{order_by = deal.id.key[1]}:uniq()
out.mn = l:min()
out.mx = l:max()
return out
