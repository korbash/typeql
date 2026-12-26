
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local v = Deal:case{{deal.isu:is(true), deal.isu:choose(nil, nil)}, {deal.isu:is(false), deal.tag}, default = deal.amt}
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.v = v
out.e = v:eq(70)
out.rn = deal.id.key[1]:row_number{partition_by = v, order_by = deal.id.key[1]}
return out
