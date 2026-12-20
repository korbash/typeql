
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.x = Deal:count{by = tq.tuple(ref, deal.tag)}:at(tq.tuple(ref, deal.tag))
out.y = tq.tuple(ref, deal.tag):lag{order_by = deal.id.key[1]}:is_not()
return out
