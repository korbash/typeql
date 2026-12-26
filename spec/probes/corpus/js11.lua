
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.KK = tq.dimension{key = tq.product{a = tq.Integer, b = tq.String}}
local kk = s.KK:with_namespace(s)
kk.identifier = kk.id.key
kk:declare("w", tq.Integer)
local kt = tq.catalog{schema = s.KK, rows = {{A = 1, B = 'x"y', W = 1}, {A = -2, B = "", W = 2}}}
kt.A = kk.id.key.a; kt.B = kk.id.key.b; kt.W = kk.w
dwh.KK = kt; kk:require_storage{from = {dwh.KK}}
return s.KK
