
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- window partition by tuple with null component
local key = tq.tuple(deal.tag, deal.isu)
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.rn = deal.id.key[1]:row_number{partition_by = key, order_by = deal.id.key[1]}
out.k = key
return out
