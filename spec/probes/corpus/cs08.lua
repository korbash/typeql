
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local v = t:case{{t.n:ne(0), t.x / t.n}}
local out = T:with_namespace(O)
out.identifier = t.id.key[1]
out.v = v
out.s = v:to_string()
out.j = tq.tuple(v, t.id.key[1])
return out
