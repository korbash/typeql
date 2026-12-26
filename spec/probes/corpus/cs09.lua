
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local bo = t:case{{t.s:eq("true"):or_(t.s:eq("false")), t.s:to_boolean()}}
local out = T:with_namespace(O)
out.identifier = t.id.key[1]
out.a = bo
out.b = tq.tuple(bo, t.id.key[1])
out.c = tq.tuple{x = bo, y = bo}
out.d = bo:to_string()
return out
