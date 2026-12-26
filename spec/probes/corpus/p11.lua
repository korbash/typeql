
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
local out = User:with_namespace(O)
out.identifier = user.id.key[1]
out.n = s.NoStore:count{by = user.id.key[1]:inverse(ns.id.key[1])}
return out
