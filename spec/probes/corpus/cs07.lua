
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")
local g = t:case{{t.ok, t.ds:to_date()}}

local out = T:with_namespace(O)
out.id = t.id
out.l = g:lag{order_by = t.id}
out.r = t.id:row_number{partition_by = g, order_by = t.id}
return out
