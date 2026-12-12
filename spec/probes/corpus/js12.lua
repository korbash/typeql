
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

s.KK = tq.dimension()
local kk = s.KK:with_namespace(s)
kk:declare("id", tq.product{a = tq.Integer, b = tq.String}, {inverse = true})
kk:declare("w", tq.Integer)
local kt = tq.catalog{schema = s.KK, rows = {{A = 1, B = 'x"y', W = 1}, {A = -2, B = "", W = 2}}}
kt.A = kk.id.a; kt.B = kk.id.b; kt.W = kk.w
dwh.KK = kt; kk:require_storage{from = {dwh.KK}}
s.KK._value = kk.id.b
local out = Deal:with_namespace(O)
out.id = deal.id
local r = kk.id:inverse(tq.tuple{a = deal.id, b = 'x"y'})
out.r = r
out.t = tq.tuple(r, deal.id)
return out
