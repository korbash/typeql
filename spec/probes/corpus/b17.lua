
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local u = user.id.key[1]:inverse(deal.aid)
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.rn = deal.id.key[1]:row_number{partition_by = u, order_by = deal.amt}
out.ln = u:with_namespace(s).name:lag{partition_by = deal.tag, order_by = deal.id.key[1]}
return out
