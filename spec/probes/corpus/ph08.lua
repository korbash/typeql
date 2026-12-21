
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.Ghost = tq.dimension{key = tq.Integer}
local gh = s.Ghost:with_namespace(s)

gh:declare("label", tq.String)

-- A tuple field still requires the referenced label.
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.t = tq.tuple(gh.id.key[1]:inverse(deal.aid):with_namespace(s).label, deal.id.key[1])
return out
