
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
user.caption = user:case{{user.score:gt(2), user.score:to_string()}, default = user.name}
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.u = user.id.key[1]:inverse(deal.aid):with_namespace(s).caption
out.t = tq.tuple(user.id.key[1]:inverse(deal.aid):with_namespace(s).caption, deal.tag)
return out
