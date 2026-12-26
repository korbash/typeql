
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local s42 = Deal:case{{deal.tag:is("a"), "42"}, default = "x"}
local v = Deal:case{{deal.isu:is(true), deal.aid}, {deal.isu:is(false), s42}}
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.lag = deal.amt:lag{partition_by = v, order_by = deal.id.key[1]}
out.rn2 = deal.id.key[1]:row_number{order_by = deal.isu:choose(deal.amt, deal.amt / 2)}
return out
