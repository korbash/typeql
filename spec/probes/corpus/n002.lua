
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")
local out = T:with_namespace(O)
out.identifier = t.id.key[1]
out.a = t.s:to_date()
out.b = t.s:to_number("99.9")
out.c = t.s:substring(t.n)
out.d = t.s:substring(t.n, t.n)
out.e = t.x:round(t.n)
out.g = t.s:split_part(",", t.n)
out.h = t.x:to_string()
out.i = t.n * 9223372036854775807
return out
