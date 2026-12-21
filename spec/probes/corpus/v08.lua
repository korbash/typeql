
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local k = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.isu)
s:with_fields_in(s).Groups = k:image{"buyer", "f"}
local g = s.Groups:with_namespace(s)
local out = s.Groups:with_namespace(O)
out.f = g.f
out.n = Deal:count{by = k}
out.u = g.buyer:with_namespace(s).name
return out
