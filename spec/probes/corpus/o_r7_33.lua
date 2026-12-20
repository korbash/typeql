
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local v = Deal:case{{deal.isu:is(true), deal.aid}, {deal.isu:is(false), deal.tag}}
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.v = deal.isu:is(true):choose(v, Deal:case{{deal.day:is(99), deal.aid}})
return out
