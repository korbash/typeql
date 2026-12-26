
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
s.NoStore = tq.dimension{key = tq.Integer}
local ns = s.NoStore:with_namespace(s)

ns:declare("name", tq.String)
-- Request a property of the missing implementation.
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.r = ns.id.key[1]:inverse(deal.aid):with_namespace(s).name
return out
