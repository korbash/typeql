
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local g1 = t:case{{t.ok, t.ds:to_date()}}
local g2 = t:case{{t.ok:and_(t.b), t.ds:to_date()}}
local g3 = t:case{{t.ds:eq("2025-12-31"), t.ds:to_date()}}
local out = T:with_namespace(O)
out.identifier = t.id.key[1]
out.a = tq.tuple(g1, g2, g3)
out.b = g1:to_string()
out.c = g2:to_string()
out.d = g3:to_string()
return out
